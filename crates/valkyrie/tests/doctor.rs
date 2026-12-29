//! `valk doctor` with the real binary (backlog #373), against a throwaway daemon
//! and state folder with faults planted in it.
#![cfg(target_os = "linux")]

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_valk");

/// A state folder and socket of its own; its daemon stops with it.
struct World {
    dir: PathBuf,
    socket: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        let dir = std::env::temp_dir().join(format!("vdr-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("claude")).unwrap();
        let dir = dir.canonicalize().unwrap();
        let socket = dir.join("run/v.sock");
        World { dir, socket }
    }

    fn valk(&self, args: &[&str]) -> Command {
        let mut cmd = common::outside_session(BIN);
        cmd.arg("--socket")
            .arg(&self.socket)
            .args(args)
            .current_dir(&self.dir)
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("XDG_CONFIG_HOME", self.dir.join("config"))
            // The hooks it may write: this folder's, never the user's.
            .env("CLAUDE_CONFIG_DIR", self.dir.join("claude"))
            .env("CODEX_HOME", self.dir.join("codex"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.dir.join("bin").display()),
            );
        cmd
    }

    /// A socket nothing listens on, last touched two hours ago.
    fn dead_socket(&self) -> PathBuf {
        let run = self.dir.join("state/valkyrie/run");
        std::fs::create_dir_all(&run).unwrap();
        let path = run.join("Old.sock");
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        let touched = Command::new("touch")
            .args(["-d", "2 hours ago"])
            .arg(&path)
            .status();
        assert!(touched.unwrap().success());
        path
    }
}

impl Drop for World {
    fn drop(&mut self) {
        common::stop_daemon(&self.dir);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn said(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
}

/// The finding whose title has `title` in `doctor --json`'s output.
fn finding(out: &Output, title: &str) -> Option<serde_json::Value> {
    let all: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    let found = all["findings"].as_array().unwrap().iter();
    found
        .into_iter()
        .find(|f| f["title"].as_str().unwrap().contains(title))
        .cloned()
}

#[test]
fn looks_without_a_daemon_and_never_starts_one() {
    let w = World::new("down");
    let dead = w.dead_socket();
    let out = w.valk(&["doctor", "--json"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    assert_eq!(
        finding(&out, "no daemon is running").unwrap()["problem"],
        false
    );
    let found = finding(&out, "1 dead socket").unwrap();
    assert_eq!(found["lines"][0], dead.to_str().unwrap());
    assert!(dead.exists(), "looking deleted it");
    assert!(!w.socket.exists(), "it started a daemon");
}

#[test]
fn finds_planted_faults_and_fixes_the_safe_ones_for_the_user_only() {
    if Command::new("script").arg("--version").output().is_err() {
        eprintln!("skipped: needs util-linux script for a human's terminal");
        return;
    }
    let w = World::new("up");
    let ls = w.valk(&["ls"]).output().unwrap();
    assert!(ls.status.success(), "{}", said(&ls));
    let dead = w.dead_socket();
    // The daemon wrote its own hooks as it started: another valk's now.
    let settings = w.dir.join("claude/settings.json");
    let ours = std::fs::read_to_string(&settings).unwrap();
    assert!(ours.contains(BIN), "{ours}");
    let gone = "/nowhere/valk";
    std::fs::write(&settings, ours.replace(BIN, gone)).unwrap();
    // Two valks on PATH, neither the daemon's.
    std::fs::create_dir_all(w.dir.join("bin")).unwrap();
    std::fs::copy("/bin/true", w.dir.join("bin/valk")).unwrap();

    let out = w.valk(&["doctor", "--json"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    assert!(finding(&out, "1 dead socket").is_some(), "{}", said(&out));
    let hooks = finding(&out, "Claude Code's hooks run another valk").unwrap();
    assert!(
        hooks["lines"][0].as_str().unwrap().contains("gone"),
        "{hooks}"
    );
    assert!(finding(&out, "your shell and the daemon").is_some());
    assert!(finding(&out, "no daemon").is_none());
    // Its own daemon isn't a stray, nor any this young.
    let text = said(&out);
    assert!(!text.contains(w.socket.to_str().unwrap()), "{text}");

    // An agent may look, not fix.
    let asked = {
        let agent = w.dir.join("claude-bin/claude");
        std::fs::create_dir_all(agent.parent().unwrap()).unwrap();
        std::fs::copy("/bin/sh", &agent).unwrap();
        let line = format!(
            "'{BIN}' --socket '{}' doctor --fix; exit $?",
            w.socket.display()
        );
        let like = w.valk(&[]);
        let mut cmd = Command::new(agent);
        cmd.env_clear().args(["-c", &line]);
        cmd.envs(like.get_envs().filter_map(|(k, v)| Some((k, v?))));
        // So a coverage run counts it, and doesn't leave its profile here.
        if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
            cmd.env("LLVM_PROFILE_FILE", profile);
        }
        cmd.output().unwrap()
    };
    assert!(!asked.status.success());
    assert!(
        said(&asked).contains("is for the user, not claude"),
        "{}",
        said(&asked)
    );
    assert!(dead.exists());

    let done = w.dir.join("done");
    let line = format!(
        "'{BIN}' --socket '{}' doctor --fix > '{d}.part' 2>&1; mv '{d}.part' '{d}'",
        w.socket.display(),
        d = done.display()
    );
    let (line, gate) = common::after_setsid(&line);
    let like = w.valk(&[]);
    let started = common::outside_session("setsid")
        .args(["-f", "script", "-qec", &line, "/dev/null"])
        .envs(like.get_envs().filter_map(|(k, v)| Some((k, v?))))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .status();
    assert!(started.unwrap().success());
    drop(gate);
    let text = wait_for(&done);
    assert!(text.contains("✓ deleted the dead socket"), "{text}");
    assert!(text.contains("✓ pointed Claude Code's hooks at"), "{text}");
    assert!(!text.contains("■ 1 dead socket"), "{text}");
    assert!(!dead.exists());
    let fixed = std::fs::read_to_string(&settings).unwrap();
    assert!(fixed.contains(BIN) && !fixed.contains(gone), "{fixed}");
}

fn wait_for(path: &Path) -> String {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(30) {
        if let Ok(text) = std::fs::read_to_string(path) {
            return text;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("{} never written", path.display());
}
