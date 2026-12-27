//! Tests that need a process of their own: with its own folders and environment,
//! and stand-ins for the programs it runs, so no test reaches the user's service
//! manager, daemon or browser. And a stand-in for the daemon it talks to.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use valkyrie_proto::{Reply, ServerMsg};

const CHILD: &str = "VALK_TEST_ALONE";

/// A test's own process, once it has passed: what it said, and its folder,
/// gone with this.
pub struct Ran {
    pub dir: PathBuf,
    pub out: String,
    pub err: String,
}

impl Drop for Ran {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Runs `body` in a process of its own, which gets its folder; `None` there,
/// what it did in the test itself. `test` is the test's full name:
/// `concat!(module_path!(), "::name")`. `programs` are shell scripts, alone on its
/// `PATH` unless `env` sets another. They log to `$CALLS` ([`calls`]).
pub fn alone(
    test: &str,
    programs: &[(&str, &str)],
    env: &[(&str, &str)],
    body: impl FnOnce(&Path),
) -> Option<Ran> {
    if let Some(dir) = std::env::var_os(CHILD) {
        body(Path::new(&dir));
        return None;
    }
    let name = test.split_once("::").expect("a full test name").1;
    // Short: macOS's temp folder leaves a socket's path about 50 bytes.
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("va{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    for (program, script) in programs {
        let at = dir.join("bin").join(program);
        std::fs::write(
            &at,
            format!("#!/bin/sh\necho \"${{0##*/}} $*\" >> \"$CALLS\"\n{script}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([name, "--exact", "--nocapture"])
        .env_clear()
        .env(CHILD, &dir)
        .env("CALLS", dir.join("calls"))
        .env("PATH", dir.join("bin"))
        .env("HOME", dir.join("home"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("XDG_CONFIG_HOME", dir.join("config"));
    for key in ["TMPDIR", "LLVM_PROFILE_FILE"] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    let out = cmd.envs(env.iter().copied()).output().unwrap();
    let ran = Ran {
        dir,
        out: String::from_utf8_lossy(&out.stdout).into_owned(),
        err: String::from_utf8_lossy(&out.stderr).into_owned(),
    };
    assert!(
        out.status.success() && ran.out.contains("1 passed"),
        "{}\n{}",
        ran.out,
        ran.err
    );
    Some(ran)
}

/// The programs run so far, each as `name arguments`.
pub fn calls(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("calls"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Waits for `what` to become true, 20 s at most.
#[track_caller]
pub fn until(what: &str, is: impl FnMut() -> bool) {
    until_or(what, is, String::new);
}

/// [`until`], which ends with what `saw` says when it never does.
#[track_caller]
pub fn until_or(what: &str, mut is: impl FnMut() -> bool, saw: impl Fn() -> String) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !is() {
        assert!(Instant::now() < deadline, "never: {what}\n{}", saw());
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// What the stand-in daemon does with a request.
pub enum Answer {
    Reply(Reply),
    Refuse(&'static str),
    HangUp,
}

/// A stand-in daemon, and the requests it got, as their JSON.
#[derive(Clone, Default)]
pub struct Heard(Arc<Mutex<Vec<serde_json::Value>>>);

impl Heard {
    pub fn all(&self, kind: &str) -> Vec<serde_json::Value> {
        let heard = self.0.lock().unwrap();
        heard.iter().filter(|m| m["t"] == kind).cloned().collect()
    }
}

/// Serves `socket` from a thread of its own until the process ends.
pub fn daemon(
    socket: &Path,
    answer: impl Fn(&serde_json::Value) -> Answer + Send + 'static,
) -> Heard {
    use std::io::{Read as _, Write as _};
    let heard = Heard::default();
    let kept = heard.clone();
    let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
    let answer = Arc::new(Mutex::new(answer));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let (mut stream, kept, answer) = (stream.unwrap(), kept.clone(), answer.clone());
            std::thread::spawn(move || {
                let mut size = [0; 4];
                while stream.read_exact(&mut size).is_ok() {
                    let mut body = vec![0; u32::from_be_bytes(size) as usize];
                    stream.read_exact(&mut body).unwrap();
                    let msg: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    kept.0.lock().unwrap().push(msg.clone());
                    let req = msg["req"].as_u64().unwrap();
                    let said = match answer.lock().unwrap()(&msg) {
                        Answer::Reply(reply) => ServerMsg::Ok { req, reply },
                        Answer::Refuse(message) => ServerMsg::Err {
                            req,
                            message: message.into(),
                        },
                        Answer::HangUp => return,
                    };
                    let frame = valkyrie_proto::codec::encode(&said).unwrap();
                    if stream.write_all(&frame).is_err() {
                        return;
                    }
                }
            });
        }
    });
    heard
}
