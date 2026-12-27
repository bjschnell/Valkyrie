//! The supervisor's watch on live agents whose edits would conflict (ADR-0019 §1,
//! backlogs #107 and #347). Two agents in separate worktrees of one repository
//! only find out when one's pull request conflicts, so each poll compares what
//! they changed and notes each agent of a pair whose work wouldn't merge:
//! "⇄ untangling src/foo.rs lines 40–72 with #3 api", shown beside its state.
//! It types nothing into an agent.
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
//! Each file a pair conflicts on gets one owner when the conflict opens
//! (backlog #349), by rule, never by the agents talking it out: an open pull
//! request beats none; then whoever changed the file first (its first commit's
//! author date, or the poll that first saw it changed); then the lower session
//! number. The owner hears nothing and its edit warnings about those lines go
//! quiet; the other agent is told on its next prompt to build on the owner's
//! version or keep out of those lines, and to ask the user if it can't. It's over
//! once a later poll merges the two snapshots cleanly, one side's change lands
//! with its pull request, or one session ends; that leaves an `untangled` line in both event logs and a record in
//! the repository's `supervisor.jsonl`.
//!
//! One that won't settle goes to the user (backlog #350): still conflicting
//! after [`ESCALATE_TURNS`] of the non-owner's turns, or its agent says it
//! can't work around the owner's lines (`valk untangle`). The non-owner is
//! flagged once it rests, both versions side by side, and the user picks:
//! reassign the owner, fold its work into the owner's, or let both run until
//! their pull requests meet ([`Registry::untangle_step`]). A conflict that's
//! over takes its flag back, and the session rests as before (backlog #619).
//!
//! The same poll lays contract tripwires (backlog #351, [`crate::contract`]):
//! new calls on one agent's branch to a definition another is changing, which
//! merge cleanly and still break the build.
//!
//! A poll of `git diff <merge-base>` reads what a merge would collide on, in any
//! worktree, committed or not. A file watch would need a watcher per worktree,
//! ignores for build output, and a diff afterwards anyway to learn what differs
//! from the base.

use crate::Registry;
use crate::activity::plain;
use crate::lock::Locked;
use crate::work;
use crate::worktree::{GIT_TIMEOUT, git_out, git_raw};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use valkyrie_context::git::Git;
use valkyrie_context::project;
use valkyrie_proto::{SessionId, StepAction};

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
    /// Where its branch left the default one.
    fork: String,
    files: BTreeSet<String>,
    /// Its branch's pull request merged: `files` leaves out what landed with it.
    landed: bool,
}

/// Leaves out of `p` what merged with its pull request at commit `head`: only
/// what the checkout changed since can still conflict (backlog #619). A squash
/// merge, or a default branch not fetched since, doesn't show in the history
/// `changes` reads. Nothing when the branch doesn't hold `head`.
fn land(p: &mut Place, head: &str) {
    if git_out(&p.checkout, &["merge-base", "--is-ancestor", head, "HEAD"]).is_err() {
        return;
    }
    let args = ["diff", "--name-only", "--no-renames", "-z", head];
    let untracked = ["ls-files", "--others", "--exclude-standard", "-z"];
    let (Ok(since), Ok(new)) = (
        git_raw(&p.checkout, &args),
        git_raw(&p.checkout, &untracked),
    ) else {
        return;
    };
    let since: BTreeSet<&str> = since.split('\0').chain(new.split('\0')).collect();
    p.files.retain(|f| since.contains(f.as_str()));
    p.landed = true;
}

/// Session `session`'s place, from its `cwd`, and what differs there from the
/// default branch: files changed since the branch left it (committed, staged or not) and files git doesn't track yet.
/// `None` outside git, on a detached head, on the default branch itself (its work
/// has no pull request to conflict) or when there's no base to compare with.
fn changes(cwd: &Path, session: SessionId, name: String) -> Option<Place> {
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
    Some(Place {
        session,
        name,
        repo: project::root(cwd),
        checkout,
        branch,
        fork,
        files,
        landed: false,
    })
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
            // Raw names: git quotes one with non-ASCII bytes or a tab.
            "-z",
            a,
            b,
        ])
        .ok()?;
    let files: BTreeSet<String> = match code {
        Some(0) => return Some(Vec::new()),
        // The tree, then each conflicted file (once per stage), NUL-ended.
        Some(1) => out
            .split(|&b| b == 0)
            .skip(1)
            .filter(|l| !l.is_empty())
            .map(|l| String::from_utf8_lossy(l).into_owned())
            .collect(),
        _ => return None,
    };
    let base = String::from_utf8_lossy(&git.run(&["merge-base", a, b]).ok()?)
        .trim()
        .to_owned();
    // A file's name is a path, not a pathspec: `:!a` isn't "all but a".
    let git = git.with_env("GIT_LITERAL_PATHSPECS", "1");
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
/// `pairs` is `suspects` with each pair's verdict; `tangles` says who owns each
/// conflicting file.
fn notes(
    places: &[Place],
    pairs: &[(usize, usize, Vec<String>, Verdict)],
    tangles: &Tangles,
) -> BTreeMap<SessionId, String> {
    let mut untangling: BTreeMap<SessionId, Vec<String>> = BTreeMap::new();
    let mut overlaps: BTreeMap<SessionId, Vec<String>> = BTreeMap::new();
    for (i, j, shared, verdict) in pairs {
        for (me, other, mine) in [(*i, *j, true), (*j, *i, false)] {
            let (session, with) = (places[me].session, places[other].session);
            let name = plain(&places[other].name, MAX_NAME);
            match verdict {
                Verdict::Clean => {}
                Verdict::Unknown => {
                    let files = shared.iter().map(|f| plain(f, MAX_FILE)).collect();
                    overlaps
                        .entry(session)
                        .or_default()
                        .push(format!("session {name} on {}", listed(files)));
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
                    let owners: BTreeSet<SessionId> = clashes
                        .iter()
                        .filter_map(|c| tangles.get(&tangle_key(session, with, &c.file)))
                        .map(|t| t.owner)
                        .collect();
                    let owns = match owners.iter().next() {
                        _ if owners.len() > 1 => " (owners split by file)".to_owned(),
                        Some(o) if *o == session => " (this one owns it)".to_owned(),
                        Some(o) => format!(" (#{o} owns it)"),
                        None => String::new(),
                    };
                    // The user let both carry on to their pull requests (#350).
                    let left = clashes
                        .iter()
                        .filter_map(|c| tangles.get(&tangle_key(session, with, &c.file)))
                        .any(|t| t.choice == Some(StepAction::Leave));
                    let left = if left { ", left for the PRs" } else { "" };
                    untangling.entry(session).or_default().push(format!(
                        "{} with #{with} {name}{owns}{left}",
                        listed(regions)
                    ));
                }
            }
        }
    }
    let mut out = BTreeMap::new();
    for p in places {
        let mut parts = Vec::new();
        if let Some(c) = untangling.get(&p.session) {
            parts.push(format!("⇄ untangling {}", c.join("; ")));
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

/// How a conflict's owner was picked (backlog #349): the first rule that tells
/// the two sessions apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Rule {
    /// One has an open pull request and the other doesn't.
    Pr,
    /// One changed the file first.
    First,
    /// The lower session number.
    Lower,
    /// The user made it the owner (backlog #350).
    User,
}

impl Rule {
    fn as_str(self) -> &'static str {
        match self {
            Rule::Pr => "open-pr",
            Rule::First => "first",
            Rule::Lower => "lower-number",
            Rule::User => "user",
        }
    }

    /// Why the owner owns it, said to the other agent.
    fn why(self) -> &'static str {
        match self {
            Rule::Pr => "it has an open pull request",
            Rule::First => "it changed the file first",
            Rule::Lower => {
                "neither has a pull request or changed it first, and its session number is lower"
            }
            Rule::User => "the user made it the owner",
        }
    }
}

/// Two live agents' work conflicting on one file, open until a poll merges
/// their snapshots cleanly. Its owner is picked once, when it opens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Tangle {
    pub owner: SessionId,
    pub rule: Rule,
    repo: PathBuf,
    /// Both sessions as they were when it opened: id, name, branch.
    sides: [(SessionId, String, String); 2],
    /// When it opened, in seconds.
    opened: u64,
    /// The other session's prompts then, for the turns it took.
    prompts: u64,
    /// Why it went to the user, once it did (backlog #350).
    escalated: Option<Escalation>,
    /// What the user chose for it last.
    choice: Option<StepAction>,
}

/// Why a conflict went to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Why {
    /// Still conflicting after [`ESCALATE_TURNS`] of the other agent's turns.
    Turns,
    /// The other agent said it can't work around the owner's lines.
    Stuck,
}

/// A conflict that went to the user's queue (backlog #350).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Escalation {
    why: Why,
    /// The agent's own line, for "stuck".
    said: Option<String>,
    /// The flag it raised on the other session, once that rested.
    seq: Option<u64>,
}

/// The other agent's turns a conflict may stay open before it goes to the
/// user (backlog #350). A setting or a learned policy can replace
/// it once `supervisor.jsonl` shows what works.
pub(crate) const ESCALATE_TURNS: u64 = 3;

impl Tangle {
    /// Whether it may still go to the user: not already, and the user didn't
    /// settle it by combining the work or letting both run.
    fn escalable(&self) -> bool {
        self.escalated.is_none()
            && !matches!(self.choice, Some(StepAction::Combine | StepAction::Leave))
    }

    /// The session that doesn't own it.
    fn other(&self) -> SessionId {
        if self.sides[0].0 == self.owner {
            self.sides[1].0
        } else {
            self.sides[0].0
        }
    }
}

/// Open conflicts by the pair's sessions, lower first, and the file.
pub(crate) type Tangles = BTreeMap<(SessionId, SessionId, String), Tangle>;

fn tangle_key(a: SessionId, b: SessionId, file: &str) -> (SessionId, SessionId, String) {
    (a.min(b), a.max(b), file.to_owned())
}

/// What the overlap poll keeps between polls for owning conflicts.
#[derive(Debug, Default)]
pub(crate) struct Untangling {
    pub tangles: Tangles,
    /// When a poll first saw each session's change to each file, in seconds.
    seen: HashMap<(SessionId, String), u64>,
}

/// An open conflict as it crosses an upgrade handoff: JSON has no tuple keys.
pub(crate) type SavedTangle = ((SessionId, SessionId, String), Tangle);

#[cfg(unix)]
impl Untangling {
    /// The open conflicts, for the next daemon image: the flags they raised
    /// cross with their sessions, and only a conflict takes its flag back
    /// (backlog #627).
    pub fn save(&self) -> Vec<SavedTangle> {
        self.tangles
            .iter()
            .map(|(k, t)| (k.clone(), t.clone()))
            .collect()
    }

    pub fn restore(&mut self, saved: Vec<SavedTangle>) {
        self.tangles = saved.into_iter().collect();
    }
}

/// A conflict that's over: its pair merges cleanly ("resolved") or one of its
/// sessions ended ("ended").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Closed {
    pub file: String,
    pub tangle: Tangle,
    pub outcome: &'static str,
    /// The non-owner's prompts while it was open, when known.
    pub turns: Option<u64>,
}

/// When the earliest commit since `p`'s branch left the default one that
/// changed `file` was written (its author date, which a rebase keeps), in
/// seconds; `None` when none did (it's uncommitted) or git fails.
fn first_commit(p: &Place, file: &str) -> Option<u64> {
    let range = format!("{}..HEAD", p.fork);
    let out = Git::at(&p.checkout, GIT_TIMEOUT)
        .with_env("GIT_LITERAL_PATHSPECS", "1")
        .run(&["log", "--format=%at", "--no-renames", &range, "--", file])
        .ok()?;
    String::from_utf8_lossy(&out)
        .lines()
        .last()?
        .trim()
        .parse()
        .ok()
}

/// Opens a tangle for each file a pair now conflicts on, with an owner picked by
/// rule, and closes those that are over. A pair git couldn't judge, or with a
/// session that's live but couldn't be read, keeps its tangles open: only a
/// clean merge resolves one. `live` is every live agent session; `open_pr` each
/// repository's branches with an open PR; `began` when a place's first commit
/// changed a file; `prompts` each session's prompts so far; `now` in seconds.
#[allow(clippy::too_many_arguments)]
fn settle(
    u: &mut Untangling,
    places: &[Place],
    pairs: &[(usize, usize, Vec<String>, Verdict)],
    live: &BTreeSet<SessionId>,
    open_pr: &std::collections::HashSet<(PathBuf, String)>,
    mut began: impl FnMut(&Place, &str) -> Option<u64>,
    prompts: &HashMap<SessionId, u64>,
    now: u64,
) -> Vec<Closed> {
    let read: BTreeSet<SessionId> = places.iter().map(|p| p.session).collect();
    u.seen
        .retain(|(s, f), _| match places.iter().find(|p| p.session == *s) {
            Some(p) => p.files.contains(f),
            None => live.contains(s),
        });
    for p in places {
        for f in &p.files {
            u.seen.entry((p.session, f.clone())).or_insert(now);
        }
    }
    let mut held = BTreeSet::new();
    // Seen conflicting this poll, not just kept open for want of an answer.
    let mut clashing = BTreeSet::new();
    for (i, j, _, verdict) in pairs {
        let (a, b) = (&places[*i], &places[*j]);
        match verdict {
            Verdict::Clean => {}
            Verdict::Unknown => {
                let pair = (a.session.min(b.session), a.session.max(b.session));
                held.extend(u.tangles.keys().filter(|k| (k.0, k.1) == pair).cloned());
            }
            Verdict::Clashes(clashes) => {
                for c in clashes {
                    let key = tangle_key(a.session, b.session, &c.file);
                    held.insert(key.clone());
                    clashing.insert(key.clone());
                    if u.tangles.contains_key(&key) {
                        continue;
                    }
                    let has_pr = |p: &Place| open_pr.contains(&(p.repo.clone(), p.branch.clone()));
                    let mut when = |p: &Place| {
                        let seen = u.seen.get(&(p.session, c.file.clone())).copied();
                        [seen, began(p, &c.file)].into_iter().flatten().min()
                    };
                    let (owner, rule) = if has_pr(a) != has_pr(b) {
                        (if has_pr(a) { a } else { b }, Rule::Pr)
                    } else {
                        match (when(a), when(b)) {
                            (Some(x), Some(y)) if x != y => {
                                (if x < y { a } else { b }, Rule::First)
                            }
                            _ => (if a.session < b.session { a } else { b }, Rule::Lower),
                        }
                    };
                    let other = if owner.session == a.session { b } else { a };
                    let mut sides = [a, b].map(|p| (p.session, p.name.clone(), p.branch.clone()));
                    sides.sort();
                    u.tangles.insert(
                        key,
                        Tangle {
                            owner: owner.session,
                            rule,
                            repo: a.repo.clone(),
                            sides,
                            opened: now,
                            prompts: prompts.get(&other.session).copied().unwrap_or(0),
                            escalated: None,
                            choice: None,
                        },
                    );
                }
            }
        }
    }
    // A live session the poll couldn't read can't be judged either way.
    for key in u.tangles.keys() {
        let unread = |s: &SessionId| live.contains(s) && !read.contains(s);
        if unread(&key.0) || unread(&key.1) {
            held.insert(key.clone());
        }
    }
    // Still conflicting after the other agent's turns: the user decides.
    for (key, t) in u.tangles.iter_mut() {
        let turns = prompts
            .get(&t.other())
            .map_or(0, |n| n.saturating_sub(t.prompts));
        if clashing.contains(key) && t.escalable() && turns >= ESCALATE_TURNS {
            t.escalated = Some(Escalation {
                why: Why::Turns,
                said: None,
                seq: None,
            });
        }
    }
    let over: Vec<_> = u
        .tangles
        .keys()
        .filter(|k| !held.contains(*k))
        .cloned()
        .collect();
    over.into_iter()
        .filter_map(|key| {
            let tangle = u.tangles.remove(&key)?;
            let ended = !live.contains(&key.0) || !live.contains(&key.1);
            let turns = prompts
                .get(&tangle.other())
                .map(|n| n.saturating_sub(tangle.prompts));
            Some(Closed {
                file: key.2,
                tangle,
                outcome: if ended { "ended" } else { "resolved" },
                turns,
            })
        })
        .collect()
}

/// Each session's side of the open conflicts it's in, for `Foreign::held`.
fn held_by(
    places: &[Place],
    pairs: &[(usize, usize, Vec<String>, Verdict)],
    tangles: &Tangles,
) -> BTreeMap<SessionId, Vec<Held>> {
    let mut out: BTreeMap<SessionId, Vec<Held>> = BTreeMap::new();
    for (i, j, _, verdict) in pairs {
        let Verdict::Clashes(clashes) = verdict else {
            continue;
        };
        for c in clashes {
            let (a, b) = (&places[*i], &places[*j]);
            let Some(t) = tangles.get(&tangle_key(a.session, b.session, &c.file)) else {
                continue;
            };
            for (me, other, lines) in [(a, b, &c.a), (b, a, &c.b)] {
                out.entry(me.session).or_default().push(Held {
                    with: other.session,
                    name: other.name.clone(),
                    branch: other.branch.clone(),
                    file: c.file.clone(),
                    owner: t.owner,
                    rule: t.rule,
                    opened: t.opened,
                    lines: lines.clone().unwrap_or_default(),
                });
            }
        }
    }
    out
}

/// A conflict a session is in, as its agent hears of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Held {
    /// The other session.
    pub with: SessionId,
    pub name: String,
    pub branch: String,
    pub file: String,
    pub owner: SessionId,
    pub rule: Rule,
    pub opened: u64,
    /// The conflicting lines in this session's copy; empty when unknown.
    lines: Vec<Lines>,
}

/// "lines 3–5, line 9" for conflicting lines.
fn lines_text(lines: &[Lines]) -> String {
    lines
        .iter()
        .map(|l| region("", Some(*l)).trim_start().to_owned())
        .collect::<Vec<_>>()
        .join(", ")
}

/// What a session's agent is told, once per conflict, when it doesn't own one
/// it's in: who does and why, and to build on their version or keep out of
/// those lines. The owner hears nothing. `None` when there's nothing new.
pub(crate) fn instruction(foreign: &Foreign, mut told: impl FnMut(&str) -> bool) -> Option<String> {
    let parts: Vec<String> = foreign
        .held
        .iter()
        .filter(|h| h.owner == h.with)
        .filter(|h| {
            told(&format!(
                "untangle {} {} {} {}",
                h.with,
                h.file,
                h.opened,
                h.rule.as_str()
            ))
        })
        .map(|h| {
            let at = match h.lines.as_slice() {
                [] => String::new(),
                ls => format!(
                    " {}",
                    ls.iter()
                        .map(|l| region("", Some(*l)).trim_start().to_owned())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            };
            format!(
                "- {}{at} (your copy's numbering): session #{} {} ({}) owns it, because {}.",
                plain(&h.file, MAX_FILE),
                h.with,
                plain(&h.name, MAX_NAME),
                plain(&h.branch, MAX_NAME),
                h.rule.why()
            )
        })
        .collect();
    if parts.is_empty() {
        return None;
    }
    Some(format!(
        "Your uncommitted or unmerged work conflicts with another live agent's, which owns \
         these lines (Valkyrie, backlog #349):\n{}\n\
         Build on its version of those lines, or keep your change outside them; don't \
         overwrite its code. If your feature can't work without changing them, run `valk \
         untangle \"<one line on why>\"` and stop: the user decides, with both versions side \
         by side. Valkyrie checks the two merge cleanly again on its own.",
        parts.join("\n")
    ))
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
    pub me: SessionId,
    /// The session's checkout, which edited paths are taken from.
    pub checkout: PathBuf,
    /// The files it changed itself.
    pub mine: BTreeSet<String>,
    pub regions: Vec<Changed>,
    /// The open conflicts it's in, and who owns each (backlog #349).
    pub held: Vec<Held>,
    /// Definitions other live agents are changing that its branch adds uses of
    /// (backlog #351).
    pub tripwires: Vec<crate::contract::Tripwire>,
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
                me: me.session,
                checkout: me.checkout.clone(),
                mine: me.files.clone(),
                regions,
                held: Vec::new(),
                tripwires: Vec::new(),
            },
        );
    }
    out
}

/// Each session's tripwires (backlog #351): what its branch, as its snapshot
/// stands, adds uses of that another live agent's is changing. Read only in a
/// repository with live agents in two checkouts or more.
fn contract_wires(
    places: &[Place],
    mut snap: impl FnMut(&Place) -> Option<String>,
) -> BTreeMap<SessionId, Vec<crate::contract::Tripwire>> {
    let shared: Vec<&Place> = places
        .iter()
        .filter(|p| {
            !p.files.is_empty()
                && places
                    .iter()
                    .any(|o| o.repo == p.repo && o.checkout != p.checkout && !o.files.is_empty())
        })
        .collect();
    let deltas: Vec<(&Place, crate::contract::Delta)> = shared
        .into_iter()
        .filter_map(|p| {
            let to = snap(p)?;
            let out = Git::at(&p.checkout, GIT_TIMEOUT)
                .run(&[
                    "-c",
                    "core.quotePath=false",
                    "diff",
                    "-U0",
                    "--no-textconv",
                    "--no-ext-diff",
                    "--no-renames",
                    "--no-color",
                    &p.fork,
                    &to,
                ])
                .ok()?;
            let out = &out[..out.len().min(crate::contract::MAX_DIFF)];
            Some((p, crate::contract::delta(&String::from_utf8_lossy(out))))
        })
        .collect();
    let sides: Vec<crate::contract::Side> = deltas
        .iter()
        .map(|(p, d)| crate::contract::Side {
            session: p.session,
            name: &p.name,
            branch: &p.branch,
            repo: &p.repo,
            checkout: &p.checkout,
            delta: d,
        })
        .collect();
    crate::contract::tripwires(&sides)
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
                    Some(mut c) => {
                        // The snapshots hold what landed too: that's a conflict
                        // with the default branch now, not between these two.
                        for p in [&places[i], &places[j]].into_iter().filter(|p| p.landed) {
                            c.retain(|c| p.files.contains(&c.file));
                        }
                        if c.is_empty() {
                            Verdict::Clean
                        } else {
                            Verdict::Clashes(c)
                        }
                    }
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
        let owner = foreign
            .held
            .iter()
            .find(|h| h.with == c.by && h.file == c.file)
            .map(|h| (h.owner, h.rule));
        // The owner of a conflict carries on without a word (backlog #349).
        if owner.is_some_and(|(o, _)| o == foreign.me) {
            continue;
        }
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
        let owns = match owner {
            Some((_, rule)) => format!(" It owns these lines, because {}.", rule.why()),
            None => String::new(),
        };
        parts.push(if c.hunk.is_empty() {
            format!("{who} {did} {at} (your copy's numbering) in its worktree.{owns}")
        } else {
            let fence = if c.hunk.contains("```") { "~~~~" } else { "```" };
            format!(
                "{who} {did} {at} (your copy's numbering) in its worktree.{owns} Their version:\n{fence}\n{}{fence}",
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
        let mut text = inside(&foreign.checkout, file)
            .and_then(|rel| warning(&foreign, &rel, spans.as_deref(), |k| me.tell(k)))
            .unwrap_or_default();
        // A definition its new code relies on is changing elsewhere (#351):
        // heard on whichever comes first, an edit or a prompt.
        if let Some(says) = crate::contract::note(&foreign.tripwires, |k| me.tell(k)) {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&says);
        }
        Ok(valkyrie_proto::Reply::Text { text })
    }

    /// Notes on every live agent session whose work would conflict with another's
    /// in its repository, and clears the notes that no longer hold. Each conflict
    /// gets an owner by rule when it opens, and is logged when it's over (backlog
    /// #349). Returns how many sessions show a note now.
    pub(crate) async fn watch_overlaps(&self) -> usize {
        let all = self.listed();
        let sessions: Vec<_> = all
            .iter()
            .filter(|s| !s.exited() && s.agent_behind().is_some())
            .collect();
        let live: BTreeSet<SessionId> = sessions.iter().map(|s| s.info().id).collect();
        let prompts: HashMap<SessionId, u64> =
            all.iter().map(|s| (s.info().id, s.prompts())).collect();
        let asked: Vec<(SessionId, String, PathBuf)> = sessions
            .iter()
            .map(|s| {
                let info = s.info();
                (info.id, info.name, info.cwd)
            })
            .collect();
        let (open_pr, merged) = {
            let w = self.watching.locked();
            (w.open_branches(), w.merged_heads())
        };
        let now = crate::session::now_ms() / 1000;
        let polled = tokio::task::spawn_blocking(move || {
            let places: Vec<Place> = asked
                .into_iter()
                .filter_map(|(session, name, cwd)| {
                    let mut p = changes(&cwd, session, name)?;
                    if let Some(head) = merged.get(&(p.repo.clone(), p.branch.clone())) {
                        land(&mut p, head);
                    }
                    Some(p)
                })
                .collect();
            let mut snaps = Snaps::new(snapshot);
            let pairs = judge(&places, &mut snaps);
            // When each side of a conflict first committed to its file: the git
            // `settle` may want, read here rather than under the lock.
            let mut began = HashMap::new();
            for (i, j, _, verdict) in &pairs {
                if let Verdict::Clashes(clashes) = verdict {
                    for c in clashes {
                        for p in [&places[*i], &places[*j]] {
                            began.insert((p.session, c.file.clone()), first_commit(p, &c.file));
                        }
                    }
                }
            }
            let mut foreign = foreigners(&places, |p| snaps.of(p));
            for (id, wires) in contract_wires(&places, |p| snaps.of(p)) {
                if let Some(f) = foreign.get_mut(&id) {
                    f.tripwires = wires;
                }
            }
            (places, pairs, began, foreign)
        })
        .await;
        let Ok((places, pairs, began, mut foreign)) = polled else {
            return 0;
        };
        // Under the lock: a user's answer or an agent's `valk untangle` can't
        // land between reading the conflicts and writing them back.
        let (notes, closed) = {
            let mut u = self.untangling.locked();
            let closed = settle(
                &mut u,
                &places,
                &pairs,
                &live,
                &open_pr,
                |p, f| began.get(&(p.session, f.to_owned())).copied().flatten(),
                &prompts,
                now,
            );
            let notes = notes(&places, &pairs, &u.tangles);
            let mut held = held_by(&places, &pairs, &u.tangles);
            for (id, f) in foreign.iter_mut() {
                f.held = held.remove(id).unwrap_or_default();
            }
            (notes, closed)
        };
        let mut changed = false;
        for s in self.listed() {
            let id = s.info().id;
            changed |= s.set_overlap(notes.get(&id).cloned());
            s.set_foreign(foreign.remove(&id).unwrap_or_default());
        }
        for c in &closed {
            self.untangled(c, now);
            self.lower_flag(c);
        }
        self.raise_tangles();
        if changed {
            self.host.changed.notify_one();
        }
        notes.len()
    }

    /// Takes back the flag a conflict that's over raised, if its session still
    /// shows it (backlog #619). Another of that session's conflicts whose flag
    /// this one replaced is raised again by the next `raise_tangles`.
    fn lower_flag(&self, c: &Closed) {
        let Some(seq) = c.tangle.escalated.as_ref().and_then(|e| e.seq) else {
            return;
        };
        let other = c.tangle.other();
        if self.get(other).is_ok_and(|s| s.unflag(seq)) {
            self.reraise_tangles(other);
        }
    }

    /// Session `other`'s flag was taken back: any conflict whose flag that one had
    /// replaced is raised again by the next `raise_tangles`.
    pub(crate) fn reraise_tangles(&self, other: SessionId) {
        let mut u = self.untangling.locked();
        for t in u.tangles.values_mut().filter(|t| t.other() == other) {
            if let Some(esc) = &mut t.escalated {
                esc.seq = None;
            }
        }
    }

    /// Raises each conflict that went to the user on its non-owner, once that
    /// agent rests (backlog #350): it shows in the queue as blocked on it.
    fn raise_tangles(&self) {
        let mut u = self.untangling.locked();
        for (key, t) in u.tangles.iter_mut() {
            let other = t.other();
            let Some(esc) = t.escalated.as_mut().filter(|e| e.seq.is_none()) else {
                continue;
            };
            let Ok(s) = self.get(other) else { continue };
            let (owner, name) = t
                .sides
                .iter()
                .find(|s| s.0 == t.owner)
                .map(|s| (s.0, plain(&s.1, MAX_NAME)))
                .unwrap_or_default();
            let file = plain(&key.2, MAX_FILE);
            let reason = match esc.why {
                Why::Stuck => format!("can't work around #{owner} {name}'s lines in {file}"),
                Why::Turns => format!("conflict with #{owner} {name} on {file} won't settle"),
            };
            if let Some(seq) = s.flag_blocked(&reason) {
                esc.seq = Some(seq);
                s.log_step(serde_json::json!({
                    "untangle": "raised", "file": key.2, "owner": owner, "why": esc.why,
                }));
            }
        }
    }

    /// Session `id`'s agent says it can't work around lines another live agent
    /// owns (backlog #350, `valk untangle`): each open conflict it doesn't own
    /// goes to the user once it stops. Replies `Text`, what the agent is told.
    pub(crate) fn untangle(
        &self,
        id: SessionId,
        why: &str,
    ) -> anyhow::Result<valkyrie_proto::Reply> {
        self.get(id)?;
        let said = plain(why, 200);
        let mut found = Vec::new();
        for (key, t) in self.untangling.locked().tangles.iter_mut() {
            if t.other() != id || !t.escalable() {
                continue;
            }
            t.escalated = Some(Escalation {
                why: Why::Stuck,
                said: Some(said.clone()),
                seq: None,
            });
            found.push(plain(&key.2, MAX_FILE));
        }
        let text = if found.is_empty() {
            "No conflict here is waiting on you: no other live agent owns lines you changed \
             (or the user already decided it). Carry on."
                .to_owned()
        } else {
            self.raise_tangles();
            format!(
                "Put to the user, with both versions of {} side by side. Stop here and wait for \
                 their call; don't change those lines meanwhile.",
                found.join(", ")
            )
        };
        Ok(valkyrie_proto::Reply::Text { text })
    }

    /// The flag a session shows for a conflict that went to the user, with the
    /// choices and both sides' versions (backlog #350); `None` for any other.
    pub(crate) fn conflict_flag(
        &self,
        session: &crate::session::Session,
        id: SessionId,
    ) -> Option<valkyrie_proto::Flag> {
        let (seq, reason) = session.flag()?;
        let (key, t) = {
            let u = self.untangling.locked();
            let (k, t) = u.tangles.iter().find(|(_, t)| {
                t.other() == id && t.escalated.as_ref().and_then(|e| e.seq) == Some(seq)
            })?;
            (k.clone(), t.clone())
        };
        let owner = t.owner;
        let mine = session.foreign();
        let theirs = self.get(owner).map(|s| s.foreign()).unwrap_or_default();
        // A side's version, as the other side's poll kept it, and its lines.
        let side = |sid: SessionId, own: &Foreign, other: &Foreign| {
            let (name, branch) = t
                .sides
                .iter()
                .find(|s| s.0 == sid)
                .map(|s| (s.1.clone(), s.2.clone()))
                .unwrap_or_default();
            let with = if sid == owner { id } else { owner };
            let lines = own
                .held
                .iter()
                .find(|h| h.with == with && h.file == key.2)
                .map(|h| lines_text(&h.lines))
                .unwrap_or_default();
            let text = other
                .regions
                .iter()
                .filter(|c| c.by == sid && c.file == key.2)
                .map(|c| c.hunk.as_str())
                .collect::<Vec<_>>()
                .join("⋯\n");
            valkyrie_proto::ConflictSide {
                session: sid,
                name,
                branch,
                lines,
                text,
            }
        };
        let esc = t.escalated.as_ref()?;
        let owner_name = plain(&t.sides.iter().find(|s| s.0 == owner)?.1, MAX_NAME);
        let why = match &esc.said {
            Some(said) => format!("its agent says it can't work around them: “{said}”"),
            None => format!("still conflicting after {ESCALATE_TURNS} of its turns"),
        };
        Some(valkyrie_proto::Flag {
            reason,
            pr: String::new(),
            seq,
            step: Some(valkyrie_proto::Step {
                action: StepAction::Reassign,
                why: format!(
                    "#{owner} {owner_name} owns these lines because {}; {why}. Letting both run \
                     settles it when their pull requests meet",
                    t.rule.why()
                ),
                alt: Some(StepAction::Combine),
                held: None,
            }),
            working: false,
            conflict: Some(valkyrie_proto::Conflict {
                file: key.2.clone(),
                owner,
                sides: vec![side(owner, &theirs, &mine), side(id, &mine, &theirs)],
            }),
        })
    }

    /// The user's answer to a conflict that went to them, on the session it
    /// flagged at `seq` (backlog #350): `reassign` makes that session the owner,
    /// `combine` asks its agent to hand its work over to the owner's, `leave`
    /// lets both carry on until their pull requests meet. Each tells its agent
    /// with a fixed text; nothing commits, rebases or merges for it (ADR-0015).
    /// `None` when the flag isn't a conflict's.
    pub(crate) fn untangle_step(
        &self,
        id: SessionId,
        seq: u64,
        action: StepAction,
    ) -> anyhow::Result<Option<String>> {
        let session = self.get(id)?;
        let mut u = self.untangling.locked();
        let Some((key, t)) = u.tangles.iter_mut().find(|(_, t)| {
            t.other() == id && t.escalated.as_ref().and_then(|e| e.seq) == Some(seq)
        }) else {
            return Ok(None);
        };
        if session.flag().map(|(s, _)| s) != Some(seq) {
            anyhow::bail!("session {id} has moved on since: nothing to take");
        }
        // A shell an agent opened has nobody to tell: it can only be left.
        let agent = session.runs_agent();
        if !agent && action != StepAction::Leave {
            anyhow::bail!("no agent runs in session {id}");
        }
        let owner = t.owner;
        let (oname, obranch) = t
            .sides
            .iter()
            .find(|s| s.0 == owner)
            .map(|s| (plain(&s.1, MAX_NAME), plain(&s.2, MAX_NAME)))
            .unwrap_or_default();
        let mybranch = t
            .sides
            .iter()
            .find(|s| s.0 == id)
            .map(|s| plain(&s.2, MAX_NAME))
            .unwrap_or_default();
        let file = plain(&key.2, MAX_FILE);
        let (prompt, said) = match action {
            StepAction::Reassign => {
                t.owner = id;
                t.rule = Rule::User;
                t.prompts = self.get(owner).map(|s| s.prompts()).unwrap_or(0);
                (
                    format!(
                        "The user made this session the owner of the lines in {file} that \
                         conflict with session #{owner} {oname}'s work. Carry on with your \
                         change there; that agent is told to build around it."
                    ),
                    format!("made session {id} the owner of {file}"),
                )
            }
            StepAction::Combine => {
                if let Ok(o) = self.get(owner) {
                    o.merged_news(format!(
                        "The user wants session #{id}'s work (branch {mybranch}) folded into \
                         yours, because the two conflict in {file}. Once that agent has \
                         committed it, merge branch {mybranch} into your branch, keep what \
                         both changes need in {file}, and carry on with both (Valkyrie, \
                         backlog #350)."
                    ));
                }
                (
                    format!(
                        "The user wants your work folded into session #{owner} {oname}'s \
                         (branch {obranch}) instead of kept apart, because the two conflict \
                         in {file}. Commit what you have on your branch {mybranch}, stop \
                         changing {file}, and say what's left of your feature: that agent \
                         merges your branch in and carries it on."
                    ),
                    format!("asked session {id} to hand its work to session {owner}"),
                )
            }
            StepAction::Leave => (
                format!(
                    "The user decided both of you carry on: keep your change to {file}. The \
                     conflict with session #{owner} {oname}'s work gets settled when the pull \
                     requests meet."
                ),
                format!("left sessions {id} and {owner} to settle {file} at their pull requests"),
            ),
            other => anyhow::bail!("{} isn't offered for a conflict", other.as_str()),
        };
        t.choice = Some(action);
        t.escalated = None;
        let file_key = key.2.clone();
        drop(u);
        session.log_step(serde_json::json!({
            "untangle": action.as_str(), "file": file_key, "owner": owner,
        }));
        if agent {
            session.prompt(&prompt);
        }
        self.host.changed.notify_one();
        Ok(Some(said))
    }

    /// A conflict is over: a line in both sessions' event logs, and one in the
    /// repository's `supervisor.jsonl` to tune the rules with later.
    fn untangled(&self, c: &Closed, now: u64) {
        let t = &c.tangle;
        for (me, other) in [(&t.sides[0], &t.sides[1]), (&t.sides[1], &t.sides[0])] {
            if let Ok(s) = self.get(me.0) {
                s.log_untangled(serde_json::json!({
                    "text": format!("untangled {} with #{}", plain(&c.file, MAX_FILE), other.0),
                    "file": c.file,
                    "with": other.0,
                    "owner": t.owner,
                    "outcome": c.outcome,
                }));
            }
        }
        let side = |s: &(SessionId, String, String)| serde_json::json!({"id": s.0, "name": s.1, "branch": s.2});
        let record = serde_json::json!({
            "at": now,
            "opened": t.opened,
            "files": [c.file],
            "sessions": [side(&t.sides[0]), side(&t.sides[1])],
            "owner": t.owner,
            "rule": t.rule.as_str(),
            "turns": c.turns,
            "outcome": c.outcome,
            "escalated": t.escalated.as_ref().map(|e| e.why),
            "choice": t.choice.map(StepAction::as_str),
        });
        if let Err(e) = self.context.locked().record_conflict(&t.repo, &record, now) {
            tracing::warn!("couldn't log a conflict to supervisor.jsonl: {e:#}");
        }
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
            fork: "f0rk".into(),
            files: files.iter().map(|f| (*f).to_owned()).collect(),
            landed: false,
        }
    }

    fn clash(file: &str) -> Verdict {
        Verdict::Clashes(vec![Clash {
            file: file.into(),
            a: Some(vec![lines(3, 5)]),
            b: Some(vec![lines(4, 4)]),
        }])
    }

    /// One poll's `settle` of sessions 1 (api) and 2 (web) with `verdict`.
    fn poll(
        u: &mut Untangling,
        verdict: Verdict,
        live: &[SessionId],
        pr: Option<&str>,
        began: &[(SessionId, u64)],
        prompts: &[(SessionId, u64)],
        now: u64,
    ) -> Vec<Closed> {
        let places: Vec<Place> = [
            place(1, "api", "/r", "/r-a", &["f"]),
            place(2, "web", "/r", "/r-b", &["f"]),
        ]
        .into_iter()
        .filter(|p| live.contains(&p.session))
        .collect();
        let pairs = if places.len() == 2 {
            vec![(0, 1, vec!["f".to_owned()], verdict)]
        } else {
            Vec::new()
        };
        let open_pr = pr
            .map(|b| (PathBuf::from("/r"), b.to_owned()))
            .into_iter()
            .collect();
        settle(
            u,
            &places,
            &pairs,
            &live.iter().copied().collect(),
            &open_pr,
            |p, _| began.iter().find(|(s, _)| *s == p.session).map(|(_, t)| *t),
            &prompts.iter().copied().collect(),
            now,
        )
    }

    #[test]
    fn an_owner_is_picked_by_open_pr_then_first_change_then_number() {
        let owner = |pr: Option<&str>, began: &[(SessionId, u64)], seen: &[(SessionId, u64)]| {
            let mut u = Untangling::default();
            for (s, at) in seen {
                u.seen.insert((*s, "f".into()), *at);
            }
            assert!(poll(&mut u, clash("f"), &[1, 2], pr, began, &[], 100).is_empty());
            let t = &u.tangles[&tangle_key(1, 2, "f")];
            (t.owner, t.rule)
        };
        // web has a PR: it wins even though api changed the file first.
        assert_eq!(owner(Some("feat/web"), &[(1, 10)], &[]), (2, Rule::Pr));
        // No PR: whichever changed it first, by commit or by when a poll saw it.
        assert_eq!(owner(None, &[(2, 10)], &[]), (2, Rule::First));
        assert_eq!(owner(None, &[], &[(2, 50)]), (2, Rule::First));
        assert_eq!(owner(None, &[(2, 90)], &[(1, 50)]), (1, Rule::First));
        // Both PRs, or neither and seen together: the lower number.
        assert_eq!(owner(None, &[], &[]), (1, Rule::Lower));
    }

    #[test]
    fn a_conflict_keeps_its_owner_until_its_pair_merges_cleanly() {
        let mut u = Untangling::default();
        let key = tangle_key(1, 2, "f");
        let prompts = [(1, 7), (2, 3)];
        assert!(poll(&mut u, clash("f"), &[1, 2], None, &[], &prompts, 100).is_empty());
        assert_eq!(u.tangles[&key].owner, 1);
        // web opens a PR: the owner stays as picked.
        assert!(
            poll(
                &mut u,
                clash("f"),
                &[1, 2],
                Some("feat/web"),
                &[],
                &prompts,
                160
            )
            .is_empty()
        );
        assert_eq!(u.tangles[&key].owner, 1);
        // git couldn't tell, or web couldn't be read: not resolved on that.
        assert!(poll(&mut u, Verdict::Unknown, &[1, 2], None, &[], &prompts, 220).is_empty());
        let unread = settle(
            &mut u,
            &[place(1, "api", "/r", "/r-a", &["f"])],
            &[],
            &[1, 2].into_iter().collect(),
            &Default::default(),
            |_, _| None,
            &HashMap::new(),
            280,
        );
        assert!(unread.is_empty());
        // Clean: over, after web's 4 prompts since it opened.
        let closed = poll(
            &mut u,
            Verdict::Clean,
            &[1, 2],
            None,
            &[],
            &[(1, 9), (2, 7)],
            340,
        );
        assert_eq!(closed.len(), 1, "{closed:?}");
        assert_eq!(
            (closed[0].file.as_str(), closed[0].outcome, closed[0].turns),
            ("f", "resolved", Some(4))
        );
        assert!(u.tangles.is_empty());
        // Open again, then web's session ends: over, as ended.
        poll(&mut u, clash("f"), &[1, 2], None, &[], &prompts, 400);
        let closed = poll(&mut u, Verdict::Clean, &[1], None, &[], &[(1, 9)], 460);
        assert_eq!(
            (closed.len(), closed[0].outcome, closed[0].turns),
            (1, "ended", None)
        );
    }

    #[test]
    fn a_conflict_goes_to_the_user_after_the_other_agents_turns_unless_they_settled_it() {
        let mut u = Untangling::default();
        let key = tangle_key(1, 2, "f");
        let at = |n: u64| [(1, 0), (2, n)];
        poll(&mut u, clash("f"), &[1, 2], None, &[], &at(5), 100);
        assert_eq!(u.tangles[&key].other(), 2);
        poll(
            &mut u,
            clash("f"),
            &[1, 2],
            None,
            &[],
            &at(5 + ESCALATE_TURNS - 1),
            160,
        );
        assert_eq!(u.tangles[&key].escalated, None, "not yet");
        // git can't tell: not known to be still conflicting, so not yet.
        poll(
            &mut u,
            Verdict::Unknown,
            &[1, 2],
            None,
            &[],
            &at(5 + ESCALATE_TURNS),
            220,
        );
        assert_eq!(u.tangles[&key].escalated, None);
        poll(
            &mut u,
            clash("f"),
            &[1, 2],
            None,
            &[],
            &at(5 + ESCALATE_TURNS),
            250,
        );
        let esc = u.tangles[&key].escalated.clone().unwrap();
        assert_eq!((esc.why, esc.seq), (Why::Turns, None));
        // The user let both run: it doesn't go to them again.
        let t = u.tangles.get_mut(&key).unwrap();
        (t.escalated, t.choice) = (None, Some(StepAction::Leave));
        poll(&mut u, clash("f"), &[1, 2], None, &[], &at(50), 280);
        assert_eq!(u.tangles[&key].escalated, None);
        // A new owner the user picked can be escalated in turn.
        let t = u.tangles.get_mut(&key).unwrap();
        (t.owner, t.prompts, t.choice) = (2, 0, Some(StepAction::Reassign));
        poll(
            &mut u,
            clash("f"),
            &[1, 2],
            None,
            &[],
            &[(1, ESCALATE_TURNS), (2, 50)],
            340,
        );
        assert!(u.tangles[&key].escalated.is_some());
    }

    #[test]
    fn only_the_non_owner_is_told_and_once_per_conflict() {
        let held = |owner: SessionId, opened: u64| Held {
            with: 2,
            name: "web".into(),
            branch: "feat/web".into(),
            file: "src/a.rs".into(),
            owner,
            rule: Rule::Pr,
            opened,
            lines: vec![lines(3, 5)],
        };
        let mut told = std::collections::HashSet::new();
        let mut tell = |k: &str| told.insert(k.to_owned());
        let mut foreign = Foreign {
            me: 1,
            held: vec![held(1, 100)],
            ..Foreign::default()
        };
        assert_eq!(
            instruction(&foreign, &mut tell),
            None,
            "the owner hears nothing"
        );
        foreign.held = vec![held(2, 100)];
        let says = instruction(&foreign, &mut tell).unwrap();
        assert!(
            says.contains(
                "src/a.rs lines 3–5 (your copy's numbering): session #2 web (feat/web) owns it, \
                 because it has an open pull request."
            ) && says.contains("don't overwrite its code"),
            "{says}"
        );
        assert_eq!(instruction(&foreign, &mut tell), None, "said once");
        // The same files conflicting again later is news again.
        foreign.held = vec![held(2, 900)];
        assert!(instruction(&foreign, &mut tell).is_some());
    }

    #[test]
    fn an_edit_warning_is_kept_from_the_owner_and_names_it_to_the_other() {
        let held = |owner: SessionId| Held {
            with: 2,
            name: "web".into(),
            branch: "feat/web".into(),
            file: "src/a.rs".into(),
            owner,
            rule: Rule::First,
            opened: 1,
            lines: Vec::new(),
        };
        let mut foreign = Foreign {
            me: 1,
            regions: vec![changed("src/a.rs", span(3, 3), "fn web() {}\n")],
            held: vec![held(1)],
            ..Foreign::default()
        };
        assert_eq!(warning(&foreign, "src/a.rs", None, |_| true), None);
        foreign.held = vec![held(2)];
        let text = warning(&foreign, "src/a.rs", None, |_| true).unwrap();
        assert!(
            text.contains("It owns these lines, because it changed the file first."),
            "{text}"
        );
    }

    fn tangle(owner: SessionId, rule: Rule, a: SessionId, b: SessionId) -> Tangle {
        Tangle {
            owner,
            rule,
            repo: "/r".into(),
            sides: [a, b].map(|s| (s, format!("s{s}"), format!("feat/s{s}"))),
            opened: 100,
            prompts: 0,
            escalated: None,
            choice: None,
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
        let mut tangles = Tangles::new();
        let n = notes(&places, &pairs, &tangles);
        assert_eq!(n[&1], "⇄ untangling src/foo.rs lines 40–72 with #2 web");
        assert_eq!(n[&2], "⇄ untangling src/foo.rs line 38 with #1 api");
        // Once it has an owner, both say whose it is.
        tangles.insert(tangle_key(2, 1, "src/foo.rs"), tangle(2, Rule::Pr, 1, 2));
        let notes = notes(&places, &pairs, &tangles);
        assert_eq!(
            notes[&1],
            "⇄ untangling src/foo.rs lines 40–72 with #2 web (#2 owns it)"
        );
        assert_eq!(
            notes[&2],
            "⇄ untangling src/foo.rs line 38 with #1 api (this one owns it)"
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
        let mut tangles = Tangles::new();
        tangles.insert(tangle_key(1, 2, "1"), tangle(1, Rule::Lower, 1, 2));
        tangles.insert(tangle_key(1, 2, "2"), tangle(2, Rule::First, 1, 2));
        let notes = notes(&places, &pairs, &tangles);
        assert_eq!(
            notes[&1],
            "⇄ untangling 1 lines 1–2, 1 line 9, 1 more with #2 b (owners split by file); \
             overlaps session c on 4"
        );
        assert_eq!(
            notes[&2],
            "⇄ untangling 1 line 1, 1 line 8, 1 more with #1 a (owners split by file)"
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
    let files = changes(&at, 1, "x".into()).unwrap().files;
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
    use valkyrie_proto::{AgentState, Reply, Size, SpawnSpec, StepAction};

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
            ..Default::default()
        };
        let Reply::Session { info } = crate::spawn(registry, spec).unwrap() else {
            panic!("no session");
        };
        let s = registry.get(info.id).unwrap();
        s.as_agent("claude");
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
                "⇄ untangling src/foo.rs line 5 with #2 web (this one owns it); \
                 src/foo.rs line 5 with #3 beside (this one owns it)"
            )
        );
        assert_eq!(
            overlap(&w).as_deref(),
            Some("⇄ untangling src/foo.rs line 3 with #1 api (#1 owns it)")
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

    /// Backlog #394: a conflicting file's name is a path, not a pathspec, so
    /// one named like git's pathspec magic still gets its own lines.
    #[test]
    fn a_file_named_like_pathspec_magic_gets_its_own_lines() {
        let dir = std::env::temp_dir().join(format!("valkyrie-magic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        let base: String = (1..=9).map(|n| format!("{n}\n")).collect();
        write(&dir, ":!a", &base);
        write(&dir, "a", &base);
        write(&dir, "b", &base);
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", "one"]);
        let side = |branch: &str, line: &str| {
            git(&dir, &["checkout", "-q", "-b", branch, "main"]);
            write(&dir, ":!a", &base.replace("5\n", line));
            // `:!a` as a pathspec means every file but `a`: `b` too, which both
            // sides change alike, so it merges cleanly.
            write(&dir, "b", &base.replace("1\n", "same\n"));
            git(&dir, &["commit", "-q", "-am", branch]);
            let out = Command::new("git")
                .args(["rev-parse", "HEAD"])
                .current_dir(&dir)
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        let a = side("x", "x 5\n");
        let b = side("y", "y 5\n");
        use super::{Clash, Lines, conflicts};
        let found = conflicts(&dir, &a, &b).unwrap();
        let at = Some(vec![Lines { start: 5, end: 5 }]);
        assert_eq!(
            found,
            vec![Clash {
                file: ":!a".into(),
                a: at.clone(),
                b: at
            }]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Backlog #399: git quotes a name with non-ASCII bytes or a tab
    /// (`"\303\251.txt"`) unless asked for raw names, so such a file's conflict
    /// kept the escaped name and lost its lines.
    #[test]
    fn a_non_ascii_file_name_gets_its_own_lines() {
        let dir = std::env::temp_dir().join(format!("valkyrie-quoted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        let base: String = (1..=9).map(|n| format!("{n}\n")).collect();
        let names = ["é.txt", "tab\there"];
        for name in names {
            write(&dir, name, &base);
        }
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", "one"]);
        let side = |branch: &str, line: &str| {
            git(&dir, &["checkout", "-q", "-b", branch, "main"]);
            for name in names {
                write(&dir, name, &base.replace("5\n", line));
            }
            git(&dir, &["commit", "-q", "-am", branch]);
            let out = Command::new("git")
                .args(["rev-parse", "HEAD"])
                .current_dir(&dir)
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        let a = side("x", "x 5\n");
        let b = side("y", "y 5\n");
        use super::{Clash, Lines, conflicts};
        let found = conflicts(&dir, &a, &b).unwrap();
        let at = Some(vec![Lines { start: 5, end: 5 }]);
        let mut want: Vec<Clash> = names
            .iter()
            .map(|name| Clash {
                file: (*name).into(),
                a: at.clone(),
                b: at.clone(),
            })
            .collect();
        want.sort_by(|x, y| x.file.cmp(&y.file));
        assert_eq!(found, want);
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

    /// Backlog #351: an agent whose branch adds calls to a function another live
    /// agent is changing hears of it once, on its next edit or prompt, though
    /// the two merge cleanly; the agent changing it hears nothing for its own
    /// call sites, and one adding unrelated code nothing at all.
    #[tokio::test]
    async fn new_calls_to_a_definition_another_agent_is_changing_trip_a_wire() {
        let dir = std::env::temp_dir().join(format!("valkyrie-wire-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        write(
            &repo,
            "src/config.rs",
            "pub fn parse(cfg: &str) -> u32 {\n    cfg.len() as u32\n}\n",
        );
        write(&repo, "src/main.rs", "fn main() {\n    parse(\"a\");\n}\n");
        write(&repo, "src/cli.rs", "pub fn cli() {}\n");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "one"]);
        let wt = |branch: &str| {
            let path = dir.join(branch.replace('/', "-"));
            let at = path.to_str().unwrap();
            git(&repo, &["worktree", "add", "-q", "-b", branch, at]);
            path
        };
        let (api, web, docs) = (wt("feat/api"), wt("feat/web"), wt("feat/docs"));
        let edit = |at: &Path, file: &str, from: &str, to: &str| {
            let now = std::fs::read_to_string(at.join(file)).unwrap();
            write(at, file, &now.replacen(from, to, 1));
        };
        // api changes parse's signature and its own call site, committed.
        edit(
            &api,
            "src/config.rs",
            "pub fn parse(cfg: &str) -> u32 {",
            "pub fn parse(cfg: &str, strict: bool) -> u32 {",
        );
        edit(&api, "src/main.rs", "parse(\"a\")", "parse(\"a\", true)");
        git(&api, &["commit", "-q", "-am", "api"]);
        // web adds two new calls to the old one, uncommitted, in another file:
        // a clean merge. docs adds unrelated code.
        edit(
            &web,
            "src/cli.rs",
            "pub fn cli() {}",
            "pub fn cli() {\n    let a = parse(\"x\");\n    let b = crate::config::parse(\"y\");\n}",
        );
        write(&docs, "src/usage.rs", "pub fn usage() -> u32 {\n    7\n}\n");

        let registry = registry(&dir);
        let a = agent(&registry, &api, "api");
        let w = agent(&registry, &web, "web");
        let d = agent(&registry, &docs, "docs");
        assert_eq!(registry.watch_overlaps().await, 0, "no lines conflict");
        let ask = |s: &std::sync::Arc<crate::session::Session>, at: &Path| {
            let Reply::Text { text } = registry
                .edit_check(s.info().id, &at.join("src/cli.rs"), None)
                .unwrap()
            else {
                panic!("not text");
            };
            text
        };
        let prompt = |s: &std::sync::Arc<crate::session::Session>| match registry
            .siblings(s.info().id)
            .unwrap()
        {
            Reply::Text { text } => text,
            other => panic!("{other:?}"),
        };
        let text = ask(&w, &web);
        assert!(
            text.contains(&format!(
                "session #{} api (feat/api) is changing `pub fn parse(cfg: &str) -> u32` to \
                 `pub fn parse(cfg: &str, strict: bool) -> u32` in src/config.rs; your branch \
                 adds 2 lines that use `parse`.",
                a.info().id
            )),
            "{text}"
        );
        assert!(!ask(&w, &web).contains("#351"), "said once");
        assert!(!prompt(&w).contains("#351"), "nor again on its prompt");
        for (s, at) in [(&a, &api), (&d, &docs)] {
            assert!(!ask(s, at).contains("#351"), "{}", s.info().name);
            assert!(!prompt(s).contains("#351"));
        }
        // api changes it again: news again, this time on web's prompt.
        edit(
            &api,
            "src/config.rs",
            "strict: bool) -> u32 {",
            "strict: bool) -> u64 {",
        );
        registry.watch_overlaps().await;
        assert!(prompt(&w).contains("-> u64`"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Backlog #350: an agent that says it can't work around the owner's lines
    /// puts the conflict in the user's queue, both versions side by side. The
    /// user's answer (reassign, then let both run) is taken there, said to the
    /// agent, and in the record once the conflict is over.
    #[tokio::test]
    async fn a_conflict_an_agent_cant_work_around_goes_to_the_user() {
        let dir = std::env::temp_dir().join(format!("valkyrie-escalate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        write(&repo, "src/foo.rs", "one\n");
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
        let (api, web) = (wt("feat/api"), wt("feat/web"));
        write(&api, "src/foo.rs", "api\n");
        git(
            &api,
            &["commit", "-q", "-am", "api", "--date=@1000000000 +0000"],
        );
        write(&web, "src/foo.rs", "web\n");

        let registry = registry(&dir);
        let (a, w) = (agent(&registry, &api, "api"), agent(&registry, &web, "web"));
        let (ai, wi) = (a.info().id, w.info().id);
        let Reply::Text { text } = registry.untangle(wi, "nothing to untangle yet").unwrap() else {
            panic!("not text");
        };
        assert!(text.starts_with("No conflict here"), "{text}");
        registry.watch_overlaps().await;
        // api owns it; web says it can't work around it, and it's flagged.
        let Reply::Text { text } = registry.untangle(wi, "the parser must change").unwrap() else {
            panic!("not text");
        };
        assert!(text.starts_with("Put to the user"), "{text}");
        // The user opening it (a wide web app opens the top waiting session
        // itself) leaves the step in Needs you until it's answered (#396).
        w.mark_seen(w.info().status.seq);
        assert!(w.info().status.seen);
        let queue = registry.compute_queue();
        let flag = queue
            .iter()
            .find(|q| q.session == wi)
            .and_then(|q| q.flag.clone())
            .expect("web is in the queue");
        assert_eq!(
            flag.reason,
            format!("can't work around #{ai} api's lines in src/foo.rs")
        );
        let step = flag.step.clone().unwrap();
        assert_eq!(
            (step.action, step.alt),
            (StepAction::Reassign, Some(StepAction::Combine))
        );
        assert!(
            step.why.contains("“the parser must change”"),
            "{}",
            step.why
        );
        let c = flag.conflict.clone().unwrap();
        assert_eq!((c.file.as_str(), c.owner), ("src/foo.rs", ai));
        let sides: Vec<_> = c
            .sides
            .iter()
            .map(|s| {
                (
                    s.session,
                    s.branch.as_str(),
                    s.lines.as_str(),
                    s.text.as_str(),
                )
            })
            .collect();
        assert_eq!(
            sides,
            [
                (ai, "feat/api", "line 1", "api\n"),
                (wi, "feat/web", "line 1", "web\n")
            ]
        );
        assert!(
            queue.iter().all(|q| q.session != ai),
            "the owner isn't flagged"
        );

        // An agent can't answer it; the user makes web the owner.
        assert!(
            registry
                .take_step(wi, flag.seq, StepAction::Reassign, None)
                .await
                .is_err_and(|e| e.to_string().contains("is for the user")),
        );
        crate::context::AS_CALLER.with(|cell| {
            *cell.borrow_mut() = Some(Box::new(|| crate::context::Caller {
                agent: None,
                session: None,
                bridge: false,
                desktop: false,
            }))
        });
        let taken = registry
            .take_step(wi, flag.seq, StepAction::Reassign, None)
            .await
            .unwrap();
        assert!(matches!(taken, Reply::StepTaken { .. }), "{taken:?}");
        assert!(
            registry.compute_queue().iter().all(|q| q.session != wi),
            "answered and seen: out of Needs you"
        );
        assert!(
            registry
                .take_step(wi, flag.seq, StepAction::Leave, None)
                .await
                .is_err(),
            "answered once"
        );
        registry.watch_overlaps().await;
        assert_eq!(
            a.info().overlap,
            Some(format!(
                "⇄ untangling src/foo.rs line 1 with #{wi} web (#{wi} owns it)"
            ))
        );
        let Reply::Text { text } = registry.siblings(ai).unwrap() else {
            panic!("not text");
        };
        assert!(
            text.contains("because the user made it the owner"),
            "{text}"
        );

        // Now api says it can't: the user lets both run.
        registry.untangle(ai, "both need it").unwrap();
        let flag = registry
            .compute_queue()
            .into_iter()
            .find(|q| q.session == ai)
            .and_then(|q| q.flag)
            .expect("api is in the queue");
        registry
            .take_step(ai, flag.seq, StepAction::Leave, None)
            .await
            .unwrap();
        registry.watch_overlaps().await;
        assert_eq!(
            a.info().overlap,
            Some(format!(
                "⇄ untangling src/foo.rs line 1 with #{wi} web (#{wi} owns it), left for the PRs"
            ))
        );
        assert!(registry.untangle(ai, "again").is_ok_and(|r| matches!(
            r, Reply::Text { text } if text.starts_with("No conflict here")
        )));

        git(&web, &["checkout", "-q", "--", "src/foo.rs"]);
        registry.watch_overlaps().await;
        use crate::lock::Locked;
        let root = valkyrie_context::project::root(&api);
        let logged = registry.context.locked().conflicts(&root);
        assert_eq!(logged.len(), 1, "{logged:?}");
        let c = &logged[0];
        assert_eq!(
            (&c["owner"], &c["rule"], &c["choice"], &c["outcome"]),
            (
                &wi.into(),
                &"user".into(),
                &"leave".into(),
                &"resolved".into()
            )
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A repository with `src/foo.rs` on main and two worktrees that changed it:
    /// feat/api, which committed first and so owns the conflict, and feat/web.
    fn tangled(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
        let _ = std::fs::remove_dir_all(dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        write(&repo, "src/foo.rs", "one\n");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "one"]);
        let wt = |name: &str| {
            let path = dir.join(name);
            let branch = format!("feat/{name}");
            let at = path.to_str().unwrap();
            git(&repo, &["worktree", "add", "-q", "-b", &branch, at]);
            write(&path, "src/foo.rs", &format!("{name}\n"));
            path
        };
        let (api, web) = (wt("api"), wt("web"));
        git(
            &api,
            &["commit", "-q", "-am", "api", "--date=@1000000000 +0000"],
        );
        (api, web)
    }

    /// Backlog #619: the owner's session ends, so nobody is left to conflict
    /// with: the other one's flag goes, and it can be prompted again.
    #[tokio::test]
    async fn a_conflicts_flag_goes_when_the_other_session_ends() {
        let dir = std::env::temp_dir().join(format!("valkyrie-unflag-{}", std::process::id()));
        let (api, web) = tangled(&dir);
        let registry = registry(&dir);
        let (a, w) = (agent(&registry, &api, "api"), agent(&registry, &web, "web"));
        let before = w.info().status.state;
        registry.watch_overlaps().await;
        registry.untangle(w.info().id, "stuck on it").unwrap();
        assert_eq!(w.info().status.state, AgentState::Blocked);

        a.kill();
        for _ in 0..200 {
            if a.exited() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(a.exited());
        registry.watch_overlaps().await;
        assert_eq!(w.info().status.state, before, "{:?}", w.info().status);
        assert_eq!((w.flag(), w.info().overlap), (None, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Backlog #692: a pull request's flag replaced a conflict's. Once it merges the
    /// conflict, still open, shows again; its own flag isn't the merge's to take.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_conflict_shows_again_once_the_pr_flag_over_it_goes() {
        let dir = std::env::temp_dir().join(format!("valkyrie-overflag-{}", std::process::id()));
        let (api, web) = tangled(&dir);
        let registry = registry(&dir);
        let (a, w) = (agent(&registry, &api, "api"), agent(&registry, &web, "web"));
        registry.watch_overlaps().await;
        registry.untangle(w.info().id, "stuck on it").unwrap();
        let conflict = w.flag().unwrap().1;
        let url = "https://github.com/o/r/pull/1";
        assert!(w.flag_pr(url, "CI red on PR #1: lint").is_some());
        registry.settle_pr(&crate::work::Pr::merged(url));
        assert_eq!(w.flag(), None);
        registry.watch_overlaps().await;
        assert_eq!(w.flag().unwrap().1, conflict);
        registry.settle_pr(&crate::work::Pr::merged(url));
        assert_eq!(w.flag().unwrap().1, conflict);
        a.kill();
        w.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Backlog #627: what an upgrade carries over is enough to act on a flag: the
    /// user still gets a conflict's choices, and a pull request's flag still
    /// takes a new reason and still counts as resting.
    #[cfg(unix)]
    #[tokio::test]
    async fn flags_still_work_after_an_upgrade() {
        use crate::lock::Locked;
        use std::os::fd::IntoRawFd;
        let dir = std::env::temp_dir().join(format!("valkyrie-reflag-{}", std::process::id()));
        let (api, web) = tangled(&dir);
        let old = registry(&dir);
        let (a, w) = (agent(&old, &api, "api"), agent(&old, &web, "web"));
        w.set_started_by(a.info().id);
        old.watch_overlaps().await;
        old.untangle(w.info().id, "stuck on it").unwrap();
        a.flag_blocked("CI red on PR #1: lint").unwrap();
        let conflict = old.flag_of(&w, w.info().id).unwrap();
        assert!(conflict.conflict.is_some());

        let new = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            Path::new("/bin/true"),
            3,
            1,
            7,
            false,
        )
        .unwrap()
        .0;
        let tangles = serde_json::to_vec(&old.untangling.locked().save()).unwrap();
        let tangles = serde_json::from_slice(&tangles).unwrap();
        new.untangling.locked().restore(tangles);
        let adopt = |s: &crate::session::Session| {
            let json = serde_json::to_vec(&s.save()).unwrap();
            let mut saved: crate::session::SavedSession = serde_json::from_slice(&json).unwrap();
            // Both images live in this process: the new one gets its own fd.
            // SAFETY: the old session holds this fd open.
            let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(saved.fd) };
            saved.fd = fd.try_clone_to_owned().unwrap().into_raw_fd();
            let s = crate::session::Session::adopt(saved, &new.host, 1).unwrap();
            new.sessions.locked().insert(s.info().id, s.clone());
            s
        };
        let (a2, w2) = (adopt(&a), adopt(&w));
        assert_eq!(w2.info().started_by, Some(a2.info().id));

        let kept = new.flag_of(&w2, w2.info().id).unwrap();
        assert_eq!((kept.seq, &kept.step), (conflict.seq, &conflict.step));
        assert!(kept.conflict.is_some(), "the user's choices went");
        assert!(a2.resting(), "{:?}", a2.info().status);
        let again = "PR #1 conflicts with main";
        assert!(a2.flag_blocked(again).is_some(), "the old reason stuck");
        assert_eq!(a2.info().status.summary.as_deref(), Some(again));
        a.kill();
        w.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Backlog #619: the owner's pull request merged and its session stays open.
    /// Its commits are on main, though a squash merge (or a main not fetched yet)
    /// leaves them off the branch's history: no conflict between the two agents.
    /// What it changes after that counts again.
    #[tokio::test]
    async fn a_conflicts_flag_goes_when_the_others_pr_merges() {
        use crate::lock::Locked;
        use crate::work::Pr;
        let dir = std::env::temp_dir().join(format!("valkyrie-landed-{}", std::process::id()));
        let (api, web) = tangled(&dir);
        let registry = registry(&dir);
        let (a, w) = (agent(&registry, &api, "api"), agent(&registry, &web, "web"));
        let before = w.info().status.state;
        registry.watch_overlaps().await;
        registry.untangle(w.info().id, "stuck on it").unwrap();
        assert_eq!(w.info().status.state, AgentState::Blocked);

        let url = "https://github.com/o/r/pull/1";
        let root = valkyrie_context::project::root(&api);
        let saw = |pr: &Pr| {
            let branch = Some("feat/api".to_owned());
            let mut watching = registry.watching.locked();
            watching.saw(url, root.clone(), None, branch, pr, 100);
        };
        saw(&Pr::Open {
            url: url.into(),
            failed: Vec::new(),
            conflicts: None,
            head: crate::work::head_commit(&api).unwrap(),
            settled: true,
            author: "me".into(),
        });
        registry.watch_overlaps().await;
        assert_eq!(w.info().status.state, AgentState::Blocked, "only open");
        saw(&Pr::merged(url));
        registry.watch_overlaps().await;
        assert_eq!(w.info().status.state, before, "{:?}", w.info().status);
        assert_eq!((a.info().overlap, w.info().overlap), (None, None));

        write(&api, "src/foo.rs", "api again\n");
        assert_eq!(
            registry.watch_overlaps().await,
            2,
            "new work conflicts anew"
        );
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
        // Written long ago: api changed the file first.
        git(
            &api,
            &["commit", "-q", "-am", "api", "--date=@1000000000 +0000"],
        );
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
                ..Default::default()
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
        let (ai, wi) = (a.info().id, w.info().id);
        assert_eq!(
            overlap(&a),
            Some(format!(
                "⇄ untangling src/foo.rs line 1 with #{wi} web (this one owns it)"
            ))
        );
        assert_eq!(
            overlap(&w),
            Some(format!(
                "⇄ untangling src/foo.rs line 1 with #{ai} api (#{ai} owns it)"
            ))
        );
        // web, which doesn't own it, hears so on its next prompt, once; api nothing.
        let heard = |id| {
            let Reply::Text { text } = registry.siblings(id).unwrap() else {
                panic!("not text");
            };
            text
        };
        let told = heard(wi);
        assert!(
            told.contains(&format!(
                "session #{ai} api (feat/api) owns it, because it changed the file first"
            )),
            "{told}"
        );
        assert!(!heard(wi).contains("owns it"), "said once");
        assert!(!heard(ai).contains("owns it"));
        for s in [&d, &on_main, &human] {
            assert_eq!(overlap(s), None, "session {}", s.info().id);
        }
        assert_eq!(a.info().status.state, state, "only a note");

        // web puts its change back; the next poll clears both.
        git(&web, &["checkout", "-q", "--", "src/foo.rs"]);
        assert_eq!(registry.watch_overlaps().await, 0);
        assert_eq!((overlap(&a), overlap(&w)), (None, None));
        // The conflict is logged once, for tuning the rules.
        use crate::lock::Locked;
        let root = valkyrie_context::project::root(&api);
        let logged = registry.context.locked().conflicts(&root);
        assert_eq!(logged.len(), 1, "{logged:?}");
        let c = &logged[0];
        assert_eq!(
            (
                &c["files"][0],
                &c["owner"],
                &c["rule"],
                &c["outcome"],
                &c["turns"]
            ),
            (
                &"src/foo.rs".into(),
                &ai.into(),
                &"first".into(),
                &"resolved".into(),
                &0.into()
            )
        );
        assert_eq!(c["sessions"][1]["branch"], "feat/web");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
