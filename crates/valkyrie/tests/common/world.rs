//! A throwaway Valkyrie with its two kinds of caller: the user at a terminal of
//! their own, and an agent in a session. Each runs shell lines, one at a time, and
//! hands back what they printed. Nothing here reaches the real daemon, a model, or
//! the desktop: the programs `valk` would run for that are stand-ins.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_valk");

/// Runs `$1/1.sh`, `$1/2.sh`… as each is ready, until `$1` is gone.
const LOOP: &str = r#"n=1
while [ -d "$1" ]; do
  if [ -e "$1/$n.sh" ]; then
    sh "$1/$n.sh" > "$1/$n.out" 2> "$1/$n.err" < /dev/null
    echo $? > "$1/$n.tmp"; mv "$1/$n.tmp" "$1/$n.code"
    n=$((n+1))
  else sleep 0.02; fi
done
"#;

pub struct World {
    pub dir: PathBuf,
    /// The git checkout both callers stand in.
    pub repo: PathBuf,
    human: Caller,
    agent: Caller,
    /// Whether the agent's session is up.
    started: AtomicBool,
}

struct Caller {
    dir: PathBuf,
    ran: AtomicU32,
}

#[derive(Debug)]
pub struct Ran {
    pub out: String,
    pub err: String,
    pub code: i32,
}

impl Ran {
    /// What it printed, having succeeded.
    #[track_caller]
    pub fn ok(self) -> String {
        assert_eq!(self.code, 0, "{self:?}");
        self.out
    }

    /// What it said, having refused.
    #[track_caller]
    pub fn refused(self) -> String {
        assert!(self.code != 0 && self.out.is_empty(), "{self:?}");
        self.err
    }
}

impl World {
    /// `None` without `script`, which gives the user their terminal.
    pub fn new(name: &str) -> Option<World> {
        // Its web server would take the port the user's own listens on.
        World::with(name, "web_server = off\n", true)
    }

    /// One whose daemon runs the web app on `addr`: only the daemon on the default
    /// socket does, so this one's is there, under the world's own state folder.
    pub fn web(name: &str, addr: &str) -> Option<World> {
        let settings = format!("web_server = on\nweb_listen = {addr}\n");
        World::with(name, &settings, false)
    }

    fn with(name: &str, settings: &str, own_socket: bool) -> Option<World> {
        if Command::new("script").arg("--version").output().is_err() {
            eprintln!("skipped: needs util-linux script for a human's terminal");
            return None;
        }
        let dir = std::env::temp_dir().join(format!("valk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let caller = |who: &str| Caller {
            dir: dir.join(who),
            ran: AtomicU32::new(0),
        };
        let w = World {
            repo: dir.join("repo"),
            human: caller("human"),
            agent: caller("agent"),
            started: AtomicBool::new(false),
            dir,
        };
        for d in ["bin", "repo", "run", "human", "agent", "config/valkyrie"] {
            std::fs::create_dir_all(w.dir.join(d)).unwrap();
        }
        chmod(&w.dir.join("run"), 0o700);
        std::fs::write(w.dir.join("config/valkyrie/settings.toml"), settings).unwrap();
        std::os::unix::fs::symlink(BIN, w.dir.join("bin/valk")).unwrap();
        std::fs::write(w.dir.join("loop.sh"), LOOP).unwrap();
        // An agent is known by its program's name.
        // Asked to print (`-p`), it answers as the model does and ends.
        w.program(
            "claude",
            &format!(
                "case \" $* \" in *' -p '*) cat {}/answer; exit;; esac\nset -- {}\n{LOOP}",
                w.dir.display(),
                w.agent.dir.display()
            ),
        );
        // The small model: keeps what it was asked, answers with what the test said.
        w.program(
            "model",
            &format!("cat >> {0}/asked\ncat {0}/answer\n", w.dir.display()),
        );
        // Sounds, notices, a browser, services: noted, not done.
        for quiet in [
            "notify-send",
            "xdg-open",
            "open",
            "systemctl",
            "loginctl",
            "pw-play",
            "paplay",
            "aplay",
            "afplay",
        ] {
            let calls = w.dir.join("calls");
            let note = format!("echo {quiet} \"$@\" >> {}\n", calls.display());
            w.program(quiet, &note);
        }
        // The network's: not here.
        for gone in ["gh", "tailscale", "ssh", "curl"] {
            w.program(gone, "exit 1\n");
        }
        w.git(&["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(w.repo.join("src")).unwrap();
        std::fs::write(w.repo.join("src/lib.rs"), "// lib\n").unwrap();
        w.commit("first");

        let (line, _go) = super::after_setsid(&format!(
            "sh {} {}",
            w.dir.join("loop.sh").display(),
            w.human.dir.display()
        ));
        let mut cmd = super::outside_session("setsid");
        cmd.args(["-f", "script", "-qec", &line, "/dev/null"])
            .current_dir(&w.repo)
            .env("PATH", w.path())
            .env("XDG_STATE_HOME", w.dir.join("state"))
            .env("XDG_CONFIG_HOME", w.dir.join("config"))
            .env("CLAUDE_CONFIG_DIR", w.dir.join("claude"))
            .env("CODEX_HOME", w.dir.join("codex"))
            .env("VALK_FOLLOW_MAIN", "off")
            .env("VALK_JOBS_EVERY_MS", "50")
            .env("VALK_EXTRACTOR", w.dir.join("bin/model"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if own_socket {
            cmd.env("VALK_SOCKET", w.dir.join("run/v.sock"));
        }
        for key in ["SSH_CONNECTION", "SSH_TTY"] {
            cmd.env_remove(key);
        }
        assert!(cmd.status().unwrap().success());
        Some(w)
    }

    /// Runs `line` as the user would, at a terminal outside every session.
    pub fn human(&self, line: &str) -> Ran {
        self.run(&self.human, line)
    }

    /// Runs `line` as an agent: session 1, started on first use.
    pub fn agent(&self, line: &str) -> Ran {
        if !self.started.swap(true, Ordering::Relaxed) {
            let id = self.human("valk new --name helper -- claude").ok();
            assert_eq!(id.trim(), "1", "the agent's is the first session");
        }
        self.run(&self.agent, line)
    }

    /// Starts the agent as a chat instead, before its first line: session 1.
    pub fn chat(&self) {
        self.human("valk ls").ok();
        let spec = valkyrie_proto::SpawnSpec {
            command: vec!["claude".into()],
            env: vec![("PATH".into(), Some(self.path()))],
            cwd: Some(self.repo.clone()),
            name: Some("trip plans".into()),
            size: valkyrie_proto::Size { cols: 80, rows: 24 },
            kind: valkyrie_proto::SessionKind::Chat,
            ..Default::default()
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        let info = rt.block_on(async {
            let socket = self.dir.join("run/v.sock");
            let (client, _pushes) = valkyrie_proto::client::Client::connect(&socket)
                .await
                .unwrap();
            client.spawn(spec).await.unwrap()
        });
        assert_eq!(info.id, 1, "the agent's is the first session");
        self.started.store(true, Ordering::Relaxed);
    }

    fn run(&self, who: &Caller, line: &str) -> Ran {
        let n = who.ran.fetch_add(1, Ordering::Relaxed) + 1;
        let file = |ext: &str| who.dir.join(format!("{n}.{ext}"));
        std::fs::write(file("new"), format!("{line}\n")).unwrap();
        std::fs::rename(file("new"), file("sh")).unwrap();
        let since = Instant::now();
        while !file("code").exists() {
            assert!(since.elapsed() < Duration::from_secs(60), "hung: {line}");
            std::thread::sleep(Duration::from_millis(10));
        }
        let read = |ext| std::fs::read_to_string(file(ext)).unwrap();
        Ran {
            out: read("out"),
            err: read("err"),
            code: read("code").trim().parse().unwrap(),
        }
    }

    /// Asks `ask` until its output has `want`.
    #[track_caller]
    pub fn until(&self, ask: &str, want: &str) -> String {
        let since = Instant::now();
        loop {
            let ran = self.human(ask);
            if ran.out.contains(want) {
                return ran.out;
            }
            assert!(
                since.elapsed() < Duration::from_secs(30),
                "{ask} never said {want:?}: {ran:?}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// A program both callers find before any real one.
    pub fn program(&self, name: &str, body: &str) {
        let path = self.dir.join("bin").join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
        chmod(&path, 0o755);
    }

    /// What the model says next.
    pub fn answer(&self, text: &str) {
        std::fs::write(self.dir.join("answer"), text).unwrap();
    }

    /// Everything the model was asked so far.
    pub fn asked(&self) -> String {
        std::fs::read_to_string(self.dir.join("asked")).unwrap_or_default()
    }

    pub fn commit(&self, message: &str) {
        self.git(&["add", "."]);
        self.git(&["commit", "-qm", message]);
    }

    fn git(&self, args: &[&str]) {
        let status = super::outside_session("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(&self.repo)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn path(&self) -> String {
        let path = std::env::var("PATH").unwrap_or_default();
        format!("{}:{path}", self.dir.join("bin").display())
    }
}

fn chmod(path: &Path, mode: u32) {
    let mode = std::os::unix::fs::PermissionsExt::from_mode(mode);
    std::fs::set_permissions(path, mode).unwrap();
}

impl Drop for World {
    /// Ends the daemon and its sessions; the callers' loops end with the folder.
    fn drop(&mut self) {
        let dir = self.dir.display().to_string();
        let pids = std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok());
        for pid in pids {
            let ours = std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| {
                let c = String::from_utf8_lossy(&c);
                c.contains(&dir) && c.contains("daemon")
            });
            if ours {
                let _ = Command::new("kill")
                    .args(["-KILL", "--", &format!("-{pid}")])
                    .status();
            }
        }
        // What's still ending may make its folder once more, so look again.
        for _ in 0..3 {
            let _ = std::fs::remove_dir_all(&self.dir);
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
