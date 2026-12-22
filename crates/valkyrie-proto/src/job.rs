//! Scheduled jobs (backlog #451): a cron line that starts a headless agent run
//! (`claude -p`, `codex exec`, `pi -p`) or a plain command in a folder. Each
//! fire is an unattended session (#450): its end files a report, and it never
//! waits on the user. The daemon keeps the jobs and their run history across
//! restarts and upgrades. A fire missed while it was down runs once on start.

use crate::{ContextProfile, PushPolicy, SessionId};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The longest a run goes before it is killed and reported as a failure, unless
/// its job says otherwise.
pub const DEFAULT_TIMEOUT_SECS: u32 = 30 * 60;

/// One scheduled job, as the user defined it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Job {
    /// Unique among the daemon's jobs; its reports carry it.
    pub name: String,
    /// Five fields (minute hour day-of-month month day-of-week) in the daemon's
    /// local time, or `@hourly`, `@daily`, `@weekly`, `@monthly`, `@yearly`.
    pub cron: String,
    /// Where it runs.
    pub folder: PathBuf,
    /// Its session's steering (#453); `None`: the folder's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<ContextProfile>,
    #[serde(default)]
    pub push: PushPolicy,
    /// Seconds before a run is killed and reported as timed out; `None`:
    /// `DEFAULT_TIMEOUT_SECS`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u32>,
    /// Paused: its fires pass without a run, and none is owed on resume.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    /// A run that exits 0 with nothing to say (empty output, trimmed; an
    /// agent's final reply) files no report and pushes nothing (backlog #514).
    /// Its history row still records it, marked quiet. A failure, a timeout or
    /// any output reports as usual.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    pub run: JobRun,
}

impl Job {
    pub fn timeout_secs(&self) -> u32 {
        self.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS)
    }
}

/// What a fire runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JobRun {
    /// One headless agent turn.
    Agent {
        /// `claude`, `codex` or `pi`.
        agent: String,
        /// Pinned per job: the agent's own model name. For pi on a local
        /// server, `provider/id` from pi's own `models.json`.
        model: String,
        /// Run once more on this model, at once, when a run fails because its
        /// model server can't be reached (backlog #454). That run files its own
        /// report, beside the unreachable one; it never falls back again.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback_model: Option<String>,
        /// The prompt, or `@path` (relative to the folder) to read it from
        /// that file when the job fires.
        prompt: String,
        /// The account it runs as. Required: there is no default.
        env: JobEnv,
        /// Claude's `--permission-mode`, or Codex's `--sandbox` (`read-only`
        /// unless given). Never a bypass unless named.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        permission: Option<String>,
        /// The tools it may use (Claude's `--allowedTools`, pi's `--tools`).
        /// Empty: none beyond the agent's read-only defaults; pi gets none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        allowed_tools: Vec<String>,
        /// Claude's `--mcp-config` (with `--strict-mcp-config`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mcp_config: Option<PathBuf>,
    },
    /// A program and its arguments, no agent.
    Command {
        argv: Vec<String>,
        #[serde(default)]
        env: JobEnv,
    },
}

/// Where a run's credentials come from. Valkyrie never keeps them: a file is
/// read when the job fires and its values go only to the run's environment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum JobEnv {
    /// The daemon's own login environment.
    #[default]
    Inherit,
    /// A `KEY=VALUE` file, readable by its owner only.
    File(PathBuf),
}

impl JobEnv {
    /// `inherit`, or a path to an env file.
    pub fn parse(s: &str) -> Self {
        match s {
            "inherit" => JobEnv::Inherit,
            path => JobEnv::File(PathBuf::from(path)),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            JobEnv::Inherit => "inherit".to_owned(),
            JobEnv::File(p) => p.display().to_string(),
        }
    }
}

/// What set a run off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    /// Its cron line, on time.
    #[default]
    Schedule,
    /// A fire missed while the daemon was down, run once on start.
    Missed,
    /// Run now, by hand.
    Now,
    /// Run again after a failed run, by hand.
    Retry,
    /// Run on the job's fallback model, after its model server couldn't be
    /// reached (backlog #454).
    Fallback,
    /// A trigger from a newer build.
    #[serde(other)]
    Unknown,
}

/// Tokens a run used, where its agent's transcript says.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct RunUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_write_tokens: u64,
    /// Dollars, if the agent reports a cost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
}

/// One run of a job: a fire that started a session, or one that couldn't.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct JobRunRecord {
    /// Unique and increasing, never reused.
    pub id: u64,
    pub job: String,
    #[serde(default)]
    pub trigger: Trigger,
    /// ms since the epoch.
    pub started_ms: u64,
    /// ms since the epoch; `None` while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<u64>,
    /// Its session and that session's `created_unix`; none if it never started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<(SessionId, u64)>,
    /// The program's exit code, if it exited with one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    /// `None` while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    /// Why it isn't ok: "timed out after 30 min", "skipped: still running".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The report it filed (#450).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<u64>,
    /// It ended ok with nothing to say, on a quiet job, so it filed no report
    /// (backlog #514).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<RunUsage>,
}

/// A job with what the scheduler knows about it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct JobView {
    pub job: Job,
    /// Its next fire (ms since the epoch); none when paused or the line never
    /// fires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_ms: Option<u64>,
    /// Its latest run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<JobRunRecord>,
}

/// What `ClientMsg::Jobs` asks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum JobAction {
    /// Every job. Replies `Jobs`.
    List,
    /// Adds a job, or replaces the one of that name with `replace`. Replies `Jobs`.
    Put {
        job: Box<Job>,
        #[serde(default)]
        replace: bool,
    },
    /// Removes a job; its history stays. Replies `Jobs`.
    Remove { name: String },
    /// Pauses or resumes a job. Replies `Jobs`.
    Pause { name: String, paused: bool },
    /// Runs a job now, or again after a failed run with `retry`. Replies
    /// `JobRuns` with the new run.
    Run {
        name: String,
        #[serde(default)]
        retry: bool,
    },
    /// A job's runs, newest first (every job's with no name). Replies `JobRuns`.
    History {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_job_without_env_does_not_read() {
        let no_env = r#"{"name":"mail","cron":"0 7 * * *","folder":"/h",
            "run":{"kind":"agent","agent":"claude","model":"haiku","prompt":"hi"}}"#;
        assert!(serde_json::from_str::<Job>(no_env).is_err());
        let with = r#"{"name":"mail","cron":"0 7 * * *","folder":"/h",
            "run":{"kind":"agent","agent":"claude","model":"haiku","prompt":"hi","env":"inherit"}}"#;
        let job: Job = serde_json::from_str(with).unwrap();
        assert_eq!(job.push, PushPolicy::OnFailure);
        assert_eq!(job.timeout_secs(), DEFAULT_TIMEOUT_SECS);
    }

    #[test]
    fn a_command_inherits_and_an_env_file_round_trips() {
        let cmd = r#"{"name":"b","cron":"@daily","folder":"/h",
            "run":{"kind":"command","argv":["backup"]}}"#;
        let job: Job = serde_json::from_str(cmd).unwrap();
        assert!(matches!(
            job.run,
            JobRun::Command {
                env: JobEnv::Inherit,
                ..
            }
        ));
        let env = JobEnv::parse("/h/.config/haiku.env");
        let back: JobEnv = serde_json::from_str(&serde_json::to_string(&env).unwrap()).unwrap();
        assert_eq!(back, env);
        assert_eq!(JobEnv::parse("inherit"), JobEnv::Inherit);
    }
}
