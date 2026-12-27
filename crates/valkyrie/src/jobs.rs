//! `valk jobs`: scheduled runs (backlog #451). A cron line starts a headless
//! agent turn or a plain command in a folder, as an unattended session whose
//! end lands in the inbox as a report. Adding and editing are the user's
//! (#479); an agent proposes instead, and the user approves (#522).

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use std::path::PathBuf;
use valkyrie_proto::client::Client;
use valkyrie_proto::{
    ContextProfile, Job, JobAction, JobEnv, JobProposal, JobRun, JobRunRecord, JobView, Place,
    PushPolicy, Reply, Trigger,
};

#[derive(Subcommand)]
pub enum JobsCmd {
    /// Every job, its next fire and its last run.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Add a job. An agent job takes --agent, --model, --prompt and --env; a
    /// command job takes its program after `--`.
    ///
    /// For example, `valk jobs add mail --cron "0 7 * * *" --agent claude
    /// --model haiku --env ~/.config/valk/api.env --prompt @mail.md`, or
    /// `valk jobs add backup --cron @daily -- restic backup ~/docs`.
    Add {
        name: String,
        #[command(flatten)]
        spec: Spec,
    },
    /// Change a job: only the options given change.
    Edit {
        name: String,
        #[command(flatten)]
        spec: Spec,
    },
    /// Remove a job. Its run history stays.
    Rm {
        name: String,
    },
    /// Stop a job firing until it's resumed. No run is owed for the pause.
    Pause {
        name: String,
    },
    Resume {
        name: String,
    },
    /// Run a job now.
    Run {
        name: String,
    },
    /// Run a job again after its last run failed.
    Retry {
        name: String,
    },
    /// A job's runs (every job's without a name), newest first.
    History {
        name: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Draft a job, or a change to one, for the user to approve: what an agent
    /// does, since adding and editing are the user's. It waits in Needs you
    /// until approved, and only then is it scheduled.
    Propose {
        #[command(subcommand)]
        what: ProposeCmd,
    },
    /// The jobs agents proposed, waiting on approval.
    Proposals {
        #[arg(long)]
        json: bool,
    },
    /// Approve a proposed job: it's added, or the change made.
    Approve {
        id: u64,
    },
    /// Reject a proposed job.
    Reject {
        id: u64,
    },
}

#[derive(Subcommand)]
pub enum ProposeCmd {
    /// A new job, with the options `valk jobs add` takes.
    Add {
        name: String,
        #[command(flatten)]
        spec: Spec,
    },
    /// A change to a job: only the options given change, as with `valk jobs edit`.
    Edit {
        name: String,
        #[command(flatten)]
        spec: Spec,
    },
}

#[derive(Args)]
pub struct Spec {
    /// When: five fields (minute hour day month weekday, local time) or
    /// @hourly, @daily, @weekly, @monthly, @yearly.
    #[arg(long)]
    cron: Option<String>,
    /// The folder it runs in (default: here).
    #[arg(short = 'C', long, value_name = "DIR")]
    dir: Option<PathBuf>,
    /// When its report pushes to your phone: always, failure (the default) or never.
    #[arg(long, value_parser = crate::parse_push)]
    push: Option<PushPolicy>,
    /// A run that exits 0 with nothing to say (no output; an agent's empty
    /// final reply) files no report and pushes nothing. A failure, a timeout
    /// or any output reports as usual.
    #[arg(long, overrides_with = "no_quiet")]
    quiet: bool,
    /// Turn --quiet off: every run files a report.
    #[arg(long)]
    no_quiet: bool,
    /// Where its reports go: chat, inbox (Home), or auto (the default: by its
    /// folder; the chat folder or a folder outside every listed repo is chat).
    #[arg(long, value_parser = parse_reports, value_name = "chat|inbox|auto")]
    reports: Option<ReportsTo>,
    /// Its session's steering: full, lean or none (default: the folder's).
    #[arg(long, value_parser = crate::parse_profile)]
    profile: Option<ContextProfile>,
    /// Kill a run that goes longer, e.g. 90s, 30m, 2h (default 30m).
    #[arg(long, value_parser = parse_duration, value_name = "TIME")]
    timeout: Option<u32>,
    /// The agent: claude, codex or pi.
    #[arg(long, conflicts_with = "command")]
    agent: Option<String>,
    /// The agent's model, pinned for every run. For pi on a local server,
    /// `provider/id` from pi's models.json, e.g. `lan/qwen4:35b-a3b`.
    #[arg(long)]
    model: Option<String>,
    /// Run once more on this model when a run can't reach its model server
    /// (a local model's box is down); `none` clears it. The unreachable run
    /// still files its report, and the fallback run files its own.
    #[arg(long, value_name = "MODEL|none")]
    fallback_model: Option<String>,
    /// What to ask, or @FILE (relative to the folder) to read it at each run.
    #[arg(long)]
    prompt: Option<String>,
    /// The account it runs as: an env file of KEY=VALUE lines that only you
    /// can read (chmod 600), read at each run; or `inherit` for the daemon's
    /// own login. Required for an agent job.
    #[arg(long, value_name = "FILE|inherit")]
    env: Option<String>,
    /// Claude's --permission-mode, or Codex's --sandbox (default read-only).
    #[arg(long)]
    permission: Option<String>,
    /// A tool it may use (Claude's --allowedTools, pi's --tools); repeat for
    /// more. None given: none beyond the agent's read-only defaults.
    #[arg(long = "allow", value_name = "TOOL")]
    allow: Vec<String>,
    /// Claude's --mcp-config.
    #[arg(long, value_name = "FILE")]
    mcp_config: Option<PathBuf>,
    /// A plain command instead of an agent.
    #[arg(last = true)]
    command: Vec<String>,
}

/// `90s`, `30m`, `2h`, or plain seconds.
fn parse_duration(s: &str) -> Result<u32, String> {
    let (n, unit) = s
        .find(|c: char| !c.is_ascii_digit())
        .map_or((s, ""), |i| s.split_at(i));
    let n: u32 = n.parse().map_err(|_| "like 90s, 30m or 2h".to_string())?;
    let secs = match unit {
        "" | "s" => n,
        "m" => n * 60,
        "h" => n * 3600,
        _ => return Err("like 90s, 30m or 2h".into()),
    };
    if secs == 0 {
        return Err("a timeout of 0".into());
    }
    Ok(secs)
}

fn expand(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => valkyrie_proto::home_dir().join(rest),
        None => PathBuf::from(path),
    }
}

fn absolute(path: PathBuf) -> Result<PathBuf> {
    if path.is_absolute() {
        return Ok(path);
    }
    Ok(std::env::current_dir()?.join(path))
}

fn env_of(s: &str) -> Result<JobEnv> {
    Ok(match JobEnv::parse(s) {
        JobEnv::Inherit => JobEnv::Inherit,
        JobEnv::File(_) => JobEnv::File(absolute(expand(s))?),
    })
}

/// A `--reports` value: a place, or `auto` (`None`, by the folder).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReportsTo(Option<Place>);

fn parse_reports(s: &str) -> std::result::Result<ReportsTo, String> {
    if s == "auto" {
        return Ok(ReportsTo(None));
    }
    Place::parse_reports(s)
        .map(|p| ReportsTo(Some(p)))
        .ok_or_else(|| format!("{s}: reports go to chat, inbox or auto"))
}

impl Spec {
    /// A new job from these options.
    fn new_job(self, name: String) -> Result<Job> {
        let cron = self.cron.clone().context("a job needs --cron")?;
        let folder = match &self.dir {
            Some(d) => absolute(d.clone())?,
            None => std::env::current_dir()?,
        };
        let run = if self.command.is_empty() {
            let Some(agent) = self.agent.clone() else {
                bail!("give --agent (with --model, --prompt and --env), or a command after --");
            };
            JobRun::Agent {
                agent,
                model: self.model.clone().context("an agent job pins its --model")?,
                fallback_model: self.fallback_model.clone().filter(|m| m != "none"),
                prompt: self.prompt.clone().context("an agent job needs a --prompt")?,
                env: env_of(self.env.as_deref().context(
                    "an agent job names its account: --env FILE, or --env inherit for the daemon's login",
                )?)?,
                permission: self.permission.clone(),
                allowed_tools: self.allow.clone(),
                mcp_config: self.mcp_config.clone().map(absolute).transpose()?,
            }
        } else {
            if self.model.is_some()
                || self.fallback_model.is_some()
                || self.prompt.is_some()
                || self.permission.is_some()
                || !self.allow.is_empty()
                || self.mcp_config.is_some()
            {
                bail!(
                    "--model, --fallback-model, --prompt, --permission, --allow and --mcp-config are for agent jobs"
                );
            }
            JobRun::Command {
                argv: self.command.clone(),
                env: self
                    .env
                    .as_deref()
                    .map(env_of)
                    .transpose()?
                    .unwrap_or_default(),
            }
        };
        Ok(Job {
            name,
            cron,
            folder,
            profile: self.profile,
            push: self.push.unwrap_or_default(),
            timeout_secs: self.timeout,
            paused: false,
            quiet: self.quiet,
            reports: self.reports.and_then(|r| r.0),
            run,
        })
    }

    /// `job` with these options laid over it.
    fn apply(self, mut job: Job) -> Result<Job> {
        if let Some(c) = self.cron {
            job.cron = c;
        }
        if let Some(d) = self.dir {
            job.folder = absolute(d)?;
        }
        if self.push.is_some() {
            job.push = self.push.unwrap_or_default();
        }
        if self.profile.is_some() {
            job.profile = self.profile;
        }
        if self.timeout.is_some() {
            job.timeout_secs = self.timeout;
        }
        if self.quiet || self.no_quiet {
            job.quiet = self.quiet;
        }
        if let Some(r) = self.reports {
            job.reports = r.0;
        }
        match &mut job.run {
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
                if !self.command.is_empty() {
                    bail!("an agent job can't take a command; remove it and add it again");
                }
                if let Some(a) = self.agent {
                    *agent = a;
                }
                if let Some(m) = self.model {
                    *model = m;
                }
                if let Some(m) = self.fallback_model {
                    *fallback_model = (m != "none").then_some(m);
                }
                if let Some(p) = self.prompt {
                    *prompt = p;
                }
                if let Some(e) = self.env {
                    *env = env_of(&e)?;
                }
                if let Some(p) = self.permission {
                    *permission = Some(p);
                }
                if !self.allow.is_empty() {
                    *allowed_tools = self.allow;
                }
                if let Some(m) = self.mcp_config {
                    *mcp_config = Some(absolute(m)?);
                }
            }
            JobRun::Command { argv, env } => {
                if self.agent.is_some()
                    || self.model.is_some()
                    || self.fallback_model.is_some()
                    || self.prompt.is_some()
                {
                    bail!("a command job can't become an agent job; remove it and add it again");
                }
                if !self.command.is_empty() {
                    *argv = self.command;
                }
                if let Some(e) = self.env {
                    *env = env_of(&e)?;
                }
            }
        }
        Ok(job)
    }
}

/// Drafts `name` from `spec` for the user to approve (backlog #522): a new
/// job, or with `edit` the options laid over the job of that name.
pub async fn propose(client: &Client, name: String, spec: Spec, edit: bool) -> Result<JobProposal> {
    let job = if edit {
        let Some(current) = list(client).await?.into_iter().find(|v| v.job.name == name) else {
            bail!("no job named {name:?}");
        };
        spec.apply(current.job)?
    } else {
        spec.new_job(name)?
    };
    let reply = client
        .jobs(JobAction::Propose {
            job: Box::new(job),
            replace: edit,
        })
        .await?;
    match reply {
        Reply::JobProposed { proposal } => Ok(*proposal),
        other => bail!("unexpected reply {other:?}"),
    }
}

/// What a proposer is told: the proposal, and that it waits on the user.
pub fn proposed(p: &JobProposal) -> String {
    format!(
        "{}Proposed as #{}: it waits in the user's Needs you, and is scheduled only once they approve it.\n",
        describe(p),
        p.id
    )
}

impl Spec {
    /// The options from an MCP call (`propose_job`), named as `valk jobs add`'s
    /// flags are (`allow` a list, `command` an argv); the folder defaults to
    /// `cwd`.
    pub fn from_json(args: &serde_json::Value, cwd: &std::path::Path) -> Result<Spec> {
        let text = |key: &str| args[key].as_str().map(str::to_owned);
        let list = |key: &str| -> Vec<String> {
            args[key]
                .as_array()
                .map(|v| {
                    v.iter()
                        .filter_map(|e| e.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        let dir = text("folder").map(|d| {
            let d = expand(&d);
            if d.is_absolute() { d } else { cwd.join(d) }
        });
        Ok(Spec {
            cron: text("cron"),
            dir,
            push: text("push")
                .map(|p| crate::parse_push(&p).map_err(anyhow::Error::msg))
                .transpose()?,
            quiet: args["quiet"].as_bool() == Some(true),
            no_quiet: args["quiet"].as_bool() == Some(false),
            reports: text("reports")
                .map(|r| parse_reports(&r).map_err(anyhow::Error::msg))
                .transpose()?,
            profile: text("profile")
                .map(|p| crate::parse_profile(&p).map_err(anyhow::Error::msg))
                .transpose()?,
            timeout: text("timeout")
                .map(|t| parse_duration(&t).map_err(anyhow::Error::msg))
                .transpose()?,
            agent: text("agent"),
            model: text("model"),
            fallback_model: text("fallback_model"),
            prompt: text("prompt"),
            env: text("env"),
            permission: text("permission"),
            allow: list("allow"),
            mcp_config: text("mcp_config").map(|m| expand(&m)),
            command: list("command"),
        })
    }
}

async fn list(client: &Client) -> Result<Vec<JobView>> {
    match client.jobs(JobAction::List).await? {
        Reply::Jobs { jobs, .. } => Ok(jobs),
        other => bail!("unexpected reply {other:?}"),
    }
}

pub async fn run(client: &Client, action: Option<JobsCmd>) -> Result<()> {
    let action = action.unwrap_or(JobsCmd::List { json: false });
    let reply = match action {
        JobsCmd::List { json } => {
            let jobs = list(client).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&jobs)?);
            } else {
                print_jobs(&jobs);
            }
            return Ok(());
        }
        JobsCmd::Add { name, spec } => {
            let job = spec.new_job(name)?;
            client
                .jobs(JobAction::Put {
                    job: Box::new(job),
                    replace: false,
                })
                .await?
        }
        JobsCmd::Edit { name, spec } => {
            let Some(current) = list(client).await?.into_iter().find(|v| v.job.name == name) else {
                bail!("no job named {name:?}");
            };
            let job = spec.apply(current.job)?;
            client
                .jobs(JobAction::Put {
                    job: Box::new(job),
                    replace: true,
                })
                .await?
        }
        JobsCmd::Propose { what } => {
            let proposal = match what {
                ProposeCmd::Add { name, spec } => propose(client, name, spec, false).await?,
                ProposeCmd::Edit { name, spec } => propose(client, name, spec, true).await?,
            };
            print!("{}", proposed(&proposal));
            return Ok(());
        }
        JobsCmd::Proposals { json } => {
            let Reply::Jobs { proposals, .. } = client.jobs(JobAction::List).await? else {
                bail!("unexpected reply");
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&proposals)?);
            } else if proposals.is_empty() {
                println!("No job proposals.");
            } else {
                for p in &proposals {
                    println!("{}", describe(p));
                }
            }
            return Ok(());
        }
        JobsCmd::Approve { id } => {
            client
                .jobs(JobAction::Answer {
                    id,
                    approve: true,
                    job: None,
                })
                .await?
        }
        JobsCmd::Reject { id } => {
            client
                .jobs(JobAction::Answer {
                    id,
                    approve: false,
                    job: None,
                })
                .await?
        }
        JobsCmd::Rm { name } => client.jobs(JobAction::Remove { name }).await?,
        JobsCmd::Pause { name } => client.jobs(JobAction::Pause { name, paused: true }).await?,
        JobsCmd::Resume { name } => {
            client
                .jobs(JobAction::Pause {
                    name,
                    paused: false,
                })
                .await?
        }
        JobsCmd::Run { name } => client.jobs(JobAction::Run { name, retry: false }).await?,
        JobsCmd::Retry { name } => client.jobs(JobAction::Run { name, retry: true }).await?,
        JobsCmd::History { name, json } => {
            let Reply::JobRuns { runs } = client.jobs(JobAction::History { name }).await? else {
                bail!("unexpected reply");
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&runs)?);
            } else if runs.is_empty() {
                println!("No runs yet.");
            } else {
                for r in &runs {
                    println!("{}", run_line(r));
                }
            }
            return Ok(());
        }
    };
    match reply {
        Reply::Jobs { jobs, .. } => print_jobs(&jobs),
        Reply::JobRuns { runs } => {
            for r in &runs {
                match r.session {
                    Some((id, _)) => println!("{} started as session {id}", r.job),
                    None => println!("{}", run_line(r)),
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// A proposal as text: who proposed what, every field of a new job, or only
/// what an edit changes. `!` marks what hands the run more than it gets by
/// default. An env file is its path, never what's in it.
pub fn describe(p: &JobProposal) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let from = p
        .session_name
        .as_deref()
        .map(|n| format!(" in {n}"))
        .unwrap_or_default();
    let what = if p.was.is_some() {
        "change to"
    } else {
        "new job"
    };
    let _ = writeln!(
        out,
        "#{} {what} {:?}, from {}{from}",
        p.id, p.job.name, p.by
    );
    let mark = |flag: bool| if flag { "!" } else { " " };
    match &p.was {
        Some(was) => {
            for (label, before, after, flag) in valkyrie_proto::job::spec_diff(was, &p.job) {
                let before = if before.is_empty() {
                    "-".into()
                } else {
                    before
                };
                let after = if after.is_empty() { "-".into() } else { after };
                let _ = writeln!(out, " {} {label:<10} {before} -> {after}", mark(flag));
            }
        }
        None => {
            for f in valkyrie_proto::job::spec(&p.job) {
                let _ = writeln!(out, " {} {:<10} {}", mark(f.flag), f.label, f.value);
            }
        }
    }
    out
}

pub(crate) fn when(ms: u64) -> String {
    jiff::Timestamp::from_millisecond(ms as i64)
        .map(|t| {
            t.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%a %d %b %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// A due run that waits for the quota (backlog #706), as the TUI says it.
fn held_run(held: &valkyrie_proto::QuotaHeld) -> String {
    match held.resets_at {
        Some(at) => format!("held until {}: {}", when(at * 1000), held.why),
        None => format!("held: {}", held.why),
    }
}

fn print_jobs(jobs: &[JobView]) {
    if jobs.is_empty() {
        println!("No jobs. Add one with `valk jobs add NAME --cron ...`.");
        return;
    }
    for v in jobs {
        let j = &v.job;
        let what = match &j.run {
            JobRun::Agent {
                agent,
                model,
                fallback_model,
                env,
                ..
            } => {
                let fallback = fallback_model
                    .as_ref()
                    .map(|m| format!(" (fallback {m})"))
                    .unwrap_or_default();
                format!("{agent} {model}{fallback} as {}", env.describe())
            }
            JobRun::Command { argv, .. } => argv.join(" "),
        };
        let next = if j.paused {
            "paused".to_owned()
        } else if let Some(held) = &v.held {
            held_run(held)
        } else {
            v.next_ms
                .map_or("never".to_owned(), |ms| format!("next {}", when(ms)))
        };
        let quiet = if j.quiet { "  quiet" } else { "" };
        let reports = j
            .reports
            .map(|p| format!("  reports to {}", p.as_reports()))
            .unwrap_or_default();
        println!("{}  [{}]  {next}{quiet}{reports}", j.name, j.cron);
        println!("    {what}  in {}", j.folder.display());
        if let Some(r) = &v.last {
            println!("    last: {}", run_line(r));
        }
    }
}

fn run_line(r: &JobRunRecord) -> String {
    let state = match (r.ok, r.ended_ms) {
        (_, None) => "running".to_owned(),
        (Some(true), _) if r.quiet => "ok · quiet (no report)".to_owned(),
        (Some(true), _) => "ok".to_owned(),
        _ => format!("failed: {}", r.why.as_deref().unwrap_or("?")),
    };
    let took = r
        .ended_ms
        .map(|e| format!(", {}s", e.saturating_sub(r.started_ms) / 1000))
        .unwrap_or_default();
    let usage = r
        .usage
        .as_ref()
        .map(|u| {
            let cost = u.cost_usd.map(|c| format!(", ${c:.3}")).unwrap_or_default();
            format!(
                ", {} in / {} out tokens{cost}",
                u.input_tokens + u.cache_read_tokens + u.cache_write_tokens,
                u.output_tokens
            )
        })
        .unwrap_or_default();
    let session = r
        .session
        .map(|(id, _)| format!(", session {id}"))
        .unwrap_or_default();
    let trigger = match r.trigger {
        Trigger::Schedule => "scheduled",
        Trigger::Missed => "missed while down",
        Trigger::Held => "waited for quota",
        Trigger::Now => "by hand",
        Trigger::Retry => "retry",
        Trigger::Fallback => "on the fallback model",
        Trigger::Unknown => "?",
    };
    format!(
        "{} {} ({trigger}{took}{session}{usage}): {state}",
        r.job,
        when(r.started_ms)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_with_a_unit() {
        assert_eq!(parse_duration("90s"), Ok(90));
        assert_eq!(parse_duration("30m"), Ok(1800));
        assert_eq!(parse_duration("2h"), Ok(7200));
        assert_eq!(parse_duration("45"), Ok(45));
        assert!(parse_duration("0m").is_err());
        assert!(parse_duration("1d").is_err());
    }

    /// `--reports` (backlog #526): chat or inbox overrides the folder; auto
    /// clears the override; an edit without it keeps the job's.
    #[test]
    fn reports_sets_and_clears_the_override() {
        assert_eq!(parse_reports("chat"), Ok(ReportsTo(Some(Place::Personal))));
        assert_eq!(parse_reports("inbox"), Ok(ReportsTo(Some(Place::Project))));
        assert_eq!(parse_reports("auto"), Ok(ReportsTo(None)));
        assert!(parse_reports("phone").is_err());
        let cwd = std::path::Path::new("/tmp");
        let spec = |reports: Option<&str>| {
            let mut args = serde_json::json!({"command": ["true"], "cron": "@daily"});
            if let Some(r) = reports {
                args["reports"] = r.into();
            }
            Spec::from_json(&args, cwd).unwrap()
        };
        let job = spec(Some("chat")).new_job("j".into()).unwrap();
        assert_eq!(job.reports, Some(Place::Personal));
        let kept = spec(None).apply(job.clone()).unwrap();
        assert_eq!(kept.reports, Some(Place::Personal));
        let cleared = spec(Some("auto")).apply(job).unwrap();
        assert_eq!(cleared.reports, None);
    }
}
