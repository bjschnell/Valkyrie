//! Git, run in a checkout an agent controls (backlog #323).
//!
//! An agent can write its repository's config and `.gitattributes`, and the
//! daemon runs outside any sandbox the agent is in. Left alone, a read as plain
//! as `git status` runs what that config names: a `core.fsmonitor`, the clean or
//! process filter of a driver `.gitattributes` picks, a hook from
//! `core.hooksPath`. Every daemon read of a session's checkout goes through
//! [`Git`], which turns those off and gives each command a time limit.

use anyhow::{Context, Result, bail};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use valkyrie_proto::NoWindow;

/// The most of a command's output read; past it the command is stopped by its
/// time limit.
const MAX_OUTPUT: u64 = 16 << 20;

/// Git commands in one directory, each with the repository's command-running
/// settings turned off and a time limit.
#[derive(Debug, Clone)]
pub struct Git {
    dir: PathBuf,
    hardening: Vec<String>,
    timeout: Duration,
}

impl Git {
    /// Git in `dir`, each command allowed `timeout`. Reads the repository's config
    /// once, for the filter drivers to turn off.
    pub fn at(dir: &Path, timeout: Duration) -> Git {
        Git {
            dir: dir.to_path_buf(),
            hardening: hardening(dir),
            timeout,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The same settings, run from `dir`: another folder of the same checkout.
    pub(crate) fn moved_to(self, dir: &Path) -> Git {
        Git {
            dir: dir.to_path_buf(),
            ..self
        }
    }

    /// `git <args>` in the directory with the hardening and its environment, input
    /// from nowhere and errors dropped: for a caller that wires its output itself.
    /// It has no time limit; [`Git::run`] does.
    pub fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new("git");
        cmd.no_window()
            .args(&self.hardening)
            .args(args)
            .current_dir(&self.dir)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        cmd
    }

    /// Runs one command: its standard output, or an error when it failed, didn't
    /// start or took too long.
    pub fn run(&self, args: &[&str]) -> Result<Vec<u8>> {
        let mut child = self
            .command(args)
            .stdout(Stdio::piped())
            .spawn()
            .context("run git")?;
        let mut stdout = child.stdout.take().context("git's output")?;
        // Read beside the wait, so a full pipe can't stall it.
        let reader = std::thread::spawn(move || {
            let mut out = Vec::new();
            let _ = (&mut stdout).take(MAX_OUTPUT).read_to_end(&mut out);
            out
        });
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                bail!("git {} took too long", args.first().unwrap_or(&""));
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let out = reader.join().unwrap_or_default();
        if !status.success() {
            bail!("git {} failed", args.join(" "));
        }
        Ok(out)
    }
}

/// `-c` settings that turn off what a repository's config could make git run
/// while reading: its fsmonitor, hooks, every clean, smudge and process filter it
/// names, and the external diff. Reading the config itself runs nothing.
///
/// A diff driver's `textconv` and `command` can't be turned off this way (an empty
/// one is an error), so a diff that prints changes passes `--no-textconv` and
/// `--no-ext-diff` itself.
fn hardening(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = [
        "core.fsmonitor=false",
        "core.untrackedCache=false",
        "core.hooksPath=/dev/null",
        "diff.external=",
    ]
    .iter()
    .flat_map(|c| ["-c".to_string(), (*c).to_string()])
    .collect();
    let names = Command::new("git")
        .no_window()
        .args([
            "-c",
            "core.fsmonitor=false",
            "config",
            "--name-only",
            "--get-regexp",
            r"^filter\.",
        ])
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let mut drivers: Vec<&str> = names
        .lines()
        .filter_map(|l| l.strip_prefix("filter.")?.rsplit_once('.').map(|(d, _)| d))
        .collect();
    drivers.sort_unstable();
    drivers.dedup();
    for d in drivers {
        for key in ["clean", "smudge", "process"] {
            out.push("-c".into());
            out.push(format!("filter.{d}.{key}="));
        }
    }
    out
}
