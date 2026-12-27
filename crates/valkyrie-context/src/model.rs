//! The small model the context layer asks (DESIGN §6.3, decided 2026-10-08):
//! `claude -p --model haiku`, locked down, on the user's own Claude login.

use anyhow::{Context, Result, ensure};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use valkyrie_proto::NoWindow;

/// No tools, no hooks, no MCP servers, no settings or CLAUDE.md, no saved session:
/// the model only reads the prompt. Your own login, unlike `--bare`, which never
/// reads it.
const LOCKED_DOWN: &[&str] = &[
    "claude",
    "-p",
    "--safe-mode",
    "--model",
    "haiku",
    "--tools",
    "",
    "--no-session-persistence",
    "--disable-slash-commands",
    "--strict-mcp-config",
    "--setting-sources",
    "",
    "--settings",
    r#"{"disableAllHooks":true}"#,
    "--output-format",
    "json",
    "--system-prompt",
];

/// The command line for a call with `system` as its system prompt. In a debug
/// build, `$VALK_EXTRACTOR` (whitespace-separated) replaces the model: tests put a
/// stand-in there. Never in a release build, where an agent that happened to start
/// the daemon could otherwise route every exchange to a command of its choosing.
pub fn command(system: &str) -> Vec<String> {
    command_with("haiku", system)
}

/// [`command`] with another model than Haiku: `model` is Claude's `--model`.
pub fn command_with(model: &str, system: &str) -> Vec<String> {
    stand_in().unwrap_or_else(|| {
        LOCKED_DOWN
            .iter()
            .map(|s| match *s {
                "haiku" => model.to_owned(),
                s => s.to_owned(),
            })
            .chain([system.to_owned()])
            .collect()
    })
}

/// The locked-down one-shot command for `agent` on `model` (`None`: the
/// agent's own default), `system` its system prompt: what speaks for a chat in
/// its own agent and model (backlog #497). `None` for an agent it can't run.
pub fn agent_command(agent: &str, model: Option<&str>, system: &str) -> Option<Vec<String>> {
    let model = model.map(str::trim).filter(|m| !m.is_empty());
    Some(match agent {
        "claude" => match model {
            Some(model) => command_with(model, system),
            None => stand_in().unwrap_or_else(|| {
                let mut cmd: Vec<String> = LOCKED_DOWN.iter().map(|s| (*s).to_owned()).collect();
                if let Some(at) = cmd.iter().position(|s| s == "--model") {
                    cmd.drain(at..at + 2);
                }
                cmd.push(system.to_owned());
                cmd
            }),
        },
        "codex" => codex_command(model, system),
        "pi" => pi_command(model, system),
        "copilot" => copilot_command(model, system),
        _ => return None,
    })
}

/// `codex exec` as locked down as [`LOCKED_DOWN`] (backlog #395): no shell tool,
/// hooks, web search, user config (so no MCP servers), rules or AGENTS.md, a
/// read-only sandbox, no saved session, low reasoning effort. Prints only the final
/// message on stdout. `model` is Codex's `-m`, else its own default. Your own login.
pub fn codex_command(model: Option<&str>, system: &str) -> Vec<String> {
    stand_in().unwrap_or_else(|| {
        let mut cmd: Vec<String> = [
            "codex",
            "exec",
            "--ephemeral",
            "--ignore-user-config",
            "--ignore-rules",
            "--skip-git-repo-check",
            "--sandbox",
            "read-only",
            "--color",
            "never",
            "--disable",
            "shell_tool",
            "--disable",
            "hooks",
            "-c",
            r#"approval_policy="never""#,
            "-c",
            r#"web_search="disabled""#,
            "-c",
            "project_doc_max_bytes=0",
            "-c",
            r#"model_reasoning_effort="low""#,
        ]
        .map(str::to_owned)
        .into();
        if let Some(model) = model {
            cmd.extend(["--model".to_owned(), model.to_owned()]);
        }
        // A TOML string: JSON's escaping is a subset TOML reads.
        let system = serde_json::Value::from(system).to_string();
        cmd.extend(["-c".to_owned(), format!("developer_instructions={system}")]);
        // The prompt comes on stdin.
        cmd.push("-".to_owned());
        cmd
    })
}

/// `pi -p` as locked down as [`LOCKED_DOWN`] (backlog #432): no tools,
/// extensions, skills, prompt templates, MCP servers, AGENTS.md or CLAUDE.md,
/// project-local settings or saved session, low thinking. Prints only the final
/// reply. pi prepends stdin to its first message, so the prompt comes on stdin
/// and the message only says to answer it. `model` is pi's `--model`, else its
/// own default. Your own login.
pub fn pi_command(model: Option<&str>, system: &str) -> Vec<String> {
    stand_in().unwrap_or_else(|| {
        let mut cmd: Vec<String> = [
            "pi",
            "--print",
            "--no-session",
            "--no-tools",
            "--no-extensions",
            "--no-skills",
            "--no-prompt-templates",
            "--no-themes",
            "--no-context-files",
            "--no-mcp",
            "--no-approve",
            "--thinking",
            "low",
        ]
        .map(str::to_owned)
        .into();
        if let Some(model) = model {
            cmd.extend(["--model".to_owned(), model.to_owned()]);
        }
        cmd.extend([
            "--system-prompt".to_owned(),
            system.to_owned(),
            "--".to_owned(),
            "Answer what's above as your instructions say.".to_owned(),
        ]);
        cmd
    })
}

/// In a debug build, `$VALK_EXTRACTOR`'s stand-in for the model (see [`command`]).
fn stand_in() -> Option<Vec<String>> {
    std::env::var("VALK_EXTRACTOR")
        .ok()
        .filter(|cmd| cfg!(debug_assertions) && !cmd.trim().is_empty())
        .map(|cmd| cmd.split_whitespace().map(str::to_owned).collect())
}

/// The file [`ask_copilot`] leaves the prompt in, in a folder of its own.
pub const COPILOT_PROMPT: &str = "prompt.md";

/// `copilot -p` as locked down as Copilot allows (backlog #461): its only tool is
/// `view`, approved for the run's own folder and nothing else, so it can read the
/// prompt file; no custom instructions (AGENTS.md and the like), built-in MCP
/// servers or `ask_user`. Copilot doesn't read a prompt from stdin, and one on
/// its command line would show in `ps`, so the prompt goes in a private file.
/// Prints only the reply. `model` is Copilot's `--model` (with low effort), else
/// its auto choice, which takes no effort setting. Your own login; each run
/// spends a Copilot request and leaves a saved session.
pub fn copilot_command(model: Option<&str>, system: &str) -> Vec<String> {
    stand_in().unwrap_or_else(|| {
        let mut cmd: Vec<String> = [
            "copilot",
            "-s",
            "--no-color",
            "--no-custom-instructions",
            "--disable-builtin-mcps",
            "--no-ask-user",
            "--available-tools=view",
            "--allow-tool=view",
        ]
        .map(str::to_owned)
        .into();
        if let Some(model) = model {
            cmd.extend(["--model".to_owned(), model.to_owned()]);
            cmd.extend(["--reasoning-effort".to_owned(), "low".to_owned()]);
        }
        cmd.extend([
            "-p".to_owned(),
            format!(
                "{system}\n\nRead {COPILOT_PROMPT} in the current folder with the view \
                 tool, then answer what it says as those instructions say. Read nothing else."
            ),
        ]);
        cmd
    })
}

/// [`ask`] for a [`copilot_command`]: the prompt goes in [`COPILOT_PROMPT`] in a
/// new private folder the run starts in, removed after. A stand-in reads stdin.
pub fn ask_copilot(command: &[String], prompt: &str, timeout: Duration) -> Result<String> {
    ask_copilot_with(command, prompt, timeout, &[])
}

/// [`ask_copilot`] with `env` over the caller's own (see [`ask_with`]).
pub fn ask_copilot_with(
    command: &[String],
    prompt: &str,
    timeout: Duration,
    env: &[(String, Option<String>)],
) -> Result<String> {
    if stand_in().is_some() {
        return ask_with(command, prompt, &std::env::temp_dir(), timeout, env);
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "valk-ghost-{}-{nanos}-{}",
        std::process::id(),
        next_run()
    ));
    valkyrie_proto::ensure_private_dir(&dir)?;
    let result = (|| {
        let file = dir.join(COPILOT_PROMPT);
        write_private(&file, prompt)?;
        ask_with(command, "", &dir, timeout, env)
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}

/// A per-call number, so two runs at once never share a folder.
fn next_run() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Writes `text` to a file only its owner can read.
fn write_private(path: &Path, text: &str) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .with_context(|| format!("create {}", path.display()))?
        .write_all(text.as_bytes())?;
    Ok(())
}

/// Runs `command` in `dir` with `prompt` on stdin and returns the answer: `result`
/// of Claude's JSON output, else stdout as it is. Killed past `timeout`.
pub fn ask(command: &[String], prompt: &str, dir: &Path, timeout: Duration) -> Result<String> {
    ask_with(command, prompt, dir, timeout, &[])
}

/// [`ask`] with `env` set over the caller's own (`None` unsets one): an
/// account's variables, so the run is on that account (backlog #497).
pub fn ask_with(
    command: &[String],
    prompt: &str,
    dir: &Path,
    timeout: Duration,
    env: &[(String, Option<String>)],
) -> Result<String> {
    let (program, args) = command.split_first().context("no model command")?;
    let mut command = Command::new(program);
    command
        .no_window()
        .args(args)
        .current_dir(dir)
        // Not one of Valkyrie's sessions: no hooks reaching the daemon.
        .env_remove("VALK_SESSION")
        .env_remove("VALK_SOCKET")
        .env_remove("VALK_CONTEXT")
        .env_remove("CLAUDECODE");
    for (key, value) in env {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Its own group, so a timeout kills whatever it started too.
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn().with_context(|| format!("run {program}"))?;
    let group = child.id() as i32;
    let kill_group = || kill_tree(group);
    let mut stdin = child.stdin.take().unwrap();
    let prompt = prompt.to_owned();
    let writer = std::thread::spawn(move || stdin.write_all(prompt.as_bytes()));
    let mut stdout = child.stdout.take().unwrap();
    let (sent, read) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = sent.send(stdout.read_to_end(&mut out).map(|_| out));
    });
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > timeout {
            kill_group();
            let _ = child.wait();
            anyhow::bail!("{program} took over {}s", timeout.as_secs());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // Something it started may hold stdout open after it exits; don't wait on that.
    let left = timeout
        .saturating_sub(start.elapsed())
        .max(Duration::from_secs(1));
    let out = match read.recv_timeout(left) {
        Ok(out) => out?,
        Err(_) => {
            kill_group();
            anyhow::bail!("{program} left its output open");
        }
    };
    let _ = writer.join();
    ensure!(status.success(), "{program} exited {status}");
    let text = String::from_utf8_lossy(&out).into_owned();
    Ok(serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v["result"].as_str().map(str::to_owned))
        .unwrap_or(text))
}

/// Kills `pid` and whatever it started.
#[cfg(unix)]
fn kill_tree(group: i32) {
    // SAFETY: signals the group led by our own child.
    unsafe { libc::kill(-group, libc::SIGKILL) };
}

/// Kills `pid` and whatever it started.
#[cfg(windows)]
fn kill_tree(pid: i32) {
    let _ = Command::new("taskkill")
        .no_window()
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A chat's summary runs on the chat's account (backlog #497): its
    /// variables reach the run, and one set to `None` is taken away.
    #[test]
    fn a_run_gets_the_accounts_env() {
        let cmd: Vec<String> = [
            "sh",
            "-c",
            r#"printf '%s|%s' "$VALK_T_KEY" "${HOME:-unset}""#,
        ]
        .map(str::to_owned)
        .into();
        let env = [
            ("VALK_T_KEY".to_owned(), Some("sk-private".to_owned())),
            ("HOME".to_owned(), None),
        ];
        let out = ask_with(
            &cmd,
            "",
            &std::env::temp_dir(),
            Duration::from_secs(10),
            &env,
        )
        .unwrap();
        assert_eq!(out, "sk-private|unset");
    }

    #[test]
    fn each_chat_agent_has_a_locked_down_command() {
        if stand_in().is_some() {
            return;
        }
        let claude = agent_command("claude", None, "s").unwrap();
        assert!(!claude.contains(&"--model".to_owned()) && claude[..2] == ["claude", "-p"]);
        let sonnet = agent_command("claude", Some("sonnet"), "s").unwrap();
        assert!(sonnet.windows(2).any(|w| w == ["--model", "sonnet"]));
        assert_eq!(agent_command("pi", Some("qwen"), "s").unwrap()[0], "pi");
        assert!(agent_command("bash", None, "s").is_none());
    }

    #[test]
    fn codex_runs_without_tools_hooks_or_config_and_reads_the_prompt_from_stdin() {
        if stand_in().is_some() {
            return;
        }
        let cmd = codex_command(Some("m1"), "Say \"one\" thing.\nShort.");
        let has = |pair: &[&str]| cmd.windows(pair.len()).any(|w| w == pair);
        assert_eq!(cmd[..2], ["codex", "exec"]);
        for pair in [
            &["--sandbox", "read-only"][..],
            &["--disable", "shell_tool"],
            &["--disable", "hooks"],
            &["--model", "m1"],
            &["--ignore-user-config"],
            &["--ephemeral"],
        ] {
            assert!(has(pair), "{pair:?} missing from {cmd:?}");
        }
        assert!(cmd.contains(&r#"developer_instructions="Say \"one\" thing.\nShort.""#.to_owned()));
        assert_eq!(cmd.last().unwrap(), "-");
        assert!(!codex_command(None, "s").contains(&"--model".to_owned()));
    }

    #[test]
    fn copilot_runs_with_only_view_and_reads_the_prompt_from_its_file() {
        if stand_in().is_some() {
            return;
        }
        let cmd = copilot_command(None, "Say one thing.");
        let has = |pair: &[&str]| cmd.windows(pair.len()).any(|w| w == pair);
        assert_eq!(cmd[0], "copilot");
        for pair in [
            &["-s"][..],
            &["--no-custom-instructions"],
            &["--disable-builtin-mcps"],
            &["--no-ask-user"],
            &["--available-tools=view"],
            &["--allow-tool=view"],
        ] {
            assert!(has(pair), "{pair:?} missing from {cmd:?}");
        }
        let prompt = &cmd[cmd.len() - 1];
        assert_eq!(cmd[cmd.len() - 2], "-p");
        assert!(prompt.starts_with("Say one thing.") && prompt.contains(COPILOT_PROMPT));
        // Auto takes no effort setting; a named model does.
        assert!(!cmd.contains(&"--reasoning-effort".to_owned()));
        let named = copilot_command(Some("gpt-5.4"), "s");
        assert!(named.windows(2).any(|w| w == ["--model", "gpt-5.4"]));
        assert!(named.windows(2).any(|w| w == ["--reasoning-effort", "low"]));
    }

    #[test]
    fn pi_runs_without_tools_extensions_or_context_and_reads_the_prompt_from_stdin() {
        if stand_in().is_some() {
            return;
        }
        let cmd = pi_command(Some("anthropic/claude-haiku-4-5"), "Say one thing.");
        let has = |pair: &[&str]| cmd.windows(pair.len()).any(|w| w == pair);
        assert_eq!(cmd[..2], ["pi", "--print"]);
        for pair in [
            &["--no-tools"][..],
            &["--no-extensions"],
            &["--no-session"],
            &["--no-context-files"],
            &["--no-mcp"],
            &["--model", "anthropic/claude-haiku-4-5"],
            &["--system-prompt", "Say one thing."],
        ] {
            assert!(has(pair), "{pair:?} missing from {cmd:?}");
        }
        // The message comes after `--`, so it can never read as a flag.
        assert_eq!(cmd[cmd.len() - 2], "--");
        assert!(!pi_command(None, "s").contains(&"--model".to_owned()));
    }

    #[test]
    fn reads_the_result_or_plain_output_and_gives_up_in_time() {
        let dir = std::env::temp_dir();
        let sh = |script: &str| vec!["sh".to_string(), "-c".into(), script.into()];
        let t = Duration::from_secs(5);
        assert_eq!(
            ask(
                &sh(r#"cat >/dev/null; echo '{"result":"hi"}'"#),
                "x",
                &dir,
                t
            )
            .unwrap(),
            "hi"
        );
        assert_eq!(ask(&sh("cat"), "plain", &dir, t).unwrap(), "plain");
        assert!(ask(&sh("exit 3"), "", &dir, t).is_err());
        // The sleeps far outlast the limit, so only waiting for one can reach it:
        // a loaded machine stalls for seconds (backlog #695).
        let limit = Duration::from_secs(30);
        let start = Instant::now();
        assert!(ask(&sh("sleep 60"), "", &dir, Duration::from_millis(200)).is_err());
        let took = start.elapsed();
        assert!(took < limit, "gave up only after {took:?}");
        // Exits, but a child it left behind keeps stdout open.
        let start = Instant::now();
        assert!(
            ask(
                &sh("sleep 60 & echo hi"),
                "",
                &dir,
                Duration::from_millis(300)
            )
            .is_err()
        );
        let took = start.elapsed();
        assert!(took < limit, "waited {took:?} on the child left behind");
    }
}
