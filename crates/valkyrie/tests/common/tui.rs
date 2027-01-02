//! The real TUI on a screen of its own, driven by the keys a person presses.
//!
//! Two throwaway daemons: one is the terminal, with `valk` running in a session of
//! it, and the other is the one that `valk` is on. So what a test reads is the
//! screen as the terminal has it, and the second daemon can be killed under the TUI.

// Each test file compiles its own copy and uses what it needs of it.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use valkyrie_proto::client::{Client, Pushes};
use valkyrie_proto::{ServerMsg, SessionId, Size, SpawnSpec};

pub const BIN: &str = env!("CARGO_BIN_EXE_valk");
/// The socket of the daemon the TUI is on, and of the terminal's.
pub const ON: &str = "run/v.sock";
const TERMINAL: &str = "run/term.sock";

pub struct Tui {
    /// The daemon the TUI is on.
    pub on: Setup,
    rt: Runtime,
    terminal: Client,
    pushes: Pushes,
    id: SessionId,
}

impl Tui {
    /// The TUI on a fresh daemon, once `ready` has set that up, on its first screen.
    pub fn open(name: &str, size: (u16, u16), ready: impl FnOnce(&Setup)) -> Tui {
        Tui::open_as(name, size, "", ready)
    }

    /// As `open`, with `how` it's started: variables to set, then `|` and arguments.
    pub fn open_as(name: &str, size: (u16, u16), how: &str, ready: impl FnOnce(&Setup)) -> Tui {
        let dir = std::env::temp_dir().join(format!("valk-tui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let setup = Setup {
            repo: dir.join("app"),
            dir,
        };
        for d in ["app/src", "run", "bin", "config/valkyrie"] {
            std::fs::create_dir_all(setup.dir.join(d)).unwrap();
        }
        for d in ["", "run"] {
            let mode = std::os::unix::fs::PermissionsExt::from_mode(0o700);
            std::fs::set_permissions(setup.dir.join(d), mode).unwrap();
        }
        // Its web server would take the port the user's own listens on.
        let settings = setup.dir.join("config/valkyrie/settings.toml");
        std::fs::write(settings, "web_server = off\nupdates = off\n").unwrap();
        // Not this machine's: a full disk or little memory is a row of its own.
        setup.disk(500);
        setup.memory(30);
        // An agent is known by its program's name.
        setup.program("claude", "exec sleep 600\n");
        std::fs::create_dir(setup.dir.join("home")).unwrap();
        for quiet in ["notify-send", "xdg-open", "pw-play", "paplay", "aplay"] {
            setup.program(quiet, "exit 0\n");
        }
        for gone in ["gh", "tailscale", "ssh", "curl"] {
            setup.program(gone, "exit 1\n");
        }
        setup.git(&["init", "-q", "-b", "main"]);
        std::fs::write(setup.repo.join("src/lib.rs"), "// lib\n").unwrap();
        setup.git(&["add", "."]);
        setup.git(&["commit", "-qm", "first"]);
        // Each daemon is started by a `valk` that has gone by the time the TUI
        // runs, so whatever ran the tests isn't an ancestor: it's a person's.
        ready(&setup);
        setup.valk(&["ls"]);
        let rt = Runtime::new().unwrap();
        let socket = setup.dir.join(TERMINAL);
        let started = setup
            .command(TERMINAL, Path::new(BIN))
            .arg("ls")
            .output()
            .unwrap();
        assert!(started.status.success(), "{started:?}");
        let (terminal, pushes) = rt.block_on(Client::connect(&socket)).unwrap();
        let id = rt
            .block_on(terminal.spawn(setup.spec(size, how)))
            .expect("the TUI starts")
            .id;
        let tui = Tui {
            on: setup,
            rt,
            terminal,
            pushes,
            id,
        };
        // Keys pressed before it has the terminal would be the shell's.
        tui.sees(&["Home"]);
        tui
    }

    /// The next picture the TUI hands the terminal: its column and row, and its data.
    pub fn picture(&mut self, size: (u16, u16), ready: impl FnOnce(&Tui)) -> (u16, u16, String) {
        let (cols, rows) = size;
        let attach = self.terminal.attach(self.id, Size { cols, rows });
        self.rt.block_on(attach).unwrap();
        ready(self);
        let pushes = &mut self.pushes;
        let next = async {
            loop {
                if let ServerMsg::Graphics { x, y, data, .. } = pushes.recv().await.unwrap() {
                    return (x, y, data);
                }
            }
        };
        let within = async { tokio::time::timeout(Duration::from_secs(20), next).await };
        self.rt.block_on(within).expect("a picture")
    }

    /// The first command for the terminal's pictures with `want` in it, once `keys`
    /// are pressed: its column and row, and its data. Those before it are gone: what
    /// one key does in several commands is for `draws_all`.
    #[track_caller]
    pub fn draws(&mut self, keys: &str, want: &str) -> (u16, u16, String) {
        self.draws_all(keys, &[want])
    }

    /// Presses `keys` and waits for a command with each of `want` in it, in any order.
    /// Returns the last to come, as `draws` does.
    #[track_caller]
    pub fn draws_all(&mut self, keys: &str, want: &[&str]) -> (u16, u16, String) {
        self.keys(keys);
        let mut left = want.to_vec();
        let pushes = &mut self.pushes;
        let all = async {
            loop {
                if let ServerMsg::Graphics { x, y, data, .. } = pushes.recv().await.unwrap() {
                    left.retain(|w| !data.contains(w));
                    if left.is_empty() {
                        return (x, y, data);
                    }
                }
            }
        };
        let within = async { tokio::time::timeout(Duration::from_secs(20), all).await };
        let got = self.rt.block_on(within);
        got.unwrap_or_else(|_| panic!("after {keys:?}, no {left:?} on:\n{}", self.screen()))
    }

    /// Looks at the terminal from here on, for `draws`; `can`: whether it draws.
    pub fn watch(&mut self, size: (u16, u16), can: bool) {
        self.terminal.term_images(can).unwrap();
        let (cols, rows) = size;
        let attach = self.terminal.attach(self.id, Size { cols, rows });
        self.rt.block_on(attach).unwrap();
    }

    /// The screen, column for column.
    pub fn raw(&self) -> String {
        self.rt.block_on(self.terminal.dump(self.id)).unwrap()
    }

    /// The screen as it is, each run of spaces as one: a column moves, words don't.
    pub fn screen(&self) -> String {
        let text = self.raw();
        let line = |l: &str| l.split_whitespace().collect::<Vec<_>>().join(" ");
        text.lines().map(line).collect::<Vec<_>>().join("\n")
    }

    /// Presses `keys`, as one read of the terminal.
    pub fn keys(&self, keys: &str) {
        self.terminal
            .input(self.id, keys.as_bytes().to_vec())
            .unwrap();
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        self.terminal.resize(self.id, Size { cols, rows }).unwrap();
    }

    /// Presses `keys` and waits for a screen with every one of `want`.
    #[track_caller]
    pub fn press(&self, keys: &str, want: &[&str]) -> String {
        self.keys(keys);
        self.until(&format!("{keys:?}"), |s| want.iter().all(|w| s.contains(w)))
            .unwrap_or_else(|s| panic!("after {keys:?}, no {want:?} on:\n{s}"))
    }

    #[track_caller]
    pub fn sees(&self, want: &[&str]) -> String {
        self.press("", want)
    }

    /// Presses `keys` and waits until none of `gone` is on the screen.
    #[track_caller]
    pub fn leaves(&self, keys: &str, gone: &[&str]) -> String {
        self.keys(keys);
        self.until(keys, |s| !gone.iter().any(|w| s.contains(w)))
            .unwrap_or_else(|s| panic!("after {keys:?}, still one of {gone:?} on:\n{s}"))
    }

    fn until(&self, _what: &str, ready: impl Fn(&str) -> bool) -> Result<String, String> {
        let since = Instant::now();
        loop {
            let screen = self.screen();
            if ready(&screen) {
                return Ok(screen);
            }
            if since.elapsed() > Duration::from_secs(20) {
                return Err(screen);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Setup {
    /// Kills the daemons with their sessions, and deletes the folder.
    fn drop(&mut self) {
        crate::common::stop_daemon(&self.dir);
    }
}

/// The folder a test's daemon lives in, to set up before the TUI opens.
pub struct Setup {
    pub dir: PathBuf,
    pub repo: PathBuf,
}

impl Setup {
    pub fn valk(&self, args: &[&str]) -> String {
        let ran = self.run(args);
        assert!(ran.status.success(), "{args:?}: {ran:?}");
        String::from_utf8(ran.stdout).unwrap()
    }

    /// `valk` as an agent runs it, whoever runs the tests: what it files is a
    /// proposal, where a person's own is accepted as it is.
    pub fn run(&self, args: &[&str]) -> Output {
        let mut cmd = self.command(ON, Path::new("/bin/sh"));
        // An agent is told by what its process was started as.
        std::os::unix::process::CommandExt::arg0(&mut cmd, "claude");
        cmd.args(["-c", "\"$@\"; exit $?", "claude", BIN]);
        cmd.args(args).output().unwrap()
    }

    /// Waits until the daemon's list of sessions to bring back has `name`.
    pub fn saved(&self, name: &str) {
        let since = Instant::now();
        while !self.has_saved(name) {
            assert!(
                since.elapsed() < Duration::from_secs(20),
                "{name} not saved"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Whether the daemon's list of sessions to bring back has `name`. The file it's
    /// written to first, `restore-….json.tmp-<pid>`, isn't the list yet.
    pub fn has_saved(&self, name: &str) -> bool {
        let state = self.dir.join("state/valkyrie");
        std::fs::read_dir(&state).unwrap().flatten().any(|f| {
            let file = f.file_name().to_string_lossy().into_owned();
            file.starts_with("restore")
                && file.ends_with(".json")
                && std::fs::read_to_string(f.path()).is_ok_and(|t| t.contains(name))
        })
    }

    /// The gigabytes free of a 1000 GB disk, from the daemon's next look.
    pub fn disk(&self, free: u64) {
        let gb = 1_000_000_000;
        let text = format!("{} {}", free * gb, 1000 * gb);
        std::fs::write(self.dir.join("disk"), text).unwrap();
    }

    /// The gigabytes of memory free, of 32.
    pub fn memory(&self, free: u64) {
        let kb = 1_000_000;
        let text = format!("MemTotal: {} kB\nMemAvailable: {} kB\n", 32 * kb, free * kb);
        std::fs::write(self.dir.join("meminfo"), text).unwrap();
    }

    fn command(&self, socket: &str, program: &Path) -> Command {
        let mut cmd = crate::common::outside_session(program);
        cmd.current_dir(&self.repo)
            .stdin(std::process::Stdio::null())
            .env("VALK_SOCKET", self.dir.join(socket));
        for (key, value) in self.env() {
            cmd.env(key, value);
        }
        // A state folder is one daemon's.
        if socket != ON {
            cmd.env("XDG_STATE_HOME", self.dir.join("term-state"));
            // Its own look at the pull requests would type a merge's news into the
            // TUI when an agent runs the tests (backlog #645).
            cmd.env("VALK_PRS_EVERY_MS", "86400000");
        }
        cmd
    }

    fn env(&self) -> Vec<(String, String)> {
        let path = std::env::var("PATH").unwrap_or_default();
        let at = |d: &str| self.dir.join(d).display().to_string();
        [
            ("PATH", format!("{}:{path}", at("bin"))),
            ("XDG_STATE_HOME", at("state")),
            ("XDG_CONFIG_HOME", at("config")),
            ("CLAUDE_CONFIG_DIR", at("claude")),
            ("CODEX_HOME", at("codex")),
            ("VALK_FOLLOW_MAIN", "off".into()),
            ("VALK_JOBS_EVERY_MS", "50".into()),
            ("VALK_PRS_EVERY_MS", "300".into()),
            ("VALK_DISK_FREE", at("disk")),
            ("VALK_MEMINFO", at("meminfo")),
            ("SHELL", "/bin/sh".into()),
            ("EDITOR", at("bin/ed")),
            ("VISUAL", at("bin/ed")),
            // Empty, and gone with the rest.
            ("HOME", at("home")),
        ]
        .map(|(k, v)| (k.to_owned(), v))
        .into()
    }

    /// The TUI, as the terminal's session. It isn't told it is in one.
    fn spec(&self, (cols, rows): (u16, u16), how: &str) -> SpawnSpec {
        let (vars, args) = how.split_once('|').unwrap_or((how, ""));
        let vars = match vars {
            "" => String::new(),
            vars => format!("export {vars}; "),
        };
        let line = format!(
            "for v in $(env | grep -o '^VALK_[A-Z_]*'); do unset $v; done; \
             export VALK_FOLLOW_MAIN=off VALK_SOCKET={}; {vars}exec {BIN} {args}",
            self.dir.join(ON).display()
        );
        let env = self.env();
        SpawnSpec {
            command: ["sh", "-c", &line].map(str::to_owned).into(),
            cwd: Some(self.repo.clone()),
            env: env.into_iter().map(|(k, v)| (k, Some(v))).collect(),
            size: Size { cols, rows },
            ..Default::default()
        }
    }

    pub fn program(&self, name: &str, body: &str) {
        let path = self.dir.join("bin").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(path, mode).unwrap();
    }

    pub fn git(&self, args: &[&str]) {
        let status = crate::common::outside_session("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(&self.repo)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
}

/// Waits until what `read` gives is `ready`: a file or the daemon's own answer, which
/// may follow the screen.
#[track_caller]
pub fn comes(read: impl Fn() -> String, ready: impl Fn(&str) -> bool) {
    let since = Instant::now();
    loop {
        let got = read();
        if ready(&got) {
            return;
        }
        assert!(since.elapsed() < Duration::from_secs(20), "still:\n{got}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Kills the daemon on the socket `which` of `dir`, and waits until it's gone.
pub fn kill_daemon(dir: &Path, which: &str) {
    let within = format!("{}/", dir.display());
    for pid in std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok())
    {
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let cmdline = String::from_utf8_lossy(&cmdline);
        if cmdline.contains(&within) && cmdline.contains("daemon") && cmdline.contains(which) {
            let _ = Command::new("kill")
                .args(["-KILL", "--", &format!("-{pid}")])
                .status();
        }
    }
    // A dying daemon's socket takes connections until the very end, after its
    // command line is gone, and `valk` then says it's an older daemon.
    let refuses = || std::os::unix::net::UnixStream::connect(dir.join(which)).is_err();
    comes(
        || format!("refuses: {}", refuses()),
        |s| s == "refuses: true",
    );
}

/// The start of a fake agent's script: waits until the daemon lists its session, as
/// a hook sent sooner is lost (backlog #440).
pub fn listed() -> String {
    format!("until {BIN} ls | grep -q \"^ *$VALK_SESSION \"; do sleep 0.05; done\n")
}

/// A session called `name` whose agent said each of `events` through its hooks.
pub fn agent(s: &Setup, name: &str, events: &[&str]) {
    let hooks: String = events
        .iter()
        .map(|e| format!("printf '%s\\n' '{e}' | {} hook claude\n", BIN))
        .collect();
    s.program(
        &format!("{name}/claude"),
        &format!("{}{hooks}echo '{name} here'\nexec cat\n", listed()),
    );
    let program = s.dir.join("bin").join(name).join("claude");
    s.valk(&["new", "--name", name, "--", program.to_str().unwrap()]);
}

pub const PROMPT: &str =
    r#"{"hook_event_name":"UserPromptSubmit","session_id":"c1","prompt":"fix the login page"}"#;
pub const ASKS: &str = r#"{"hook_event_name":"PermissionRequest","session_id":"c1","tool_name":"Bash","tool_input":{"command":"rm -r build"}}"#;
pub const DONE: &str = r#"{"hook_event_name":"Stop","session_id":"c1","last_assistant_message":"The login page works again."}"#;

/// Two items and a decision to review, a doc, and four sessions: one that asks, one
/// at work, one that finished and a plain shell.
pub fn busy(s: &Setup) {
    s.valk(&[
        "todo",
        "add",
        "-k",
        "bug",
        "The login page is blank",
        "--body",
        "On Safari.",
    ]);
    s.valk(&[
        "todo",
        "add",
        "-k",
        "feature",
        "Export to CSV",
        "--body",
        "From the report.",
    ]);
    s.valk(&[
        "doc",
        "write",
        "Rollout plan",
        "-k",
        "plan",
        "Ship the canary first.",
    ]);
    s.valk(&[
        "decide",
        "--kind",
        "gotcha",
        "Clear the cache first",
        "Else the old page shows.",
    ]);
    agent(s, "asker", &[PROMPT, ASKS]);
    agent(s, "worker", &[PROMPT]);
    agent(s, "finished", &[PROMPT, DONE]);
    s.valk(&["new", "--name", "plain", "--", "sh"]);
    // They've said all of it once they print their name.
    for (id, name) in [("1", "asker"), ("2", "worker"), ("3", "finished")] {
        comes(
            || s.valk(&["dump", id]),
            |d| d.contains(&format!("{name} here")),
        );
    }
}
