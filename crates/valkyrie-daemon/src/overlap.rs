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
    files: BTreeSet<String>,
}

/// What differs from the default branch in `cwd`'s checkout: files changed since
/// the branch left it (committed, staged or not) and files git doesn't track yet.
/// `None` outside git, on a detached head, on the default branch itself (its work
/// has no pull request to conflict) or when there's no base to compare with.
fn changes(cwd: &Path) -> Option<(PathBuf, PathBuf, BTreeSet<String>)> {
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
    Some((project::root(cwd), checkout, files))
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

/// Each suspect pair with its verdict, snapshotting each checkout (with
/// `snapshot`) at most once, and only those in a suspect pair.
fn judge(
    places: &[Place],
    mut snapshot: impl FnMut(&Path) -> Option<String>,
) -> Vec<(usize, usize, Vec<String>, Verdict)> {
    let mut snaps: HashMap<PathBuf, Option<String>> = HashMap::new();
    let mut snap = |p: &Place| {
        snaps
            .entry(p.checkout.clone())
            .or_insert_with(|| snapshot(&p.checkout))
            .clone()
    };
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

impl Registry {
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
                    let (repo, checkout, files) = changes(&cwd)?;
                    Some(Place {
                        session,
                        name,
                        repo,
                        checkout,
                        files,
                    })
                })
                .collect();
            notes(&places, &judge(&places, snapshot))
        })
        .await
        .unwrap_or_default();
        let mut changed = false;
        for s in self.listed() {
            changed |= s.set_overlap(notes.get(&s.info().id).cloned());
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

    /// Poll cost stays bounded: a checkout in no suspect pair isn't snapshotted,
    /// and one in several pairs is snapshotted once.
    #[test]
    fn only_suspect_checkouts_are_snapshotted_once_each() {
        let places = [
            place(1, "a", "/r", "/r-a", &["x.rs"]),
            place(2, "b", "/r", "/r-b", &["x.rs"]),
            place(3, "c", "/r", "/r-c", &["x.rs"]),
            place(4, "d", "/r", "/r-d", &["quiet.rs"]),
        ];
        let mut seen = Vec::new();
        // No snapshot means unknown: the old per-file note stands in.
        let judged = judge(&places, |p| {
            seen.push(p.to_owned());
            None
        });
        seen.sort();
        assert_eq!(
            seen,
            [Path::new("/r-a"), Path::new("/r-b"), Path::new("/r-c")]
        );
        assert_eq!(judged.len(), 3);
        assert!(judged.iter().all(|(.., v)| *v == Verdict::Unknown));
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
    let (_, _, files) = changes(&at).unwrap();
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
