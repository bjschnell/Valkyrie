//! Where an agent left its work when its turn ended (ADR-0013 §1): read from git
//! (and `gh` for the pull request) where the agent's work is, the directory it
//! ran in or its backlog item's worktree (`state_for`), so a stop that leaves work
//! short of shipping is seen whatever the agent's reply says.

use crate::worktree::{default_branch, git_out};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;
pub use valkyrie_context::policy::Check;
use valkyrie_proto::{Item, PrChecks};

/// Longest a `gh` lookup may take; the answer is only for the record, so a slow
/// network loses it rather than holding anything up.
pub const GH_TIMEOUT: Duration = Duration::from_secs(10);

/// How far a stop's work got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Nothing left to ship: the default branch, a detached head, a branch with no
    /// work of its own, or one whose pull request is open and not failing (or
    /// merged, or closed).
    Clean,
    /// A branch with changes to tracked files not committed. Untracked files
    /// alone don't count: they're as often a tool's state or scratch left out of
    /// `.gitignore` as work, and counting them blocked every stop for good (#357).
    Uncommitted,
    /// Committed, not on its upstream (or, with none, not on the default branch).
    Unpushed,
    /// Pushed, with no pull request.
    NoPr,
    /// Its pull request's checks failed.
    PrRed,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Clean => "clean",
            State::Uncommitted => "uncommitted",
            State::Unpushed => "unpushed",
            State::NoPr => "no-pr",
            State::PrRed => "pr-red",
        }
    }
}

/// A branch's pull request, as far as `gh` could tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pr {
    /// `gh` says there's none.
    None,
    Open {
        url: String,
        /// Its failed checks; none: green or still running.
        failed: Vec<Check>,
        /// The branch it targets, when GitHub says it conflicts with it. `None`
        /// when it merges cleanly or GitHub hasn't worked that out yet.
        conflicts: Option<String>,
        /// The commit it's at (`headRefOid`); empty when `gh` didn't say.
        head: String,
        /// Every check has finished and GitHub knows whether it merges: what the
        /// read says about red and conflicting is final for this head.
        settled: bool,
        /// Who opened it (`author.login`); empty when `gh` didn't say.
        author: String,
    },
    Merged {
        url: String,
        /// The branch it merged into; empty when `gh` didn't say.
        base: String,
        /// The head commit that merged; empty when `gh` didn't say.
        head: String,
        /// The commit it merged as (`mergeCommit`); empty when `gh` didn't say.
        commit: String,
        /// Who opened it (`author.login`); empty when `gh` didn't say.
        author: String,
    },
    /// Closed without merging.
    Closed { url: String },
    /// No `gh`, not signed in, not a GitHub remote, offline, too slow.
    Unknown,
}

impl Pr {
    /// A merged pull request the tests' user opened into `main`.
    #[cfg(test)]
    pub(crate) fn merged(url: impl Into<String>) -> Self {
        Pr::Merged {
            url: url.into(),
            base: "main".into(),
            head: String::new(),
            commit: String::new(),
            author: "me".into(),
        }
    }

    /// Its URL, when there is one.
    pub(crate) fn url(&self) -> Option<&str> {
        match self {
            Pr::Open { url, .. } | Pr::Merged { url, .. } | Pr::Closed { url } => Some(url),
            Pr::None | Pr::Unknown => None,
        }
    }

    /// An open pull request with failed checks.
    pub fn red(&self) -> bool {
        matches!(self, Pr::Open { failed, .. } if !failed.is_empty())
    }
}

/// Looks a pull request up from a directory (see `gh_pr`); may block.
pub type PrLookup = std::sync::Arc<dyn Fn(&Path, &str) -> Pr + Send + Sync>;

/// The default branch of the repository `dir` is in (see `default_branch`).
pub fn default_branch_at(dir: &Path) -> Option<String> {
    default_branch(dir)
}

/// The commit checked out in `dir`; `None` outside git or before the first commit.
pub fn head_commit(dir: &Path) -> Option<String> {
    git_out(dir, &["rev-parse", "--verify", "--quiet", "HEAD"]).ok()
}

/// The branch checked out in `dir`; `None` on a detached head or outside git.
pub fn current_branch(dir: &Path) -> Option<String> {
    git_out(dir, &["symbolic-ref", "--quiet", "--short", "HEAD"]).ok()
}

/// Whether the user marked `branch`'s work in `dir` local, not to be shipped
/// (#406): `git config branch.<branch>.valk-ship local` for one branch, or
/// `git config valk.ship local` for a whole repository (or, globally, every one).
pub fn ships_local(dir: &Path, branch: &str) -> bool {
    let local = |key: &str| git_out(dir, &["config", "--get", key]).is_ok_and(|v| v == "local");
    (!branch.is_empty() && local(&format!("branch.{branch}.valk-ship"))) || local("valk.ship")
}

/// Where Valkyrie tells a session it started which directory it was launched in,
/// for its hooks to know its own checkout from one its shell moved into.
pub const LAUNCH_ENV: &str = "VALK_LAUNCH_DIR";

/// The work at a stop in `cwd` of a session on `item`, launched in `launch` (see
/// `state_for` and `judged`). `None` outside a git repository, or in a checkout
/// that isn't the session's.
pub fn at(cwd: &Path, item: Option<&Item>, launch: Option<&Path>) -> Option<Value> {
    // Another session's checkout says nothing about this session's work.
    judged(cwd, item, launch)?;
    let (state, branch, pr, _) = state_for(cwd, item, launch, &|dir, which| {
        gh_pr(dir, which, GH_TIMEOUT)
    })?;
    Some(json!({"state": state.as_str(), "branch": branch, "pr": pr}))
}

/// The state, the branch (when there is one) and the pull request's URL (when
/// one was found), with `pr` looking the pull request up for a branch.
pub fn state(
    cwd: &Path,
    pr: &dyn Fn(&Path, &str) -> Pr,
) -> Option<(State, Option<String>, Option<String>)> {
    git_out(cwd, &["rev-parse", "--is-inside-work-tree"]).ok()?;
    let Ok(branch) = git_out(cwd, &["symbolic-ref", "--quiet", "--short", "HEAD"]) else {
        return Some((State::Clean, None, None));
    };
    let default = default_branch(cwd);
    if default.as_deref() == Some(branch.as_str()) {
        return Some((State::Clean, Some(branch), None));
    }
    let dirty = git_out(cwd, &["status", "--porcelain", "--untracked-files=no"])
        .is_ok_and(|s| !s.is_empty());
    if dirty {
        return Some((State::Uncommitted, Some(branch), None));
    }
    let ahead = |range: &str| {
        git_out(cwd, &["rev-list", "--count", range])
            .ok()
            .and_then(|n| n.parse::<u32>().ok())
    };
    let upstream = git_out(
        cwd,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
    );
    if upstream.is_err() {
        // Never pushed: work of its own is commits neither the default branch nor
        // any remote branch has got. A branch cut from another's pushed work
        // carries that work's commits, and they're the other branch's to ship
        // (#371).
        let base = default.and_then(|d| {
            [format!("origin/{d}"), d]
                .into_iter()
                .find(|r| git_out(cwd, &["rev-parse", "--verify", "--quiet", r.as_str()]).is_ok())
        });
        let work = base.and_then(|b| {
            git_out(
                cwd,
                &["rev-list", "--count", "HEAD", "--not", &b, "--remotes"],
            )
            .ok()
            .and_then(|n| n.parse::<u32>().ok())
        });
        if work.unwrap_or(0) == 0 {
            return Some((State::Clean, Some(branch), None));
        }
        // Pushed once and its remote branch since deleted, as the forge does after
        // a merge: a squash merge leaves these commits off the default branch, so
        // its pull request says whether they're done with (#82).
        let tracked = git_out(cwd, &["config", &format!("branch.{branch}.merge")]).is_ok();
        if tracked && let Pr::Merged { url, .. } | Pr::Closed { url } = pr(cwd, &branch) {
            return Some((State::Clean, Some(branch), Some(url)));
        }
        return Some((State::Unpushed, Some(branch), None));
    }
    if ahead("@{upstream}..HEAD").unwrap_or(0) > 0 {
        return Some((State::Unpushed, Some(branch), None));
    }
    // Cut from the default branch and tracking it (`git worktree add -b X <path>
    // origin/main`), it tracks that: nothing past it is nothing of its own yet.
    let merge = git_out(cwd, &["config", &format!("branch.{branch}.merge")]).ok();
    if default
        .as_deref()
        .is_some_and(|d| merge.as_deref() == Some(format!("refs/heads/{d}").as_str()))
    {
        return Some((State::Clean, Some(branch), None));
    }
    let (state, url) = match pr(cwd, &branch) {
        Pr::None => (State::NoPr, None),
        Pr::Open { url, failed, .. } if !failed.is_empty() => (State::PrRed, Some(url)),
        Pr::Open { url, .. } | Pr::Merged { url, .. } | Pr::Closed { url } => {
            (State::Clean, Some(url))
        }
        Pr::Unknown => (State::Clean, None),
    };
    Some((state, Some(branch), url))
}

/// The work at a stop of a session on `item`, with the directory it
/// was read in. A session that took another item and works it in a worktree of
/// its own stops with its cwd where it began, so the item says where to look:
/// its launch's checkout, or the worktree its branch is checked out in, and its
/// pull request (by URL, which `gh` finds whatever the branch is called) when the
/// branch read is the item's. Its branch checked out nowhere, or no item: `cwd`.
///
/// The session's `launch` checkout stays its own too (#415): a session whose PR
/// waits on review builds the next piece elsewhere, and fixes review comments in
/// the launch, on the PR's branch. With the piece clean, work left there is what
/// the stop reports, read in the launch. A launch in another repository (#406)
/// isn't this work's.
pub fn state_for(
    cwd: &Path,
    item: Option<&Item>,
    launch: Option<&Path>,
    pr: &dyn Fn(&Path, &str) -> Pr,
) -> Option<(State, Option<String>, Option<String>, PathBuf)> {
    use valkyrie_context::project::{checkout, in_git, root};
    let dir = dir(cwd, item);
    let lookup = |dir: &Path, branch: &str| match item {
        Some(Item {
            branch: Some(b),
            pr: Some(url),
            ..
        }) if b == branch => pr(dir, url),
        _ => pr(dir, branch),
    };
    let (here, branch, url) = state(&dir, &lookup)?;
    if here == State::Clean
        && let Some(launch) = launch.filter(|l| l.is_dir() && in_git(l))
        && checkout(launch) != checkout(&dir)
        && root(launch) == root(&dir)
        && let Some((left, b, u)) = state(launch, &lookup).filter(|(s, ..)| *s != State::Clean)
    {
        return Some((left, b, u, launch.to_path_buf()));
    }
    Some((here, branch, url, dir))
}

/// Where a stop in `cwd` of a session on `item`, launched in `launch`, is judged:
/// its work's directory (`dir`), or `None` when `cwd` is a checkout that isn't
/// the session's (`owns`).
pub fn judged(cwd: &Path, item: Option<&Item>, launch: Option<&Path>) -> Option<PathBuf> {
    let dir = dir(cwd, item);
    (dir != cwd || owns(cwd, item, launch)).then_some(dir)
}

/// Where a session on `item` in `cwd` has its work (see `state_for`).
pub fn dir(cwd: &Path, item: Option<&Item>) -> PathBuf {
    item.and_then(|item| item_dir(cwd, item))
        .unwrap_or_else(|| cwd.to_path_buf())
}

/// Whether a stop in `cwd` is the work of a session on `item` launched in
/// `launch`: `cwd` is in the launch's checkout (or a checkout nested
/// in it: a submodule, a worktree kept inside the repository) or the item's, or
/// has the item's branch checked out. A shell that moved into another session's
/// checkout doesn't make that checkout's work this session's. A launch that's
/// gone (its worktree removed) leaves only the item's. No launch known (a session
/// Valkyrie didn't start), or one outside git, or a `cwd` outside git: `cwd`, as
/// before.
pub fn owns(cwd: &Path, item: Option<&Item>, launch: Option<&Path>) -> bool {
    use valkyrie_context::project::{checkout, in_git};
    let Some(launch) = launch.filter(|l| !l.exists() || in_git(l)) else {
        return true;
    };
    if !in_git(cwd) {
        return true;
    }
    let here = checkout(cwd);
    if launch.exists() && here.starts_with(checkout(launch)) {
        return true;
    }
    item.is_some_and(|item| {
        item.checkout
            .as_deref()
            .is_some_and(|c| c.is_dir() && checkout(c) == here)
            || item
                .branch
                .as_deref()
                .is_some_and(|b| current_branch(cwd).as_deref() == Some(b))
    })
}

/// Where `item`'s branch is checked out, when that's not `cwd`.
fn item_dir(cwd: &Path, item: &Item) -> Option<PathBuf> {
    let branch = item.branch.as_deref()?;
    if current_branch(cwd).as_deref() == Some(branch) {
        return None;
    }
    if let Some(checkout) = item.checkout.as_ref().filter(|c| c.is_dir())
        && current_branch(checkout).as_deref() == Some(branch)
    {
        return Some(checkout.clone());
    }
    let repo = item
        .project
        .as_deref()
        .filter(|p| p.is_dir())
        .unwrap_or(cwd);
    let listed = git_out(repo, &["worktree", "list", "--porcelain", "-z"]).ok()?;
    let want = format!("branch refs/heads/{branch}");
    listed.split("\0\0").find_map(|block| {
        let mut fields = block.split('\0');
        let path = fields.next()?.strip_prefix("worktree ")?;
        fields
            .any(|f| f == want)
            .then(|| PathBuf::from(path))
            .filter(|p| p.is_dir())
    })
}

const VIEW: &str =
    "state,url,statusCheckRollup,mergeable,baseRefName,headRefOid,mergeCommit,author";

/// Asks `gh` about a pull request, giving up after `timeout`: `which` is a
/// branch of the repository `cwd` is in, or the pull request's URL.
pub fn gh_pr(cwd: &Path, which: &str, timeout: Duration) -> Pr {
    gh_view(cwd, which, timeout).0
}

/// `gh_pr`, with how far an open one's checks are.
pub(crate) fn gh_view(cwd: &Path, which: &str, timeout: Duration) -> (Pr, Option<Checks>) {
    let out = match crate::supervise::gh(cwd, &["pr", "view", which, "--json", VIEW], timeout) {
        Ok(out) => out,
        Err(e) if format!("{e:#}").contains("no pull requests found") => return (Pr::None, None),
        Err(_) => return (Pr::Unknown, None),
    };
    match serde_json::from_str::<Value>(&out) {
        Ok(v) => read_pr(&v, crate::session::now_ms() / 1000),
        Err(_) => (Pr::Unknown, None),
    }
}

/// How far the checks on a pull request are, from one read of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Checks {
    pub said: PrChecks,
    /// One is running, or the last finished so lately that a job waiting for it may
    /// not be listed yet (`GAP_SECS`).
    pub running: bool,
}

/// A job behind another's `needs:` is listed seconds after that one is done. Until
/// this long after the last check finished, nothing running doesn't mean all passed.
const GAP_SECS: u64 = 20;

/// A check run is done once it's COMPLETED; a commit status while PENDING or
/// EXPECTED isn't.
fn unfinished(c: &Value) -> bool {
    c["status"].as_str().is_some_and(|s| s != "COMPLETED")
        || matches!(c["state"].as_str(), Some("PENDING" | "EXPECTED"))
}

/// How far the checks in `rollup` are, without those a later run replaced.
fn checks(rollup: &[&Value], runs: &[WorkflowRun], now: u64) -> Checks {
    let secs = |c: &Value, key: &str| -> Option<u64> {
        let at: jiff::Timestamp = check_time(c, key)?.parse().ok()?;
        u64::try_from(at.as_second()).ok()
    };
    let counted: Vec<&Value> = rollup
        .iter()
        .copied()
        .filter(|c| !superseded(c, runs))
        .collect();
    let done = counted.iter().filter(|c| !unfinished(c)).count();
    // One that ended in this clock's future says nothing: the clocks differ.
    let just_ended = counted
        .iter()
        .filter_map(|c| secs(c, "completedAt"))
        .any(|end| end + GAP_SECS > now && end <= now + GAP_SECS);
    Checks {
        said: PrChecks {
            done: done as u32,
            total: counted.len() as u32,
            started_at: counted.iter().filter_map(|c| secs(c, "startedAt")).min(),
        },
        running: done < counted.len() || just_ended,
    }
}

/// `gh pr view --json state,url,statusCheckRollup,mergeable,baseRefName,headRefOid,mergeCommit,author`,
/// read at `now`, with how far an open one's checks are.
pub(crate) fn read_pr(v: &Value, now: u64) -> (Pr, Option<Checks>) {
    let url = v["url"].as_str().unwrap_or("").to_owned();
    match v["state"].as_str() {
        Some("OPEN") => {}
        Some("MERGED") => {
            let text = |v: &Value| v.as_str().unwrap_or("").to_owned();
            let merged = Pr::Merged {
                url,
                base: text(&v["baseRefName"]),
                head: text(&v["headRefOid"]),
                commit: text(&v["mergeCommit"]["oid"]),
                author: text(&v["author"]["login"]),
            };
            return (merged, None);
        }
        Some("CLOSED") => return (Pr::Closed { url }, None),
        _ => return (Pr::Unknown, None),
    }
    // A check run has a conclusion once it's done; a commit status, a state.
    const FAILED: &[&str] = &[
        "FAILURE",
        "ERROR",
        "TIMED_OUT",
        "CANCELLED",
        "ACTION_REQUIRED",
        "STARTUP_FAILURE",
    ];
    let rollup: Vec<&Value> = v["statusCheckRollup"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    let text = |c: &Value, keys: &[&str]| {
        keys.iter()
            .find_map(|k| c[*k].as_str().filter(|s| !s.is_empty()))
            .unwrap_or("")
            .to_owned()
    };
    let name = |c: &Value| match (text(c, &["workflowName"]), text(c, &["name", "context"])) {
        (w, n) if w.is_empty() || n.is_empty() => format!("{w}{n}"),
        (w, n) => format!("{w} / {n}"),
    };
    let is = |c: &Value, which: &[&str]| {
        ["conclusion", "state"]
            .iter()
            .filter_map(|k| c[*k].as_str())
            .any(|s| which.contains(&s))
    };
    // A cancel says nothing of the code, and a push and its pull request each run
    // CI on the same commit: one cancelled (a job that never got a runner, say)
    // while the other passed it isn't red (#83).
    let passed: Vec<String> = rollup
        .iter()
        .filter(|c| is(c, &["SUCCESS"]))
        .map(|c| name(c))
        .collect();
    let runs = workflow_runs(&rollup);
    let failed = rollup
        .iter()
        .filter(|c| is(c, FAILED))
        .filter(|c| !(is(c, &["CANCELLED"]) && passed.contains(&name(c))))
        .filter(|c| !superseded(c, &runs))
        .map(|c| {
            let url = text(c, &["detailsUrl", "targetUrl"]);
            Check {
                name: name(c),
                run: actions_run(&url),
                url,
                cancelled: is(c, &["CANCELLED"]),
            }
        })
        .collect();
    let checks = checks(&rollup, &runs, now);
    let settled =
        !checks.running && matches!(v["mergeable"].as_str(), Some("MERGEABLE" | "CONFLICTING"));
    let conflicts = (v["mergeable"].as_str() == Some("CONFLICTING")).then(|| {
        v["baseRefName"]
            .as_str()
            .filter(|b| !b.is_empty())
            .unwrap_or("its base branch")
            .to_owned()
    });
    let open = Pr::Open {
        url,
        failed,
        conflicts,
        head: v["headRefOid"].as_str().unwrap_or("").to_owned(),
        settled,
        author: v["author"]["login"].as_str().unwrap_or("").to_owned(),
    };
    (open, Some(checks))
}

/// One GitHub Actions run's checks on a commit, without the ones it skipped: those
/// say nothing, and their times are off by a second.
struct WorkflowRun<'a> {
    workflow: &'a str,
    id: u64,
    checks: Vec<&'a Value>,
}

/// The checks on a commit by the Actions run they came from. GitHub lists every
/// run's, not only the newest's.
fn workflow_runs<'a>(rollup: &[&'a Value]) -> Vec<WorkflowRun<'a>> {
    let mut runs: Vec<WorkflowRun> = Vec::new();
    for &c in rollup {
        let Some(id) = c["detailsUrl"].as_str().and_then(actions_run) else {
            continue;
        };
        if c["conclusion"] == "SKIPPED" {
            continue;
        }
        match runs.iter_mut().find(|r| r.id == id) {
            Some(run) => run.checks.push(c),
            None => runs.push(WorkflowRun {
                workflow: c["workflowName"].as_str().unwrap_or(""),
                id,
                checks: vec![c],
            }),
        }
    }
    runs
}

/// A check's `startedAt` or `completedAt`. All are UTC in one format, so they
/// compare as text; `gh` prints year 1 for one that hasn't happened.
fn check_time<'a>(check: &'a Value, key: &str) -> Option<&'a str> {
    check[key]
        .as_str()
        .filter(|t| !t.is_empty() && !t.starts_with("0001-"))
}

impl WorkflowRun<'_> {
    fn started(&self) -> Option<&str> {
        self.checks
            .iter()
            .filter_map(|c| check_time(c, "startedAt"))
            .min()
    }

    /// When its last check finished; `None` while one hasn't.
    fn ended(&self) -> Option<&str> {
        let ends: Option<Vec<&str>> = self
            .checks
            .iter()
            .map(|c| check_time(c, "completedAt"))
            .collect();
        ends?.into_iter().max()
    }

    fn check(&self, name: &Value) -> Option<&Value> {
        self.checks.iter().copied().find(|c| c["name"] == *name)
    }

    /// The failed check that ran after all the others and so sums the run up, as
    /// this repository's `CI Pass` does.
    fn failed_gate(&self) -> Option<&Value> {
        self.checks.iter().copied().find(|gate| {
            let start = check_time(gate, "startedAt");
            gate["conclusion"] == "FAILURE"
                && self.checks.len() > 1
                && self
                    .checks
                    .iter()
                    .filter(|c| c["name"] != gate["name"])
                    .all(|c| check_time(c, "completedAt").is_some_and(|end| Some(end) <= start))
        })
    }
}

/// Whether a later run of the same workflow on the same commit replaced this
/// check's result (#705), as GitHub's own merge check has it: it ran the check
/// again, or it passed the gate the check's run failed (a job only the older run
/// had, such as macOS before its label came off). A run that overlaps isn't later:
/// a push and its pull request each run CI, and a failure in either counts (#83).
fn superseded(check: &Value, runs: &[WorkflowRun]) -> bool {
    let Some(run) = check["detailsUrl"]
        .as_str()
        .and_then(actions_run)
        .and_then(|id| runs.iter().find(|r| r.id == id))
    else {
        return false;
    };
    let Some(ended) = run.ended() else {
        return false;
    };
    let gate = run.failed_gate();
    runs.iter()
        .filter(|r| r.id != run.id && r.workflow == run.workflow)
        .filter(|r| r.started().is_some_and(|started| started >= ended))
        .any(|later| {
            later.check(&check["name"]).is_some()
                || gate
                    .and_then(|g| later.check(&g["name"]))
                    .is_some_and(|g| g["conclusion"] == "SUCCESS")
        })
}

/// The run id in a GitHub Actions link (`…/actions/runs/<id>/job/<job>`), on
/// github.com or a GitHub Enterprise host.
fn actions_run(url: &str) -> Option<u64> {
    let (_, after) = url.split_once("/actions/runs/")?;
    after.split('/').next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn parse_pr(v: &Value) -> Pr {
        read_pr(v, 0).0
    }
    use std::path::PathBuf;

    /// A repository on `main` with one commit, and a bare `origin` beside it.
    struct Repo(PathBuf);

    impl Repo {
        fn new(tag: &str) -> Repo {
            let base =
                std::env::temp_dir().join(format!("valkyrie-work-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let app = base.join("app");
            std::fs::create_dir_all(&app).unwrap();
            git(
                &base,
                &["init", "--quiet", "--bare", "-b", "main", "origin.git"],
            );
            git(&app, &["init", "--quiet", "-b", "main"]);
            std::fs::write(app.join("a.txt"), "a").unwrap();
            git(&app, &["add", "."]);
            commit(&app, "init");
            git(&app, &["remote", "add", "origin", "../origin.git"]);
            git(&app, &["push", "--quiet", "-u", "origin", "main"]);
            Repo(base)
        }

        fn app(&self) -> PathBuf {
            self.0.join("app")
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        // Why it failed, for a failure seen only on CI (#743).
        assert!(
            out.status.success(),
            "git {args:?}: {}\n{}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn commit(dir: &Path, message: &str) {
        let args = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "--quiet",
            "-am",
        ];
        git(dir, &[&args[..], &[message]].concat());
    }

    fn of(dir: &Path, pr: Pr) -> State {
        state(dir, &|_, _| pr.clone()).unwrap().0
    }

    #[test]
    fn follows_work_from_edit_to_pull_request() {
        let repo = Repo::new("flow");
        let app = repo.app();
        // A fresh branch with nothing of its own.
        git(&app, &["checkout", "--quiet", "-b", "fix"]);
        assert_eq!(of(&app, Pr::None), State::Clean);
        // Untracked files alone, such as a tool's state, aren't work (#357), here
        // or at any step after.
        std::fs::create_dir(app.join(".tool")).unwrap();
        std::fs::write(app.join(".tool/state"), "s").unwrap();
        assert_eq!(of(&app, Pr::None), State::Clean);
        // The default branch is never work to ship, even with changes on it.
        git(&app, &["checkout", "--quiet", "main"]);
        std::fs::write(app.join("a.txt"), "changed").unwrap();
        assert_eq!(of(&app, Pr::None), State::Clean);
        git(&app, &["checkout", "--quiet", "fix"]);
        assert_eq!(of(&app, Pr::None), State::Uncommitted);
        commit(&app, "fix");
        assert_eq!(of(&app, Pr::None), State::Unpushed);
        git(&app, &["push", "--quiet", "-u", "origin", "fix"]);
        assert_eq!(of(&app, Pr::None), State::NoPr);
        let url = "https://example.com/pr/1".to_owned();
        let open = |red: bool| Pr::Open {
            url: url.clone(),
            failed: if red {
                vec![Check {
                    name: "ci".into(),
                    url: String::new(),
                    run: None,
                    cancelled: false,
                }]
            } else {
                vec![]
            },
            conflicts: None,
            head: String::new(),
            settled: true,
            author: String::new(),
        };
        assert_eq!(of(&app, open(true)), State::PrRed);
        assert_eq!(of(&app, open(false)), State::Clean);
        assert_eq!(of(&app, Pr::merged(url.clone())), State::Clean);
        assert_eq!(of(&app, Pr::Closed { url: url.clone() }), State::Clean);
        // Without `gh` nothing is known past the push.
        assert_eq!(of(&app, Pr::Unknown), State::Clean);
        // More commits after the push are unpushed again.
        std::fs::write(app.join("a.txt"), "again").unwrap();
        commit(&app, "more");
        assert_eq!(of(&app, open(false)), State::Unpushed);
        let (_, branch, _) = state(&app, &|_, _| Pr::None).unwrap();
        assert_eq!(branch.as_deref(), Some("fix"));
    }

    /// A squash merge leaves the branch's commits off the default branch, and the
    /// forge deletes the branch: its upstream is gone, not never pushed (#82).
    #[test]
    fn a_squash_merged_branch_whose_remote_is_gone_is_clean() {
        let repo = Repo::new("squash");
        let app = repo.app();
        git(&app, &["checkout", "--quiet", "-b", "fix"]);
        std::fs::write(app.join("a.txt"), "fix").unwrap();
        commit(&app, "fix");
        git(&app, &["push", "--quiet", "-u", "origin", "fix"]);
        // The merge, done on the forge: one new commit on main, the branch deleted.
        git(&app, &["push", "--quiet", "origin", "--delete", "fix"]);
        git(&app, &["fetch", "--quiet", "--prune", "origin"]);
        let url = "https://example.com/pr/1".to_owned();
        let merged = Pr::merged(url.clone());
        let (got, branch, pr) = state(&app, &|_, _| merged.clone()).unwrap();
        assert_eq!(got, State::Clean);
        assert_eq!(
            (branch.as_deref(), pr.as_deref()),
            (Some("fix"), Some(url.as_str()))
        );
        assert_eq!(of(&app, Pr::Closed { url: url.clone() }), State::Clean);
        // No PR, or none that's done with: the commits are only here now.
        assert_eq!(of(&app, Pr::None), State::Unpushed);
        assert_eq!(of(&app, Pr::Unknown), State::Unpushed);
        // A branch never pushed isn't asked about, whatever a PR of its name says.
        git(&app, &["checkout", "--quiet", "-b", "fresh"]);
        assert_eq!(of(&app, merged), State::Unpushed);
    }

    /// A branch cut from another's pushed work, and never pushed itself, has no
    /// work of its own until it commits: those commits are already on the remote,
    /// under the other branch's name, and are that branch's to ship (#371).
    #[test]
    fn commits_already_on_another_remote_branch_arent_this_branchs_work() {
        let repo = Repo::new("foreign");
        let app = repo.app();
        git(&app, &["checkout", "--quiet", "-b", "theirs"]);
        std::fs::write(app.join("a.txt"), "theirs").unwrap();
        commit(&app, "theirs");
        git(&app, &["push", "--quiet", "-u", "origin", "theirs"]);
        git(&app, &["checkout", "--quiet", "-b", "mine"]);
        assert_eq!(of(&app, Pr::None), State::Clean);
        // Its own commit is work, and only that commit.
        std::fs::write(app.join("a.txt"), "mine").unwrap();
        commit(&app, "mine");
        assert_eq!(of(&app, Pr::None), State::Unpushed);
    }

    /// A branch cut with `git worktree add -b X <path> origin/main` tracks the
    /// default branch: until it commits, there's nothing of its own to push or
    /// open a pull request for.
    #[test]
    fn a_branch_tracking_the_default_branch_has_no_work_until_it_commits() {
        let repo = Repo::new("tracks-main");
        let app = repo.app();
        git(
            &app,
            &[
                "checkout",
                "--quiet",
                "-b",
                "spike",
                "--track",
                "origin/main",
            ],
        );
        assert_eq!(of(&app, Pr::None), State::Clean);
        std::fs::write(app.join("a.txt"), "spike").unwrap();
        commit(&app, "spike");
        assert_eq!(of(&app, Pr::None), State::Unpushed);
    }

    /// ADR-0013 §1: a stop is judged in the session's launch checkout or its
    /// item's, never in a checkout its shell merely ended up in.
    #[test]
    fn a_session_owns_its_launch_and_item_checkouts_only() {
        let repo = Repo::new("owns");
        let app = repo.app();
        let mine = repo.0.join("mine");
        git(
            &app,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "mine",
                mine.to_str().unwrap(),
                "main",
            ],
        );
        std::fs::create_dir_all(mine.join("sub")).unwrap();
        let item = |checkout: &Path, branch: &str| -> Item {
            serde_json::from_value(json!({"id": 1, "title": "t", "created": 0, "updated": 0,
                "checkout": checkout, "branch": branch}))
            .unwrap()
        };
        // Launched by hand, with no launch known: as before, the cwd.
        assert!(owns(&app, None, None));
        // In its launch checkout, at any depth.
        assert!(owns(&mine.join("sub"), None, Some(&mine)));
        assert!(owns(&mine, None, Some(&mine.join("sub"))));
        // A checkout nested in the launch's is its too.
        let nested = mine.join("sub/vendored");
        std::fs::create_dir_all(&nested).unwrap();
        git(&nested, &["init", "--quiet", "-b", "main"]);
        assert!(owns(&nested, None, Some(&mine)));
        // The shell moved to another session's checkout: not this one's work.
        assert!(!owns(&app, None, Some(&mine)));
        // Unless that's where its item is.
        assert!(owns(&app, Some(&item(&app, "fix")), Some(&mine)));
        assert!(!owns(&app, Some(&item(&mine, "mine")), Some(&mine)));
        // Its launch worktree removed, as an agent does when it's done with one:
        // the shell lands elsewhere, and only the item's checkout is still its.
        git(
            &app,
            &["worktree", "remove", "--force", mine.to_str().unwrap()],
        );
        assert!(!owns(&app, None, Some(&mine)));
        assert!(owns(&app, Some(&item(&app, "fix")), Some(&mine)));
        // Launched outside git: nothing to compare against, so the cwd.
        let outside = std::env::temp_dir();
        if git_out(&outside, &["rev-parse", "--is-inside-work-tree"]).is_err() {
            assert!(owns(&app, None, Some(&outside)));
        }
    }

    #[test]
    fn outside_a_repository_there_is_nothing_to_say() {
        let dir = std::env::temp_dir().join(format!("valkyrie-work-{}-none", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A stray .git above the temp dir would make this a repository (decision #10).
        if git_out(&dir, &["rev-parse", "--is-inside-work-tree"]).is_err() {
            assert!(state(&dir, &|_, _| Pr::None).is_none());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_failed_checks_from_gh() {
        let pr = |state: &str, checks: Value| {
            parse_pr(&json!({"state": state, "url": "u", "statusCheckRollup": checks}))
        };
        let red = |p: Pr| p.red();
        assert!(red(pr(
            "OPEN",
            json!([{"conclusion": "SUCCESS"}, {"conclusion": "FAILURE"}])
        )));
        assert!(red(pr("OPEN", json!([{"state": "ERROR"}]))));
        assert!(!red(pr(
            "OPEN",
            json!([{"status": "IN_PROGRESS", "conclusion": ""}])
        )));
        assert!(!red(pr("OPEN", json!([]))));
        assert_eq!(
            parse_pr(
                &json!({"state": "MERGED", "url": "u", "baseRefName": "main",
                "author": {"login": "me"}, "statusCheckRollup": [{"conclusion": "FAILURE"}]})
            ),
            Pr::merged("u")
        );
        let merged = json!({"state": "MERGED", "url": "u", "mergeCommit": {"oid": "c1"}});
        assert!(matches!(parse_pr(&merged), Pr::Merged { commit, .. } if commit == "c1"));
        assert_eq!(pr("CLOSED", json!([])), Pr::Closed { url: "u".into() });
        assert_eq!(pr("", json!([])), Pr::Unknown);
    }

    #[test]
    fn names_each_failed_check_with_the_link_to_its_logs() {
        let rollup = json!([
            {"__typename": "CheckRun", "name": "test (windows)", "workflowName": "CI",
             "conclusion": "FAILURE",
             "detailsUrl": "https://github.com/o/r/actions/runs/41005952796/job/12"},
            {"__typename": "CheckRun", "name": "fmt", "workflowName": "CI",
             "conclusion": "SUCCESS", "detailsUrl": "https://github.com/o/r/actions/runs/1/job/2"},
            // CI outside GitHub Actions reports a commit status (decision #24).
            {"__typename": "StatusContext", "context": "bamboo/PLAN-JOB", "state": "FAILURE",
             "targetUrl": "https://bamboo.example.com/browse/PLAN-JOB-7"},
            {"__typename": "StatusContext", "context": "lint", "state": "ERROR"},
            // GitHub Enterprise runs Actions too.
            {"__typename": "CheckRun", "name": "build", "conclusion": "TIMED_OUT",
             "detailsUrl": "https://git.corp.example/o/r/actions/runs/9/job/3"},
        ]);
        let Pr::Open { failed, .. } =
            parse_pr(&json!({"state": "OPEN", "url": "u", "statusCheckRollup": rollup}))
        else {
            panic!("open");
        };
        assert_eq!(
            failed,
            [
                Check {
                    name: "CI / test (windows)".into(),
                    url: "https://github.com/o/r/actions/runs/41005952796/job/12".into(),
                    run: Some(41005952796),
                    cancelled: false,
                },
                Check {
                    name: "bamboo/PLAN-JOB".into(),
                    url: "https://bamboo.example.com/browse/PLAN-JOB-7".into(),
                    run: None,
                    cancelled: false,
                },
                Check {
                    name: "lint".into(),
                    url: String::new(),
                    run: None,
                    cancelled: false,
                },
                Check {
                    name: "build".into(),
                    url: "https://git.corp.example/o/r/actions/runs/9/job/3".into(),
                    run: Some(9),
                    cancelled: false,
                },
            ]
        );
    }

    /// GitHub says whether an open PR merges into its base (backlog #69); only a
    /// sure conflict counts, since `UNKNOWN` means it hasn't worked that out yet.
    #[test]
    fn an_open_pr_says_when_it_conflicts_with_its_base() {
        let conflicts = |v: Value| match parse_pr(&v) {
            Pr::Open { conflicts, .. } => conflicts,
            other => panic!("{other:?}"),
        };
        let pr = |mergeable: &str, base: &str| json!({"state": "OPEN", "url": "u", "mergeable": mergeable, "baseRefName": base});
        assert_eq!(
            conflicts(pr("CONFLICTING", "main")).as_deref(),
            Some("main")
        );
        assert_eq!(
            conflicts(pr("CONFLICTING", "")).as_deref(),
            Some("its base branch")
        );
        assert_eq!(conflicts(pr("MERGEABLE", "main")), None);
        assert_eq!(conflicts(pr("UNKNOWN", "main")), None);
        // An older `gh`, or a reply without the field.
        assert_eq!(conflicts(json!({"state": "OPEN", "url": "u"})), None);
    }

    /// A check cancelled in one run and passed in another on the same commit isn't
    /// red; a failure is, whatever passed beside it (#83).
    #[test]
    fn a_check_cancelled_in_one_run_and_passed_in_another_isnt_red() {
        let failed = |checks: Value| match parse_pr(&json!({
            "state": "OPEN", "url": "u", "statusCheckRollup": checks
        })) {
            Pr::Open { failed, .. } => failed.into_iter().map(|c| c.name).collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
        let run = |conclusion: &str| {
            json!({"__typename": "CheckRun", "workflowName": "test",
                   "name": "rust (macos-latest)", "status": "COMPLETED", "conclusion": conclusion})
        };
        assert!(failed(json!([run("CANCELLED"), run("SUCCESS")])).is_empty());
        assert!(failed(json!([run("SUCCESS"), run("CANCELLED")])).is_empty());
        // Cancelled and nothing passed it: still red, marked to rerun (#465).
        assert_eq!(
            failed(json!([run("CANCELLED")])),
            ["test / rust (macos-latest)"]
        );
        let cancelled = |checks: Value| match parse_pr(&json!({
            "state": "OPEN", "url": "u", "statusCheckRollup": checks
        })) {
            Pr::Open { failed, .. } => failed.into_iter().map(|c| c.cancelled).collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
        assert_eq!(cancelled(json!([run("CANCELLED")])), [true]);
        assert_eq!(cancelled(json!([run("FAILURE")])), [false]);
        assert_eq!(cancelled(json!([run("TIMED_OUT")])), [false]);
        // A failure stays red, though the other run passed.
        assert_eq!(
            failed(json!([run("FAILURE"), run("SUCCESS")])),
            ["test / rust (macos-latest)"]
        );
        // Another check passing doesn't count.
        let lint = json!({"__typename": "CheckRun", "workflowName": "test",
                          "name": "lint", "status": "COMPLETED", "conclusion": "SUCCESS"});
        assert_eq!(
            failed(json!([run("CANCELLED"), lint])),
            ["test / rust (macos-latest)"]
        );
    }

    /// GitHub keeps every run's checks on a commit; only the newest word on each
    /// counts (#705). Times and names are from pull request #661.
    #[test]
    fn a_later_run_on_the_same_commit_replaces_an_older_ones_failures() {
        let check = |run: u64, name: &str, conclusion: &str, start: &str, end: &str| {
            let status = if conclusion.is_empty() {
                "IN_PROGRESS"
            } else {
                "COMPLETED"
            };
            let at = |t: &str| match t {
                "" => "0001-01-01T00:00:00Z".to_owned(),
                t => format!("2026-12-27T{t}Z"),
            };
            json!({"__typename": "CheckRun", "workflowName": "test", "name": name,
                   "status": status, "conclusion": conclusion,
                   "startedAt": at(start), "completedAt": at(end),
                   "detailsUrl": format!("https://github.com/o/r/actions/runs/{run}/job/1")})
        };
        let failed = |runs: &[&[Value]]| match parse_pr(&json!({
            "state": "OPEN", "url": "u", "statusCheckRollup": runs.concat()
        })) {
            Pr::Open { failed, .. } => failed.into_iter().map(|c| c.name).collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
        // The macos label comes off mid-run: the run is cancelled, and its gate fails.
        let cancelled = [
            check(1, "plan", "SUCCESS", "07:13:33", "07:13:36"),
            check(1, "rust", "CANCELLED", "07:13:43", "07:15:28"),
            check(1, "rust (macos)", "CANCELLED", "07:13:40", "07:15:31"),
            check(1, "CI Pass", "FAILURE", "07:15:37", "07:15:39"),
        ];
        assert_eq!(
            failed(&[&cancelled]),
            ["test / rust", "test / rust (macos)", "test / CI Pass"]
        );
        let green = [
            check(2, "plan", "SUCCESS", "07:15:47", "07:15:50"),
            check(2, "rust", "SUCCESS", "07:15:55", "07:20:10"),
            check(2, "CI Pass", "SUCCESS", "07:21:16", "07:21:19"),
        ];
        assert!(failed(&[&cancelled, &green]).is_empty());
        assert!(failed(&[&green, &cancelled]).is_empty());

        // The same for a macOS job that failed.
        let red = [
            check(1, "rust", "SUCCESS", "07:13:43", "07:15:28"),
            check(1, "rust (macos)", "FAILURE", "07:13:40", "07:15:31"),
            check(1, "CI Pass", "FAILURE", "07:15:37", "07:15:39"),
        ];
        assert!(failed(&[&red, &green]).is_empty());

        // While the later run goes, a check it hasn't got to yet still counts.
        let going = [
            check(2, "rust", "", "07:15:55", ""),
            check(2, "plan", "SUCCESS", "07:15:47", "07:15:50"),
        ];
        assert_eq!(
            failed(&[&red, &going]),
            ["test / rust (macos)", "test / CI Pass"]
        );

        // An unrelated label starts a run that skips everything: it clears nothing.
        let ignored = [
            check(3, "rust", "SKIPPED", "07:30:42", "07:30:41"),
            check(3, "rust (macos)", "SKIPPED", "07:30:42", "07:30:41"),
            check(3, "Label ignored", "SUCCESS", "07:30:46", "07:30:49"),
        ];
        assert_eq!(
            failed(&[&red, &ignored]),
            ["test / rust (macos)", "test / CI Pass"]
        );

        // The later run's own failure counts, once.
        let red_again = [
            check(4, "rust", "FAILURE", "07:40:00", "07:41:00"),
            check(4, "CI Pass", "FAILURE", "07:41:05", "07:41:06"),
        ];
        assert_eq!(
            failed(&[&green, &red_again]),
            ["test / rust", "test / CI Pass"]
        );

        // A push and its pull request run side by side: neither replaces the other.
        let beside = [
            check(5, "rust", "SUCCESS", "07:13:50", "07:16:00"),
            check(5, "CI Pass", "SUCCESS", "07:16:05", "07:16:06"),
        ];
        assert_eq!(
            failed(&[&red, &beside]),
            ["test / rust (macos)", "test / CI Pass"]
        );

        // No gate to go by: a job the later run doesn't have stays red.
        let ungated = [
            check(1, "rust (macos)", "FAILURE", "07:13:40", "07:15:31"),
            check(1, "lint", "FAILURE", "07:13:41", "07:14:00"),
        ];
        let lint = [check(2, "lint", "SUCCESS", "07:15:47", "07:15:50")];
        assert_eq!(failed(&[&ungated, &lint]), ["test / rust (macos)"]);
    }

    /// A read is settled once every check finished and GitHub knows whether it
    /// merges: only then does it judge a step a policy took.
    #[test]
    fn an_open_pr_is_settled_once_its_checks_ran_and_mergeability_is_known() {
        let settled = |mergeable: &str, checks: Value| match parse_pr(&json!({
            "state": "OPEN", "url": "u", "mergeable": mergeable, "statusCheckRollup": checks
        })) {
            Pr::Open { settled, .. } => settled,
            other => panic!("{other:?}"),
        };
        let done = json!([{"status": "COMPLETED", "conclusion": "SUCCESS"},
                          {"state": "SUCCESS", "context": "bamboo"}]);
        assert!(settled("MERGEABLE", done.clone()));
        assert!(settled("CONFLICTING", json!([])));
        assert!(!settled("UNKNOWN", done));
        assert!(!settled(
            "MERGEABLE",
            json!([{"status": "IN_PROGRESS", "conclusion": ""}])
        ));
        assert!(!settled(
            "MERGEABLE",
            json!([{"state": "PENDING", "context": "bamboo"}])
        ));
    }

    /// An item with `branch` and `pr`, taken: the rest as a take leaves it.
    fn taken(project: &Path, branch: &str, pr: &str) -> Item {
        serde_json::from_value(json!({
            "id": 65, "title": "t", "created": 0, "updated": 0, "taken": [1], "sessions": [1],
            "project": project, "branch": branch, "branch_taken": true, "pr": pr,
        }))
        .unwrap()
    }

    #[test]
    fn a_stop_reads_the_taken_items_worktree_and_pr_not_the_cwd() {
        // The session's cwd: its first item's worktree, whose PR merged (#68).
        let repo = Repo::new("taken");
        let app = repo.app();
        git(&app, &["checkout", "--quiet", "-b", "fix/38"]);
        std::fs::write(app.join("a.txt"), "38").unwrap();
        commit(&app, "38");
        git(&app, &["push", "--quiet", "-u", "origin", "fix/38"]);
        // The item it took next, worked in a second worktree, its PR red.
        let other = repo.0.join("app-65");
        git(
            &app,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "fix/65",
                other.to_str().unwrap(),
                "main",
            ],
        );
        std::fs::write(other.join("a.txt"), "65").unwrap();
        commit(&other, "65");
        git(&other, &["push", "--quiet", "-u", "origin", "fix/65"]);
        let (url38, url65) = ("https://example.com/pr/98", "https://example.com/pr/101");
        let asked = std::cell::RefCell::new(Vec::new());
        let lookup = |dir: &Path, which: &str| {
            asked.borrow_mut().push(which.to_owned());
            match which {
                w if w == "fix/38" || w == url38 => Pr::merged(url38),
                // Only the item's own PR is red; by branch `gh` may not find it
                // (a fork, a renamed branch), which is why the item's URL wins.
                w if w == url65 => {
                    assert_eq!(dir.canonicalize().unwrap(), other.canonicalize().unwrap());
                    Pr::Open {
                        url: url65.into(),
                        failed: vec![Check {
                            name: "ci".into(),
                            url: String::new(),
                            run: None,
                            cancelled: false,
                        }],
                        conflicts: None,
                        head: String::new(),
                        settled: true,
                        author: String::new(),
                    }
                }
                _ => Pr::None,
            }
        };
        let item = taken(&app, "fix/65", url65);
        let (state, branch, url, dir) = state_for(&app, Some(&item), None, &lookup).unwrap();
        assert_eq!(state, State::PrRed);
        assert_eq!(branch.as_deref(), Some("fix/65"));
        assert_eq!(url.as_deref(), Some(url65));
        assert_eq!(dir.canonicalize().unwrap(), other.canonicalize().unwrap());
        assert_eq!(*asked.borrow(), [url65]);
        // No item, or one on the cwd's own branch: the cwd, as before.
        let (state, ..) = state_for(&app, None, None, &lookup).unwrap();
        assert_eq!(state, State::Clean);
        let here = taken(&app, "fix/38", url38);
        let (state, branch, url, _) = state_for(&app, Some(&here), None, &lookup).unwrap();
        assert_eq!(
            (state, branch.as_deref(), url.as_deref()),
            (State::Clean, Some("fix/38"), Some(url38))
        );
        // Its branch checked out nowhere: nothing to read there, so the cwd.
        let gone = taken(&app, "fix/99", "https://example.com/pr/9");
        let (_, branch, ..) = state_for(&app, Some(&gone), None, &lookup).unwrap();
        assert_eq!(branch.as_deref(), Some("fix/38"));
    }

    /// Backlog #366/#410: a session whose PR waits on review builds the next piece
    /// in a second worktree, its launch's staying on the PR's branch. Once it took
    /// that piece with its branch, the stop reads the piece's worktree, wherever
    /// the shell is, so the row's stalled marks fire for it.
    #[test]
    fn a_piece_built_while_a_pr_waits_on_review_is_read_in_its_worktree() {
        let repo = Repo::new("review");
        let app = repo.app();
        // The launch: on the PR's branch, pushed, its PR open and green.
        git(&app, &["checkout", "--quiet", "-b", "fix/38"]);
        std::fs::write(app.join("a.txt"), "38").unwrap();
        commit(&app, "38");
        git(&app, &["push", "--quiet", "-u", "origin", "fix/38"]);
        let url38 = "https://example.com/pr/98";
        let lookup = |_: &Path, which: &str| match which {
            w if w == "fix/38" || w == url38 => Pr::Open {
                url: url38.into(),
                failed: Vec::new(),
                conflicts: None,
                head: String::new(),
                settled: true,
                author: String::new(),
            },
            _ => Pr::None,
        };
        // The next piece, as `review_how` tells it: a new worktree off the base.
        let piece = repo.0.join("app-65");
        let path = piece.to_str().unwrap();
        git(
            &app,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "fix/65",
                path,
                "origin/main",
            ],
        );
        let item = taken(&app, "fix/65", "");
        let item = Item { pr: None, ..item };
        let read = |cwd: &Path| {
            let dir = judged(cwd, Some(&item), Some(&app)).expect("the session's work");
            assert_eq!(dir.canonicalize().unwrap(), piece.canonicalize().unwrap());
            let (state, branch, ..) = state_for(cwd, Some(&item), Some(&app), &lookup).unwrap();
            (state, branch.unwrap_or_default())
        };
        // Nothing of its own yet: the launch's PR is green, the piece clean.
        assert_eq!(read(&app), (State::Clean, "fix/65".into()));
        // Uncommitted, committed, pushed with no PR: each seen from the launch's
        // cwd and from the piece's own.
        std::fs::write(piece.join("a.txt"), "65").unwrap();
        assert_eq!(read(&app), (State::Uncommitted, "fix/65".into()));
        assert_eq!(read(&piece), (State::Uncommitted, "fix/65".into()));
        commit(&piece, "65");
        assert_eq!(read(&app), (State::Unpushed, "fix/65".into()));
        assert_eq!(read(&piece), (State::Unpushed, "fix/65".into()));
        git(&piece, &["push", "--quiet", "-u", "origin", "fix/65"]);
        assert_eq!(read(&app), (State::NoPr, "fix/65".into()));
        assert_eq!(read(&piece), (State::NoPr, "fix/65".into()));
    }

    /// Backlog #415, the mirror of #410: while the session builds the next piece,
    /// a review fix it makes in the launch worktree (on the PR's branch, as
    /// `review_how` tells it) and leaves uncommitted or unpushed is its work too.
    #[test]
    fn a_review_fix_left_in_the_launch_is_read_while_the_next_piece_builds() {
        let repo = Repo::new("revfix");
        let app = repo.app();
        git(&app, &["checkout", "--quiet", "-b", "fix/38"]);
        std::fs::write(app.join("a.txt"), "38").unwrap();
        commit(&app, "38");
        git(&app, &["push", "--quiet", "-u", "origin", "fix/38"]);
        let url38 = "https://example.com/pr/98";
        let lookup = |_: &Path, which: &str| match which {
            w if w == "fix/38" || w == url38 => Pr::Open {
                url: url38.into(),
                failed: Vec::new(),
                conflicts: None,
                head: String::new(),
                settled: true,
                author: String::new(),
            },
            _ => Pr::None,
        };
        let piece = repo.0.join("app-65");
        let path = piece.to_str().unwrap();
        git(
            &app,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "fix/65",
                path,
                "origin/main",
            ],
        );
        let item = Item {
            pr: None,
            ..taken(&app, "fix/65", "")
        };
        let read = |cwd: &Path| {
            let (state, branch, ..) = state_for(cwd, Some(&item), Some(&app), &lookup).unwrap();
            (state, branch.unwrap_or_default())
        };
        assert_eq!(read(&app), (State::Clean, "fix/65".into()));
        // The review fix, left uncommitted in the launch: seen from either cwd.
        std::fs::write(app.join("a.txt"), "38 fixed").unwrap();
        assert_eq!(read(&app), (State::Uncommitted, "fix/38".into()));
        assert_eq!(read(&piece), (State::Uncommitted, "fix/38".into()));
        // Committed, not pushed.
        commit(&app, "38 fixed");
        assert_eq!(read(&piece), (State::Unpushed, "fix/38".into()));
        // Pushed: the PR is open and green again, so nothing's left.
        git(&app, &["push", "--quiet"]);
        assert_eq!(read(&piece), (State::Clean, "fix/65".into()));
        // The piece's own work comes first while there is some.
        std::fs::write(app.join("a.txt"), "38 again").unwrap();
        std::fs::write(piece.join("a.txt"), "65").unwrap();
        assert_eq!(read(&app), (State::Uncommitted, "fix/65".into()));
        // A launch in another repository isn't this work's.
        git(&piece, &["checkout", "--quiet", "a.txt"]);
        let elsewhere = Repo::new("elsewhere");
        let other = elsewhere.app();
        git(&other, &["checkout", "--quiet", "-b", "fix/1"]);
        std::fs::write(other.join("a.txt"), "dirty").unwrap();
        let (state, ..) = state_for(&piece, Some(&item), Some(&other), &lookup).unwrap();
        assert_eq!(state, State::Clean);
    }

    /// Ten seconds past 2027-01-01T00:10:00Z, and how far `rollup` is then.
    fn so_far(rollup: Value) -> Checks {
        let v = json!({"state": "OPEN", "url": "u", "statusCheckRollup": rollup});
        read_pr(&v, 1_798_762_210).1.unwrap()
    }

    #[test]
    fn checks_say_how_many_are_done_and_since_when() {
        let run = |n: u64, status: &str, start: &str, end: &str| {
            json!({"name": format!("job {n}"), "workflowName": "CI", "status": status,
                "startedAt": start, "completedAt": end,
                "detailsUrl": format!("https://github.com/o/r/actions/runs/1/job/{n}")})
        };
        const NEVER: &str = "0001-01-01T00:00:00Z";
        let got = so_far(json!([
            run(1, "COMPLETED", "2027-01-01T00:02:00Z", "2027-01-01T00:03:00Z"),
            run(2, "IN_PROGRESS", "2027-01-01T00:03:05Z", NEVER),
            run(3, "QUEUED", NEVER, NEVER),
            {"context": "bamboo", "state": "SUCCESS", "startedAt": "2027-01-01T00:01:00Z"},
            {"context": "slow", "state": "PENDING", "startedAt": "2027-01-01T00:04:00Z"},
        ]));
        let said = PrChecks {
            done: 2,
            total: 5,
            started_at: Some(1_798_761_660),
        };
        assert_eq!((got.said, got.running), (said, true));

        // None running, but one ended seconds ago: the job behind it may be coming.
        let ended = |at: &str| so_far(json!([run(1, "COMPLETED", "2027-01-01T00:02:00Z", at)]));
        assert!(ended("2027-01-01T00:10:05Z").running);
        assert!(!ended("2027-01-01T00:09:00Z").running);
        // A clock far behind GitHub's would never see it end.
        assert!(!ended("2027-01-01T00:20:00Z").running);

        let none = so_far(json!([]));
        assert_eq!((none.said.total, none.running), (0, false));
    }

    #[test]
    fn a_replaced_run_isnt_counted() {
        let run = |id: u64, start: &str, end: &str| {
            json!({"name": "test", "workflowName": "CI", "status": "COMPLETED",
                "conclusion": "SUCCESS", "startedAt": start, "completedAt": end,
                "detailsUrl": format!("https://github.com/o/r/actions/runs/{id}/job/1")})
        };
        let got = so_far(json!([
            run(1, "2027-01-01T00:01:00Z", "2027-01-01T00:02:00Z"),
            run(2, "2027-01-01T00:03:00Z", "2027-01-01T00:04:00Z"),
        ]));
        assert_eq!((got.said.done, got.said.total), (1, 1));
        assert_eq!(got.said.started_at, Some(1_798_761_780));
    }
}
