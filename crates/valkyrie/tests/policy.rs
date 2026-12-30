//! ADR-0013 §5 with the real binary: an accepted `ship` policy keeps Claude's turn
//! going while the work is short of where the user ships it, once per turn, and is
//! silent otherwise.
#![cfg(unix)]

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use valkyrie_proto::{DecisionKind, NewDecision, Provenance};

const BIN: &str = env!("CARGO_BIN_EXE_valk");

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

/// What `valk hook claude` prints for a Stop in `repo`, with the store at `store`.
/// No daemon is running: the block can't wait on one.
fn stop(dir: &Path, repo: &Path, active: bool) -> String {
    stop_with(dir, repo, active, None)
}

/// `stop`, with `gh` taken from `bin` first when given.
fn stop_with(dir: &Path, repo: &Path, active: bool, bin: Option<&Path>) -> String {
    run_hook(dir, repo, active, bin, &dir.join("run/none.sock"))
}

/// `stop_with`, with a daemon stand-in on the socket: what the hook printed, and
/// the payload it sent.
fn stop_heard(
    dir: &Path,
    repo: &Path,
    active: bool,
    bin: Option<&Path>,
) -> (String, serde_json::Value) {
    stop_on(dir, repo, active, bin, None)
}

/// `stop_heard` in a session on `item`, which the stand-in gives the hook when it
/// asks (`ClientMsg::MyItem`); none, and it answers as the daemon does then.
fn stop_on(
    dir: &Path,
    repo: &Path,
    active: bool,
    bin: Option<&Path>,
    item: Option<valkyrie_proto::Item>,
) -> (String, serde_json::Value) {
    stop_served(dir, repo, active, bin, item, None)
}

/// `stop_on` in a session Valkyrie launched in `launch`, when given.
fn stop_on_launched(
    dir: &Path,
    repo: &Path,
    active: bool,
    bin: Option<&Path>,
    item: Option<valkyrie_proto::Item>,
    launch: Option<&Path>,
) -> (String, serde_json::Value) {
    stop_served_launched(dir, repo, active, bin, item, None, launch)
}

/// `stop_on`, with what the stand-in says of the turn when the hook asks
/// (`ClientMsg::MyTurn`, backlog #357); none, and it answers as an older daemon
/// does, with an error.
fn stop_served(
    dir: &Path,
    repo: &Path,
    active: bool,
    bin: Option<&Path>,
    item: Option<valkyrie_proto::Item>,
    turn: Option<(bool, bool, bool)>,
) -> (String, serde_json::Value) {
    stop_served_launched(dir, repo, active, bin, item, turn, None)
}

/// `stop_served` in a session Valkyrie launched in `launch`, when given.
fn stop_served_launched(
    dir: &Path,
    repo: &Path,
    active: bool,
    bin: Option<&Path>,
    item: Option<valkyrie_proto::Item>,
    turn: Option<(bool, bool, bool)>,
    launch: Option<&Path>,
) -> (String, serde_json::Value) {
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;
    use valkyrie_proto::{Reply, ServerMsg, codec};
    let run = dir.join("run");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
    let socket = run.join("d.sock");
    let _ = std::fs::remove_file(&socket);
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let daemon = std::thread::spawn(move || {
        loop {
            let (mut conn, _) = listener.accept().unwrap();
            let mut len = [0u8; 4];
            conn.read_exact(&mut len).unwrap();
            let mut body = vec![0u8; u32::from_be_bytes(len) as usize];
            conn.read_exact(&mut body).unwrap();
            let msg: serde_json::Value = serde_json::from_slice(&body).unwrap();
            match msg["t"].as_str() {
                Some("my_item") => {
                    let req = msg["req"].as_u64().unwrap();
                    let reply = match &item {
                        Some(item) => ServerMsg::Ok {
                            req,
                            reply: Reply::Item {
                                item: Box::new(item.clone()),
                                note: None,
                            },
                        },
                        None => ServerMsg::Err {
                            req,
                            message: "this session isn't on a backlog item; say which".into(),
                        },
                    };
                    conn.write_all(&codec::encode(&reply).unwrap()).unwrap();
                }
                Some("my_turn") => {
                    let req = msg["req"].as_u64().unwrap();
                    let reply = match turn {
                        Some((wrapped, worked, asking)) => ServerMsg::Ok {
                            req,
                            reply: Reply::Turn {
                                wrapped,
                                worked,
                                asking,
                            },
                        },
                        None => ServerMsg::Err {
                            req,
                            message: "unknown request".into(),
                        },
                    };
                    conn.write_all(&codec::encode(&reply).unwrap()).unwrap();
                }
                Some("hook") => return msg["payload"].clone(),
                _ => panic!("unexpected {msg}"),
            }
        }
    });
    let out = run_hook_launched(dir, repo, active, bin, &socket, launch);
    (out, daemon.join().unwrap())
}

fn run_hook(dir: &Path, repo: &Path, active: bool, bin: Option<&Path>, socket: &Path) -> String {
    run_hook_launched(dir, repo, active, bin, socket, None)
}

/// `run_hook` in a session Valkyrie launched in `launch`, when given.
fn run_hook_launched(
    dir: &Path,
    repo: &Path,
    active: bool,
    bin: Option<&Path>,
    socket: &Path,
    launch: Option<&Path>,
) -> String {
    run_agent_hook("claude", dir, repo, active, bin, socket, launch)
}

thread_local! {
    /// The `$VALK_PROFILE` the next hooks on this thread run with; unset when `None`.
    static PROFILE: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

/// `f`, with the hooks it runs on the profile `profile` (backlog #453).
fn on_profile<T>(profile: &'static str, f: impl FnOnce() -> T) -> T {
    PROFILE.set(Some(profile));
    let out = f();
    PROFILE.set(None);
    out
}

/// `run_hook_launched`, as `valk hook <agent>`.
fn run_agent_hook(
    agent: &str,
    dir: &Path,
    repo: &Path,
    active: bool,
    bin: Option<&Path>,
    socket: &Path,
    launch: Option<&Path>,
) -> String {
    let mut path = std::env::var_os("PATH").unwrap_or_default();
    if let Some(bin) = bin {
        let dirs = std::iter::once(bin.to_path_buf()).chain(std::env::split_paths(&path));
        path = std::env::join_paths(dirs.collect::<Vec<_>>()).unwrap();
    }
    let mut hook = common::outside_session(BIN);
    match launch {
        Some(launch) => hook.env("VALK_LAUNCH_DIR", launch),
        None => hook.env_remove("VALK_LAUNCH_DIR"),
    };
    match PROFILE.get() {
        Some(profile) => hook.env("VALK_PROFILE", profile),
        None => hook.env_remove("VALK_PROFILE"),
    };
    let mut child = hook
        .args(["hook", agent])
        .env("VALK_SESSION", "1")
        .env("VALK_SOCKET", socket)
        .env("VALK_CONTEXT", dir.join("context"))
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("PATH", path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let payload = serde_json::json!({"hook_event_name": "Stop", "cwd": repo,
        "stop_hook_active": active, "last_assistant_message": "Done."});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "the hook always exits 0");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn a_ship_policy_keeps_the_turn_going_until_work_is_where_the_user_ships_it() {
    let dir = Dir(std::env::temp_dir().join(format!("valkyrie-policy-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let repo = dir.0.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    git(
        &dir.0,
        &["init", "--quiet", "--bare", "-b", "main", "origin.git"],
    );
    git(&repo, &["init", "--quiet", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "--quiet", "-m", "init"]);
    git(&repo, &["remote", "add", "origin", "../origin.git"]);
    git(&repo, &["push", "--quiet", "-u", "origin", "main"]);
    git(&repo, &["checkout", "--quiet", "-b", "fix"]);
    std::fs::write(repo.join("a.txt"), "fixed").unwrap();

    // No policy: the hook says nothing, whatever the work.
    assert_eq!(stop(&dir.0, &repo, false), "");

    // The user's policy: commit and push.
    let store = valkyrie_context::Store::new(dir.0.join("context"));
    let new = NewDecision {
        cwd: repo.clone(),
        title: "Ship finished work by pushing its branch".into(),
        body: "template: ship\nuntil: push\nchecks: true".into(),
        kind: DecisionKind::Policy,
        propose: false,
        supersedes: None,
        review_every: None,
        session: None,
        scope: None,
    };
    let human = Provenance {
        by: "human".into(),
        ..Default::default()
    };
    let id = store.decide(&new, human.clone(), 1).unwrap().id;

    // Uncommitted: blocked, with the template's text and the accepted checks.
    let out = stop(&dir.0, &repo, false);
    let block: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(block["decision"], "block", "{out}");
    let reason = block["reason"].as_str().unwrap();
    assert!(
        reason.starts_with(&format!("Valkyrie policy #{id}, accepted")),
        "{reason}"
    );
    assert!(
        reason.contains("`fix` has changes that aren't committed"),
        "{reason}"
    );
    assert!(
        reason.contains("Run `true`.") && reason.contains("commit and push"),
        "{reason}"
    );

    // A session on a profile short of full gets no policy (backlog #453).
    for profile in ["lean", "none"] {
        assert_eq!(on_profile(profile, || stop(&dir.0, &repo, false)), "");
    }
    assert!(on_profile("full", || stop(&dir.0, &repo, false)).contains("\"block\""));

    // Once per turn: the stop after a block goes through.
    assert_eq!(stop(&dir.0, &repo, true), "");

    // Committed but not pushed: still short of a push.
    git(&repo, &["commit", "--quiet", "-am", "fix"]);
    assert!(stop(&dir.0, &repo, false).contains("aren't pushed"));

    // Pushed: where this user ships, so the turn ends.
    git(&repo, &["push", "--quiet", "-u", "origin", "fix"]);
    assert_eq!(stop(&dir.0, &repo, false), "");

    // The default branch is never blocked, even with changes on it.
    git(&repo, &["checkout", "--quiet", "main"]);
    std::fs::write(repo.join("a.txt"), "on main").unwrap();
    assert_eq!(stop(&dir.0, &repo, false), "");

    // A body that isn't a policy is refused when it's recorded.
    let bad = NewDecision {
        body: "ship everything always".into(),
        ..new
    };
    assert!(store.decide(&bad, human, 2).is_err());
}

#[test]
fn a_ship_policy_keeps_a_codex_turn_going_too() {
    // Codex's Stop blocks like Claude's (backlog #356): same output, and the next
    // stop says `stop_hook_active`.
    let dir =
        Dir(std::env::temp_dir().join(format!("valkyrie-policy-codex-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let repo = dir.0.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--quiet", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "--quiet", "-m", "init"]);
    git(&repo, &["checkout", "--quiet", "-b", "fix"]);
    std::fs::write(repo.join("a.txt"), "fixed").unwrap();
    let store = valkyrie_context::Store::new(dir.0.join("context"));
    let new = NewDecision {
        cwd: repo.clone(),
        title: "Ship finished work by pushing its branch".into(),
        body: "template: ship\nuntil: push\nchecks: true".into(),
        kind: DecisionKind::Policy,
        propose: false,
        supersedes: None,
        review_every: None,
        session: None,
        scope: None,
    };
    let human = Provenance {
        by: "human".into(),
        ..Default::default()
    };
    store.decide(&new, human, 1).unwrap();
    let socket = dir.0.join("run/none.sock");
    let hook = |agent: &str, active: bool| {
        run_agent_hook(agent, &dir.0, &repo, active, None, &socket, None)
    };

    let out = hook("codex", false);
    let block: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(block["decision"], "block", "{out}");
    assert!(
        block["reason"]
            .as_str()
            .unwrap()
            .contains("`fix` has changes that aren't committed"),
        "{out}"
    );
    // Once per turn, as for Claude.
    assert_eq!(hook("codex", true), "");
    // An agent whose Stop can't block isn't answered.
    assert_eq!(hook("generic", false), "");
}

#[test]
fn the_users_habit_ships_in_a_repository_with_no_policy_of_its_own() {
    let dir = Dir(std::env::temp_dir().join(format!("valkyrie-habit-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let repo = dir.0.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--quiet", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "--quiet", "-m", "init"]);
    git(&repo, &["checkout", "--quiet", "-b", "fix"]);
    std::fs::write(repo.join("a.txt"), "fixed").unwrap();

    let store = valkyrie_context::Store::new(dir.0.join("context"));
    let human = Provenance {
        by: "human".into(),
        ..Default::default()
    };
    let policy = |cwd: PathBuf, body: &str| NewDecision {
        cwd,
        title: "Ship".into(),
        body: body.into(),
        kind: DecisionKind::Policy,
        propose: false,
        supersedes: None,
        review_every: None,
        session: None,
        scope: None,
    };
    // The habit, recorded once for every project.
    let user = valkyrie_context::project::user();
    let habit = store
        .decide(
            &policy(user, "template: ship\nuntil: commit"),
            human.clone(),
            1,
        )
        .unwrap()
        .id;
    let block = |out: String| -> String {
        let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
        assert_eq!(v["decision"], "block", "{out}");
        v["reason"].as_str().unwrap().to_owned()
    };
    // A repository with nothing of its own: the habit alone, with whatever checks
    // the project uses.
    let reason = block(stop(&dir.0, &repo, false));
    assert!(
        reason.starts_with(&format!("Valkyrie policy your habit #{habit}, accepted")),
        "{reason}"
    );
    assert!(reason.contains("Run the project's checks"), "{reason}");

    // The repository's facts lie over it.
    let facts = store
        .decide(
            &policy(repo.clone(), "template: ship\nchecks: true\nci: gh"),
            human,
            2,
        )
        .unwrap()
        .id;
    let reason = block(stop(&dir.0, &repo, false));
    assert!(
        reason.starts_with(&format!(
            "Valkyrie policy your habit #{habit} with #{facts}, accepted"
        )),
        "{reason}"
    );
    assert!(reason.contains("Run `true`."), "{reason}");

    // Committed: as far as this user ships.
    git(&repo, &["commit", "--quiet", "-am", "fix"]);
    assert_eq!(stop(&dir.0, &repo, false), "");
}

#[test]
fn ci_fix_keeps_the_agent_on_a_red_pull_request_twice_then_lets_it_stop() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir(std::env::temp_dir().join(format!("valkyrie-ci-fix-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let repo = dir.0.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    git(
        &dir.0,
        &["init", "--quiet", "--bare", "-b", "main", "origin.git"],
    );
    git(&repo, &["init", "--quiet", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "--quiet", "-m", "init"]);
    git(&repo, &["remote", "add", "origin", "../origin.git"]);
    git(&repo, &["push", "--quiet", "-u", "origin", "main"]);
    git(&repo, &["checkout", "--quiet", "-b", "fix"]);
    std::fs::write(repo.join("a.txt"), "fixed").unwrap();
    git(&repo, &["commit", "--quiet", "-am", "fix"]);
    git(&repo, &["push", "--quiet", "-u", "origin", "fix"]);

    // A `gh` that answers with whatever the test last wrote.
    let bin = dir.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let answer = dir.0.join("gh.json");
    let gh = bin.join("gh");
    std::fs::write(&gh, format!("#!/bin/sh\ncat '{}'\n", answer.display())).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let pr = "https://github.com/o/r/pull/93";
    let red = serde_json::json!({"state": "OPEN", "url": pr, "statusCheckRollup": [
        {"name": "test", "workflowName": "CI", "conclusion": "FAILURE",
         "detailsUrl": "https://github.com/o/r/actions/runs/555/job/1"},
        {"context": "bamboo/PLAN", "state": "FAILURE",
         "targetUrl": "https://bamboo.example.com/browse/PLAN-7"}]});
    std::fs::write(&answer, red.to_string()).unwrap();
    let stop = |active| stop_with(&dir.0, &repo, active, Some(&bin));

    // No `ci` accepted: a red PR is the user's, as before.
    assert_eq!(stop(false), "");

    let store = valkyrie_context::Store::new(dir.0.join("context"));
    let human = Provenance {
        by: "human".into(),
        ..Default::default()
    };
    // The repository's facts alone, with no habit saying how far to ship.
    let facts = store
        .decide(
            &NewDecision {
                cwd: repo.clone(),
                title: "Checks to run before shipping".into(),
                body: "template: ship\nchecks: make check\nci: gh".into(),
                kind: DecisionKind::Policy,
                propose: false,
                supersedes: None,
                review_every: None,
                session: None,
                scope: None,
            },
            human,
            1,
        )
        .unwrap()
        .id;
    let block = |out: String| -> String {
        let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
        assert_eq!(v["decision"], "block", "{out}");
        v["reason"].as_str().unwrap().to_owned()
    };
    let reason = block(stop(false));
    assert!(
        reason.starts_with(&format!("Valkyrie policy #{facts}, accepted")),
        "{reason}"
    );
    assert!(reason.contains("PR #93 (branch `fix`)"), "{reason}");
    assert!(
        reason.contains("`CI / test`: `gh run view 555 --log-failed`"),
        "{reason}"
    );
    assert!(
        reason.contains("`bamboo/PLAN`: https://bamboo.example.com/browse/PLAN-7"),
        "{reason}"
    );
    assert!(reason.contains("run `make check`, push"), "{reason}");
    assert!(reason.contains("block 1 of 2"), "{reason}");
    // Once per turn.
    assert_eq!(stop(true), "");
    // Green, or still running: nothing to fix.
    let green = serde_json::json!({"state": "OPEN", "url": pr, "statusCheckRollup": [
        {"name": "test", "conclusion": "SUCCESS"}, {"name": "lint", "status": "IN_PROGRESS"}]});
    std::fs::write(&answer, green.to_string()).unwrap();
    assert_eq!(stop(false), "");
    // Red again: the second and last block, then the user's.
    std::fs::write(&answer, red.to_string()).unwrap();
    assert!(block(stop(false)).contains("block 2 of 2"));
    // The stop after the last block, still red: through, and marked for the
    // queue as the user's.
    let (out, payload) = stop_heard(&dir.0, &repo, true, Some(&bin));
    assert_eq!(out, "");
    assert_eq!(payload["valk_ci_fix_spent"]["pr"], pr, "{payload}");
    assert!(payload["valk_continued"].is_null());
    // And every red stop after it.
    let (out, payload) = stop_heard(&dir.0, &repo, false, Some(&bin));
    assert_eq!(out, "");
    assert_eq!(payload["valk_ci_fix_spent"]["blocks"], 2, "{payload}");
    // Green again: an ordinary turn end.
    std::fs::write(&answer, green.to_string()).unwrap();
    let (_, payload) = stop_heard(&dir.0, &repo, true, Some(&bin));
    assert!(payload["valk_ci_fix_spent"].is_null(), "{payload}");
    std::fs::write(&answer, red.to_string()).unwrap();
    // Another pull request starts its own count.
    let other = red.to_string().replace("/pull/93", "/pull/94");
    std::fs::write(&answer, other).unwrap();
    assert!(block(stop(false)).contains("PR #94"));
    // The stop after a first block on it isn't marked: tries are left.
    let (_, payload) = stop_heard(&dir.0, &repo, true, Some(&bin));
    assert!(payload["valk_ci_fix_spent"].is_null(), "{payload}");

    // Only checks cancelled before they ran (no runner, #465): a rerun, no fix
    // spent, three times a pushed head, then the user's.
    let cancelled = |pr: &str, head: &str| {
        serde_json::json!({"state": "OPEN", "url": pr, "headRefOid": head, "statusCheckRollup": [
            {"name": "desktop (macos-latest)", "workflowName": "test", "status": "COMPLETED",
             "conclusion": "CANCELLED",
             "detailsUrl": "https://github.com/o/r/actions/runs/777/job/2"},
            {"name": "rust", "workflowName": "test", "status": "COMPLETED",
             "conclusion": "SUCCESS"}]})
        .to_string()
    };
    let pr95 = "https://github.com/o/r/pull/95";
    std::fs::write(&answer, cancelled(pr95, "aaa")).unwrap();
    for n in 1..=3 {
        let (out, payload) = stop_heard(&dir.0, &repo, false, Some(&bin));
        let reason = block(out);
        assert!(
            reason.contains(&format!("rerun {n} of 3 for this push")),
            "{reason}"
        );
        assert!(reason.contains("Don't change code for them"), "{reason}");
        assert!(
            reason.contains("`test / desktop (macos-latest)` (cancelled): `gh run view 777"),
            "{reason}"
        );
        assert_eq!(payload["valk_continued"]["mode"], "rerun", "{payload}");
        // The stop right after it: through, with reruns left until the third.
        let (out, payload) = stop_heard(&dir.0, &repo, true, Some(&bin));
        assert_eq!(out, "");
        assert_eq!(payload["valk_ci_fix_spent"].is_null(), n < 3, "{payload}");
    }
    // Spent on this push: the user's, marked so.
    let (out, payload) = stop_heard(&dir.0, &repo, false, Some(&bin));
    assert_eq!(out, "");
    assert_eq!(payload["valk_ci_fix_spent"]["reruns"], 3, "{payload}");
    // A new push starts over, and no fix was spent on any of it.
    std::fs::write(&answer, cancelled(pr95, "bbb")).unwrap();
    assert!(block(stop(false)).contains("rerun 1 of 3"));
    std::fs::write(&answer, red.to_string().replace("/pull/93", "/pull/95")).unwrap();
    assert!(block(stop(false)).contains("block 1 of 2"));
}

/// `ci: agent` (ADR-0016 §5): Valkyrie can't read the CI, so a clean stop with an
/// open pull request asks the agent to check it, once per pushed head, twice per
/// pull request.
#[test]
fn ci_agent_asks_once_per_pushed_head_and_twice_per_pull_request() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir(std::env::temp_dir().join(format!("valkyrie-ci-agent-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let repo = dir.0.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    git(
        &dir.0,
        &["init", "--quiet", "--bare", "-b", "main", "origin.git"],
    );
    git(&repo, &["init", "--quiet", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "--quiet", "-m", "init"]);
    git(&repo, &["remote", "add", "origin", "../origin.git"]);
    git(&repo, &["push", "--quiet", "-u", "origin", "main"]);
    git(&repo, &["checkout", "--quiet", "-b", "fix"]);
    std::fs::write(repo.join("a.txt"), "fixed").unwrap();
    git(&repo, &["commit", "--quiet", "-am", "fix"]);
    git(&repo, &["push", "--quiet", "-u", "origin", "fix"]);

    let bin = dir.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let answer = dir.0.join("gh.json");
    let gh = bin.join("gh");
    std::fs::write(&gh, format!("#!/bin/sh\ncat '{}'\n", answer.display())).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let pr = "https://github.com/o/r/pull/93";
    let open = |head: &str| {
        // No checks on GitHub at all: that's why the CI is the agent's to read.
        let v = serde_json::json!({"state": "OPEN", "url": pr, "headRefOid": head,
            "statusCheckRollup": []});
        std::fs::write(&answer, v.to_string()).unwrap();
    };
    open("aaa");
    let stop = |active| stop_heard(&dir.0, &repo, active, Some(&bin));

    // No `ci` accepted: a clean stop is an ordinary turn end.
    assert_eq!(stop(false).0, "");

    let store = valkyrie_context::Store::new(dir.0.join("context"));
    let facts = store
        .decide(
            &NewDecision {
                cwd: repo.clone(),
                title: "Checks to run before shipping".into(),
                body: "template: ship\nchecks: make check\nci: agent".into(),
                kind: DecisionKind::Policy,
                propose: false,
                supersedes: None,
                review_every: None,
                session: None,
                scope: None,
            },
            Provenance {
                by: "human".into(),
                ..Default::default()
            },
            1,
        )
        .unwrap()
        .id;
    let block = |out: &str| -> String {
        let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
        assert_eq!(v["decision"], "block", "{out}");
        v["reason"].as_str().unwrap().to_owned()
    };
    let (out, payload) = stop(false);
    let reason = block(&out);
    assert!(
        reason.starts_with(&format!("Valkyrie policy #{facts}, accepted")),
        "{reason}"
    );
    assert!(reason.contains("pull request #93"), "{reason}");
    assert!(reason.contains("Run `make check` first"), "{reason}");
    assert!(reason.contains("block 1 of 2"), "{reason}");
    assert_eq!(payload["valk_continued"]["template"], "ci-fix", "{payload}");
    assert_eq!(payload["valk_continued"]["mode"], "agent", "{payload}");
    // The stop right after a block goes through, and so does a stop with the
    // head unchanged: once per head.
    assert_eq!(stop(true).0, "");
    assert_eq!(stop(false).0, "");
    // Pushed since: the second and last block.
    open("bbb");
    assert!(block(&stop(false).0).contains("block 2 of 2"));
    // A third head is over the cap for this pull request.
    open("ccc");
    assert_eq!(stop(false).0, "");
    // Another pull request starts its own count.
    let other = serde_json::json!({"state": "OPEN", "url": "https://github.com/o/r/pull/94",
        "headRefOid": "aaa", "statusCheckRollup": []});
    std::fs::write(&answer, other.to_string()).unwrap();
    assert!(block(&stop(false).0).contains("pull request #94"));
    // Nothing to ask once it's merged, or when gh can't say.
    let merged = serde_json::json!({"state": "MERGED", "url": pr});
    std::fs::write(&answer, merged.to_string()).unwrap();
    assert_eq!(stop(false).0, "");
}

/// A session that took another item and works it in a second worktree stops with
/// its cwd still in the first (backlog #68): `ci-fix` reads the item's branch and
/// pull request, not the cwd's merged one.
#[test]
fn ci_fix_reads_the_taken_items_worktree_not_the_cwd() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir(std::env::temp_dir().join(format!("valkyrie-taken-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let repo = dir.0.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    git(
        &dir.0,
        &["init", "--quiet", "--bare", "-b", "main", "origin.git"],
    );
    git(&repo, &["init", "--quiet", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "--quiet", "-m", "init"]);
    git(&repo, &["remote", "add", "origin", "../origin.git"]);
    git(&repo, &["push", "--quiet", "-u", "origin", "main"]);
    // The cwd: the first item's branch, pushed, its PR merged.
    git(&repo, &["checkout", "--quiet", "-b", "fix/38"]);
    std::fs::write(repo.join("a.txt"), "38").unwrap();
    git(&repo, &["commit", "--quiet", "-am", "38"]);
    git(&repo, &["push", "--quiet", "-u", "origin", "fix/38"]);
    // The item it took next, in a worktree of its own, its PR red.
    let other = dir.0.join("app-65");
    let other_s = other.to_str().unwrap();
    git(
        &repo,
        &[
            "worktree", "add", "--quiet", "-b", "fix/65", other_s, "main",
        ],
    );
    std::fs::write(other.join("a.txt"), "65").unwrap();
    git(&other, &["commit", "--quiet", "-am", "65"]);
    git(&other, &["push", "--quiet", "-u", "origin", "fix/65"]);

    // A `gh` that knows both: #101 by its URL is red, anything else merged.
    let (merged, red) = (
        "https://github.com/o/r/pull/98",
        "https://github.com/o/r/pull/101",
    );
    let bin = dir.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let gh = bin.join("gh");
    let red_json = serde_json::json!({"state": "OPEN", "url": red, "statusCheckRollup": [
        {"name": "test", "workflowName": "CI", "conclusion": "FAILURE",
         "detailsUrl": "https://github.com/o/r/actions/runs/7/job/1"}]});
    let merged_json =
        serde_json::json!({"state": "MERGED", "url": merged, "statusCheckRollup": []});
    std::fs::write(
        &gh,
        format!(
            "#!/bin/sh\nif [ \"$3\" = '{red}' ]; then echo '{red_json}'; else echo '{merged_json}'; fi\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();

    let store = valkyrie_context::Store::new(dir.0.join("context"));
    let human = Provenance {
        by: "human".into(),
        ..Default::default()
    };
    store
        .decide(
            &NewDecision {
                cwd: repo.clone(),
                title: "Checks to run before shipping".into(),
                body: "template: ship\nchecks: make check\nci: gh".into(),
                kind: DecisionKind::Policy,
                propose: false,
                supersedes: None,
                review_every: None,
                session: None,
                scope: None,
            },
            human,
            1,
        )
        .unwrap();

    // On no item: the cwd's merged PR, nothing to fix.
    let (out, _) = stop_on(&dir.0, &repo, false, Some(&bin), None);
    assert_eq!(out, "");
    // On #65: its worktree and its red PR.
    let item: valkyrie_proto::Item = serde_json::from_value(serde_json::json!({
        "id": 65, "title": "t", "created": 0, "updated": 0, "sessions": [1], "taken": [1],
        "project": repo, "branch": "fix/65", "branch_taken": true, "pr": red,
    }))
    .unwrap();
    let (out, payload) = stop_on(&dir.0, &repo, false, Some(&bin), Some(item));
    let v: serde_json::Value = serde_json::from_str(out.trim()).expect(&out);
    assert_eq!(v["decision"], "block", "{out}");
    let reason = v["reason"].as_str().unwrap();
    assert!(reason.contains("PR #101 (branch `fix/65`)"), "{reason}");
    assert_eq!(payload["valk_continued"]["pr"], red, "{payload}");
}

/// ADR-0013 §1: a stop is judged where the session works, not wherever its shell
/// ended up. An agent that removed its own worktree has its shell put back in
/// another session's checkout, whose work isn't its to ship.
#[test]
fn a_stop_in_another_sessions_checkout_is_not_this_sessions_work() {
    let dir = Dir(std::env::temp_dir().join(format!("valkyrie-foreign-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let repo = dir.0.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    git(
        &dir.0,
        &["init", "--quiet", "--bare", "-b", "main", "origin.git"],
    );
    git(&repo, &["init", "--quiet", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "--quiet", "-m", "init"]);
    git(&repo, &["remote", "add", "origin", "../origin.git"]);
    git(&repo, &["push", "--quiet", "-u", "origin", "main"]);
    // Another session's work in the main checkout: a change not committed.
    git(&repo, &["checkout", "--quiet", "-b", "theirs"]);
    std::fs::write(repo.join("a.txt"), "theirs").unwrap();
    // This session's own worktree, launched in.
    let mine = dir.0.join("app-mine");
    git(
        &repo,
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
    let store = valkyrie_context::Store::new(dir.0.join("context"));
    let human = Provenance {
        by: "human".into(),
        ..Default::default()
    };
    store
        .decide(
            &NewDecision {
                cwd: repo.clone(),
                title: "Ship finished work by pushing its branch".into(),
                body: "template: ship\nuntil: push".into(),
                kind: DecisionKind::Policy,
                propose: false,
                supersedes: None,
                review_every: None,
                session: None,
                scope: None,
            },
            human,
            1,
        )
        .unwrap();
    let socket = dir.0.join("run/none.sock");
    let stop =
        |launch: Option<&Path>| run_hook_launched(&dir.0, &repo, false, None, &socket, launch);

    // The session that launched there is told to ship it.
    assert!(stop(Some(&repo)).contains("aren't committed"));
    // Not launched by Valkyrie: the cwd, as before.
    assert!(stop(None).contains("aren't committed"));
    // Launched in its own worktree: the main checkout's work isn't its.
    assert_eq!(stop(Some(&mine)), "");
    // Its worktree removed, the shell put back in the main checkout: still not.
    git(
        &repo,
        &["worktree", "remove", "--force", mine.to_str().unwrap()],
    );
    assert_eq!(stop(Some(&mine)), "");
}

/// #406: a session launched for something else (machine upkeep from
/// ~/Downloads, which happens to be a git repository) that makes a one-line
/// change in an unrelated personal repository isn't project work. The user's
/// habit holds in the repository the session was started in; elsewhere only that
/// repository's own `until` does, even once the session took an item there.
#[test]
fn the_users_habit_holds_where_the_session_started_not_in_an_unrelated_repository() {
    let dir = Dir(std::env::temp_dir().join(format!("valkyrie-adhoc-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let repo = |name: &str| {
        let repo = dir.0.join(name);
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "--quiet", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "a").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "--quiet", "-m", "init"]);
        repo
    };
    let (downloads, dotfiles) = (repo("Downloads"), repo("dotfiles"));
    git(&dotfiles, &["checkout", "--quiet", "-b", "tweak"]);
    std::fs::write(dotfiles.join("a.txt"), "one line").unwrap();

    let store = valkyrie_context::Store::new(dir.0.join("context"));
    let human = Provenance {
        by: "human".into(),
        ..Default::default()
    };
    let policy = |cwd: PathBuf, body: &str| NewDecision {
        cwd,
        title: "Ship".into(),
        body: body.into(),
        kind: DecisionKind::Policy,
        propose: false,
        supersedes: None,
        review_every: None,
        session: None,
        scope: None,
    };
    store
        .decide(
            &policy(
                valkyrie_context::project::user(),
                "template: ship\nuntil: pr",
            ),
            human.clone(),
            1,
        )
        .unwrap();
    // The item the session filed and took there, as the prompt told it to.
    let item: valkyrie_proto::Item = serde_json::from_value(serde_json::json!({
        "id": 9, "title": "tweak", "created": 0, "updated": 0, "sessions": [1], "taken": [1],
        "project": dotfiles, "branch": "tweak", "branch_taken": true,
    }))
    .unwrap();
    let stop = |cwd: &Path, launch: &Path| {
        stop_on_launched(&dir.0, cwd, false, None, Some(item.clone()), Some(launch)).0
    };

    // Started in ~/Downloads: the tweak in the dotfiles isn't held to the habit,
    // whether the shell is there or still in ~/Downloads.
    assert_eq!(stop(&dotfiles, &downloads), "");
    assert_eq!(stop(&downloads, &downloads), "");
    // Started outside git (the home directory): the same.
    let home = dir.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    assert_eq!(stop(&dotfiles, &home), "");
    // Started in the dotfiles themselves: the habit holds.
    assert!(stop(&dotfiles, &dotfiles).contains("aren't committed"));
    // A repository's own `until` holds whoever started the session.
    store
        .decide(
            &policy(dotfiles.clone(), "template: ship\nuntil: commit"),
            human,
            2,
        )
        .unwrap();
    assert!(stop(&dotfiles, &downloads).contains("aren't committed"));
}

/// #406: a change the user wants kept local is marked so on its branch, and the
/// `ship` policy leaves that branch alone. The block says how.
#[test]
fn a_branch_marked_local_is_not_held_to_ship() {
    let dir = Dir(std::env::temp_dir().join(format!("valkyrie-local-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let repo = dir.0.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--quiet", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "--quiet", "-m", "init"]);
    git(&repo, &["checkout", "--quiet", "-b", "fix/a"]);
    std::fs::write(repo.join("a.txt"), "tweak").unwrap();
    let store = valkyrie_context::Store::new(dir.0.join("context"));
    store
        .decide(
            &NewDecision {
                cwd: repo.clone(),
                title: "Ship".into(),
                body: "template: ship\nuntil: push".into(),
                kind: DecisionKind::Policy,
                propose: false,
                supersedes: None,
                review_every: None,
                session: None,
                scope: None,
            },
            Provenance {
                by: "human".into(),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    let out = stop(&dir.0, &repo, false);
    assert!(
        out.contains("git config branch.fix/a.valk-ship local"),
        "the block names the opt-out: {out}"
    );
    git(&repo, &["config", "branch.fix/a.valk-ship", "local"]);
    assert_eq!(stop(&dir.0, &repo, false), "");
    // Another branch in the same repository is still held to it.
    git(&repo, &["checkout", "--quiet", "-b", "fix/b"]);
    assert!(stop(&dir.0, &repo, false).contains("aren't committed"));
    // The whole repository, set by the user: nothing in it is.
    git(&repo, &["config", "valk.ship", "local"]);
    assert_eq!(stop(&dir.0, &repo, false), "");
}

/// #406: committed work whose push the agent couldn't make (the client refused
/// it) is asked about once per commit, not every turn after.
#[test]
fn unpushed_work_is_asked_about_once_per_commit() {
    let dir = Dir(std::env::temp_dir().join(format!("valkyrie-unpushed-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let repo = dir.0.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    git(
        &dir.0,
        &["init", "--quiet", "--bare", "-b", "main", "origin.git"],
    );
    git(&repo, &["init", "--quiet", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "--quiet", "-m", "init"]);
    git(&repo, &["remote", "add", "origin", "../origin.git"]);
    git(&repo, &["push", "--quiet", "-u", "origin", "main"]);
    git(&repo, &["checkout", "--quiet", "-b", "fix"]);
    std::fs::write(repo.join("a.txt"), "fixed").unwrap();
    git(&repo, &["commit", "--quiet", "-am", "fix"]);
    let store = valkyrie_context::Store::new(dir.0.join("context"));
    store
        .decide(
            &NewDecision {
                cwd: repo.clone(),
                title: "Ship".into(),
                body: "template: ship\nuntil: push".into(),
                kind: DecisionKind::Policy,
                propose: false,
                supersedes: None,
                review_every: None,
                session: None,
                scope: None,
            },
            Provenance {
                by: "human".into(),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    let out = stop(&dir.0, &repo, false);
    assert!(out.contains("aren't pushed"), "{out}");
    assert!(
        out.contains("push was refused"),
        "the block says it won't repeat: {out}"
    );
    // The next turn, nothing new committed: the agent was told and said why.
    assert_eq!(stop(&dir.0, &repo, false), "");
    // A new commit asks again.
    std::fs::write(repo.join("a.txt"), "more").unwrap();
    git(&repo, &["commit", "--quiet", "-am", "more"]);
    assert!(stop(&dir.0, &repo, false).contains("aren't pushed"));
    // Uncommitted changes still ask every turn.
    std::fs::write(repo.join("a.txt"), "dirty").unwrap();
    assert!(stop(&dir.0, &repo, false).contains("aren't committed"));
    assert!(stop(&dir.0, &repo, false).contains("aren't committed"));
}

/// Backlog #357: a turn that did work and stopped without a wrap-up is asked for
/// one, once; not when it wrapped up, did no work, or is the stop after a block.
#[test]
fn a_turn_that_did_work_without_a_wrap_up_is_asked_for_one_once() {
    let dir = Dir(std::env::temp_dir().join(format!("valkyrie-nudge-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let repo = dir.0.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--quiet", "-b", "main"]);

    let (out, sent) = stop_served(&dir.0, &repo, false, None, None, Some((false, true, false)));
    let block: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(block["decision"], "block");
    assert!(block["reason"].as_str().unwrap().contains("valk wrap"));
    assert_eq!(sent["valk_continued"]["template"], "wrap");
    assert_eq!(sent["valk_turn"]["nudged"], true);

    // The stop after it goes through, and says whether the agent then wrapped up.
    let (out, sent) = stop_served(&dir.0, &repo, true, None, None, Some((true, true, false)));
    assert_eq!(out, "");
    assert!(sent["valk_continued"].is_null());
    assert_eq!(sent["valk_turn"]["after_block"], true);
    assert_eq!(sent["valk_turn"]["wrapped"], true);

    for turn in [
        (true, true, false),
        (false, false, false),
        (false, true, true),
    ] {
        let (out, sent) = stop_served(&dir.0, &repo, false, None, None, Some(turn));
        assert_eq!(out, "", "{turn:?}");
        assert!(sent["valk_continued"].is_null());
        assert_eq!(sent["valk_turn"]["nudged"], false);
    }

    // A daemon that can't say: the stop goes through, unmarked.
    let (out, sent) = stop_on(&dir.0, &repo, false, None, None);
    assert_eq!(out, "");
    assert!(sent["valk_turn"].is_null());
}

/// Backlog #735: a bug's missing steps and the wrap-up line are one text, once; after
/// that the wrap-up is asked for alone. A chore is asked for no steps.
#[test]
fn a_bug_is_asked_for_its_missing_steps_once_in_the_same_block() {
    use valkyrie_proto::{ItemKind, NewItem};
    let dir = Dir(std::env::temp_dir().join(format!("valkyrie-stepask-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let repo = dir.0.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--quiet", "-b", "main"]);
    let backlog = valkyrie_context::backlog::Backlog::new(dir.0.join("state/valkyrie/backlog"));
    let add = |title: &str, kind| {
        let new = NewItem {
            title: title.into(),
            kind,
            ..Default::default()
        };
        backlog.add(&new, "human", 1).unwrap()
    };
    let (bug, chore) = (add("breaks", ItemKind::Bug), add("tidy", ItemKind::Chore));
    let worked = Some((false, true, false));
    let reason = |out: &str| -> String {
        let block: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
        block["reason"].as_str().unwrap().to_owned()
    };

    let (out, sent) = stop_served(&dir.0, &repo, false, None, Some(chore), worked);
    assert!(!reason(&out).contains("todo step"), "{out}");
    assert_eq!(sent["valk_continued"]["template"], "wrap");

    // Off for a session on a leaner profile, which doesn't use the ask up.
    let bare = || stop_served(&dir.0, &repo, false, None, Some(bug.clone()), worked);
    assert_eq!(on_profile("lean", bare).0, "");

    let (out, sent) = stop_served(&dir.0, &repo, false, None, Some(bug.clone()), worked);
    let text = reason(&out);
    assert_eq!(out.trim().lines().count(), 1, "one block");
    assert!(
        text.contains("failing-test --") && text.contains("valk wrap"),
        "{text}"
    );
    assert_eq!(sent["valk_continued"]["template"], "steps");
    assert_eq!(sent["valk_turn"]["nudged"], true);

    let (out, sent) = stop_served(&dir.0, &repo, false, None, Some(bug), worked);
    assert!(!reason(&out).contains("todo step"), "asked once: {out}");
    assert_eq!(sent["valk_continued"]["template"], "wrap");
}
