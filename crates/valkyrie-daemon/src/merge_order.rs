//! The order to merge a repository's open pull requests in (backlog #215). With
//! several agents working at once, many PRs go up together, and which to merge
//! first, and which of them collide, isn't visible until one merges and the rest
//! turn red. The PR poll already reads each one; this tells which pairs would
//! conflict with each other, from `git merge-tree` on their head commits (a real
//! merge, not two lists of files compared), and puts them in an order:
//!
//! 1. ready ones first (green, then pending, red, unread), and one conflicting
//!    with its base last, since it needs the base merged in before anything;
//! 2. within that, one colliding with fewer of the others first: a PR that
//!    collides with three goes after them, so only it needs the base merged in,
//!    instead of all three;
//! 3. then the oldest (lowest number) first.
//!
//! It only suggests: merging stays the user's (ADR-0015). What follows a merge is
//! `watching`'s: a PR predicted to collide with the one that merged is flagged at
//! once, without waiting on GitHub to work its mergeability out again.

use crate::worktree::{GIT_TIMEOUT, default_branch};
use std::path::Path;
use valkyrie_context::git::Git;
use valkyrie_proto::PrState;

/// Files named in a note; the rest are counted.
const SHOWN: usize = 2;

/// Which files PR heads `a` and `b` conflict on with each other, from `git
/// merge-tree` in `repo` (any checkout of it: worktrees share their objects).
/// Empty when they merge cleanly; `None` when git can't tell (a commit isn't
/// here, the two share no history, git is older than 2.38).
///
/// A file one of them already conflicts on with the default branch the other
/// contains is left out: that's the default branch's conflict, and every PR as
/// new would be named for it (#797).
pub(crate) fn clash(repo: &Path, a: &str, b: &str) -> Option<Vec<String>> {
    // Through the hardened runner: a merge runs whatever merge driver the
    // checkout's config names, and an agent can write that config (#380).
    let git = Git::at(repo, GIT_TIMEOUT);
    for head in [a, b] {
        git.run(&["cat-file", "-e", &format!("{head}^{{commit}}")])
            .ok()?;
    }
    let mut files = conflicts(&git, a, b)?;
    if files.is_empty() {
        return Some(files);
    }
    if let Some(default) = default_tip(&git, repo) {
        for (head, other) in [(a, b), (b, a)] {
            // What `other` has of the default branch, not its tip: the answer is
            // kept by the two heads, and the tip moves.
            let Some(had) = line(&git, &["merge-base", other, &default]) else {
                continue;
            };
            let theirs = conflicts(&git, head, &had).unwrap_or_default();
            files.retain(|f| !theirs.contains(f));
        }
    }
    Some(files)
}

/// The default branch's tip: `origin`'s as last fetched, else the local one.
fn default_tip(git: &Git, repo: &Path) -> Option<String> {
    let default = default_branch(repo)?;
    ["refs/remotes/origin", "refs/heads"].iter().find_map(|at| {
        let tip = format!("{at}/{default}");
        line(git, &["rev-parse", "--verify", "--quiet", &tip])
    })
}

/// What a git command that answers in one line said.
fn line(git: &Git, args: &[&str]) -> Option<String> {
    let (code, stdout) = git.output(args).ok()?;
    let said = String::from_utf8_lossy(&stdout).trim().to_owned();
    (code == Some(0) && !said.is_empty()).then_some(said)
}

/// The files merging commits `a` and `b` leaves conflicted, whoever's they are.
fn conflicts(git: &Git, a: &str, b: &str) -> Option<Vec<String>> {
    let (code, stdout) = git
        .output(&[
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            a,
            b,
        ])
        .ok()?;
    match code {
        Some(0) => Some(Vec::new()),
        // The tree, then each conflicted file (once per stage).
        Some(1) => {
            let mut files: Vec<String> = String::from_utf8_lossy(&stdout)
                .lines()
                .skip(1)
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect();
            files.sort();
            files.dedup();
            Some(files)
        }
        _ => None,
    }
}

/// One open PR, for `plan`.
#[derive(Debug, Clone)]
pub(crate) struct Open {
    /// Its number, when its URL says.
    pub number: Option<u32>,
    pub state: PrState,
}

impl Open {
    fn label(&self) -> String {
        self.number.map_or("a PR".to_owned(), |n| format!("#{n}"))
    }
}

/// Each of `prs`' place in the merge order, from 1, and a line on whom it
/// collides with. `clash(i, j)` is the files PRs `i` and `j` conflict on: empty
/// when they don't, or when that isn't known.
pub(crate) fn plan(
    prs: &[Open],
    clash: impl Fn(usize, usize) -> Vec<String>,
) -> Vec<(u32, Option<String>)> {
    let n = prs.len();
    let files: Vec<Vec<Vec<String>>> = (0..n)
        .map(|i| {
            (0..n)
                .map(|j| if i == j { Vec::new() } else { clash(i, j) })
                .collect()
        })
        .collect();
    let partners = |i: usize| files[i].iter().filter(|f| !f.is_empty()).count();
    let tier = |s: PrState| match s {
        PrState::Green => 0,
        PrState::Pending => 1,
        PrState::Red => 2,
        PrState::Unknown => 3,
        PrState::Conflicting => 4,
    };
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| {
        (
            tier(prs[i].state),
            partners(i),
            prs[i].number.unwrap_or(u32::MAX),
            i,
        )
    });
    let mut place = vec![0; n];
    for (at, &i) in order.iter().enumerate() {
        place[i] = at;
    }
    (0..n)
        .map(|i| {
            let (mut before, mut after) = (Vec::new(), Vec::new());
            for j in order.iter().copied().filter(|&j| !files[i][j].is_empty()) {
                if place[j] < place[i] {
                    &mut before
                } else {
                    &mut after
                }
                .push(j);
            }
            let note = if !before.is_empty() {
                Some(format!(
                    "merge after {}: conflicts on {}; then it needs the base merged in",
                    labels(prs, &before),
                    named(&files[i], &before)
                ))
            } else if !after.is_empty() {
                Some(format!(
                    "merge before {}: conflicts on {}",
                    labels(prs, &after),
                    named(&files[i], &after)
                ))
            } else {
                None
            };
            (place[i] as u32 + 1, note)
        })
        .collect()
}

/// "#3", "#3 and #5", "#3, #5 and #8".
fn labels(prs: &[Open], which: &[usize]) -> String {
    let names: Vec<String> = which.iter().map(|&j| prs[j].label()).collect();
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.concat(),
    }
}

/// The files `with` conflict on, the first few named and the rest counted.
fn named(files: &[Vec<String>], with: &[usize]) -> String {
    let mut all: Vec<&str> = with
        .iter()
        .flat_map(|&j| files[j].iter().map(String::as_str))
        .collect();
    all.sort_unstable();
    all.dedup();
    shown(&all)
}

/// The first few of `files`, and how many more.
pub(crate) fn shown(files: &[&str]) -> String {
    let mut out = files
        .iter()
        .take(SHOWN)
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    if files.len() > SHOWN {
        out.push_str(&format!(" +{}", files.len() - SHOWN));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(number: u32, state: PrState) -> Open {
        Open {
            number: Some(number),
            state,
        }
    }

    #[test]
    fn ready_first_then_fewer_collisions_then_oldest() {
        let prs = [
            open(10, PrState::Red),
            open(11, PrState::Green),
            open(12, PrState::Green),
            open(13, PrState::Conflicting),
            open(14, PrState::Green),
        ];
        // #12 collides with #11 and #14; #11 and #14 with #12 only.
        let pairs = [(1, 2), (2, 4)];
        let clash = |i: usize, j: usize| {
            if pairs.contains(&(i.min(j), i.max(j))) {
                vec!["src/a.rs".to_owned()]
            } else {
                Vec::new()
            }
        };
        let plan = plan(&prs, clash);
        let places: Vec<u32> = plan.iter().map(|p| p.0).collect();
        // #11, #14 (one collision each, oldest first), #12 (two), red #10, then #13.
        assert_eq!(places, [4, 1, 3, 5, 2]);
        assert_eq!(plan[0].1, None);
        assert_eq!(
            plan[1].1.as_deref(),
            Some("merge before #12: conflicts on src/a.rs")
        );
        assert_eq!(
            plan[2].1.as_deref(),
            Some(
                "merge after #11 and #14: conflicts on src/a.rs; then it needs the base merged in"
            )
        );
    }

    #[test]
    fn many_files_are_counted() {
        assert_eq!(shown(&["a", "b", "c", "d"]), "a, b +2");
        assert_eq!(shown(&["a"]), "a");
    }

    /// Runs git in `dir`, as a test's author: what it printed.
    #[cfg(unix)]
    fn git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    /// A real repository: two branches that change one line differently clash on
    /// it, a third that changes another file doesn't, and an unknown commit can't
    /// be told.
    #[cfg(unix)]
    #[test]
    fn merge_tree_names_the_conflicting_files() {
        let dir = std::env::temp_dir().join(format!("valkyrie-merge-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| git(&dir, args);
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "init"]);
        let branch = |name: &str, file: &str, text: &str| {
            git(&["checkout", "-q", "-b", name, "main"]);
            std::fs::write(dir.join(file), text).unwrap();
            git(&["add", "."]);
            git(&["commit", "-qm", name]);
            git(&["rev-parse", "HEAD"])
        };
        let a = branch("a", "a.txt", "two\n");
        let b = branch("b", "a.txt", "three\n");
        let c = branch("c", "c.txt", "c\n");
        assert_eq!(clash(&dir, &a, &b), Some(vec!["a.txt".to_owned()]));
        assert_eq!(clash(&dir, &a, &c), Some(vec![]));
        assert_eq!(clash(&dir, &a, &"0".repeat(40)), None);
        // A merge driver the checkout names never runs (#380): turned off, it
        // fails, and the file reads as conflicting.
        let ran = dir.join("ran");
        git(&[
            "config",
            "merge.x.driver",
            &format!("touch '{}'", ran.display()),
        ]);
        std::fs::write(dir.join(".git/info/attributes"), "* merge=x\n").unwrap();
        assert_eq!(clash(&dir, &a, &b), Some(vec!["a.txt".to_owned()]));
        assert!(!ran.exists(), "clash ran the checkout's merge driver");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A PR that conflicts with main conflicts as much with every branch that has
    /// that main in it: that's main's, not theirs (#797). What a branch changed
    /// itself still counts, and so does one from before main moved.
    #[cfg(unix)]
    #[test]
    fn a_conflict_with_main_is_not_blamed_on_a_branch_containing_it() {
        let dir = std::env::temp_dir().join(format!("valkyrie-merge-main-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| git(&dir, args);
        let commit = |files: &[(&str, &str)]| {
            for (file, text) in files {
                std::fs::write(dir.join(file), text).unwrap();
            }
            git(&["add", "."]);
            git(&["commit", "-qm", "work"]);
            git(&["rev-parse", "HEAD"])
        };
        let branch = |name: &str, from: &str| git(&["checkout", "-q", "-b", name, from]);
        git(&["init", "-q", "-b", "main"]);
        let old = commit(&[("doc.md", "one\n"), ("b.txt", "one\n")]);
        branch("a", &old);
        let a = commit(&[("doc.md", "a's\n"), ("b.txt", "a's\n")]);
        // Off the old main, changing the same line itself.
        branch("before", &old);
        let before = commit(&[("doc.md", "before's\n")]);
        git(&["checkout", "-q", "main"]);
        let main = commit(&[("doc.md", "main's\n")]);
        branch("after", &main);
        let after = commit(&[("c.txt", "c\n")]);
        branch("both", &main);
        let both = commit(&[("b.txt", "both's\n")]);
        // Only `origin` has the new main, as when the local one is never pulled.
        git(&["update-ref", "refs/remotes/origin/main", &main]);
        git(&["checkout", "-q", "--detach"]);
        git(&["branch", "-f", "main", &old]);

        let files = |names: &[&str]| Some(names.iter().map(|&n| n.to_owned()).collect::<Vec<_>>());
        assert_eq!(clash(&dir, &a, &after), files(&[]));
        assert_eq!(clash(&dir, &after, &a), files(&[]), "either way round");
        assert_eq!(clash(&dir, &a, &both), files(&["b.txt"]));
        assert_eq!(clash(&dir, &a, &before), files(&["doc.md"]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
