//! `valk doctor` (backlog #373): the install's health, on one screen. The daemon
//! does most of the looking (`valkyrie_daemon::doctor`); this adds what only the
//! binary can see: whether the agents' hooks and the web server are this
//! `valk`'s, which the daemon asks for through [`outside`], and what's on the
//! shell's `PATH`, which the daemon doesn't have.
//!
//! It never starts a daemon. With none running it does the checks that need
//! none, and says so.

use anyhow::{Result, bail};
use clap::Args;
use serde_json::Value;
use std::collections::BTreeSet;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use valkyrie_proto::client::{Client, DaemonInfo};
use valkyrie_proto::{Finding, WebRun};

use crate::hook;

#[derive(Args)]
pub struct DoctorCmd {
    /// Put right what loses nothing: sweep away finished worktrees now, point
    /// Claude Code's hooks at this valk, and delete sockets nothing answers.
    /// Never stops a daemon or a session. Yours to run, not an agent's.
    #[arg(long)]
    fix: bool,
    /// Print what it found as JSON.
    #[arg(long)]
    json: bool,
}

pub async fn run(socket: &Path, cmd: DoctorCmd) -> Result<()> {
    let DoctorCmd { fix, json } = cmd;
    let (mut findings, fixed, daemon) = ask(socket, fix).await?;
    let exe = daemon.and_then(|d| d.exe);
    findings.extend(on_path(
        &std::env::var_os("PATH").unwrap_or_default(),
        exe.as_deref(),
    ));
    let problems = findings.iter().filter(|f| f.problem).count();
    let text = match json {
        true => {
            let all = serde_json::json!({"findings": findings, "fixed": fixed});
            serde_json::to_string_pretty(&all)? + "\n"
        }
        false => report(&findings, &fixed, fix),
    };
    let mut out = std::io::stdout();
    out.write_all(text.as_bytes())?;
    out.flush()?;
    if problems > 0 {
        std::process::exit(1);
    }
    Ok(())
}

/// What the daemon on `socket` finds, and what `fix` did; without one that can
/// say, what this process can find itself.
async fn ask(socket: &Path, fix: bool) -> Result<(Vec<Finding>, Vec<String>, Option<DaemonInfo>)> {
    let mut daemon = None;
    let note = match Client::connect(socket).await {
        Err(e) => Finding {
            title: "no daemon is running".into(),
            lines: vec![
                format!("{}: {e:#}", socket.display()),
                "its clients, worktrees, build folders and web server weren't checked".into(),
            ],
            todo: Some("`valk` starts one".into()),
            ..Finding::default()
        },
        Ok((client, _pushes)) => {
            let info = client.hello_info().await.ok();
            if info.as_ref().map(|i| i.protocol) == Some(valkyrie_proto::PROTOCOL) {
                match client.doctor(fix).await {
                    Ok((findings, fixed)) => return Ok((findings, fixed, info)),
                    // Same build: it's a refusal (an agent's `--fix`), not a
                    // request it doesn't know.
                    Err(e) if !info.as_ref().is_some_and(DaemonInfo::other_build) => return Err(e),
                    Err(_) => {}
                }
            }
            daemon = Some(info);
            Finding {
                title: "the daemon runs another build, without `valk doctor`".into(),
                lines: vec!["what only it knows wasn't checked".into()],
                todo: Some("`valk upgrade --local` switches it, keeping every session".into()),
                problem: true,
                ..Finding::default()
            }
        }
    };
    if fix && let Some(agent) = valkyrie_daemon::agent_above(std::process::id()) {
        bail!("fixing the install is for the user, not {agent}: run it from your own terminal");
    }
    let state_dir = valkyrie_proto::state_dir();
    let socket = socket.to_owned();
    let answers = daemon.is_some();
    let daemon = daemon.flatten();
    let exe = match daemon.as_ref().and_then(|d| d.exe.clone()) {
        Some(exe) => exe,
        None => std::env::current_exe()?,
    };
    let (found, fixed) = tokio::task::spawn_blocking(move || {
        use valkyrie_daemon::doctor;
        let mut fixed = match fix {
            true => doctor::delete_dead_sockets(&state_dir, &socket),
            false => Vec::new(),
        };
        let mut found = doctor::machine(&state_dir, &socket, answers);
        let (more, did) = outside(fix, &exe);
        found.extend(more);
        fixed.extend(did);
        (found, fixed)
    })
    .await?;
    let findings = std::iter::once(note).chain(found).collect();
    Ok((findings, fixed, daemon))
}

/// The findings for a terminal: problems first, each with what to do.
fn report(findings: &[Finding], fixed: &[String], fix: bool) -> String {
    let mut out = String::new();
    let mut say = |line: String| {
        out.push_str(&line);
        out.push('\n');
    };
    for line in fixed {
        say(format!("✓ {line}"));
    }
    if fix && fixed.is_empty() {
        say("nothing to fix by itself".into());
    }
    let (problems, notes): (Vec<_>, Vec<_>) = findings.iter().partition(|f| f.problem);
    for f in problems.iter().chain(&notes) {
        say(format!("{} {}", if f.problem { "■" } else { "·" }, f.title));
        for line in &f.lines {
            say(format!("    {line}"));
        }
        if let Some(todo) = &f.todo {
            say(format!("    → {todo}"));
        }
        if f.fixable {
            say("    → `valk doctor --fix`".into());
        }
    }
    say(match problems.len() {
        0 => "The install looks fine.".into(),
        1 => "1 thing needs a look.".into(),
        n => format!("{n} things need a look."),
    });
    out
}

/// The checks the daemon asks this crate for (`valkyrie_daemon::doctor::outside`).
/// Blocks: it's run off the async threads.
pub fn outside(fix: bool, exe: &Path) -> (Vec<Finding>, Vec<String>) {
    let mut fixed = Vec::new();
    if fix
        && let Some(path) = hook::claude_synced_settings()
        && claude_hooks(&path, exe).is_some_and(|f| f.fixable)
    {
        fixed.push(match hook::setup_claude(exe, &path, false, false, true) {
            Ok(()) => format!("pointed Claude Code's hooks at {}", exe.display()),
            Err(e) => format!("couldn't change {}: {e:#}", path.display()),
        });
    }
    let found = [
        hook::claude_synced_settings().and_then(|path| claude_hooks(&path, exe)),
        other_hooks(&hook::codex_hooks_path(), "codex", "Codex", exe),
        other_hooks(&hook::copilot_hooks_path(), "copilot", "Copilot", exe),
        valkyrie_daemon::web::reported().and_then(|r| web(r.run, r.listen, Duration::from_secs(2))),
    ];
    (found.into_iter().flatten().collect(), fixed)
}

/// Whether Claude Code's settings at `path` run `exe` on its hooks, as the daemon
/// sets them each time it starts.
fn claude_hooks(path: &Path, exe: &Path) -> Option<Finding> {
    let base = Finding {
        problem: true,
        ids: vec!["hooks:claude".into()],
        ..Finding::default()
    };
    let doc = match std::fs::read_to_string(path) {
        Err(_) => Value::Null,
        Ok(text) => match serde_json::from_str(&text) {
            Ok(doc) => doc,
            Err(e) => {
                return Some(Finding {
                    title: "Claude Code's settings don't parse".into(),
                    lines: vec![format!("{}: {e}", path.display())],
                    todo: Some("mend the file, then `valk doctor --fix`".into()),
                    ..base
                });
            }
        },
    };
    let runs = programs(&doc["hooks"], "claude");
    if runs.is_empty() {
        return Some(Finding {
            title: "Claude Code doesn't run Valkyrie's hooks".into(),
            lines: vec![path.display().to_string()],
            fixable: true,
            ..base
        });
    }
    Some(Finding {
        title: "Claude Code's hooks run another valk".into(),
        lines: strangers(&runs, exe)?,
        fixable: true,
        ..base
    })
}

/// Whether Codex's or Copilot's hooks at `path`, when the user set them up, run
/// `exe`. Not fixed by itself: Codex wants them trusted again after.
fn other_hooks(path: &Path, agent: &str, name: &str, exe: &Path) -> Option<Finding> {
    let doc = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let lines = strangers(&programs(&doc, agent), exe)?;
    Some(Finding {
        title: format!("{name}'s hooks run another valk"),
        lines,
        todo: Some(match agent {
            "codex" => "`valk setup codex`, then /hooks in codex to trust them again".into(),
            _ => format!("`valk setup {agent}`"),
        }),
        problem: true,
        ids: vec![format!("hooks:{agent}")],
        ..Finding::default()
    })
}

/// The `valk`s that the hook commands for `agent` anywhere in `doc` run.
fn programs(doc: &Value, agent: &str) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    let mut left = vec![doc];
    while let Some(v) = left.pop() {
        match v {
            Value::Object(map) => left.extend(map.values()),
            Value::Array(items) => left.extend(items),
            Value::String(command) => found.extend(program(command, agent)),
            _ => {}
        }
    }
    found
}

/// The program of a hook command Valkyrie wrote: `'/x/valk' hook codex …`.
fn program(command: &str, agent: &str) -> Option<PathBuf> {
    let end = [" hook ", " context-hook "]
        .iter()
        .find_map(|verb| command.find(&format!("{verb}{agent} ")))?;
    let quoted = command[..end].strip_prefix('\'')?.strip_suffix('\'')?;
    Some(PathBuf::from(quoted.replace(r"'\''", "'")))
}

/// A line for each of `runs` that isn't `exe`; `None` when they all are.
fn strangers(runs: &BTreeSet<PathBuf>, exe: &Path) -> Option<Vec<String>> {
    let real = |p: &Path| valkyrie_proto::canonical(p).unwrap_or_else(|_| p.to_owned());
    let lines: Vec<String> = runs
        .iter()
        .filter(|p| real(p) != real(exe))
        .map(|p| match p.exists() {
            true => format!("{}, not {}", p.display(), exe.display()),
            false => format!("{}, which is gone", p.display()),
        })
        .collect();
    (!lines.is_empty()).then_some(lines)
}

/// Whether the daemon's web server, last reported as `run`, answers on `listen`;
/// asked again after `wait`, as it may be restarting on a new address or build.
fn web(run: WebRun, listen: SocketAddr, wait: Duration) -> Option<Finding> {
    use valkyrie_web::proof::{Local, check};
    let taken = || {
        (
            format!("another program has the web app's address, {listen}"),
            "stop it, or move the web server on its page in Settings",
        )
    };
    let (title, todo) = match run {
        WebRun::Off | WebRun::Starting | WebRun::Unmanaged => return None,
        WebRun::Taken => taken(),
        WebRun::Service => (
            "an old service runs the web app".into(),
            "`valk setup web --remove` takes it away",
        ),
        WebRun::Running => {
            let ask = || tokio::runtime::Handle::current().block_on(check(listen));
            let mut answer = ask();
            for _ in 0..2 {
                if matches!(answer, Ok(Local::Ours)) {
                    return None;
                }
                std::thread::sleep(wait);
                answer = ask();
            }
            match answer {
                Ok(Local::Ours) => return None,
                Ok(Local::Stranger) => taken(),
                Ok(Local::Nothing) | Err(_) => (
                    format!("the web server doesn't answer on {listen}"),
                    "`valk web server off`, then `valk web server on`",
                ),
            }
        }
    };
    Some(Finding {
        title,
        todo: Some(todo.into()),
        problem: true,
        ids: vec!["web".into()],
        ..Finding::default()
    })
}

/// The `valk`s on `path`, a `PATH`: there should be one, and the daemon's (`exe`,
/// when one runs and says).
fn on_path(path: &std::ffi::OsStr, exe: Option<&Path>) -> Vec<Finding> {
    let name = format!("valk{}", std::env::consts::EXE_SUFFIX);
    // Links to one binary are one valk.
    let mut found: Vec<(PathBuf, PathBuf)> = Vec::new();
    for at in std::env::split_paths(path).map(|dir| dir.join(&name)) {
        if let Ok(real) = valkyrie_proto::canonical(&at)
            && runs(&real)
            && !found.iter().any(|(_, r)| *r == real)
        {
            found.push((at, real));
        }
    }
    let Some((first, real)) = found.first() else {
        return vec![Finding {
            title: "valk isn't on your PATH".into(),
            ..Finding::default()
        }];
    };
    let mut findings = Vec::new();
    if found.len() > 1 {
        findings.push(Finding {
            title: format!("{} different valks on your PATH", found.len()),
            lines: found
                .iter()
                .map(|(at, real)| match at == real {
                    true => at.display().to_string(),
                    false => format!("{} → {}", at.display(), real.display()),
                })
                .collect(),
            todo: Some("your shell runs the first; remove the others".into()),
            problem: true,
            ..Finding::default()
        });
    }
    if let Some(exe) = exe
        && valkyrie_proto::canonical(exe).is_ok_and(|exe| exe != *real)
    {
        findings.push(Finding {
            title: "your shell and the daemon use different valks".into(),
            lines: vec![
                format!("your shell: {}", first.display()),
                format!("the daemon: {}", exe.display()),
            ],
            todo: Some(format!(
                "`{} upgrade --local` moves the daemon to your shell's",
                first.display()
            )),
            problem: true,
            ..Finding::default()
        });
    }
    findings
}

/// Whether the file at `path` may be run.
fn runs(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    path.is_file()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("valk-doctor-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        valkyrie_proto::canonical(&dir).unwrap()
    }

    fn valk(dir: &Path) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let exe = dir.join("valk");
        std::fs::write(&exe, "").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        exe
    }

    #[test]
    fn one_valk_on_path_is_fine_and_links_to_it_count_once() {
        let dir = scratch("path");
        let (a, b) = (valk(&dir.join("a")), valk(&dir.join("b")));
        std::fs::create_dir_all(dir.join("link")).unwrap();
        std::os::unix::fs::symlink(&a, dir.join("link/valk")).unwrap();
        let path = |dirs: &[&str]| std::env::join_paths(dirs.iter().map(|d| dir.join(d))).unwrap();

        assert_eq!(on_path(&path(&["link", "a", "none"]), Some(&a)), []);
        let two = on_path(&path(&["a", "b"]), Some(&a));
        assert_eq!(two.len(), 1, "{two:?}");
        assert!(two[0].problem && two[0].title.starts_with("2 different"));
        let other = on_path(&path(&["a"]), Some(&b));
        assert!(
            other[0].title.contains("your shell and the daemon"),
            "{other:?}"
        );
        // Run by its path, from nowhere on PATH: said, but no problem.
        let none = on_path(&path(&["none"]), Some(&a));
        assert!(!none[0].problem, "{none:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn claude_hooks_at_another_valk_are_found_and_fixed() {
        let dir = scratch("claude");
        let (ours, theirs) = (valk(&dir.join("ours")), valk(&dir.join("it's")));
        let settings = dir.join("settings.json");
        // None yet.
        let missing = claude_hooks(&settings, &ours).unwrap();
        assert!(missing.fixable && missing.title.contains("doesn't run"));
        hook::setup_claude(&theirs, &settings, false, false, true).unwrap();
        let found = claude_hooks(&settings, &ours).unwrap();
        assert!(found.fixable && found.problem, "{found:?}");
        assert!(
            found.lines[0].starts_with(&theirs.display().to_string()),
            "{found:?}"
        );
        std::fs::remove_file(&theirs).unwrap();
        let gone = claude_hooks(&settings, &ours).unwrap();
        assert!(gone.lines[0].ends_with("which is gone"), "{gone:?}");
        // What `--fix` does.
        hook::setup_claude(&ours, &settings, false, false, true).unwrap();
        assert_eq!(claude_hooks(&settings, &ours), None);
        // One it can't read is said, never rewritten.
        std::fs::write(&settings, "{").unwrap();
        assert!(!claude_hooks(&settings, &ours).unwrap().fixable);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn codex_and_copilot_hooks_are_checked_once_set_up() {
        let dir = scratch("codex");
        let (ours, theirs) = (valk(&dir.join("ours")), valk(&dir.join("theirs")));
        let file = dir.join("hooks.json");
        assert_eq!(other_hooks(&file, "codex", "Codex", &ours), None);
        // Someone else's hooks only.
        std::fs::write(
            &file,
            r#"{"hooks": {"Stop": [{"command": "say hook codex done"}]}}"#,
        )
        .unwrap();
        assert_eq!(other_hooks(&file, "codex", "Codex", &ours), None);
        hook::setup_codex(&theirs, &file, false, false).unwrap();
        let found = other_hooks(&file, "codex", "Codex", &ours).unwrap();
        assert!(!found.fixable && found.todo.unwrap().contains("trust"));
        assert_eq!(other_hooks(&file, "codex", "Codex", &theirs), None);

        let file = dir.join("copilot.json");
        hook::setup_copilot(&theirs, &file, false, false).unwrap();
        assert!(other_hooks(&file, "copilot", "Copilot", &ours).is_some());
        assert_eq!(other_hooks(&file, "copilot", "Copilot", &theirs), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_report_puts_problems_first_and_counts_only_them() {
        let note = Finding {
            title: "an update is waiting".into(),
            ..Finding::default()
        };
        let dead = Finding {
            title: "1 dead socket".into(),
            lines: vec!["/x/Old.sock".into()],
            fixable: true,
            problem: true,
            ..Finding::default()
        };
        assert_eq!(
            report(&[note.clone(), dead], &[], false),
            "■ 1 dead socket\n    /x/Old.sock\n    → `valk doctor --fix`\n\
             · an update is waiting\n1 thing needs a look.\n"
        );
        let fine = report(&[note], &["deleted x".into()], true);
        assert!(fine.starts_with("✓ deleted x\n") && fine.ends_with("looks fine.\n"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_web_server_that_isnt_ours_or_doesnt_answer_is_said() {
        let port = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let listen = port.local_addr().unwrap();
        let ask = async |run| {
            let said = move || web(run, listen, Duration::ZERO).map(|f| f.title);
            tokio::task::spawn_blocking(said).await.unwrap()
        };
        for fine in [WebRun::Off, WebRun::Starting, WebRun::Unmanaged] {
            assert_eq!(ask(fine).await, None);
        }
        let taken = ask(WebRun::Taken).await.unwrap();
        assert!(taken.contains("another program"), "{taken}");
        let old = ask(WebRun::Service).await.unwrap();
        assert!(old.contains("old service"), "{old}");
        // Nothing is there any more, though the daemon last said it runs.
        drop(port);
        let silent = ask(WebRun::Running).await.unwrap();
        assert!(silent.contains("doesn't answer on 127.0.0.1"), "{silent}");
    }

    /// A daemon of another build that doesn't know the request: said, and the rest
    /// is still checked, against that daemon's own `valk`.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_older_daemon_is_said_and_the_rest_still_checked() {
        use valkyrie_proto::{ClientMsg, Reply, ServerMsg, codec};
        let dir = scratch("older");
        // The client takes a socket only from a private folder.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket = dir.join("v.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let exe = valk(&dir.join("daemon"));
        let theirs = exe.clone();
        let (seen, mut asked) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (mut rd, mut wr) = stream.into_split();
                while let Ok(Some(msg)) = codec::read_frame::<_, ClientMsg>(&mut rd).await {
                    let answer = match msg {
                        ClientMsg::Hello { req, .. } => ServerMsg::Ok {
                            req,
                            reply: Reply::Hello {
                                protocol: valkyrie_proto::PROTOCOL,
                                generation: 0,
                                boot: 1,
                                dev: false,
                                exe: Some(theirs.clone()),
                                binary: Some((0, 0)),
                                version: None,
                            },
                        },
                        ClientMsg::Doctor { req, fix } => {
                            let _ = seen.send(fix);
                            ServerMsg::Err {
                                req,
                                message: "couldn't read `doctor`".into(),
                            }
                        }
                        _ => continue,
                    };
                    codec::write_frame(&mut wr, &answer).await.unwrap();
                }
            }
        });
        let (found, fixed, daemon) = ask(&socket, false).await.unwrap();
        assert_eq!(asked.try_recv(), Ok(false), "{found:?}");
        assert!(found[0].problem && found[0].title.contains("another build"));
        assert!(fixed.is_empty());
        assert_eq!(daemon.unwrap().exe, Some(exe));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
