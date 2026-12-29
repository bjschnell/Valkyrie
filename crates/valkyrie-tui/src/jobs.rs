//! Jobs (backlog #477): the daemon's scheduled runs (#451), a section of their
//! own (`g j`, or `J` from home): schedules you manage going forward, where
//! History looks back. The list shows each job's schedule in words, its next
//! fire and how its last run went (#689); ↩ opens a job with its cron line, what
//! it runs and its runs, each leading to its report
//! (which stays in History's Reports, #450) or its session while that's open.
//! `r` runs it now, `R` retries a failed run, `p` pauses or resumes, `e` edits,
//! `x` twice removes, `n` adds one. Adding and editing go to the daemon, which
//! checks them as `valk jobs add` does; its refusal shows in the dialog.
//!
//! Every host's jobs (#521, #532): with other hosts about, each row names its
//! host, home's first, then each host's in `hosts`' order, live over the
//! read-only watch link home holds for it ([`crate::far`], ADR-0026 §4-5). A
//! host with nothing to list is a row saying why. Another host's job opens to
//! read: its details and last run, which is all the link carries. Changing or
//! running it is that host's, so ↩ there opens it over `valk --remote`.
//!
//! A job an agent proposed (backlog #522) opens here from Needs you in the
//! same dialog, filled in: saving it approves the proposal as edited.

use crate::edit::LineEdit;
use crate::far::{self, Link};
use crate::theme::Theme;
use crate::{fit, next_key};
use ratatui::layout::Rect;
use ratatui::style::{self, Color, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use std::path::PathBuf;
use valkyrie_proto::schedule::{COMMON, cron_words, next_words};
use valkyrie_proto::{
    Job, JobEnv, JobProposal, JobRun, JobRunRecord, JobView, Place, PushPolicy, RunReport,
    SessionId, Trigger,
};

/// What a key on the page asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Do {
    Close,
    Say(String),
    /// Read a job's runs (it was opened, or its last run moved).
    Runs(String),
    /// Open a run's report.
    Report(u64),
    Attach(SessionId),
    Run {
        name: String,
        retry: bool,
    },
    Pause {
        name: String,
        paused: bool,
    },
    Remove(String),
    Put {
        job: Box<Job>,
        replace: bool,
    },
    /// Approve a proposal (backlog #522) as the dialog left it.
    Answer {
        id: u64,
        job: Box<Job>,
    },
    /// Open another host's sessions, its jobs among them: `valk --remote`.
    OpenHost(String),
}

/// A job opened from the list.
#[derive(Debug)]
struct Open {
    name: String,
    /// The host it's on, as `hosts` holds it; `None`: home.
    host: Option<String>,
    cursor: usize,
    /// Newest first; `None` until read.
    runs: Option<Vec<JobRunRecord>>,
    /// The last run the runs were read at (id, ended), to read again when it moves.
    at: Option<(u64, Option<u64>)>,
    /// `x` once: the next `x` removes it.
    armed: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Page {
    /// The row the cursor is on; none yet: the first. A row and not a number,
    /// since a host's jobs come and go above it.
    cursor: Option<Key>,
    open: Option<Open>,
    form: Option<Form>,
    /// The other hosts as they stand, listed after home's jobs (#521).
    hosts: Vec<far::Host>,
    /// The repositories the dialog offers as a job's folder (#724).
    repos: Vec<PathBuf>,
}

/// A row, by what it is: a job by host (`None`: home) and name, as two hosts
/// may each have a job of that name, or a host's own row.
#[derive(Debug, Clone, PartialEq)]
enum Key {
    Job(Option<String>, String),
    Host(String),
}

/// A row of the list.
#[derive(Debug, Clone, Copy)]
enum Row<'a> {
    Job(Option<&'a far::Host>, &'a JobView),
    /// A host with nothing to list.
    Host(&'a far::Host),
}

impl Row<'_> {
    fn key(&self) -> Key {
        match self {
            Row::Job(h, v) => Key::Job(h.map(|h| h.entry.clone()), v.job.name.clone()),
            Row::Host(h) => Key::Host(h.entry.clone()),
        }
    }

    /// The other host it's on.
    fn host(&self) -> Option<&str> {
        match self {
            Row::Job(h, _) => h.map(|h| h.entry.as_str()),
            Row::Host(h) => Some(&h.entry),
        }
    }
}

/// Home's jobs, then each host's.
fn rows<'a>(jobs: &'a [JobView], hosts: &'a [far::Host]) -> Vec<Row<'a>> {
    let mut rows: Vec<Row> = jobs.iter().map(|v| Row::Job(None, v)).collect();
    for h in hosts {
        match h.jobs.as_deref() {
            None | Some([]) => rows.push(Row::Host(h)),
            Some(theirs) => rows.extend(theirs.iter().map(|v| Row::Job(Some(h), v))),
        }
    }
    rows
}

/// Where the cursor is among `rows`. A row that's gone leaves it on that
/// host's first, as when its jobs take its own row's place.
fn cursor_at(cursor: Option<&Key>, rows: &[Row]) -> usize {
    let Some(key) = cursor else { return 0 };
    rows.iter()
        .position(|r| r.key() == *key)
        .or_else(|| {
            let (Key::Job(Some(host), _) | Key::Host(host)) = key else {
                return None;
            };
            rows.iter().position(|r| r.host() == Some(host))
        })
        .unwrap_or(0)
}

/// The job `o` is of, while it's listed.
fn view_of<'a>(o: &Open, jobs: &'a [JobView], hosts: &'a [far::Host]) -> Option<&'a JobView> {
    let on = match &o.host {
        None => jobs,
        Some(host) => hosts.iter().find(|h| h.entry == *host)?.jobs.as_deref()?,
    };
    on.iter().find(|v| v.job.name == o.name)
}

/// The key of a job's last run, to tell when it moved.
fn last_key(v: &JobView) -> Option<(u64, Option<u64>)> {
    v.last.as_ref().map(|r| (r.id, r.ended_ms))
}

/// A run's state: going, done or failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunState {
    Running,
    Ok,
    Failed,
}

pub(crate) fn run_state(r: &JobRunRecord) -> RunState {
    match (r.ended_ms, r.ok) {
        (None, _) => RunState::Running,
        (Some(_), Some(true)) => RunState::Ok,
        _ => RunState::Failed,
    }
}

/// A run's outcome in a word or a few: running, ok, or why it failed.
pub(crate) fn outcome(r: &JobRunRecord) -> String {
    match run_state(r) {
        RunState::Running => "running".into(),
        RunState::Ok if r.quiet => "ok · quiet".into(),
        RunState::Ok => "ok".into(),
        RunState::Failed => r.why.clone().unwrap_or_else(|| "failed".into()),
    }
}

/// How long it took, or has taken: "45s", "3m 05s", "1h 02m".
pub(crate) fn length(r: &JobRunRecord, now_ms: u64) -> String {
    span(r.ended_ms.unwrap_or(now_ms).saturating_sub(r.started_ms) / 1000)
}

/// Seconds, as a run's length.
pub(crate) fn span(secs: u64) -> String {
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m {:02}s", s / 60, s % 60),
        s => format!("{}h {:02}m", s / 3600, (s / 60) % 60),
    }
}

fn count(n: u64) -> String {
    match n {
        n if n >= 100_000 => format!("{}k", n / 1000),
        n if n >= 1000 => format!("{:.1}k", n as f64 / 1000.0),
        n => n.to_string(),
    }
}

/// Tokens in (cache included) and out, and the cost where the agent says.
pub(crate) fn usage(r: &JobRunRecord) -> Option<String> {
    let u = r.usage.as_ref()?;
    let input = u.input_tokens + u.cache_read_tokens + u.cache_write_tokens;
    let cost = u
        .cost_usd
        .map(|c| format!(" · ${c:.3}"))
        .unwrap_or_default();
    Some(format!(
        "{} in · {} out{cost}",
        count(input),
        count(u.output_tokens)
    ))
}

fn trigger(t: Trigger) -> &'static str {
    match t {
        Trigger::Schedule => "scheduled",
        Trigger::Missed => "missed while down",
        Trigger::Held => "waited for quota",
        Trigger::Now => "by hand",
        Trigger::Retry => "retry",
        Trigger::Fallback => "on the fallback model",
        Trigger::Unknown => "",
    }
}

/// Who or what started a run, on its report's page.
pub(crate) fn started_by(t: Trigger) -> &'static str {
    match t {
        Trigger::Schedule => "schedule",
        Trigger::Missed => "schedule, missed while down",
        Trigger::Held => "schedule, waited for quota",
        Trigger::Now => "you",
        Trigger::Retry => "retry",
        Trigger::Fallback => "fallback model",
        Trigger::Unknown => "",
    }
}

/// An agent job's agent and model, and its fallback as `valk jobs list` says
/// it: "pi lan/qwen (fallback claude-haiku-5-5)". Empty for a command job.
pub(crate) fn agent_model(job: &Job) -> String {
    match &job.run {
        JobRun::Agent {
            agent,
            model,
            fallback_model,
            ..
        } => match fallback_model {
            Some(f) => format!("{agent} {model} (fallback {f})"),
            None => format!("{agent} {model}"),
        },
        JobRun::Command { .. } => String::new(),
    }
}

/// A local time, as `valk jobs list` says it.
pub(crate) fn when(ms: u64) -> String {
    jiff::Timestamp::from_millisecond(ms as i64)
        .map(|t| {
            t.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%a %d %b %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

pub(crate) fn next_line(v: &JobView) -> String {
    if v.job.paused {
        "paused".into()
    } else if let Some(held) = &v.held {
        held_run(held)
    } else {
        v.next_ms
            .map_or("never".into(), |ms| format!("next {}", when(ms)))
    }
}

/// A due run that waits for the quota (backlog #706), when it goes first: `held
/// until Thu 08:00: the week's quota is at 100%`.
fn held_run(held: &valkyrie_proto::QuotaHeld) -> String {
    match crate::held_until(held) {
        Some(at) => format!("held until {at}: {}", held.why),
        None => crate::held_line(held),
    }
}

/// When a job runs, in words, or its cron line where words won't do.
fn schedule(j: &Job) -> String {
    cron_words(&j.cron).unwrap_or_else(|| j.cron.clone())
}

/// What a job's row says after its schedule: when it's next (or that it's
/// paused), then how its last run went.
fn row_line(v: &JobView, now_ms: u64) -> String {
    let next = match v.next_ms {
        _ if v.job.paused => "paused".into(),
        _ if v.held.is_some() => v.held.as_ref().map(held_run).unwrap_or_default(),
        Some(ms) => next_words(ms as i64 - now_ms as i64),
        None => "no next run".into(),
    };
    if v.job.paused && v.last.is_none() {
        return next;
    }
    format!("{next} · {}", last_line(v.last.as_ref()))
}

/// How a job's last run went: "last run ok", "last run failed: exited 1".
fn last_line(r: Option<&JobRunRecord>) -> String {
    let Some(r) = r else {
        return "hasn't run yet".into();
    };
    match (run_state(r), &r.why) {
        (RunState::Running, _) => "running now".into(),
        (RunState::Ok, _) => "last run ok".into(),
        (RunState::Failed, None) => "last run failed".into(),
        // These say how it went by themselves, and some aren't failures.
        (RunState::Failed, Some(why))
            if [
                "skipped",
                "lost",
                "couldn't start",
                "asked a question",
                "stopped for a permission",
                "waits for input",
            ]
            .iter()
            .any(|w| why.starts_with(w)) =>
        {
            format!("last run {why}")
        }
        (RunState::Failed, Some(why)) => format!("last run failed: {why}"),
    }
}

/// The last part of a job's folder, to name it on its row.
fn folder_name(path: &std::path::Path) -> String {
    let short = crate::short_path(path);
    match path.file_name() {
        Some(name) if short != "~" => name.to_string_lossy().into_owned(),
        _ => short,
    }
}

fn can_retry(v: &JobView) -> bool {
    v.last
        .as_ref()
        .is_some_and(|r| run_state(r) == RunState::Failed)
}

impl Page {
    pub(crate) fn list() -> Self {
        Self::default()
    }

    /// Opens job `name`, as ↩ on its row does: a report's `o` (backlog #528).
    /// Its runs are the caller's to read ([`Do::Runs`]); Esc goes to the list.
    pub(crate) fn open_on(&mut self, name: &str, jobs: &[JobView]) {
        self.form = None;
        self.cursor = Some(Key::Job(None, name.to_owned()));
        self.open = Some(Open {
            name: name.to_owned(),
            host: None,
            cursor: 0,
            runs: None,
            at: jobs.iter().find(|v| v.job.name == name).and_then(last_key),
            armed: false,
        });
    }

    /// A proposal's dialog, filled in: saving approves it as edited, Esc goes
    /// back to the Inbox it was opened from.
    pub(crate) fn answer(p: &JobProposal) -> Self {
        Self {
            form: Some(Form::answer(p)),
            ..Self::default()
        }
    }

    /// The other hosts as they stand now (#532).
    pub(crate) fn hosts_now(&mut self, hosts: &[far::Host]) {
        self.hosts = hosts.to_vec();
    }

    /// The repositories the dialog offers, now or once it opens.
    pub(crate) fn repos_now(&mut self, repos: Vec<PathBuf>) {
        if let Some(f) = &mut self.form {
            f.repos = repos.clone();
        }
        self.repos = repos;
    }

    /// The job open, if any.
    #[cfg(test)]
    pub(crate) fn open_job(&self) -> Option<&str> {
        self.open.as_ref().map(|o| o.name.as_str())
    }

    /// On the list, with no dialog: `g` and `[ ]` are the sections'.
    pub(crate) fn at_list(&self) -> bool {
        self.open.is_none() && self.form.is_none()
    }

    /// The dialog is up: it has the keyboard, text included.
    pub(crate) fn typing(&self) -> bool {
        self.form.is_some()
    }

    /// The runs read for the open job.
    pub(crate) fn runs_read(&mut self, name: &str, runs: Vec<JobRunRecord>) {
        if let Some(o) = &mut self.open
            && o.host.is_none()
            && o.name == name
        {
            o.cursor = o.cursor.min(runs.len().saturating_sub(1));
            o.runs = Some(runs);
        }
    }

    /// The jobs moved: the open job's runs to read again, if its last run moved.
    pub(crate) fn jobs_moved(&mut self, jobs: &[JobView]) -> Option<Do> {
        let o = self.open.as_mut().filter(|o| o.host.is_none())?;
        let v = jobs.iter().find(|v| v.job.name == o.name)?;
        let at = last_key(v);
        (at != o.at).then(|| {
            o.at = at;
            Do::Runs(o.name.clone())
        })
    }

    /// The daemon refused the dialog's job: say why there, and keep it open.
    pub(crate) fn refused(&mut self, why: String) {
        if let Some(f) = &mut self.form {
            f.error = Some(why);
        }
    }

    /// The dialog's job was saved: close it, on that job's page.
    pub(crate) fn saved(&mut self, name: &str, jobs: &[JobView]) -> Option<Do> {
        self.form = None;
        let at = jobs.iter().find(|v| v.job.name == name).and_then(last_key);
        let same = self
            .open
            .as_ref()
            .is_some_and(|o| o.host.is_none() && o.name == name);
        if !same {
            self.open = Some(Open {
                name: name.to_owned(),
                host: None,
                cursor: 0,
                runs: None,
                at,
                armed: false,
            });
            return Some(Do::Runs(name.to_owned()));
        }
        None
    }

    /// Keys while the page is open. `session` says whether a run's session is
    /// still there.
    pub(crate) fn keys(
        &mut self,
        mut bytes: &[u8],
        jobs: &[JobView],
        session: impl Fn(&JobRunRecord) -> Option<SessionId>,
    ) -> Vec<Do> {
        let mut out = Vec::new();
        while !bytes.is_empty() {
            if let Some(form) = &mut self.form {
                let (used, done) = form.keys(bytes);
                bytes = &bytes[used..];
                match done {
                    Some(FormDone::Cancel) => {
                        if form.answering.is_some() {
                            out.push(Do::Close);
                        }
                        self.form = None;
                    }
                    Some(FormDone::Save) => match (form.job(), form.answering) {
                        (Ok(job), Some(id)) => out.push(Do::Answer {
                            id,
                            job: Box::new(job),
                        }),
                        (Ok(job), None) => out.push(Do::Put {
                            job: Box::new(job),
                            replace: form.editing.is_some(),
                        }),
                        (Err(why), _) => form.error = Some(why),
                    },
                    None => {}
                }
                continue;
            }
            let key = next_key(bytes);
            let whole = key.len() == bytes.len();
            bytes = &bytes[key.len()..];
            let back = matches!(key, b"q" | [0x03]) || (key == b"\x1b" && whole);
            if let Some(o) = &mut self.open {
                let Some(v) = view_of(o, jobs, &self.hosts) else {
                    // Removed, or its host went away: back to the list.
                    self.open = None;
                    continue;
                };
                // Another host's job is read here and changed there.
                if let Some(host) = &o.host {
                    let host = crate::connections::name(host).to_owned();
                    match key {
                        b"\r" | b"\n" => out.push(Do::OpenHost(host)),
                        b"r" | b"R" | b"p" | b"e" | b"x" => out.push(Do::Say(format!(
                            "{} is {host}'s: ↩ opens {host}, where J has it",
                            o.name
                        ))),
                        b"n" => self.form = Some(Form::new().offering(&self.repos)),
                        _ if back => self.open = None,
                        _ => {}
                    }
                    continue;
                }
                if key != b"x" {
                    o.armed = false;
                }
                let runs = o.runs.as_deref().unwrap_or_default();
                let name = o.name.clone();
                match key {
                    b"k" | b"\x1b[A" | b"\x1bOA" => o.cursor = o.cursor.saturating_sub(1),
                    b"j" | b"\x1b[B" | b"\x1bOB" => {
                        o.cursor = (o.cursor + 1).min(runs.len().saturating_sub(1))
                    }
                    b"\r" | b"\n" => match runs.get(o.cursor) {
                        Some(r) => out.push(match (r.report, session(r)) {
                            (Some(id), _) => Do::Report(id),
                            (None, Some(s)) => Do::Attach(s),
                            (None, None) if r.ended_ms.is_none() => {
                                Do::Say("it's starting: no session yet".into())
                            }
                            (None, None) => Do::Say("that run left no report".into()),
                        }),
                        None => out.push(Do::Say("no runs yet: r runs it now".into())),
                    },
                    b"r" => out.push(Do::Run { name, retry: false }),
                    b"R" if can_retry(v) => out.push(Do::Run { name, retry: true }),
                    b"R" => out.push(Do::Say(format!(
                        "{name}'s last run didn't fail: r runs it now"
                    ))),
                    b"p" => out.push(Do::Pause {
                        name,
                        paused: !v.job.paused,
                    }),
                    b"e" => self.form = Some(Form::edit(&v.job).offering(&self.repos)),
                    b"n" => self.form = Some(Form::new().offering(&self.repos)),
                    b"x" if o.armed => {
                        o.armed = false;
                        out.push(Do::Remove(name));
                    }
                    b"x" => {
                        o.armed = true;
                        out.push(Do::Say(format!(
                            "x again removes {name}; its runs and reports stay"
                        )));
                    }
                    _ if back => self.open = None,
                    _ => {}
                }
                continue;
            }
            let rows = rows(jobs, &self.hosts);
            let at = cursor_at(self.cursor.as_ref(), &rows);
            let key_of = |i: usize| rows.get(i).map(Row::key);
            match key {
                b"k" | b"\x1b[A" | b"\x1bOA" => self.cursor = key_of(at.saturating_sub(1)),
                b"j" | b"\x1b[B" | b"\x1bOB" => {
                    self.cursor = key_of((at + 1).min(rows.len().saturating_sub(1)))
                }
                b"\r" | b"\n" => match rows.get(at) {
                    Some(Row::Job(host, v)) => {
                        let open = Open {
                            name: v.job.name.clone(),
                            host: host.map(|h| h.entry.clone()),
                            cursor: 0,
                            runs: None,
                            at: last_key(v),
                            armed: false,
                        };
                        if host.is_none() {
                            out.push(Do::Runs(open.name.clone()));
                        }
                        self.cursor = key_of(at);
                        self.open = Some(open);
                    }
                    Some(Row::Host(h)) => out.push(Do::OpenHost(h.name().to_owned())),
                    None => {}
                },
                b"n" => self.form = Some(Form::new().offering(&self.repos)),
                _ if back => out.push(Do::Close),
                _ => {}
            }
        }
        out
    }

    pub(crate) fn draw(
        &self,
        frame: &mut ratatui::Frame,
        jobs: Option<&[JobView]>,
        reports: &[RunReport],
        has_session: impl Fn(&JobRunRecord) -> bool,
        now_ms: u64,
        t: &Theme,
    ) {
        let area = frame.area();
        let rect = crate::section_rect(area);
        frame.render_widget(Clear, rect);
        let inner = rect.width.saturating_sub(4) as usize;
        let hint = |k: &'static str, w: &'static str| [k.fg(t.accent).bold(), w.fg(t.muted)];
        let room = crate::section_room(rect, t);
        let list = jobs.unwrap_or_default();
        let open = self
            .open
            .as_ref()
            .and_then(|o| Some((o, view_of(o, list, &self.hosts)?)));

        let (title, lines, hints, around) = match open {
            Some((o, v)) => {
                let j = &v.job;
                let mut lines = vec![
                    Line::default(),
                    Line::from(vec![
                        format!(" {} ", schedule(j)).fg(t.secondary()),
                        format!("· {}", next_line(v)).fg(t.muted),
                    ]),
                ];
                let fact = |k: &str, v: String| {
                    Line::from(vec![
                        format!(" {k:<10}").fg(t.muted),
                        fit(&v, inner.saturating_sub(11)).fg(t.fg),
                    ])
                };
                lines.push(fact("cron line", j.cron.clone()));
                match &j.run {
                    JobRun::Agent {
                        prompt,
                        env,
                        permission,
                        allowed_tools,
                        ..
                    } => {
                        lines.push(fact("agent", agent_model(j)));
                        lines.push(fact(
                            "runs as",
                            match env {
                                JobEnv::Inherit => "the daemon's login (inherit)".into(),
                                JobEnv::File(p) => p.display().to_string(),
                            },
                        ));
                        lines.push(fact("prompt", prompt.replace('\n', " ⏎ ")));
                        let may: Vec<&str> = permission
                            .iter()
                            .map(String::as_str)
                            .chain(allowed_tools.iter().map(String::as_str))
                            .collect();
                        if !may.is_empty() {
                            lines.push(fact("may use", may.join(", ")));
                        }
                    }
                    JobRun::Command { argv, env } => {
                        lines.push(fact("command", join_argv(argv)));
                        if let JobEnv::File(p) = env {
                            lines.push(fact("env file", p.display().to_string()));
                        }
                    }
                }
                lines.push(fact("in", j.folder.display().to_string()));
                if j.quiet {
                    lines.push(fact(
                        "when ok",
                        "quiet if it says nothing: no report".into(),
                    ));
                }
                if let Some(p) = j.reports {
                    lines.push(fact(
                        "reports",
                        format!("{}, whatever its folder", reports_word(p)),
                    ));
                }
                lines.push(Line::default());
                if let Some(host) = &o.host {
                    let host = crate::connections::name(host);
                    lines.push(" Last run ".fg(t.dim()).bold().into());
                    lines.push(match &v.last {
                        None => "   None yet.".fg(t.muted).into(),
                        // Its report and session are that host's to open.
                        Some(r) => {
                            let r = JobRunRecord {
                                report: None,
                                ..r.clone()
                            };
                            run_row(&r, false, false, now_ms, inner, t)
                        }
                    });
                    lines.push(Line::default());
                    let more = format!(" Earlier runs and changes are on {host}: ↩, then J.");
                    lines.push(fit(&more, inner).fg(t.muted).into());
                    let mut hints = hint(" ↩ ", "open ").to_vec();
                    hints.push(format!("{host} ").fg(t.muted));
                    hints.extend(hint(" esc ", "back "));
                    let title = format!(" {} · {host} ", j.name);
                    (title, lines, hints, "read-only")
                } else {
                    let runs = o.runs.as_deref();
                    lines.push(Line::from(vec![
                        " Runs ".fg(t.dim()).bold(),
                        runs.map(|r| format!("· {}", r.len()))
                            .unwrap_or_default()
                            .fg(t.muted),
                    ]));
                    let head = lines.len();
                    let mut at_cursor = head;
                    match runs {
                        None => lines.push("   reading…".fg(t.muted).into()),
                        Some([]) => lines.push("   None yet: r runs it now.".fg(t.muted).into()),
                        Some(runs) => {
                            for (i, r) in runs.iter().enumerate() {
                                let here = i == o.cursor;
                                lines.push(run_row(r, here, has_session(r), now_ms, inner, t));
                                lines.extend(
                                    reports
                                        .iter()
                                        .find(|x| Some(x.id) == r.report)
                                        .and_then(|x| said_row(x, here, inner, t)),
                                );
                                if here {
                                    // Its last line, to scroll to.
                                    at_cursor = lines.len() - 1;
                                }
                            }
                        }
                    }
                    let skip = (at_cursor + 1).saturating_sub(room);
                    let lines: Vec<Line> = lines.into_iter().skip(skip).collect();
                    let mut hints = hint(" r ", "run now ").to_vec();
                    if can_retry(v) {
                        hints.extend(hint(" R ", "retry "));
                    }
                    hints.extend(hint(" p ", if j.paused { "resume " } else { "pause " }));
                    hints.extend(hint(" e ", "edit "));
                    hints.extend(hint(" esc ", "back "));
                    (
                        format!(" {} ", j.name),
                        lines,
                        hints,
                        "j/k runs · ↩ report · x remove",
                    )
                }
            }
            None => {
                let rows = rows(list, &self.hosts);
                let count = rows.iter().filter(|r| matches!(r, Row::Job(..))).count();
                let mut lines = vec![
                    Line::default(),
                    Line::from(vec![
                        " Jobs ".fg(t.dim()).bold(),
                        format!("· {count}").fg(t.muted),
                    ]),
                ];
                if jobs.is_some() && count == 0 {
                    lines.push(
                        "   None yet: n adds one, an agent or a command on a cron line."
                            .fg(t.muted)
                            .into(),
                    );
                }
                let cursor = cursor_at(self.cursor.as_ref(), &rows);
                let mut at_cursor = 0;
                for (i, row) in rows.iter().enumerate() {
                    let here = i == cursor;
                    if here {
                        at_cursor = lines.len();
                    }
                    match row {
                        Row::Job(host, v) => {
                            // With other hosts about, home's say so too (#521).
                            let host = host
                                .map(far::Host::name)
                                .or((!self.hosts.is_empty()).then_some("home"));
                            lines.extend(job_rows(v, host, here, now_ms, inner, t));
                        }
                        Row::Host(h) => lines.push(host_row(h, here, inner, t)),
                    }
                }
                let skip = (at_cursor + 2).saturating_sub(room);
                let lines: Vec<Line> = lines.into_iter().skip(skip).collect();
                let mut hints = Vec::new();
                if !rows.is_empty() {
                    hints.extend(hint(" ↩ ", "open "));
                }
                hints.extend(hint(" n ", "new job "));
                hints.extend(hint(" esc ", "close "));
                (" Jobs ".to_owned(), lines, hints, "j/k move")
            }
        };
        let block = crate::section_block(t)
            .title(title.fg(t.fg).bold())
            .title_bottom(
                crate::page_footer(hints, around, rect.width.saturating_sub(2), t).left_aligned(),
            );
        frame.render_widget(Paragraph::new(lines).block(block), rect);
        if let Some(form) = &self.form {
            form.draw(frame, rect, t);
        }
    }
}

fn state_color(s: Option<RunState>, t: &Theme) -> Color {
    match s {
        Some(RunState::Running) => t.working,
        Some(RunState::Ok) => t.done,
        Some(RunState::Failed) => t.blocked,
        None => t.muted,
    }
}

/// A job's two rows: the dot (its last run's state; idle when paused or never
/// run), name and folder; then its schedule, next fire and how the last run went.
fn job_rows(
    v: &JobView,
    host: Option<&str>,
    here: bool,
    now_ms: u64,
    width: usize,
    t: &Theme,
) -> [Line<'static>; 2] {
    let j = &v.job;
    let state = (!j.paused)
        .then(|| v.last.as_ref().map(run_state))
        .flatten();
    let mark = |m: &'static str| if here { m.fg(t.accent) } else { " ".into() };
    let when = v
        .last
        .as_ref()
        .map(|r| crate::age(r.started_ms, now_ms))
        .unwrap_or_default();
    let room = width.saturating_sub(j.name.chars().count() + when.chars().count() + 8);
    let folder = fit(&format!("  {}", folder_name(&j.folder)), room);
    let pad = room.saturating_sub(folder.chars().count());
    let name_color = if j.paused { t.secondary() } else { t.fg };
    let mut first = Line::from(vec![
        mark("▌"),
        " ● ".fg(state_color(state, t)),
        j.name.clone().fg(name_color).bold(),
        folder.fg(t.muted),
        " ".repeat(pad).into(),
        format!("  {when}").fg(t.muted),
    ]);
    let host = host.map(|h| format!("{h} · ")).unwrap_or_default();
    let mut room = width.saturating_sub(5);
    let mut part = |text: String| {
        let text = fit(&text, room);
        room = room.saturating_sub(text.chars().count());
        text
    };
    let mut second = Line::from(vec![
        mark("▌"),
        "   ".into(),
        part(host).fg(t.muted),
        part(schedule(j)).fg(t.secondary()),
        part(format!(" · {}", row_line(v, now_ms))).fg(t.muted),
    ]);
    if here {
        first = first.style(style::Style::new().bg(t.selection));
        second = second.style(style::Style::new().bg(t.selection));
    }
    [first, second]
}

/// A host with nothing to list (#521): its name and why; ↩ opens it.
fn host_row(h: &far::Host, here: bool, width: usize, t: &Theme) -> Line<'static> {
    let (say, state) = match (&h.link, &h.jobs) {
        (Link::Linked, Some(_)) => ("no jobs".into(), None),
        (Link::Linked, None) => ("reading its jobs…".into(), Some(RunState::Running)),
        (Link::Asking, _) => (h.why(), Some(RunState::Running)),
        (Link::NotLinked, _) => (h.why(), None),
        (Link::Refused | Link::Outdated(_) | Link::Away(_), _) => (h.why(), Some(RunState::Failed)),
    };
    let name = h.name().to_owned();
    let room = width.saturating_sub(name.chars().count() + 8);
    let line = Line::from(vec![
        if here { "▌".fg(t.accent) } else { " ".into() },
        " ● ".fg(state_color(state, t)),
        name.fg(t.fg).bold(),
        "  ".into(),
        fit(&say, room).fg(t.muted),
    ]);
    if here {
        line.style(style::Style::new().bg(t.selection))
    } else {
        line
    }
}

/// One run: its dot, start, outcome, then trigger, length, tokens, and where it leads.
fn run_row(
    r: &JobRunRecord,
    here: bool,
    live: bool,
    now_ms: u64,
    width: usize,
    t: &Theme,
) -> Line<'static> {
    let state = run_state(r);
    let mark = if here { "▌".fg(t.accent) } else { " ".into() };
    let mut about: Vec<String> = [trigger(r.trigger).to_owned(), length(r, now_ms)]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
    about.extend(usage(r));
    let leads = match (r.report, live) {
        (Some(_), true) => "report · session",
        (Some(_), false) => "report",
        (None, true) => "session",
        (None, false) => "",
    };
    let head = format!("{} · {}", when(r.started_ms), outcome(r));
    let rest = format!("  {}", about.join(" · "));
    let room = width.saturating_sub(head.chars().count() + leads.chars().count() + 6);
    let rest = fit(&rest, room);
    let pad = room.saturating_sub(rest.chars().count());
    let mut line = Line::from(vec![
        mark,
        " ● ".fg(state_color(Some(state), t)),
        head.fg(t.fg),
        rest.fg(t.muted),
        " ".repeat(pad).into(),
        format!("  {leads}").fg(t.secondary()),
    ]);
    if here {
        line = line.style(style::Style::new().bg(t.selection));
    }
    line
}

/// Under a run: what its report says first, if it says anything.
fn said_row(r: &RunReport, here: bool, width: usize, t: &Theme) -> Option<Line<'static>> {
    let said = r.headline();
    if said.is_empty() {
        return None;
    }
    let mark = if here { "▌".fg(t.accent) } else { " ".into() };
    let line = Line::from(vec![
        mark,
        "   ".into(),
        fit(&said, width.saturating_sub(5)).fg(t.secondary()),
    ]);
    Some(if here {
        line.style(style::Style::new().bg(t.selection))
    } else {
        line
    })
}

/// Splits a command line as a shell would, quotes and backslashes only.
pub(crate) fn split_argv(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut any = false;
    let mut quote: Option<char> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some('"') if c == '\\' => cur.extend(chars.next()),
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                any = true;
            }
            None if c == '\\' => {
                cur.extend(chars.next());
                any = true;
            }
            None if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            None => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The argv back as a line `split_argv` reads the same.
pub(crate) fn join_argv(argv: &[String]) -> String {
    argv.iter()
        .map(|a| {
            if a.is_empty()
                || a.chars()
                    .any(|c| c.is_whitespace() || "\"'\\$`".contains(c))
            {
                format!("'{}'", a.replace('\'', r"'\''"))
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The add/edit dialog's fields, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Name,
    Cron,
    Folder,
    Kind,
    Agent,
    Model,
    Fallback,
    Prompt,
    Env,
    Permission,
    Tools,
    Mcp,
    Command,
    Timeout,
    Push,
    Quiet,
    Reports,
}

const AGENTS: [&str; 3] = ["claude", "codex", "pi"];
const PUSHES: [PushPolicy; 3] = [PushPolicy::OnFailure, PushPolicy::Always, PushPolicy::Never];
/// Where a job's reports go (#526): by its folder, or one place whatever it is.
const REPORTS: [Option<Place>; 3] = [None, Some(Place::Personal), Some(Place::Project)];

enum FormDone {
    Save,
    Cancel,
}

/// `n` or `e`'s dialog: a row per field, the one being typed marked.
#[derive(Debug)]
struct Form {
    /// The job being edited; `None` when adding.
    editing: Option<Job>,
    /// The proposal this approves (backlog #522), and whether it's a new job,
    /// whose name the user may still change.
    answering: Option<u64>,
    renamable: bool,
    field: Field,
    name: LineEdit,
    cron: LineEdit,
    folder: LineEdit,
    agent_job: bool,
    agent: usize,
    model: LineEdit,
    fallback: LineEdit,
    prompt: LineEdit,
    /// A prompt of several lines shows them joined; unchanged, it's kept as it was.
    prompt_was: Option<(String, String)>,
    env: LineEdit,
    permission: LineEdit,
    tools: LineEdit,
    mcp: LineEdit,
    command: LineEdit,
    timeout: LineEdit,
    push: usize,
    quiet: bool,
    reports: usize,
    error: Option<String>,
    /// Inside a bracketed paste.
    paste: bool,
    /// The repositories offered as its folder.
    repos: Vec<PathBuf>,
    /// The field has been typed in since the cursor came to it: ←/→ move in it.
    typed: bool,
    /// ←/→ just picked what the field says: typing starts over.
    picked: bool,
}

impl Form {
    fn new() -> Self {
        Self {
            editing: None,
            answering: None,
            renamable: false,
            field: Field::Name,
            name: LineEdit::default(),
            cron: LineEdit::default(),
            folder: LineEdit::default(),
            agent_job: true,
            agent: 0,
            model: LineEdit::default(),
            fallback: LineEdit::default(),
            prompt: LineEdit::default(),
            prompt_was: None,
            env: LineEdit::default(),
            permission: LineEdit::default(),
            tools: LineEdit::default(),
            mcp: LineEdit::default(),
            command: LineEdit::default(),
            timeout: LineEdit::default(),
            push: 0,
            quiet: false,
            reports: 0,
            error: None,
            paste: false,
            repos: Vec::new(),
            typed: false,
            picked: false,
        }
    }

    fn offering(mut self, repos: &[PathBuf]) -> Self {
        self.repos = repos.to_vec();
        self
    }

    /// What ←/→ step through in a field you can also type in (#724).
    fn offers(&self, field: Field) -> Vec<String> {
        match field {
            Field::Cron => COMMON.map(str::to_owned).to_vec(),
            Field::Folder => self.repos.iter().map(|r| r.display().to_string()).collect(),
            _ => Vec::new(),
        }
    }

    /// Whether the field being typed says one of its offers, or nothing yet, and
    /// hasn't been typed in: ←/→ pick another.
    fn picking(&self) -> bool {
        let text = match self.field {
            Field::Cron => self.cron.text(),
            Field::Folder => self.folder.text(),
            _ => return false,
        };
        let offers = self.offers(self.field);
        !offers.is_empty() && !self.typed && (text.is_empty() || offers.iter().any(|o| o == text))
    }

    /// The next offer, or the one before.
    fn pick(&mut self, forward: bool) {
        let offers = self.offers(self.field);
        let n = offers.len();
        let field = self.field;
        let Some(text) = self.text(field) else {
            return;
        };
        let at = offers.iter().position(|o| o == text.text());
        let next = match (at, forward) {
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
            (None, true) => 0,
            (None, false) => n - 1,
        };
        *text = LineEdit::new(offers[next].clone());
        self.picked = true;
    }

    fn edit(job: &Job) -> Self {
        let mut f = Self::new();
        f.field = Field::Cron;
        f.name = LineEdit::new(job.name.clone());
        f.cron = LineEdit::new(job.cron.clone());
        f.folder = LineEdit::new(job.folder.display().to_string());
        f.push = PUSHES.iter().position(|p| *p == job.push).unwrap_or(0);
        f.quiet = job.quiet;
        f.reports = REPORTS.iter().position(|r| *r == job.reports).unwrap_or(0);
        if let Some(s) = job.timeout_secs {
            f.timeout = LineEdit::new(if s % 60 == 0 {
                (s / 60).to_string()
            } else {
                format!("{:.2}", s as f64 / 60.0)
            });
        }
        match &job.run {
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
                f.agent = AGENTS.iter().position(|a| a == agent).unwrap_or(0);
                f.model = LineEdit::new(model.clone());
                f.fallback = LineEdit::new(fallback_model.clone().unwrap_or_default());
                let shown = prompt.replace('\n', " ⏎ ");
                if shown != *prompt {
                    f.prompt_was = Some((shown.clone(), prompt.clone()));
                }
                f.prompt = LineEdit::new(shown);
                f.env = LineEdit::new(env.describe());
                f.permission = LineEdit::new(permission.clone().unwrap_or_default());
                f.tools = LineEdit::new(allowed_tools.join(", "));
                f.mcp = LineEdit::new(
                    mcp_config
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                );
            }
            JobRun::Command { argv, env } => {
                f.agent_job = false;
                f.command = LineEdit::new(join_argv(argv));
                if let JobEnv::File(p) = env {
                    f.env = LineEdit::new(p.display().to_string());
                }
            }
        }
        f.editing = Some(job.clone());
        f
    }

    fn answer(p: &JobProposal) -> Self {
        let mut f = Self::edit(&p.job);
        f.answering = Some(p.id);
        if p.was.is_none() {
            f.renamable = true;
            f.field = Field::Name;
        }
        f
    }

    /// The fields that show, by the kind of job and its agent.
    fn fields(&self) -> Vec<Field> {
        let mut out = Vec::new();
        if self.editing.is_none() || self.renamable {
            out.push(Field::Name);
        }
        out.extend([Field::Cron, Field::Folder, Field::Kind]);
        if self.agent_job {
            out.extend([
                Field::Agent,
                Field::Model,
                Field::Fallback,
                Field::Prompt,
                Field::Env,
                Field::Permission,
                Field::Tools,
            ]);
            if AGENTS[self.agent] == "claude" {
                out.push(Field::Mcp);
            }
        } else {
            out.extend([Field::Command, Field::Env]);
        }
        out.extend([Field::Timeout, Field::Push, Field::Quiet, Field::Reports]);
        out
    }

    fn text(&mut self, field: Field) -> Option<&mut LineEdit> {
        Some(match field {
            Field::Name => &mut self.name,
            Field::Cron => &mut self.cron,
            Field::Folder => &mut self.folder,
            Field::Model => &mut self.model,
            Field::Fallback => &mut self.fallback,
            Field::Prompt => &mut self.prompt,
            Field::Env => &mut self.env,
            Field::Permission => &mut self.permission,
            Field::Tools => &mut self.tools,
            Field::Mcp => &mut self.mcp,
            Field::Command => &mut self.command,
            Field::Timeout => &mut self.timeout,
            Field::Kind | Field::Agent | Field::Push | Field::Quiet | Field::Reports => {
                return None;
            }
        })
    }

    fn step(&mut self, forward: bool) {
        let fields = self.fields();
        let at = fields.iter().position(|f| *f == self.field).unwrap_or(0);
        let n = fields.len();
        self.field = fields[if forward {
            (at + 1) % n
        } else {
            (at + n - 1) % n
        }];
        (self.typed, self.picked) = (false, false);
    }

    fn change(&mut self, forward: bool) {
        let turn = |i: usize, n: usize| {
            if forward {
                (i + 1) % n
            } else {
                (i + n - 1) % n
            }
        };
        match self.field {
            Field::Kind => self.agent_job = !self.agent_job,
            Field::Agent => self.agent = turn(self.agent, AGENTS.len()),
            Field::Push => self.push = turn(self.push, PUSHES.len()),
            Field::Quiet => self.quiet = !self.quiet,
            Field::Reports => self.reports = turn(self.reports, REPORTS.len()),
            _ => {}
        }
    }

    /// Takes keys until the dialog is done or they run out: how many bytes it
    /// used, and whether it's done.
    fn keys(&mut self, bytes: &[u8]) -> (usize, Option<FormDone>) {
        let mut used = 0;
        let mut typed: Vec<u8> = Vec::new();
        let flush = |f: &mut Self, typed: &mut Vec<u8>| {
            if typed.is_empty() {
                return;
            }
            let s = String::from_utf8_lossy(typed).into_owned();
            typed.clear();
            let field = f.field;
            if std::mem::take(&mut f.picked)
                && let Some(text) = f.text(field)
            {
                *text = LineEdit::default();
            }
            if let Some(text) = f.text(field) {
                text.insert(&s);
            }
            f.typed = true;
        };
        while used < bytes.len() {
            let rest = &bytes[used..];
            let key = next_key(rest);
            let whole = key.len() == rest.len();
            used += key.len();
            if self.paste {
                match key {
                    b"\x1b[201~" => self.paste = false,
                    b"\r" | b"\n" | b"\t" => typed.push(b' '),
                    _ => typed.extend_from_slice(key),
                }
                continue;
            }
            let texty = self.text(self.field).is_some();
            if texty && key.iter().all(|&b| b >= 0x20 && b != 0x7f) {
                typed.extend_from_slice(key);
                continue;
            }
            flush(self, &mut typed);
            match key {
                b"\x1b[200~" => self.paste = true,
                b"\r" | b"\n" => return (used, Some(FormDone::Save)),
                b"\x1b" if whole => return (used, Some(FormDone::Cancel)),
                [0x03] => return (used, Some(FormDone::Cancel)),
                b"\t" | b"\x1b[B" | b"\x1bOB" => self.step(true),
                b"\x1b[Z" | b"\x1b[A" | b"\x1bOA" => self.step(false),
                b" " | b"l" | b"\x1b[C" | b"\x1bOC" if !texty => self.change(true),
                b"h" | b"\x1b[D" | b"\x1bOD" if !texty => self.change(false),
                b"\x1b[C" | b"\x1bOC" if self.picking() => self.pick(true),
                b"\x1b[D" | b"\x1bOD" if self.picking() => self.pick(false),
                _ => {
                    let field = self.field;
                    (self.typed, self.picked) = (true, false);
                    if let Some(text) = self.text(field) {
                        text.key(key);
                    }
                }
            }
            self.error = None;
        }
        flush(self, &mut typed);
        (used, None)
    }

    /// The job the dialog says, or what it lacks before it says one. What it
    /// says is the daemon's to check, as `valk jobs add`'s is.
    fn job(&self) -> Result<Job, String> {
        let s = |e: &LineEdit| e.text().trim().to_owned();
        let timeout_secs = match s(&self.timeout) {
            t if t.is_empty() => None,
            t => Some(
                t.parse::<f64>()
                    .ok()
                    .filter(|m| m.is_finite() && *m >= 0.0)
                    .map(|m| (m * 60.0).round() as u32)
                    .ok_or("the timeout is minutes, like 30")?,
            ),
        };
        let env_of = |text: String| JobEnv::parse(&text);
        let run = if self.agent_job {
            let env = s(&self.env);
            if env.is_empty() {
                return Err(
                    "an agent job names the account it runs as: an env file (chmod 600) or inherit"
                        .into(),
                );
            }
            let prompt = match &self.prompt_was {
                Some((shown, was)) if shown == self.prompt.text() => was.clone(),
                _ => self.prompt.text().to_owned(),
            };
            let opt = |t: String| (!t.is_empty()).then_some(t);
            JobRun::Agent {
                agent: AGENTS[self.agent].into(),
                model: s(&self.model),
                fallback_model: opt(s(&self.fallback)),
                prompt,
                env: env_of(env),
                permission: opt(s(&self.permission)),
                allowed_tools: s(&self.tools)
                    .split(',')
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned)
                    .collect(),
                mcp_config: if AGENTS[self.agent] == "claude" {
                    opt(s(&self.mcp)).map(PathBuf::from)
                } else {
                    None
                },
            }
        } else {
            let env = s(&self.env);
            JobRun::Command {
                argv: split_argv(self.command.text()),
                env: if env.is_empty() {
                    JobEnv::Inherit
                } else {
                    env_of(env)
                },
            }
        };
        Ok(Job {
            name: self.name.text().to_owned(),
            cron: s(&self.cron),
            folder: PathBuf::from(s(&self.folder)),
            profile: self.editing.as_ref().and_then(|j| j.profile),
            push: PUSHES[self.push],
            timeout_secs,
            paused: self.editing.as_ref().is_some_and(|j| j.paused),
            quiet: self.quiet,
            reports: REPORTS[self.reports],
            run,
        })
    }

    fn draw(&self, frame: &mut ratatui::Frame, over: Rect, t: &Theme) {
        crate::dim(frame, over, t);
        let fields = self.fields();
        let width = over.width.saturating_sub(4).min(78);
        // The fields, a blank row, and two for the note. A refusal gets more: it
        // can name a path twice and then the fix (backlog #517).
        let below = if self.error.is_some() { 5 } else { 2 };
        let height = (fields.len() as u16 + 3 + below).min(over.height);
        let rect = Rect::new(
            over.x + (over.width.saturating_sub(width)) / 2,
            over.y + over.height.saturating_sub(height) / 2,
            width,
            height,
        );
        frame.render_widget(Clear, rect);
        let title = match (&self.editing, self.answering) {
            (Some(j), Some(_)) if self.renamable => format!(" Approve new job {} ", j.name),
            (Some(j), Some(_)) => format!(" Approve the change to {} ", j.name),
            (Some(j), None) => format!(" Edit {} ", j.name),
            (None, _) => " New job ".into(),
        };
        let save = if self.answering.is_some() {
            "approve "
        } else {
            "save "
        };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(style::Style::new().fg(t.accent))
            .title(title.fg(t.fg).bold())
            .title_bottom(Line::from(vec![
                " ↩ ".fg(t.accent).bold(),
                save.fg(t.muted),
                " tab ".fg(t.accent).bold(),
                "next ".fg(t.muted),
                " esc ".fg(t.accent).bold(),
                "cancel ".fg(t.muted),
            ]))
            .style(style::Style::new().bg(t.panel).fg(t.fg));
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        let room = inner.width.saturating_sub(15) as usize;
        let lines: Vec<Line> = fields
            .iter()
            .map(|&field| {
                let here = field == self.field;
                let name = match field {
                    Field::Name => "name",
                    Field::Cron => "when",
                    Field::Folder => "folder",
                    Field::Kind => "runs",
                    Field::Agent => "agent",
                    Field::Model => "model",
                    Field::Fallback => "fallback",
                    Field::Prompt => "prompt",
                    Field::Env if self.agent_job => "runs as",
                    Field::Env => "env file",
                    Field::Permission => "permission",
                    Field::Tools => "tools",
                    Field::Mcp => "mcp config",
                    Field::Command => "command",
                    Field::Timeout => "timeout",
                    Field::Push => "push",
                    Field::Quiet => "when ok",
                    Field::Reports => "reports",
                };
                let mark = if here { "›" } else { " " };
                let label = format!(" {mark} {name:<11}");
                let mut spans = vec![if here {
                    label.fg(t.accent).bold()
                } else {
                    label.fg(t.muted)
                }];
                let pick = |opts: &[&str], on: usize| -> Vec<Span<'static>> {
                    opts.iter()
                        .enumerate()
                        .map(|(i, o)| {
                            if i == on {
                                format!("● {o}  ").fg(t.fg).bold()
                            } else {
                                format!("○ {o}  ").fg(t.muted)
                            }
                        })
                        .collect()
                };
                match field {
                    Field::Kind => spans.extend(pick(
                        &["An agent", "A command"],
                        usize::from(!self.agent_job),
                    )),
                    Field::Agent => spans.extend(pick(&["Claude", "Codex", "Pi"], self.agent)),
                    Field::Push => {
                        spans.extend(pick(&["On failure", "Always", "Never"], self.push))
                    }
                    Field::Quiet => spans.extend(pick(
                        &["Always report", "Quiet if it says nothing"],
                        usize::from(self.quiet),
                    )),
                    Field::Reports => {
                        spans.extend(pick(&["By folder", "In Chat", "On Home"], self.reports))
                    }
                    _ => {
                        let edit = match field {
                            Field::Name => &self.name,
                            Field::Cron => &self.cron,
                            Field::Folder => &self.folder,
                            Field::Model => &self.model,
                            Field::Fallback => &self.fallback,
                            Field::Prompt => &self.prompt,
                            Field::Env => &self.env,
                            Field::Permission => &self.permission,
                            Field::Tools => &self.tools,
                            Field::Mcp => &self.mcp,
                            Field::Command => &self.command,
                            _ => &self.timeout,
                        };
                        let said = in_words(field, edit.text());
                        if let Some(said) = said.filter(|_| !here || self.picking()) {
                            let said = fit(&said, room);
                            let left = room.saturating_sub(
                                unicode_width::UnicodeWidthStr::width(said.as_str()) + 2,
                            );
                            spans.push(if here {
                                said.fg(t.fg).bold()
                            } else {
                                said.fg(t.fg)
                            });
                            if left > 8 {
                                spans.push(format!("  {}", fit(edit.text(), left)).fg(t.muted));
                            }
                        } else if here {
                            spans.extend(edit.spans(room, t));
                        } else if edit.text().is_empty() {
                            spans.push(placeholder(field, self.agent_job).fg(t.muted));
                        } else {
                            spans.push(fit(edit.text(), room).fg(t.fg));
                        }
                    }
                }
                Line::from(spans)
            })
            .collect();
        let rows = lines.len() as u16;
        frame.render_widget(Paragraph::new(lines), inner);
        // Below them, wrapped: a refusal says what to fix, all of it.
        let below = Rect::new(
            inner.x + 3,
            inner.y + rows + 1,
            inner.width.saturating_sub(4),
            inner.height.saturating_sub(rows + 1),
        )
        .intersection(inner);
        let said = match &self.error {
            Some(e) => e.clone().fg(t.blocked),
            None => match in_words(self.field, self.cron.text()) {
                // A cron line as you type it, in words once it says a time.
                Some(words) if self.field == Field::Cron && !self.picking() => words.fg(t.muted),
                _ => note(self.field, self.agent_job).fg(t.muted),
            },
        };
        frame.render_widget(
            Paragraph::new(Line::from(said)).wrap(ratatui::widgets::Wrap { trim: true }),
            below,
        );
    }
}

/// What a time or a folder says to a person: "Weekdays at 07:00", a folder's name.
fn in_words(field: Field, text: &str) -> Option<String> {
    match field {
        Field::Cron => cron_words(text),
        Field::Folder => std::path::Path::new(text)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned()),
        _ => None,
    }
}

fn placeholder(field: Field, agent_job: bool) -> &'static str {
    match field {
        Field::Cron => "a time",
        Field::Folder => "a repository, or any folder",
        Field::Model => "haiku",
        Field::Fallback => "none",
        Field::Prompt => "what to ask, or @file.md",
        Field::Env if agent_job => "an env file, or inherit (required)",
        Field::Env => "inherit",
        Field::Timeout => "30",
        _ => "",
    }
}

/// Where a job's reports go, as its page says it.
fn reports_word(p: Place) -> &'static str {
    match p {
        Place::Personal => "in chat",
        Place::Project => "on Home",
    }
}

/// A line on what the field being typed does.
fn note(field: Field, agent_job: bool) -> &'static str {
    match field {
        Field::Name => "unique among the jobs; its reports carry it",
        Field::Cron => "←/→ common times, or type a cron line (min hour day month weekday, local)",
        Field::Folder => "←/→ your repositories, or type an absolute path",
        Field::Kind | Field::Agent | Field::Push => "space or ←/→ to change",
        Field::Quiet => "quiet: a run that exits 0 with no output files no report",
        Field::Reports => "by folder: a project repo reports to Home, else to Chat",
        Field::Model => "pinned for every run",
        Field::Fallback => "runs once more on this model if the model's server can't be reached",
        Field::Prompt => "@file reads it from the folder at each run",
        Field::Env if agent_job => "KEY=VALUE file only you can read (chmod 600), or inherit",
        Field::Env => "an env file (chmod 600); empty inherits the daemon's",
        Field::Permission => "claude's --permission-mode, or codex's --sandbox",
        Field::Tools => "comma-separated; none: the agent's read-only defaults",
        Field::Mcp => "claude's --mcp-config",
        Field::Command => "a program and its arguments, quoted as in a shell",
        Field::Timeout => "minutes before a run is killed; empty is 30",
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn view(name: &str, last: Option<JobRunRecord>) -> JobView {
        JobView {
            job: Job {
                name: name.into(),
                cron: "0 7 * * *".into(),
                folder: "/tmp".into(),
                profile: None,
                push: PushPolicy::OnFailure,
                timeout_secs: None,
                paused: false,
                quiet: false,
                reports: None,
                run: JobRun::Command {
                    argv: vec!["true".into()],
                    env: JobEnv::Inherit,
                },
            },
            next_ms: Some(0),
            held: None,
            last,
        }
    }

    fn run(id: u64, ok: Option<bool>, report: Option<u64>) -> JobRunRecord {
        JobRunRecord {
            id,
            job: "mail".into(),
            trigger: Trigger::Schedule,
            started_ms: 1_000_000,
            ended_ms: ok.map(|_| 1_185_000),
            session: Some((4, 9)),
            exit: None,
            ok,
            why: (ok == Some(false)).then(|| "exited 1".into()),
            report,
            quiet: false,
            usage: None,
        }
    }

    #[test]
    fn the_list_opens_a_job_and_its_keys_act_on_it() {
        let jobs = [view("mail", Some(run(2, Some(false), Some(7))))];
        let mut page = Page::list();
        let gone = |_: &JobRunRecord| None;
        assert_eq!(page.keys(b"\r", &jobs, gone), [Do::Runs("mail".into())]);
        page.runs_read(
            "mail",
            vec![run(2, Some(false), Some(7)), run(1, Some(true), None)],
        );
        assert_eq!(page.keys(b"\r", &jobs, gone), [Do::Report(7)]);
        assert_eq!(
            page.keys(b"j\r", &jobs, |_| Some(4)),
            [Do::Attach(4)],
            "a run with no report leads to its session"
        );
        let mail = || "mail".to_owned();
        assert_eq!(
            page.keys(b"rRp", &jobs, gone),
            [
                Do::Run {
                    name: mail(),
                    retry: false
                },
                Do::Run {
                    name: mail(),
                    retry: true
                },
                Do::Pause {
                    name: mail(),
                    paused: true
                },
            ]
        );
        // x arms, a second x removes; anything between disarms.
        assert!(matches!(page.keys(b"x", &jobs, gone)[..], [Do::Say(_)]));
        assert!(page.keys(b"j", &jobs, gone).is_empty());
        assert!(matches!(page.keys(b"x", &jobs, gone)[..], [Do::Say(_)]));
        assert_eq!(page.keys(b"x", &jobs, gone), [Do::Remove(mail())]);
        // Esc goes back to the list, then closes.
        assert!(page.keys(b"\x1b", &jobs, gone).is_empty());
        assert_eq!(page.open_job(), None);
        assert_eq!(page.keys(b"q", &jobs, gone), [Do::Close]);
    }

    #[test]
    fn retry_is_only_for_a_failed_run_and_a_moved_run_reads_again() {
        let ok = [view("mail", Some(run(2, Some(true), None)))];
        let mut page = Page::list();
        page.keys(b"\r", &ok, |_| None);
        assert!(matches!(page.keys(b"R", &ok, |_| None)[..], [Do::Say(_)]));
        assert_eq!(page.jobs_moved(&ok), None);
        let moved = [view("mail", Some(run(3, None, None)))];
        assert_eq!(page.jobs_moved(&moved), Some(Do::Runs("mail".into())));
        assert_eq!(page.jobs_moved(&moved), None);
    }

    #[test]
    fn the_dialog_builds_the_job_and_leaves_its_checks_to_the_daemon() {
        let mut page = Page::list();
        let none: [JobView; 0] = [];
        page.keys(b"n", &none, |_| None);
        assert!(page.typing());
        // name, when, folder; runs stays an agent; the agent stays claude; no fallback.
        let out = page.keys(b"mail\tnot a cron\trel\t\t\thaiku\t\thi\r", &none, |_| None);
        assert!(out.is_empty(), "no account named: it says so instead");
        assert!(
            page.form
                .as_ref()
                .unwrap()
                .error
                .as_deref()
                .unwrap()
                .contains("account")
        );
        let out = page.keys(b"\x1b[Binherit\r", &none, |_| None);
        let [
            Do::Put {
                job,
                replace: false,
            },
        ] = &out[..]
        else {
            panic!("{out:?}")
        };
        assert_eq!(job.name, "mail");
        assert_eq!(job.cron, "not a cron");
        assert!(
            matches!(&job.run, JobRun::Agent { agent, model, fallback_model: None, prompt, env: JobEnv::Inherit, .. }
            if agent == "claude" && model == "haiku" && prompt == "hi")
        );
        page.refused("cron line \"not a cron\"".into());
        assert!(page.typing());
        assert_eq!(page.saved("mail", &none), Some(Do::Runs("mail".into())));
        assert!(!page.typing());
        assert_eq!(page.open_job(), Some("mail"));
    }

    /// Common times in words and the known repositories, or what you type (#724).
    #[test]
    fn the_dialog_offers_common_times_and_known_repositories() {
        let none: [JobView; 0] = [];
        let mut page = Page::list();
        page.repos_now(vec!["/r/api".into(), "/r/web".into()]);
        page.keys(b"n\t\x1b[C\x1b[C\x1b[C\x1b[C", &none, |_| None);
        let shown = |page: &Page| {
            let mut term =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 30)).unwrap();
            let f = page.form.as_ref().unwrap();
            term.draw(|frame| f.draw(frame, frame.area(), &crate::theme::VALKYRIE))
                .unwrap();
            term.backend().to_string()
        };
        let text = |page: &Page| {
            let f = page.form.as_ref().unwrap();
            (f.cron.text().to_owned(), f.folder.text().to_owned())
        };
        let all = shown(&page);
        assert!(all.contains("Weekdays at 07:00  0 7 * * 1-5"), "{all}");
        // Typing over a pick starts over; what it says so far, in words below.
        page.keys(b"0 9 * * 1", &none, |_| None);
        assert!(shown(&page).contains("Mondays at 09:00"));
        // A line that reads as an offer on the way is still what you're typing.
        page.keys(b"-5\x1b[D", &none, |_| None);
        assert_eq!(text(&page).0, "0 9 * * 1-5");
        page.keys(b"\t\x1b[D", &none, |_| None);
        assert_eq!(text(&page).1, "/r/web");
        assert!(shown(&page).contains("web  /r/web"));
        page.keys(b"/tmp/x", &none, |_| None);
        assert_eq!(text(&page).1, "/tmp/x");
    }

    #[test]
    fn editing_keeps_a_prompt_of_several_lines_and_what_the_dialog_does_not_show() {
        let mut job = view("mail", None).job;
        job.profile = Some(valkyrie_proto::ContextProfile::Lean);
        job.paused = true;
        job.run = JobRun::Agent {
            agent: "pi".into(),
            model: "qwen".into(),
            fallback_model: Some("claude-haiku-5-5".into()),
            prompt: "one\ntwo".into(),
            env: JobEnv::File("/h/.env".into()),
            permission: None,
            allowed_tools: vec!["read".into()],
            mcp_config: None,
        };
        let f = Form::edit(&job);
        assert_eq!(f.job().unwrap(), job);
    }

    /// The fallback shows beside the model and the dialog sets it (#491); an
    /// empty field clears it, and a fallback equal to the model is the
    /// daemon's to refuse, as `valk jobs add`'s is.
    #[test]
    fn the_fallback_model_shows_and_the_dialog_sets_and_clears_it() {
        let mut job = view("mail", None).job;
        job.run = JobRun::Agent {
            agent: "pi".into(),
            model: "lan/qwen".into(),
            fallback_model: Some("anthropic/haiku".into()),
            prompt: "hi".into(),
            env: JobEnv::Inherit,
            permission: None,
            allowed_tools: vec![],
            mcp_config: None,
        };
        assert_eq!(agent_model(&job), "pi lan/qwen (fallback anthropic/haiku)");
        let mut f = Form::edit(&job);
        assert_eq!(f.fallback.text(), "anthropic/haiku");
        f.field = Field::Fallback;
        f.fallback = LineEdit::default();
        let cleared = f.job().unwrap();
        assert!(matches!(
            &cleared.run,
            JobRun::Agent {
                fallback_model: None,
                ..
            }
        ));
        f.keys(b"lan/qwen");
        let same = f.job().unwrap();
        assert!(
            matches!(&same.run, JobRun::Agent { fallback_model: Some(m), .. } if m == "lan/qwen"),
            "the dialog sends it; the daemon refuses it"
        );
        // A command job has no fallback field.
        f.agent_job = false;
        assert!(!f.fields().contains(&Field::Fallback));
    }

    /// The fix ends the daemon's refusal, so all of it shows (backlog #517).
    #[test]
    fn a_refusal_that_names_a_long_path_twice_shows_whole() {
        let mut page = Page::list();
        page.keys(b"n", &[], |_| None);
        let path = "/home/someone/.hermes/scripts/check_urgent.py";
        page.refused(format!(
            "{path} isn't executable: chmod +x it, or run it as python3 {path}"
        ));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|f| {
                page.form
                    .as_ref()
                    .unwrap()
                    .draw(f, f.area(), &crate::theme::VALKYRIE)
            })
            .unwrap();
        let shown = terminal.backend().to_string();
        assert_eq!(shown.matches("check_urgent.py").count(), 2, "{shown}");
    }

    /// A row in words (#689): the folder by the name, then when it runs, when
    /// it's next and how the last run went; the cron line only where words won't do.
    #[test]
    fn a_row_says_when_it_runs_and_how_the_last_run_went() {
        let mut odd = view("odd", Some(run(1, Some(true), None)));
        odd.job.cron = "*/7 * * * *".into();
        let mut off = view("off", None);
        off.job.paused = true;
        let mut asked = view("asked", Some(run(1, Some(false), None)));
        asked.last.as_mut().unwrap().why = Some("asked a question".into());
        let mut lost = view("lost", Some(run(1, Some(false), None)));
        lost.last.as_mut().unwrap().why = Some("lost: its session is gone".into());
        let mut held = view("held", Some(run(1, Some(true), None)));
        held.held = Some(valkyrie_proto::QuotaHeld {
            why: "the week's quota is at 100%".into(),
            resets_at: None,
        });
        assert_eq!(next_line(&held), "held: the week's quota is at 100%");
        held.held.as_mut().unwrap().resets_at = Some(1_798_400_000);
        assert!(next_line(&held).starts_with("held until "));
        let mut jobs = [
            view("bad", Some(run(1, Some(false), None))),
            held,
            view("going", Some(run(1, None, None))),
            view("new", None),
            odd,
            off,
            asked,
            lost,
        ];
        for v in &mut jobs {
            v.next_ms = Some(10 * 3_600_000);
        }
        let shown = draw(&Page::list(), &jobs);
        for want in [
            "bad  tmp",
            "Every day at 07:00 · next in 10 h · last run failed: exited 1",
            "Every day at 07:00 · next in 10 h · running now",
            "Every day at 07:00 · next in 10 h · hasn't run yet",
            "*/7 * * * * · next in 10 h · last run ok",
            "Every day at 07:00 · paused ",
            "Every day at 07:00 · held until ",
            ": the week's quota is at 100%",
            "last run asked a question",
            "last run lost: its session is gone",
        ] {
            assert!(shown.contains(want), "{want}: {shown}");
        }
        assert!(
            !shown.contains("true"),
            "the command is on its page: {shown}"
        );
        let mut page = Page::list();
        page.keys(b"\r", &jobs, |_| None);
        let shown = draw(&page, &jobs);
        for want in [
            "Every day at 07:00 · next ",
            "cron line 0 7 * * *",
            "command   true",
        ] {
            assert!(shown.contains(want), "{want}: {shown}");
        }
    }

    fn draw(page: &Page, jobs: &[JobView]) -> String {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 24)).unwrap();
        terminal
            .draw(|f| page.draw(f, Some(jobs), &[], |_| false, 0, &crate::theme::VALKYRIE))
            .unwrap();
        terminal.backend().to_string()
    }

    fn host(entry: &str, link: Link, jobs: Option<Vec<JobView>>) -> far::Host {
        far::Host {
            entry: entry.into(),
            link,
            jobs,
            ..Default::default()
        }
    }

    /// Every host (#532): home's jobs say `home`, each linked host's follow
    /// with its name, and one with nothing to list is a row saying why, which ↩
    /// opens over --remote.
    #[test]
    fn every_hosts_jobs_are_one_list() {
        let jobs = [view("mail", None)];
        let mut page = Page::list();
        page.hosts_now(&[
            host(
                "huginn:7900",
                Link::Linked,
                Some(vec![view("mail", None), view("backup", None)]),
            ),
            host("laptop", Link::Away("no answer".into()), None),
            host("nas", Link::NotLinked, None),
            host("idle", Link::Linked, Some(Vec::new())),
        ]);
        let shown = draw(&page, &jobs);
        for want in [
            "Jobs · 3",
            "home · Every day at 07:00",
            "huginn · Every day at 07:00",
            "laptop  unreachable: no answer",
            "nas  not linked: turn on its pushes",
            "idle  no jobs",
        ] {
            assert!(shown.contains(want), "{want}: {shown}");
        }
        assert_eq!(
            page.keys(b"jjj\r", &jobs, |_| None),
            [Do::OpenHost("laptop".into())]
        );
    }

    /// Another host's job of the same name as home's opens as that host's: its
    /// last run and no history asked of home, and no key there reaches home's
    /// job. ↩ opens the host.
    #[test]
    fn another_hosts_job_opens_to_read_and_changes_nothing_here() {
        let jobs = [view("mail", None)];
        let theirs = view("mail", Some(run(7, Some(false), Some(3))));
        let mut page = Page::list();
        page.hosts_now(&[host("huginn:7900", Link::Linked, Some(vec![theirs]))]);
        let none = |_: &JobRunRecord| None;
        assert_eq!(page.keys(b"j\r", &jobs, none), [], "home isn't asked");
        page.runs_read("mail", vec![run(1, Some(true), None)]);
        assert!(page.jobs_moved(&jobs).is_none());
        let shown = draw(&page, &jobs);
        for want in [
            "mail · huginn",
            "Last run",
            "exited 1",
            "open huginn",
            "read-only",
        ] {
            assert!(shown.contains(want), "{want}: {shown}");
        }
        assert!(!shown.contains("run now"), "{shown}");
        for key in [b"r", b"R", b"p", b"e", b"x", b"x"] {
            let did = page.keys(key, &jobs, none);
            assert!(
                matches!(&did[..], [Do::Say(s)] if s.contains("huginn")),
                "{did:?}"
            );
        }
        assert!(!page.typing());
        assert_eq!(
            page.keys(b"\r", &jobs, none),
            [Do::OpenHost("huginn".into())]
        );
        // Its host goes away: back on the list, on that host's row.
        page.hosts_now(&[host("huginn:7900", Link::Away("asleep".into()), None)]);
        assert!(draw(&page, &jobs).contains("huginn  unreachable: asleep"));
        page.keys(b"k", &jobs, none);
        assert!(page.at_list());
        assert_eq!(
            page.keys(b"\r", &jobs, none),
            [Do::OpenHost("huginn".into())]
        );
    }

    /// The cursor stays on its row while a host above it lists its jobs.
    #[test]
    fn the_cursor_keeps_its_row_as_hosts_answer() {
        let jobs = [view("mail", None)];
        let mut page = Page::list();
        let asking = |e: &str| host(e, Link::Asking, None);
        page.hosts_now(&[asking("box"), asking("lap")]);
        page.keys(b"jj", &jobs, |_| None);
        page.hosts_now(&[
            host(
                "box",
                Link::Linked,
                Some(vec![view("a", None), view("b", None)]),
            ),
            asking("lap"),
        ]);
        assert_eq!(
            page.keys(b"\r", &jobs, |_| None),
            [Do::OpenHost("lap".into())]
        );
        // Its own jobs take its row's place: the first of them.
        page.hosts_now(&[
            asking("box"),
            host("lap", Link::Linked, Some(vec![view("c", None)])),
        ]);
        page.keys(b"\r", &jobs, |_| None);
        assert_eq!(page.open_job(), Some("c"));
    }

    /// No other hosts: the list reads as it did, no `home` on a row.
    #[test]
    fn without_other_hosts_a_row_names_no_host() {
        let jobs = [view("mail", None)];
        let page = Page::list();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        terminal
            .draw(|f| page.draw(f, Some(&jobs), &[], |_| false, 0, &crate::theme::VALKYRIE))
            .unwrap();
        let shown = terminal.backend().to_string();
        assert!(
            !shown.contains("home ·") && !shown.contains("Other hosts"),
            "{shown}"
        );
    }

    /// A quiet job (#514): the dialog's last field toggles it, and a quiet
    /// run reads "ok · quiet".
    #[test]
    fn the_dialog_toggles_quiet_and_a_quiet_run_says_so() {
        let mut job = view("mail", None).job;
        job.quiet = true;
        let mut f = Form::edit(&job);
        assert_eq!(f.job().unwrap(), job, "editing keeps it");
        assert!(f.fields().contains(&Field::Quiet));
        f.field = Field::Quiet;
        f.keys(b" ");
        assert!(!f.job().unwrap().quiet);
        f.keys(b"l");
        assert!(f.job().unwrap().quiet);
        let quiet = JobRunRecord {
            ok: Some(true),
            quiet: true,
            ..run(1, Some(true), None)
        };
        assert_eq!(outcome(&quiet), "ok · quiet");
        assert_eq!(outcome(&run(1, Some(true), None)), "ok");
        // The dialog shows it.
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 30)).unwrap();
        terminal
            .draw(|frame| f.draw(frame, frame.area(), &crate::theme::VALKYRIE))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let all: String = (0..30)
            .map(|y| (0..90).map(|x| buffer[(x, y)].symbol()).collect::<String>() + "\n")
            .collect();
        assert!(
            all.contains("when ok") && all.contains("● Quiet if it says nothing"),
            "{all}"
        );
    }

    /// A job's reports override (#526): the dialog's last field turns it by
    /// folder → chat → inbox, editing keeps it, and the page says so.
    #[test]
    fn the_dialog_sets_where_a_jobs_reports_go() {
        let mut job = view("mail", None).job;
        job.reports = Some(Place::Personal);
        let mut f = Form::edit(&job);
        assert_eq!(f.job().unwrap(), job, "editing keeps it");
        assert_eq!(f.fields().last(), Some(&Field::Reports));
        f.field = Field::Reports;
        f.keys(b" ");
        assert_eq!(f.job().unwrap().reports, Some(Place::Project));
        f.keys(b" ");
        assert_eq!(f.job().unwrap().reports, None, "by folder clears it");
        f.keys(b"h");
        assert_eq!(f.job().unwrap().reports, Some(Place::Project));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 30)).unwrap();
        terminal
            .draw(|frame| f.draw(frame, frame.area(), &crate::theme::VALKYRIE))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let all: String = (0..30)
            .map(|y| (0..90).map(|x| buffer[(x, y)].symbol()).collect::<String>() + "\n")
            .collect();
        assert!(
            all.contains("reports") && all.contains("● On Home"),
            "{all}"
        );
    }

    #[test]
    fn a_command_line_splits_and_joins_the_same_way_round() {
        assert_eq!(
            split_argv(r#"sh -c 'echo "hi there"' """#),
            ["sh", "-c", r#"echo "hi there""#, ""]
        );
        let argv: Vec<String> = ["backup", "--to", "/mnt/my disk", "it's"]
            .map(String::from)
            .to_vec();
        assert_eq!(split_argv(&join_argv(&argv)), argv);
    }

    #[test]
    fn a_run_reads_its_length_and_tokens() {
        let mut r = run(1, Some(true), None);
        assert_eq!(length(&r, 0), "3m 05s");
        r.usage = Some(valkyrie_proto::RunUsage {
            input_tokens: 200,
            output_tokens: 800,
            cache_read_tokens: 12_000,
            cache_write_tokens: 100,
            cost_usd: Some(0.0412),
        });
        assert_eq!(usage(&r).unwrap(), "12.3k in · 800 out · $0.041");
        assert_eq!(outcome(&run(1, Some(false), None)), "exited 1");
    }
}
