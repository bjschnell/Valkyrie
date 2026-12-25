//! `valk --remote HOST` with the real binary at both ends, over a stand-in for
//! `ssh` that runs its command here, in the other machine's folders.
#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_valk");

/// This machine and `box`, whose daemon runs until the test ends.
struct Two {
    dir: PathBuf,
    daemon: Child,
}

impl Drop for Two {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn script(at: &Path, text: &str) {
    std::fs::write(at, format!("#!/bin/sh\n{text}\n")).unwrap();
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Two {
    /// `name`: short, as macOS's temp folder leaves a socket's path about 50 bytes.
    fn new(name: &str) -> Two {
        let dir = std::env::temp_dir().join(format!("v{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["here", "bin", "box/bin", "box/run"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        for private in ["here", "box", "box/run"] {
            let private = dir.join(private);
            std::fs::set_permissions(private, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let (there, socket) = (dir.join("box"), dir.join("box/run/d.sock"));
        // `sshd` gives the last word to the login shell, with that machine's PATH.
        script(
            &dir.join("bin/ssh"),
            &format!(
                "echo \"$*\" >> '{0}/ssh.log'\n\
                 [ -e '{0}/down' ] && {{ echo 'ssh: connect to host box: No route to host' >&2; exit 255; }}\n\
                 for last; do :; done\n\
                 export XDG_STATE_HOME='{1}' XDG_CONFIG_HOME='{1}' PATH=\"{1}/bin:$PATH\"\n\
                 exec sh -c \"$last\"",
                dir.display(),
                there.display()
            ),
        );
        script(
            &there.join("bin/valk"),
            &format!("exec '{BIN}' --socket '{}' \"$@\"", socket.display()),
        );
        let daemon = common::outside_session(BIN)
            .arg("--socket")
            .arg(&socket)
            .args(["daemon", "--dev"])
            .env("XDG_STATE_HOME", &there)
            .env("XDG_CONFIG_HOME", &there)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let two = Two { dir, daemon };
        let deadline = Instant::now() + Duration::from_secs(10);
        while !socket.exists() {
            assert!(Instant::now() < deadline, "box's daemon never bound");
            std::thread::sleep(Duration::from_millis(20));
        }
        two
    }

    /// `valk` on this machine, whose own daemon doesn't run.
    fn valk(&self, args: &[&str]) -> Output {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let bins = std::iter::once(self.dir.join("bin")).chain(std::env::split_paths(&path));
        let mut cmd: Command = common::outside_session(BIN);
        cmd.args(args)
            .env("PATH", std::env::join_paths(bins).unwrap())
            .env("XDG_STATE_HOME", self.dir.join("here"))
            .env("XDG_CONFIG_HOME", self.dir.join("here"))
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    #[track_caller]
    fn ok(&self, args: &[&str]) -> String {
        let out = self.valk(args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    #[track_caller]
    fn fails(&self, args: &[&str]) -> String {
        let out = self.valk(args);
        assert!(!out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stderr).unwrap()
    }

    fn ssh_calls(&self) -> Vec<String> {
        let log = std::fs::read_to_string(self.dir.join("ssh.log")).unwrap_or_default();
        log.lines().map(str::to_owned).collect()
    }
}

#[test]
fn the_session_commands_run_against_the_other_machine() {
    let two = Two::new("ra");
    let cwd = two.dir.to_str().unwrap();
    two.ok(&[
        "--remote",
        "box",
        "new",
        "--name",
        "over-there",
        "--cwd",
        cwd,
        "--",
        "sh",
        "-c",
        "echo said over there; exec sleep 60",
    ]);
    assert!(two.ok(&["--remote", "me@box", "ls"]).contains("over-there"));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !two
        .ok(&["--remote", "box", "dump", "1"])
        .contains("said over there")
    {
        assert!(Instant::now() < deadline, "its screen never came");
        std::thread::sleep(Duration::from_millis(50));
    }
    two.ok(&["--remote", "box", "kill", "1"]);
    let calls = two.ssh_calls();
    assert!(
        calls.iter().all(|c| c.contains(" valk bridge")),
        "{calls:?}"
    );
    assert!(
        calls.iter().any(|c| c.contains(" me@box sh -c ")),
        "{calls:?}"
    );
    // Nothing started here, and each command took its socket along.
    let run = std::fs::read_dir(two.dir.join("here/valkyrie/run")).unwrap();
    let left: Vec<_> = run.map(|e| e.unwrap().file_name()).collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn what_needs_the_other_machines_disk_or_a_plain_host_is_refused_before_ssh() {
    let two = Two::new("rn");
    let err = two.fails(&["--remote", "box", "decisions"]);
    assert!(err.contains("`ssh box valk …`"), "{err}");
    let err = two.fails(&["--remote=-oProxyCommand=sh", "ls"]);
    assert!(err.contains("a host can't start with -"), "{err}");
    assert_eq!(two.ssh_calls(), [""; 0]);
}

#[test]
fn a_host_out_of_reach_says_what_ssh_said() {
    let two = Two::new("rd");
    std::fs::write(two.dir.join("down"), "").unwrap();
    let err = two.fails(&["--remote", "box", "ls"]);
    assert!(
        err.contains("couldn't reach valk on box: ssh: connect to host box: No route to host"),
        "{err}"
    );
}

#[test]
fn the_hosts_are_listed_with_a_port_each() {
    let two = Two::new("rh");
    assert!(two.ok(&["remote", "ls"]).starts_with("no hosts yet"));
    let added = two.ok(&["remote", "add", "box"]);
    assert_eq!(
        added,
        "box: `valk --remote box`, or its web app on http://127.0.0.1:8791\n"
    );
    two.ok(&["remote", "add", "me@other"]);
    assert_eq!(
        two.ok(&["remote", "ls"]),
        "box  (web app on http://127.0.0.1:8791)\nme@other  (web app on http://127.0.0.1:8792)\n"
    );
    assert_eq!(two.ok(&["remote", "rm", "box"]), "removed box\n");
    let err = two.fails(&["remote", "rm", "box"]);
    assert!(err.contains("box isn't one of your hosts"), "{err}");
}
