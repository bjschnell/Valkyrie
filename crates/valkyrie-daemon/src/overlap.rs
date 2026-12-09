//! The supervisor's watch on live agents whose edits would conflict (ADR-0019 §1,
//! backlogs #107 and #347). Two agents in separate worktrees of one repository
//! only find out when one's pull request conflicts, so each poll compares what
//! they changed and notes each agent of a pair whose work wouldn't merge:
//! "conflicts with session X on src/foo.rs lines 40–72", shown beside its state.
//! It flags only, and types nothing into an agent.
//!
//! Two steps, the cheap one first:
//!
//! 1. Every file that differs from the point its branch left the default branch,
//!    committed or not, plus new files git doesn't track yet. Two sessions with
//!    no file in common can't conflict, and most pairs stop here.
//! 2. For a pair that shares a file, each worktree is snapshotted into a commit
//!    without touching it (a copy of its index, `git add -A`, `write-tree`), and
//!    `git merge-tree` merges the two as `merge_order::clash` does PRs. A pair
//!    that merges cleanly gets no note. For one that doesn't, each conflicting
//!    file's hunks on both sides, against the two snapshots' merge base, are
//!    grouped into the regions where they meet, in each side's own line numbers.
//!
//! When the second step can't tell (a git error, a timeout), the pair gets the
//! first step's note, "overlaps session X on src/foo.rs", so a real conflict
//! never goes quiet.
//!
//! The same snapshots warn an agent before it collides (backlog #348): for each
//! session, every region another live agent in its repository changed, placed in
//! this session's own lines, is kept with that agent's version of it. When the
//! agent is about to edit lines that meet one, its `PreToolUse` hook asks
//! ([`Registry::edit_check`]) and hears whose change it is and what it says,
//! once per version of the change. That answer reads only what the last poll
//! kept: no git in the hook's path.
//!
//! A poll of `git diff <merge-base>` reads what a merge would collide on, in any
//! worktree, committed or not. A file watch would need a watcher per worktree,
//! ignores for build output, and a diff afterwards anyway to learn what differs
//! from the base.

use crate::Registry;
use crate::activity::plain;
use crate::work;
use crate::worktree::{GIT_TIMEOUT, git_out, git_raw};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use valkyrie_context::git::Git;
use valkyrie_context::project;
use valkyrie_proto::SessionId;

/// Regions or files named per session in a note; the rest are counted.
const SHOWN: usize = 2;
const MAX_NAME: usize = 40;
const MAX_FILE: usize = 80;

/// One live agent's place and what it changed.
#[derive(Debug, Clone)]
struct Place {
    session: SessionId,
    name: String,
    /// The repository's main checkout, shared by its worktrees.
    repo: PathBuf,
    /// This session's own checkout: two sessions in one checkout share every file.
    checkout: PathBuf,
    branch: String,
    files: BTreeSet<String>,
}

/// What differs from the default branch in `cwd`'s checkout: files changed since
/// the branch left it (committed, staged or not) and files git doesn't track yet.
/// `None` outside git, on a detached head, on the default branch itself (its work
/// has no pull request to conflict) or when there's no base to compare with.
fn changes(cwd: &Path) -> Option<(PathBuf, PathBuf, String, BTreeSet<String>)> {
    let checkout =
        std::fs::canonicalize(git_out(cwd, &["rev-parse", "--show-toplevel"]).ok()?).ok()?;
    let branch = work::current_branch(cwd)?;
    let default = work::default_branch_at(cwd)?;
    if branch == default {
        return None;
    }
    // What the branch will merge into: the remote's tip, which moves when others
    // merge, else the local branch.
    let base = [
        format!("refs/remotes/origin/{default}"),
        format!("refs/heads/{default}"),
    ]
    .into_iter()
    .find(|r| git_out(cwd, &["rev-parse", "--verify", "--quiet", r]).is_ok())?;
    let fork = git_out(cwd, &["merge-base", "HEAD", &base]).ok()?;
    let mut files = BTreeSet::new();
    let lists = [
        git_raw(cwd, &["diff", "--name-only", "--no-renames", "-z", &fork]).ok()?,
        git_raw(cwd, &["ls-files", "--others", "--exclude-standard", "-z"]).ok()?,
    ];
    for list in &lists {
        files.extend(
            list.split('\0')
                .filter(|f| !f.is_empty())
                .map(str::to_owned),
        );
    }
    Some((project::root(cwd), checkout, branch, files))
}

/// A commit of everything in `checkout` as it is now, its parent the checkout's
/// HEAD: staged, unstaged and untracked (not ignored) changes alike. It goes
/// through a copy of the checkout's index, so the agent's own index, and its
/// lock, are never touched. The dates are fixed, so an unchanged checkout gives
/// the same commit each poll, not a new object. `None` when git fails.
fn snapshot(checkout: &Path) -> Option<String> {
    let git = Git::at(checkout, GIT_TIMEOUT);
    let text = |git: &Git, args: &[&str]| -> Option<String> {
        let out = git.run(args).ok()?;
        Some(String::from_utf8_lossy(&out).trim().to_owned())
    };
    let head = text(&git, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let resolve = |p: String| {
        let p = PathBuf::from(p);
        if p.is_absolute() { p } else { checkout.join(p) }
    };
    let index = resolve(text(&git, &["rev-parse", "--git-path", "index"])?);
    // Beside the real one: the same filesystem, and no /tmp to fill.
    let scratch = Scratch(resolve(text(
        &git,
        &["rev-parse", "--git-path", "valkyrie-snapshot.index"],
    )?));
    let _ = std::fs::remove_file(&scratch.0);
    let git = git.with_env("GIT_INDEX_FILE", &scratch.0.to_string_lossy());
    // A copy keeps the index's file stats, so unchanged files aren't read again.
    // It keeps the index's own time too: git trusts an entry's stats only when
    // the file is older than the index, and a fresh time would hide a change
    // made in the second the index was written (racy git).
    let copied = std::fs::copy(&index, &scratch.0).is_ok()
        && std::fs::metadata(&index)
            .and_then(|m| m.modified())
            .and_then(|t| {
                std::fs::File::options()
                    .write(true)
                    .open(&scratch.0)?
                    .set_modified(t)
            })
            .is_ok();
    if !copied {
        let _ = std::fs::remove_file(&scratch.0);
        git.run(&["read-tree", &head]).ok()?;
    }
    git.run(&["add", "-A"]).ok()?;
    let tree = text(&git, &["write-tree"])?;
    if text(&git, &["rev-parse", &format!("{head}^{{tree}}")])? == tree {
        return Some(head);
    }
    let mut git = git;
    for (key, value) in [
        ("GIT_AUTHOR_NAME", "valkyrie"),
        ("GIT_AUTHOR_EMAIL", "valkyrie@localhost"),
        ("GIT_AUTHOR_DATE", "@0 +0000"),
        ("GIT_COMMITTER_NAME", "valkyrie"),
        ("GIT_COMMITTER_EMAIL", "valkyrie@localhost"),
        ("GIT_COMMITTER_DATE", "@0 +0000"),
    ] {
        git = git.with_env(key, value);
    }
    text(
        &git,
        &["commit-tree", &tree, "-p", &head, "-m", "valkyrie snapshot"],
    )
}

/// Removes the snapshot's index when it's done with.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Lines `start..=end` of a file, from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Lines {
    start: u32,
    end: u32,
}

/// Where one file conflicts, in each side's own line numbers: `None` when the
/// hunks don't say (a binary file, one side deleted it, or git's merge paired
/// them differently), and the whole file stands for the region.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Clash {
    file: String,
    a: Option<Vec<Lines>>,
    b: Option<Vec<Lines>>,
}

/// One side's change, from a `-U0` hunk header: lines `base..base+base_len` of
/// the merge base became `side..side+side_len` on this side. A length of 0 is a
/// pure insertion (base) or deletion (side), after the line its start names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Hunk {
    base: u32,
    base_len: u32,
    side: u32,
    side_len: u32,
}

/// The hunks in `git diff -U0` output.
fn hunks(diff: &str) -> Vec<Hunk> {
    let range = |r: &str| -> Option<(u32, u32)> {
        let (start, len) = r.split_once(',').unwrap_or((r, "1"));
        Some((start.parse().ok()?, len.parse().ok()?))
    };
    diff.lines()
        .filter_map(|l| {
            let mut parts = l.strip_prefix("@@ ")?.split(' ');
            let (base, base_len) = range(parts.next()?.strip_prefix('-')?)?;
            let (side, side_len) = range(parts.next()?.strip_prefix('+')?)?;
            Some(Hunk {
                base,
                base_len,
                side,
                side_len,
            })
        })
        .collect()
}

/// The regions where `a`'s and `b`'s hunks meet in the merge base, as git's
/// merge sees them: hunks with no unchanged base line between them. Each region
/// is given in each side's own lines; a region only one side changed is no
/// conflict and is left out.
fn regions(a: &[Hunk], b: &[Hunk]) -> Vec<(Lines, Lines)> {
    // Base positions in halves: line n is 2n, the gap after it (where an
    // insertion goes) 2n+1. An unchanged line between two hunks is an even
    // position past one's end and before the other's start.
    let span = |h: &Hunk| {
        if h.base_len == 0 {
            (2 * h.base + 1, 2 * h.base + 1)
        } else {
            (2 * h.base, 2 * (h.base + h.base_len - 1))
        }
    };
    let mut all: Vec<(u32, u32, bool, Hunk)> = a
        .iter()
        .map(|h| (span(h), false, *h))
        .chain(b.iter().map(|h| (span(h), true, *h)))
        .map(|((s, e), side, h)| (s, e, side, h))
        .collect();
    all.sort_by_key(|&(s, e, _, _)| (s, e));
    let lines = |hs: &[Hunk]| -> Option<Lines> {
        let start = hs.iter().map(|h| h.side.max(1)).min()?;
        let end = hs
            .iter()
            .map(|h| (h.side + h.side_len).saturating_sub(1).max(h.side.max(1)))
            .max()?;
        Some(Lines { start, end })
    };
    let mut out = Vec::new();
    let mut group: (Vec<Hunk>, Vec<Hunk>) = (Vec::new(), Vec::new());
    let mut reach = 0u32;
    let mut flush = |group: &mut (Vec<Hunk>, Vec<Hunk>)| {
        if let (Some(la), Some(lb)) = (lines(&group.0), lines(&group.1)) {
            out.push((la, lb));
        }
        group.0.clear();
        group.1.clear();
    };
    for (s, e, side, h) in all {
        // The first unchanged line after the group: past it, a new group.
        let next_line = (reach / 2 + 1) * 2;
        if !(group.0.is_empty() && group.1.is_empty()) && s > next_line {
            flush(&mut group);
        }
        if group.0.is_empty() && group.1.is_empty() {
            reach = e;
        }
        reach = reach.max(e);
        if side {
            group.1.push(h)
        } else {
            group.0.push(h)
        }
    }
    flush(&mut group);
    out
}

/// What merging snapshots `a` and `b` would do in `checkout` (any checkout of
/// the repository: worktrees share their objects). Empty when they merge
/// cleanly; `None` when git can't tell.
fn conflicts(checkout: &Path, a: &str, b: &str) -> Option<Vec<Clash>> {
    let git = Git::at(checkout, GIT_TIMEOUT);
    let (code, out) = git
        .output(&[
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            a,
            b,
        ])
        .ok()?;
    let files: BTreeSet<String> = match code {
        Some(0) => return Some(Vec::new()),
        // The tree, then each conflicted file (once per stage).
        Some(1) => String::from_utf8_lossy(&out)
            .lines()
            .skip(1)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => return None,
    };
    let base = String::from_utf8_lossy(&git.run(&["merge-base", a, b]).ok()?)
        .trim()
        .to_owned();
    let side = |to: &str, file: &str| -> Vec<Hunk> {
        git.run(&[
            "diff",
            "-U0",
            "--no-textconv",
            "--no-ext-diff",
            "--no-renames",
            "--no-color",
            &base,
            to,
            "--",
            file,
        ])
        .map(|d| hunks(&String::from_utf8_lossy(&d)))
        .unwrap_or_default()
    };
    Some(
        files
            .into_iter()
            .map(|file| {
                let found = regions(&side(a, &file), &side(b, &file));
                let (a, b) = if found.is_empty() {
                    (None, None)
                } else {
                    let (a, b) = found.into_iter().unzip();
                    (Some(a), Some(b))
                };
                Clash { file, a, b }
            })
            .collect(),
    )
}

/// What the deeper check said of a pair that shares files.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    /// Their work merges cleanly.
    Clean,
    /// It conflicts here.
    Clashes(Vec<Clash>),
    /// The check failed: the shared files stand in.
    Unknown,
}

/// The pairs worth the deeper check, as indexes into `places` with the files
/// they share: one repository, different checkouts, a changed file in common.
fn suspects(places: &[Place]) -> Vec<(usize, usize, Vec<String>)> {
    let mut out = Vec::new();
    for (i, a) in places.iter().enumerate() {
        for (j, b) in places.iter().enumerate().skip(i + 1) {
            if a.repo != b.repo || a.checkout == b.checkout {
                continue;
            }
            let shared: Vec<String> = a.files.intersection(&b.files).cloned().collect();
            if !shared.is_empty() {
                out.push((i, j, shared));
            }
        }
    }
    out
}

/// "src/foo.rs lines 3–5" or "line 3", or the file alone.
fn region(file: &str, lines: Option<Lines>) -> String {
    let file = plain(file, MAX_FILE);
    match lines {
        None => file,
        Some(l) if l.start == l.end => format!("{file} line {}", l.start),
        Some(l) => format!("{file} lines {}–{}", l.start, l.end),
    }
}

/// The first few of `items`, the rest counted.
fn listed(items: Vec<String>) -> String {
    let n = items.len();
    let mut on: Vec<String> = items.into_iter().take(SHOWN).collect();
    if n > SHOWN {
        on.push(format!("{} more", n - SHOWN));
    }
    on.join(", ")
}

/// The note for each session in a pair that conflicts, none for the rest.
/// `pairs` is `suspects` with each pair's verdict.
fn notes(
    places: &[Place],
    pairs: &[(usize, usize, Vec<String>, Verdict)],
) -> BTreeMap<SessionId, String> {
    let mut conflicts: BTreeMap<SessionId, Vec<String>> = BTreeMap::new();
    let mut overlaps: BTreeMap<SessionId, Vec<String>> = BTreeMap::new();
    for (i, j, shared, verdict) in pairs {
        for (me, other, mine) in [(*i, *j, true), (*j, *i, false)] {
            let with = plain(&places[other].name, MAX_NAME);
            let session = places[me].session;
            match verdict {
                Verdict::Clean => {}
                Verdict::Unknown => {
                    let files = shared.iter().map(|f| plain(f, MAX_FILE)).collect();
                    overlaps
                        .entry(session)
                        .or_default()
                        .push(format!("session {with} on {}", listed(files)));
                }
                Verdict::Clashes(clashes) => {
                    let regions = clashes
                        .iter()
                        .flat_map(|c| {
                            let lines = if mine { &c.a } else { &c.b };
                            match lines {
                                None => vec![region(&c.file, None)],
                                Some(ls) => ls.iter().map(|l| region(&c.file, Some(*l))).collect(),
                            }
                        })
                        .collect();
                    conflicts
                        .entry(session)
                        .or_default()
                        .push(format!("session {with} on {}", listed(regions)));
                }
            }
        }
    }
    let mut out = BTreeMap::new();
    for p in places {
        let mut parts = Vec::new();
        if let Some(c) = conflicts.get(&p.session) {
            parts.push(format!("conflicts with {}", c.join("; ")));
        }
        if let Some(o) = overlaps.get(&p.session) {
            parts.push(format!("overlaps {}", o.join("; ")));
        }
        if !parts.is_empty() {
            out.insert(p.session, parts.join("; "));
        }
    }
    out
}

/// The most lines of another agent's version kept for a warning, and of
/// characters; past either it's cut and the rest counted.
const HUNK_LINES: usize = 20;
const HUNK_CHARS: usize = 1500;

/// A region another live agent changed in one of this session's files, placed
/// in this session's own lines (as of its last snapshot).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Changed {
    pub by: SessionId,
    pub name: String,
    pub branch: String,
    /// The file, from the top of the checkout, `/` between parts.
    pub file: String,
    /// Where, in half lines: line n is 2n, the gap after it 2n+1.
    pub at: (u32, u32),
    /// Their version of it, cut to size; empty for lines they deleted.
    pub hunk: String,
}

/// What a session's last poll kept for its edits to be checked against.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Foreign {
    /// The session's checkout, which edited paths are taken from.
    pub checkout: PathBuf,
    /// The files it changed itself.
    pub mine: BTreeSet<String>,
    pub regions: Vec<Changed>,
}

/// Whether half-line spans `a` and `b` meet as git's merge sees changes: with
/// no unchanged line between them.
pub(crate) fn meets(a: (u32, u32), b: (u32, u32)) -> bool {
    let (first, second) = if a.0 <= b.0 { (a, b) } else { (b, a) };
    second.0 <= (first.1 / 2 + 1) * 2
}

/// Lines `start..=end`, as a half-line span.
pub(crate) fn span(start: u32, end: u32) -> (u32, u32) {
    (2 * start, 2 * end.max(start))
}

/// "lines 3–5", "line 3", or "after line 3" for a span.
fn where_(at: (u32, u32)) -> String {
    let (lo, hi) = (at.0.div_ceil(2), at.1 / 2);
    if hi < lo {
        return match lo.saturating_sub(1) {
            0 => "at the top".to_owned(),
            n => format!("after line {n}"),
        };
    }
    if lo == hi {
        format!("line {lo}")
    } else {
        format!("lines {lo}–{hi}")
    }
}

/// A file's hunks from `git diff -U0`, each with the lines it adds.
fn file_hunks(diff: &str) -> BTreeMap<String, Vec<(Hunk, String)>> {
    let mut out: BTreeMap<String, Vec<(Hunk, String)>> = BTreeMap::new();
    let mut file: Option<String> = None;
    let mut old: Option<String> = None;
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            file = None;
            old = None;
        } else if let Some(p) = line.strip_prefix("--- ") {
            old = p.strip_prefix("a/").map(str::to_owned);
        } else if let Some(p) = line.strip_prefix("+++ ") {
            file = p.strip_prefix("b/").map(str::to_owned).or(old.take());
        } else if line.starts_with("@@ ") {
            if let (Some(f), Some(h)) = (&file, hunks(line).first()) {
                out.entry(f.clone()).or_default().push((*h, String::new()));
            }
        } else if let Some(added) = line.strip_prefix('+')
            && let Some(f) = &file
            && let Some((_, text)) = out.get_mut(f).and_then(|v| v.last_mut())
        {
            text.push_str(added);
            text.push('\n');
        }
    }
    out
}

/// Base line `n` in this side's lines, as a half-line span: where its own hunks
/// put it.
fn map_line(n: u32, mine: &[Hunk]) -> (u32, u32) {
    let mut shift: i64 = 0;
    for h in mine {
        if h.base_len == 0 {
            if h.base < n {
                shift += i64::from(h.side_len);
            }
        } else if n >= h.base && n < h.base + h.base_len {
            return if h.side_len == 0 {
                (2 * h.side + 1, 2 * h.side + 1)
            } else {
                span(h.side, h.side + h.side_len - 1)
            };
        } else if h.base + h.base_len <= n {
            shift += i64::from(h.side_len) - i64::from(h.base_len);
        }
    }
    let at = u32::try_from((i64::from(n) + shift).max(0)).unwrap_or(0);
    (2 * at, 2 * at)
}

/// Their hunk's base lines, as a half-line span in this side's lines.
fn place_hunk(theirs: &Hunk, mine: &[Hunk]) -> (u32, u32) {
    if theirs.base_len == 0 {
        let gap = if theirs.base == 0 {
            1
        } else {
            map_line(theirs.base, mine).1 + 1
        };
        return (gap, gap);
    }
    let lo = map_line(theirs.base, mine).0;
    let hi = map_line(theirs.base + theirs.base_len - 1, mine).1;
    (lo, hi.max(lo))
}

/// Their added lines, cut to size.
fn cut(hunk: &str) -> String {
    let lines: Vec<&str> = hunk.lines().collect();
    let mut out = String::new();
    let mut kept = 0;
    for l in &lines {
        if kept == HUNK_LINES || out.len() + l.len() > HUNK_CHARS {
            break;
        }
        out.push_str(l);
        out.push('\n');
        kept += 1;
    }
    if kept < lines.len() {
        out.push_str(&format!("… {} more lines\n", lines.len() - kept));
    }
    out
}

/// The regions `other` changed in its snapshot `theirs`, in `me`'s lines as of
/// its snapshot `mine`: only in files `other` changed since its branch left
/// the default one, so what the default branch moved on with isn't counted.
/// `None` when git fails.
fn foreign(me: &Place, mine: &str, other: &Place, theirs: &str) -> Option<Vec<Changed>> {
    let git = Git::at(&me.checkout, GIT_TIMEOUT);
    let base = String::from_utf8_lossy(&git.run(&["merge-base", mine, theirs]).ok()?)
        .trim()
        .to_owned();
    let diff = |to: &str| -> Option<BTreeMap<String, Vec<(Hunk, String)>>> {
        let out = git
            .run(&[
                "-c",
                "core.quotePath=false",
                "diff",
                "-U0",
                "--no-textconv",
                "--no-ext-diff",
                "--no-renames",
                "--no-color",
                &base,
                to,
            ])
            .ok()?;
        Some(file_hunks(&String::from_utf8_lossy(&out)))
    };
    let theirs = diff(theirs)?;
    let mine = diff(mine)?;
    let mut out = Vec::new();
    for (file, hunks) in theirs {
        if !other.files.contains(&file) {
            continue;
        }
        let own: Vec<Hunk> = mine
            .get(&file)
            .map(|v| v.iter().map(|(h, _)| *h).collect())
            .unwrap_or_default();
        for (h, text) in hunks {
            out.push(Changed {
                by: other.session,
                name: other.name.clone(),
                branch: other.branch.clone(),
                file: file.clone(),
                at: place_hunk(&h, &own),
                hunk: cut(&text),
            });
        }
    }
    Some(out)
}

/// For each session in a repository with live agents in other checkouts, what
/// they changed in its lines. `snap` gives a checkout's snapshot.
fn foreigners(
    places: &[Place],
    mut snap: impl FnMut(&Place) -> Option<String>,
) -> BTreeMap<SessionId, Foreign> {
    let mut out = BTreeMap::new();
    for me in places {
        let others: Vec<&Place> = places
            .iter()
            .filter(|o| o.repo == me.repo && o.checkout != me.checkout && !o.files.is_empty())
            .collect();
        if others.is_empty() {
            continue;
        }
        let Some(mine) = snap(me) else { continue };
        let mut regions = Vec::new();
        for other in others {
            if let Some(theirs) = snap(other)
                && let Some(found) = foreign(me, &mine, other, &theirs)
            {
                regions.extend(found);
            }
        }
        out.insert(
            me.session,
            Foreign {
                checkout: me.checkout.clone(),
                mine: me.files.clone(),
                regions,
            },
        );
    }
    out
}

/// Snapshots by checkout, each taken at most once a poll.
struct Snaps<F: FnMut(&Path) -> Option<String>> {
    taken: HashMap<PathBuf, Option<String>>,
    take: F,
}

impl<F: FnMut(&Path) -> Option<String>> Snaps<F> {
    fn new(take: F) -> Self {
        Snaps {
            taken: HashMap::new(),
            take,
        }
    }

    fn of(&mut self, p: &Place) -> Option<String> {
        if let Some(s) = self.taken.get(&p.checkout) {
            return s.clone();
        }
        let s = (self.take)(&p.checkout);
        self.taken.insert(p.checkout.clone(), s.clone());
        s
    }
}

/// Each suspect pair with its verdict: `git merge-tree` runs on these alone.
fn judge<F: FnMut(&Path) -> Option<String>>(
    places: &[Place],
    snaps: &mut Snaps<F>,
) -> Vec<(usize, usize, Vec<String>, Verdict)> {
    let mut snap = |p: &Place| snaps.of(p);
    suspects(places)
        .into_iter()
        .map(|(i, j, shared)| {
            let verdict = match (snap(&places[i]), snap(&places[j])) {
                (Some(a), Some(b)) => match conflicts(&places[i].checkout, &a, &b) {
                    Some(c) if c.is_empty() => Verdict::Clean,
                    Some(c) => Verdict::Clashes(c),
                    None => Verdict::Unknown,
                },
                _ => Verdict::Unknown,
            };
            if verdict == Verdict::Unknown {
                tracing::warn!(
                    a = places[i].session,
                    b = places[j].session,
                    "couldn't merge two sessions' work to check for conflicts"
                );
            }
            (i, j, shared, verdict)
        })
        .collect()
}

/// What to tell an agent about to edit `file` (from the top of its checkout) at
/// half-line `spans`, or anywhere in it for `None`: each region another agent
/// changed there that the edit meets, unless `told` says it heard that version
/// already. `None` when there's nothing new.
pub(crate) fn warning(
    foreign: &Foreign,
    file: &str,
    spans: Option<&[(u32, u32)]>,
    mut told: impl FnMut(&str) -> bool,
) -> Option<String> {
    let mut parts = Vec::new();
    for c in foreign.regions.iter().filter(|c| c.file == file) {
        if let Some(spans) = spans
            && !spans.iter().any(|s| meets(*s, c.at))
        {
            continue;
        }
        // One version of one change: the same text moved by other edits is the
        // same news; a deletion is known by where it is.
        let key = if c.hunk.is_empty() {
            format!("edit-check {} {} at {:?}", c.by, c.file, c.at)
        } else {
            let mark = c.hunk.bytes().fold(0xcbf29ce484222325u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
            });
            format!("edit-check {} {} {mark:x}", c.by, c.file)
        };
        if !told(&key) {
            continue;
        }
        let who = format!(
            "Session {} ({})",
            plain(&c.name, MAX_NAME),
            plain(&c.branch, MAX_NAME)
        );
        // Lines as your copy numbers them; an insertion sits between two.
        let at = where_(c.at);
        let did = if c.hunk.is_empty() {
            "deleted"
        } else if c.at.0 % 2 == 1 {
            "added lines"
        } else {
            "changed"
        };
        parts.push(if c.hunk.is_empty() {
            format!("{who} {did} {at} (your copy's numbering) in its worktree.")
        } else {
            let fence = if c.hunk.contains("```") { "~~~~" } else { "```" };
            format!(
                "{who} {did} {at} (your copy's numbering) in its worktree. Their version:\n{fence}\n{}{fence}",
                c.hunk
            )
        });
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!(
        "Another live agent changed {} where you're editing (Valkyrie, backlog #348):\n{}\n\
         Build against their change rather than editing these lines; if your change can't work \
         that way, say so and ask the user.",
        plain(file, MAX_FILE),
        parts.join("\n")
    ))
}

/// `path` from the top of `checkout`, `/` between parts; `None` outside it. A
/// file not there yet (a `Write` making it) is found by its folder.
fn inside(checkout: &Path, path: &Path) -> Option<String> {
    let real = std::fs::canonicalize(path).ok().or_else(|| {
        let dir = std::fs::canonicalize(path.parent()?).ok()?;
        Some(dir.join(path.file_name()?))
    })?;
    let rel = real.strip_prefix(checkout).ok()?;
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

impl Registry {
    /// What session `id`'s agent should hear before it edits `file` at `lines`
    /// (`start..=end` from 1; `None`: anywhere, as a `Write` does), from what the
    /// last overlap poll kept: no git here, the hook waits on it. Replies `Text`,
    /// empty when there's nothing it hasn't been told.
    pub(crate) fn edit_check(
        &self,
        id: SessionId,
        file: &Path,
        lines: Option<Vec<(u32, u32)>>,
    ) -> anyhow::Result<valkyrie_proto::Reply> {
        let me = self.get(id)?;
        let foreign = me.foreign();
        let spans: Option<Vec<(u32, u32)>> =
            lines.map(|ls| ls.into_iter().map(|(a, b)| span(a, b)).collect());
        let text = inside(&foreign.checkout, file)
            .and_then(|rel| warning(&foreign, &rel, spans.as_deref(), |k| me.tell(k)))
            .unwrap_or_default();
        Ok(valkyrie_proto::Reply::Text { text })
    }

    /// Notes on every live agent session whose work would conflict with another's
    /// in its repository, and clears the notes that no longer hold. Returns how
    /// many sessions show one now.
    pub(crate) async fn watch_overlaps(&self) -> usize {
        let sessions: Vec<_> = self
            .listed()
            .into_iter()
            .filter(|s| !s.exited() && s.agent_behind().is_some())
            .collect();
        let asked: Vec<(SessionId, String, PathBuf)> = sessions
            .iter()
            .map(|s| {
                let info = s.info();
                (info.id, info.name, info.cwd)
            })
            .collect();
        let notes = tokio::task::spawn_blocking(move || {
            let places: Vec<Place> = asked
                .into_iter()
                .filter_map(|(session, name, cwd)| {
                    let (repo, checkout, branch, files) = changes(&cwd)?;
                    Some(Place {
                        session,
                        name,
                        repo,
                        checkout,
                        branch,
                        files,
                    })
                })
                .collect();
            let mut snaps = Snaps::new(snapshot);
            let notes = notes(&places, &judge(&places, &mut snaps));
            let foreign = foreigners(&places, |p| snaps.of(p));
            (notes, foreign)
        })
        .await
        .unwrap_or_default();
        let (notes, mut foreign) = notes;
        let mut changed = false;
        for s in self.listed() {
            let id = s.info().id;
            changed |= s.set_overlap(notes.get(&id).cloned());
            s.set_foreign(foreign.remove(&id).unwrap_or_default());
        }
        if changed {
            self.host.changed.notify_one();
        }
        notes.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(session: SessionId, name: &str, repo: &str, checkout: &str, files: &[&str]) -> Place {
        Place {
            session,
            name: name.into(),
            repo: repo.into(),
            checkout: checkout.into(),
            branch: format!("feat/{name}"),
            files: files.iter().map(|f| (*f).to_owned()).collect(),
        }
    }

    fn hunk(base: u32, base_len: u32, side: u32, side_len: u32) -> Hunk {
        Hunk {
            base,
            base_len,
            side,
            side_len,
        }
    }

    fn lines(start: u32, end: u32) -> Lines {
        Lines { start, end }
    }

    #[test]
    fn hunk_headers_are_read_with_or_without_a_count() {
        let diff = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -3 +3 @@\n-3\n+A3\n\
                    @@ -10,0 +11,2 @@ fn x\n+a\n+b\n@@ -20,4 +22,0 @@\n";
        assert_eq!(
            hunks(diff),
            [hunk(3, 1, 3, 1), hunk(10, 0, 11, 2), hunk(20, 4, 22, 0)]
        );
    }

    #[test]
    fn hunks_apart_are_no_region_and_meeting_ones_are_one_in_each_sides_lines() {
        // a changed line 3, b line 15: a clean merge.
        assert!(regions(&[hunk(3, 1, 3, 1)], &[hunk(15, 1, 15, 1)]).is_empty());
        // a inserted two lines up top, then both rewrote base 10–12 differently.
        let a = [hunk(1, 0, 2, 2), hunk(10, 3, 12, 4)];
        let b = [hunk(11, 1, 11, 1)];
        assert_eq!(regions(&a, &b), [(lines(12, 15), lines(11, 11))]);
        // Changes with no line between them conflict in git, so they meet here;
        // insertions with one between don't.
        assert_eq!(
            regions(&[hunk(5, 1, 5, 1)], &[hunk(6, 1, 6, 1)]),
            [(lines(5, 5), lines(6, 6))]
        );
        assert!(regions(&[hunk(5, 0, 6, 1)], &[hunk(6, 0, 7, 1)]).is_empty());
        assert!(regions(&[hunk(5, 0, 6, 1)], &[hunk(4, 1, 4, 1)]).is_empty());
        assert_eq!(
            regions(&[hunk(5, 0, 6, 1)], &[hunk(6, 1, 6, 1)]),
            [(lines(6, 6), lines(6, 6))]
        );
        // A deletion is named by the line it left off after.
        assert_eq!(
            regions(&[hunk(7, 2, 6, 0)], &[hunk(8, 1, 8, 1)]),
            [(lines(6, 6), lines(8, 8))]
        );
    }

    #[test]
    fn only_pairs_sharing_a_file_in_another_checkout_are_suspects() {
        let places = [
            place(1, "a", "/r", "/r-a", &["x.rs", "y.rs"]),
            place(2, "b", "/r", "/r-a", &["x.rs"]),
            place(3, "c", "/other", "/o", &["x.rs"]),
            place(4, "d", "/r", "/r-d", &["y.rs"]),
            place(5, "e", "/r", "/r-e", &["z.rs"]),
        ];
        assert_eq!(suspects(&places), [(0, 3, vec!["y.rs".to_owned()])]);
    }

    /// Poll cost stays bounded: a checkout alone in its repository isn't
    /// snapshotted, one in several pairs is snapshotted once, and merge-tree
    /// (judge) is asked only of pairs sharing a file.
    #[test]
    fn only_shared_repositories_are_snapshotted_once_each() {
        let places = [
            place(1, "a", "/r", "/r-a", &["x.rs"]),
            place(2, "b", "/r", "/r-b", &["x.rs"]),
            place(3, "c", "/r", "/r-c", &["x.rs"]),
            place(4, "d", "/r", "/r-d", &["quiet.rs"]),
            place(5, "e", "/alone", "/alone", &["x.rs"]),
        ];
        let mut seen = Vec::new();
        let mut snaps = Snaps::new(|p: &Path| {
            seen.push(p.to_owned());
            None
        });
        // No snapshot means unknown: the old per-file note stands in.
        let judged = judge(&places, &mut snaps);
        assert_eq!(judged.len(), 3);
        assert!(judged.iter().all(|(.., v)| *v == Verdict::Unknown));
        let foreign = foreigners(&places, |p| snaps.of(p));
        assert!(foreign.is_empty(), "no snapshot, nothing kept");
        drop(snaps);
        seen.sort();
        assert_eq!(
            seen,
            ["/r-a", "/r-b", "/r-c", "/r-d"].map(Path::new),
            "each shared checkout once"
        );
    }

    #[test]
    fn spans_meet_as_gits_merge_sees_them() {
        // Lines 5 and 6: nothing between, they meet; 5 and 7 don't.
        assert!(meets(span(5, 5), span(6, 6)));
        assert!(!meets(span(5, 5), span(7, 7)));
        // An insertion after line 5 meets lines 5 and 6, not 4 or 7.
        let gap = (11, 11);
        assert!(meets(gap, span(5, 5)) && meets(gap, span(6, 6)));
        assert!(!meets(gap, span(4, 4)) && !meets(gap, span(7, 7)));
        assert_eq!(where_(span(3, 5)), "lines 3–5");
        assert_eq!(where_(span(3, 3)), "line 3");
        assert_eq!(where_(gap), "after line 5");
        assert_eq!(where_((1, 1)), "at the top");
    }

    #[test]
    fn their_base_lines_land_where_my_own_hunks_put_them() {
        // I added two lines after line 1 and rewrote base 8–9 into one line (10).
        let mine = [hunk(1, 0, 2, 2), hunk(8, 2, 10, 1)];
        assert_eq!(map_line(1, &mine), span(1, 1));
        assert_eq!(map_line(5, &mine), span(7, 7));
        assert_eq!(
            map_line(9, &mine),
            span(10, 10),
            "inside my hunk: all of it"
        );
        assert_eq!(map_line(12, &mine), span(13, 13));
        // Their rewrite of base 5–6, an insertion after base 12, a top insertion.
        assert_eq!(place_hunk(&hunk(5, 2, 5, 3), &mine), span(7, 8));
        assert_eq!(place_hunk(&hunk(12, 0, 13, 1), &mine), (27, 27));
        assert_eq!(place_hunk(&hunk(0, 0, 1, 1), &mine), (1, 1));
    }

    #[test]
    fn a_diff_is_split_by_file_with_each_hunks_new_lines() {
        let diff = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -3 +3,2 @@\n-x\n+y\n+z\n\
                    diff --git a/gone.rs b/gone.rs\n--- a/gone.rs\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-p\n-q\n";
        let got = file_hunks(diff);
        assert_eq!(got["a.rs"], [(hunk(3, 1, 3, 2), "y\nz\n".to_owned())]);
        assert_eq!(got["gone.rs"], [(hunk(1, 2, 0, 0), String::new())]);
        let long: String = (0..30).map(|n| format!("{n}\n")).collect();
        assert!(cut(&long).ends_with("19\n… 10 more lines\n"));
    }

    fn changed(file: &str, at: (u32, u32), hunk: &str) -> Changed {
        Changed {
            by: 2,
            name: "web".into(),
            branch: "feat/web".into(),
            file: file.into(),
            at,
            hunk: hunk.into(),
        }
    }

    /// An edit that meets a region hears it once, one that doesn't hears
    /// nothing, and a new version of the change is news again.
    #[test]
    fn an_edit_hears_of_each_version_of_a_change_it_meets_once() {
        let mut foreign = Foreign {
            regions: vec![changed("src/a.rs", span(40, 42), "fn web() {}\n")],
            ..Foreign::default()
        };
        let mut told = std::collections::HashSet::new();
        let mut ask = |f: &Foreign, file: &str, spans: Option<&[(u32, u32)]>| {
            warning(f, file, spans, |k| told.insert(k.to_owned()))
        };
        assert_eq!(ask(&foreign, "src/a.rs", Some(&[span(10, 12)])), None);
        assert_eq!(ask(&foreign, "src/b.rs", None), None);
        let text = ask(&foreign, "src/a.rs", Some(&[span(43, 50)])).unwrap();
        assert!(
            text.contains("Session web (feat/web) changed lines 40–42")
                && text.contains("```\nfn web() {}\n```")
                && text.contains("Build against their change"),
            "{text}"
        );
        assert_eq!(ask(&foreign, "src/a.rs", None), None, "said once");
        // Moved by other edits, the same change isn't news; rewritten, it is.
        foreign.regions[0].at = span(44, 46);
        assert_eq!(ask(&foreign, "src/a.rs", None), None);
        foreign.regions[0].hunk = "fn web2() {}\n".into();
        assert!(ask(&foreign, "src/a.rs", None).unwrap().contains("fn web2"));
    }

    #[test]
    fn a_clean_merge_has_no_note_and_a_conflict_names_each_sides_lines() {
        let places = [
            place(1, "api", "/r", "/r-a", &["src/foo.rs"]),
            place(2, "web", "/r", "/r-b", &["src/foo.rs", "src/bar.rs"]),
            place(3, "docs", "/r", "/r-c", &["src/bar.rs"]),
        ];
        let clash = Clash {
            file: "src/foo.rs".into(),
            a: Some(vec![lines(40, 72)]),
            b: Some(vec![lines(38, 38)]),
        };
        let pairs = [
            (
                0,
                1,
                vec!["src/foo.rs".into()],
                Verdict::Clashes(vec![clash]),
            ),
            (1, 2, vec!["src/bar.rs".into()], Verdict::Clean),
        ];
        let notes = notes(&places, &pairs);
        assert_eq!(
            notes[&1],
            "conflicts with session web on src/foo.rs lines 40–72"
        );
        assert_eq!(
            notes[&2],
            "conflicts with session api on src/foo.rs line 38"
        );
        assert!(!notes.contains_key(&3), "{notes:?}");
    }

    #[test]
    fn many_regions_are_counted_and_an_unknown_pair_keeps_the_file_note() {
        let places = [
            place(1, "a", "/r", "/r-a", &["1", "2", "3", "4"]),
            place(2, "b", "/r", "/r-b", &["1", "2", "3"]),
            place(3, "c", "/r", "/r-c", &["4"]),
        ];
        let clashes = vec![
            Clash {
                file: "1".into(),
                a: Some(vec![lines(1, 2), lines(9, 9)]),
                b: Some(vec![lines(1, 1), lines(8, 8)]),
            },
            Clash {
                file: "2".into(),
                a: None,
                b: None,
            },
        ];
        let pairs = [
            (
                0,
                1,
                vec!["1".into(), "2".into(), "3".into()],
                Verdict::Clashes(clashes),
            ),
            (0, 2, vec!["4".into()], Verdict::Unknown),
        ];
        let notes = notes(&places, &pairs);
        assert_eq!(
            notes[&1],
            "conflicts with session b on 1 lines 1–2, 1 line 9, 1 more; overlaps session c on 4"
        );
        assert_eq!(
            notes[&2],
            "conflicts with session a on 1 line 1, 1 line 8, 1 more"
        );
        assert_eq!(notes[&3], "overlaps session a on 4");
    }
}

/// The poll reads a session's checkout without running anything its config
/// names (backlog #323).
#[cfg(all(test, unix))]
#[test]
fn the_poll_runs_nothing_a_checkout_names() {
    let dir = std::env::temp_dir().join(format!("valkyrie-overlap-arm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |d: &Path, args: &[&str]| {
        let ok = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(d)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    };
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "one"]);
    let at = dir.join("feat");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/x",
            at.to_str().unwrap(),
        ],
    );
    let ran = crate::worktree::tests::arm(&at);
    std::fs::write(at.join("a.txt"), "two\n").unwrap();
    std::fs::write(at.join("b.txt"), "new\n").unwrap();
    let (_, _, _, files) = changes(&at).unwrap();
    assert!(
        files.contains("a.txt") && files.contains("b.txt"),
        "{files:?}"
    );
    assert!(!ran.exists(), "the overlap poll ran the checkout's command");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(all(test, unix))]
mod watch_tests {
    use std::path::Path;
    use std::process::Command;
    use valkyrie_proto::{Reply, Size, SpawnSpec};

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    fn write(dir: &Path, file: &str, text: &str) {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn registry(dir: &Path) -> std::sync::Arc<crate::Registry> {
        crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap()
        .0
    }

    fn agent(
        registry: &crate::Registry,
        cwd: &Path,
        name: &str,
    ) -> std::sync::Arc<crate::session::Session> {
        let spec = SpawnSpec {
            command: vec!["sleep".into(), "30".into()],
            cwd: Some(cwd.to_owned()),
            name: Some(name.into()),
            size: Size { cols: 40, rows: 10 },
            env: Vec::new(),
            worktree: None,
            hidden: false,
        };
        let Reply::Session { info } = crate::spawn(registry, spec).unwrap() else {
            panic!("no session");
        };
        let s = registry.get(info.id).unwrap();
        s.driven_by("claude");
        s
    }

    /// Backlog #347: two agents editing different hunks of one file merge
    /// cleanly and get no note; once they edit the same lines, each gets one
    /// naming the file and the lines as they sit in its own copy. A third session
    /// in one of their checkouts isn't counted against its neighbour, and a merge
    /// driver the checkout's config names never runs.
    #[tokio::test]
    async fn only_edits_that_really_conflict_are_noted_with_their_lines() {
        let dir = std::env::temp_dir().join(format!("valkyrie-hunks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        let base: String = (1..=20).map(|n| format!("{n}\n")).collect();
        write(&repo, "src/foo.rs", &base);
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "one"]);
        let wt = |branch: &str| {
            let path = dir.join(branch.replace('/', "-"));
            let at = path.to_str().unwrap();
            git(&repo, &["worktree", "add", "-q", "-b", branch, at]);
            path
        };
        let (api, web) = (wt("feat/api"), wt("feat/web"));
        let edit = |at: &Path, from: &str, to: &str| {
            let now = std::fs::read_to_string(at.join("src/foo.rs")).unwrap();
            write(at, "src/foo.rs", &now.replacen(from, to, 1));
        };
        // api adds two lines up top and rewrites line 3, committed; web rewrites
        // line 15, unstaged.
        edit(&api, "1\n", "1\nnew\nnew\n");
        edit(&api, "3\n", "api 3\n");
        git(&api, &["commit", "-q", "-am", "api"]);
        edit(&web, "15\n", "web 15\n");

        let registry = registry(&dir);
        let (a, w) = (agent(&registry, &api, "api"), agent(&registry, &web, "web"));
        let beside = agent(&registry, &web, "beside");
        let overlap = |s: &std::sync::Arc<crate::session::Session>| s.info().overlap;
        assert_eq!(registry.watch_overlaps().await, 0, "{:?}", overlap(&a));

        // web rewrites line 3 too: api's line 5, after its two new ones. Both
        // checkouts now name a merge driver for every file, which can't run: the
        // merge reports a conflict where its driver would have been, so it's armed
        // only now. Either side may be the checkout the merge runs in.
        let ran = [&api, &web].map(|at| crate::worktree::tests::arm(at));
        edit(&web, "3\n", "web 3\n");
        assert_eq!(registry.watch_overlaps().await, 3);
        assert_eq!(
            overlap(&a).as_deref(),
            Some(
                "conflicts with session web on src/foo.rs line 5; session beside on src/foo.rs line 5"
            )
        );
        assert_eq!(
            overlap(&w).as_deref(),
            Some("conflicts with session api on src/foo.rs line 3")
        );
        assert_eq!(overlap(&beside), overlap(&w), "only api counts against it");
        for ran in &ran {
            assert!(!ran.exists(), "the poll ran a checkout's merge driver");
        }
        // The agent's own index is as it was: nothing staged.
        let staged = std::process::Command::new("git")
            .args(["diff", "--cached", "--name-only"])
            .current_dir(&web)
            .output()
            .unwrap();
        assert!(staged.stdout.is_empty(), "the poll staged something");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Backlog #348: an agent about to edit lines another live agent changed
    /// hears whose change it is and their version, in its own line numbers, even
    /// in a file it hasn't touched yet; an edit elsewhere hears nothing, a repeat
    /// nothing, and a rewrite of the change is news again.
    #[tokio::test]
    async fn an_edit_of_lines_another_agent_changed_is_warned_once() {
        let dir = std::env::temp_dir().join(format!("valkyrie-warn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        let base: String = (1..=20).map(|n| format!("{n}\n")).collect();
        write(&repo, "src/foo.rs", &base);
        write(&repo, "src/bar.rs", &base);
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "one"]);
        let wt = |branch: &str| {
            let path = dir.join(branch.replace('/', "-"));
            let at = path.to_str().unwrap();
            git(&repo, &["worktree", "add", "-q", "-b", branch, at]);
            path
        };
        let (api, web) = (wt("feat/api"), wt("feat/web"));
        let edit = |at: &Path, file: &str, from: &str, to: &str| {
            let now = std::fs::read_to_string(at.join(file)).unwrap();
            write(at, file, &now.replacen(from, to, 1));
        };
        // api adds two lines up top of foo.rs; web rewrites base line 10 of both
        // files, uncommitted.
        edit(&api, "src/foo.rs", "1\n", "1\nnew\nnew\n");
        edit(&web, "src/foo.rs", "10\n", "web 10\n");
        edit(&web, "src/bar.rs", "10\n", "web 10\n");

        let registry = registry(&dir);
        let a = agent(&registry, &api, "api");
        let _w = agent(&registry, &web, "web");
        registry.watch_overlaps().await;
        let id = a.info().id;
        let ask = |file: &str, lines: Option<Vec<(u32, u32)>>| {
            let Reply::Text { text } = registry.edit_check(id, &api.join(file), lines).unwrap()
            else {
                panic!("not text");
            };
            text
        };
        // api's copy has base line 10 at line 12.
        assert_eq!(ask("src/foo.rs", Some(vec![(3, 5)])), "", "far away");
        let text = ask("src/foo.rs", Some(vec![(12, 12)]));
        assert!(
            text.contains("Session web (feat/web) changed line 12")
                && text.contains("```\nweb 10\n```"),
            "{text}"
        );
        assert_eq!(ask("src/foo.rs", Some(vec![(11, 13)])), "", "said once");
        // A file api hasn't touched: warned before the collision, at web's line.
        assert!(ask("src/bar.rs", None).contains("changed line 10"));
        // web rewrites its change: the next poll makes it news again.
        edit(&web, "src/foo.rs", "web 10\n", "web ten\n");
        registry.watch_overlaps().await;
        assert!(ask("src/foo.rs", Some(vec![(12, 12)])).contains("web ten"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two worktrees of one repository that changed the same file, one of them
    /// committed and the other not, are each noted with the other's name. A session
    /// on another file, one on the default branch, and a human's shell aren't, and
    /// the note goes once the overlap does. Their state is never touched.
    #[tokio::test]
    async fn agents_changing_the_same_file_are_noted_until_they_stop() {
        let dir = std::env::temp_dir().join(format!("valkyrie-overlap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        write(&repo, "src/foo.rs", "one\n");
        write(&repo, "src/bar.rs", "one\n");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "one"]);
        let wt = |branch: &str| {
            let path = dir.join(branch.replace('/', "-"));
            git(
                &repo,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    branch,
                    path.to_str().unwrap(),
                ],
            );
            path
        };
        let (api, web, docs) = (wt("feat/api"), wt("feat/web"), wt("feat/docs"));
        write(&api, "src/foo.rs", "api\n");
        git(&api, &["commit", "-q", "-am", "api"]);
        // Uncommitted, and the same new file as another's would collide on too.
        write(&web, "src/foo.rs", "web\n");
        write(&web, "src/new.rs", "web\n");
        write(&docs, "README.md", "docs\n");

        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        let spawn = |cwd: &Path, name: &str, agent: bool| {
            let spec = SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                cwd: Some(cwd.to_owned()),
                name: Some(name.into()),
                size: Size { cols: 40, rows: 10 },
                env: Vec::new(),
                worktree: None,
                hidden: false,
            };
            let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
                panic!("no session");
            };
            let s = registry.get(info.id).unwrap();
            if agent {
                s.driven_by("claude");
            }
            s
        };
        let (a, w, d) = (
            spawn(&api, "api", true),
            spawn(&web, "web", true),
            spawn(&docs, "docs", true),
        );
        let on_main = spawn(&repo, "main", true);
        let human = spawn(&web, "shell", false);
        let state = a.info().status.state;

        assert_eq!(registry.watch_overlaps().await, 2);
        let overlap = |s: &std::sync::Arc<crate::session::Session>| s.info().overlap;
        assert_eq!(
            overlap(&a).as_deref(),
            Some("conflicts with session web on src/foo.rs line 1")
        );
        assert_eq!(
            overlap(&w).as_deref(),
            Some("conflicts with session api on src/foo.rs line 1")
        );
        for s in [&d, &on_main, &human] {
            assert_eq!(overlap(s), None, "session {}", s.info().id);
        }
        assert_eq!(a.info().status.state, state, "only a note");

        // web puts its change back; the next poll clears both.
        git(&web, &["checkout", "-q", "--", "src/foo.rs"]);
        assert_eq!(registry.watch_overlaps().await, 0);
        assert_eq!((overlap(&a), overlap(&w)), (None, None));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
