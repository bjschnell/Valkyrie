//! The web server a `--web ADDR` daemon keeps, with the real binary (backlog
//! #400): a killed daemon's server goes with it, so the next daemon on the same
//! socket and address serves the app from its own binary.
#![cfg(target_os = "linux")]

mod common;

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
    // `bin` first: a test's stand-in for programs the web server runs.
    let path = std::env::join_paths(
        std::iter::once(dir.join("bin")).chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        )),
    )
    .unwrap();
    common::outside_session(BIN)
        .arg("--socket")
        .arg(dir.join("d.sock"))
        .args(["daemon", "--dev", "--web", &format!("127.0.0.1:{port}")])
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("PATH", path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the daemon")
}

/// A scratch dir for one test, and a free port for its daemons' web server.
fn scratch(name: &str) -> (Scratch, u16) {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = std::env::temp_dir().join(format!("valk-{name}-{}", std::process::id()));
    for sub in ["state", "config", "bin"] {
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
    (Scratch { dir }, port)
}

/// Waits up to `within` for `pid` to stop running.
fn gone(pid: u32, within: Duration) -> bool {
    let start = Instant::now();
    while alive(pid) && start.elapsed() < within {
        std::thread::sleep(Duration::from_millis(100));
    }
    !alive(pid)
}

#[test]
fn a_killed_daemons_web_server_goes_with_it_and_the_next_daemon_serves() {
    let (scratch, port) = scratch("w400");
    let dir = scratch.dir.clone();

    let mut first = daemon(&dir, port);
    let old_web = web_of(first.id(), Duration::from_secs(20)).expect("the first daemon's web");

    // `kill <daemon pid>`, then the next daemon the same way, before an orphan
    // would have given up on its own.
    let _ = Command::new("kill").arg(first.id().to_string()).status();
    first.wait().unwrap();
    let mut second = daemon(&dir, port);

    assert!(
        gone(old_web, Duration::from_secs(8)),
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

/// Backlog #421: the daemon killed while its server is still starting up (on a
/// loaded CI runner, a few hundred milliseconds after the spawn). The server
/// mustn't take whoever adopted it for its daemon, or the next daemon on the
/// socket answers its looks and it keeps the port. A slow `tailscale`, which
/// the server asks for its tailnet name as it starts, holds that moment open.
#[test]
fn a_daemon_killed_while_its_web_server_starts_takes_the_server_too() {
    use std::os::unix::fs::PermissionsExt as _;
    let (scratch, port) = scratch("w421");
    let dir = scratch.dir.clone();
    let tailscale = dir.join("bin/tailscale");
    std::fs::write(&tailscale, "#!/bin/sh\nsleep 3\nexit 1\n").unwrap();
    std::fs::set_permissions(&tailscale, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut first = daemon(&dir, port);
    let old_web = web_of(first.id(), Duration::from_secs(20)).expect("the first daemon's web");
    // Past its first connect to the daemon, and not yet serving.
    let start = Instant::now();
    let asking = loop {
        let asking = pids()
            .into_iter()
            .any(|p| parent(p) == Some(old_web) && cmdline(p).contains("tailscale"));
        if asking || start.elapsed() > Duration::from_secs(10) {
            break asking;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(asking, "the web server never asked tailscale for its name");

    let _ = Command::new("kill").arg(first.id().to_string()).status();
    first.wait().unwrap();
    let mut second = daemon(&dir, port);

    let went = gone(old_web, Duration::from_secs(15));
    let _ = second.kill();
    let _ = second.wait();
    assert!(
        went,
        "the valk web (pid {old_web}) of a daemon killed while it started still runs, \
         holding port {port}"
    );
}

/// What `valk <args>` prints to a person at their own terminal, against the
/// daemon on `dir`.
fn at_a_terminal(dir: &Path, args: &str) -> String {
    let (line, go) = common::after_setsid(&format!("{BIN} {args}; echo finished"));
    let out = dir.join(format!("{}.out", args.replace([' ', '/', ':'], "-")));
    common::outside_session("setsid")
        .args(["-f", "script", "-qec", &line])
        .arg(&out)
        .env("SHELL", "/bin/sh")
        .env("VALK_SOCKET", dir.join("d.sock"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    drop(go);
    let start = Instant::now();
    loop {
        // After the line itself, which `script` quotes in its header.
        let text = std::fs::read_to_string(&out).unwrap_or_default();
        let said = text.split_once('\n').map_or("", |(_, said)| said);
        if said.contains("finished") {
            return said.replace('\r', "");
        }
        assert!(
            start.elapsed() < Duration::from_secs(45),
            "valk {args} didn't finish:\n{text}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Backlog #641: with no Tailscale and no phone URL, the address is this
/// machine's own. A QR code of it sends a phone to itself, so none is shown: what
/// a phone needs is said, and the code is for a browser here.
#[test]
fn a_loopback_address_is_no_qr_code_for_a_phone() {
    let (scratch, port) = scratch("w641");
    let dir = scratch.dir.clone();
    let mut daemon = daemon(&dir, port);
    let start = Instant::now();
    while !dir.join("d.sock").exists() {
        assert!(start.elapsed() < Duration::from_secs(20), "no daemon");
        std::thread::sleep(Duration::from_millis(50));
    }
    let door = at_a_terminal(&dir, "web");
    let pair = at_a_terminal(&dir, "web pair");
    let phone = at_a_terminal(&dir, "web --url https://v.example.com pair");
    let every = at_a_terminal(&dir, &format!("web --url http://0.0.0.0:{port} pair"));
    let _ = daemon.kill();
    let _ = daemon.wait();

    let local = format!("http://127.0.0.1:{port}");
    for text in [&door, &pair] {
        assert!(!text.contains("phones open"), "{text}");
        assert!(!text.contains(['█', '▀', '▄']), "a QR code:\n{text}");
        assert!(
            text.contains(&format!("a phone can't open {local}")),
            "{text}"
        );
        assert!(text.contains("Tailscale"), "{text}");
        assert!(text.contains("Settings → Web server"), "{text}");
        // A browser on this machine still pairs, by link or by code.
        assert!(text.contains(&format!("{local}/#pair=")), "{text}");
        assert!(text.contains("into the app's pairing screen"), "{text}");
    }
    // Every interface is no address either; a browser here gets one it can open.
    assert!(
        every.contains("a phone can't open http://0.0.0.0"),
        "{every}"
    );
    assert!(every.contains(&format!("{local}/#pair=")), "{every}");
    assert!(phone.contains('█'), "no QR code:\n{phone}");
    assert!(!phone.contains("a phone can't open"), "{phone}");
}
