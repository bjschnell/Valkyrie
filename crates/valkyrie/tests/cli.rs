//! The real binary: `valk hook` contract (ADR-0005), `valk setup codex` and `valk setup copilot`.
#![cfg(unix)]

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_valk");

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("valkyrie-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Removes a test's directory. A session's process can outlive the daemon by a
/// moment and write into it while it's being removed (`DirectoryNotEmpty`, #131),
/// so this tries again for a while. If it still fails, it names what was left.
fn remove_test_dir(dir: &Path) {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) if Instant::now() >= deadline => {
                let left: Vec<_> = walk(dir)
                    .into_iter()
                    .map(|p| p.display().to_string())
                    .collect();
                panic!("can't remove {}: {e}; left: {left:?}", dir.display());
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path));
        }
        out.push(path);
    }
    out
}

/// A daemon a test started itself, killed when the test ends however it ends: an
/// assert failing before the test's own `kill` used to leave it running for good.
struct KillOnDrop(std::process::Child);

impl std::ops::Deref for KillOnDrop {
    type Target = std::process::Child;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for KillOnDrop {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        // Already gone when the test killed it itself.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Every test starts `valk` with [`common::outside_session`]: one that doesn't
/// writes to the user's real store when an agent runs it, and passes on CI, which
/// has no session around it (backlog #557).
#[test]
fn tests_start_valk_outside_the_session_they_run_in() {
    let raw = ["BIN", "\"setsid\""].map(|program| format!("Command::new({program})"));
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    for entry in std::fs::read_dir(tests).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        for (n, line) in text.lines().enumerate() {
            assert!(
                !raw.iter().any(|r| line.contains(r)),
                "{}:{}: use common::outside_session",
                path.display(),
                n + 1
            );
        }
    }
}

/// Backlog #561: the shells tests type into saved what was typed to the user's real
/// `~/.bash_history`. This one isn't interactive, so it saves nothing even when it fails.
#[test]
fn sessions_get_a_home_that_is_not_the_users() {
    let dir = temp("home");
    let socket = dir.join("run/o.sock");
    let _daemon = start_daemon(valk(&socket, &dir), &socket);
    let said = dir.join("said");
    let script = format!(
        "echo \"$HOME|$HISTFILE\" > '{0}.new'; mv '{0}.new' '{0}'",
        said.display()
    );
    let out = valk(&socket, &dir)
        .args(["new", "--cwd"])
        .arg(&dir)
        .args(["--", "sh", "-c", &script])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !said.exists() {
        assert!(Instant::now() < deadline, "the session never ran");
        std::thread::sleep(Duration::from_millis(20));
    }
    let said = std::fs::read_to_string(&said).unwrap();
    assert_eq!(said.trim(), format!("{}|", common::no_home().display()));
    remove_test_dir(&dir);
}

fn valk(socket: &Path, state: &Path) -> Command {
    let mut cmd = common::outside_session(BIN);
    cmd.env("VALK_SOCKET", socket)
        .env("XDG_STATE_HOME", state)
        .env("XDG_CONFIG_HOME", state.join("config"));
    cmd
}

/// Starts `cmd` as a foreground `valk daemon`, killed when the test ends, once its
/// socket is bound. A client run before then starts a detached daemon of its own on
/// that socket, which sometimes won the bind and outlived the test (backlog #231).
fn start_daemon(mut cmd: Command, socket: &Path) -> KillOnDrop {
    let daemon = KillOnDrop(cmd.arg("daemon").stderr(Stdio::null()).spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !socket.exists() {
        assert!(Instant::now() < deadline, "daemon never bound");
        std::thread::sleep(Duration::from_millis(20));
    }
    daemon
}

fn hook(mut cmd: Command, stdin: &[u8]) -> Output {
    let mut child = cmd
        .args(["hook", "claude"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A hook may exit without reading its input; the exit status and output are
    // what's tested, so a write it outlived (EPIPE) is no failure.
    match child.stdin.take().unwrap().write_all(stdin) {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
        written => written.unwrap(),
    }
    child.wait_with_output().unwrap()
}

fn assert_silent_success(out: &Output) {
    assert!(out.status.success(), "{out:?}");
    assert!(out.stdout.is_empty(), "hook printed to stdout: {out:?}");
    assert!(out.stderr.is_empty(), "hook printed to stderr: {out:?}");
}

/// The agent writes the whole payload before it waits, so the hook reads all of
/// its stdin on every path, even ones that do nothing: a payload larger than the
/// pipe buffer would otherwise hit EPIPE in the agent.
#[test]
fn hook_reads_its_whole_input_even_when_it_does_nothing_with_it() {
    let dir = temp("drain");
    let socket = dir.join("run/none.sock");
    let big = vec![b' '; 1 << 20];
    let outside = valk(&socket, &dir);
    // Arguments that don't parse (empty --socket from the environment).
    let mut bad_args = valk(&socket, &dir);
    bad_args.env("VALK_SOCKET", "").env("VALK_SESSION", "1");
    let mut bad_session = valk(&socket, &dir);
    bad_session.env("VALK_SESSION", "not a number");
    for (case, mut cmd) in [
        ("outside a session", outside),
        ("bad arguments", bad_args),
        ("bad VALK_SESSION", bad_session),
    ] {
        let mut child = cmd
            .args(["hook", "claude"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let written = child.stdin.take().unwrap().write_all(&big);
        let out = child.wait_with_output().unwrap();
        assert!(
            written.is_ok(),
            "{case}: hook left its input unread: {written:?}"
        );
        assert_silent_success(&out);
    }
    remove_test_dir(&dir);
}

#[test]
fn hook_is_silent_and_succeeds_outside_valkyrie_and_without_a_daemon() {
    let dir = temp("silent");
    let socket = dir.join("run/none.sock");
    // Not in a session: a no-op whatever the input.
    assert_silent_success(&hook(valk(&socket, &dir), b"not json"));
    // In a session but the daemon is gone, or the input is garbage: still silent, 0.
    let mut cmd = valk(&socket, &dir);
    cmd.env("VALK_SESSION", "1");
    assert_silent_success(&hook(cmd, br#"{"hook_event_name":"Stop"}"#));
    let mut cmd = valk(&socket, &dir);
    cmd.env("VALK_SESSION", "1");
    assert_silent_success(&hook(cmd, b"\xff garbage"));
    // Arguments that don't parse (empty --socket from the environment): still silent.
    let mut cmd = valk(&socket, &dir);
    cmd.env("VALK_SOCKET", "").env("VALK_SESSION", "1");
    assert_silent_success(&hook(cmd, b"{}"));
    // That path exits without reading stdin, so a payload larger than the pipe
    // buffer always outlives it: the write then fails with EPIPE every time.
    let mut cmd = valk(&socket, &dir);
    cmd.env("VALK_SOCKET", "").env("VALK_SESSION", "1");
    assert_silent_success(&hook(cmd, &vec![b' '; 1 << 20]));
    remove_test_dir(&dir);
}

fn statusline(mut cmd: Command, then: &str, stdin: &[u8]) -> Output {
    let mut child = cmd
        .args(["statusline", "--then", then])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    child.wait_with_output().unwrap()
}

/// The user's own status line draws as it would without Valkyrie: the same input,
/// its output and its exit, daemon or none, arguments that parse or not.
#[test]
fn statusline_runs_the_users_own_and_tells_the_daemon_the_quota() {
    let dir = temp("statusline");
    let none = dir.join("run/none.sock");
    let payload = br#"{"model":{"id":"x"},"rate_limits":{"five_hour":{"used_percentage":81,"resets_at":4102444800},"seven_day":{"used_percentage":12,"resets_at":4102444800}}}"#;
    let theirs = "printf 'hud:'; cat; exit 3";
    let out = statusline(valk(&none, &dir), theirs, payload);
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert_eq!(out.stdout, [&b"hud:"[..], payload].concat());
    let mut cmd = valk(&none, &dir);
    cmd.env("VALK_SOCKET", "");
    let out = statusline(cmd, theirs, b"{}");
    assert_eq!(out.stdout, b"hud:{}", "{out:?}");

    let socket = dir.join("run/s.sock");
    let _daemon = start_daemon(valk(&socket, &dir), &socket);
    let out = statusline(valk(&socket, &dir), "cat", payload);
    assert_eq!(out.stdout, payload, "{out:?}");
    // The daemon keeps what it heard, for after a restart.
    let kept = dir.join("valkyrie/quota.json");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !kept.exists() {
        assert!(Instant::now() < deadline, "quota never kept");
        std::thread::sleep(Duration::from_millis(20));
    }
    let quota: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&kept).unwrap()).unwrap();
    assert_eq!(
        quota["limits"],
        serde_json::json!([
            {"name": "five_hour", "used": 81, "resets_at": 4102444800u64},
            {"name": "seven_day", "used": 12, "resets_at": 4102444800u64},
        ])
    );
    drop(_daemon);
    remove_test_dir(&dir);
}

/// A pi session on a Claude plan tells the daemon the plan's windows from its
/// model responses' headers (backlog #446), as the status line does: the same
/// reading, kept the same way. Headers without them tell it nothing.
#[test]
fn pi_s_hook_tells_the_daemon_a_claude_plan_s_quota() {
    let dir = temp("pi-quota");
    let socket = dir.join("run/s.sock");
    let _daemon = start_daemon(valk(&socket, &dir), &socket);
    let pi = |payload: &[u8]| {
        let mut cmd = valk(&socket, &dir);
        cmd.env("VALK_SESSION", "1");
        let mut child = cmd
            .args(["hook", "pi"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(payload).unwrap();
        child.wait_with_output().unwrap()
    };
    let kept = dir.join("valkyrie/quota.json");
    assert_silent_success(&pi(
        br#"{"hook_event_name":"Quota","headers":{"x-ratelimit-remaining-requests":"9"}}"#,
    ));
    assert_silent_success(&pi(br#"{"hook_event_name":"Quota","headers":{
        "anthropic-ratelimit-unified-5h-utilization":"0.52","anthropic-ratelimit-unified-5h-reset":"4102444800",
        "anthropic-ratelimit-unified-7d-utilization":"0.65","anthropic-ratelimit-unified-7d-reset":"4102444800"}}"#));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !kept.exists() {
        assert!(Instant::now() < deadline, "quota never kept");
        std::thread::sleep(Duration::from_millis(20));
    }
    let quota: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&kept).unwrap()).unwrap();
    assert_eq!(
        quota["limits"],
        serde_json::json!([
            {"name": "five_hour", "used": 52, "resets_at": 4102444800u64},
            {"name": "seven_day", "used": 65, "resets_at": 4102444800u64},
        ])
    );
    drop(_daemon);
    remove_test_dir(&dir);
}

#[test]
fn hook_reaches_the_daemon_quickly() {
    let dir = temp("e2e");
    let socket = dir.join("run/o.sock");
    let mut daemon = start_daemon(valk(&socket, &dir), &socket);
    let new = (0..100)
        .find_map(|_| {
            let out = valk(&socket, &dir)
                .args(["new", "--", "sleep", "30"])
                .output()
                .unwrap();
            if out.status.success() {
                return Some(out);
            }
            std::thread::sleep(Duration::from_millis(20));
            None
        })
        .expect("daemon did not start");
    let id = String::from_utf8(new.stdout).unwrap().trim().to_string();

    let payload = br#"{"hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"cargo test"}}"#;
    let mut times = Vec::new();
    for _ in 0..30 {
        let mut cmd = valk(&socket, &dir);
        cmd.env("VALK_SESSION", &id);
        let start = Instant::now();
        let out = hook(cmd, payload);
        times.push(start.elapsed());
        assert_silent_success(&out);
    }
    times.sort();
    let median = times[times.len() / 2];
    eprintln!(
        "hook round trip: median {median:?}, max {:?}",
        times[times.len() - 1]
    );
    assert!(median < Duration::from_millis(50), "median {median:?}");

    let ls = valk(&socket, &dir).arg("ls").output().unwrap();
    let ls = String::from_utf8(ls.stdout).unwrap();
    assert!(ls.contains("needs input"), "{ls}");
    assert!(ls.contains("Permission: Bash cargo test"), "{ls}");

    let _ = valk(&socket, &dir).args(["kill", &id]).output();
    daemon.kill().unwrap();
    daemon.wait().unwrap();

    // The recording replays to the same states it recorded.
    let log = std::fs::read_dir(dir.join("valkyrie/sessions"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.to_string_lossy().ends_with(".events.jsonl"))
        .unwrap();
    let out = common::outside_session(BIN)
        .arg("replay")
        .arg(&log)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let report = String::from_utf8(out.stdout).unwrap();
    assert!(report.contains("needs input"), "{report}");
    assert!(report.contains("0 mismatches"), "{report}");
    remove_test_dir(&dir);
}

/// ADR-0023: `valk web` is the front door, never a server run by hand; the
/// address is the web server page's to set.
#[test]
fn valk_web_runs_no_server_by_hand() {
    let dir = temp("web-hand");
    let out = valk(&dir.join("none.sock"), &dir)
        .args(["web", "--listen", "127.0.0.1:9001"])
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("no longer runs a server by hand"), "{err}");
    // Nothing to remove, and nothing asked of a daemon to say so.
    let out = valk(&dir.join("none.sock"), &dir)
        .args(["setup", "web", "--remove", "--dry-run"])
        .env("HOME", &dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("isn't installed"),
        "{out:?}"
    );
    remove_test_dir(&dir);
}

/// A `--dev --web ADDR` daemon keeps a server of its own there, as a verify run
/// needs, whatever the settings say; `valk web up` waits for it.
#[test]
fn a_dev_daemon_keeps_its_own_web_server() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    let d = Daemon::start_with("web-dev", &["--dev", "--web", &addr]);
    // Off here: a pinned server doesn't read it.
    std::fs::create_dir_all(d.dir.join("config/valkyrie")).unwrap();
    std::fs::write(
        d.dir.join("config/valkyrie/settings.toml"),
        "web_server = off\n",
    )
    .unwrap();
    let up = valk(&d.socket, &d.dir)
        .args(["web", "up"])
        .output()
        .unwrap();
    assert!(
        up.status.success(),
        "{up:?}\nweb: {}",
        std::fs::read_to_string(d.dir.join("valkyrie/web/server.log")).unwrap_or_default()
    );
    assert_eq!(String::from_utf8_lossy(&up.stdout).trim(), addr);
    assert!(std::net::TcpStream::connect(&addr).is_ok());
}

#[test]
fn setup_copilot_writes_its_own_file_and_remove_deletes_it() {
    let dir = temp("copilot");
    let hooks = dir.join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    // Another file in the folder is never touched.
    std::fs::write(hooks.join("mine.json"), r#"{"version":1,"hooks":{}}"#).unwrap();
    let setup = |exe: &str, extra: &[&str]| {
        let out = common::outside_session(BIN)
            .env("COPILOT_HOME", &dir)
            .args(["setup", "copilot", "--exe", exe])
            .args(extra)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let file = hooks.join("valkyrie.json");
    let dry = setup("/opt/valk", &["--dry-run"]);
    assert!(
        dry.contains(r#""bash": "'/opt/valk' hook copilot 2>/dev/null || true""#),
        "{dry}"
    );
    assert!(!file.exists());

    assert!(setup("/opt/valk", &[]).contains("installed"));
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(doc["version"], 1);
    assert_eq!(
        doc["hooks"]["Stop"][0]["bash"],
        "'/opt/valk' hook copilot 2>/dev/null || true"
    );
    assert_eq!(
        doc["hooks"]["SessionStart"][1]["bash"],
        "'/opt/valk' context-hook copilot 2>/dev/null || true"
    );
    assert!(setup("/opt/valk", &[]).contains("already up to date"));
    // A moved valk rewrites it.
    setup("/new/valk", &[]);
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("'/new/valk' hook copilot")
    );

    setup("/new/valk", &["--remove"]);
    assert!(!file.exists());
    assert!(setup("/new/valk", &["--remove"]).contains("nothing to remove"));
    assert!(hooks.join("mine.json").exists());
    remove_test_dir(&dir);
}

#[test]
fn setup_codex_installs_backs_up_and_removes() {
    let dir = temp("codex");
    let hooks = dir.join("hooks.json");
    std::fs::write(
        &hooks,
        r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"notify-send done"}]}]}}"#,
    )
    .unwrap();
    let setup = |extra: &[&str]| {
        let out = common::outside_session(BIN)
            .env("CODEX_HOME", &dir)
            .args(["setup", "codex", "--exe", "/opt/valk"])
            .args(extra)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };

    let dry = setup(&["--dry-run"]);
    assert!(
        dry.contains("'/opt/valk' hook codex 2>/dev/null || true"),
        "{dry}"
    );
    assert!(!std::fs::read_to_string(&hooks).unwrap().contains("valk"));

    assert!(setup(&[]).contains("/hooks"));
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&hooks).unwrap()).unwrap();
    assert_eq!(doc["hooks"]["Stop"].as_array().unwrap().len(), 2);
    assert_eq!(
        doc["hooks"]["Interrupt"][0]["hooks"][0]["command"],
        "'/opt/valk' hook codex 2>/dev/null || true"
    );
    assert!(setup(&[]).contains("already up to date"));
    let backups = std::fs::read_dir(&dir)
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".bak-")
        })
        .count();
    assert_eq!(backups, 1);

    setup(&["--remove"]);
    // Removing from a hooks.json that doesn't exist creates nothing.
    let empty = dir.join("empty");
    let out = common::outside_session(BIN)
        .env("CODEX_HOME", &empty)
        .args(["setup", "codex", "--remove"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(!empty.join("hooks.json").exists());
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&hooks).unwrap()).unwrap();
    assert_eq!(
        doc,
        serde_json::json!({"hooks":{"Stop":[{"hooks":[{"type":"command","command":"notify-send done"}]}]}})
    );
    remove_test_dir(&dir);
}

/// A `claude` typed in a Valkyrie shell gets no `--settings`, so the context hook
/// also lives in Claude Code's own settings, put there and taken out by `valk`.
#[test]
fn setup_claude_installs_once_keeps_the_rest_and_removes() {
    let dir = temp("claude-settings");
    let settings = dir.join("settings.json");
    let theirs = r#"{"model":"opus","hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"theirs"}]}]}}"#;
    std::fs::write(&settings, theirs).unwrap();
    let setup = |exe: &str, extra: &[&str]| {
        let out = common::outside_session(BIN)
            .env("CLAUDE_CONFIG_DIR", &dir)
            .args(["setup", "claude", "--exe", exe])
            .args(extra)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let read = || -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap()
    };
    let ours = |exe: &str| format!("'{exe}' context-hook claude --ambient 2>/dev/null || true");
    let observer = |exe: &str| format!("'{exe}' hook claude --ambient 2>/dev/null || true");

    assert!(setup("/opt/valk", &["--dry-run"]).contains(&ours("/opt/valk")));
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), theirs);

    setup("/opt/valk", &[]);
    let doc = read();
    assert_eq!(doc["model"], "opus");
    let starts = doc["hooks"]["SessionStart"].as_array().unwrap();
    assert_eq!(starts.len(), 2, "{doc}");
    assert_eq!(starts[1]["hooks"][0]["command"], observer("/opt/valk"));
    assert_eq!(starts[1]["hooks"][1]["command"], ours("/opt/valk"));
    assert_eq!(
        doc["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
        observer("/opt/valk")
    );
    assert_eq!(
        doc["hooks"]["UserPromptSubmit"][0]["hooks"][1]["command"],
        ours("/opt/valk")
    );
    assert!(setup("/opt/valk", &[]).contains("already up to date"));

    // A binary that moved replaces the hook; it is not added beside it.
    setup("/elsewhere/valk", &[]);
    let doc = read();
    assert_eq!(doc["hooks"]["SessionStart"].as_array().unwrap().len(), 2);
    assert!(!doc.to_string().contains("/opt/valk"));

    // The file as it was before the first change is kept, once.
    let backup = dir.join("settings.json.valkyrie-bak");
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), theirs);

    setup("/elsewhere/valk", &["--remove"]);
    assert_eq!(
        read(),
        serde_json::from_str::<serde_json::Value>(theirs).unwrap()
    );

    // Taking it out where there is no settings file creates none.
    let empty = dir.join("empty");
    let out = common::outside_session(BIN)
        .env("CLAUDE_CONFIG_DIR", &empty)
        .args(["setup", "claude", "--remove"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(!empty.join("settings.json").exists());
    remove_test_dir(&dir);
}

/// The Context setting switches the hook off wherever it runs, and the copy in
/// Claude Code's own settings steps aside where the session carries one already.
#[test]
fn context_hook_follows_the_setting_and_the_sessions_own_hooks() {
    let dir = temp("context-switch");
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(dir.join("config/valkyrie")).unwrap();
    let run = |args: &[&str], envs: &[(&str, &str)]| {
        let mut cmd = valk(&dir.join("run/none.sock"), &dir);
        cmd.env("VALK_CONTEXT", dir.join("context"))
            .env("VALK_SESSION", "1");
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd
            .arg("context-hook")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let payload = format!(
            r#"{{"hook_event_name":"SessionStart","cwd":"{}"}}"#,
            repo.display()
        );
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let speaks = |out: &Output| {
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        !out.stdout.is_empty()
    };
    assert!(speaks(&run(&["claude"], &[])), "on by default");
    assert!(speaks(&run(&["claude", "--ambient"], &[])));
    // Where the session was launched with the hook, the ambient copy is quiet.
    let hooked = [("VALK_SESSION_HOOKS", "1")];
    assert!(speaks(&run(&["claude"], &hooked)));
    assert!(!speaks(&run(&["claude", "--ambient"], &hooked)));

    std::fs::write(dir.join("config/valkyrie/settings.toml"), "context = off\n").unwrap();
    assert!(!speaks(&run(&["claude"], &[])));
    assert!(!speaks(&run(&["claude", "--ambient"], &[])));
    // The environment wins over the file, as for every setting.
    assert!(speaks(&run(&["claude"], &[("VALK_PROJECT_CONTEXT", "on")])));
    remove_test_dir(&dir);
}

/// The daemon keeps the hook in Claude Code's settings while Context is on, and
/// marks the sessions it launched an agent in with its hooks itself.
#[test]
fn daemon_installs_the_hook_and_marks_the_agents_it_hooked() {
    let dir = temp("daemon-claude");
    let socket = dir.join("run/o.sock");
    let (claude_dir, bin) = (dir.join("claude"), dir.join("bin"));
    std::fs::create_dir_all(&claude_dir).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    // Stands in for claude: records what its environment says, then exits.
    let stub = bin.join("claude");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\nprintf '%s' \"${{VALK_SESSION_HOOKS:-unset}}\" > {}/env-claude\n",
            dir.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let mut cmd = valk(&socket, &dir);
    cmd.env("CLAUDE_CONFIG_DIR", &claude_dir);
    let mut daemon = start_daemon(cmd, &socket);
    let spawn = |command: &[&str]| {
        (0..100)
            .find_map(|_| {
                let out = valk(&socket, &dir)
                    .args(["new", "--"])
                    .args(command)
                    .output()
                    .unwrap();
                if out.status.success() {
                    return Some(out);
                }
                std::thread::sleep(Duration::from_millis(20));
                None
            })
            .expect("daemon did not start")
    };
    spawn(&[stub.to_str().unwrap()]);
    let shell = format!(
        "printf '%s' \"${{VALK_SESSION_HOOKS:-unset}}\" > {}/env-sh",
        dir.display()
    );
    spawn(&["sh", "-c", &shell]);
    let read = |name: &str| {
        let file = dir.join(name);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            if let Ok(text) = std::fs::read_to_string(&file)
                && !text.is_empty()
            {
                return text;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("{name} never written");
    };
    assert_eq!(read("env-claude"), "1", "an agent launched with its hooks");
    assert_eq!(
        read("env-sh"),
        "unset",
        "a shell has none to be quiet about"
    );
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(claude_dir.join("settings.json")).unwrap())
            .unwrap();
    assert!(
        doc["hooks"]["SessionStart"][0]["hooks"][1]["command"]
            .as_str()
            .unwrap()
            .ends_with("context-hook claude --ambient 2>/dev/null || true"),
        "{doc}"
    );
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    remove_test_dir(&dir);
}

/// The observer hook in Claude Code's own settings reports a typed `claude` to the
/// daemon, and stays quiet where the session carries the hook itself.
#[test]
fn ambient_observer_reports_a_typed_claude_once() {
    let dir = temp("ambient-observer");
    let socket = dir.join("run/o.sock");
    let mut daemon = start_daemon(valk(&socket, &dir), &socket);
    let new = (0..100)
        .find_map(|_| {
            let out = valk(&socket, &dir)
                .args(["new", "--", "sleep", "30"])
                .output()
                .unwrap();
            if out.status.success() {
                return Some(out);
            }
            std::thread::sleep(Duration::from_millis(20));
            None
        })
        .expect("daemon did not start");
    let id = String::from_utf8(new.stdout).unwrap().trim().to_string();
    let send = |hooked: bool| {
        let mut cmd = valk(&socket, &dir);
        cmd.env("VALK_SESSION", &id);
        if hooked {
            cmd.env("VALK_SESSION_HOOKS", "1");
        }
        let payload = br#"{"hook_event_name":"PreToolUse","tool_name":"Bash"}"#;
        let mut child = cmd
            .args(["hook", "claude", "--ambient"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(payload).unwrap();
        assert_silent_success(&child.wait_with_output().unwrap());
    };
    let reported = || {
        let sessions = dir.join("valkyrie/sessions");
        std::fs::read_dir(sessions)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .ends_with(&format!("-{id}.events.jsonl"))
            })
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .map(|log| log.matches(r#""k":"hook""#).count())
            .sum::<usize>()
    };
    send(true);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        reported(),
        0,
        "a session with its own hooks hears none twice"
    );
    send(false);
    let start = Instant::now();
    while reported() == 0 && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(reported(), 1);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    remove_test_dir(&dir);
}

/// The M1 accuracy gate (DESIGN §14.6) on recorded real sessions with hand labels.
/// Recorded by an earlier build, so drift from the recording is expected; the labels
/// are the ground truth.
#[test]
fn recorded_sessions_meet_the_accuracy_gate() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut checked = 0;
    for entry in std::fs::read_dir(&fixtures).unwrap() {
        let path = entry.unwrap().path();
        let name = path.to_string_lossy().into_owned();
        let Some(stem) = name.strip_suffix(".events.jsonl") else {
            continue;
        };
        let out = common::outside_session(BIN)
            .arg("replay")
            .arg(&path)
            .arg("--labels")
            .arg(format!("{stem}.labels.jsonl"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let report = String::from_utf8(out.stdout).unwrap();
        let accuracy: f64 = report
            .lines()
            .find_map(|l| l.strip_prefix("accuracy vs labels: "))
            .and_then(|l| l.strip_suffix('%'))
            .unwrap()
            .parse()
            .unwrap();
        assert!(accuracy >= 95.0, "{stem}: {accuracy}%\n{report}");
        checked += 1;
    }
    assert!(checked > 0);
}

/// SSH-resume contract: an auto-started daemon leads its own session (a dropped
/// connection can't hang it up) and its default socket lives under the state dir,
/// named for this host, not under `$XDG_RUNTIME_DIR` (deleted at logout, often unset
/// over SSH).
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "reads /proc")]
fn auto_started_daemon_is_detached_and_found_without_a_runtime_dir() {
    /// Kills the daemon's whole session even when an assertion fails first.
    struct Reap(Option<u32>, PathBuf);
    impl Drop for Reap {
        fn drop(&mut self) {
            if let Some(pid) = self.0 {
                let _ = Command::new("kill")
                    .args(["-KILL", "--", &format!("-{pid}")])
                    .status();
                for _ in 0..100 {
                    if !Path::new(&format!("/proc/{pid}")).exists() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }
    let dir = temp("detach");
    let mut reap = Reap(None, dir.clone());
    let run = |args: &[&str]| {
        let out = common::outside_session(BIN)
            .args(args)
            .env_remove("XDG_RUNTIME_DIR")
            .env("XDG_STATE_HOME", &dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    run(&["new", "--name", "keep", "--", "sleep", "30"]);
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap();
    let socket = dir.join(format!("valkyrie/run/{}.sock", host.trim()));
    let daemon = std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .find(|pid| {
            std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| {
                let c = String::from_utf8_lossy(&c);
                c.contains(dir.to_str().unwrap()) && c.contains("daemon")
            })
        })
        .expect("daemon process");
    reap.0 = Some(daemon);
    assert!(socket.exists(), "no socket at {}", socket.display());
    // /proc/<pid>/stat: "pid (comm) state ppid pgrp session ..."
    let stat = std::fs::read_to_string(format!("/proc/{daemon}/stat")).unwrap();
    let fields: Vec<&str> = stat
        .rsplit_once(')')
        .unwrap()
        .1
        .split_whitespace()
        .collect();
    assert_eq!(
        fields[3],
        daemon.to_string(),
        "not a session leader: {stat}"
    );
    assert!(run(&["ls"]).contains("keep"));
}

/// Backlog #318: the daemon keeps hold of the web app it started across an
/// upgrade handoff. It still moves it when `web_listen` changes, and reaps it
/// once it stops, instead of leaving a zombie for every upgrade.
#[cfg(unix)]
#[test]
fn the_daemon_keeps_its_web_app_across_an_upgrade() {
    // Short, for macOS's 104-byte socket paths (as in the web app's test below).
    let dir = PathBuf::from(format!("/tmp/vau-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let config = dir.join("config");
    std::fs::create_dir_all(config.join("valkyrie")).unwrap();
    let free = || {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        format!("127.0.0.1:{port}")
    };
    let (addr, addr2) = (free(), free());
    let settings = config.join("valkyrie/settings.toml");
    std::fs::write(&settings, format!("web_listen = \"{addr}\"\n")).unwrap();
    let cmd = || {
        let mut cmd = common::outside_session(BIN);
        cmd.env("XDG_STATE_HOME", &dir)
            .env("XDG_CONFIG_HOME", &config);
        cmd
    };
    let log = dir.join("daemon.log");
    let mut daemon = KillOnDrop(
        cmd()
            .arg("daemon")
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap(),
    );
    let up = |a: &str| std::net::TcpStream::connect(a).is_ok();
    let said = || {
        let read = |p: PathBuf| std::fs::read_to_string(p).unwrap_or_default();
        format!(
            "daemon: {}\nweb: {}",
            read(log.clone()),
            read(dir.join("valkyrie/web/server.log"))
        )
    };
    let within = |secs: u64, what: &str, done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while !done() {
            assert!(
                Instant::now() < deadline,
                "{what} within {secs}s\n{}",
                said()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    // The daemon's children that have exited and not been reaped.
    let pid = daemon.id();
    let zombies = || {
        let out = Command::new("ps")
            .args(["-A", "-o", "ppid=,stat="])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| {
                let mut f = l.split_whitespace();
                f.next() == Some(&pid.to_string()) && f.next().is_some_and(|s| s.starts_with('Z'))
            })
            .count()
    };

    within(30, "the web app is up", &|| up(&addr));
    let out = cmd().args(["upgrade", "--exe", BIN]).output().unwrap();
    assert!(out.status.success(), "{out:?}\n{}", said());
    // A few of the daemon's looks: still the one server, where it was.
    std::thread::sleep(Duration::from_secs(7));
    assert!(up(&addr), "the web app went with the upgrade\n{}", said());

    std::fs::write(&settings, format!("web_listen = \"{addr2}\"\n")).unwrap();
    within(
        15,
        "the upgraded daemon moves the web app it started",
        &|| up(&addr2) && !up(&addr),
    );

    std::fs::write(
        &settings,
        format!("web_listen = \"{addr2}\"\nweb_server = off\n"),
    )
    .unwrap();
    within(15, "the web app stops once turned off", &|| !up(&addr2));
    within(10, "the daemon reaps the web app it started", &|| {
        zombies() == 0
    });

    daemon.kill().unwrap();
    daemon.wait().unwrap();
    remove_test_dir(&dir);
}

/// Backlog #653: `--web ADDR` stays the daemon's web address over an upgrade,
/// whatever `web_listen` says: on this machine's socket, where a daemon without it
/// follows the settings, and on one of its own, where it would keep no server.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "upgrade hands off on unix")]
fn a_web_address_given_to_the_daemon_outlives_an_upgrade() {
    let free = || {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().to_string()
    };
    let mut worlds = Vec::new();
    for name in ["web-machine", "web-own"] {
        let dir = temp(name);
        let (addr, settings) = (free(), free());
        // Never the default, which the user's own server may be on.
        std::fs::create_dir_all(dir.join("config/valkyrie")).unwrap();
        std::fs::write(
            dir.join("config/valkyrie/settings.toml"),
            format!("web_listen = \"{settings}\"\n"),
        )
        .unwrap();
        let own = dir.join("run/o.sock");
        let cmd = {
            let (dir, own) = (dir.clone(), (name == "web-own").then_some(own));
            move || {
                let mut cmd = valk(own.as_deref().unwrap_or(Path::new("")), &dir);
                if own.is_none() {
                    cmd.env_remove("VALK_SOCKET");
                }
                cmd
            }
        };
        let log = std::fs::File::create(dir.join("daemon.log")).unwrap();
        let daemon = cmd()
            .args(["daemon", "--web", &addr])
            .stderr(log)
            .spawn()
            .unwrap();
        worlds.push((name, dir, addr, settings, cmd, KillOnDrop(daemon)));
    }
    let up = |a: &str| std::net::TcpStream::connect(a).is_ok();
    for (name, dir, addr, _, cmd, _) in &worlds {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !up(addr) {
            assert!(Instant::now() < deadline, "{name}: no web server");
            std::thread::sleep(Duration::from_millis(100));
        }
        let out = cmd().args(["upgrade", "--exe", BIN]).output().unwrap();
        let log = std::fs::read_to_string(dir.join("daemon.log")).unwrap();
        assert!(out.status.success(), "{name}: {out:?}\n{log}");
    }
    // A few of the daemon's looks: still the one server, where it was told.
    std::thread::sleep(Duration::from_secs(7));
    let mut moved = Vec::new();
    for (name, dir, addr, settings, cmd, _) in &worlds {
        let out = cmd().args(["web", "up"]).output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        if said.trim() != addr || !up(addr) || up(settings) {
            let log = std::fs::read_to_string(dir.join("daemon.log")).unwrap();
            moved.push(format!("{name}, on {addr}: {out:?}\n{log}"));
        }
    }
    assert!(moved.is_empty(), "{}", moved.join("\n"));
    for (_, dir, _, _, _, daemon) in worlds {
        drop(daemon);
        remove_test_dir(&dir);
    }
}

/// Backlog #715: a `--dev` daemon keeps no web server of the settings', and an
/// upgrade doesn't make it start one, on this machine's socket either.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "upgrade hands off on unix")]
fn a_dev_daemon_starts_no_web_server_after_an_upgrade() {
    let dir = temp("dev-no-web");
    // Never the default, which the user's own server may be on.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let settings = listener.local_addr().unwrap().to_string();
    drop(listener);
    std::fs::create_dir_all(dir.join("config/valkyrie")).unwrap();
    std::fs::write(
        dir.join("config/valkyrie/settings.toml"),
        format!("web_listen = \"{settings}\"\n"),
    )
    .unwrap();
    let cmd = || {
        let mut cmd = valk(Path::new(""), &dir);
        cmd.env_remove("VALK_SOCKET");
        cmd
    };
    let log = std::fs::File::create(dir.join("daemon.log")).unwrap();
    let daemon = cmd().args(["daemon", "--dev"]).stderr(log).spawn().unwrap();
    let daemon = KillOnDrop(daemon);
    let said = || std::fs::read_to_string(dir.join("daemon.log")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !said().contains("listening on") {
        assert!(Instant::now() < deadline, "no daemon: {}", said());
        std::thread::sleep(Duration::from_millis(20));
    }
    let out = cmd().args(["upgrade", "--exe", BIN]).output().unwrap();
    assert!(out.status.success(), "{out:?}\n{}", said());
    // Past the look at which it would start one.
    std::thread::sleep(Duration::from_secs(5));
    let out = cmd().args(["web", "up"]).output().unwrap();
    let why = String::from_utf8_lossy(&out.stderr);
    assert!(why.contains("keeps no web server"), "{out:?}\n{}", said());
    assert!(std::net::TcpStream::connect(&settings).is_err());
    drop(daemon);
    remove_test_dir(&dir);
}

/// ADR-0006: `valk upgrade` re-execs the daemon and every session carries on:
/// same process, same screen, input and exit still work. A binary that doesn't speak
/// the handoff format is refused before anything is frozen.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "reads /proc")]
fn upgrade_keeps_sessions_and_refuses_a_foreign_binary() {
    let dir = temp("upgrade");
    let socket = dir.join("run/o.sock");
    let run = |args: &[&str]| {
        let out = valk(&socket, &dir).args(args).output().unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr),
        )
    };
    let ok = |args: &[&str]| {
        let (success, text) = run(args);
        assert!(success, "{args:?}: {text}");
        text
    };
    // The daemon in the foreground, so the test owns and reaps it.
    let mut daemon = start_daemon(valk(&socket, &dir), &socket);
    let wait_dump = |want: &str| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let text = ok(&["dump", "1"]);
            if text.contains(want) {
                return text;
            }
            assert!(Instant::now() < deadline, "no {want:?} in:\n{text}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let script = r#"n=0; while read -r line; do n=$((n+1)); echo "got#$n: $line"; done; exit 7"#;
    ok(&["new", "--", "bash", "--norc", "-c", script]);
    ok(&["send", "1", r"one\r"]);
    wait_dump("got#1: one");

    let (refused, text) = run(&["upgrade", "--exe", "/bin/true"]);
    assert!(!refused && text.contains("handoff format"), "{text}");
    ok(&["send", "1", r"two\r"]);
    wait_dump("got#2: two");

    let text = ok(&["upgrade", "--exe", BIN]);
    assert!(
        text.contains("generation 1") && text.contains("1/1 sessions kept"),
        "{text}"
    );
    assert!(
        daemon.try_wait().unwrap().is_none(),
        "the daemon process itself must live on"
    );
    let screen = wait_dump("got#2: two");
    assert!(
        screen.contains("got#1: one"),
        "screen not rebuilt:\n{screen}"
    );
    // The counter continuing proves it is the same bash process, not a restart.
    ok(&["send", "1", r"three\r"]);
    wait_dump("got#3: three");
    ok(&["send", "1", r"\x04"]);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ok(&["ls"]).contains("exited 7") {
        assert!(Instant::now() < deadline, "exit not seen after the handoff");
        std::thread::sleep(Duration::from_millis(20));
    }
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A foreground daemon on its own socket, killed with the test however it ends.
struct Daemon {
    child: std::process::Child,
    socket: PathBuf,
    dir: PathBuf,
}

impl Daemon {
    fn start(name: &str) -> Daemon {
        Daemon::start_with(name, &[])
    }

    fn start_with(name: &str, args: &[&str]) -> Daemon {
        let dir = temp(name);
        let socket = dir.join("run/o.sock");
        let child = valk(&socket, &dir)
            .arg("daemon")
            .args(args)
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !socket.exists() {
            assert!(Instant::now() < deadline, "daemon did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        Daemon { child, socket, dir }
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = valk(&self.socket, &self.dir).args(args).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success(),
            "{args:?}: {text}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        text
    }

    fn wait_for(&self, args: &[&str], want: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let text = self.ok(args);
            if text.contains(want) {
                return text;
            }
            assert!(
                Instant::now() < deadline,
                "no {want:?} in {args:?}:\n{text}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Whether the daemon says it is a development one (`Hello::dev`).
    fn dev(&self) -> bool {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (client, _) = valkyrie_proto::client::Client::connect(&self.socket)
                .await
                .unwrap();
            client.hello_info().await.unwrap().dev
        })
    }

    /// Pids of the daemon's children whose command line contains `marker`.
    fn children(&self, marker: &str) -> Vec<u32> {
        let ppid = self.child.id().to_string();
        std::fs::read_dir("/proc")
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok())
            .filter(|pid| {
                let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
                let cmd = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
                stat.rsplit_once(')')
                    .and_then(|(_, rest)| rest.split_whitespace().nth(1))
                    == Some(ppid.as_str())
                    && String::from_utf8_lossy(&cmd).contains(marker)
            })
            .collect()
    }

    /// The pid of the daemon's one child whose command line contains `marker`. A
    /// program just started has none to read for a moment, so it's waited for.
    #[track_caller]
    fn child(&self, marker: &str) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let found = self.children(marker);
            if let [pid] = found[..] {
                return pid;
            }
            assert!(
                Instant::now() < deadline,
                "not one child with {marker:?}: {found:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// ADR-0010: only `valk daemon --dev` lets browsers in with the dev token. The
/// mode crosses an upgrade from the image handing off, so a dev daemon stays one and
/// an upgrade can't make a daemon you use into one.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "upgrade hands off on unix")]
fn only_a_dev_daemon_says_so_and_an_upgrade_keeps_its_mode() {
    for (name, args, dev) in [
        ("dev-mode", &["--dev"][..], true),
        ("plain-mode", &[][..], false),
    ] {
        let d = Daemon::start_with(name, args);
        assert_eq!(d.dev(), dev, "{name} before the upgrade");
        let text = d.ok(&["upgrade", "--exe", BIN]);
        assert!(text.contains("generation 1"), "{text}");
        assert_eq!(d.dev(), dev, "{name} after the upgrade");
    }
}

/// Backlog #627: a conflict's flag outlives a daemon upgrade as itself. It stays
/// while the conflict does, and goes once the other session ends, so the flagged
/// one can be prompted again.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "upgrade hands off on unix")]
fn a_flag_raised_before_an_upgrade_is_lowered_after_it() {
    let dir = temp("upgrade-flag");
    let git = |at: &Path, args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(at)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    };
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("foo.rs"), "one\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "one"]);

    let socket = dir.join("run/o.sock");
    let child = valk(&socket, &dir)
        .arg("daemon")
        .env("VALK_OVERLAPS_EVERY_MS", "100")
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let d = Daemon { child, socket, dir };
    let deadline = Instant::now() + Duration::from_secs(10);
    while !d.socket.exists() {
        assert!(Instant::now() < deadline, "daemon did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
    // Two agents between turns, each with its own version of foo.rs.
    let hook_as = |id: &str, event: &str| {
        let mut cmd = valk(&d.socket, &d.dir);
        cmd.env("VALK_SESSION", id);
        let event = serde_json::json!({"hook_event_name": event, "prompt": "go", "cwd": d.dir});
        let out = hook(cmd, event.to_string().as_bytes());
        assert!(out.status.success(), "{out:?}");
    };
    for (id, name) in [("1", "api"), ("2", "web")] {
        let at = d.dir.join(name);
        let path = at.to_str().unwrap();
        git(&repo, &["worktree", "add", "-q", "-b", name, path]);
        std::fs::write(at.join("foo.rs"), format!("{name}\n")).unwrap();
        if id == "1" {
            // Committed long ago, so it owns the conflict.
            let old = "--date=@1000000000 +0000";
            git(&at, &["commit", "-q", "-am", name, old]);
        }
        d.ok(&["new", "--name", name, "--cwd", path, "--", "cat"]);
        hook_as(id, "UserPromptSubmit");
        hook_as(id, "Stop");
    }
    let untangle = || {
        let mut cmd = valk(&d.socket, &d.dir);
        let out = cmd
            .env("VALK_SESSION", "2")
            .args(["untangle", "both need it"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while !untangle().contains("Put to the user") {
        assert!(Instant::now() < deadline, "no conflict: {}", d.ok(&["ls"]));
        std::thread::sleep(Duration::from_millis(50));
    }
    let flag = "can't work around #1 api's lines";
    d.wait_for(&["ls"], flag);

    let text = d.ok(&["upgrade", "--exe", BIN]);
    assert!(text.contains("2/2 sessions kept"), "{text}");
    // A few polls on, the conflict is still there and so is its flag.
    std::thread::sleep(Duration::from_secs(1));
    let listed = d.ok(&["ls"]);
    assert!(listed.contains(flag), "the flag went early:\n{listed}");

    d.ok(&["kill", "1"]);
    let deadline = Instant::now() + Duration::from_secs(10);
    while d.ok(&["ls"]).contains(flag) {
        assert!(
            Instant::now() < deadline,
            "still blocked with nobody to conflict with:\n{}",
            d.ok(&["ls"])
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // Typed in, not refused. `cat` never begins a turn, so there's no reply to wait for.
    let prompt = valk(&d.socket, &d.dir)
        .args(["pane", "prompt", "2", "carry on"])
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _prompt = KillOnDrop(prompt);
    d.wait_for(&["dump", "2"], "carry on");
}

const PR_URL: &str = "https://github.com/o/r/pull/7";

/// GitHub's answer to the search for the user's open pull requests.
fn searched(found: &[serde_json::Value]) -> String {
    serde_json::json!({"data": {"viewer": {"login": "me"}, "search": {"nodes": found}}}).to_string()
}

/// A daemon polling pull request #7 of a repository through a stand-in `gh`.
struct PrWorld {
    d: Daemon,
    repo: PathBuf,
}

impl PrWorld {
    fn start(name: &str) -> PrWorld {
        Self::paced(name, "100", "100")
    }

    /// Reads every `every` ms, and every `quick` while checks run.
    fn paced(name: &str, every: &str, quick: &str) -> PrWorld {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp(name);
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        // The user is `me`, and the pull request is what `pr` says.
        let gh = format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\ncase \"$1\" in\n  api) case \"$2\" in graphql) cat '{}' ;; *) echo me ;; esac ;;\n  pr) cat '{}' ;;\n  *) exit 1 ;;\nesac\n",
            dir.join("calls").display(),
            dir.join("search").display(),
            dir.join("pr").display()
        );
        // The search finds nothing unless a test says so.
        std::fs::write(dir.join("search"), searched(&[])).unwrap();
        std::fs::write(bin.join("gh"), gh).unwrap();
        std::fs::set_permissions(bin.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["commit", "-q", "--allow-empty", "-m", "one"],
            &["switch", "-q", "-c", "feat/x"],
        ] {
            let out = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
        }
        let socket = dir.join("run/o.sock");
        let path = std::env::var("PATH").unwrap_or_default();
        let child = valk(&socket, &dir)
            .arg("daemon")
            .env("PATH", format!("{}:{path}", bin.display()))
            .env("VALK_PRS_EVERY_MS", every)
            .env("VALK_PRS_QUICK_MS", quick)
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let d = Daemon { child, socket, dir };
        let deadline = Instant::now() + Duration::from_secs(10);
        while !d.socket.exists() {
            assert!(Instant::now() < deadline, "daemon did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        PrWorld { d, repo }
    }

    /// What `gh` says of the pull request, open on commit `h1`, from now on.
    fn reads(&self, fields: serde_json::Value) {
        let mut pr = serde_json::json!({"state": "OPEN", "url": PR_URL, "baseRefName": "main",
            "headRefOid": "h1", "author": {"login": "me"}});
        let fields = fields.as_object().unwrap().clone();
        pr.as_object_mut().unwrap().extend(fields);
        // Swapped in whole, so a poll never reads half of it.
        let new = self.d.dir.join("pr.new");
        std::fs::write(&new, pr.to_string()).unwrap();
        std::fs::rename(new, self.d.dir.join("pr")).unwrap();
    }

    /// What the search finds from now on.
    fn finds(&self, found: &[serde_json::Value]) {
        let new = self.d.dir.join("search.new");
        std::fs::write(&new, searched(found)).unwrap();
        std::fs::rename(new, self.d.dir.join("search")).unwrap();
    }

    /// How often GitHub was searched.
    fn searches(&self) -> usize {
        let calls = std::fs::read_to_string(self.d.dir.join("calls")).unwrap_or_default();
        let searches = calls.lines().filter(|l| l.starts_with("api graphql"));
        searches
            .inspect(|l| assert!(l.contains("is:pr is:open author:@me"), "{l}"))
            .count()
    }

    /// The pull requests watched, `fresh` from GitHub or as last read.
    fn watched(&self, fresh: bool) -> Vec<valkyrie_proto::WatchedPr> {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (client, _events) = valkyrie_proto::client::Client::connect(&self.d.socket)
                .await
                .unwrap();
            client.supervisor_watch(fresh).await.unwrap().prs
        })
    }

    /// Starts a session on the pull request's branch.
    fn session(&self) {
        let repo = self.repo.to_str().unwrap();
        self.d.ok(&["new", "--cwd", repo, "--", "cat"]);
    }

    fn hook(&self, id: &str, event: serde_json::Value) {
        let mut cmd = valk(&self.d.socket, &self.d.dir);
        cmd.env("VALK_SESSION", id);
        let out = hook(cmd, event.to_string().as_bytes());
        assert!(out.status.success(), "{out:?}");
    }

    fn prompt(&self, id: &str, text: &str) {
        let event = serde_json::json!({"hook_event_name": "UserPromptSubmit", "prompt": text,
            "cwd": self.d.dir});
        self.hook(id, event);
    }

    /// The flag on session 1's queue row, once its step is worked out.
    fn offered(&self) -> (String, u64, Option<valkyrie_proto::Step>) {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (client, mut events) = valkyrie_proto::client::Client::connect(&self.d.socket)
                .await
                .unwrap();
            client.watch_queue().await.unwrap();
            let step = async {
                while let Some(event) = events.recv().await {
                    if let valkyrie_proto::ServerMsg::Queue { items, .. } = event
                        && let Some(flag) = items
                            .into_iter()
                            .find(|q| q.session == 1)
                            .and_then(|q| q.flag)
                        && flag.step.is_some()
                    {
                        return (flag.pr, flag.seq, flag.step);
                    }
                }
                panic!("the daemon hung up");
            };
            tokio::time::timeout(Duration::from_secs(5), step)
                .await
                .expect("no step offered")
        })
    }
}

/// Backlog #800: the user's open pull requests are listed with no item or session on
/// them, from one search; a colleague's that an item names is read, and marked as
/// theirs. They're read often only while checks run, and at once for a view that
/// opens or after a push.
#[test]
fn my_open_prs_are_listed_and_read_as_often_as_they_change() {
    let w = PrWorld::paced("my-prs", "600000", "300");
    let d = &w.d;
    let remote = ["remote", "add", "origin", "git@github.com:O/R.git"];
    let git = |args: &[&str]| {
        let out = Command::new("git").args(args).current_dir(&w.repo).output();
        assert!(out.unwrap().status.success(), "git {args:?}");
    };
    git(&remote);
    // A colleague's, on an item: that's what makes the repository known, too.
    w.reads(
        serde_json::json!({"author": {"login": "ann"}, "mergeable": "MERGEABLE",
        "statusCheckRollup": []}),
    );
    // Straight into the store: an agent running this could only propose it.
    let backlog = valkyrie_context::backlog::Backlog::new(d.dir.join("valkyrie/backlog"));
    let new = valkyrie_proto::NewItem {
        title: "Review Ann's".into(),
        cwd: Some(w.repo.clone()),
        ..Default::default()
    };
    let item = backlog.add(&new, "human", 1).unwrap();
    backlog
        .taken(item.id, 1, 1, &[], None, Some(PR_URL), None, 1)
        .unwrap();

    let mine = |n: u32, repo: &str, checks: serde_json::Value| {
        serde_json::json!({"url": format!("https://github.com/{repo}/pull/{n}"), "state": "OPEN",
            "mergeable": "MERGEABLE", "reviewDecision": "REVIEW_REQUIRED", "isDraft": false,
            "reviewRequests": {"nodes": [{"requestedReviewer": {"login": "ann"}}]},
            "headRefName": format!("b{n}"), "headRefOid": "h1", "baseRefName": "main",
            "repository": {"nameWithOwner": repo}, "author": {"login": "me"},
            "commits": {"nodes": [{"commit": {"statusCheckRollup": {"contexts": {"nodes": checks}}}}]}})
    };
    let check = |status: &str| {
        serde_json::json!({"name": "test", "status": status, "startedAt": "2027-01-01T00:00:00Z",
            "conclusion": if status == "COMPLETED" { "SUCCESS" } else { "" }})
    };
    let done = || check("COMPLETED");
    w.finds(&[
        mine(8, "o/r", serde_json::json!([done(), check("IN_PROGRESS")])),
        mine(9, "else/where", serde_json::json!([done()])),
    ]);
    let until = |what: &str, ok: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ok() {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    // The item names a pull request: read without anyone asking.
    until("the item's went unread", &|| w.watched(false).len() > 1);
    let listed = w.watched(false);
    let shown: Vec<(&str, bool)> = listed.iter().map(|p| (&*p.url, p.theirs)).collect();
    assert!(
        shown.len() == 2
            && shown.contains(&("https://github.com/o/r/pull/8", false))
            && shown.contains(&(PR_URL, true)),
        "{shown:?}"
    );
    let own = listed.iter().find(|p| !p.theirs).unwrap();
    assert_eq!(
        own.progress(|at| format!("<{at}>")).unwrap(),
        "waiting for review from ann \u{b7} 1 of 2 checks done, started <1798761600> ago"
    );

    // A check runs: read over and over, and one search each time.
    let before = w.searches();
    until("not read again", &|| w.searches() >= before + 3);

    // All done: not read again until something happens.
    w.finds(&[mine(8, "o/r", serde_json::json!([done(), done()]))]);
    until("still running", &|| {
        w.watched(false)
            .iter()
            .any(|p| !p.theirs && p.state == valkyrie_proto::PrState::Green)
    });
    std::thread::sleep(Duration::from_millis(200));
    let quiet = w.searches();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(w.searches(), quiet, "read with nothing running");
    // A view opens seconds after: that read will do.
    w.watched(true);
    assert_eq!(w.searches(), quiet);
    // A push from here.
    git(&["update-ref", "refs/remotes/origin/b8", "HEAD"]);
    until("a push went unseen", &|| w.searches() > quiet);
    std::thread::sleep(Duration::from_millis(5200));
    let quiet = w.searches();
    w.watched(true);
    assert_eq!(w.searches(), quiet + 1, "a view that opens reads at once");
}

/// Backlog #692, #693: sessions blocked over a red pull request, one by the PR
/// poll's flag and one by a stop `ci-fix` gave up on. An upgrade keeps the flag's
/// link and step, and once CI is green both can be prompted again.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "upgrade hands off on unix")]
fn a_red_prs_flag_keeps_its_step_over_an_upgrade_and_goes_once_green() {
    let w = PrWorld::start("pr-flag");
    let d = &w.d;
    let ci = |conclusion: &str| {
        w.reads(serde_json::json!({"mergeable": "MERGEABLE",
            "statusCheckRollup": [{"name": "windows", "status": "COMPLETED",
                "conclusion": conclusion, "detailsUrl": "https://ci.example/1"}]}));
    };
    ci("FAILURE");
    for id in ["1", "2"] {
        w.session();
        w.prompt(id, "go");
    }
    let mut stop = serde_json::json!({"hook_event_name": "Stop", "cwd": d.dir});
    w.hook("1", stop.clone());
    stop["valk_ci_fix_spent"] = serde_json::json!({"pr": PR_URL, "blocks": 2});
    w.hook("2", stop);
    let (flag, gave_up) = (
        "CI red on PR #7: windows",
        "CI still red on PR #7 after 2 fixes",
    );
    d.wait_for(&["ls"], flag);
    d.wait_for(&["ls"], gave_up);

    let before = w.offered();
    assert_eq!(before.0, PR_URL);
    let text = d.ok(&["upgrade", "--exe", BIN]);
    assert!(text.contains("2/2 sessions kept"), "{text}");
    assert_eq!(w.offered(), before);
    // A few polls on, CI is still red and both are still blocked on it.
    std::thread::sleep(Duration::from_secs(1));
    let listed = d.ok(&["ls"]);
    assert!(
        listed.contains(flag) && listed.contains(gave_up),
        "{listed}"
    );

    ci("SUCCESS");
    let deadline = Instant::now() + Duration::from_secs(10);
    while d.ok(&["ls"]).contains("PR #7") {
        let listed = d.ok(&["ls"]);
        assert!(
            Instant::now() < deadline,
            "blocked on a green PR:\n{listed}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // Typed in, not refused. `cat` never begins a turn, so there's no reply to wait for.
    for id in ["1", "2"] {
        let prompt = valk(&d.socket, &d.dir)
            .args(["pane", "prompt", id, "carry on"])
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let _prompt = KillOnDrop(prompt);
        d.wait_for(&["dump", id], "carry on");
    }
}

/// Backlog #704: a policy merged the base in on a pull request, and the user typed
/// something else before the poll could judge it. After an upgrade that still counts
/// as overridden, and the policy leaves the same commit's conflict to the user.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "upgrade hands off on unix")]
fn a_policys_step_is_remembered_over_an_upgrade() {
    let w = PrWorld::start("policy-step");
    let d = &w.d;
    // Straight into the store: an agent running this could only propose it.
    let policy = valkyrie_proto::NewDecision {
        cwd: w.repo.clone(),
        title: "Merge the base in".into(),
        body: "template: merge-base\non: conflicting".into(),
        kind: valkyrie_proto::DecisionKind::Policy,
        propose: false,
        supersedes: None,
        review_every: None,
        session: None,
        scope: None,
    };
    let by_you = valkyrie_proto::Provenance {
        by: "human".into(),
        ..Default::default()
    };
    valkyrie_context::Store::new(d.dir.join("valkyrie/context"))
        .decide(&policy, by_you, 1)
        .unwrap();
    let conflicting = serde_json::json!({"mergeable": "CONFLICTING", "statusCheckRollup": []});
    w.reads(conflicting.clone());
    w.session();
    let stop = serde_json::json!({"hook_event_name": "Stop", "cwd": d.dir});
    w.prompt("1", "go");
    w.hook("1", stop.clone());
    d.wait_for(&["dump", "1"], "PR #7 conflicts with");

    // `gh` can't say while the agent takes the step's prompt, then the user's.
    std::fs::remove_file(d.dir.join("pr")).unwrap();
    w.prompt("1", "PR #7 conflicts with `main`");
    w.prompt("1", "leave the conflict");
    let text = d.ok(&["upgrade", "--exe", BIN]);
    assert!(text.contains("1/1 sessions kept"), "{text}");
    w.hook("1", stop);
    w.reads(conflicting);

    let (pr, _, step) = w.offered();
    assert_eq!(pr, PR_URL);
    assert_eq!(step.unwrap().action, valkyrie_proto::StepAction::MergeBase);
    let mut outcomes = walk(&d.dir);
    outcomes.retain(|p| p.ends_with("policy.jsonl"));
    let outcomes: String = (outcomes.iter())
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect();
    assert_eq!(outcomes.lines().count(), 1, "{outcomes}");
    assert!(outcomes.contains("leave the conflict"), "{outcomes}");
}

/// A daemon with one open item, a policy that starts what's ready, and a stand-in
/// `claude` that says which item it was started on and works until `done` is there.
struct LaunchWorld {
    d: Daemon,
    item: u32,
    starts: PathBuf,
    done: PathBuf,
}

impl LaunchWorld {
    /// With `free_gb` of memory free; under 4, nothing starts on its own.
    fn start(name: &str, free_gb: u64) -> LaunchWorld {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp(name);
        let (bin, repo) = (dir.join("bin"), dir.join("repo"));
        let (starts, done) = (dir.join("starts"), dir.join("done"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        // The agent: says which item it was started on, and works until `done` is there.
        let claude = bin.join("claude");
        std::fs::write(
            &claude,
            format!(
                "#!/bin/sh\necho \"$VALK_ITEM\" >> '{}'\nwhile [ ! -e '{}' ]; do sleep 0.1; done\n",
                starts.display(),
                done.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["commit", "-q", "--allow-empty", "-m", "one"],
        ] {
            let out = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
        }
        // Straight into the stores: an agent running this could only propose them.
        let policy = valkyrie_proto::NewDecision {
            cwd: repo.clone(),
            title: "Start what's ready".into(),
            body: "template: launch\non: ready".into(),
            kind: valkyrie_proto::DecisionKind::Policy,
            propose: false,
            supersedes: None,
            review_every: None,
            session: None,
            scope: None,
        };
        let by_you = valkyrie_proto::Provenance {
            by: "human".into(),
            ..Default::default()
        };
        valkyrie_context::Store::new(dir.join("valkyrie/context"))
            .decide(&policy, by_you, 1)
            .unwrap();
        let backlog = valkyrie_context::backlog::Backlog::new(dir.join("valkyrie/backlog"));
        let new = valkyrie_proto::NewItem {
            title: "the only item".into(),
            cwd: Some(repo.clone()),
            ..Default::default()
        };
        let item = backlog.add(&new, "human", 1).unwrap().id;
        let open = valkyrie_proto::ItemChange::Status {
            status: valkyrie_proto::ItemStatus::Open,
        };
        backlog.change(item, &open, 1).unwrap();

        memory(&dir, free_gb);
        let socket = dir.join("run/o.sock");
        let path = std::env::var("PATH").unwrap_or_default();
        let child = valk(&socket, &dir)
            .arg("daemon")
            .env("PATH", format!("{}:{path}", bin.display()))
            .env("VALK_DISPATCH_EVERY_MS", "100")
            .env("VALK_MEMINFO", dir.join("meminfo"))
            .env("VALK_MEMORY_HOLD", "4")
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let d = Daemon { child, socket, dir };
        LaunchWorld {
            d,
            item,
            starts,
            done,
        }
    }

    fn started(&self) -> String {
        std::fs::read_to_string(&self.starts).unwrap_or_default()
    }

    /// Whether the item is among the offers the daemon keeps in `dispatch*.json`.
    fn offered(&self) -> bool {
        walk(&self.d.dir.join("valkyrie"))
            .iter()
            .filter(|p| {
                let name = p.file_name().unwrap_or_default().to_string_lossy();
                name.starts_with("dispatch") && name.ends_with(".json")
            })
            .filter_map(|p| std::fs::read_to_string(p).ok())
            .any(|t| t.contains("the only item"))
    }

    #[track_caller]
    fn until(&self, what: &str, is: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !is(self) {
            assert!(
                Instant::now() < deadline,
                "never {what}: {:?}",
                self.started()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// What a daemon started with `VALK_MEMINFO` reads as this machine's memory.
fn memory(dir: &Path, free_gb: u64) {
    let new = dir.join("meminfo.new");
    let text = format!(
        "MemTotal: 32000000 kB\nMemAvailable: {} kB\n",
        free_gb * 1_000_000
    );
    std::fs::write(&new, text).unwrap();
    std::fs::rename(new, dir.join("meminfo")).unwrap();
}

/// Backlog #708: a launch policy starts an item once, then it's the user's. An
/// upgrade while its session runs doesn't make it the policy's again: once that
/// session ends, the item is only offered.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "upgrade hands off on unix")]
fn an_item_a_policy_started_is_not_started_again_after_an_upgrade() {
    let w = LaunchWorld::start("policy-launch", 30);
    let once = format!("{}\n", w.item);
    w.until("started by the policy", |w| w.started() == once);
    w.until("off the offers", |w| !w.offered());

    let text = w.d.ok(&["upgrade", "--exe", BIN]);
    assert!(text.contains("1/1 sessions kept"), "{text}");
    std::fs::write(&w.done, "").unwrap();
    w.until("offered again", LaunchWorld::offered);
    // A few looks of the watcher later, it's still the user's to start.
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(w.started(), once, "the policy started it again");
    assert!(w.offered());
}

/// Backlog #716: an item its policy held for want of memory is still the policy's
/// to start after an upgrade, once there's room.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "upgrade hands off on unix")]
fn a_launch_held_for_memory_starts_after_an_upgrade_once_there_is_room() {
    let w = LaunchWorld::start("held-launch", 1);
    w.until("offered", LaunchWorld::offered);
    // A few looks of the watcher: the policy has tried it, and it's held.
    std::thread::sleep(Duration::from_secs(1));
    w.d.ok(&["upgrade", "--exe", BIN]);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(w.started(), "", "started while low on memory");
    memory(&w.d.dir, 30);
    let once = format!("{}\n", w.item);
    w.until("started by the policy", |w| w.started() == once);
}

/// Backlog #231/#246: a daemon whose socket is gone can't be reached again, so it
/// exits instead of holding its sessions, memory and binary for good. Removing a
/// test's directory, or an agent's scratch dir, stops whatever daemon ran in it.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "reads /proc")]
fn a_daemon_exits_once_its_socket_is_gone() {
    let mut d = Daemon::start("socket-gone");
    d.ok(&["new", "--", "sleep", "300"]);
    let session = d.child("sleep");
    remove_test_dir(&d.dir);
    let deadline = Instant::now() + Duration::from_secs(15);
    while d.child.try_wait().unwrap().is_none() {
        assert!(
            Instant::now() < deadline,
            "the daemon outlived its socket dir"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    // Its session goes with it (the PTY hangs up) instead of living on under PID 1.
    let proc = PathBuf::from(format!("/proc/{session}"));
    let deadline = Instant::now() + Duration::from_secs(5);
    while proc.exists() {
        assert!(Instant::now() < deadline, "the session outlived the daemon");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// After a handoff `Hello` names the new binary, which clients follow, and `valk
/// upgrade` names the connected clients that came back on another build.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "upgrade hands off on unix")]
fn upgrade_names_the_clients_left_on_an_old_build() {
    use std::os::unix::fs::MetadataExt;
    use valkyrie_proto::ClientBuild;
    use valkyrie_proto::client::Client;
    let d = Daemon::start("left-behind");
    let bin = std::fs::metadata(BIN).unwrap();
    // Live pids: `valk upgrade` stops waiting for one that is gone.
    let mut stale = Command::new("sleep").arg("30").spawn().unwrap();
    let following = ClientBuild {
        kind: "tui".into(),
        pid: std::process::id(),
        protocol: valkyrie_proto::PROTOCOL,
        binary: Some((bin.dev(), bin.ino())),
    };
    let behind = ClientBuild {
        kind: "web".into(),
        pid: stale.id(),
        binary: Some((0, 0)),
        ..following.clone()
    };
    let rt = tokio::runtime::Runtime::new().unwrap();
    // Clients that reconnect after the handoff, as the TUI and `valk web` do.
    for build in [following, behind] {
        let socket = d.socket.clone();
        rt.spawn(async move {
            loop {
                if let Ok((client, mut pushes)) = Client::connect(&socket).await
                    && client.hello_as(build.clone()).await.is_ok()
                {
                    while pushes.recv().await.is_some() {}
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
    }
    let hello = || {
        rt.block_on(async {
            let (client, _) = Client::connect(&d.socket).await.unwrap();
            client.hello_info().await.unwrap()
        })
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.block_on(async {
        let (client, _) = Client::connect(&d.socket).await.unwrap();
        client.clients().await.unwrap().len()
    }) < 2
    {
        assert!(Instant::now() < deadline, "clients did not connect");
        std::thread::sleep(Duration::from_millis(20));
    }

    let out = valk(&d.socket, &d.dir)
        .env("VALK_FOLLOW_WAIT_MS", "2000")
        .args(["upgrade", "--exe", BIN])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{text}");
    assert!(text.contains("generation 1"), "{text}");
    assert!(text.contains("waiting for 2 clients to follow"), "{text}");
    let behind = format!(
        "valk web (pid {}) still runs another valk than the daemon",
        stale.id()
    );
    assert!(text.contains(&behind), "{text}");
    assert!(
        !text.contains(&format!("pid {})", std::process::id())),
        "{text}"
    );
    let _ = stale.kill();
    let _ = stale.wait();
    assert_eq!(
        hello().exe,
        Some(valkyrie_proto::canonical(Path::new(BIN)).unwrap())
    );
}

/// `valk web` with no terminal and no parents (double-forked and `setsid`) may
/// have been run by anyone, an agent included, so it must not print a pairing
/// link: only the user, at their own terminal, gets one.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "uses setsid(1)")]
fn a_detached_valk_web_prints_no_pairing_link() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    let d = Daemon::start_with("detached-web", &["--web", &addr]);
    let out = d.dir.join("web.out");
    // The shell leaves at once, so `valk web` is an orphan in a session of its own.
    common::outside_session("sh")
        .arg("-c")
        .arg(r#"setsid "$0" web >"$1" 2>&1 </dev/null &"#)
        .arg(BIN)
        .arg(&out)
        .env("VALK_SOCKET", &d.socket)
        .env("XDG_STATE_HOME", &d.dir)
        .env("XDG_CONFIG_HOME", d.dir.join("config"))
        .status()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(40);
    let text = loop {
        let text = std::fs::read_to_string(&out).unwrap_or_default();
        if text.contains("pair") || text.contains("Error") {
            break text;
        }
        assert!(Instant::now() < deadline, "valk web said nothing:\n{text}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(!text.contains("#pair="), "printed a pairing link:\n{text}");
    assert!(
        text.contains("`valk web pair` in your own terminal"),
        "{text}"
    );
    assert!(
        text.contains(&format!("a phone can't open http://{addr}")),
        "{text}"
    );
}

/// Backlog #509: an upgrade hands the state-dir claim to the next image. It used to
/// let go at the exec and claim again once the new image started; whoever took it
/// in between (a child forked just before the exec, or a second daemon) left the
/// upgraded daemon serving without it.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "upgrade hands off on unix")]
fn an_upgrade_never_lets_go_of_the_claim() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let d = Daemon::start("upgrade-claim");
    let state = d.dir.join("valkyrie");
    let socket = std::path::absolute(&d.socket).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while valkyrie_proto::claimed_socket(&state).as_ref() != Some(&socket) {
        assert!(
            Instant::now() < deadline,
            "the daemon never claimed {state:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let path = valkyrie_proto::claim_path(&state);

    // Takes the claim the moment it's free, as a second daemon starting then would.
    let stop = Arc::new(AtomicBool::new(false));
    let grabber = {
        let (path, stop) = (path.clone(), stop.clone());
        std::thread::spawn(move || {
            let file = std::fs::File::open(&path).unwrap();
            while !stop.load(Ordering::Relaxed) {
                if file.try_lock().is_ok() {
                    std::thread::sleep(Duration::from_secs(1));
                    return true;
                }
            }
            false
        })
    };
    let text = d.ok(&["upgrade", "--exe", BIN]);
    assert!(text.contains("sessions kept"), "{text}");
    std::thread::sleep(Duration::from_millis(300));
    stop.store(true, Ordering::Relaxed);
    assert!(
        !grabber.join().unwrap(),
        "the claim was free during the upgrade"
    );
    assert_eq!(valkyrie_proto::claimed_socket(&state), Some(socket));

    // The daemon (same pid across the exec) holds the claim once, and a session it
    // starts after the upgrade doesn't hold it. (A pty child closes stray fds
    // anyway; the claim's close-on-exec flag is checked in the daemon's unit tests.)
    let holds = |pid: &str| {
        std::fs::read_dir(format!("/proc/{pid}/fd"))
            .unwrap()
            .filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok())
            .filter(|target| *target == path)
            .count()
    };
    assert_eq!(holds(&d.child.id().to_string()), 1);
    let pidfile = d.dir.join("session.pid");
    d.ok(&[
        "new",
        "--",
        "sh",
        "-c",
        &format!("echo $$ > {}; exec sleep 100", pidfile.display()),
    ]);
    let deadline = Instant::now() + Duration::from_secs(5);
    let pid = loop {
        if let Ok(pid) = std::fs::read_to_string(&pidfile)
            && !pid.trim().is_empty()
        {
            break pid.trim().to_string();
        }
        assert!(Instant::now() < deadline, "the session never started");
        std::thread::sleep(Duration::from_millis(20));
    };
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(holds(&pid), 0, "a session inherited the claim");
}

/// Review finding: input queued for a program that isn't reading (its tty buffer is
/// full) used to be dropped by the exec. It must cross the handoff in full.
#[test]
fn upgrade_keeps_input_the_program_has_not_read_yet() {
    let d = Daemon::start("upgrade-input");
    d.ok(&[
        "new",
        "--",
        "bash",
        "--norc",
        "-c",
        "stty raw -echo; sleep 2; head -c 300000 | wc -c; exec sleep 100",
    ]);
    std::thread::sleep(Duration::from_millis(300));
    let chunk = "x".repeat(100_000);
    for _ in 0..3 {
        d.ok(&["send", "1", &chunk]);
    }
    let text = d.ok(&["upgrade", "--exe", BIN]);
    assert!(text.contains("1/1 sessions kept"), "{text}");
    d.wait_for(&["dump", "1"], "300000");
}

/// Review findings: a session whose transcript is gone must still be adopted (blank
/// screen, live program), and a killed program that ignores SIGHUP must not survive
/// the handoff or be left unreaped.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "reads /proc")]
fn upgrade_survives_a_lost_transcript_and_finishes_pending_kills() {
    let d = Daemon::start("upgrade-edges");
    d.ok(&[
        "new",
        "--",
        "bash",
        "--norc",
        "-c",
        "trap '' HUP; exec -a stubborn-marker sleep 1000",
    ]);
    let script = r#"while read -r line; do echo "got: $line"; done"#;
    d.ok(&["new", "--", "bash", "--norc", "-c", script]);
    let stubborn = d.child("stubborn-marker");
    d.ok(&["kill", "1"]);
    for entry in std::fs::read_dir(d.dir.join("valkyrie/sessions")).unwrap() {
        let path = entry.unwrap().path();
        if path.to_string_lossy().ends_with("-2.raw") {
            std::fs::remove_file(path).unwrap();
        }
    }
    let text = d.ok(&["upgrade", "--exe", BIN]);
    assert!(text.contains("1/1 sessions kept"), "{text}");
    d.ok(&["send", "2", r"still here\r"]);
    d.wait_for(&["dump", "2"], "got: still here");
    let deadline = Instant::now() + Duration::from_secs(3);
    while Path::new(&format!("/proc/{stubborn}")).exists() {
        assert!(
            Instant::now() < deadline,
            "killed program survived the handoff (or is a zombie)"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Backlog #777: the pty reports an agent that dies of the hangup as exit code 1,
/// so closing its tab counted as a stop, the same as a crash.
#[test]
fn closing_a_tab_is_no_stop_but_a_crash_is() {
    use std::os::unix::fs::PermissionsExt;
    let d = Daemon::start("close-stop");
    // Stand-in Claudes that don't catch SIGHUP: one stays, one fails by itself.
    let new = |name: &str, then: &str| {
        let bin = d.dir.join(name);
        std::fs::create_dir_all(&bin).unwrap();
        let claude = bin.join("claude");
        std::fs::write(&claude, format!("#!/bin/sh\nprintf '❯ '\n{then}\n")).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let out = d.ok(&["new", "--", claude.to_str().unwrap()]);
        out.trim().to_owned()
    };
    // The session's event log once it holds its exit's state line.
    let ended = |id: &str| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let log = std::fs::read_dir(d.dir.join("valkyrie/sessions"))
                .unwrap()
                .map(|e| e.unwrap().path())
                .find(|p| {
                    p.to_string_lossy()
                        .ends_with(&format!("-{id}.events.jsonl"))
                })
                .map(|p| std::fs::read_to_string(p).unwrap())
                .unwrap_or_default();
            if log.contains("exited with code 1") {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "session {id} never ended:\n{log}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let crashed = new("crashed", "exit 1");
    ended(&crashed);
    // Closing its tab afterwards doesn't take the crash back.
    d.ok(&["kill", &crashed]);
    let closed = new("closed", "exec sleep 1000");
    d.wait_for(&["dump", &closed], "❯");
    d.ok(&["kill", &closed]);
    ended(&closed);

    let pings: serde_json::Value = serde_json::from_str(&d.ok(&["pings", "--json"])).unwrap();
    let stops: Vec<&str> = pings["pings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["kind"] == "blocked")
        .map(|p| p["session"].as_str().unwrap().rsplit_once('-').unwrap().1)
        .collect();
    assert_eq!(stops, [crashed.as_str()], "{pings:#}");
}

/// Review finding: killed sessions were kept alive by the handoff's kill list, so each
/// kill leaked its PTY fds and writer thread. A killed, reaped session must free them.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "reads /proc")]
fn killed_sessions_release_their_fds() {
    let d = Daemon::start("kill-fds");
    let fds = || {
        std::fs::read_dir(format!("/proc/{}/fd", d.child.id()))
            .unwrap()
            .count()
    };
    d.ok(&["ls"]);
    let baseline = fds();
    for _ in 0..10 {
        d.ok(&["new", "--", "sleep", "1000"]);
    }
    assert!(
        fds() >= baseline + 20,
        "sessions should hold fds: {} vs {baseline}",
        fds()
    );
    for id in 1..=10 {
        d.ok(&["kill", &id.to_string()]);
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while fds() > baseline + 2 {
        assert!(
            Instant::now() < deadline,
            "{} fds after killing everything, {baseline} before",
            fds()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn sessions_are_named_after_their_directory_until_renamed() {
    let dir = temp("rename");
    let socket = dir.join("run/o.sock");
    let proj = dir.join("myproj");
    std::fs::create_dir_all(&proj).unwrap();
    let mut daemon = start_daemon(valk(&socket, &dir), &socket);
    let new = (0..100)
        .find_map(|_| {
            let out = valk(&socket, &dir)
                .args(["new", "--cwd"])
                .arg(&proj)
                .args(["--", "sleep", "30"])
                .output()
                .unwrap();
            if out.status.success() {
                return Some(out);
            }
            std::thread::sleep(Duration::from_millis(20));
            None
        })
        .expect("daemon did not start");
    let id = String::from_utf8(new.stdout).unwrap().trim().to_string();
    let name = || {
        let ls = valk(&socket, &dir).arg("ls").output().unwrap();
        let ls = String::from_utf8(ls.stdout).unwrap();
        ls.split_whitespace().nth(1).unwrap().to_string()
    };
    assert_eq!(name(), "myproj");
    let rename = |args: &[&str]| {
        let out = valk(&socket, &dir)
            .args(["rename", &id])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    rename(&["api-auth"]);
    assert_eq!(name(), "api-auth");
    // Blank goes back to the directory's name, as does no name at all.
    rename(&["  "]);
    assert_eq!(name(), "myproj");
    rename(&["web"]);
    rename(&[]);
    assert_eq!(name(), "myproj");

    // An unnamed shell follows its `cd`.
    let other = dir.join("otherproj");
    std::fs::create_dir_all(&other).unwrap();
    let out = valk(&socket, &dir)
        .args(["new", "--cwd"])
        .arg(&proj)
        .args(["--", "sh"])
        .output()
        .unwrap();
    let sh = String::from_utf8(out.stdout).unwrap().trim().to_string();
    let cd = format!("cd {}\\r", other.display());
    let out = valk(&socket, &dir)
        .args(["send", &sh, &cd])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let followed = (0..50).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        let ls = valk(&socket, &dir).arg("ls").output().unwrap();
        let ls = String::from_utf8(ls.stdout).unwrap();
        ls.lines()
            .any(|l| l.split_whitespace().take(2).eq([sh.as_str(), "otherproj"]))
    });
    assert!(followed, "the shell's name did not follow its cd");
    let _ = valk(&socket, &dir).args(["kill", &sh]).output();

    let _ = valk(&socket, &dir).args(["kill", &id]).output();
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    remove_test_dir(&dir);
}

/// `valk status` (backlog #117): an agent publishes a short status on its own
/// session, a new one replaces it, `--clear` and its TTL take it down, and outside
/// a session it has to be told which.
#[test]
fn an_agent_publishes_a_status_that_expires() {
    let dir = temp("status");
    let socket = dir.join("run/o.sock");
    let mut daemon = start_daemon(valk(&socket, &dir), &socket);
    let new = (0..100)
        .find_map(|_| {
            let out = valk(&socket, &dir)
                .args(["new", "--cwd"])
                .arg(&dir)
                .args(["--", "sleep", "30"])
                .output()
                .unwrap();
            if out.status.success() {
                return Some(out);
            }
            std::thread::sleep(Duration::from_millis(20));
            None
        })
        .expect("daemon did not start");
    let id = String::from_utf8(new.stdout).unwrap().trim().to_string();
    // As the agent in that session would run it.
    let status = |args: &[&str]| {
        let out = valk(&socket, &dir)
            .env("VALK_SESSION", &id)
            .arg("status")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    let shown = || {
        let ls = valk(&socket, &dir).arg("ls").output().unwrap();
        let ls = String::from_utf8(ls.stdout).unwrap();
        ls.lines()
            .find_map(|l| l.trim().strip_prefix("▸ ").map(str::to_owned))
    };
    assert_eq!(shown(), None);
    status(&["tests 41/50"]);
    assert_eq!(shown().as_deref(), Some("tests 41/50"));
    status(&["tests\n42/50"]);
    assert_eq!(shown().as_deref(), Some("tests 42/50"));
    status(&["--clear"]);
    assert_eq!(shown(), None);

    status(&["deploying", "--ttl", "1"]);
    assert_eq!(shown().as_deref(), Some("deploying"));
    let gone = (0..40).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        shown().is_none()
    });
    assert!(gone, "the status outlived its --ttl");

    // Outside a session it needs --session.
    let out = valk(&socket, &dir).args(["status", "x"]).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--session"));
    let out = valk(&socket, &dir)
        .args(["status", "built", "--session", &id])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(shown().as_deref(), Some("built"));

    let _ = valk(&socket, &dir).args(["kill", &id]).output();
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    remove_test_dir(&dir);
}

/// ADR-0007: the context hook answers Claude Code and Codex alike at session start,
/// and stays silent outside a session and on events it has nothing for.
#[test]
fn context_hook_gives_decisions_at_session_start_only() {
    let dir = temp("context-hook");
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let run = |agent: &str, session: bool, payload: String| {
        let mut cmd = valk(&dir.join("run/none.sock"), &dir);
        cmd.env("VALK_CONTEXT", dir.join("context"));
        if session {
            cmd.env("VALK_SESSION", "1");
        }
        let mut child = cmd
            .args(["context-hook", agent])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let start = |event: &str| {
        format!(
            r#"{{"hook_event_name":"{event}","cwd":"{}"}}"#,
            repo.display()
        )
    };
    for agent in ["claude", "codex"] {
        let out = run(agent, true, start("SessionStart"));
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["hookSpecificOutput"]["hookEventName"], "SessionStart");
        let text = v["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap();
        assert!(text.contains("decide --kind"), "{text}");
        assert_silent_success(&run(agent, false, start("SessionStart")));
    }
    // pi gets Claude's start after the pointer to its skill (backlog #460),
    // and nothing at a Stop.
    let out = run("pi", true, start("SessionStart"));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let text = v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(text.starts_with("This session runs in Valkyrie"), "{text}");
    assert!(text.contains("`valkyrie` skill"), "{text}");
    assert!(text.contains("decide --kind"), "{text}");
    assert_silent_success(&run("pi", false, start("SessionStart")));
    assert_silent_success(&run("pi", true, start("Stop")));
    // Copilot gets Claude's start under the top-level key, the only one it reads
    // (backlog #442).
    let out = run("copilot", true, start("SessionStart"));
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let text = v["additionalContext"].as_str().unwrap();
    assert!(text.contains("decide --kind"), "{text}");
    assert!(v["hookSpecificOutput"].is_null(), "{v}");
    assert_silent_success(&run("copilot", false, start("SessionStart")));
    assert_silent_success(&run("copilot", true, start("Stop")));
    assert_silent_success(&run("codex", true, start("Stop")));
    assert_silent_success(&run("aider", true, start("SessionStart")));
    remove_test_dir(&dir);
}

/// Backlog #453: a session's profile reaches its context hook as `$VALK_PROFILE`;
/// `lean` gets a short start and nothing after, `none` nothing at all.
#[test]
fn context_hook_follows_the_session_s_profile() {
    let dir = temp("context-profile");
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let run = |agent: &str, profile: &str, event: &str| {
        let mut cmd = valk(&dir.join("run/none.sock"), &dir);
        let mut child = cmd
            .env("VALK_CONTEXT", dir.join("context"))
            .env("VALK_SESSION", "1")
            .env("VALK_PROFILE", profile)
            .args(["context-hook", agent])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let payload = format!(
            r#"{{"hook_event_name":"{event}","cwd":"{}","session_id":"s1","prompt":"fix it","tool_name":"Read","tool_input":{{"file_path":"{}/a.rs"}}}}"#,
            repo.display(),
            repo.display()
        );
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    for agent in ["claude", "codex", "pi", "copilot"] {
        for event in ["SessionStart", "UserPromptSubmit", "PreToolUse"] {
            assert_silent_success(&run(agent, "none", event));
        }
        for event in ["UserPromptSubmit", "PreToolUse"] {
            assert_silent_success(&run(agent, "lean", event));
        }
    }
    let out = run("claude", "lean", "SessionStart");
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let text = v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(text.starts_with("This session runs in Valkyrie"), "{text}");
    assert!(text.contains("decisions search"), "{text}");
    assert!(
        !text.contains("decide --kind") && !text.contains("todo add"),
        "{text}"
    );
    // An unknown profile is full.
    let out = run("claude", "weird", "SessionStart");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let text = v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(text.contains("decide --kind"), "{text}");
    remove_test_dir(&dir);
}

/// Backlog #453: the daemon gives each session its profile in `$VALK_PROFILE`:
/// the one `valk new --profile` names, else its folder's from `repos.json`,
/// else full.
#[test]
fn sessions_start_with_their_profile_or_their_folder_s() {
    let dir = temp("profile-spawn");
    let socket = dir.join("run/p.sock");
    let quiet = dir.join("assistant");
    std::fs::create_dir_all(quiet.join("deep")).unwrap();
    let config = dir.join("config/valkyrie");
    std::fs::create_dir_all(&config).unwrap();
    let quiet_key = std::fs::canonicalize(&quiet).unwrap();
    std::fs::write(
        config.join("repos.json"),
        serde_json::json!({"profiles": [[quiet_key, "none"]]}).to_string(),
    )
    .unwrap();
    let mut daemon = start_daemon(valk(&socket, &dir), &socket);
    let spawn = |cwd: &Path, profile: Option<&str>, out: &str| {
        let mut cmd = valk(&socket, &dir);
        cmd.args(["new", "--cwd"]).arg(cwd);
        if let Some(profile) = profile {
            cmd.args(["--profile", profile]);
        }
        let script = format!("echo \"$VALK_PROFILE\" > {}", dir.join(out).display());
        let ok = cmd.args(["--", "sh", "-c", &script]).status().unwrap();
        assert!(ok.success());
    };
    spawn(&dir, None, "plain");
    spawn(&quiet.join("deep"), None, "folder");
    spawn(&quiet, Some("lean"), "named");
    let read = |out: &str| {
        let path = dir.join(out);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(text) = std::fs::read_to_string(&path)
                && text.ends_with('\n')
            {
                return text.trim().to_owned();
            }
            assert!(Instant::now() < deadline, "{out} never written");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    assert_eq!(read("plain"), "full");
    assert_eq!(read("folder"), "none");
    assert_eq!(read("named"), "lean");
    let bad = valk(&socket, &dir)
        .args(["new", "--profile", "raw", "--", "true"])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    let _ = daemon.0.kill();
    daemon.0.wait().unwrap();
    remove_test_dir(&dir);
}

/// `valk … | head -1`: a reader that leaves early must end valk quietly, the way it
/// ends `cat`, not with a "failed printing to stdout: Broken pipe" panic (#33).
#[test]
fn a_closed_stdout_ends_valk_quietly() {
    use std::os::unix::process::ExitStatusExt;
    let dir = temp("epipe");
    let (reader, writer) = std::io::pipe().unwrap();
    // Every write valk makes now fails with EPIPE, deterministically.
    drop(reader);
    let out = valk(&dir.join("sock"), &dir)
        .arg("render")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/claude-long-tool.raw"))
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.is_empty(), "valk complained: {stderr}");
    assert_eq!(out.status.signal(), Some(libc::SIGPIPE), "{:?}", out.status);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `valk pane`: an agent in a session splits its own tab, drives the new pane and
/// reads it back, resizes and closes it, and can't close the pane it runs in.
#[test]
fn an_agent_drives_the_panes_of_its_tab() {
    let dir = temp("pane");
    let socket = dir.join("run/o.sock");
    let mut daemon = start_daemon(valk(&socket, &dir), &socket);
    let new = (0..100)
        .find_map(|_| {
            let out = valk(&socket, &dir)
                .args(["new", "--cwd"])
                .arg(&dir)
                .args(["--", "sh"])
                .output()
                .unwrap();
            if out.status.success() {
                return Some(out);
            }
            std::thread::sleep(Duration::from_millis(20));
            None
        })
        .expect("daemon did not start");
    let me = String::from_utf8(new.stdout).unwrap().trim().to_string();
    // As the agent in that session would run it.
    let pane = |args: &[&str]| {
        valk(&socket, &dir)
            .env("VALK_SESSION", &me)
            .env("SHELL", "/bin/sh")
            .arg("pane")
            .args(args)
            .output()
            .unwrap()
    };
    let ok = |out: Output| {
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let list = || -> Vec<serde_json::Value> {
        serde_json::from_str(&ok(pane(&["list", "--json"]))).unwrap()
    };

    let solo = list();
    assert_eq!(solo.len(), 1);
    assert_eq!(solo[0]["where"], "whole tab");
    assert_eq!(solo[0]["me"], true);

    let other = ok(pane(&["split", "-d", "right"])).trim().to_string();
    let panes = list();
    let wheres: Vec<_> = panes
        .iter()
        .map(|p| {
            (
                p["id"].to_string(),
                p["where"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        wheres,
        [
            (me.clone(), "left".to_string()),
            (other.clone(), "right".to_string())
        ]
    );
    assert_eq!(panes[1]["me"], false);
    // Canonical: macOS's temp dir is under /var, a link to /private/var.
    let cwd = std::fs::canonicalize(panes[1]["cwd"].as_str().unwrap()).unwrap();
    assert_eq!(
        cwd,
        std::fs::canonicalize(&dir).unwrap(),
        "the split's directory"
    );

    ok(pane(&["run", &other, "echo pane-$((40+2))"]));
    ok(pane(&[
        "wait",
        &other,
        "--match",
        "pane-42",
        "--timeout",
        "10",
    ]));
    assert!(ok(pane(&["read", &other])).contains("pane-42"));
    let tail = ok(pane(&["read", &other, "-n", "1"]));
    assert_eq!(tail.lines().count(), 1, "{tail:?}");
    let timed_out = pane(&["wait", &other, "--match", "never-there", "--timeout", "0"]);
    assert_eq!(timed_out.status.code(), Some(124));
    ok(pane(&[
        "wait",
        &other,
        "--state",
        "stopped",
        "--timeout",
        "10",
    ]));

    // History above, a mostly blank screen: the last lines are the ones written.
    ok(pane(&[
        "run",
        &other,
        "seq 1 60; printf '\\\\033[2J\\\\033[H'; echo after-$((1+1))",
    ]));
    ok(pane(&[
        "wait",
        &other,
        "--match",
        "after-2",
        "--timeout",
        "10",
    ]));
    let tail = ok(pane(&["read", &other, "-n", "30"]));
    let tail: Vec<_> = tail.lines().collect();
    // More than the 24-row screen holds, so history comes along.
    assert_eq!(tail.len(), 30, "{tail:?}");
    assert_eq!(tail[28], "after-2", "{tail:?}");

    ok(pane(&["resize", &other, "30"]));
    let cols = list()[1]["area"]["cols"].as_u64().unwrap();
    assert!(
        (295..=305).contains(&cols),
        "right pane is {cols}/1000 wide"
    );

    let refused = pane(&["close", &me]);
    assert!(!refused.status.success());
    assert!(pane(&["run", "999", "x"]).status.code() != Some(0));
    // A shell that exits leaves the list at once; waiting on it still succeeds.
    let gone = ok(pane(&["split", "-d", "down"])).trim().to_string();
    ok(pane(&["run", &gone, "exit"]));
    ok(pane(&[
        "wait",
        &gone,
        "--state",
        "exited",
        "--timeout",
        "10",
    ]));
    // `prompt`: the pane's agent reports through hooks, fired here by hand.
    let agent = ok(pane(&["split", "-d", "down"])).trim().to_string();
    let fire = |event: &str| {
        let payload = serde_json::json!({"hook_event_name": event, "cwd": dir}).to_string();
        let mut cmd = valk(&socket, &dir);
        cmd.env("VALK_SESSION", &agent);
        assert_silent_success(&hook(cmd, payload.as_bytes()));
    };
    let prompt = |args: &[&str]| {
        valk(&socket, &dir)
            .env("VALK_SESSION", &me)
            .args(["pane", "prompt"])
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    // Hooks return before the daemon applies them: wait for each state to show.
    let reach = |state: &str| ok(pane(&["wait", &agent, "--state", state, "--timeout", "10"]));
    // The last turn's `done` is on show; only the new turn's end may count.
    fire("UserPromptSubmit");
    reach("working");
    fire("Stop");
    reach("done");
    let mut waiting = prompt(&[&agent, "echo prompt-$((6*7))", "--wait", "--timeout", "20"]);
    ok(pane(&[
        "wait",
        &agent,
        "--match",
        "prompt-42",
        "--timeout",
        "10",
    ]));
    fire("UserPromptSubmit");
    reach("working");
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        waiting.try_wait().unwrap().is_none(),
        "returned before the turn ended"
    );
    fire("Stop");
    let out = waiting.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let said = String::from_utf8(out.stdout).unwrap();
    assert!(
        said.starts_with("done") || said.starts_with("idle"),
        "{said:?}"
    );

    // A turn that stops on a question fails at once, and the next prompt is refused.
    let waiting = prompt(&[&agent, "echo ask-$((6*7))", "--wait", "--timeout", "20"]);
    ok(pane(&[
        "wait",
        &agent,
        "--match",
        "ask-42",
        "--timeout",
        "10",
    ]));
    fire("UserPromptSubmit");
    let ask = serde_json::json!({
        "hook_event_name": "Notification",
        "notification_type": "permission_prompt",
        "message": "Claude needs your permission to use Bash",
        "cwd": dir,
    })
    .to_string();
    let mut cmd = valk(&socket, &dir);
    cmd.env("VALK_SESSION", &agent);
    assert_silent_success(&hook(cmd, ask.as_bytes()));
    let out = waiting.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("needs input"),
        "{out:?}"
    );
    let refused = prompt(&[&agent, "true"]).wait_with_output().unwrap();
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("needs a human first"),
        "{refused:?}"
    );

    // A pane whose program reports nothing: the prompt never lands.
    let started = Instant::now();
    let out = prompt(&[&other, "true", "--wait"])
        .wait_with_output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert!(started.elapsed() < Duration::from_secs(30));
    ok(pane(&["close", &agent]));

    ok(pane(&["close", &other]));
    let left = list();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0]["where"], "whole tab");

    let _ = valk(&socket, &dir).args(["kill", &me]).output();
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    remove_test_dir(&dir);
}

/// Backlog #588: `valk pane prompt` sent its Enter in the same write as the text,
/// so Claude took it for part of the paste, and it exited 0 all the same.
#[cfg(unix)]
#[test]
fn a_pane_prompt_fails_when_no_turn_starts() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp("unsent");
    let socket = dir.join("run/o.sock");
    let mut daemon = start_daemon(valk(&socket, &dir), &socket);
    // A stand-in Claude at rest, which keeps what's typed into it.
    let (claude, typed) = (dir.join("claude"), dir.join("typed"));
    let script = format!(
        "#!/bin/sh\nstty raw -echo\nprintf '\\033[?2004h❯ '\nexec cat > '{}'\n",
        typed.display()
    );
    std::fs::write(&claude, script).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let run = |args: &[&str]| valk(&socket, &dir).args(args).output().unwrap();
    let new = run(&["new", "--", claude.to_str().unwrap()]);
    assert!(new.status.success(), "{new:?}");
    let id = String::from_utf8(new.stdout).unwrap().trim().to_string();
    let ready = run(&["pane", "wait", &id, "--match", "❯", "--timeout", "10"]);
    assert!(ready.status.success(), "{ready:?}");

    let out = run(&["pane", "prompt", &id, "one\ntwo"]);
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let text = std::fs::read_to_string(&typed).unwrap();
    assert!(
        text.starts_with("\x1b[200~one\ntwo\x1b[201~\r"),
        "the Enter is outside the paste: {text:?}"
    );

    // One whose turn begins is sent.
    let sent = valk(&socket, &dir)
        .args(["pane", "prompt", &id, "three"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(&typed).unwrap().contains("three") {
        assert!(Instant::now() < deadline, "never typed");
        std::thread::sleep(Duration::from_millis(20));
    }
    let payload = serde_json::json!({"hook_event_name": "UserPromptSubmit", "prompt": "three",
                                     "cwd": dir})
    .to_string();
    let mut cmd = valk(&socket, &dir);
    cmd.env("VALK_SESSION", &id);
    assert_silent_success(&hook(cmd, payload.as_bytes()));
    let out = sent.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");

    let _ = run(&["kill", &id]);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    remove_test_dir(&dir);
}

/// Backlog #616: typing the daemon refused, such as an agent's at a merge confirm,
/// was only logged, so `valk send` and `valk pane run` exited 0 with nothing typed.
#[cfg(unix)]
#[test]
fn typing_the_daemon_refuses_fails_and_says_why() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp("refused");
    let socket = dir.join("run/o.sock");
    let mut daemon = start_daemon(valk(&socket, &dir), &socket);
    let run = |args: &[&str]| valk(&socket, &dir).args(args).output().unwrap();
    let new = |args: &[&str]| {
        let out = run(&[&["new", "--"], args].concat());
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    let target = new(&["cat"]);
    let fire = |payload: serde_json::Value| {
        let mut cmd = valk(&socket, &dir);
        cmd.env("VALK_SESSION", &target);
        assert_silent_success(&hook(cmd, payload.to_string().as_bytes()));
    };

    // An agent in another session, which types into the target each way.
    let types = |name: &str| {
        let bin = dir.join(name);
        std::fs::create_dir_all(&bin).unwrap();
        let (claude, done) = (bin.join("claude"), bin.join("done"));
        let script = format!(
            "#!/bin/sh\ncd '{}'\n\
             '{BIN}' send {target} {name}-send 2> send; echo $? >> send\n\
             '{BIN}' pane run {target} {name}-run 2> run; echo $? >> run\n\
             echo > done\nsleep 30\n",
            bin.display()
        );
        std::fs::write(&claude, script).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        new(&[claude.to_str().unwrap()]);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done.exists() {
            assert!(Instant::now() < deadline, "the agent never finished");
            std::thread::sleep(Duration::from_millis(20));
        }
        ["send", "run"].map(|f| std::fs::read_to_string(bin.join(f)).unwrap())
    };

    assert_eq!(types("before"), ["0\n", "0\n"]);
    fire(serde_json::json!({
        "hook_event_name": "PreToolUse",
        "tool_use_id": "a",
        "valk_merge_guard": {"kind": "merge", "decision": "ask"},
    }));
    fire(serde_json::json!({
        "hook_event_name": "Notification",
        "notification_type": "permission_prompt",
        "message": "Claude needs your permission to use Bash",
    }));
    let waits = run(&[
        "pane",
        "wait",
        &target,
        "--state",
        "needs-input",
        "--timeout",
        "10",
    ]);
    assert!(waits.status.success(), "{waits:?}");
    for said in types("during") {
        assert!(
            said.contains("merge confirm") && said.ends_with("\n1\n"),
            "{said:?}"
        );
    }
    let screen = String::from_utf8(run(&["dump", &target]).stdout).unwrap();
    assert!(screen.contains("before-send"), "{screen}");
    assert!(!screen.contains("during"), "{screen}");

    // Nor does typing at a session that isn't there, or is over, pass in silence.
    let out = run(&["send", "999", "x"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let over = new(&["true"]);
    let ended = run(&[
        "pane",
        "wait",
        &over,
        "--state",
        "exited",
        "--timeout",
        "10",
    ]);
    assert!(ended.status.success(), "{ended:?}");
    let out = run(&["send", &over, "x"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");

    daemon.kill().unwrap();
    daemon.wait().unwrap();
    remove_test_dir(&dir);
}

/// ADR-0023: the daemon serving this machine stops and removes a `valk-web`
/// unit from the retired `valk setup web` that serves it, keeps its address, and
/// runs the web app there itself. systemd is a script that notes what it's told.
#[cfg(target_os = "linux")]
#[test]
fn the_daemon_retires_a_valk_web_unit_and_takes_its_address() {
    use std::os::unix::fs::PermissionsExt;
    // Short, as the test below explains.
    let dir = PathBuf::from(format!("/tmp/var-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let config = dir.join("config");
    let units = config.join("systemd/user");
    std::fs::create_dir_all(&units).unwrap();
    std::fs::create_dir_all(config.join("valkyrie")).unwrap();
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let told = dir.join("systemctl.log");
    let systemctl = bin.join("systemctl");
    std::fs::write(
        &systemctl,
        format!("#!/bin/sh\necho \"$*\" >> '{}'\n", told.display()),
    )
    .unwrap();
    std::fs::set_permissions(&systemctl, std::fs::Permissions::from_mode(0o755)).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut daemon = KillOnDrop(
        common::outside_session(BIN)
            .arg("daemon")
            .env("XDG_STATE_HOME", &dir)
            .env("XDG_CONFIG_HOME", &config)
            .env("PATH", path)
            .stderr(std::fs::File::create(dir.join("daemon.log")).unwrap())
            .spawn()
            .unwrap(),
    );
    let within = |secs: u64, what: &str, done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while !done() {
            assert!(
                Instant::now() < deadline,
                "{what} within {secs}s\n{}",
                std::fs::read_to_string(dir.join("daemon.log")).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let run = dir.join("valkyrie/run");
    let socket = || {
        std::fs::read_dir(&run)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x == "sock"))
    };
    within(10, "the daemon binds", &|| socket().is_some());
    // Before the keeper's first look, three seconds in.
    let unit = units.join("valk-web.service");
    std::fs::write(
        &unit,
        format!(
            "[Service]\nExecStart=/usr/bin/valk --socket {} web --listen {addr} --url https://v.example.com\nKillMode=process\n",
            socket().unwrap().display()
        ),
    )
    .unwrap();
    within(20, "the unit is gone", &|| !unit.exists());
    let said = std::fs::read_to_string(&told).unwrap();
    assert!(said.contains("--user disable --now valk-web"), "{said}");
    let settings =
        || std::fs::read_to_string(config.join("valkyrie/settings.toml")).unwrap_or_default();
    within(5, "its address is kept", &|| settings().contains("web_url"));
    let settings = settings();
    assert!(
        settings.contains(&format!("web_listen = \"{addr}\"")),
        "{settings}"
    );
    assert!(
        settings.contains("web_url = \"https://v.example.com\""),
        "{settings}"
    );
    within(20, "the daemon's own server is up there", &|| {
        std::net::TcpStream::connect(&addr).is_ok()
    });
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    remove_test_dir(&dir);
}

/// Backlog #316: the daemon serving this machine starts the web app by itself,
/// on localhost unless `web_listen` says otherwise, and the `web_server` setting
/// turns it off and on again.
/// The daemon runs on its default socket here (no `VALK_SOCKET`), as yours does;
/// `web_listen` moves it off the real one's port.
#[test]
fn the_daemon_starts_the_web_app_on_localhost_until_it_is_turned_off() {
    // The default socket is `<state>/valkyrie/run/<hostname>.sock`: under macOS's
    // long $TMPDIR, with a runner's long hostname, that passes the 104-byte limit
    // on socket paths and the daemon can't bind. /tmp keeps it short.
    let dir = PathBuf::from(format!("/tmp/vaw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("config");
    std::fs::create_dir_all(config.join("valkyrie")).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    let settings = config.join("valkyrie/settings.toml");
    std::fs::write(&settings, format!("web_listen = \"{addr}\"\n")).unwrap();
    let cmd = || {
        let mut cmd = common::outside_session(BIN);
        cmd.env("XDG_STATE_HOME", &dir)
            .env("XDG_CONFIG_HOME", &config);
        cmd
    };
    let log = dir.join("daemon.log");
    let mut daemon = KillOnDrop(
        cmd()
            .arg("daemon")
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap(),
    );
    let listening = || std::net::TcpStream::connect(&addr).is_ok();
    // What the daemon and its web server said, for a failure to explain itself.
    let said = || {
        let read = |p: PathBuf| std::fs::read_to_string(p).unwrap_or_default();
        format!(
            "daemon: {}\nweb: {}",
            read(log.clone()),
            read(dir.join("valkyrie/web/server.log"))
        )
    };
    let within = |secs: u64, what: &str, done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while !done() {
            assert!(
                Instant::now() < deadline,
                "{what} within {secs}s\n{}",
                said()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let server = || {
        let out = cmd().args(["web", "server"]).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };

    within(30, "the web app is up", &|| listening());
    let check = cmd()
        .args(["web", "--listen", &addr, "check"])
        .output()
        .unwrap();
    assert!(check.status.success(), "not our valk web: {check:?}");
    assert!(server().starts_with("on:"), "{}", server());

    std::fs::write(
        &settings,
        format!("web_listen = \"{addr}\"\nweb_server = off\n"),
    )
    .unwrap();
    within(15, "the web app stops once turned off", &|| !listening());
    assert!(server().starts_with("off:"), "{}", server());
    // It stays off: the daemon doesn't start it again.
    std::thread::sleep(Duration::from_secs(4));
    assert!(!listening(), "started again while off");

    std::fs::write(
        &settings,
        format!("web_listen = \"{addr}\"\nweb_server = on\n"),
    )
    .unwrap();
    within(15, "the web app is back once turned on", &|| listening());

    // `web_listen` and `web_url` move a running one: the daemon restarts it there.
    let port2 = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr2 = format!("127.0.0.1:{port2}");
    std::fs::write(
        &settings,
        format!("web_listen = \"{addr2}\"\nweb_url = \"https://valk.example.com\"\n"),
    )
    .unwrap();
    within(15, "the web app moves to the new address", &|| {
        std::net::TcpStream::connect(&addr2).is_ok() && !listening()
    });
    let out = server();
    assert!(
        out.contains(&addr2) && out.contains("https://valk.example.com"),
        "{out}"
    );
    let listening = || std::net::TcpStream::connect(&addr2).is_ok();

    // It goes with its daemon, rather than holding the port.
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    within(20, "the web app stops with its daemon", &|| !listening());
    remove_test_dir(&dir);
}

/// `todo add -C DIR --after N` (backlog #409): a bare N is read in the repository
/// the new item goes into, not the one the command runs from.
#[test]
fn todo_add_reads_after_in_the_repository_c_names() {
    let dir = temp("add-c-after");
    let socket = dir.join("run/o.sock");
    let (here, demo) = (dir.join("here"), dir.join("demo"));
    for repo in [&here, &demo] {
        std::fs::create_dir_all(repo).unwrap();
        let init = Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(init.status.success(), "{init:?}");
    }
    let mut daemon = start_daemon(valk(&socket, &dir), &socket);
    let add = |args: &[&str]| {
        let out = valk(&socket, &dir)
            .current_dir(&here)
            .args(["todo", "add"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    };
    let demo_arg = demo.to_str().unwrap();
    add(&["-C", demo_arg, "first in demo"]);
    // `here` has no #1: read against it, this used to fail with "no item #1 in here".
    add(&["-C", demo_arg, "--after", "1", "second in demo"]);

    let out = valk(&socket, &dir)
        .args(["todo", "list", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let items: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
    let by_title = |t: &str| items.iter().find(|i| i["title"] == t).unwrap().clone();
    let (first, second) = (by_title("first in demo"), by_title("second in demo"));
    assert_eq!(second["number"], 2);
    assert_eq!(second["blocked_by"], serde_json::json!([first["id"]]));

    daemon.kill().unwrap();
    daemon.wait().unwrap();
    remove_test_dir(&dir);
}

/// Backlog #523: a daemon the boot service starts while another one holds the
/// state dir exits 0, so the service manager doesn't restart it over and over;
/// one started by hand still fails.
#[test]
fn a_service_daemon_beside_a_running_one_stops_cleanly() {
    let d = Daemon::start("service-claim");
    let state = d.dir.join("valkyrie");
    let socket = std::path::absolute(&d.socket).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while valkyrie_proto::claimed_socket(&state).as_ref() != Some(&socket) {
        assert!(Instant::now() < deadline, "the daemon never claimed");
        std::thread::sleep(Duration::from_millis(20));
    }
    let other = d.dir.join("run/other.sock");
    let by_hand = valk(&other, &d.dir).arg("daemon").output().unwrap();
    assert!(!by_hand.status.success());
    let service = valk(&other, &d.dir)
        .args(["daemon", "--service"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&service.stderr);
    assert!(service.status.success(), "{err}");
    assert!(err.contains("already serves"), "{err}");
    assert!(!other.exists());
    d.ok(&["ls"]);
}

/// Backlog #523: `--print` shows the unit with this shell's PATH, less what
/// only its session had, and writes nothing; a unit valk didn't write is only
/// replaced with `--force`.
#[cfg(target_os = "linux")]
#[test]
fn setup_service_prints_the_unit_and_keeps_a_hand_written_one() {
    let dir = temp("setup-service");
    let socket = dir.join("run/s.sock");
    let session_bin = dir.join(".claude/rm-guard/ebc85de14f8293952396c378ec95091e");
    std::fs::create_dir_all(&session_bin).unwrap();
    let path = format!("{}:relative/bin:/usr/bin", session_bin.display());
    let setup = |extra: &[&str]| {
        valk(&socket, &dir)
            .env("HOME", &dir)
            .env("PATH", &path)
            .env("USER", "nobody-here")
            .args(["setup", "service"])
            .args(extra)
            .output()
            .unwrap()
    };
    let out = setup(&["--print"]);
    let text = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}{err}");
    let unit = dir.join("config/systemd/user/valk-daemon.service");
    assert!(text.contains(&format!("# {}", unit.display())), "{text}");
    assert!(
        text.contains(&format!("\"--socket\" \"{}\"", socket.display())),
        "{text}"
    );
    // The test's folders sit in a temp dir, which leaves PATH too; valk's own
    // folder is added.
    let valk_dir = Path::new(BIN).parent().unwrap();
    assert!(
        text.contains(&format!(
            "Environment=\"PATH=/usr/bin:{}\"",
            valk_dir.display()
        )),
        "{text}"
    );
    assert!(
        !text.contains("rm-guard") && !text.contains(":/bin\""),
        "{text}"
    );
    assert!(
        text.contains(&format!("Environment=\"XDG_STATE_HOME={}\"", dir.display())),
        "{text}"
    );
    assert!(
        text.contains("would run: systemctl --user enable valk-daemon"),
        "{text}"
    );
    assert!(err.contains("warning: linger is off"), "{err}");
    assert!(!unit.exists());

    std::fs::create_dir_all(unit.parent().unwrap()).unwrap();
    std::fs::write(&unit, "[Service]\nExecStart=/usr/bin/valk daemon\n").unwrap();
    let out = setup(&[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        err.contains("valk didn't write it") && err.contains("--force"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(&unit).unwrap(),
        "[Service]\nExecStart=/usr/bin/valk daemon\n"
    );

    let out = setup(&["--uninstall", "--print"]);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("would turn valk-daemon off"),
        "{out:?}"
    );
    assert!(unit.exists());
    remove_test_dir(&dir);
}
