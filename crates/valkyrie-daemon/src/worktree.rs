//! A git worktree of its own for a new session (DESIGN §4.3), so agents working in
//! one repository at once never edit the same checkout.

use crate::lock::Locked;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;
use valkyrie_context::git::Git;
use valkyrie_context::project;
use valkyrie_proto::{ItemStatus, NoWindow};

/// A worktree made for a session that hasn't started yet.
#[derive(Debug)]
pub struct Made {
    /// Where the session should start: the same subdirectory of the new checkout
    /// as the asked-for folder is of its own.
    pub start: PathBuf,
    path: PathBuf,
    checkout: PathBuf,
    /// The branch, if this made it.
    branch: Option<String>,
}

impl Made {
    /// Takes the worktree away again, for a session that then failed to start:
    /// nothing has run in it yet.
    pub fn undo(self) {
        let path = self.path.to_string_lossy();
        let _ = git(&self.checkout, &["worktree", "remove", "--force", &path]);
        if let Some(branch) = &self.branch {
            let _ = git(&self.checkout, &["branch", "--quiet", "-D", branch]);
        }
    }
}

/// Adds a worktree of the repository holding `dir`, beside the main checkout as
/// `<repo>-<branch>`. A `branch` that exists is checked out there; a new one starts
/// at the `HEAD` of `dir`'s checkout. An empty `branch` is named after `name`, or
/// `session`, made unique.
pub fn create(dir: &Path, branch: &str, name: Option<&str>) -> Result<Made> {
    // Without `\\?\` on Windows, which git and cmd.exe take for a network path.
    let canonical = |p: &Path| valkyrie_proto::canonical(p).unwrap_or_else(|_| p.to_path_buf());
    let dir = canonical(dir);
    let checkout = canonical(&project::checkout(&dir));
    anyhow::ensure!(
        project::in_git(&checkout),
        "{} is not in a git repository",
        dir.display()
    );
    let root = canonical(&project::root(&dir));
    let parent = root
        .parent()
        .context("the repository has no parent folder")?;
    let repo = root.file_name().context("the repository has no name")?;
    let place = |branch: &str| {
        let mut leaf = repo.to_os_string();
        leaf.push(format!("-{}", branch.replace('/', "-")));
        parent.join(leaf)
    };
    let add = |branch: &str, path: &Path, existing: bool| {
        let target = path.to_string_lossy();
        if existing {
            git(&checkout, &["worktree", "add", "--quiet", &target, branch])
        } else {
            let args = ["worktree", "add", "--quiet", "-b", branch, &target, "HEAD"];
            git(&checkout, &args)
        }
    };

    let (branch, path, existing) = if branch.is_empty() {
        let base = slug(name.unwrap_or("session"));
        let mut made = None;
        for n in 1..=100 {
            let branch = match n {
                1 => base.clone(),
                n => format!("{base}-{n}"),
            };
            let path = place(&branch);
            if path.exists() || has_branch(&checkout, &branch) {
                continue;
            }
            match add(&branch, &path, false) {
                Ok(()) => {
                    made = Some((branch, path));
                    break;
                }
                // Another spawn took the name in between: try the next.
                Err(_) if path.exists() || has_branch(&checkout, &branch) => continue,
                Err(e) => return Err(e),
            }
        }
        let (branch, path) = made.context("no free branch name")?;
        (branch, path, false)
    } else {
        valid(branch)?;
        let path = place(branch);
        if path.exists() {
            bail!("{} already exists", path.display());
        }
        let existing = has_branch(&checkout, branch);
        add(branch, &path, existing)?;
        (branch.to_owned(), path, existing)
    };

    // From the checkout's top the rest is empty, and `join("")` would add a `/`.
    let start = dir
        .strip_prefix(&checkout)
        .ok()
        .filter(|r| !r.as_os_str().is_empty())
        .map(|r| path.join(r))
        .filter(|d| d.is_dir())
        .unwrap_or_else(|| path.clone());
    Ok(Made {
        start,
        path,
        checkout,
        branch: (!existing).then_some(branch),
    })
}

/// Takes away a worktree (a shipped backlog item's, or a pruned one), and its branch
/// if that's merged; returns whether the worktree went, and what to tell the user.
/// Never forced: git keeps a checkout with changes or untracked files, and a branch
/// with commits not merged here (a squash-merged pull request among them).
/// `merged_at` is the commit the caller itself found merged (see `survey`).
pub fn remove(
    repo: &Path,
    path: &Path,
    branch: Option<&str>,
    merged_at: Option<&str>,
) -> (bool, String) {
    let shown = path.display();
    if !path.is_dir() {
        return (true, format!("{shown} was already gone"));
    }
    if project::checkout(path) == project::checkout(repo) {
        return (false, format!("left {shown} alone: it's the main checkout"));
    }
    // Someone committed or switched there since the caller looked.
    if let Some(at) = merged_at
        && git_out(path, &["rev-parse", "HEAD"]).ok().as_deref() != Some(at)
    {
        return (
            false,
            format!("kept {shown}: its HEAD moved since it was checked"),
        );
    }
    if let Err(why) = take_whole(repo, path) {
        return (false, format!("kept {shown}: {why}"));
    }
    let Some(branch) = branch.filter(|b| valid(b).is_ok()) else {
        return (true, format!("took away {shown}"));
    };
    // `-d` asks whether the branch is merged into its upstream or this `HEAD`, and
    // the main checkout's `main` often lags `origin/main`, where the pull request
    // merged: it would keep every such branch. So `-D`, but only once the caller's
    // own check passed against `origin/<default>` or `HEAD`, and only while the
    // branch still points at the commit it checked.
    let reference = format!("refs/heads/{branch}");
    let still = |at: &str| {
        git_out(repo, &["rev-parse", "--verify", "--quiet", &reference]).is_ok_and(|t| t == at)
    };
    let flag = match merged_at {
        Some(at) if still(at) => "-D",
        _ => "-d",
    };
    match git(repo, &["branch", "--quiet", flag, branch]) {
        Ok(()) => (true, format!("took away {shown} and branch {branch}")),
        Err(_) if flag == "-d" => (
            true,
            format!("took away {shown}; kept branch {branch}, which isn't merged here"),
        ),
        Err(e) => (
            true,
            format!("took away {shown}; kept branch {branch}: {e:#}"),
        ),
    }
}

/// `git worktree remove`s the clean worktree at `path` whole or not at all
/// (backlog #238). Git deletes what it can and stops at the first thing it can't,
/// so a folder something holds (a shell's on Windows) was left emptied, without
/// its `.git`. Renamed aside first, in one step that fails while anything holds
/// it, only then is it deleted; if that still fails, it's moved back.
fn take_whole(repo: &Path, path: &Path) -> std::result::Result<(), String> {
    match git_out(path, &["status", "--porcelain"]) {
        Ok(changes) if !changes.is_empty() => {
            let n = changes.lines().count();
            return Err(format!("it has changes ({n} files)"));
        }
        Ok(_) => {}
        Err(e) => return Err(format!("{e:#}")),
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let aside = path.with_file_name(format!(".{name}.removing-{}", std::process::id()));
    let (from, to) = (path.to_string_lossy(), aside.to_string_lossy());
    git(repo, &["worktree", "move", &from, &to]).map_err(|e| format!("{e:#}"))?;
    let Err(e) = git(repo, &["worktree", "remove", &to]) else {
        return Ok(());
    };
    // Git won't move back a worktree whose `.git` it already took: then the
    // folder goes back as it is, where the card and the user look for it.
    if git(repo, &["worktree", "move", &to, &from]).is_ok() {
        return Err(format!("{e:#}"));
    }
    match std::fs::rename(&aside, path) {
        Ok(()) => Err(format!("{e:#}; part of it was already deleted")),
        Err(back) => Err(format!(
            "{e:#}; what's left is at {to} (moving it back: {back})"
        )),
    }
}

/// Adds back a worktree that was taken away, at the same `path` and on `branch`,
/// for a past session resuming in it (backlog #150): its agent finds its
/// conversation by that path. `checkout` is any checkout of the repository. A
/// branch only on the remote is checked out as git does by default, tracking it.
pub(crate) fn regrow(checkout: &Path, path: &Path, branch: &str) -> Result<()> {
    valid(branch)?;
    if path.exists() {
        bail!("{} already exists", path.display());
    }
    forget_missing(checkout, path)?;
    let target = path.to_string_lossy();
    git(checkout, &["worktree", "add", "--quiet", &target, branch])
}

/// Drops git's record of the one worktree at `path`, if it still lists it though
/// the folder is gone (deleted, not `git worktree remove`d): git won't add one
/// there again until it forgets. What `git worktree prune` does, for this path
/// only, leaving any other missing worktree (one on a disk not mounted) alone.
fn forget_missing(checkout: &Path, path: &Path) -> Result<()> {
    let common = git_out(
        checkout,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let Ok(entries) = std::fs::read_dir(Path::new(&common).join("worktrees")) else {
        return Ok(());
    };
    if path.exists() {
        return Ok(());
    }
    // Git writes the path as it resolved it (`/private/var/…` on macOS, a long
    // name for `RUNNER~1` on Windows), and the worktree itself is gone, so the
    // two are compared by name and by the folder holding them, which is there.
    let canonical = |p: &Path| valkyrie_proto::canonical(p).unwrap_or_else(|_| p.to_path_buf());
    let same = |a: &Path, b: &Path| {
        a.file_name() == b.file_name()
            && match (a.parent(), b.parent()) {
                (Some(x), Some(y)) => canonical(x) == canonical(y),
                _ => false,
            }
    };
    for entry in entries.flatten() {
        let admin = entry.path();
        let Ok(gitdir) = std::fs::read_to_string(admin.join("gitdir")) else {
            continue;
        };
        // `<worktree>/.git`.
        let Some(tree) = Path::new(gitdir.trim()).parent() else {
            continue;
        };
        if same(tree, path) && !admin.join("locked").exists() {
            std::fs::remove_dir_all(&admin)
                .with_context(|| format!("couldn't drop {}", admin.display()))?;
        }
    }
    Ok(())
}

/// Whether `branch` is in the repository at `dir`, locally or on a remote.
pub(crate) fn knows_branch(dir: &Path, branch: &str) -> bool {
    has_branch(dir, branch)
        || git_out(
            dir,
            &[
                "for-each-ref",
                "--count=1",
                "--format=%(refname)",
                &format!("refs/remotes/*/{branch}"),
            ],
        )
        .is_ok_and(|o| !o.is_empty())
}

/// Refuses what git couldn't name a branch, and what it would read as an option or
/// expand (`-f`, `@{-1}`) rather than take as a name. Asked outside any
/// repository: the name alone decides, and a session's folder may be gone by
/// now (backlog #278).
pub(crate) fn valid(branch: &str) -> Result<()> {
    let reference = format!("refs/heads/{branch}");
    let anywhere = std::env::temp_dir();
    if branch.starts_with('-') || git(&anywhere, &["check-ref-format", &reference]).is_err() {
        bail!("{branch:?} is not a valid branch name");
    }
    Ok(())
}

/// `dir` resolved, when it's a linked worktree of `repo` with `branch` checked
/// out: one a session made itself for an item it takes (backlog #411), which
/// shipping may then take away. Anything else is refused, the main checkout
/// above all, so a take can't point shipping at a folder that isn't the item's.
pub(crate) fn own_checkout(dir: &Path, repo: Option<&Path>, branch: &str) -> Result<PathBuf> {
    let shown = dir.display();
    // Compared as `project` resolves paths, `\\?\` and all on Windows; returned
    // without it, as launches record a checkout.
    let Ok(dir) = std::fs::canonicalize(dir) else {
        bail!("{shown} isn't there");
    };
    if !project::in_git(&dir) || project::checkout(&dir) != dir {
        bail!("{shown} isn't a git checkout's top folder");
    }
    let Some(repo) = repo else {
        bail!("the item has no repository for {shown} to be a worktree of");
    };
    let root = project::root(&dir);
    if root == dir {
        bail!("{shown} is the main checkout, which shipping never takes; name a worktree");
    }
    if std::fs::canonicalize(repo).ok().as_deref() != Some(root.as_path()) {
        bail!("{shown} isn't a worktree of {}", repo.display());
    }
    match git_out(&dir, &["symbolic-ref", "--quiet", "--short", "HEAD"]) {
        Ok(on) if on == branch => Ok(valkyrie_proto::canonical(&dir)?),
        Ok(on) => bail!("{shown} is on {on}, not the item's branch {branch}"),
        Err(_) => bail!("{shown} isn't on the item's branch {branch}"),
    }
}

fn has_branch(checkout: &Path, branch: &str) -> bool {
    let reference = format!("refs/heads/{branch}");
    git(checkout, &["rev-parse", "--verify", "--quiet", &reference]).is_ok()
}

/// What a backlog item's checkout holds against the repository's own checkout:
/// its commits, its whole change with what isn't committed yet, and how much
/// isn't. `None` when the checkout is gone or isn't a worktree of `repo`.
pub fn facts(repo: &Path, checkout: &Path) -> Option<valkyrie_proto::ItemFacts> {
    if !checkout.is_dir() || project::checkout(checkout) == project::checkout(repo) {
        return None;
    }
    let out = |dir: &Path, args: &[&str]| git_out(dir, args).ok();
    let main = out(repo, &["rev-parse", "HEAD"])?;
    let range = format!("{main}..HEAD");
    let base = out(checkout, &["merge-base", &main, "HEAD"])?;
    Some(valkyrie_proto::ItemFacts {
        branch: out(checkout, &["rev-parse", "--abbrev-ref", "HEAD"])?,
        ahead: out(checkout, &["rev-list", "--count", &range])?
            .parse()
            .ok()?,
        commits: out(checkout, &["log", "-n", "10", "--format=%h %s", &range])?
            .lines()
            .map(str::to_owned)
            .collect(),
        diff: out(checkout, &["diff", "--shortstat", &base])?,
        dirty: out(checkout, &["status", "--porcelain"])?.lines().count() as u32,
    })
}

/// A linked worktree of a repository, as git sees it.
#[derive(Debug)]
pub struct Linked {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub head: String,
    /// Its `HEAD` is in one of `Survey::against`.
    pub merged: bool,
    /// Nothing was committed on it since it was made: its branch's reflog holds
    /// only its creation (else its `HEAD` is one of those tips or the main
    /// checkout's `HEAD`).
    pub no_commits: bool,
    /// Not an ancestor of a tip, but its whole change is one commit there: what a
    /// squash merge leaves.
    pub squashed: bool,
    /// Its branch's upstream is gone: the remote deleted it, as a merged pull
    /// request does, squashed ones included.
    pub upstream_gone: bool,
    pub locked: bool,
    /// `origin` has its branch, at its `HEAD` or past it: taking the worktree away
    /// loses no commit anywhere.
    pub(crate) pushed: bool,
    /// When its `HEAD` last moved (a commit, checkout or reset there), in seconds
    /// since the epoch, from its own reflog; `None` without one.
    pub(crate) moved: Option<u64>,
    /// Its folder is gone, though git still lists it.
    pub missing: bool,
    /// Files changed or untracked but not committed.
    pub dirty: u32,
    /// Ignored files and folders, as `git status --ignored` lists them: removing
    /// the worktree deletes them too.
    pub ignored: Vec<String>,
}

#[derive(Debug)]
pub struct Survey {
    /// The main checkout.
    pub repo: PathBuf,
    /// What merged is judged against, e.g. `origin/main` and `main at <repo>`.
    pub against: Vec<String>,
    /// Every linked worktree; never the main checkout.
    pub linked: Vec<Linked>,
}

/// The linked worktrees of the repository holding `dir`, each checked for being
/// merged: its `HEAD` an ancestor of `origin`'s default branch (with `remote`) or of
/// the main checkout's `HEAD` when that's on the default branch too, or squashed
/// into one of them (`squashed`).
pub fn survey(dir: &Path, remote: bool) -> Result<Survey> {
    let canonical = |p: &Path| valkyrie_proto::canonical(p).unwrap_or_else(|_| p.to_path_buf());
    anyhow::ensure!(
        project::in_git(dir),
        "{} is not in a git repository",
        dir.display()
    );
    let repo = canonical(&project::root(dir));
    let (against, tips) = tips(&repo, remote);
    let main_head = git_out(&repo, &["rev-parse", "--verify", "--quiet", "HEAD"]).ok();

    let listed = git_raw(&repo, &["worktree", "list", "--porcelain", "-z"])?;
    let mut linked = Vec::new();
    // Each field ends in a NUL and each worktree with one more; the first is always
    // the main checkout.
    for block in listed.split("\0\0").skip(1) {
        let fields: Vec<&str> = block.split('\0').collect();
        let field = |key: &str| {
            fields.iter().find_map(|f| match f.strip_prefix(key) {
                Some("") => Some(""),
                Some(rest) => rest.strip_prefix(' '),
                None => None,
            })
        };
        let (Some(path), Some(head)) = (field("worktree"), field("HEAD")) else {
            continue;
        };
        let path = canonical(Path::new(path));
        let head = head.to_owned();
        let branch = field("branch").map(|b| b.strip_prefix("refs/heads/").unwrap_or(b).to_owned());
        let merged = tips.iter().any(|tip| ancestor(&repo, &head, tip));
        let squashed = !merged && tips.iter().any(|tip| squashed(&repo, &head, tip));
        // A branch's reflog says whether anything happened on it since it was made;
        // its tip can't, as a fast-forward merge leaves it equal to `origin/main`.
        // Without one (detached, or expired) its `HEAD` being one of the tips does.
        let history = branch.as_ref().and_then(|b| {
            let reference = format!("refs/heads/{b}");
            let log = git_out(&repo, &["reflog", "show", "--format=%gs", &reference]).ok()?;
            (!log.is_empty()).then_some(log)
        });
        let no_commits = match history {
            Some(log) => log.lines().all(|l| l.starts_with("branch: Created from")),
            None => tips.contains(&head) || main_head.as_ref() == Some(&head),
        };
        let upstream_gone = branch.as_ref().is_some_and(|b| {
            let reference = format!("refs/heads/{b}");
            git_out(
                &repo,
                &["for-each-ref", "--format=%(upstream:track)", &reference],
            )
            .is_ok_and(|track| track == "[gone]")
        });
        let pushed = branch.as_ref().is_some_and(|b| {
            let reference = format!("refs/remotes/origin/{b}");
            git_out(&repo, &["rev-parse", "--verify", "--quiet", &reference])
                .is_ok_and(|theirs| ancestor(&repo, &head, &theirs))
        });
        let missing = !path.is_dir();
        let moved = (!missing).then(|| last_moved(&path)).flatten();
        let status = match missing {
            true => String::new(),
            false => {
                git_raw(&path, &["status", "--porcelain", "-z", "--ignored"]).unwrap_or_default()
            }
        };
        let entries = status.split('\0').filter(|e| e.len() > 3);
        let (ignored, dirty): (Vec<&str>, Vec<&str>) = entries.partition(|e| e.starts_with("!! "));
        linked.push(Linked {
            locked: field("locked").is_some(),
            pushed,
            moved,
            path,
            branch,
            head,
            merged,
            squashed,
            no_commits,
            upstream_gone,
            missing,
            dirty: dirty.len() as u32,
            ignored: ignored.iter().map(|e| e[3..].to_owned()).collect(),
        });
    }
    Ok(Survey {
        repo,
        against,
        linked,
    })
}

/// Whether the worktree at `path` is still at `head` with nothing uncommitted,
/// as a survey found it; ignored files don't count.
pub(crate) fn unchanged(path: &Path, head: &str) -> bool {
    git_out(path, &["rev-parse", "HEAD"]).is_ok_and(|h| h == head)
        && git_raw(path, &["status", "--porcelain", "-z"]).is_ok_and(|s| s.is_empty())
}

/// When the `HEAD` of the worktree at `path` last moved, from its own reflog
/// (each worktree keeps one): seconds since the epoch.
fn last_moved(path: &Path) -> Option<u64> {
    let at = git_out(
        path,
        &["log", "-g", "-1", "--date=unix", "--format=%gd", "HEAD"],
    )
    .ok()?;
    // `HEAD@{1794000000}`
    let inner = at.split_once('{')?.1.strip_suffix('}')?;
    inner.parse().ok()
}

impl crate::Registry {
    /// Judges each linked worktree of `cwd`'s repository, and with `remove` takes
    /// away those that may go: merged, clean, with no session running in it and no
    /// backlog item on it. Anyone may look; removing is the user's, as shipping is.
    pub(crate) async fn prune_worktrees(
        &self,
        cwd: PathBuf,
        remote: bool,
        remove: bool,
        peer: Option<crate::context::Peer>,
    ) -> Result<valkyrie_proto::Reply> {
        if remove {
            self.vouch(peer, "removing worktrees")?;
        }
        let asked = cwd.clone();
        let survey = tokio::task::spawn_blocking(move || survey(&cwd, remote)).await??;
        let items = self.backlog.locked().load();
        // Where each runs now, and where it started: a session made in a worktree
        // still counts once its program has gone elsewhere.
        let sessions: Vec<_> = self
            .listed()
            .into_iter()
            .filter(|s| !s.exited())
            .map(|s| (s.id, s.info().cwd, s.started_in().to_path_buf()))
            .collect();
        let mut worktrees = Vec::new();
        for wt in survey.linked {
            let item = items.iter().find(|i| {
                matches!(i.status, ItemStatus::Open | ItemStatus::Proposed)
                    && i.checkout.as_ref().is_some_and(|c| {
                        valkyrie_proto::canonical(c).unwrap_or_else(|_| c.clone()) == wt.path
                    })
            });
            let session = sessions
                .iter()
                .find(|(_, now, start)| now.starts_with(&wt.path) || start.starts_with(&wt.path));
            let why = if wt.missing {
                Some("its folder is gone; `git worktree prune` forgets it".to_owned())
            } else if let Some(item) = item {
                Some(format!(
                    "backlog #{0} is on it: `valk todo ship {0}` instead",
                    item.id
                ))
            } else if let Some((id, ..)) = session {
                Some(format!("session {id} runs in it"))
            } else if asked.starts_with(&wt.path) {
                Some("you're in it".to_owned())
            } else if wt.locked {
                Some("locked".to_owned())
            } else if !wt.merged && !wt.squashed && wt.upstream_gone {
                Some("not merged (squash merge?)".to_owned())
            } else if !wt.merged && !wt.squashed {
                Some("not merged".to_owned())
            } else if wt.no_commits {
                Some("no commits of its own".to_owned())
            } else if wt.dirty > 0 {
                Some(format!("has changes ({} files)", wt.dirty))
            } else {
                None
            };
            let prunable = why.is_none();
            let (removed, why) = match why {
                Some(why) => (false, why),
                None if remove => {
                    let repo = survey.repo.clone();
                    let (path, branch, head) = (wt.path.clone(), wt.branch.clone(), wt.head);
                    tokio::task::spawn_blocking(move || {
                        self::remove(&repo, &path, branch.as_deref(), Some(&head))
                    })
                    .await?
                }
                None if wt.squashed => (false, "squash-merged".to_owned()),
                None => (false, "merged".to_owned()),
            };
            worktrees.push(valkyrie_proto::Worktree {
                path: wt.path,
                branch: wt.branch,
                prunable,
                removed,
                why,
                ignored: wt.ignored,
            });
        }
        if remove {
            let gone = worktrees.iter().filter(|w| w.removed).count();
            tracing::info!(gone, "pruned worktrees");
        }
        Ok(valkyrie_proto::Reply::Worktrees {
            against: survey.against,
            worktrees,
        })
    }
}

/// What merged is judged against in `repo`, by name and by commit: `origin`'s
/// default branch (with `remote`), and the main checkout's `HEAD` while that's on
/// the default branch.
fn tips(repo: &Path, remote: bool) -> (Vec<String>, Vec<String>) {
    let named = named_tips(repo, remote);
    let against = named.iter().map(|(name, _)| name.clone()).collect();
    // `origin/main` and the main checkout's `HEAD` are often the same commit.
    let mut seen = std::collections::HashSet::new();
    let tips = named
        .into_iter()
        .map(|(_, tip)| tip)
        .filter(|t| seen.insert(t.clone()))
        .collect();
    (against, tips)
}

/// The repository's default branch: what `origin/HEAD` names, even offline; else
/// whichever of main and master exists.
pub(crate) fn default_branch(repo: &Path) -> Option<String> {
    let tip = |reference: &str| git_out(repo, &["rev-parse", "--verify", "--quiet", reference]);
    git_out(
        repo,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
    )
    .ok()
    .and_then(|name| name.strip_prefix("origin/").map(str::to_owned))
    .or_else(|| {
        ["main", "master"].into_iter().map(str::to_owned).find(|b| {
            tip(&format!("refs/heads/{b}")).is_ok()
                || tip(&format!("refs/remotes/origin/{b}")).is_ok()
        })
    })
}

/// `tips`, each commit with its name, e.g. (`origin/main`, its commit).
fn named_tips(repo: &Path, remote: bool) -> Vec<(String, String)> {
    let tip = |reference: &str| git_out(repo, &["rev-parse", "--verify", "--quiet", reference]);
    let default = default_branch(repo);
    let mut named = Vec::new();
    if let Some(default) = &default {
        if remote && let Ok(at) = tip(&format!("refs/remotes/origin/{default}")) {
            named.push((format!("origin/{default}"), at));
        }
        // Only on the default branch: a feature branch checked out there isn't
        // where work lands.
        let on = git_out(repo, &["symbolic-ref", "--quiet", "--short", "HEAD"]);
        if on.is_ok_and(|on| &on == default)
            && let Ok(at) = tip("HEAD")
        {
            named.push((format!("{default} at {}", repo.display()), at));
        }
    }
    named
}

/// Whether `branch` of `repo` is merged into the default branch, as last fetched
/// (see `tips`): its local head, else `origin`'s, an ancestor of one of the tips or
/// squashed into one. `Ok` names what it's merged into; `Err` says why it isn't.
/// A branch with no work of its own isn't merged, though its head is an ancestor:
/// it would ship an item nobody worked on. A local branch has work when its reflog
/// shows a commit, cherry-pick or merge made on it (a fast-forward, pull, rebase,
/// reset or rename isn't: each can leave it on a commit of the default branch).
/// One only on `origin`, without a reflog, made here as a copy of `origin`'s, or
/// pushed as it is (its head is `origin`'s),
/// has work when its head is off the tips' first-parent history: a pull request
/// merged with a merge commit, or squashed, but not a branch pushed from an older
/// main with nothing on it.
pub fn branch_merged(repo: &Path, branch: &str) -> std::result::Result<String, String> {
    if !project::in_git(repo) {
        return Err(format!("{} is not a git repository", repo.display()));
    }
    if valid(branch).is_err() {
        return Err(format!("{branch:?} is not a valid branch name"));
    }
    let named = named_tips(repo, true);
    let local = format!("refs/heads/{branch}");
    let remote = format!("refs/remotes/origin/{branch}");
    let rev = |reference: &str| git_out(repo, &["rev-parse", "--verify", "--quiet", reference]);
    let (head, is_local) = match (rev(&local), rev(&remote)) {
        (Ok(head), _) => (head, true),
        (_, Ok(head)) => (head, false),
        _ => return Err(format!("branch {branch} not found")),
    };
    // The default branch itself is always "merged" into itself.
    if named.iter().any(|(name, _)| {
        name == &format!("origin/{branch}") || name.starts_with(&format!("{branch} at "))
    }) {
        return Err(format!("{branch} is the default branch"));
    }
    let history = is_local
        .then(|| git_out(repo, &["reflog", "show", "--format=%gs", &local]).ok())
        .flatten()
        .filter(|log| !log.is_empty());
    // A fast-forward (`merge main: Fast-forward`) only moved it along main.
    let made_here = |l: &str| {
        ["commit", "cherry-pick", "merge"]
            .iter()
            .any(|w| l.starts_with(w))
            && !l.ends_with(": Fast-forward")
    };
    let off_main = || !named.iter().any(|(_, tip)| first_parent(repo, &head, tip));
    // Only a copy of `origin`'s branch, with no work here, may still hold work
    // made elsewhere: off main's history, merged with a merge commit. Made from
    // anything else (a feature branch merged since, as a launch from a checkout
    // on one makes), its head is someone else's work.
    let copied = |log: &str| {
        log.lines().last().is_some_and(|created| {
            [
                format!("origin/{branch}"),
                format!("refs/remotes/origin/{branch}"),
            ]
            .iter()
            .any(|from| created == format!("branch: Created from {from}"))
        })
    };
    // Pushed as it is: `origin` holds the same head, so it's judged as `origin`'s
    // copy is. A rebase leaves no `commit` in the reflog, so this is what sees
    // its work; an empty branch pushed stays on main's history and isn't any.
    let pushed = is_local && rev(&remote).is_ok_and(|theirs| theirs == head);
    let work = match history {
        Some(log) => log.lines().any(made_here) || ((pushed || copied(&log)) && off_main()),
        None => off_main(),
    };
    if !work {
        return Err("no commits of its own".into());
    }
    let mut seen = std::collections::HashSet::new();
    let merged = named
        .iter()
        .filter(|(_, tip)| seen.insert(tip))
        .find(|(_, tip)| ancestor(repo, &head, tip) || squashed(repo, &head, tip));
    match merged {
        Some((name, _)) => Ok(name.clone()),
        None if named.is_empty() => Err("no default branch to judge against".into()),
        None => Err("not merged".into()),
    }
}

/// Whether `head` is `tip` or on its first-parent history: where the default
/// branch itself has been, not a branch merged into it.
fn first_parent(repo: &Path, head: &str, tip: &str) -> bool {
    if head == tip {
        return true;
    }
    if !ancestor(repo, head, tip) {
        return false;
    }
    // Only what's after `head`'s parents: a root commit has none, and that's fine.
    let parents = format!("{head}^@");
    git_out(
        repo,
        &["rev-list", "--first-parent", tip, "--not", &parents],
    )
    .is_ok_and(|list| list.lines().any(|c| c == head))
}

/// The `HEAD` of the worktree at `checkout`, when it's merged into `repo`'s default
/// branch, a squash merge included (as `survey` judges, against `origin` as last
/// fetched): what `remove` takes as `merged_at`, so a squash-merged branch goes
/// with the worktree rather than staying because `git branch -d` can't tell.
pub fn merged_head(repo: &Path, checkout: &Path) -> Option<String> {
    let head = git_out(checkout, &["rev-parse", "--verify", "--quiet", "HEAD"]).ok()?;
    let (_, tips) = tips(repo, true);
    tips.iter()
        .any(|tip| ancestor(repo, &head, tip) || squashed(repo, &head, tip))
        .then_some(head)
}

/// Why the clean worktree at `checkout` of a shipped item on `branch` must stay
/// (backlog #238), else `None`: a session took it on to other work, so it's on
/// another branch or none, or (with `unmerged`) it holds commits not in the
/// default branch as last fetched (a squash merge counts as in). A repository
/// with no default branch to judge against keeps only by branch.
pub(crate) fn kept_for(
    repo: &Path,
    checkout: &Path,
    branch: Option<&str>,
    unmerged: bool,
) -> Option<String> {
    let on = git_out(checkout, &["symbolic-ref", "--quiet", "--short", "HEAD"]);
    match (&on, branch) {
        (Ok(on), Some(branch)) if on != branch => {
            return Some(format!("it's on {on}, not {branch}"));
        }
        (Err(_), Some(branch)) => return Some(format!("it isn't on {branch}")),
        _ => {}
    }
    if !unmerged {
        return None;
    }
    let Ok(head) = git_out(checkout, &["rev-parse", "--verify", "--quiet", "HEAD"]) else {
        return Some("its HEAD can't be read".to_owned());
    };
    let (against, tips) = tips(repo, true);
    if tips.is_empty() {
        return None;
    }
    if tips
        .iter()
        .any(|tip| ancestor(repo, &head, tip) || squashed(repo, &head, tip))
    {
        return None;
    }
    let what = on.unwrap_or_else(|_| "it".to_owned());
    Some(format!(
        "{what} has commits not merged into {} (as last fetched)",
        against.join(" or ")
    ))
}

/// Whether `commit` is in `repo`'s default branch, as last fetched, a squash merge
/// included.
pub(crate) fn landed(repo: &Path, commit: &str) -> bool {
    let (_, tips) = tips(repo, true);
    tips.iter()
        .any(|tip| ancestor(repo, commit, tip) || squashed(repo, commit, tip))
}

fn ancestor(repo: &Path, head: &str, tip: &str) -> bool {
    git(repo, &["merge-base", "--is-ancestor", head, tip]).is_ok()
}

/// Whether `head`'s change since it left `tip`'s history is already in `tip` as a
/// single commit, as a squash merge puts it there. Compared by patch id, as
/// `git cherry` does: the same change, not a guess from a deleted upstream. A
/// branch whose merged pull request took more than it holds stays unmerged.
fn squashed(repo: &Path, head: &str, tip: &str) -> bool {
    let Ok(base) = git_out(repo, &["merge-base", head, tip]) else {
        return false;
    };
    let Some(mine) = patch_ids(repo, &["diff", &base, head]).into_iter().next() else {
        // No change at all: nothing to find, and "no commits of its own" says why.
        return false;
    };
    // The squash commit comes after the branch's last one; a day's slack for
    // clocks, so a long-lived main isn't read whole.
    let since = git_out(repo, &["log", "-1", "--format=%ct", head])
        .ok()
        .and_then(|t| t.parse::<u64>().ok())
        .map_or_else(String::new, |t| {
            format!("--since={}", t.saturating_sub(86_400))
        });
    let range = format!("{base}..{tip}");
    let mut args = vec!["log", "-p", "--no-merges", "--format=medium"];
    if !since.is_empty() {
        args.push(&since);
    }
    args.push(&range);
    patch_ids(repo, &args).contains(&mine)
}

/// The patch ids of what `git <args>` prints, a diff or a `log -p`, piped straight
/// into `git patch-id --verbatim`: as bytes, since a lossy decode would make two
/// different non-UTF-8 changes one, and with whitespace kept (unlike `--stable`),
/// since an indent changed after the merge is work of its own. Line numbers don't
/// count, so a main that moved on still matches. Empty when either fails.
pub(crate) fn patch_ids(repo: &Path, args: &[&str]) -> Vec<String> {
    use std::process::Stdio;
    let git = Git::at(repo, GIT_TIMEOUT);
    let mut full = vec![
        args[0],
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--binary",
    ];
    full.extend(&args[1..]);
    let source = git.command(&full).stdout(Stdio::piped()).spawn();
    let Ok(mut source) = source else {
        return Vec::new();
    };
    let Some(diff) = source.stdout.take() else {
        let _ = source.wait();
        return Vec::new();
    };
    let ids = git
        .command(&["patch-id", "--verbatim"])
        .stdin(diff)
        .output();
    let read = source.wait().is_ok_and(|s| s.success());
    match ids {
        Ok(out) if read && out.status.success() => String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| l.split_whitespace().next().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

/// How long one of the daemon's git reads may take.
pub(crate) const GIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Runs `git` in `dir`, returning what it printed as it is: for `-z` output. A
/// read: `dir` may be a checkout an agent controls, so it goes through
/// [`Git`], which runs nothing the repository's config names (backlog #323).
pub(crate) fn git_raw(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Git::at(dir, GIT_TIMEOUT).run(args)?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Runs `git` in `dir`, returning what it printed, trimmed.
pub(crate) fn git_out(dir: &Path, args: &[&str]) -> Result<String> {
    Ok(git_raw(dir, args)?.trim().to_owned())
}

/// Runs `git` in `dir`, failing with what it printed.
fn git(dir: &Path, args: &[&str]) -> Result<()> {
    let out = Command::new("git")
        .no_window()
        .args(args)
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .output()
        .context("couldn't run git")?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let err = err.trim();
    bail!(
        "git {}: {}",
        args.first().unwrap_or(&""),
        err.strip_prefix("fatal: ").unwrap_or(err)
    )
}

/// `Fix the login bug!` → `fix-the-login-bug`: a branch and folder name. Only ASCII
/// letters, digits and `_` stay, so it is always a valid branch name.
fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 40 {
            break;
        }
    }
    let out = out.trim_matches('-').to_owned();
    if out.is_empty() {
        "session".into()
    } else {
        out
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A repository with one commit and a `src` folder, removed when dropped along
    /// with every worktree made beside it.
    struct Repo(PathBuf);

    impl Repo {
        fn new(tag: &str) -> Repo {
            let base =
                std::env::temp_dir().join(format!("valkyrie-wt-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let main = base.join("app");
            std::fs::create_dir_all(main.join("src")).unwrap();
            std::fs::write(main.join("src/lib.rs"), "").unwrap();
            for args in [
                &["init", "--quiet", "-b", "main"][..],
                &["add", "."],
                &[
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "commit",
                    "--quiet",
                    "-m",
                    "init",
                ],
            ] {
                git(&main, args).unwrap();
            }
            // As `create` canonicalizes: without `\\?\` on Windows.
            Repo(valkyrie_proto::canonical(&base).unwrap())
        }

        fn main(&self) -> PathBuf {
            self.0.join("app")
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn names_a_new_branch_after_the_session_and_keeps_the_subfolder() {
        let repo = Repo::new("named");
        let at = create(&repo.main().join("src"), "", Some("Fix the login bug!"))
            .unwrap()
            .start;
        assert_eq!(at, repo.0.join("app-fix-the-login-bug/src"));
        assert!(at.join("lib.rs").exists());
        assert!(has_branch(&repo.main(), "fix-the-login-bug"));

        // The same name again gets the next free one.
        let again = create(&repo.main(), "", Some("Fix the login bug!"))
            .unwrap()
            .start;
        assert_eq!(again, repo.0.join("app-fix-the-login-bug-2"));
        // As text: `Path`'s `==` ignores a trailing `/`, which a session's `PWD`
        // keeps, and which `sh` (dash) then prints as the folder it's in.
        assert_eq!(
            again.to_str(),
            repo.0.join("app-fix-the-login-bug-2").to_str()
        );
    }

    #[test]
    fn from_a_worktree_the_new_one_still_goes_beside_the_main_checkout() {
        let repo = Repo::new("nested");
        let first = create(&repo.main(), "", None).unwrap().start;
        assert_eq!(first, repo.0.join("app-session"));
        let second = create(&first, "feature/x", None).unwrap().start;
        assert_eq!(second, repo.0.join("app-feature-x"));
    }

    #[test]
    fn checks_out_an_existing_branch() {
        let repo = Repo::new("existing");
        git(&repo.main(), &["branch", "old-work"]).unwrap();
        let at = create(&repo.main(), "old-work", None).unwrap().start;
        assert_eq!(at, repo.0.join("app-old-work"));
    }

    /// The name alone decides: a session whose folder was deleted can still
    /// name its branch (backlog #278).
    #[test]
    fn a_branch_name_is_judged_without_a_folder() {
        assert!(valid("feat/276-tui-home-composer").is_ok());
        for bad in ["bad..name", "-f", "@{-1}", "a b", ""] {
            assert!(valid(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn refuses_outside_git_and_bad_branch_names() {
        let repo = Repo::new("refuse");
        let plain = repo.0.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let err = create(&plain, "", None).unwrap_err().to_string();
        assert!(err.contains("not in a git repository"), "{err}");
        let err = create(&repo.main(), "bad..name", None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("not a valid branch name"), "{err}");
    }

    #[test]
    fn undo_takes_away_the_worktree_and_the_branch_it_made() {
        let repo = Repo::new("undo");
        let made = create(&repo.main(), "", Some("oops")).unwrap();
        made.undo();
        assert!(!repo.0.join("app-oops").exists());
        assert!(!has_branch(&repo.main(), "oops"));

        // A branch that was there before stays.
        git(&repo.main(), &["branch", "keep"]).unwrap();
        create(&repo.main(), "keep", None).unwrap().undo();
        assert!(!repo.0.join("app-keep").exists());
        assert!(has_branch(&repo.main(), "keep"));
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("Fix the login bug!"), "fix-the-login-bug");
        assert_eq!(slug("  --  "), "session");
        assert_eq!(slug("v1.2 release"), "v1-2-release");
        assert_eq!(slug("bump deps.lock"), "bump-deps-lock");
    }

    #[test]
    fn a_shipped_worktree_goes_only_when_clean_and_its_branch_only_when_merged() {
        let repo = Repo::new("remove");
        let clean = create(&repo.main(), "feat/1-x", None).unwrap().start;
        let (gone, said) = remove(&repo.main(), &clean, Some("feat/1-x"), None);
        assert!(gone && !clean.exists(), "{said}");
        assert!(
            !has_branch(&repo.main(), "feat/1-x"),
            "merged (no new commits): {said}"
        );

        let dirty = create(&repo.main(), "fix/2-y", None).unwrap().start;
        std::fs::write(dirty.join("new.txt"), "wip").unwrap();
        let (gone, said) = remove(&repo.main(), &dirty, Some("fix/2-y"), None);
        assert!(!gone && dirty.exists(), "{said}");
        assert!(said.starts_with("kept "), "{said}");

        let ahead = create(&repo.main(), "fix/3-z", None).unwrap().start;
        let commit = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "z",
        ];
        git(&ahead, &commit).unwrap();
        let (gone, said) = remove(&repo.main(), &ahead, Some("fix/3-z"), None);
        assert!(gone && !ahead.exists(), "{said}");
        assert!(
            has_branch(&repo.main(), "fix/3-z"),
            "unmerged work stays: {said}"
        );

        let (gone, _) = remove(&repo.main(), &repo.main(), None, None);
        assert!(
            !gone && repo.main().exists(),
            "the main checkout is never taken"
        );
    }

    /// Backlog #411: a take records only a linked worktree of the item's
    /// repository on the item's branch as its checkout.
    #[test]
    fn a_take_records_only_its_own_worktree_on_the_items_branch() {
        let repo = Repo::new("own");
        let other = Repo::new("own-other");
        let made = create(&repo.main(), "feat/4-next", None).unwrap();
        let at = made.start.clone();
        let main = repo.main();
        let shown = |r: Result<PathBuf>| r.map_err(|e| e.to_string());

        assert_eq!(
            shown(own_checkout(&at, Some(&main), "feat/4-next")),
            Ok(at.clone())
        );
        let refused = |dir: &Path, repo: Option<&Path>, branch: &str, why: &str| {
            let err = shown(own_checkout(dir, repo, branch)).unwrap_err();
            assert!(err.contains(why), "{err}");
        };
        refused(&main, Some(&main), "main", "is the main checkout");
        refused(&at, Some(&main), "feat/5-else", "is on feat/4-next, not");
        refused(
            &at,
            Some(&other.main()),
            "feat/4-next",
            "isn't a worktree of",
        );
        refused(&at.join("src"), Some(&main), "feat/4-next", "top folder");
        refused(&at, None, "feat/4-next", "no repository");
        refused(
            &repo.0.join("gone"),
            Some(&main),
            "feat/4-next",
            "isn't there",
        );
    }

    /// Backlog #238: a worktree git can't delete whole goes back where it was,
    /// not left aside under a name nobody looks for.
    #[cfg(unix)]
    #[test]
    fn a_worktree_git_cant_take_whole_goes_back_where_it_was() {
        use std::os::unix::fs::PermissionsExt;
        let repo = Repo::new("whole");
        let at = create(&repo.main(), "fix/8-w", None).unwrap().start;
        let stuck = at.join("stuck");
        std::fs::create_dir(&stuck).unwrap();
        std::fs::write(stuck.join("f"), "x").unwrap();
        git(&at, &["add", "stuck"]).unwrap();
        let commit = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "w",
        ];
        git(&at, &commit).unwrap();
        let mode = |m| std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(m));
        mode(0o555).unwrap();
        let (gone, said) = remove(&repo.main(), &at, None, None);
        mode(0o755).unwrap();
        assert!(!gone && at.is_dir(), "{said}");
        assert!(said.contains("part of it was already deleted"), "{said}");
        let parent = at.parent().unwrap();
        let aside = std::fs::read_dir(parent)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().contains(".removing-"));
        assert!(!aside, "nothing left aside: {said}");
    }

    #[test]
    fn a_checked_worktree_goes_only_while_its_head_is_what_was_checked() {
        let repo = Repo::new("moved");
        let at = create(&repo.main(), "feat/5-v", None).unwrap().start;
        let checked = git_out(&at, &["rev-parse", "HEAD"]).unwrap();
        let commit = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "v",
        ];
        git(&at, &commit).unwrap();
        let (gone, said) = remove(&repo.main(), &at, Some("feat/5-v"), Some(&checked));
        assert!(!gone && at.exists(), "{said}");
        assert!(said.contains("its HEAD moved"), "{said}");

        // Checked where it is now: it goes, and so does the branch, though `-d`
        // would keep it (its commit isn't in this `HEAD`).
        let now = git_out(&at, &["rev-parse", "HEAD"]).unwrap();
        let (gone, said) = remove(&repo.main(), &at, Some("feat/5-v"), Some(&now));
        assert!(gone && !at.exists(), "{said}");
        assert!(!has_branch(&repo.main(), "feat/5-v"), "{said}");
    }

    #[test]
    fn a_squash_merge_counts_as_merged_and_only_for_exactly_its_change() {
        let repo = Repo::new("squash");
        let commit = |dir: &Path, message: &str| {
            let me = ["-c", "user.name=t", "-c", "user.email=t@t"];
            git(
                dir,
                &[&me[..], &["commit", "--quiet", "-am", message]].concat(),
            )
            .unwrap();
        };
        let squash = |branch: &str| {
            git(&repo.main(), &["merge", "--squash", "--quiet", branch]).unwrap();
            commit(&repo.main(), &format!("{branch} (#1)"));
        };
        // Two commits squashed into one on main, which then moves on.
        let at = create(&repo.main(), "feat/6-s", None).unwrap().start;
        std::fs::write(at.join("src/lib.rs"), "def f():\n    return 1\n").unwrap();
        commit(&at, "one");
        std::fs::write(at.join("src/lib.rs"), "def f():\n    return 2\n").unwrap();
        commit(&at, "two");
        squash("feat/6-s");
        std::fs::write(repo.main().join("README"), "later\n").unwrap();
        git(&repo.main(), &["add", "README"]).unwrap();
        commit(&repo.main(), "later");
        let head = git_out(&at, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(merged_head(&repo.main(), &at), Some(head));
        // An indent changed after the merge is work of its own.
        std::fs::write(at.join("src/lib.rs"), "def f():\nreturn 2\n").unwrap();
        commit(&at, "dedent");
        assert_eq!(merged_head(&repo.main(), &at), None);

        // So is a byte changed in a file that isn't UTF-8.
        let at = create(&repo.main(), "feat/7-b", None).unwrap().start;
        std::fs::write(at.join("src/lib.rs"), b"caf\xe9\n").unwrap();
        commit(&at, "latin-1");
        squash("feat/7-b");
        let merged = merged_head(&repo.main(), &at);
        assert!(merged.is_some());
        std::fs::write(at.join("src/lib.rs"), b"caf\xe8\n").unwrap();
        commit(&at, "another byte");
        assert_eq!(merged_head(&repo.main(), &at), None);
        git(&at, &["reset", "--quiet", "--hard", "HEAD~1"]).unwrap();

        // Shipped once merged: the branch goes too, though `-d` would keep it.
        let (gone, said) = remove(&repo.main(), &at, Some("feat/7-b"), merged.as_deref());
        assert!(gone && !has_branch(&repo.main(), "feat/7-b"), "{said}");
    }

    #[test]
    fn a_branch_is_merged_only_with_work_of_its_own_in_the_default_branch() {
        let repo = Repo::new("branch-merged");
        let main = repo.main();
        let me = ["-c", "user.name=t", "-c", "user.email=t@t"];
        let commit = |dir: &Path, file: &str, message: &str| {
            std::fs::write(dir.join(file), message).unwrap();
            git(dir, &["add", file]).unwrap();
            git(
                dir,
                &[&me[..], &["commit", "--quiet", "-m", message]].concat(),
            )
            .unwrap();
        };
        let here = format!("main at {}", main.display());

        // Fast-forward merged in the main checkout.
        git(&main, &["checkout", "--quiet", "-b", "fix/ff"]).unwrap();
        commit(&main, "ff.txt", "ff");
        git(&main, &["checkout", "--quiet", "main"]).unwrap();
        git(&main, &["merge", "--quiet", "--ff-only", "fix/ff"]).unwrap();
        assert_eq!(branch_merged(&main, "fix/ff"), Ok(here.clone()));

        // Made and never committed on, then main moved past it: an ancestor, but
        // nobody's work.
        git(&main, &["branch", "fix/none"]).unwrap();
        commit(&main, "later.txt", "later");
        assert_eq!(
            branch_merged(&main, "fix/none"),
            Err("no commits of its own".into())
        );

        // Squash-merged from a worktree: not an ancestor, its change is one commit.
        let at = create(&main, "fix/sq", None).unwrap().start;
        commit(&at, "sq.txt", "one");
        commit(&at, "sq.txt", "two");
        git(&main, &["merge", "--squash", "--quiet", "fix/sq"]).unwrap();
        git(
            &main,
            &[&me[..], &["commit", "--quiet", "-m", "sq (#2)"]].concat(),
        )
        .unwrap();
        assert_eq!(branch_merged(&main, "fix/sq"), Ok(here.clone()));

        let at = create(&main, "fix/open", None).unwrap().start;
        commit(&at, "open.txt", "wip");
        assert_eq!(branch_merged(&main, "fix/open"), Err("not merged".into()));
        assert_eq!(
            branch_merged(&main, "fix/gone"),
            Err("branch fix/gone not found".into())
        );
        assert_eq!(
            branch_merged(&main, "main"),
            Err("main is the default branch".into())
        );
        assert!(branch_merged(&main, "-x").is_err());

        // Only on origin: merged with a merge commit there, then cloned.
        git(&main, &["checkout", "--quiet", "-b", "fix/remote"]).unwrap();
        commit(&main, "remote.txt", "remote");
        git(&main, &["checkout", "--quiet", "main"]).unwrap();
        let no_ff = ["merge", "--quiet", "--no-ff", "-m", "merge", "fix/remote"];
        git(&main, &[&me[..], &no_ff[..]].concat()).unwrap();
        git(&main, &["branch", "fix/tip"]).unwrap();
        git(&main, &["branch", "fix/old", "HEAD~3"]).unwrap();
        let clone = repo.0.join("clone");
        let from = main.to_string_lossy().into_owned();
        let to = clone.to_string_lossy().into_owned();
        git(&repo.0, &["clone", "--quiet", &from, &to]).unwrap();
        assert_eq!(
            branch_merged(&clone, "fix/remote"),
            Ok("origin/main".into())
        );
        // Checked out from origin, nothing committed here: its reflog shows no work,
        // but its head is off main's own history, merged with a merge commit.
        git(
            &clone,
            &["branch", "--quiet", "fix/remote", "origin/fix/remote"],
        )
        .unwrap();
        assert_eq!(
            branch_merged(&clone, "fix/remote"),
            Ok("origin/main".into())
        );
        // Its head is the tip itself: nothing to tell it from a fresh branch.
        assert_eq!(
            branch_merged(&clone, "fix/tip"),
            Err("no commits of its own".into())
        );
        // Pushed from an older main with nothing on it: on main's own history.
        assert_eq!(
            branch_merged(&clone, "fix/old"),
            Err("no commits of its own".into())
        );
    }

    #[test]
    fn a_pushed_branch_whose_commits_came_by_rebase_is_work() {
        let repo = Repo::new("branch-rebased");
        let main = repo.main();
        let me = ["-c", "user.name=t", "-c", "user.email=t@t"];
        let commit = |dir: &Path, file: &str| {
            std::fs::write(dir.join(file), file).unwrap();
            git(dir, &["add", file]).unwrap();
            git(dir, &[&me[..], &["commit", "--quiet", "-m", file]].concat()).unwrap();
        };
        // The work is made on a branch elsewhere, then merged with a merge commit.
        git(&main, &["checkout", "--quiet", "-b", "fix/src"]).unwrap();
        commit(&main, "a.txt");
        commit(&main, "b.txt");
        git(&main, &["checkout", "--quiet", "main"]).unwrap();
        let no_ff = ["merge", "--quiet", "--no-ff", "-m", "merge", "fix/src"];
        git(&main, &[&me[..], &no_ff[..]].concat()).unwrap();
        let clone = repo.0.join("clone");
        let from = main.to_string_lossy().into_owned();
        let to = clone.to_string_lossy().into_owned();
        git(&repo.0, &["clone", "--quiet", &from, &to]).unwrap();
        // Made with `checkout -b`, its commits arrived by rebase: the reflog has
        // no `commit`, only `rebase (finish)`.
        git(
            &clone,
            &["checkout", "--quiet", "-b", "fix/rebased", "main~1"],
        )
        .unwrap();
        let rebase = ["rebase", "--quiet", "origin/fix/src"];
        git(&clone, &[&me[..], &rebase[..]].concat()).unwrap();
        // Not pushed: nothing says the work isn't just main's own history.
        assert_eq!(
            branch_merged(&clone, "fix/rebased"),
            Err("no commits of its own".into())
        );
        // Pushed as it is: judged as origin's copy would be.
        git(
            &clone,
            &[
                "update-ref",
                "refs/remotes/origin/fix/rebased",
                "fix/rebased",
            ],
        )
        .unwrap();
        assert_eq!(
            branch_merged(&clone, "fix/rebased"),
            Ok("origin/main".into())
        );
        // A pushed empty branch, its head a tip's ancestor, is still nobody's work.
        git(&clone, &["branch", "fix/empty", "main~1"]).unwrap();
        git(
            &clone,
            &["update-ref", "refs/remotes/origin/fix/empty", "fix/empty"],
        )
        .unwrap();
        assert_eq!(
            branch_merged(&clone, "fix/empty"),
            Err("no commits of its own".into())
        );
    }

    #[test]
    fn a_pull_or_reset_onto_main_isnt_work() {
        let repo = Repo::new("branch-moved");
        let main = repo.main();
        let me = ["-c", "user.name=t", "-c", "user.email=t@t"];
        let commit = |message: &str| {
            std::fs::write(main.join(message), message).unwrap();
            git(&main, &["add", message]).unwrap();
            git(
                &main,
                &[&me[..], &["commit", "--quiet", "-m", message]].concat(),
            )
            .unwrap();
        };
        git(&main, &["branch", "fix/pulled"]).unwrap();
        git(&main, &["branch", "fix/reset"]).unwrap();
        commit("later");
        // Brought up to main, as `git pull --ff-only` does, and moved there by hand.
        git(&main, &["checkout", "--quiet", "fix/pulled"]).unwrap();
        let pull = ["pull", "--quiet", "--ff-only", ".", "main"];
        git(&main, &[&me[..], &pull[..]].concat()).unwrap();
        git(&main, &["checkout", "--quiet", "fix/reset"]).unwrap();
        git(&main, &["reset", "--quiet", "--hard", "main"]).unwrap();
        git(&main, &["checkout", "--quiet", "main"]).unwrap();
        for branch in ["fix/pulled", "fix/reset"] {
            assert_eq!(
                branch_merged(&main, branch),
                Err("no commits of its own".into()),
                "{branch}"
            );
        }
        // A branch committed to in a worktree is judged from the repository: the
        // two share it.
        let at = create(&main, "fix/wt", None).unwrap().start;
        assert_eq!(
            branch_merged(&main, "fix/wt"),
            Err("no commits of its own".into())
        );
        std::fs::write(at.join("wt.txt"), "wt").unwrap();
        git(&at, &["add", "wt.txt"]).unwrap();
        git(&at, &[&me[..], &["commit", "--quiet", "-m", "wt"]].concat()).unwrap();
        assert_eq!(branch_merged(&main, "fix/wt"), Err("not merged".into()));
        git(&main, &["merge", "--quiet", "--ff-only", "fix/wt"]).unwrap();
        let here = format!("main at {}", main.display());
        assert_eq!(branch_merged(&main, "fix/wt"), Ok(here));
    }

    #[test]
    fn a_branch_made_on_a_feature_merged_since_isnt_work() {
        let repo = Repo::new("branch-stacked");
        let main = repo.main();
        let me = ["-c", "user.name=t", "-c", "user.email=t@t"];
        git(&main, &["checkout", "--quiet", "-b", "feat/y"]).unwrap();
        std::fs::write(main.join("y.txt"), "y").unwrap();
        git(&main, &["add", "y.txt"]).unwrap();
        git(
            &main,
            &[&me[..], &["commit", "--quiet", "-m", "y"]].concat(),
        )
        .unwrap();
        // `Created from feat/y`, and a launch's worktree made while the main
        // checkout is on feat/y (`Created from HEAD`): nothing of their own.
        git(&main, &["branch", "fix/x", "feat/y"]).unwrap();
        create(&main, "fix/n", None).unwrap();
        git(&main, &["checkout", "--quiet", "main"]).unwrap();
        let no_ff = [
            "merge",
            "--quiet",
            "--no-ff",
            "-m",
            "merge feat/y",
            "feat/y",
        ];
        git(&main, &[&me[..], &no_ff[..]].concat()).unwrap();
        for branch in ["fix/x", "fix/n"] {
            assert_eq!(
                branch_merged(&main, branch),
                Err("no commits of its own".into()),
                "{branch}"
            );
        }
        let here = format!("main at {}", main.display());
        assert_eq!(branch_merged(&main, "feat/y"), Ok(here));
    }

    #[test]
    fn a_fast_forward_on_the_branch_isnt_work_but_a_merge_commit_is() {
        let repo = Repo::new("branch-ff");
        let main = repo.main();
        let me = ["-c", "user.name=t", "-c", "user.email=t@t"];
        let commit = |message: &str| {
            std::fs::write(main.join(message), message).unwrap();
            git(&main, &["add", message]).unwrap();
            git(
                &main,
                &[&me[..], &["commit", "--quiet", "-m", message]].concat(),
            )
            .unwrap();
        };
        git(&main, &["branch", "fix/ff"]).unwrap();
        git(&main, &["branch", "fix/merge"]).unwrap();
        commit("later");
        // `merge main: Fast-forward`: only moved along main.
        git(&main, &["checkout", "--quiet", "fix/ff"]).unwrap();
        git(&main, &["merge", "--quiet", "--ff-only", "main"]).unwrap();
        git(&main, &["checkout", "--quiet", "main"]).unwrap();
        assert_eq!(
            branch_merged(&main, "fix/ff"),
            Err("no commits of its own".into())
        );
        // A real merge commit is work: here not merged back yet, then merged.
        git(&main, &["checkout", "--quiet", "fix/merge"]).unwrap();
        let no_ff = ["merge", "--quiet", "--no-ff", "-m", "merge main", "main"];
        git(&main, &[&me[..], &no_ff[..]].concat()).unwrap();
        git(&main, &["checkout", "--quiet", "main"]).unwrap();
        assert_eq!(branch_merged(&main, "fix/merge"), Err("not merged".into()));
        git(&main, &["merge", "--quiet", "--ff-only", "fix/merge"]).unwrap();
        let here = format!("main at {}", main.display());
        assert_eq!(branch_merged(&main, "fix/merge"), Ok(here));
    }

    #[test]
    fn facts_count_commits_and_what_isnt_committed() {
        let repo = Repo::new("facts");
        assert!(facts(&repo.main(), &repo.main()).is_none());
        let at = create(&repo.main(), "fix/4-w", None).unwrap().start;
        let fresh = facts(&repo.main(), &at).unwrap();
        assert_eq!(
            (
                fresh.branch.as_str(),
                fresh.ahead,
                fresh.diff.as_str(),
                fresh.dirty
            ),
            ("fix/4-w", 0, "", 0)
        );
        std::fs::write(at.join("src/lib.rs"), "fn a() {}\n").unwrap();
        let commit = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "--quiet",
            "-am",
            "add a",
        ];
        git(&at, &commit).unwrap();
        std::fs::write(at.join("new.txt"), "wip\n").unwrap();
        let f = facts(&repo.main(), &at).unwrap();
        assert_eq!((f.ahead, f.dirty), (1, 1));
        assert!(f.commits[0].ends_with(" add a"), "{:?}", f.commits);
        assert!(
            f.diff.starts_with("1 file changed, 1 insertion"),
            "{}",
            f.diff
        );
        std::fs::remove_dir_all(&at).unwrap();
        assert!(facts(&repo.main(), &at).is_none());
    }

    /// Arms a checkout's own config to run a command on any git read that looks at
    /// its files or prints a diff: an fsmonitor, a clean filter and a diff driver
    /// named by `.gitattributes`, a hook. Returns the file the command would make.
    #[cfg(unix)]
    pub(crate) fn arm(checkout: &Path) -> PathBuf {
        let ran = checkout.with_extension("ran");
        let _ = std::fs::remove_file(&ran);
        let touch = format!("touch '{}'", ran.display());
        let hooks = checkout.with_extension("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let hook = hooks.join("post-index-change");
        std::fs::write(&hook, format!("#!/bin/sh\n{touch}\n")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        git(checkout, &["config", "extensions.worktreeConfig", "true"]).unwrap();
        for (key, value) in [
            ("core.fsmonitor", touch.as_str()),
            ("filter.x.clean", touch.as_str()),
            ("filter.x.process", touch.as_str()),
            ("diff.x.textconv", touch.as_str()),
            ("diff.x.command", touch.as_str()),
            ("merge.x.driver", touch.as_str()),
            ("core.hooksPath", hooks.to_str().unwrap()),
        ] {
            git(checkout, &["config", "--worktree", key, value]).unwrap();
        }
        std::fs::write(
            checkout.join(".gitattributes"),
            "* filter=x diff=x merge=x\n",
        )
        .unwrap();
        ran
    }

    /// The daemon reads a session's checkout without running anything its config
    /// names (backlog #323): a sandboxed agent could otherwise run a command
    /// outside its sandbox through the daemon.
    #[cfg(unix)]
    #[test]
    fn reading_a_checkout_runs_nothing_its_config_names() {
        let repo = Repo::new("hostile");
        let at = create(&repo.main(), "fix/5-h", None).unwrap().start;
        std::fs::write(at.join("src/lib.rs"), "fn a() {}\n").unwrap();
        let commit = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qam",
            "a",
        ];
        git(&at, &commit).unwrap();
        let ran = arm(&at);
        std::fs::write(at.join("src/lib.rs"), "fn b() {}\n").unwrap();
        let checks: [(&str, &dyn Fn()); 5] = [
            ("facts", &|| assert!(facts(&repo.main(), &at).is_some())),
            ("survey", &|| {
                survey(&repo.main(), false).unwrap();
            }),
            ("unchanged", &|| {
                unchanged(&at, "x");
            }),
            ("work state", &|| {
                crate::work::state(&at, &|_, _| crate::work::Pr::Unknown);
            }),
            ("patch ids", &|| {
                assert_eq!(patch_ids(&at, &["diff", "HEAD~1", "HEAD"]).len(), 1);
            }),
        ];
        for (what, check) in checks {
            check();
            assert!(!ran.exists(), "{what} ran the checkout's command");
        }
    }
}
