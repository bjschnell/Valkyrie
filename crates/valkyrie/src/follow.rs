//! Updating automatically (backlog #377, #473). With `follow_main` on (shown as
//! "Automatically update"), the daemon serving this machine keeps its install up
//! to date by itself: a stable install downloads each new versioned release, an
//! edge install each new edge release, and a source install fast-forwards its
//! checkout to `origin/main` and runs `cargo build --release` there. The new
//! binary is ready first, then the daemon waits until no agent is mid-turn and
//! hands itself to it (ADR-0006), so every session carries on. The web server
//! follows the handoff by itself (ADR-0023 §4). The switch raises no
//! notification: the settings row says what it runs now.
//!
//! A source checkout is only touched when it's on `main` with nothing
//! uncommitted, and only by a fast-forward. The build runs in the checkout's own
//! `target/`, never a shared `CARGO_TARGET_DIR` (gotcha #89), and the daemon
//! switches only to what that build made (gotcha #20). A build that fails isn't
//! tried again until main moves on.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use valkyrie_daemon::follow;
use valkyrie_proto::client::Client;
use valkyrie_proto::{AgentState, NoWindow as _};

use crate::update;

/// How often it looks whether main moved, besides when a merge nudges it.
const EVERY: Duration = Duration::from_secs(300);
/// How often a stable install looks for a new release: they come seldom, and
/// each look asks GitHub's API twice.
const STABLE_EVERY: Duration = Duration::from_secs(3600);
/// The first look, once the daemon has settled after starting.
const FIRST: Duration = Duration::from_secs(60);
/// How often it looks whether the agents are done, with a binary waiting.
const IDLE_EVERY: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 15_000 });
/// Longest `git fetch` may take.
const FETCH_TIMEOUT: Duration = Duration::from_secs(120);

/// What the daemon writes before switching, for the new image to announce.
fn pending_path() -> PathBuf {
    valkyrie_proto::state_dir().join("follow-main.pending")
}

/// The commit the last source build was of, kept across handoffs: the new image
/// mustn't build and switch to the commit it already runs.
fn built_path() -> PathBuf {
    valkyrie_proto::state_dir().join("follow-main.built")
}

/// Where a source build's output goes.
fn build_log() -> PathBuf {
    valkyrie_proto::state_dir().join("follow-main-build.log")
}

/// What one look found.
#[derive(Debug, PartialEq)]
pub enum Look {
    /// The daemon runs main as it is: this commit.
    Current(String),
    /// It can't follow until the user changes something, and why, in one line.
    /// Toasted once.
    Skip(String),
    /// Not now, for a reason that passes by itself (edge still building, the
    /// network down, a commit whose failure was toasted already). Shown in the
    /// status only.
    Wait(String),
    /// Bringing it up to `commit` failed. It isn't tried again until main moves.
    Failed { commit: String, why: String },
    /// A new binary for `commit` is at `exe`.
    Ready {
        exe: PathBuf,
        commit: String,
        subject: Option<String>,
    },
}

/// What it remembers between looks.
#[derive(Default)]
pub struct Memo {
    /// The commit the last source build was of, which made `exe` as it is now.
    built: Option<String>,
    /// The commit whose build or switch failed.
    failed: Option<String>,
    /// The last status toasted, so one reason is said once.
    said: Option<String>,
}

fn short(commit: &str) -> &str {
    &commit[..commit.len().min(7)]
}

/// Keeps the daemon on `socket`, which runs `exe`, following main while the
/// setting is on. Runs for the daemon's life, beside it.
pub async fn keep(exe: PathBuf, socket: PathBuf) {
    let Some(install) = update::follows() else {
        return;
    };
    follow::set_install(Some(install));
    announce(install);
    let mut memo = Memo {
        built: std::fs::read_to_string(built_path())
            .ok()
            .map(|c| c.trim().to_owned())
            .filter(|c| !c.is_empty()),
        ..Memo::default()
    };
    tokio::select! {
        _ = tokio::time::sleep(FIRST) => {}
        _ = follow::nudged() => {}
    }
    loop {
        if follow::on() {
            look_once(install, &exe, &socket, &mut memo).await;
        } else {
            follow::report("off");
        }
        let every = if install == "stable" {
            STABLE_EVERY
        } else {
            EVERY
        };
        tokio::select! {
            _ = tokio::time::sleep(every) => {}
            _ = follow::nudged() => {}
        }
    }
}

/// After a switch, the new image reports what it now runs, in the status only:
/// an update raises no notification (#473).
fn announce(install: &str) {
    let Ok(note) = std::fs::read_to_string(pending_path()) else {
        return;
    };
    let _ = std::fs::remove_file(pending_path());
    let commit = note.trim().split('\t').next().unwrap_or("");
    follow::report(format!("updated; {}", running(install, commit)));
}

/// What the daemon runs, for the status: `on v0.4.0`, `on edge abc1234`, `on
/// main abc1234`.
fn running(install: &str, commit: &str) -> String {
    match install {
        "stable" => format!("on v{}", update::VERSION),
        "edge" => format!("on edge {}", short(commit)),
        _ => format!("on main {}", short(commit)),
    }
}

async fn toast(socket: &Path, text: &str) {
    if let Ok((client, _)) = Client::connect(socket).await {
        let _ = client.notify(text, None).await;
    }
}

async fn look_once(install: &'static str, exe: &Path, socket: &Path, memo: &mut Memo) {
    follow::report(match install {
        "source" => "looking at origin/main",
        "edge" => "looking at the edge release",
        _ => "looking for a new release",
    });
    let found = {
        let exe = exe.to_owned();
        let mut moved = std::mem::take(memo);
        let (found, moved) = tokio::task::spawn_blocking(move || {
            let found = match install {
                "source" => look_source(&exe, &mut moved),
                _ => look_channel(install, &mut moved),
            };
            (found, moved)
        })
        .await
        .unwrap_or_else(|e| {
            (
                Look::Skip(format!("the look panicked: {e}")),
                Memo::default(),
            )
        });
        *memo = moved;
        found
    };
    match found {
        Look::Current(commit) => {
            memo.said = None;
            follow::report(running(install, &commit));
        }
        Look::Wait(why) => follow::report(why),
        Look::Skip(why) => {
            follow::report(why.clone());
            say_once(socket, memo, format!("automatic update: {why}")).await;
        }
        Look::Failed { commit, why } => {
            memo.failed = Some(commit.clone());
            let line = format!("{} failed: {why}", short(&commit));
            follow::report(line.clone());
            say_once(socket, memo, format!("automatic update: {line}")).await;
        }
        Look::Ready {
            exe: new,
            commit,
            subject,
        } => switch(socket, memo, new, commit, subject).await,
    }
}

/// Toasts a status once, until another replaces it.
async fn say_once(socket: &Path, memo: &mut Memo, text: String) {
    if memo.said.as_ref() != Some(&text) {
        toast(socket, &text).await;
        memo.said = Some(text);
    }
}

/// Waits until no agent is mid-turn, then hands the daemon to `new`. On success
/// this process becomes the new binary and never returns here.
async fn switch(
    socket: &Path,
    memo: &mut Memo,
    new: PathBuf,
    commit: String,
    subject: Option<String>,
) {
    loop {
        if !follow::on() {
            follow::report(format!(
                "{} is ready; off, so not switching",
                short(&commit)
            ));
            return;
        }
        match working(socket).await {
            Some(0) => break,
            Some(n) => follow::report(format!(
                "{} is ready; switching once {n} agent{} finish{}",
                short(&commit),
                if n == 1 { "" } else { "s" },
                if n == 1 { "es" } else { "" },
            )),
            None => follow::report(format!(
                "{} is ready; the daemon didn't answer",
                short(&commit)
            )),
        }
        tokio::time::sleep(IDLE_EVERY).await;
    }
    let note = format!("{commit}\t{}\n", subject.as_deref().unwrap_or(""));
    if let Err(e) = std::fs::write(pending_path(), note) {
        tracing::warn!(
            "automatic update: couldn't write {}: {e}",
            pending_path().display()
        );
    }
    follow::report(format!("switching to {}", short(&commit)));
    tracing::info!(
        "automatic update: handing the daemon to {} ({commit})",
        new.display()
    );
    let result = match Client::connect(socket).await {
        Ok((client, _)) => client.upgrade(new.clone()).await,
        Err(e) => Err(e),
    };
    match result {
        // The exec is on its way; this image is about to be replaced.
        Ok(()) => std::future::pending::<()>().await,
        Err(e) => {
            let _ = std::fs::remove_file(pending_path());
            memo.failed = Some(commit.clone());
            let why = format!("{e:#}");
            let line = format!("couldn't switch to {}: {why}", short(&commit));
            follow::report(line.clone());
            say_once(
                socket,
                memo,
                format!("automatic update: {line}; `valk upgrade --local` says more"),
            )
            .await;
        }
    }
}

/// How many agent sessions are mid-turn; `None` if the daemon didn't answer.
async fn working(socket: &Path) -> Option<usize> {
    let (client, _) = Client::connect(socket).await.ok()?;
    let sessions = client.list().await.ok()?;
    Some(sessions.iter().filter(|s| mid_turn(s.status.state)).count())
}

/// Whether an agent in `state` is mid-turn. Stale counts: an agent quiet for
/// five minutes is most often in a long tool call (a build, a test run), which
/// fires no hook until it ends.
fn mid_turn(state: AgentState) -> bool {
    matches!(state, AgentState::Working | AgentState::Stale)
}

/// The look for an edge or stable install: the newest release on its channel.
fn look_channel(install: &str, memo: &mut Memo) -> Look {
    channel_look(install, update::follow_channel(memo.failed.as_deref()))
}

fn channel_look(install: &str, found: anyhow::Result<update::Edge>) -> Look {
    let (name, next) = match install {
        "edge" => ("edge", "the next edge"),
        _ => ("the release", "the next release"),
    };
    match found {
        Ok(update::Edge::Current(commit)) => Look::Current(commit),
        Ok(update::Edge::NotUp(commit)) => Look::Wait(format!(
            "{name} {} is building; its builds aren't up yet",
            short(&commit)
        )),
        Ok(update::Edge::Failed(commit)) => Look::Wait(format!(
            "switching to {} failed; waiting for {next}",
            short(&commit)
        )),
        Ok(update::Edge::Ready { exe, commit, tag }) => Look::Ready {
            exe,
            commit,
            subject: Some(tag),
        },
        Err(e) => Look::Wait(format!("couldn't reach GitHub's releases: {e:#}")),
    }
}

/// The checkout a source build at `exe` came from: `<root>/target/release/valk`.
fn checkout_of(exe: &Path) -> Option<PathBuf> {
    let release = exe.parent()?;
    let target = release.parent()?;
    let root = target.parent()?;
    (release.file_name()? == "release" && target.file_name()? == "target")
        .then_some(root)
        .filter(|root| root.join(".git").exists())
        .map(Path::to_path_buf)
}

fn look_source(exe: &Path, memo: &mut Memo) -> Look {
    let exe = valkyrie_proto::canonical(exe).unwrap_or_else(|_| exe.to_owned());
    let Some(root) = checkout_of(&exe) else {
        return Look::Skip(format!(
            "{} isn't a checkout's target/release build, so there's nothing to rebuild",
            exe.display()
        ));
    };
    let running = valkyrie_proto::binary_id();
    source_step(&root, running, memo, &cargo_build)
}

/// The source look, with the build passed in so tests needn't run cargo.
/// `running` is the (device, inode) of the binary the daemon runs.
pub fn source_step(
    root: &Path,
    running: Option<(u64, u64)>,
    memo: &mut Memo,
    build: &dyn Fn(&Path) -> Result<(), String>,
) -> Look {
    let git = |args: &[&str]| git(root, args);
    match git(&["symbolic-ref", "--quiet", "--short", "HEAD"]) {
        Ok(branch) if branch == "main" => {}
        Ok(branch) => return Look::Skip(format!("the checkout is on {branch}, not main")),
        Err(_) => return Look::Skip("the checkout isn't on a branch".into()),
    }
    match git(&["status", "--porcelain", "--untracked-files=no"]) {
        Ok(changes) if changes.is_empty() => {}
        Ok(_) => return Look::Skip("the checkout has uncommitted changes".into()),
        Err(e) => return Look::Skip(format!("git status failed: {e}")),
    }
    if let Err(e) = fetch(root) {
        return Look::Wait(format!("couldn't fetch origin: {e}"));
    }
    let (Ok(head), Ok(remote)) = (
        git(&["rev-parse", "HEAD"]),
        git(&["rev-parse", "origin/main"]),
    ) else {
        return Look::Skip("the checkout has no origin/main".into());
    };
    if head != remote {
        if git(&["merge-base", "--is-ancestor", &head, &remote]).is_err() {
            return Look::Skip("main has commits origin/main doesn't".into());
        }
        if let Err(e) = git(&["merge", "--ff-only", "--quiet", "origin/main"]) {
            return Look::Skip(format!("couldn't fast-forward main: {e}"));
        }
    }
    let Ok(head) = git(&["rev-parse", "HEAD"]) else {
        return Look::Skip("git rev-parse failed".into());
    };
    let binary = root.join("target/release").join(exe_name());
    if memo.failed.as_ref() == Some(&head) {
        return Look::Wait(format!(
            "{} failed before; waiting for the next commit on main",
            short(&head)
        ));
    }
    // Built before (by this keeper, since the daemon started): no need to ask
    // cargo again unless main moved.
    if memo.built.as_ref() != Some(&head) {
        follow::report(format!("building {}", short(&head)));
        if let Err(why) = build(root) {
            return Look::Failed { commit: head, why };
        }
        memo.built = Some(head.clone());
        if !cfg!(test) {
            let _ = std::fs::write(built_path(), format!("{head}\n"));
        }
    }
    if file_id(&binary).is_some_and(|id| Some(id) != running) {
        let subject = git(&["log", "-1", "--format=%s", &head]).ok();
        Look::Ready {
            exe: binary,
            commit: head,
            subject,
        }
    } else {
        Look::Current(head)
    }
}

fn exe_name() -> &'static str {
    if cfg!(windows) { "valk.exe" } else { "valk" }
}

#[cfg(unix)]
fn file_id(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.dev(), meta.ino()))
}

#[cfg(not(unix))]
fn file_id(_path: &Path) -> Option<(u64, u64)> {
    None
}

/// Runs git in `root`, never asking for a password; its trimmed stdout.
fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .no_window()
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err.lines().last().unwrap_or("git failed").trim().to_owned())
    }
}

/// `git fetch origin main`, given up on after `FETCH_TIMEOUT`.
fn fetch(root: &Path) -> Result<(), String> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["fetch", "--quiet", "origin", "main"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .no_window()
        .spawn()
        .map_err(|e| format!("git: {e}"))?;
    let deadline = std::time::Instant::now() + FETCH_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => {
                let mut err = String::new();
                if let Some(mut stderr) = child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut stderr, &mut err);
                }
                return Err(err
                    .lines()
                    .last()
                    .unwrap_or("git fetch failed")
                    .trim()
                    .into());
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(200))
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("git fetch took too long".into());
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// `cargo build --release` in `root`, into its own `target/` (gotcha #89), its
/// output in `follow-main-build.log`.
fn cargo_build(root: &Path) -> Result<(), String> {
    let log = build_log();
    let file = std::fs::File::create(&log).map_err(|e| format!("{}: {e}", log.display()))?;
    let err = file.try_clone().map_err(|e| e.to_string())?;
    let status = Command::new("cargo")
        .args(["build", "--release"])
        .current_dir(root)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .stdin(Stdio::null())
        .stdout(file)
        .stderr(err)
        .no_window()
        .status()
        .map_err(|e| format!("cargo: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("cargo build failed; see {}", log.display()))
    }
}

#[cfg(all(test, unix))]
mod keep_tests;

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    pub(super) fn run(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// An origin with one commit on main, and a clone of it.
    pub(super) fn repos(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("valk-follow-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (origin, work, clone) = (base.join("origin"), base.join("work"), base.join("clone"));
        std::fs::create_dir_all(&work).unwrap();
        run(&work, &["init", "--quiet", "-b", "main"]);
        std::fs::write(work.join("a"), "1").unwrap();
        run(&work, &["add", "a"]);
        run(&work, &["commit", "--quiet", "-m", "first"]);
        run(&base, &["clone", "--quiet", "--bare", "work", "origin"]);
        run(
            &work,
            &["remote", "add", "origin", &origin.to_string_lossy()],
        );
        run(&base, &["clone", "--quiet", "origin", "clone"]);
        (base, work, clone)
    }

    pub(super) fn push_commit(work: &Path, subject: &str) {
        std::fs::write(work.join("a"), subject).unwrap();
        run(work, &["commit", "--quiet", "-am", subject]);
        run(work, &["push", "--quiet", "origin", "main"]);
    }

    /// A fake cargo: writes a new target/release/valk, as a real build does.
    fn builds(root: &Path) -> Result<(), String> {
        let dir = root.join("target/release");
        std::fs::create_dir_all(&dir).unwrap();
        let tmp = dir.join("valk.new");
        std::fs::write(&tmp, "bin").unwrap();
        std::fs::rename(tmp, dir.join("valk")).unwrap();
        Ok(())
    }

    #[test]
    fn a_merge_on_main_is_pulled_built_and_offered_once() {
        let (base, work, clone) = repos("ready");
        let mut memo = Memo::default();
        // The daemon runs what's built now.
        builds(&clone).unwrap();
        let running = file_id(&clone.join("target/release/valk"));
        push_commit(&work, "merged a PR");
        match source_step(&clone, running, &mut memo, &builds) {
            Look::Ready { exe, subject, .. } => {
                assert_eq!(exe, clone.join("target/release/valk"));
                assert_eq!(subject.as_deref(), Some("merged a PR"));
            }
            other => panic!("{other:?}"),
        }
        // Once the daemon runs it, it's current, and cargo isn't asked again.
        let running = file_id(&clone.join("target/release/valk"));
        let never = |_: &Path| -> Result<(), String> { panic!("built twice") };
        assert!(matches!(
            source_step(&clone, running, &mut memo, &never),
            Look::Current(_)
        ));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_checkout_off_main_or_dirty_is_left_alone() {
        let (base, work, clone) = repos("alone");
        push_commit(&work, "moved");
        let never = |_: &Path| -> Result<(), String> { panic!("built") };
        std::fs::write(clone.join("a"), "mine").unwrap();
        let look = source_step(&clone, None, &mut Memo::default(), &never);
        assert_eq!(
            look,
            Look::Skip("the checkout has uncommitted changes".into())
        );
        run(&clone, &["checkout", "--quiet", "-b", "feat/x"]);
        let look = source_step(&clone, None, &mut Memo::default(), &never);
        assert_eq!(
            look,
            Look::Skip("the checkout is on feat/x, not main".into())
        );
        // Neither moved it.
        run(&clone, &["checkout", "--quiet", "-f", "main"]);
        assert_eq!(git(&clone, &["log", "-1", "--format=%s"]).unwrap(), "first");
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_failed_build_waits_for_the_next_commit() {
        let (base, work, clone) = repos("failed");
        let mut memo = Memo::default();
        push_commit(&work, "broken");
        let fails = |_: &Path| -> Result<(), String> { Err("cargo build failed".into()) };
        let Look::Failed { commit, .. } = source_step(&clone, None, &mut memo, &fails) else {
            panic!("expected a failure");
        };
        memo.failed = Some(commit);
        let never = |_: &Path| -> Result<(), String> { panic!("retried") };
        assert!(matches!(
            source_step(&clone, None, &mut memo, &never),
            Look::Wait(_)
        ));
        push_commit(&work, "fixed");
        assert!(matches!(
            source_step(&clone, None, &mut memo, &builds),
            Look::Ready { .. }
        ));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_quiet_agent_still_holds_the_switch_and_one_waiting_on_you_doesnt() {
        assert!(mid_turn(AgentState::Working));
        assert!(mid_turn(AgentState::Stale));
        for state in [
            AgentState::Idle,
            AgentState::NeedsInput,
            AgentState::Blocked,
            AgentState::ReviewReady,
            AgentState::Exited,
            AgentState::Unknown,
        ] {
            assert!(!mid_turn(state), "{state:?}");
        }
    }

    #[test]
    fn the_checkout_is_the_one_whose_target_release_holds_the_binary() {
        let (base, _work, clone) = repos("checkout");
        let exe = clone.join("target/release/valk");
        assert_eq!(checkout_of(&exe), Some(clone.clone()));
        assert_eq!(checkout_of(&clone.join("target/debug/valk")), None);
        assert_eq!(checkout_of(Path::new("/usr/local/bin/valk")), None);
        let _ = std::fs::remove_dir_all(base);
    }
}
