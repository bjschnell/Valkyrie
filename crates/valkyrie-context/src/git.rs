//! Git, run in a checkout an agent controls (backlog #323).
//!
//! An agent can write its repository's config and `.gitattributes`, and the
//! daemon runs outside any sandbox the agent is in. Left alone, a read as plain
//! as `git status` runs what that config names: a `core.fsmonitor`, the clean or
//! process filter of a driver `.gitattributes` picks, a hook from
//! `core.hooksPath`, and a merge, as `git merge-tree`, runs a merge driver. Every daemon read of a session's checkout goes through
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
    env: Vec<(String, String)>,
}

impl Git {
    /// Git in `dir`, each command allowed `timeout`. Reads the repository's config
    /// once, for the filter drivers to turn off.
    pub fn at(dir: &Path, timeout: Duration) -> Git {
        Git {
            dir: dir.to_path_buf(),
            hardening: hardening(dir),
            timeout,
            env: Vec::new(),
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

    /// The same, with `key` set to `value` in each command's environment: for
    /// `GIT_INDEX_FILE` and the like.
    pub fn with_env(mut self, key: &str, value: &str) -> Git {
        self.env.push((key.to_owned(), value.to_owned()));
        self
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
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        cmd
    }

    /// Runs one command: its standard output, or an error when it failed, didn't
    /// start or took too long.
    pub fn run(&self, args: &[&str]) -> Result<Vec<u8>> {
        let (code, out) = self.output(args)?;
        if code != Some(0) {
            bail!("git {} failed", args.join(" "));
        }
        Ok(out)
    }

    /// Runs one command: its exit code and standard output, whatever the code,
    /// for a command whose code says something (`merge-tree`'s 1 is a conflict).
    /// An error when it didn't start or took too long.
    pub fn output(&self, args: &[&str]) -> Result<(Option<i32>, Vec<u8>)> {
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
        Ok((status.code(), out))
    }
}

/// `-c` settings that turn off what a repository's config could make git run
/// while reading: its fsmonitor, hooks, every clean, smudge and process filter it
/// names, every merge driver, and the external diff. Reading the config itself
/// runs nothing. A merge driver turned off this way fails, so the merge reports
/// its file as conflicting rather than running anything.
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
            r"^(filter|merge)\.",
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
    // Three-part names only: `merge.ff` and the like name no driver.
    let drivers = |kind: &str| {
        let mut found: Vec<&str> = names
            .lines()
            .filter_map(|l| {
                l.strip_prefix(kind)?
                    .strip_prefix('.')?
                    .rsplit_once('.')
                    .map(|(d, _)| d)
            })
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    };
    for d in drivers("filter") {
        for key in ["clean", "smudge", "process"] {
            out.push("-c".into());
            out.push(format!("filter.{d}.{key}="));
        }
    }
    for d in drivers("merge") {
        out.push("-c".into());
        out.push(format!("merge.{d}.driver="));
    }
    out
}
