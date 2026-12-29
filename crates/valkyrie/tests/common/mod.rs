//! What the integration tests share.

// Each test file compiles its own copy and uses what it needs of it.
#![allow(dead_code)]

#[cfg(target_os = "linux")]
pub mod world;

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

/// The `HOME` of what [`outside_session`] starts. Nothing creates it, so a shell has
/// nowhere to save its history and leaves nothing behind.
pub fn no_home() -> PathBuf {
    std::env::temp_dir().join(format!("valk-no-home-{}", std::process::id()))
}

/// `program`, run as if started outside every Valkyrie session. An agent runs these
/// tests from inside one, whose `VALK_*` name the user's real daemon and context
/// store: 1000 fake handoffs ended up there (backlog #557). So none are inherited,
/// and a test that needs one sets it. Without `VALK_SOCKET` and `VALK_CONTEXT` both
/// are looked for under `XDG_STATE_HOME`; a test that doesn't set that either gets
/// a folder of its own, not the user's.
///
/// Nor does it get the user's home: the shells tests type into saved it all to the
/// real `~/.bash_history` (backlog #561). `HISTFILE` and the rest would lead a shell
/// back there past `HOME`.
///
/// Nor does it read this machine's memory: a daemon that did would hold the test's
/// agents back whenever the machine is low (backlog #740). A test about that sets a
/// `VALK_MEMINFO` of its own.
pub fn outside_session(program: impl AsRef<OsStr>) -> Command {
    let mut cmd = Command::new(program);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("VALK_") {
            cmd.env_remove(key);
        }
    }
    let state = std::env::temp_dir().join(format!("valk-no-state-{}", std::process::id()));
    cmd.env("XDG_STATE_HOME", state)
        .env("HOME", no_home())
        .env("VALK_MEMINFO", no_home().join("meminfo"));
    for key in [
        "HISTFILE",
        "ZDOTDIR",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
    ] {
        cmd.env_remove(key);
    }
    cmd
}

/// `line`, held back until the returned [`Gate`] drops.
///
/// A test acts as a human with `setsid -f script -qec <line>`: a terminal of its
/// own, outside every session. But `setsid -f` forks, and until its parent exits,
/// the child's ancestry still runs through this test and whatever ran `cargo test`.
/// Under an agent, a loaded machine could let the line reach the daemon in that
/// window, and the daemon rightly took it for the agent's (backlog #293). Once
/// `.status()` has returned, that parent is gone and the child reparented, so keep
/// the gate alive past it: the line starts only when the gate drops.
pub fn after_setsid(line: &str) -> (String, Gate) {
    static N: AtomicU32 = AtomicU32::new(0);
    let go = std::env::temp_dir().join(format!(
        "valk-human-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    // `script` runs the line with $SHELL, which may not be sh: keep the wait a
    // plain command any shell parses. It gives up after 30s rather than hang.
    let held = format!(
        "timeout 30 sh -c 'until [ -e \"$0\" ]; do sleep 0.01; done' '{g}'; rm -f '{g}'; {line}",
        g = go.display()
    );
    (held, Gate(go))
}

/// Lets its line go when dropped, panics included.
pub struct Gate(PathBuf);

impl Drop for Gate {
    fn drop(&mut self) {
        let _ = std::fs::write(&self.0, "");
    }
}

/// Kills the throwaway daemon whose folder is `dir`, with its whole session, then
/// what its sessions left running, and deletes the folder. A `valk` still running
/// there made the folder again after it was deleted (backlog #640). Those are known
/// by the folder in their command line (the daemon) or their `VALK_SOCKET`.
#[cfg(target_os = "linux")]
pub fn stop_daemon(dir: &std::path::Path) {
    let within = format!("{}/", dir.display());
    let socket = format!("VALK_SOCKET={within}");
    let read = |pid: u32, file: &str| {
        let bytes = std::fs::read(format!("/proc/{pid}/{file}")).unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    // Again while there are any: one may have been starting another.
    for _ in 0..100 {
        let mut any = false;
        for pid in std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok())
            .filter(|&pid| pid != std::process::id())
        {
            let cmdline = read(pid, "cmdline");
            let target = if cmdline.contains(&within) && cmdline.contains("daemon") {
                format!("-{pid}")
            } else if read(pid, "environ")
                .split('\0')
                .any(|v| v.starts_with(&socket))
            {
                pid.to_string()
            } else {
                continue;
            };
            any = true;
            let _ = Command::new("kill")
                .args(["-KILL", "--", &target])
                .stderr(std::process::Stdio::null())
                .status();
        }
        if !any {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let _ = std::fs::remove_dir_all(dir);
}
