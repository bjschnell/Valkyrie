//! Scheduled jobs (backlog #451): Valkyrie's own cron. Claude Code's cron
//! lives and dies with one session, and Codex has none (decision #102), so the
//! daemon starts each run itself: a headless agent turn (`claude -p`, `codex
//! exec`, `pi -p`) or a plain command, as an unattended session (#450) whose
//! end files a report.
//!
//! The jobs, when each last fired and every run are kept in one file per
//! daemon, so they outlive restarts and upgrades. A fire missed while the
//! daemon was down runs once when it's back, however many were missed. A run
//! still going when its job fires again makes that fire a skip. A run that
//! outlasts its job's timeout is killed and reported as a failure. An agent run
//! due once the week's quota is spent waits for the reset, then runs once
//! (backlog #706).
//!
//! An agent job names the account it runs as (`JobEnv`): there is no default.
//! An env file is read when the job fires, refused if anyone but its owner can
//! read it, and its values go only into that run's environment: never into the
//! job file, the logs or the restore file. A run is spawned on the ordinary
//! path, so the daemon's agent markers are stripped from it as from any
//! session. An unattended session counts as an agent to the daemon (see
//! `context.rs`), so nothing a job runs can merge, ship or accept.
//!
//! Adding, changing, removing, pausing or running a job is the user's (#479).
//! An agent can draft one (backlog #522): the proposal is kept beside the jobs,
//! never scheduled, and waits in Needs you until the user approves it, which is
//! what adds or changes the job. A proposal is checked without reading its env
//! file: only that the path is a file its owner alone can read.

use crate::Registry;
use crate::cron::Cron;
use crate::lock::Locked;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use valkyrie_proto::{
    Job, JobAction, JobEnv, JobProposal, JobRun, JobRunRecord, JobView, Place, PushPolicy,
    QuotaHeld, Reply, RunUsage, Size, SpawnSpec, Trigger, Unattended,
};

/// Between looks at the jobs and their runs.
const TICK: Duration = Duration::from_secs(10);
/// Before the first look, so a restart's sessions are back to be seen.
const FIRST: Duration = Duration::from_secs(5);
/// A fire found this late is a missed one, not an on-time one.
const LATE_MS: u64 = 2 * 60 * 1000;
/// Runs kept per job, and in all.
const KEEP_PER_JOB: usize = 100;
const KEEP_ALL: usize = 2000;
/// A run's screen size: nobody looks at it while it runs.
const SIZE: Size = Size {
    cols: 120,
    rows: 40,
};
/// An open run: its id, session, start and its job's timeout.
/// An open run: its id, session, start, job name, and that job if it's still kept.
type OpenRun = (u64, (u32, u64), u64, String, Option<Job>);

/// A finished run's session stays this long to look at, then closes.
const CLOSE_AFTER_MS: u64 = 3_600_000;
pub(crate) const AGENTS: [&str; 3] = ["claude", "codex", "pi"];
/// Proposals kept waiting at most: a newer one past this drops the oldest.
const KEEP_PROPOSALS: usize = 20;

#[derive(Default, Serialize, Deserialize)]
struct Book {
    #[serde(default)]
    jobs: Vec<Entry>,
    #[serde(default)]
    next_run: u64,
    /// Oldest first.
    #[serde(default)]
    runs: Vec<JobRunRecord>,
    /// Jobs agents drafted, waiting on the user (backlog #522), oldest first.
    #[serde(default)]
    proposals: Vec<JobProposal>,
    #[serde(default)]
    next_proposal: u64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    job: Job,
    /// The scheduler had looked at this job's line up to here (ms): the next
    /// fire is the first after it.
    since_ms: u64,
    /// Why its due run waits for the week's quota (backlog #706).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    held: Option<QuotaHeld>,
    /// The run owed has waited for the quota, whatever it waits for now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    waited: bool,
}

impl Entry {
    fn new(job: Job, now: u64) -> Self {
        Self {
            job,
            since_ms: now,
            held: None,
            waited: false,
        }
    }

    /// Looked at up to `now`: no run is owed for before it.
    fn passed(&mut self, now: u64) {
        self.since_ms = now;
        self.held = None;
        self.waited = false;
    }
}

/// The jobs as clients see them, and the proposals waiting on the user,
/// pushed to queue watchers on each change.
pub(crate) type Held = Arc<(Vec<JobView>, Vec<JobProposal>)>;

pub struct Jobs {
    book: Mutex<Book>,
    path: PathBuf,
    tx: tokio::sync::watch::Sender<Held>,
}

impl Jobs {
    /// The sessions of runs not settled yet, with their `created_unix`.
    pub(crate) fn open_sessions(&self) -> Vec<(valkyrie_proto::SessionId, u64)> {
        let book = self.book.locked();
        book.runs
            .iter()
            .filter(|r| r.ended_ms.is_none())
            .filter_map(|r| r.session)
            .collect()
    }

    pub fn load(path: PathBuf) -> Self {
        let book = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let held = Arc::new((
            Self::views(&book, now_ms(), &jiff::tz::TimeZone::system()),
            book.proposals.clone(),
        ));
        Self {
            book: Mutex::new(book),
            path,
            tx: tokio::sync::watch::Sender::new(held),
        }
    }

    /// The jobs' views, now and on every change (backlog #477).
    pub(crate) fn subscribe(&self) -> tokio::sync::watch::Receiver<Held> {
        self.tx.subscribe()
    }

    /// Tells watchers about `book`, if what they'd see changed.
    fn publish(&self, book: &Book) {
        let views = (
            Self::views(book, now_ms(), &jiff::tz::TimeZone::system()),
            book.proposals.clone(),
        );
        self.tx.send_if_modified(|held| {
            if **held == views {
                return false;
            }
            *held = Arc::new(views);
            true
        });
    }

    fn save(&self, book: &Book) {
        let write = || -> Result<()> {
            if let Some(dir) = self.path.parent() {
                valkyrie_proto::ensure_private_dir(dir)?;
            }
            let tmp = self.path.with_extension("json.tmp");
            let mut f = valkyrie_proto::private_file()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&tmp)?;
            std::io::Write::write_all(&mut f, serde_json::to_string(book)?.as_bytes())?;
            std::fs::rename(&tmp, &self.path)?;
            Ok(())
        };
        if let Err(e) = write() {
            tracing::warn!("couldn't save jobs: {e:#}");
        }
        self.publish(book);
    }

    fn views(book: &Book, now: u64, tz: &jiff::tz::TimeZone) -> Vec<JobView> {
        book.jobs
            .iter()
            .map(|e| JobView {
                job: e.job.clone(),
                next_ms: (!e.job.paused)
                    .then(|| {
                        Cron::parse(&e.job.cron)
                            .ok()?
                            .next_after(e.since_ms.max(now), tz)
                    })
                    .flatten(),
                held: e.held.clone(),
                last: book
                    .runs
                    .iter()
                    .rev()
                    .find(|r| r.job == e.job.name)
                    .cloned(),
            })
            .collect()
    }

    fn record(&self, book: &mut Book, mut run: JobRunRecord) -> JobRunRecord {
        book.next_run += 1;
        run.id = book.next_run;
        book.runs.push(run.clone());
        prune(&mut book.runs);
        run
    }
}

/// Drops the oldest finished runs past the caps.
fn prune(runs: &mut Vec<JobRunRecord>) {
    let mut per: std::collections::HashMap<String, usize> = Default::default();
    let mut keep = vec![true; runs.len()];
    for (i, r) in runs.iter().enumerate().rev() {
        let n = per.entry(r.job.clone()).or_default();
        *n += 1;
        if *n > KEEP_PER_JOB && r.ended_ms.is_some() {
            keep[i] = false;
        }
    }
    let mut i = 0;
    runs.retain(|_| {
        i += 1;
        keep[i - 1]
    });
    if runs.len() > KEEP_ALL {
        let over = runs.len() - KEEP_ALL;
        runs.drain(..over);
    }
}

/// What a job's line owes at `now`, given it was looked at up to `since`: a
/// fire on time, a missed one, or none.
pub(crate) fn due(cron: &Cron, since: u64, now: u64, tz: &jiff::tz::TimeZone) -> Option<Trigger> {
    let next = cron.next_after(since, tz)?;
    if next > now {
        return None;
    }
    Some(if now - next > LATE_MS {
        Trigger::Missed
    } else {
        Trigger::Schedule
    })
}

/// How far a check may look at a job's env file.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum EnvFile {
    /// Read it, as a fire will: the user's add or edit.
    Read,
    /// Only that it's a file its owner alone can read: an agent's proposal
    /// (backlog #522), which never reads what's in it.
    Stat,
}

/// Refuses a job that can't run as it stands.
pub(crate) fn check(job: &Job) -> Result<()> {
    check_with(job, EnvFile::Read)
}

/// Refuses a job that can't run as it stands, looking at its env file only as
/// far as `env_file` allows.
pub(crate) fn check_with(job: &Job, env_file: EnvFile) -> Result<()> {
    let name = job.name.trim();
    ensure!(!name.is_empty(), "a job needs a name");
    ensure!(
        name == job.name && name.len() <= 64 && !name.chars().any(|c| c.is_control()),
        "a job's name is at most 64 characters, without leading or trailing spaces"
    );
    Cron::parse(&job.cron).with_context(|| format!("cron line {:?}", job.cron))?;
    ensure!(
        job.folder.is_absolute(),
        "the folder must be an absolute path: {}",
        job.folder.display()
    );
    ensure!(
        job.folder.is_dir(),
        "no such folder: {}",
        job.folder.display()
    );
    ensure!(job.timeout_secs() > 0, "a timeout of 0");
    match &job.run {
        JobRun::Agent {
            agent,
            model,
            prompt,
            env,
            ..
        } => {
            ensure!(
                AGENTS.contains(&agent.as_str()),
                "unknown agent {agent:?}: claude, codex or pi"
            );
            ensure!(!model.trim().is_empty(), "an agent job pins its model");
            if let JobRun::Agent {
                fallback_model: Some(fallback),
                ..
            } = &job.run
            {
                ensure!(
                    !fallback.trim().is_empty() && fallback != model,
                    "a fallback model is another model than the job's"
                );
            }
            ensure!(!prompt.trim().is_empty(), "an agent job needs a prompt");
            if let JobEnv::File(path) = env {
                look_at_env_file(path, env_file)?;
            }
            command(job, &job.folder)?;
        }
        JobRun::Command { argv, env } => {
            ensure!(
                !argv.is_empty() && !argv[0].is_empty(),
                "a command job needs a program"
            );
            if let JobEnv::File(path) = env {
                look_at_env_file(path, env_file)?;
            }
        }
    }
    Ok(())
}

fn look_at_env_file(path: &Path, how: EnvFile) -> Result<()> {
    match how {
        EnvFile::Read => read_env_file(path).map(drop),
        EnvFile::Stat => stat_env_file(path),
    }
}

/// Refuses a job whose program a fire couldn't start: a command's (backlog
/// #517), or its agent, which runs by its bare name (#520). It looks where the spawn will: a bare name on the run's PATH, which is the
/// daemon's unless the job's env file sets one, and a path from the folder. Only
/// for a job being added or edited: one that breaks later still fails at its fire.
fn check_program(job: &Job, env_file: EnvFile) -> Result<()> {
    let (name, env) = match &job.run {
        JobRun::Agent { agent, env, .. } => (agent.as_str(), env),
        JobRun::Command { argv, env } => (argv[0].as_str(), env),
    };
    let program = Path::new(name);
    if let Some(rest) = name.strip_prefix("~/") {
        bail!(
            "~ isn't expanded in a job's program: write it in full, {}",
            valkyrie_proto::home_dir().join(rest).display()
        );
    }
    use std::path::Component;
    if program.is_absolute()
        || matches!(
            program.components().next(),
            Some(Component::CurDir | Component::ParentDir)
        )
    {
        let path = job.folder.join(program);
        ensure!(
            !path.is_dir(),
            "{} is a folder, not a program",
            path.display()
        );
        let Some(found) = as_program(&path) else {
            bail!("no such program: {}", path.display());
        };
        ensure!(executable(&found), not_executable(&found));
        return Ok(());
    }
    // A bare name is looked for on the run's PATH, which its env file can set:
    // a proposal can't read that, so the user's approval checks it.
    if env_file == EnvFile::Stat && matches!(env, JobEnv::File(_)) {
        return Ok(());
    }
    let of_file = run_env(job)?
        .into_iter()
        .rev()
        .find_map(|(key, value)| (key == "PATH").then_some(value).flatten());
    let whose = match (env, &of_file) {
        (JobEnv::File(file), Some(_)) => format!("the PATH in {}", file.display()),
        _ => "the daemon's PATH, which can differ from your shell's".to_owned(),
    };
    let path = of_file
        .as_ref()
        .map(Into::into)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    let mut blocked = None;
    for dir in std::env::split_paths(&path) {
        let Some(found) = as_program(&job.folder.join(dir).join(program)) else {
            continue;
        };
        if executable(&found) {
            return Ok(());
        }
        blocked.get_or_insert(found);
    }
    if let Some(found) = blocked {
        bail!(not_executable(&found));
    }
    if program.components().count() > 1 && as_program(&job.folder.join(program)).is_some() {
        bail!("{name} is looked for on PATH, not in the job's folder: write ./{name}");
    }
    let fix = match (&job.run, &of_file) {
        (JobRun::Command { .. }, _) => "give its full path",
        (JobRun::Agent { .. }, Some(_)) => "add the folder it's in there",
        (JobRun::Agent { .. }, None) => {
            "install it there, or give the job an env file that sets PATH"
        }
    };
    bail!("{name} isn't on {whose}: {fix}");
}

/// `path` if it's a file, or on Windows with one of the extensions a program has.
fn as_program(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_owned());
    }
    if !cfg!(windows) {
        return None;
    }
    let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    extensions
        .split(';')
        .filter_map(|ext| ext.strip_prefix('.'))
        .map(|ext| path.with_extension(ext))
        .find(|p| p.is_file())
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(path.as_os_str().as_bytes())
        // SAFETY: a NUL-terminated string that outlives the call.
        .is_ok_and(|p| unsafe { libc::access(p.as_ptr(), libc::X_OK) } == 0)
}

#[cfg(not(unix))]
fn executable(_: &Path) -> bool {
    true
}

fn not_executable(path: &Path) -> String {
    let shown = path.display();
    let with = match path.extension().and_then(|e| e.to_str()) {
        Some("py") => format!(", or run it as python3 {shown}"),
        Some("sh") => format!(", or run it as sh {shown}"),
        _ => String::new(),
    };
    format!("{shown} isn't executable: chmod +x it{with}")
}

/// The program a fire runs. A prompt from a file is read now.
pub(crate) fn command(job: &Job, folder: &Path) -> Result<Vec<String>> {
    let JobRun::Agent {
        agent,
        model,
        prompt,
        permission,
        allowed_tools,
        mcp_config,
        ..
    } = &job.run
    else {
        let JobRun::Command { argv, .. } = &job.run else {
            unreachable!()
        };
        return Ok(argv.clone());
    };
    let prompt = match prompt.strip_prefix('@') {
        Some(file) => {
            let path = folder.join(file);
            std::fs::read_to_string(&path)
                .with_context(|| format!("reading the prompt from {}", path.display()))?
        }
        None => prompt.clone(),
    };
    let prompt = prompt.trim().to_owned();
    ensure!(!prompt.is_empty(), "the prompt is empty");
    // It goes last, where a leading dash would read as an option.
    ensure!(!prompt.starts_with('-'), "a prompt can't start with '-'");
    let s = |x: &str| x.to_owned();
    let mut argv = Vec::new();
    match agent.as_str() {
        "claude" => {
            argv.extend([s("claude"), s("--model"), model.clone()]);
            if let Some(mode) = permission {
                argv.extend([s("--permission-mode"), mode.clone()]);
            }
            if let Some(path) = mcp_config {
                argv.extend([
                    s("--mcp-config"),
                    path.display().to_string(),
                    s("--strict-mcp-config"),
                ]);
            }
            // One `=` each: the flag takes several values, and would take the
            // prompt as one.
            argv.extend(allowed_tools.iter().map(|t| format!("--allowedTools={t}")));
            argv.extend([s("-p"), prompt]);
        }
        "codex" => {
            ensure!(
                allowed_tools.is_empty(),
                "codex has no allowed-tools list; its permission is its sandbox"
            );
            ensure!(
                mcp_config.is_none(),
                "codex reads MCP servers from its own config"
            );
            argv.extend([s("codex"), s("exec"), s("-m"), model.clone()]);
            let sandbox = permission.as_deref().unwrap_or("read-only");
            argv.extend([
                s("--sandbox"),
                s(sandbox),
                s("--skip-git-repo-check"),
                prompt,
            ]);
        }
        "pi" => {
            ensure!(
                permission.is_none(),
                "pi has no permission mode; give its tools"
            );
            ensure!(
                mcp_config.is_none(),
                "pi reads MCP servers from its own config"
            );
            argv.extend([s("pi"), s("-p"), s("--model"), model.clone()]);
            if allowed_tools.is_empty() {
                argv.push(s("--no-tools"));
            } else {
                argv.extend([s("--tools"), allowed_tools.join(",")]);
            }
            argv.push(prompt);
        }
        other => bail!("unknown agent {other:?}"),
    }
    Ok(argv)
}

/// Refuses an env file that isn't an absolute path to a file its owner alone
/// can read. Its contents are never opened.
fn stat_env_file(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute(),
        "the env file must be an absolute path: {}",
        path.display()
    );
    let meta = std::fs::metadata(path)
        .with_context(|| format!("reading the env file {}", path.display()))?;
    ensure!(meta.is_file(), "{} is not a file", path.display());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        ensure!(
            mode & 0o077 == 0,
            "{} can be read by others (mode {:o}): chmod 600 it",
            path.display(),
            mode & 0o777
        );
    }
    Ok(())
}

/// An env file's variables. Refused unless only its owner can read it, since
/// it holds an account's credentials.
pub(crate) fn read_env_file(path: &Path) -> Result<Vec<(String, Option<String>)>> {
    stat_env_file(path)?;
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading the env file {}", path.display()))?;
    let mut vars = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        // Only the line number: the line may be a secret.
        let Some((key, value)) = line.split_once('=') else {
            bail!("{} line {}: not KEY=VALUE", path.display(), n + 1);
        };
        let key = key.trim();
        ensure!(
            !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "{} line {}: a bad variable name",
            path.display(),
            n + 1
        );
        let value = value.trim();
        let value = ['"', '\'']
            .iter()
            .find_map(|q| value.strip_prefix(*q)?.strip_suffix(*q))
            .unwrap_or(value);
        vars.push((key.to_owned(), Some(value.to_owned())));
    }
    Ok(vars)
}

/// A run's environment: its env file's variables, or nothing beyond what every
/// session gets.
fn run_env(job: &Job) -> Result<Vec<(String, Option<String>)>> {
    let env = match &job.run {
        JobRun::Agent { env, .. } | JobRun::Command { env, .. } => env,
    };
    match env {
        JobEnv::Inherit => Ok(Vec::new()),
        JobEnv::File(path) => read_env_file(path),
    }
}

/// The agent whose plan a run of `job` spends, for `quota_held`; `None` when it
/// isn't on the plan the quota is read from: a command, an env file (the account
/// the job names instead of the daemon's login), or pi on another provider's
/// model or a local one.
fn on_plan(job: &Job) -> Option<&str> {
    match &job.run {
        JobRun::Agent {
            agent,
            model,
            env: JobEnv::Inherit,
            ..
        } => (agent != "pi" || model.starts_with("anthropic/") || model.starts_with("claude"))
            .then_some(agent),
        _ => None,
    }
}

fn agent_of(job: &Job) -> &str {
    match &job.run {
        JobRun::Agent { agent, .. } => agent,
        JobRun::Command { .. } => "generic",
    }
}

/// `job` on its fallback model, if it has one: what runs after its model
/// server couldn't be reached (#454). It has no fallback of its own.
fn on_fallback(job: &Job) -> Option<(Job, String)> {
    let mut job = job.clone();
    let JobRun::Agent {
        model,
        fallback_model,
        ..
    } = &mut job.run
    else {
        return None;
    };
    let fallback = fallback_model.take()?;
    *model = fallback.clone();
    Some((job, fallback))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

/// Looks at the jobs every `TICK`: fires what's due and settles runs that ended
/// or ran out of time.
pub(crate) async fn run(registry: Arc<Registry>) {
    let every = std::env::var("VALK_JOBS_EVERY_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map_or(TICK, Duration::from_millis);
    tokio::time::sleep(FIRST.min(every)).await;
    let mut interval = tokio::time::interval(every);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        // Handing over to a new build: it looks next, with the same file.
        if registry.frozen.load(std::sync::atomic::Ordering::SeqCst) {
            continue;
        }
        let r = registry.clone();
        let _ = tokio::task::spawn_blocking(move || r.tick_jobs(now_ms())).await;
    }
}

impl Registry {
    fn tick_jobs(&self, now: u64) {
        self.settle_runs(now);
        let tz = jiff::tz::TimeZone::system();
        let owed: Vec<(Job, Trigger)> = {
            let jobs = &self.host_jobs();
            let mut book = jobs.book.locked();
            let mut owed = Vec::new();
            let mut moved = false;
            for e in &mut book.jobs {
                let Ok(cron) = Cron::parse(&e.job.cron) else {
                    continue;
                };
                if let Some(trigger) = due(&cron, e.since_ms, now, &tz) {
                    // Still due on the next look, until the week's quota resets.
                    let held = on_plan(&e.job)
                        .filter(|_| !e.job.paused)
                        .and_then(|agent| self.quota_held(agent, now / 1000));
                    if held != e.held {
                        if let Some(held) = &held {
                            tracing::info!(job = %e.job.name, why = held.why, "run held");
                        }
                        e.held = held;
                        moved = true;
                    }
                    if e.held.is_some() {
                        e.waited = true;
                        continue;
                    }
                    // Or until there's memory for it.
                    let name = &e.job.name;
                    if !e.job.paused
                        && matches!(e.job.run, JobRun::Agent { .. })
                        && (self.memory_held(&format!("job {name}"), &format!("job {name}"), None))
                            .is_some()
                    {
                        continue;
                    }
                    // However many were missed, one run.
                    let trigger = if e.waited { Trigger::Held } else { trigger };
                    e.passed(now);
                    if !e.job.paused {
                        owed.push((e.job.clone(), trigger));
                    }
                }
            }
            if moved || !owed.is_empty() {
                jobs.save(&book);
            }
            owed
        };
        for (job, trigger) in owed {
            if let Err(e) = self.fire(&job, trigger, now) {
                tracing::warn!(job = %job.name, "job didn't fire: {e:#}");
            }
        }
    }

    fn host_jobs(&self) -> Arc<Jobs> {
        self.jobs.clone()
    }

    /// Starts a run of `job`. A run still going makes a scheduled fire a skip,
    /// and a run by hand an error.
    fn fire(&self, job: &Job, trigger: Trigger, now: u64) -> Result<JobRunRecord> {
        let jobs = self.host_jobs();
        let running = {
            let book = jobs.book.locked();
            book.runs
                .iter()
                .rev()
                .find(|r| r.job == job.name && r.ended_ms.is_none() && r.session.is_some())
                .and_then(|r| r.session)
        };
        let mut run = JobRunRecord {
            id: 0,
            job: job.name.clone(),
            trigger,
            started_ms: now,
            ended_ms: None,
            session: None,
            exit: None,
            ok: None,
            why: None,
            report: None,
            quiet: false,
            usage: None,
        };
        if let Some((session, _)) = running {
            if matches!(trigger, Trigger::Now | Trigger::Retry) {
                bail!("{} is still running (session {session})", job.name);
            }
            run.ended_ms = Some(now);
            run.ok = Some(false);
            run.why = Some(format!("skipped: still running (session {session})"));
            let mut book = jobs.book.locked();
            let run = jobs.record(&mut book, run);
            jobs.save(&book);
            return Ok(run);
        }
        // A fallback run's report and tab say so (#454): its job's own name stays
        // on the run, for its history.
        let label = match (&job.run, trigger) {
            (JobRun::Agent { model, .. }, Trigger::Fallback) => {
                format!("{} (fallback {model})", job.name)
            }
            _ => job.name.clone(),
        };
        let started = command(job, &job.folder).and_then(|command| {
            let spec = SpawnSpec {
                command,
                cwd: Some(job.folder.clone()),
                name: Some(format!("job: {label}")),
                size: SIZE,
                env: run_env(job)?,
                profile: job.profile,
                unattended: Some(Unattended {
                    job: label.clone(),
                    job_name: Some(job.name.clone()),
                    push: job.push,
                    quiet: job.quiet,
                    reports: job.reports,
                    ..Default::default()
                }),
                ..Default::default()
            };
            match crate::spawn(self, spec)? {
                Reply::Session { info } => Ok((info.id, info.created_unix)),
                _ => bail!("the spawn didn't start a session"),
            }
        });
        match started {
            Ok(session) => {
                tracing::info!(job = %job.name, session = session.0, ?trigger, "job fired");
                run.session = Some(session);
            }
            Err(e) => {
                // Nobody is watching: the failure is a report, as a failed run's is.
                let why = format!("couldn't start: {e:#}");
                tracing::warn!(job = %job.name, "{why}");
                let report = self.host.reports.file(
                    (0, 0),
                    job.folder.clone(),
                    agent_of(job),
                    &Unattended {
                        job: label.clone(),
                        job_name: Some(job.name.clone()),
                        push: job.push,
                        quiet: false,
                        reports: job.reports,
                        place: self.place_for(job.reports, &job.folder),
                    },
                    crate::reports::Ending {
                        ok: false,
                        why: Some("couldn't start".to_owned()),
                        message: format!("{e:#}"),
                    },
                    now,
                );
                run.ended_ms = Some(now);
                run.ok = Some(false);
                run.why = Some(why);
                run.report = Some(report.id);
            }
        }
        let mut book = jobs.book.locked();
        let run = jobs.record(&mut book, run);
        jobs.save(&book);
        Ok(run)
    }

    /// Settles the runs still open: an ended session finishes its run, one
    /// past its timeout is killed, and one gone with a restart is lost.
    fn settle_runs(&self, now: u64) {
        let jobs = self.host_jobs();
        let open: Vec<OpenRun> = {
            let book = jobs.book.locked();
            book.runs
                .iter()
                .filter(|r| r.ended_ms.is_none())
                .filter_map(|r| {
                    let job = book
                        .jobs
                        .iter()
                        .find(|e| e.job.name == r.job)
                        .map(|e| e.job.clone());
                    Some((r.id, r.session?, r.started_ms, r.job.clone(), job))
                })
                .collect()
        };
        self.close_finished(now);
        if open.is_empty() {
            return;
        }
        let mut done = Vec::new();
        for (id, (sid, created), started, name, job) in open {
            #[cfg(all(test, unix))]
            SETTLING.with(|f| f.borrow().as_ref().map(|f| f(sid)));
            let session = self
                .get(sid)
                .ok()
                .filter(|s| s.info().created_unix == created);
            // Its exit first, then its report: a session files that as it
            // exits, so one that ends in between still has it (#512).
            let exit = session.as_ref().map(|s| s.exit_status());
            let report = self
                .host
                .reports
                .subscribe()
                .borrow()
                .iter()
                .find(|r| r.session == sid && r.started == created)
                .cloned();
            let Some(session) = session else {
                let why = "lost: its session is gone";
                // Nobody saw it end: unless it filed one before it went, the
                // loss is its report, pushed as its job says (#478).
                let report = report.or_else(|| {
                    let (cwd, agent, push, place) = match &job {
                        Some(j) => (
                            j.folder.clone(),
                            agent_of(j),
                            j.push,
                            self.place_for(j.reports, &j.folder),
                        ),
                        None => (PathBuf::new(), "", PushPolicy::default(), Place::default()),
                    };
                    Some(
                        self.host.reports.file(
                            (sid, created),
                            cwd,
                            agent,
                            &Unattended {
                                job_name: Some(name.clone()),
                                job: name,
                                push,
                                place,
                                ..Default::default()
                            },
                            crate::reports::Ending {
                                ok: false,
                                why: Some(why.to_owned()),
                                message:
                                    "The daemon restarted and the run's session didn't come back."
                                        .to_owned(),
                            },
                            now,
                        ),
                    )
                });
                done.push((id, None, report, None, Some(why.to_owned()), false));
                continue;
            };
            match exit.flatten() {
                Some(exit) => {
                    let usage = session.chat_path().and_then(|p| usage(&p));
                    // Read after its exit: the session marks it quiet under
                    // the lock that marks it exited (#514, #512).
                    let quiet = report.is_none() && session.went_quiet();
                    done.push((id, exit, report, usage, None, quiet));
                }
                None => {
                    let limit = u64::from(
                        job.as_ref()
                            .map_or(valkyrie_proto::job::DEFAULT_TIMEOUT_SECS, Job::timeout_secs),
                    );
                    if now.saturating_sub(started) > limit * 1000 {
                        let why = format!("timed out after {}", human_secs(limit));
                        tracing::warn!(session = sid, "{why}: killing the run");
                        session.time_out(why);
                    }
                }
            }
        }
        if done.is_empty() {
            return;
        }
        let mut book = jobs.book.locked();
        let mut fallbacks = Vec::new();
        let mut ended = Vec::new();
        let Book {
            jobs: kept, runs, ..
        } = &mut *book;
        for (id, exit, report, usage, lost, quiet) in done {
            let Some(run) = runs.iter_mut().find(|r| r.id == id) else {
                continue;
            };
            run.ended_ms = Some(now);
            run.exit = exit;
            run.usage = usage;
            run.report = report.as_ref().map(|r| r.id);
            run.quiet = quiet;
            let (ok, why) = match (&report, &lost) {
                (Some(r), _) => (r.ok, r.why.clone()),
                (None, Some(lost)) => (false, Some(lost.clone())),
                (None, None) => match exit {
                    Some(0) => (true, None),
                    Some(code) => (false, Some(format!("exited {code}"))),
                    None => (false, Some("ended without an exit code".to_owned())),
                },
            };
            // Its model server was down: the unreachable report stands, and the
            // job's fallback model runs once, at once (#454).
            let unreachable = why.as_deref() == Some(valkyrie_proto::report::UNREACHABLE);
            let fallback = kept
                .iter()
                .find(|e| e.job.name == run.job)
                .filter(|_| unreachable && run.trigger != Trigger::Fallback)
                .and_then(|e| on_fallback(&e.job));
            // Not onto a spent week, unless the user started the run (#706).
            let held = fallback
                .as_ref()
                .filter(|_| !matches!(run.trigger, Trigger::Now | Trigger::Retry))
                .and_then(|(job, _)| self.quota_why(on_plan(job)?, now / 1000));
            run.ok = Some(ok);
            run.why = match (&fallback, &held) {
                (Some((_, model)), Some(held)) => Some(format!(
                    "{}; didn't fall back to {model}: {held}",
                    why.unwrap_or_default()
                )),
                (Some((_, model)), None) => {
                    Some(format!("{}; fell back to {model}", why.unwrap_or_default()))
                }
                (None, _) => why,
            };
            fallbacks.extend(fallback.filter(|_| held.is_none()).map(|(job, _)| job));
            ended.push((run.id, run.job.clone()));
        }
        // A run that ended settles its job's earlier failures (#527): only
        // the latest waits in Needs you, and an ok run, quiet or not, clears
        // it. A fallback's report carries another label but the same job.
        let settled: Vec<u64> = runs
            .iter()
            .filter(|r| ended.iter().any(|(id, job)| r.id < *id && r.job == *job))
            .filter_map(|r| r.report)
            .collect();
        jobs.save(&book);
        drop(book);
        if !settled.is_empty() {
            self.host.reports.settle(&settled);
        }
        for job in fallbacks {
            if let Err(e) = self.fire(&job, Trigger::Fallback, now) {
                tracing::warn!(job = %job.name, "fallback didn't fire: {e:#}");
            }
        }
    }

    /// Closes the sessions of runs that ended `CLOSE_AFTER` ago, so a day of
    /// runs doesn't fill the tabs. Their reports stay.
    fn close_finished(&self, now: u64) {
        let ended: Vec<(u32, u64)> = {
            let book = self.jobs.book.locked();
            book.runs
                .iter()
                .filter(|r| {
                    r.ended_ms.is_some_and(|at| {
                        let age = now.saturating_sub(at);
                        (CLOSE_AFTER_MS..CLOSE_AFTER_MS + 24 * 3_600_000).contains(&age)
                    })
                })
                .filter_map(|r| r.session)
                .collect()
        };
        for (sid, created) in ended {
            if self
                .get(sid)
                .is_ok_and(|s| s.exited() && s.info().created_unix == created)
            {
                let _ = self.kill_session(sid);
            }
        }
    }

    /// Answers `ClientMsg::Jobs`.
    pub(crate) fn jobs_request(
        &self,
        action: JobAction,
        peer: Option<crate::context::Peer>,
    ) -> Result<Reply> {
        let jobs = self.host_jobs();
        let now = now_ms();
        let tz = jiff::tz::TimeZone::system();
        let list = |book: &Book| Reply::Jobs {
            jobs: Jobs::views(book, now, &tz),
            proposals: book.proposals.clone(),
        };
        // A job is lasting and runs later with nobody watching, on the user's
        // login and tools: adding, changing or starting one is the user's, as
        // merging is (backlog #479). Reading them is anyone's, and so is
        // drafting one for the user to approve (#522).
        let caller = self.caller(peer);
        let what = match &action {
            JobAction::List | JobAction::History { .. } | JobAction::Propose { .. } => None,
            JobAction::Answer { approve: true, .. } => Some("approving a job"),
            JobAction::Answer { approve: false, .. } => Some("rejecting a job"),
            JobAction::Put { replace: false, .. } => Some("adding a job"),
            JobAction::Put { replace: true, .. } => Some("editing a job"),
            JobAction::Remove { .. } => Some("removing a job"),
            JobAction::Pause { paused: true, .. } => Some("pausing a job"),
            JobAction::Pause { paused: false, .. } => Some("resuming a job"),
            JobAction::Run { retry: false, .. } => Some("running a job"),
            JobAction::Run { retry: true, .. } => Some("retrying a job"),
        };
        if let Some(what) = what
            && let Err(e) = caller.vouch(what)
        {
            // An agent asked to make a job has a way that the user approves.
            return Err(match &action {
                JobAction::Put { replace, .. } => anyhow::anyhow!(
                    "{e}, or propose it for the user to approve: valk jobs propose {} (MCP propose_job)",
                    if *replace { "edit" } else { "add" }
                ),
                _ => e,
            });
        }
        match action {
            JobAction::List => Ok(list(&jobs.book.locked())),
            JobAction::Put { job, replace } => {
                let job = *job;
                check(&job)?;
                check_program(&job, EnvFile::Read)?;
                let mut book = jobs.book.locked();
                put(&mut book, job, replace, now)?;
                jobs.save(&book);
                Ok(list(&book))
            }
            JobAction::Propose { job, replace } => {
                let job = *job;
                check_with(&job, EnvFile::Stat)?;
                check_program(&job, EnvFile::Stat)?;
                let by = caller.agent.clone().unwrap_or_else(|| "you".to_owned());
                let (session, session_name) = caller
                    .session
                    .as_ref()
                    .map(|s| {
                        let info = s.info();
                        (Some((info.id, info.created_unix)), Some(info.name))
                    })
                    .unwrap_or_default();
                let mut book = jobs.book.locked();
                let was = match book.jobs.iter().find(|e| e.job.name == job.name) {
                    Some(_) if !replace => bail!(
                        "there's already a job named {:?}: propose an edit to it",
                        job.name
                    ),
                    Some(e) if e.job == job => bail!("that's how {:?} already is", job.name),
                    Some(e) => Some(Box::new(e.job.clone())),
                    None if replace => bail!("no job named {:?}", job.name),
                    None => None,
                };
                // A newer draft from the same session replaces its last one.
                if session.is_some() {
                    book.proposals.retain(|p| p.session != session);
                }
                book.next_proposal += 1;
                let proposal = JobProposal {
                    id: book.next_proposal,
                    job,
                    was,
                    by,
                    session,
                    session_name,
                    made_ms: now,
                };
                book.proposals.push(proposal.clone());
                let over = book.proposals.len().saturating_sub(KEEP_PROPOSALS);
                book.proposals.drain(..over);
                jobs.save(&book);
                Ok(Reply::JobProposed {
                    proposal: Box::new(proposal),
                })
            }
            JobAction::Answer { id, approve, job } => {
                let proposal = {
                    let book = jobs.book.locked();
                    let Some(p) = book.proposals.iter().find(|p| p.id == id) else {
                        bail!("no job proposal {id}: answered already, or replaced");
                    };
                    p.clone()
                };
                if approve {
                    let job = job.map_or(proposal.job.clone(), |j| *j);
                    if proposal.was.is_some() {
                        ensure!(
                            job.name == proposal.job.name,
                            "an edit keeps its job's name, {:?}",
                            proposal.job.name
                        );
                    }
                    // As the user's own add or edit: the env file is read now.
                    check(&job)?;
                    check_program(&job, EnvFile::Read)?;
                    let mut book = jobs.book.locked();
                    if let Some(was) = &proposal.was {
                        let now_is = book.jobs.iter().find(|e| e.job.name == was.name);
                        ensure!(
                            now_is.is_some_and(|e| e.job == **was),
                            "{:?} changed since this was proposed: reject it, or ask for a new one",
                            was.name
                        );
                    }
                    put(&mut book, job, proposal.was.is_some(), now)?;
                    book.proposals.retain(|p| p.id != id);
                    jobs.save(&book);
                    Ok(list(&book))
                } else {
                    let mut book = jobs.book.locked();
                    book.proposals.retain(|p| p.id != id);
                    jobs.save(&book);
                    Ok(list(&book))
                }
            }
            JobAction::Remove { name } => {
                let mut book = jobs.book.locked();
                let before = book.jobs.len();
                book.jobs.retain(|e| e.job.name != name);
                ensure!(book.jobs.len() != before, "no job named {name:?}");
                jobs.save(&book);
                Ok(list(&book))
            }
            JobAction::Pause { name, paused } => {
                let mut book = jobs.book.locked();
                let Some(e) = book.jobs.iter_mut().find(|e| e.job.name == name) else {
                    bail!("no job named {name:?}");
                };
                e.job.paused = paused;
                // A resumed job owes nothing for its pause.
                e.passed(now);
                jobs.save(&book);
                Ok(list(&book))
            }
            JobAction::Run { name, retry } => {
                let job = {
                    let book = jobs.book.locked();
                    let Some(e) = book.jobs.iter().find(|e| e.job.name == name) else {
                        bail!("no job named {name:?}");
                    };
                    if retry {
                        let last = book
                            .runs
                            .iter()
                            .rev()
                            .find(|r| r.job == name && r.ended_ms.is_some());
                        ensure!(
                            last.is_some_and(|r| r.ok == Some(false)),
                            "{name}'s last run didn't fail: nothing to retry (run it now instead)"
                        );
                    }
                    e.job.clone()
                };
                check(&job)?;
                let trigger = if retry { Trigger::Retry } else { Trigger::Now };
                let run = self.fire(&job, trigger, now)?;
                // It stands in for a run that was waiting for the quota.
                if run.session.is_some() {
                    ran_by_hand(&jobs, &name, now);
                }
                Ok(Reply::JobRuns { runs: vec![run] })
            }
            JobAction::History { name } => {
                let book = jobs.book.locked();
                let runs = book
                    .runs
                    .iter()
                    .rev()
                    .filter(|r| name.as_ref().is_none_or(|n| &r.job == n))
                    .cloned()
                    .collect();
                Ok(Reply::JobRuns { runs })
            }
        }
    }
}

/// The user ran job `name` at `now`: a run it owed for the quota is done with.
fn ran_by_hand(jobs: &Jobs, name: &str, now: u64) {
    let mut book = jobs.book.locked();
    if let Some(e) = book.jobs.iter_mut().find(|e| e.job.name == name)
        && e.waited
    {
        e.passed(now);
        jobs.save(&book);
    }
}

/// Adds `job`, or with `replace` changes the one of its name.
fn put(book: &mut Book, job: Job, replace: bool, now: u64) -> Result<()> {
    match book.jobs.iter_mut().find(|e| e.job.name == job.name) {
        Some(_) if !replace => bail!("there's already a job named {:?}", job.name),
        Some(e) => {
            // A new line starts from now: no fire is owed for the old one.
            if e.job.cron != job.cron {
                e.passed(now);
            }
            e.job = job;
        }
        None if replace => bail!("no job named {:?}", job.name),
        None => book.jobs.push(Entry::new(job, now)),
    }
    Ok(())
}

fn human_secs(secs: u64) -> String {
    match secs {
        s if s % 3600 == 0 => format!("{} h", s / 3600),
        s if s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

/// The tokens a run used, from its agent's transcript: Claude's (per message,
/// each counted once), Codex's (its last running total) or pi's (with cost).
pub(crate) fn usage(path: &Path) -> Option<RunUsage> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut total = RunUsage::default();
    let mut seen = std::collections::HashSet::new();
    let mut found = false;
    let mut cost = 0.0;
    let mut costed = false;
    let n = |v: &serde_json::Value, k: &str| v[k].as_u64().unwrap_or(0);
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let msg = &v["message"];
        let u = &msg["usage"];
        if v["type"] == "assistant" && u.is_object() {
            // Claude writes a message once per content block, with one id.
            if let Some(id) = msg["id"].as_str()
                && !seen.insert(id.to_owned())
            {
                continue;
            }
            found = true;
            total.input_tokens += n(u, "input_tokens");
            total.output_tokens += n(u, "output_tokens");
            total.cache_read_tokens += n(u, "cache_read_input_tokens");
            total.cache_write_tokens += n(u, "cache_creation_input_tokens");
        } else if v["type"] == "message" && msg["role"] == "assistant" && u.is_object() {
            found = true;
            total.input_tokens += n(u, "input");
            total.output_tokens += n(u, "output");
            total.cache_read_tokens += n(u, "cacheRead");
            total.cache_write_tokens += n(u, "cacheWrite");
            if let Some(c) = u["cost"]["total"].as_f64() {
                cost += c;
                costed = true;
            }
        } else if v["payload"]["type"] == "token_count" {
            let t = &v["payload"]["info"]["total_token_usage"];
            if t.is_object() {
                found = true;
                let cached = n(t, "cached_input_tokens");
                total.input_tokens = n(t, "input_tokens").saturating_sub(cached);
                total.output_tokens = n(t, "output_tokens");
                total.cache_read_tokens = cached;
                total.cache_write_tokens = 0;
            }
        }
    }
    total.cost_usd = costed.then_some(cost);
    found.then_some(total)
}

/// A test's hook into the tick, given the session of the run it settles.
#[cfg(all(test, unix))]
type Settling = Box<dyn Fn(valkyrie_proto::SessionId)>;

#[cfg(all(test, unix))]
thread_local! {
    /// Tests act here as the tick starts on each open run, given its session.
    static SETTLING: std::cell::RefCell<Option<Settling>> =
        const { std::cell::RefCell::new(None) };
}

/// What a daemon run as a boot service (`valk setup service`, backlog #523)
/// would trip on in the jobs it has stored: its runs get `path` for PATH and
/// none of your shell's other variables. Env files are only stat'ed, never
/// read, so a PATH one sets isn't seen: the lookup says so instead.
pub fn service_warnings(state_dir: &Path, socket: &Path, path: &std::ffi::OsStr) -> Vec<String> {
    let book: Book = std::fs::read_to_string(crate::restore::per_daemon(state_dir, socket, "jobs"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    warnings_for(book.jobs.iter().map(|e| &e.job), path)
}

fn warnings_for<'a>(jobs: impl Iterator<Item = &'a Job>, path: &std::ffi::OsStr) -> Vec<String> {
    let mut out = Vec::new();
    for job in jobs {
        let (program, env) = match &job.run {
            JobRun::Agent { agent, env, .. } => (agent.as_str(), env),
            JobRun::Command { argv, env } => (argv[0].as_str(), env),
        };
        let name = &job.name;
        match env {
            JobEnv::File(file) => {
                if let Err(e) = stat_env_file(file) {
                    out.push(format!("job {name}: {e:#}"));
                }
            }
            JobEnv::Inherit if matches!(job.run, JobRun::Agent { .. }) => out.push(format!(
                "job {name} runs on the daemon's own environment, which under the service is \
                 only PATH, SHELL and HOME: a key it took from your shell won't be there; \
                 give it an env file (--env)"
            )),
            JobEnv::Inherit => {}
        }
        let bare =
            Path::new(program).components().count() == 1 && !Path::new(program).is_absolute();
        if bare
            && !std::env::split_paths(path).any(|dir| {
                as_program(&job.folder.join(dir).join(program)).is_some_and(|p| executable(&p))
            })
        {
            let unless = match env {
                JobEnv::File(file) => format!(" (unless {} sets PATH)", file.display()),
                JobEnv::Inherit => String::new(),
            };
            out.push(format!(
                "job {name}: {program} isn't on the service's PATH{unless}"
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::context::{AS_CALLER, Caller};
    use jiff::tz::TimeZone;

    fn job(run: JobRun) -> Job {
        Job {
            name: "mail".into(),
            cron: "0 7 * * *".into(),
            folder: std::env::temp_dir(),
            profile: None,
            push: PushPolicy::OnFailure,
            timeout_secs: None,
            paused: false,
            quiet: false,
            reports: None,
            run,
        }
    }

    fn agent(agent: &str, tools: &[&str]) -> JobRun {
        JobRun::Agent {
            agent: agent.into(),
            model: "m".into(),
            fallback_model: None,
            prompt: "triage the inbox".into(),
            env: JobEnv::Inherit,
            permission: None,
            allowed_tools: tools.iter().map(|t| t.to_string()).collect(),
            mcp_config: None,
        }
    }

    #[cfg(unix)]
    #[test]
    fn service_warnings_name_what_the_service_would_miss() {
        let with_env = |name: &str, file: &Path| {
            let JobRun::Agent {
                agent,
                model,
                prompt,
                ..
            } = agent(name, &[])
            else {
                unreachable!()
            };
            JobRun::Agent {
                agent,
                model,
                fallback_model: None,
                prompt,
                env: JobEnv::File(file.to_owned()),
                permission: None,
                allowed_tools: Vec::new(),
                mcp_config: None,
            }
        };
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("valk-jobs-service-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let claude = bin.join("claude");
        std::fs::write(&claude, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let open = dir.join("open.env");
        std::fs::write(&open, "").unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o644)).unwrap();
        let private = dir.join("private.env");
        std::fs::write(&private, "").unwrap();
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o600)).unwrap();

        let fine = Job {
            name: "fine".into(),
            ..job(with_env("claude", &private))
        };
        let inherit = Job {
            name: "inherit".into(),
            ..job(agent("claude", &[]))
        };
        let shared = Job {
            name: "shared".into(),
            ..job(with_env("claude", &open))
        };
        let missing = Job {
            name: "missing".into(),
            ..job(with_env("pi", &private))
        };
        let script = Job {
            name: "script".into(),
            ..job(JobRun::Command {
                argv: vec!["python3-nowhere".into()],
                env: JobEnv::Inherit,
            })
        };
        let path = bin.into_os_string();
        let w = warnings_for(
            [&fine, &inherit, &shared, &missing, &script].into_iter(),
            &path,
        );
        assert_eq!(w.len(), 4, "{w:#?}");
        assert!(w[0].starts_with("job inherit runs on the daemon's own environment"));
        assert!(
            w[1].starts_with("job shared:") && w[1].contains("chmod 600"),
            "{}",
            w[1]
        );
        assert_eq!(
            w[2],
            format!(
                "job missing: pi isn't on the service's PATH (unless {} sets PATH)",
                private.display()
            )
        );
        assert_eq!(
            w[3],
            "job script: python3-nowhere isn't on the service's PATH"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_missed_fire_is_owed_once_and_an_on_time_one_is_on_time() {
        let tz = TimeZone::UTC;
        let cron = Cron::parse("0 * * * *").unwrap();
        let hour = 3_600_000;
        // Looked at up to 10:00, now 10:00:30: the 10:00 fire... was at 10:00,
        // not after it, so nothing yet.
        let ten = 10 * hour;
        assert_eq!(due(&cron, ten, ten + 30_000, &tz), None);
        // 11:00:30: on time.
        assert_eq!(
            due(&cron, ten, 11 * hour + 30_000, &tz),
            Some(Trigger::Schedule)
        );
        // Down from 10:00 to 15:20: five fires missed, one owed.
        assert_eq!(
            due(&cron, ten, 15 * hour + 20 * 60_000, &tz),
            Some(Trigger::Missed)
        );
    }

    #[test]
    fn each_agent_gets_its_headless_command_with_tools_denied_by_default() {
        let dir = std::env::temp_dir();
        assert_eq!(
            command(&job(agent("claude", &[])), &dir).unwrap(),
            ["claude", "--model", "m", "-p", "triage the inbox"]
        );
        assert_eq!(
            command(&job(agent("claude", &["Read", "Bash(git log:*)"])), &dir).unwrap(),
            [
                "claude",
                "--model",
                "m",
                "--allowedTools=Read",
                "--allowedTools=Bash(git log:*)",
                "-p",
                "triage the inbox"
            ]
        );
        assert_eq!(
            command(&job(agent("codex", &[])), &dir).unwrap(),
            [
                "codex",
                "exec",
                "-m",
                "m",
                "--sandbox",
                "read-only",
                "--skip-git-repo-check",
                "triage the inbox"
            ]
        );
        assert!(command(&job(agent("codex", &["x"])), &dir).is_err());
        assert_eq!(
            command(&job(agent("pi", &[])), &dir).unwrap(),
            ["pi", "-p", "--model", "m", "--no-tools", "triage the inbox"]
        );
    }

    #[test]
    fn a_prompt_can_come_from_a_file_but_never_reads_as_an_option() {
        let dir = std::env::temp_dir().join(format!("valk-jobs-prompt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("p.md"), "Summarise my mail.\n").unwrap();
        let mut j = job(agent("claude", &[]));
        if let JobRun::Agent { prompt, .. } = &mut j.run {
            *prompt = "@p.md".into();
        }
        assert_eq!(
            command(&j, &dir).unwrap().last().unwrap(),
            "Summarise my mail."
        );
        if let JobRun::Agent { prompt, .. } = &mut j.run {
            *prompt = "--dangerously-skip-permissions".into();
        }
        assert!(command(&j, &dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn an_env_file_is_read_only_when_its_owner_alone_can_read_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("valk-jobs-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("haiku.env");
        std::fs::write(
            &path,
            "# the API account\nexport ANTHROPIC_API_KEY=\"sk-1\"\nMODEL_HINT='x y'\n\n",
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let err = read_env_file(&path).unwrap_err().to_string();
        assert!(err.contains("chmod 600"), "{err}");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            read_env_file(&path).unwrap(),
            [
                ("ANTHROPIC_API_KEY".to_owned(), Some("sk-1".to_owned())),
                ("MODEL_HINT".to_owned(), Some("x y".to_owned()))
            ]
        );
        // A bad line names its number, never its text.
        std::fs::write(&path, "sk-secret-without-a-key\n").unwrap();
        let err = read_env_file(&path).unwrap_err().to_string();
        assert!(
            err.contains("line 1") && !err.contains("sk-secret"),
            "{err}"
        );
        assert!(read_env_file(Path::new("relative.env")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_refuses_what_could_not_run() {
        assert!(check(&job(agent("claude", &[]))).is_ok());
        let mut bad = job(agent("gpt", &[]));
        assert!(check(&bad).is_err());
        bad = job(agent("claude", &[]));
        bad.cron = "every morning".into();
        assert!(check(&bad).is_err());
        bad = job(agent("claude", &[]));
        bad.folder = "relative".into();
        assert!(check(&bad).is_err());
        bad = job(JobRun::Command {
            argv: vec![],
            env: JobEnv::Inherit,
        });
        assert!(check(&bad).is_err());
    }

    #[test]
    fn usage_reads_claude_pi_and_codex_transcripts() {
        let dir = std::env::temp_dir().join(format!("valk-jobs-usage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let claude = dir.join("c.jsonl");
        let line = |id: &str| {
            format!(
                r#"{{"type":"assistant","message":{{"id":"{id}","usage":{{"input_tokens":2,"output_tokens":10,"cache_read_input_tokens":100,"cache_creation_input_tokens":5}}}}}}"#
            )
        };
        std::fs::write(&claude, [line("a"), line("a"), line("b")].join("\n")).unwrap();
        let u = usage(&claude).unwrap();
        assert_eq!(
            (
                u.input_tokens,
                u.output_tokens,
                u.cache_read_tokens,
                u.cache_write_tokens
            ),
            (4, 20, 200, 10)
        );
        assert_eq!(u.cost_usd, None);
        let pi = dir.join("p.jsonl");
        std::fs::write(
            &pi,
            r#"{"type":"message","message":{"role":"assistant","usage":{"input":4,"output":2,"cacheRead":0,"cacheWrite":86,"cost":{"total":0.04}}}}"#,
        )
        .unwrap();
        let u = usage(&pi).unwrap();
        assert_eq!(
            (u.input_tokens, u.output_tokens, u.cost_usd),
            (4, 2, Some(0.04))
        );
        let codex = dir.join("x.jsonl");
        std::fs::write(
            &codex,
            r#"{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":600,"output_tokens":50}}}}"#,
        )
        .unwrap();
        let u = usage(&codex).unwrap();
        assert_eq!(
            (u.input_tokens, u.cache_read_tokens, u.output_tokens),
            (400, 600, 50)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    fn registry(name: &str) -> (Arc<Registry>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("valk-jobs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        (registry, dir)
    }

    #[cfg(unix)]
    fn command_job(name: &str, script: &str) -> Job {
        Job {
            name: name.into(),
            cron: "0 * * * *".into(),
            reports: None,
            run: JobRun::Command {
                argv: vec!["sh".into(), "-c".into(), script.into()],
                env: JobEnv::Inherit,
            },
            ..job(agent("claude", &[]))
        }
    }

    /// A command job whose program couldn't start is refused as it's added or
    /// edited, saying the fix, not hours later by its first fire (backlog
    /// #517).
    #[cfg(unix)]
    #[test]
    fn adding_or_editing_a_command_job_checks_its_program_resolves() {
        use std::os::unix::fs::PermissionsExt;
        let (registry, dir) = registry("program");
        as_caller(None, false);
        let mode = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        let script = dir.join("check_urgent.py");
        std::fs::write(&script, "#!/bin/sh\ntrue\n").unwrap();
        mode(&script, 0o644);
        let env = dir.join("job.env");
        std::fs::write(&env, format!("PATH={}\n", dir.display())).unwrap();
        mode(&env, 0o600);
        let put_env = |program: &str, replace, env: JobEnv| {
            registry
                .jobs_request(
                    JobAction::Put {
                        job: Box::new(Job {
                            folder: dir.clone(),
                            reports: None,
                            run: JobRun::Command {
                                argv: vec![program.into()],
                                env,
                            },
                            ..command_job("urgent", "")
                        }),
                        replace,
                    },
                    None,
                )
                .map(|_| ())
                .map_err(|e| format!("{e:#}"))
        };
        let put = |program: &str, replace| put_env(program, replace, JobEnv::Inherit);
        let path = script.display().to_string();

        // As in the #513 cutover: a script without its execute bit.
        assert_eq!(
            put(&path, false).unwrap_err(),
            format!("{path} isn't executable: chmod +x it, or run it as python3 {path}")
        );
        assert!(
            put("./check_urgent.py", false)
                .unwrap_err()
                .contains("chmod +x")
        );
        assert!(registry.jobs.book.locked().jobs.is_empty());

        let missing = dir.join("gone").display().to_string();
        let err = put(&missing, false).unwrap_err();
        assert_eq!(err, format!("no such program: {missing}"));
        let err = put(&dir.display().to_string(), false).unwrap_err();
        assert!(err.contains("is a folder"), "{err}");
        let err = put("valk-no-such-program", false).unwrap_err();
        assert!(err.contains("isn't on the daemon's PATH"), "{err}");
        // Typed in a form, where no shell expands it.
        let err = put("~/bin/x", false).unwrap_err();
        assert!(err.contains("write it in full"), "{err}");

        mode(&script, 0o755);
        put(&path, false).unwrap();
        put("./check_urgent.py", true).unwrap();
        put("sh", true).unwrap();
        // The spawn looks for this one on PATH, never in the folder.
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::copy(&script, dir.join("bin/x")).unwrap();
        let err = put("bin/x", true).unwrap_err();
        assert!(err.contains("write ./bin/x"), "{err}");
        // An env file's PATH is the run's.
        assert!(put("check_urgent.py", true).is_err());
        put_env("check_urgent.py", true, JobEnv::File(env.clone())).unwrap();
        let err = put_env("sh", true, JobEnv::File(env)).unwrap_err();
        assert!(err.contains("isn't on the PATH in"), "{err}");

        // An edit is checked too, and a refused one changes nothing.
        put(&path, true).unwrap();
        mode(&script, 0o644);
        assert!(put(&path, true).unwrap_err().contains("chmod +x"));
        // One that breaks later still fails at its fire, as it did.
        let Reply::JobRuns { runs } = registry
            .jobs_request(
                JobAction::Run {
                    name: "urgent".into(),
                    retry: false,
                },
                None,
            )
            .unwrap()
        else {
            panic!("expected a run");
        };
        let why = runs[0].why.as_deref().unwrap();
        assert!(why.starts_with("couldn't start: spawn "), "{why}");
        AS_CALLER.with(|c| *c.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An agent job's env file is checked as the job is added (backlog #517).
    #[cfg(unix)]
    #[test]
    fn adding_an_agent_job_checks_its_env_file() {
        use std::os::unix::fs::PermissionsExt;
        let (registry, dir) = registry("addenv");
        as_caller(None, false);
        let path = dir.join("api.env");
        let put = || {
            let mut run = agent("claude", &[]);
            if let JobRun::Agent { env, .. } = &mut run {
                *env = JobEnv::File(path.clone());
            }
            registry
                .jobs_request(
                    JobAction::Put {
                        job: Box::new(job(run)),
                        replace: false,
                    },
                    None,
                )
                .map(|_| ())
                .map_err(|e| format!("{e:#}"))
        };
        let err = put().unwrap_err();
        assert!(err.contains("reading the env file"), "{err}");
        std::fs::copy(env_with_stub(&dir, "claude"), &path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let err = put().unwrap_err();
        assert!(err.contains("chmod 600 it"), "{err}");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        put().unwrap();
        AS_CALLER.with(|c| *c.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An agent job whose agent isn't on the run's PATH is refused as it's added,
    /// edited or approved, not hours later by its first fire (backlog #520).
    #[cfg(unix)]
    #[test]
    fn adding_or_editing_an_agent_job_checks_its_agent_resolves() {
        let (registry, dir) = registry("agentpath");
        as_caller(None, false);
        let env = env_with_stub(&dir, "claude");
        let on = |name: &str| {
            let mut run = agent(name, &[]);
            if let JobRun::Agent { env: e, .. } = &mut run {
                *e = JobEnv::File(env.clone());
            }
            Box::new(job(run))
        };
        let send = |action| {
            registry
                .jobs_request(action, None)
                .map_err(|e| format!("{e:#}"))
        };
        let put = |name: &str, replace| {
            send(JobAction::Put {
                job: on(name),
                replace,
            })
        };
        let refused = format!(
            "pi isn't on the PATH in {}: add the folder it's in there",
            env.display()
        );
        assert_eq!(put("pi", false).unwrap_err(), refused);
        assert!(registry.jobs.book.locked().jobs.is_empty());
        put("claude", false).unwrap();
        assert_eq!(put("pi", true).unwrap_err(), refused);
        assert_eq!(registry.jobs.book.locked().jobs[0].job, *on("claude"));

        // A proposal never reads the env file; the approval does.
        let Reply::JobProposed { proposal } = send(JobAction::Propose {
            job: on("pi"),
            replace: true,
        })
        .unwrap() else {
            panic!("expected a proposal");
        };
        let approved = send(JobAction::Answer {
            id: proposal.id,
            approve: true,
            job: None,
        });
        assert_eq!(approved.unwrap_err(), refused);
        AS_CALLER.with(|c| *c.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An env file in `dir` whose PATH is a folder holding only a stand-in for
    /// `agent`, so a test needs no agent installed.
    #[cfg(unix)]
    fn env_with_stub(dir: &Path, agent: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join(agent), "#!/bin/sh\n").unwrap();
        mode(&bin.join(agent), 0o755);
        let env = dir.join("stub.env");
        std::fs::write(&env, format!("PATH={}\n", bin.display())).unwrap();
        mode(&env, 0o600);
        env
    }

    /// Queue watchers hear of each change to the jobs (backlog #477), and of
    /// nothing when nothing changed, so the screens stay live without polling.
    #[cfg(unix)]
    #[test]
    fn a_change_to_the_jobs_reaches_watchers_and_a_read_does_not() {
        let (registry, dir) = registry("push");
        as_caller(None, false);
        let mut rx = registry.jobs.subscribe();
        assert!(rx.borrow_and_update().0.is_empty());
        registry
            .jobs_request(
                JobAction::Put {
                    job: Box::new(command_job("mail", "true")),
                    replace: false,
                },
                None,
            )
            .unwrap();
        assert!(rx.has_changed().unwrap());
        let seen = rx.borrow_and_update().clone();
        assert_eq!(seen.0.len(), 1);
        assert!(!seen.0[0].job.paused && seen.0[0].next_ms.is_some());
        registry.jobs_request(JobAction::List, None).unwrap();
        assert!(!rx.has_changed().unwrap());
        registry
            .jobs_request(
                JobAction::Pause {
                    name: "mail".into(),
                    paused: true,
                },
                None,
            )
            .unwrap();
        assert!(rx.has_changed().unwrap());
        let seen = rx.borrow_and_update().clone();
        assert!(seen.0[0].job.paused && seen.0[0].next_ms.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The tick: a line due since the daemon went down fires once, marked
    /// missed; a run still going makes the next fire a skip; a paused job
    /// passes its fires by.
    #[cfg(unix)]
    #[test]
    fn the_tick_fires_a_missed_run_once_skips_while_running_and_passes_paused_jobs() {
        let (registry, dir) = registry("tick");
        as_caller(None, false);
        for j in [
            command_job("long", "sleep 30"),
            Job {
                paused: true,
                reports: None,
                ..command_job("off", "true")
            },
        ] {
            registry
                .jobs_request(
                    JobAction::Put {
                        job: Box::new(j),
                        replace: false,
                    },
                    None,
                )
                .unwrap();
        }
        // Not the clock's: the ticks below must fall on either side of the hour,
        // whenever this runs.
        let next_hour = (now_ms() / 3_600_000 + 1) * 3_600_000;
        let now = next_hour - 1_000;
        // As if the daemon had been down for five hours.
        for e in &mut registry.jobs.book.locked().jobs {
            e.since_ms = now - 5 * 3_600_000;
        }
        registry.tick_jobs(now);
        let runs = |r: &Registry| r.jobs.book.locked().runs.clone();
        let first = runs(&registry);
        assert_eq!(first.len(), 1, "{first:?}");
        assert_eq!(
            (first[0].job.as_str(), first[0].trigger),
            ("long", Trigger::Missed)
        );
        let (sid, _) = first[0].session.unwrap();
        // Owed once: the next tick has nothing to fire.
        registry.tick_jobs(next_hour - 1);
        assert_eq!(runs(&registry).len(), 1);
        // The next hour comes while it still runs.
        registry.tick_jobs(next_hour);
        let all = runs(&registry);
        assert_eq!(all.len(), 2);
        assert_eq!(all[1].trigger, Trigger::Schedule);
        assert_eq!(all[1].ok, Some(false));
        assert!(
            all[1]
                .why
                .as_deref()
                .unwrap()
                .starts_with("skipped: still running"),
            "{:?}",
            all[1].why
        );
        // A run by hand while it runs is refused, not skipped.
        let err = registry
            .jobs_request(
                JobAction::Run {
                    name: "long".into(),
                    retry: false,
                },
                None,
            )
            .unwrap_err();
        assert!(err.to_string().contains("still running"), "{err}");
        // The paused job's state moved on with the clock: resuming owes nothing.
        let off = registry
            .jobs
            .book
            .locked()
            .jobs
            .iter()
            .find(|e| e.job.name == "off")
            .unwrap()
            .since_ms;
        assert_eq!(off, next_hour);
        registry.kill_session(sid).unwrap();
        registry.host.reports.wait_filed(1);
        AS_CALLER.with(|c| *c.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Past the week's quota (backlog #706) a due agent run waits and says why,
    /// then runs once when the week resets, unless the user ran it meanwhile. A
    /// command never waits, and a paused job owes nothing.
    #[cfg(unix)]
    #[test]
    fn a_due_agent_run_waits_out_a_spent_week() {
        let (registry, dir) = registry("quota");
        // Its prompt file is missing, so a run is recorded and no agent starts.
        let on = |name: &str| {
            let mut run = agent("claude", &[]);
            if let JobRun::Agent { prompt, .. } = &mut run {
                *prompt = "@gone.md".into();
            }
            Job {
                name: name.into(),
                folder: dir.clone(),
                run,
                ..command_job(name, "")
            }
        };
        let off = Job {
            paused: true,
            ..on("off")
        };
        let next_hour = (now_ms() / 3_600_000 + 1) * 3_600_000;
        registry.jobs.book.locked().jobs =
            [on("mail"), on("news"), off, command_job("disk", "true")]
                .map(|job| Entry::new(job, next_hour - 1_000))
                .into();
        let resets = next_hour / 1000 + 3 * 3600 + 1800;
        registry.set_quota(week(100, resets));
        let ran = || -> Vec<(String, Trigger)> {
            let book = registry.jobs.book.locked();
            let runs = book.runs.iter();
            runs.map(|r| (r.job.clone(), r.trigger)).collect()
        };
        let held = || -> Vec<(String, QuotaHeld)> {
            let views = registry.jobs.subscribe().borrow().clone();
            let views = views.0.iter();
            views
                .filter_map(|v| Some((v.job.name.clone(), v.held.clone()?)))
                .collect()
        };
        registry.tick_jobs(next_hour);
        assert_eq!(ran(), [("disk".into(), Trigger::Schedule)]);
        let why = QuotaHeld {
            why: "the week's quota is at 100%".into(),
            resets_at: Some(resets),
        };
        assert_eq!(held(), [("mail".into(), why.clone()), ("news".into(), why)]);
        // The user ran one by hand: nothing is owed for the fire it stood in for.
        ran_by_hand(&registry.jobs, "news", resets * 1000 - 1_000);
        assert_eq!(held().len(), 1);
        // It's kept across a restart.
        let back = Jobs::load(registry.jobs.path.clone());
        assert!(back.subscribe().borrow().0[0].held.is_some());
        // The week resets: three fires passed, one run.
        registry.tick_jobs(resets * 1000);
        registry.tick_jobs(resets * 1000 + 10_000);
        assert!(held().is_empty());
        let mut ran = ran();
        ran.retain(|(name, _)| name != "disk");
        assert_eq!(ran, [("mail".into(), Trigger::Held)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    fn week(used: u8, resets_at: u64) -> valkyrie_proto::Quota {
        valkyrie_proto::Quota {
            at: now_ms() / 1000,
            limits: vec![valkyrie_proto::QuotaLimit {
                name: "seven_day".into(),
                used,
                resets_at: Some(resets_at),
            }],
        }
    }

    /// Only a run on the plan the quota is read from waits for it.
    #[test]
    fn a_run_on_another_account_or_a_local_model_spends_no_week() {
        let on = |name: &str, model: &str, env: JobEnv| {
            let mut run = agent(name, &[]);
            if let JobRun::Agent {
                model: m, env: e, ..
            } = &mut run
            {
                *m = model.into();
                *e = env;
            }
            on_plan(&job(run)).map(str::to_owned)
        };
        let file = || JobEnv::File("/h/api.env".into());
        assert_eq!(
            on("claude", "haiku", JobEnv::Inherit).as_deref(),
            Some("claude")
        );
        assert_eq!(on("claude", "haiku", file()), None);
        assert_eq!(
            on("pi", "anthropic/claude-haiku-5-5", JobEnv::Inherit).as_deref(),
            Some("pi")
        );
        assert_eq!(on("pi", "lan/qwen", JobEnv::Inherit), None);
    }

    /// A run whose session ends while the tick settles it (backlog #512)
    /// keeps the report that session filed as it ended.
    #[cfg(unix)]
    #[test]
    fn a_run_ending_mid_settle_keeps_its_report() {
        let (registry, dir) = registry("mid-settle");
        as_caller(None, false);
        registry
            .jobs_request(
                JobAction::Put {
                    job: Box::new(Job {
                        push: PushPolicy::Never,
                        reports: None,
                        ..command_job("late", "sleep 0.3; echo done; exit 3")
                    }),
                    replace: false,
                },
                None,
            )
            .unwrap();
        let Reply::JobRuns { runs } = registry
            .jobs_request(
                JobAction::Run {
                    name: "late".into(),
                    retry: false,
                },
                None,
            )
            .unwrap()
        else {
            panic!("expected runs");
        };
        let (sid, _) = runs[0].session.unwrap();
        // The session ends after the tick has started on its run.
        let reg = registry.clone();
        SETTLING.with(|f| {
            *f.borrow_mut() = Some(Box::new(move |at| {
                if at == sid {
                    let s = reg.get(sid).unwrap();
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
                    while !s.exited() && std::time::Instant::now() < deadline {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
            }))
        });
        registry.settle_runs(now_ms());
        SETTLING.with(|f| *f.borrow_mut() = None);
        let runs = wait_runs(&registry, "late", |r| r[0].ended_ms.is_some());
        let reports = registry.host.reports.list();
        let filed = reports.iter().find(|r| r.session == sid).expect("a report");
        assert_eq!(runs[0].report, Some(filed.id), "{:?}", runs[0]);
        assert_eq!(runs[0].why, filed.why);
        let _ = registry.kill_session(sid);
        AS_CALLER.with(|c| *c.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    /// The session of `name`'s newest run, once it has one, without settling it.
    fn wait_open(registry: &Registry, name: &str) -> (valkyrie_proto::SessionId, u64) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let found = registry
                .jobs
                .book
                .locked()
                .runs
                .iter()
                .rev()
                .find(|r| r.job == name)
                .and_then(|r| r.session);
            if let Some(found) = found {
                return found;
            }
            assert!(std::time::Instant::now() < deadline, "no run of {name}");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// The runs of `name`, newest first, once `pred` holds, settling open
    /// runs as the daemon's tick does. The deadline is generous: a slow CI
    /// runner takes seconds to start and reap a session.
    #[cfg(unix)]
    fn wait_runs(
        registry: &Registry,
        name: &str,
        pred: impl Fn(&[JobRunRecord]) -> bool,
    ) -> Vec<JobRunRecord> {
        let mut runs = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while std::time::Instant::now() < deadline {
            registry.settle_runs(now_ms());
            let Reply::JobRuns { runs: got } = registry
                .jobs_request(
                    JobAction::History {
                        name: Some(name.into()),
                    },
                    None,
                )
                .unwrap()
            else {
                panic!("expected runs");
            };
            runs = got;
            if pred(&runs) {
                return runs;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("runs never matched; last: {runs:?}");
    }

    /// A quiet job (backlog #514): a run that exits 0 with no output files no
    /// report and is marked quiet in its history; one with output, or one that
    /// fails, reports as any run does.
    #[cfg(unix)]
    #[test]
    fn a_quiet_job_files_no_report_only_when_it_has_nothing_to_say() {
        let (registry, dir) = registry("quiet");
        as_caller(None, false);
        let job = |name: &str, script: &str| Job {
            push: PushPolicy::Always,
            quiet: true,
            reports: None,
            ..command_job(name, script)
        };
        for j in [
            job("silent", "true"),
            job("hit", "echo URGENT: from the bank"),
            job("broke", "exit 3"),
        ] {
            registry
                .jobs_request(
                    JobAction::Put {
                        job: Box::new(j),
                        replace: false,
                    },
                    None,
                )
                .unwrap();
        }
        let ran = |name: &str| {
            registry
                .jobs_request(
                    JobAction::Run {
                        name: name.into(),
                        retry: false,
                    },
                    None,
                )
                .unwrap();
            wait_runs(&registry, name, |r| r[0].ended_ms.is_some())[0].clone()
        };
        let silent = ran("silent");
        assert_eq!(
            (silent.ok, silent.exit, silent.report, silent.quiet),
            (Some(true), Some(0), None, true)
        );
        assert!(registry.host.reports.list().is_empty());

        let hit = ran("hit");
        assert_eq!((hit.ok, hit.quiet), (Some(true), false));
        let reports = registry.host.reports.list();
        assert_eq!(hit.report, Some(reports[0].id));
        assert!(reports[0].message.contains("URGENT"), "{:?}", reports[0]);

        let broke = ran("broke");
        assert_eq!((broke.ok, broke.quiet), (Some(false), false));
        let reports = registry.host.reports.list();
        assert_eq!(broke.report, Some(reports[0].id));
        assert_eq!(reports[0].why.as_deref(), Some("exited 3"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A failed run waits in Needs you (backlog #527): only its job's latest
    /// failure, until a later run ends ok, even a quiet one that files no
    /// report.
    #[cfg(unix)]
    #[test]
    fn a_jobs_latest_failure_waits_until_a_run_succeeds() {
        let (registry, dir) = registry("waits");
        as_caller(None, false);
        let flag = dir.join("fixed");
        let script = format!("test -f {} || exit 3", flag.display());
        for j in [
            Job {
                quiet: true,
                ..command_job("flaky", &script)
            },
            command_job("other", "exit 1"),
        ] {
            registry
                .jobs_request(
                    JobAction::Put {
                        job: Box::new(j),
                        replace: false,
                    },
                    None,
                )
                .unwrap();
        }
        let ran = |name: &str| {
            let before = wait_runs(&registry, name, |_| true).len();
            registry
                .jobs_request(
                    JobAction::Run {
                        name: name.into(),
                        retry: false,
                    },
                    None,
                )
                .unwrap();
            wait_runs(&registry, name, |r| {
                r.len() > before && r[0].ended_ms.is_some()
            })[0]
                .clone()
        };
        let waiting = || -> Vec<u64> {
            let list = registry.host.reports.list();
            list.iter().filter(|r| r.waiting).map(|r| r.id).collect()
        };
        let first = ran("flaky").report.unwrap();
        let other = ran("other").report.unwrap();
        assert_eq!(waiting(), [other, first]);
        let second = ran("flaky").report.unwrap();
        assert_eq!(waiting(), [second, other], "one item per job");

        std::fs::write(&flag, "").unwrap();
        // Its session exits at once with 0 and nothing to say. The sweep keeps
        // it till the run settles, or the run would read as lost and file a
        // failure.
        registry
            .jobs_request(
                JobAction::Run {
                    name: "flaky".into(),
                    retry: false,
                },
                None,
            )
            .unwrap();
        let open = wait_open(&registry, "flaky");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !registry.get(open.0).is_ok_and(|s| s.exited()) {
            assert!(std::time::Instant::now() < deadline, "it never exited");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        registry.sweep(now_ms() + 60_000);
        assert!(registry.get(open.0).is_ok(), "swept before it settled");
        let fixed = wait_runs(&registry, "flaky", |r| r[0].ended_ms.is_some())[0].clone();
        assert_eq!(
            (fixed.ok, fixed.report, fixed.quiet),
            (Some(true), None, true)
        );
        assert_eq!(waiting(), [other], "a quiet ok run clears it");
        registry.host.reports.read(other).unwrap();
        assert!(waiting().is_empty(), "reading it clears it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A job's run (backlog #451), started by hand by the user: an unattended
    /// session whose end settles the run with its exit and report. One past
    /// its timeout is killed and reported as timed out, and only a failed run
    /// retries. A name is unique, an env file anyone can read is refused, and
    /// a removed job's history stays.
    #[cfg(unix)]
    #[test]
    fn a_job_runs_now_settles_with_its_report_and_a_stuck_run_times_out() {
        let (registry, dir) = registry("run-now");
        as_caller(None, false);
        let job = |name: &str, script: &str, timeout_secs: Option<u32>| Job {
            push: PushPolicy::Never,
            timeout_secs,
            reports: None,
            ..command_job(name, script)
        };
        let put = |j: Job| {
            registry.jobs_request(
                JobAction::Put {
                    job: Box::new(j),
                    replace: false,
                },
                None,
            )
        };
        put(job("backup", "echo backed up 3 files", None)).unwrap();
        put(job("stuck", "echo waiting; sleep 30", Some(1))).unwrap();
        let Reply::Jobs { jobs, .. } = registry.jobs_request(JobAction::List, None).unwrap() else {
            panic!("expected jobs");
        };
        assert_eq!(jobs.len(), 2);
        assert!(jobs.iter().all(|j| j.next_ms.is_some() && j.last.is_none()));
        assert!(
            put(job("backup", "true", None)).is_err(),
            "a name is unique"
        );

        let run = |name: &str, retry: bool| {
            registry.jobs_request(
                JobAction::Run {
                    name: name.into(),
                    retry,
                },
                None,
            )
        };
        assert!(
            run("backup", true).is_err(),
            "nothing to retry before a failure"
        );
        run("backup", false).unwrap();
        let runs = wait_runs(&registry, "backup", |r| r[0].ended_ms.is_some());
        let r = &runs[0];
        assert_eq!(
            (r.trigger, r.ok, r.exit),
            (Trigger::Now, Some(true), Some(0))
        );
        let reports = registry.host.reports.list();
        assert_eq!(r.report, Some(reports[0].id));
        assert_eq!(reports[0].job, "backup");
        // The report names its job, for its page to open and run again (#528).
        assert_eq!(reports[0].job_name.as_deref(), Some("backup"));
        assert!(
            reports[0].message.contains("backed up 3 files"),
            "{:?}",
            reports[0]
        );

        let Reply::JobRuns { runs } = run("stuck", false).unwrap() else {
            panic!("expected runs");
        };
        let (sid, _) = runs[0].session.unwrap();
        // Past its timeout, the tick kills it.
        registry.settle_runs(now_ms() + 2_000);
        let runs = wait_runs(&registry, "stuck", |r| r[0].ended_ms.is_some());
        assert_eq!(runs[0].ok, Some(false));
        assert_eq!(runs[0].why.as_deref(), Some("timed out after 1 s"));
        let reports = registry.host.reports.list();
        assert_eq!(reports[0].why.as_deref(), Some("timed out after 1 s"));
        let _ = registry.kill_session(sid);
        // A failed run retries.
        let Reply::JobRuns { runs } = run("stuck", true).unwrap() else {
            panic!("expected runs");
        };
        assert_eq!(runs[0].trigger, Trigger::Retry);
        let (sid, _) = runs[0].session.unwrap();
        registry.kill_session(sid).unwrap();
        registry.host.reports.wait_filed(3);

        // An agent job with an env file anyone can read is refused.
        {
            use std::os::unix::fs::PermissionsExt;
            let env = dir.join("api.env");
            std::fs::write(&env, "ANTHROPIC_API_KEY=sk\n").unwrap();
            std::fs::set_permissions(&env, std::fs::Permissions::from_mode(0o644)).unwrap();
            let mut run = agent("claude", &[]);
            if let JobRun::Agent { env: e, .. } = &mut run {
                *e = JobEnv::File(env.clone());
            }
            let err = put(Job {
                name: "mail".into(),
                reports: None,
                ..self::job(run)
            })
            .unwrap_err();
            assert!(err.to_string().contains("chmod 600"), "{err:#}");
        }

        // Removed, it's gone from the list; its history stays.
        registry
            .jobs_request(
                JobAction::Remove {
                    name: "backup".into(),
                },
                None,
            )
            .unwrap();
        let Reply::Jobs { jobs, .. } = registry.jobs_request(JobAction::List, None).unwrap() else {
            panic!("expected jobs");
        };
        assert_eq!(jobs.len(), 1);
        assert_eq!(wait_runs(&registry, "backup", |_| true).len(), 1);
        AS_CALLER.with(|c| *c.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    fn as_caller(agent: Option<&'static str>, bridge: bool) {
        AS_CALLER.with(|c| {
            *c.borrow_mut() = Some(Box::new(move || Caller {
                agent: agent.map(str::to_owned),
                session: None,
                bridge,
                desktop: false,
            }))
        });
    }

    /// Adding, changing and starting jobs is the user's, as merging is
    /// (backlog #479): a job runs later with nobody watching, on the user's
    /// login. An agent, or an unattended run's own processes, can only list
    /// jobs and read their history. The web app's paired device is the user.
    #[cfg(unix)]
    #[test]
    fn only_the_user_adds_changes_or_starts_a_job() {
        let (registry, dir) = registry("vouch");
        let put = |replace| JobAction::Put {
            job: Box::new(command_job("mail", "true")),
            replace,
        };
        let name = || "mail".to_owned();
        let changes = || {
            [
                ("adding a job", put(false)),
                ("editing a job", put(true)),
                (
                    "pausing a job",
                    JobAction::Pause {
                        name: name(),
                        paused: true,
                    },
                ),
                (
                    "resuming a job",
                    JobAction::Pause {
                        name: name(),
                        paused: false,
                    },
                ),
                (
                    "running a job",
                    JobAction::Run {
                        name: name(),
                        retry: false,
                    },
                ),
                (
                    "retrying a job",
                    JobAction::Run {
                        name: name(),
                        retry: true,
                    },
                ),
                ("removing a job", JobAction::Remove { name: name() }),
            ]
        };
        // The user, at a terminal, adds the job the rest is tried on.
        as_caller(None, false);
        registry.jobs_request(put(false), None).unwrap();
        for agent in ["claude", "an unattended run"] {
            as_caller(Some(agent), false);
            for (what, action) in changes() {
                let proposable = matches!(action, JobAction::Put { .. });
                let err = registry.jobs_request(action, None).unwrap_err();
                let refused =
                    format!("{what} is for the user, not {agent}: run it from your own terminal");
                if proposable {
                    // An add or edit names the way an agent can (#522).
                    let verb = if what == "adding a job" {
                        "add"
                    } else {
                        "edit"
                    };
                    assert_eq!(
                        err.to_string(),
                        format!(
                            "{refused}, or propose it for the user to approve: valk jobs propose {verb} (MCP propose_job)"
                        ),
                    );
                } else {
                    assert_eq!(err.to_string(), refused);
                }
            }
            assert!(registry.jobs_request(JobAction::List, None).is_ok());
            assert!(
                registry
                    .jobs_request(JobAction::History { name: None }, None)
                    .is_ok()
            );
        }
        let book = registry.jobs.book.locked();
        assert_eq!(book.jobs.len(), 1, "nothing an agent sent went through");
        assert!(!book.jobs[0].job.paused);
        assert!(book.runs.is_empty(), "nor did any run start");
        drop(book);
        // The web app's paired device, through the bridge, is the user.
        as_caller(None, true);
        registry
            .jobs_request(
                JobAction::Pause {
                    name: name(),
                    paused: true,
                },
                None,
            )
            .unwrap();
        registry
            .jobs_request(JobAction::Remove { name: name() }, None)
            .unwrap();
        AS_CALLER.with(|c| *c.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An agent drafts a job (backlog #522): stored, never scheduled, until the
    /// user approves it, which adds it; an edit's approval is refused once the
    /// job changed under it. A proposal never opens its env file: one its owner
    /// can't even read passes, and only the user's approval reads it. A newer
    /// draft from the same session replaces its last one, and at most
    /// `KEEP_PROPOSALS` wait.
    #[cfg(unix)]
    #[test]
    fn an_agents_job_waits_on_the_users_approval() {
        use std::os::unix::fs::PermissionsExt;
        let (registry, dir) = registry("propose");
        let propose = |job: Job, replace| {
            registry.jobs_request(
                JobAction::Propose {
                    job: Box::new(job),
                    replace,
                },
                None,
            )
        };
        let proposed = |reply: Result<Reply>| match reply.unwrap() {
            Reply::JobProposed { proposal } => *proposal,
            other => panic!("{other:?}"),
        };
        let answer = |id, approve, job: Option<Job>| {
            registry.jobs_request(
                JobAction::Answer {
                    id,
                    approve,
                    job: job.map(Box::new),
                },
                None,
            )
        };
        let jobs = || registry.jobs.book.locked().jobs.len();
        let waiting = || registry.jobs.book.locked().proposals.len();

        // An agent's add is refused, naming the way that works.
        as_caller(Some("claude"), false);
        let err = registry
            .jobs_request(
                JobAction::Put {
                    job: Box::new(command_job("mail", "true")),
                    replace: false,
                },
                None,
            )
            .unwrap_err();
        assert!(
            format!("{err:#}").contains("valk jobs propose add"),
            "{err:#}"
        );
        // Its proposal is kept, not scheduled, and checked as an add is.
        let p = proposed(propose(command_job("mail", "true"), false));
        assert_eq!((p.by.as_str(), p.was.is_none()), ("claude", true));
        assert_eq!((jobs(), waiting()), (0, 1));
        let mut nowhere = command_job("nowhere", "true");
        nowhere.folder = dir.join("missing");
        assert!(propose(nowhere, false).is_err(), "checked as an add is");
        // Answering is the user's.
        for approve in [true, false] {
            let err = answer(p.id, approve, None).unwrap_err();
            assert!(err.to_string().contains("is for the user"), "{err}");
        }
        // The user approves it: now it's a job, and the proposal is gone.
        as_caller(None, false);
        let Reply::Jobs {
            jobs: listed,
            proposals,
        } = answer(p.id, true, None).unwrap()
        else {
            panic!()
        };
        assert_eq!(listed.len(), 1);
        assert!(proposals.iter().all(|q| q.id != p.id));
        assert!(answer(p.id, true, None).is_err(), "answered once");

        // An edit carries the job as it was, and is refused once it changed.
        as_caller(Some("claude"), false);
        let edit = proposed(propose(command_job("mail", "echo hi"), true));
        assert_eq!(edit.was.as_deref(), Some(&command_job("mail", "true")));
        assert!(
            propose(command_job("mail", "true"), true).is_err(),
            "no change is no proposal"
        );
        as_caller(None, false);
        registry
            .jobs_request(
                JobAction::Put {
                    job: Box::new(command_job("mail", "echo other")),
                    replace: true,
                },
                None,
            )
            .unwrap();
        let err = answer(edit.id, true, None).unwrap_err();
        assert!(err.to_string().contains("changed since"), "{err}");
        // Rejected, it's gone and the job stays as the user left it.
        answer(edit.id, false, None).unwrap();
        assert!(answer(edit.id, false, None).is_err());
        let book = registry.jobs.book.locked();
        assert_eq!(book.jobs[0].job, command_job("mail", "echo other"));
        drop(book);

        // An env file its owner alone may read, but can't: the proposal passes
        // without opening it; the approval reads it, and says so.
        let env = dir.join("api.env");
        std::fs::write(&env, "KEY=x\n").unwrap();
        std::fs::set_permissions(&env, std::fs::Permissions::from_mode(0o000)).unwrap();
        let mut secret = command_job("secret", "true");
        if let JobRun::Command { env: e, .. } = &mut secret.run {
            *e = JobEnv::File(env.clone());
        }
        as_caller(Some("claude"), false);
        let p = proposed(propose(secret.clone(), false));
        as_caller(None, false);
        let err = format!("{:#}", answer(p.id, true, None).unwrap_err());
        assert!(err.contains("reading the env file"), "{err}");
        // The user may approve it as they edited it, under another name.
        let mut renamed = command_job("renamed", "true");
        renamed.cron = "@daily".into();
        answer(p.id, true, Some(renamed)).unwrap();
        assert!(
            registry
                .jobs
                .book
                .locked()
                .jobs
                .iter()
                .any(|e| e.job.name == "renamed")
        );
        // An env file others can read is refused at once.
        std::fs::set_permissions(&env, std::fs::Permissions::from_mode(0o644)).unwrap();
        as_caller(Some("claude"), false);
        let err = format!("{:#}", propose(secret, false).unwrap_err());
        assert!(err.contains("chmod 600 it"), "{err}");

        // At most KEEP_PROPOSALS wait: the oldest go.
        for n in 0..KEEP_PROPOSALS + 3 {
            propose(command_job(&format!("n{n}"), "true"), false).unwrap();
        }
        let book = registry.jobs.book.locked();
        assert_eq!(book.proposals.len(), KEEP_PROPOSALS);
        assert_eq!(book.proposals[0].job.name, "n3");
        drop(book);
        AS_CALLER.with(|c| *c.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A newer draft from the same session replaces its last one (#522).
    #[cfg(unix)]
    #[test]
    fn a_sessions_newer_draft_replaces_its_last() {
        let (registry, dir) = registry("redraft");
        let spec = SpawnSpec {
            command: vec!["sleep".into(), "30".into()],
            cwd: Some(dir.clone()),
            size: SIZE,
            ..Default::default()
        };
        let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
            panic!("no session");
        };
        let session = registry.get(info.id).unwrap();
        let from = |session: Option<Arc<crate::session::Session>>| {
            AS_CALLER.with(|c| {
                *c.borrow_mut() = Some(Box::new(move || Caller {
                    agent: Some("claude".into()),
                    session: session.clone(),
                    bridge: false,
                    desktop: false,
                }))
            });
        };
        let propose = |name: &str| {
            registry
                .jobs_request(
                    JobAction::Propose {
                        job: Box::new(command_job(name, "true")),
                        replace: false,
                    },
                    None,
                )
                .unwrap();
        };
        from(Some(Arc::clone(&session)));
        propose("first");
        propose("second");
        from(None);
        propose("elsewhere");
        let book = registry.jobs.book.locked();
        let names: Vec<_> = book.proposals.iter().map(|p| p.job.name.as_str()).collect();
        assert_eq!(names, ["second", "elsewhere"]);
        assert_eq!(
            book.proposals[0].session,
            Some((info.id, info.created_unix))
        );
        assert_eq!(
            book.proposals[0].session_name.as_deref(),
            Some(info.name.as_str())
        );
        drop(book);
        let _ = registry.kill_session(info.id);
        AS_CALLER.with(|c| *c.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// pi on a local model whose server is down (backlog #454): the run files
    /// a "model server unreachable" report naming the job and model, then the
    /// job's fallback model runs once and files its own. A fallback run that
    /// can't reach its server either doesn't fall back again.
    #[cfg(unix)]
    #[test]
    fn an_unreachable_local_model_reports_and_falls_back_once() {
        use std::os::unix::fs::PermissionsExt;
        let (registry, dir) = registry("fallback");
        as_caller(None, false);
        // A stand-in pi: the local model's server refuses, the fallback answers
        // unless the folder says it is down too.
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let pi = bin.join("pi");
        std::fs::write(
            &pi,
            "#!/bin/sh\ncase \"$*\" in\n*lan/qwen*|*down/*) echo 'Connection error.: connect ECONNREFUSED 100.64.0.7:8080'; exit 1;;\nesac\necho 'triaged 4 mails'\n",
        )
        .unwrap();
        std::fs::set_permissions(&pi, std::fs::Permissions::from_mode(0o755)).unwrap();
        let env = dir.join("pi.env");
        std::fs::write(&env, format!("PATH={}:/usr/bin:/bin\n", bin.display())).unwrap();
        std::fs::set_permissions(&env, std::fs::Permissions::from_mode(0o600)).unwrap();
        let pi_job = |name: &str, model: &str, fallback: Option<&str>| Job {
            name: name.into(),
            folder: dir.clone(),
            push: PushPolicy::Never,
            reports: None,
            run: JobRun::Agent {
                agent: "pi".into(),
                model: model.into(),
                fallback_model: fallback.map(str::to_owned),
                prompt: "triage the inbox".into(),
                env: JobEnv::File(env.clone()),
                permission: None,
                allowed_tools: Vec::new(),
                mcp_config: None,
            },
            ..job(agent("pi", &[]))
        };
        let put = |j: Job| {
            registry
                .jobs_request(
                    JobAction::Put {
                        job: Box::new(j),
                        replace: false,
                    },
                    None,
                )
                .unwrap()
        };
        let run = |name: &str| {
            registry
                .jobs_request(
                    JobAction::Run {
                        name: name.into(),
                        retry: false,
                    },
                    None,
                )
                .unwrap()
        };
        put(pi_job("mail", "lan/qwen", Some("anthropic/haiku")));
        run("mail");
        let runs = wait_runs(&registry, "mail", |r| {
            r.len() == 2 && r.iter().all(|r| r.ended_ms.is_some())
        });
        let (fallback, first) = (&runs[0], &runs[1]);
        assert_eq!(first.trigger, Trigger::Now);
        assert_eq!(first.ok, Some(false));
        assert_eq!(
            first.why.as_deref(),
            Some("model server unreachable; fell back to anthropic/haiku")
        );
        assert_eq!(fallback.trigger, Trigger::Fallback);
        assert_eq!(fallback.ok, Some(true), "{fallback:?}");
        let reports = registry.host.reports.list();
        let of = |id| reports.iter().find(|r| Some(r.id) == id).unwrap();
        let down = of(first.report);
        assert_eq!(down.job, "mail");
        assert_eq!(
            down.why.as_deref(),
            Some(valkyrie_proto::report::UNREACHABLE)
        );
        assert!(
            down.message
                .starts_with("mail: the model server for lan/qwen is unreachable."),
            "{down:?}"
        );
        let after = of(fallback.report);
        assert_eq!(after.job, "mail (fallback anthropic/haiku)");
        // Its label says more; its job is still mail (#528).
        assert_eq!(after.job_name.as_deref(), Some("mail"));
        assert!(
            after.ok && after.message.contains("triaged 4 mails"),
            "{after:?}"
        );
        // The fallback's success settles the failure, though its label differs (#527).
        assert!(!down.waiting, "{down:?}");

        // Both down: two unreachable reports, and no third run.
        put(pi_job("both", "lan/qwen", Some("down/qwen")));
        run("both");
        let runs = wait_runs(&registry, "both", |r| {
            r.len() == 2 && r.iter().all(|r| r.ended_ms.is_some())
        });
        assert_eq!(runs[0].trigger, Trigger::Fallback);
        assert_eq!(
            runs[0].why.as_deref(),
            Some(valkyrie_proto::report::UNREACHABLE)
        );
        registry.settle_runs(now_ms());
        assert_eq!(wait_runs(&registry, "both", |_| true).len(), 2);

        // The fallback couldn't even start: that failure waits in place of the
        // one that triggered it, not beside it (#539).
        let once = dir.join("once");
        std::fs::create_dir_all(&once).unwrap();
        std::fs::write(
            once.join("pi"),
            "#!/bin/sh\n/bin/rm \"$0\"\necho 'Connection error.: connect ECONNREFUSED 100.64.0.7:8080'; exit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(once.join("pi"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let once_env = dir.join("once.env");
        std::fs::write(&once_env, format!("PATH={}\n", once.display())).unwrap();
        std::fs::set_permissions(&once_env, std::fs::Permissions::from_mode(0o600)).unwrap();
        let mut gone = pi_job("gone", "lan/qwen", Some("anthropic/haiku"));
        if let JobRun::Agent { env, .. } = &mut gone.run {
            *env = JobEnv::File(once_env);
        }
        put(gone);
        run("gone");
        let runs = wait_runs(&registry, "gone", |r| {
            r.len() == 2 && r.iter().all(|r| r.ended_ms.is_some())
        });
        let why = runs[0].why.as_deref().unwrap();
        assert!(why.starts_with("couldn't start"), "{why}");
        let list = registry.host.reports.list();
        let waiting: Vec<_> = list
            .iter()
            .filter(|r| r.waiting && r.job_name.as_deref() == Some("gone"))
            .map(|r| Some(r.id))
            .collect();
        assert_eq!(waiting, [runs[0].report], "one per job");

        // No fallback: the unreachable report is the run's end.
        put(pi_job("solo", "lan/qwen", None));
        run("solo");
        let runs = wait_runs(&registry, "solo", |r| r[0].ended_ms.is_some());
        assert_eq!(runs.len(), 1);
        assert_eq!(
            runs[0].why.as_deref(),
            Some(valkyrie_proto::report::UNREACHABLE)
        );

        // A scheduled run's fallback on Claude's plan isn't started once the
        // week is spent (#706).
        put(pi_job("spent", "lan/qwen", Some("anthropic/haiku")));
        run("spent");
        {
            let mut book = registry.jobs.book.locked();
            let e = book.jobs.iter_mut().find(|e| e.job.name == "spent");
            if let JobRun::Agent { env, .. } = &mut e.unwrap().job.run {
                *env = JobEnv::Inherit;
            }
            book.runs.last_mut().unwrap().trigger = Trigger::Schedule;
        }
        registry.set_quota(week(100, now_ms() / 1000 + 90_000));
        let spent = wait_runs(&registry, "spent", |r| r[0].ended_ms.is_some());
        assert_eq!(spent.len(), 1, "{spent:?}");
        let why = spent[0].why.as_deref().unwrap();
        let want = "model server unreachable; didn't fall back to anthropic/haiku: \
                    the week's quota is at 100%, resets ";
        assert!(why.starts_with(want), "{why}");

        for r in runs
            .iter()
            .chain(&spent)
            .chain(&wait_runs(&registry, "mail", |_| true))
        {
            if let Some((sid, _)) = r.session {
                let _ = registry.kill_session(sid);
            }
        }
        AS_CALLER.with(|c| *c.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A run whose session is gone after a restart (backlog #478) files a
    /// failure report with its job's push policy, once; one whose session
    /// filed a report before it went keeps that one.
    #[cfg(unix)]
    #[test]
    fn a_run_lost_to_a_restart_files_one_failure_report() {
        let (registry, dir) = registry("lost");
        as_caller(None, false);
        registry
            .jobs_request(
                JobAction::Put {
                    job: Box::new(Job {
                        push: PushPolicy::Always,
                        reports: None,
                        ..command_job("nightly", "true")
                    }),
                    replace: false,
                },
                None,
            )
            .unwrap();
        let open = |id: u64, session: (valkyrie_proto::SessionId, u64)| JobRunRecord {
            id,
            job: "nightly".into(),
            trigger: Trigger::Schedule,
            started_ms: 1,
            ended_ms: None,
            session: Some(session),
            exit: None,
            ok: None,
            why: None,
            report: None,
            quiet: false,
            usage: None,
        };
        // Run 1's session filed a report before the restart; run 2's didn't.
        let earlier = registry.host.reports.file(
            (9001, 7),
            dir.clone(),
            "command",
            &Unattended {
                job: "nightly".into(),
                job_name: None,
                push: PushPolicy::Always,
                quiet: false,
                ..Default::default()
            },
            crate::reports::Ending {
                ok: true,
                why: None,
                message: "done".into(),
            },
            2,
        );
        {
            let mut book = registry.jobs.book.locked();
            book.runs.push(open(101, (9001, 7)));
            book.runs.push(open(102, (9002, 8)));
        }
        registry.settle_runs(now_ms());
        registry.settle_runs(now_ms());
        let reports = registry.host.reports.list();
        assert_eq!(reports.len(), 2, "{reports:?}");
        let lost = &reports[0];
        assert_eq!(
            (lost.job.as_str(), lost.ok, lost.push, lost.session),
            ("nightly", false, PushPolicy::Always, 9002)
        );
        assert_eq!(lost.why.as_deref(), Some("lost: its session is gone"));
        let book = registry.jobs.book.locked();
        let run = |id| book.runs.iter().find(|r| r.id == id).unwrap();
        assert_eq!(
            (run(101).ok, run(101).report),
            (Some(true), Some(earlier.id))
        );
        assert_eq!((run(102).ok, run(102).report), (Some(false), Some(lost.id)));
        drop(book);
        AS_CALLER.with(|c| *c.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pruning_keeps_running_runs_and_the_newest_finished() {
        let run = |id: u64, ended: bool| JobRunRecord {
            id,
            job: "j".into(),
            trigger: Trigger::Schedule,
            started_ms: id,
            ended_ms: ended.then_some(id),
            session: None,
            exit: None,
            ok: None,
            why: None,
            report: None,
            quiet: false,
            usage: None,
        };
        let mut runs: Vec<_> = (1..=KEEP_PER_JOB as u64 + 5)
            .map(|i| run(i, i != 1))
            .collect();
        prune(&mut runs);
        assert_eq!(runs.len(), KEEP_PER_JOB + 1);
        assert_eq!(runs[0].id, 1);
        assert_eq!(runs[1].id, 6);
    }
}
