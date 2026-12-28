//! Scheduled jobs (backlog #451): a cron line that starts a headless agent run
//! (`claude -p`, `codex exec`, `pi -p`) or a plain command in a folder. Each
//! fire is an unattended session (#450): its end files a report, and it never
//! waits on the user. The daemon keeps the jobs and their run history across
//! restarts and upgrades. A fire missed while it was down runs once on start.

use crate::{ContextProfile, Place, PushPolicy, QuotaHeld, SessionId};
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
    /// Where its reports go, whatever its folder (backlog #526): `None`, by the
    /// folder (the chat folder or outside every listed repo: Chat; inside a
    /// listed repo: the Inbox).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reports: Option<Place>,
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
    /// Its cron line, run once after waiting for the week's quota to reset
    /// (backlog #706).
    Held,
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
    /// A run is due but waits: the week's quota is spent (backlog #706).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<QuotaHeld>,
    /// Its latest run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<JobRunRecord>,
}

/// A job an agent drafted (backlog #522): kept, never scheduled, until the
/// user approves it in Needs you, which is what adds or changes the job.
/// Adding or changing a job straight away stays the user's (#479).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct JobProposal {
    /// Unique and increasing, never reused.
    pub id: u64,
    /// The job as it would be added, or as the edit would leave it.
    pub job: Job,
    /// An edit: the job as it stood when this was proposed, to show the
    /// change. Approving is refused once the job is no longer this. `None`: a
    /// new job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<Box<Job>>,
    /// The agent that proposed it: `claude`, `an unattended run`.
    pub by: String,
    /// Its session and that session's `created_unix`, when known. A newer
    /// proposal from the same session replaces this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<(SessionId, u64)>,
    /// That session's name, as it was then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_name: Option<String>,
    /// ms since the epoch.
    pub made_ms: u64,
}

/// One line of a job's spec as a proposal shows it (backlog #522): what it is,
/// its value, and whether it hands the run more than it gets by default (a
/// bypassed permission, tools, an env file, a program to run), which the user
/// should look at before approving. An env file is its path, never its contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecField {
    pub label: &'static str,
    pub value: String,
    pub flag: bool,
}

/// Permissions that let the run act without asking: Claude's
/// `bypassPermissions`, Codex's `danger-full-access`.
pub fn bypasses(permission: &str) -> bool {
    let p = permission.to_ascii_lowercase();
    p.contains("bypass") || p.contains("danger") || p.contains("full-access")
}

/// A job's spec, a line per field that's set, in the order a proposal shows it.
pub fn spec(job: &Job) -> Vec<SpecField> {
    let f = |label, value: String, flag| SpecField { label, value, flag };
    let mut out = vec![
        f("name", job.name.clone(), false),
        f("cron", job.cron.clone(), false),
        f("folder", job.folder.display().to_string(), false),
    ];
    let env = match &job.run {
        JobRun::Agent {
            agent,
            model,
            fallback_model,
            prompt,
            env,
            permission,
            allowed_tools,
            mcp_config,
        } => {
            out.push(f("agent", agent.clone(), false));
            out.push(f("model", model.clone(), false));
            if let Some(m) = fallback_model {
                out.push(f("fallback", m.clone(), false));
            }
            out.push(f("prompt", prompt.clone(), false));
            if let Some(p) = permission {
                out.push(f("permission", p.clone(), bypasses(p)));
            }
            if !allowed_tools.is_empty() {
                out.push(f("allow", allowed_tools.join(", "), true));
            }
            if let Some(m) = mcp_config {
                out.push(f("mcp config", m.display().to_string(), true));
            }
            env
        }
        JobRun::Command { argv, env } => {
            out.push(f("command", shell_words(argv), true));
            env
        }
    };
    out.push(f("env", env.describe(), matches!(env, JobEnv::File(_))));
    if let Some(p) = job.profile {
        out.push(f("profile", p.as_str().to_owned(), false));
    }
    out.push(f("push", job.push.as_str().to_owned(), false));
    out.push(f(
        "timeout",
        format!("{} min", job.timeout_secs().div_ceil(60)),
        false,
    ));
    if job.quiet {
        out.push(f("quiet", "yes".to_owned(), false));
    }
    out
}

/// What changed from `was` to `job`: each field whose value differs, as (label,
/// before, after, flag); a field one side lacks is empty there.
pub fn spec_diff(was: &Job, job: &Job) -> Vec<(&'static str, String, String, bool)> {
    let (before, after) = (spec(was), spec(job));
    let mut labels: Vec<&'static str> = after.iter().map(|f| f.label).collect();
    for f in &before {
        if !labels.contains(&f.label) {
            labels.push(f.label);
        }
    }
    labels
        .into_iter()
        .filter_map(|label| {
            let b = before.iter().find(|f| f.label == label);
            let a = after.iter().find(|f| f.label == label);
            let value = |f: Option<&SpecField>| f.map(|f| f.value.clone()).unwrap_or_default();
            let (bv, av) = (value(b), value(a));
            (bv != av).then(|| (label, bv, av, a.is_some_and(|f| f.flag)))
        })
        .collect()
}

/// A command line as a shell would read it back: words with spaces or quotes
/// are quoted.
pub fn shell_words(argv: &[String]) -> String {
    argv.iter()
        .map(|w| {
            if !w.is_empty()
                && w.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_./=:,@%+~".contains(c))
            {
                w.clone()
            } else {
                format!("'{}'", w.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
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
    /// Drafts a job for the user to approve (backlog #522): a new one, or with
    /// `replace` a change to the one of that name. Anyone may; it's checked
    /// without reading its env file. Replies `JobProposed`.
    Propose {
        job: Box<Job>,
        #[serde(default)]
        replace: bool,
    },
    /// Approves or rejects a proposal; the user's only. Approving adds or
    /// changes the job, as `job` when given (the proposal as the user edited
    /// it; an edit keeps its name). Replies `Jobs`.
    Answer {
        id: u64,
        approve: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job: Option<Box<Job>>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spec_flags_what_hands_the_run_more_and_a_diff_names_the_change() {
        let job = |tools: &[&str], permission: Option<&str>| Job {
            name: "mail".into(),
            cron: "0 7 * * *".into(),
            folder: "/h".into(),
            profile: None,
            push: PushPolicy::OnFailure,
            timeout_secs: None,
            paused: false,
            quiet: false,
            reports: None,
            run: JobRun::Agent {
                agent: "claude".into(),
                model: "haiku".into(),
                fallback_model: None,
                prompt: "@mail.md".into(),
                env: JobEnv::File("/h/.config/valk/api.env".into()),
                permission: permission.map(str::to_owned),
                allowed_tools: tools.iter().map(|t| t.to_string()).collect(),
                mcp_config: None,
            },
        };
        let flagged: Vec<_> = spec(&job(&["Read", "Bash(gh:*)"], Some("bypassPermissions")))
            .into_iter()
            .filter(|f| f.flag)
            .map(|f| (f.label, f.value))
            .collect();
        assert_eq!(
            flagged,
            [
                ("permission", "bypassPermissions".to_owned()),
                ("allow", "Read, Bash(gh:*)".to_owned()),
                ("env", "/h/.config/valk/api.env".to_owned()),
            ]
        );
        let change = spec_diff(&job(&[], None), &job(&["Read"], Some("acceptEdits")));
        assert_eq!(
            change,
            [
                ("permission", String::new(), "acceptEdits".into(), false),
                ("allow", String::new(), "Read".into(), true),
            ]
        );
        assert_eq!(
            shell_words(&["sh".into(), "-c".into(), "echo it's".into()]),
            "sh -c 'echo it'\\''s'"
        );
    }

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
