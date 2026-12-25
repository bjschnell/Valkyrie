//! `valk setup service` at a terminal, with stand-ins for the service manager.
#![cfg(target_os = "linux")]

mod common;

use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::process::Stdio;

const BIN: &str = env!("CARGO_BIN_EXE_valk");

/// Turning linger on is the user's call: asked at a terminal, done only on a yes.
#[test]
fn linger_is_turned_on_only_when_the_user_says_so() {
    for (answer, linger) in [("y", true), ("n", false), ("", false)] {
        let dir = std::env::temp_dir().join(format!("vl{answer}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        for program in ["systemctl", "loginctl"] {
            let at = dir.join("bin").join(program);
            let log = dir.join("calls");
            let text = format!("#!/bin/sh\necho \"${{0##*/}} $*\" >> '{}'\n", log.display());
            std::fs::write(&at, text).unwrap();
            std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // `script` gives it a terminal; only then does valk lose the real PATH.
        let line = format!(
            "env PATH='{0}/bin' '{BIN}' --socket '{0}/d.sock' setup service",
            dir.display()
        );
        let mut child = common::outside_session("script")
            .args(["-qec", &line, "/dev/null"])
            .env("SHELL", "/bin/sh")
            .env("USER", "nobody-here")
            .env("XDG_STATE_HOME", &dir)
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{answer}").unwrap();
        let out = child.wait_with_output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{said}");
        assert!(said.contains("Turn it on now"), "{said}");
        let calls = std::fs::read_to_string(dir.join("calls")).unwrap();
        assert_eq!(calls.contains("loginctl enable-linger"), linger, "{calls}");
        assert_eq!(said.contains("linger is on"), linger, "{said}");
        assert_eq!(said.contains("warning: linger is off"), !linger, "{said}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
