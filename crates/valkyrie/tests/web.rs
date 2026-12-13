//! The web server a `--web ADDR` daemon keeps, with the real binary (backlog
//! #400): a killed daemon's server goes with it, so the next daemon on the same
//! socket and address serves the app from its own binary.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_valk");

/// Kills everything started on the scratch dir, whatever the test did.
struct Scratch {
    dir: PathBuf,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let dir = self.dir.to_str().unwrap().to_owned();
        for pid in pids() {
            if cmdline(pid).contains(&dir) {
                let _ = Command::new("kill")
                    .args(["-KILL", &pid.to_string()])
                    .status();
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn pids() -> Vec<u32> {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .collect()
}

fn cmdline(pid: u32) -> String {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .map(|c| String::from_utf8_lossy(&c).replace('\0', " "))
        .unwrap_or_default()
}

/// Running, not gone or a zombie waiting to be reaped.
fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        let state = stat.rsplit_once(") ").map(|(_, rest)| rest.chars().next());
        !matches!(state, Some(Some('Z' | 'X')) | None)
    })
}

fn parent(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(") ")?.1.split(' ').nth(1)?.parse().ok()
}

/// The `valk web --managed` the daemon `daemon` started, once it has.
fn web_of(daemon: u32, within: Duration) -> Option<u32> {
    let start = Instant::now();
    while start.elapsed() < within {
        let web = pids().into_iter().find(|&p| {
            parent(p) == Some(daemon) && alive(p) && cmdline(p).contains(" web --managed")
        });
        if web.is_some() {
            return web;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
}

fn daemon(dir: &Path, port: u16) -> Child {
    Command::new(BIN)
        .arg("--socket")
        .arg(dir.join("d.sock"))
        .args(["daemon", "--dev", "--web", &format!("127.0.0.1:{port}")])
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env_remove("VALK_SESSION")
        .env_remove("VALK_CONTEXT")
        .env_remove("VALK_SESSION_HOOKS")
        .env_remove("VALK_SOCKET")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the daemon")
}

#[test]
fn a_killed_daemons_web_server_goes_with_it_and_the_next_daemon_serves() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = std::env::temp_dir().join(format!("valk-w400-{}", std::process::id()));
    let _scratch = Scratch { dir: dir.clone() };
    for sub in ["state", "config"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    for private in [&dir, &dir.join("state")] {
        std::fs::set_permissions(private, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();

    let mut first = daemon(&dir, port);
    let old_web = web_of(first.id(), Duration::from_secs(20)).expect("the first daemon's web");

    // `kill <daemon pid>`, then the next daemon the same way, before an orphan
    // would have given up on its own.
    let _ = Command::new("kill").arg(first.id().to_string()).status();
    first.wait().unwrap();
    let mut second = daemon(&dir, port);

    let start = Instant::now();
    while alive(old_web) && start.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        !alive(old_web),
        "the killed daemon's valk web (pid {old_web}) still runs, holding port {port}"
    );
    let new_web = web_of(second.id(), Duration::from_secs(15));
    let _ = second.kill();
    let _ = second.wait();
    assert!(
        new_web.is_some(),
        "the next daemon started no valk web of its own on port {port}"
    );
}
