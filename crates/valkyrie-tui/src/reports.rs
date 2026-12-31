//! Reports (backlog #450): what unattended runs left. The Inbox lists the
//! unread ones in a group of their own beside Needs you, never in it. ↩ on one
//! opens it here. `u` on the home screen opens the whole list, which is
//! History's Reports: read ones included, newest first. Opening a report marks
//! it read. A scheduled job's report opens its job (`o`) and runs it again
//! (`r`, backlog #528), while the job is there.
//! `c` replies: a new chat that opens with the report quoted (#526).

use crate::keysheet::Keys;
use crate::theme::Theme;
use crate::{age, fit, jobs, next_key};
use ratatui::style::{self, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use valkyrie_proto::{JobRunRecord, JobView, RunReport, SessionId};

/// What a key on the page asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Do {
    Close,
    /// Mark the report read: it was opened.
    Read(u64),
    /// Attach to the run's session, while it's there.
    Attach(SessionId),
    /// Start a chat seeded with this report (backlog #526).
    Reply(u64),
    /// Open the report's job on the Jobs page.
    OpenJob(String),
    /// Run the report's job now, as the job page's `r` does.
    RunJob(String),
    Say(String),
}

/// A failed run's preview: how it went, where, and the top of what it said.
pub(crate) fn failed_lines(r: &RunReport, t: &Theme) -> Vec<Line<'static>> {
    let mut lines = vec![
        Line::from(outcome(r).fg(t.blocked).bold()),
        Line::from(crate::short_path(&r.cwd).fg(t.muted)),
        Line::default(),
    ];
    lines.extend(
        r.message
            .lines()
            .take(20)
            .map(|l| Line::from(l.to_owned().fg(t.fg))),
    );
    lines
}

/// The open page: the list's cursor, and the report being read, if any.
#[derive(Debug, Default)]
pub(crate) struct Page {
    cursor: usize,
    /// The report open for reading, by id.
    reading: Option<u64>,
    /// Opened straight on a report from the Inbox: Esc goes back there, not
    /// to the list.
    from_inbox: bool,
    scroll: usize,
    /// The report whose run was looked for, and the run if it was found.
    run: Option<(u64, Option<JobRunRecord>)>,
}

/// A report's outcome, in a word or a few: "done", "asked a question".
pub(crate) fn outcome(r: &RunReport) -> String {
    match (&r.why, r.ok) {
        (_, true) => "done".into(),
        (Some(why), false) => why.clone(),
        (None, false) => "failed".into(),
    }
}

/// The outcome over an open report: "Done", "Failed: exited 1". A run that
/// stopped on a question didn't fail.
fn heading(r: &RunReport) -> String {
    match &r.why {
        _ if r.ok => "Done".into(),
        Some(why) if why == "asked a question" => "Asked a question".into(),
        Some(why) if why == "stopped for a permission" => "Stopped for a permission".into(),
        Some(why) if why == "waits for input" => "Waits for input".into(),
        Some(why) => format!("Failed: {why}"),
        None => "Failed".into(),
    }
}

/// What's known of the run a report is of, by name. Its trigger and tokens are
/// in the job's history, so they need `run`; what isn't known is left out.
fn facts(r: &RunReport, run: Option<&JobRunRecord>) -> Vec<(&'static str, String)> {
    let took = match run {
        Some(run) => jobs::length(run, r.at_ms),
        None if r.started > 0 => jobs::span((r.at_ms / 1000).saturating_sub(r.started)),
        None => String::new(),
    };
    let agent = if r.agent == "generic" { "" } else { &r.agent };
    [
        ("finished", jobs::when(r.at_ms)),
        ("took", took),
        (
            "started by",
            run.map(|r| jobs::started_by(r.trigger).to_owned())
                .unwrap_or_default(),
        ),
        ("tokens", run.and_then(jobs::usage).unwrap_or_default()),
        ("agent", agent.to_owned()),
        ("folder", crate::short_path(&r.cwd)),
    ]
    .into_iter()
    .filter(|(_, v)| !v.is_empty())
    .collect()
}

/// Facts side by side, as many to a line as fit.
fn fact_lines(facts: Vec<(&'static str, String)>, width: usize, t: &Theme) -> Vec<Line<'static>> {
    let mut lines: Vec<Line> = Vec::new();
    for (name, value) in facts {
        let value = fit(&value, width.saturating_sub(name.len() + 2));
        let fact = [format!("{name} ").fg(t.muted), value.fg(t.fg)];
        let wide: usize = fact.iter().map(Span::width).sum();
        match lines.last_mut() {
            Some(l) if l.width() + 3 + wide <= width => {
                l.push_span(" · ".fg(t.muted));
                l.spans.extend(fact);
            }
            _ => {
                lines.push(Line::from(vec![Span::from(" ")]));
                lines.last_mut().unwrap().spans.extend(fact);
            }
        }
    }
    lines
}

/// A command's output as printed, its spacing kept: a line too wide goes on
/// under itself.
fn output_lines(text: &str, width: usize, t: &Theme) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut row = String::new();
        for c in line.chars() {
            if Span::raw(format!("{row}{c}")).width() > width {
                out.push(std::mem::take(&mut row));
            }
            row.push(c);
        }
        out.push(row);
    }
    out.into_iter()
        .map(|l| Line::from(format!(" {l}").fg(t.fg)))
        .collect()
}

/// The job a report is a run of, if it's among `jobs` (backlog #528): its
/// `job_name`, which the daemon that ran it sets; or, on a report filed before
/// that, its label, or the label less a fallback run's " (fallback …)". None
/// for a run started by hand, a job that's gone, or jobs not read yet.
pub(crate) fn report_job(r: &RunReport, jobs: Option<&[JobView]>) -> Option<String> {
    let jobs = jobs?;
    let has = |name: &str| jobs.iter().any(|v| v.job.name == name);
    let name = match &r.job_name {
        Some(name) => name.as_str(),
        None if has(&r.job) => &r.job,
        None => r
            .job
            .strip_suffix(')')
            .and_then(|j| j.rsplit_once(" (fallback "))
            .map(|(base, _)| base)?,
    };
    has(name).then(|| name.to_owned())
}

impl Page {
    /// The list, from History.
    pub(crate) fn list() -> Self {
        Self::default()
    }

    /// One report, from the Inbox.
    pub(crate) fn reading(id: u64) -> Self {
        Self {
            reading: Some(id),
            from_inbox: true,
            ..Self::default()
        }
    }

    /// The report being read, if its run hasn't been looked for yet.
    pub(crate) fn wants_run(&self) -> Option<u64> {
        self.reading
            .filter(|id| self.run.as_ref().is_none_or(|(of, _)| of != id))
    }

    /// The run report `id` is of, as far as it was found.
    pub(crate) fn run_read(&mut self, id: u64, run: Option<JobRunRecord>) {
        self.run = Some((id, run));
    }

    #[cfg(test)]
    pub(crate) fn read_id(&self) -> Option<u64> {
        self.reading
    }

    /// Keys while the page is open. On the list: j/k pick, ↩ reads it, Esc or
    /// `q` closes. Reading: j/k scroll, `s` opens the run's session while it's
    /// there, `o` opens its job and `r` runs it again while that's there, Esc
    /// or `q` goes back. `session` says whether report `id`'s run is still a
    /// live session, `job` which job it's a run of.
    pub(crate) fn keys(
        &mut self,
        mut bytes: &[u8],
        reports: &[RunReport],
        session: impl Fn(&RunReport) -> Option<SessionId>,
        job: impl Fn(&RunReport) -> Option<String>,
    ) -> Vec<Do> {
        let mut out = Vec::new();
        while !bytes.is_empty() {
            let key = next_key(bytes);
            let whole = key.len() == bytes.len();
            bytes = &bytes[key.len()..];
            let back = matches!(key, b"q" | [0x03]) || (key == b"\x1b" && whole);
            if let Some(id) = self.reading {
                let r = reports.iter().find(|r| r.id == id);
                match key {
                    b"k" | b"\x1b[A" | b"\x1bOA" => self.scroll = self.scroll.saturating_sub(1),
                    b"j" | b"\x1b[B" | b"\x1bOB" => self.scroll += 1,
                    b"\x1b[5~" => self.scroll = self.scroll.saturating_sub(10),
                    b"\x1b[6~" => self.scroll += 10,
                    b"s" => match r.and_then(&session) {
                        Some(s) => out.push(Do::Attach(s)),
                        None => out.push(Do::Say("its session is gone".into())),
                    },
                    b"c" if r.is_some() => out.push(Do::Reply(id)),
                    b"o" | b"r" => match (r.and_then(&job), r) {
                        (Some(name), _) if key == b"o" => out.push(Do::OpenJob(name)),
                        (Some(name), _) => out.push(Do::RunJob(name)),
                        (None, Some(r)) => {
                            out.push(Do::Say(format!("{} isn't a scheduled job here", r.job)))
                        }
                        (None, None) => {}
                    },
                    _ if back && self.from_inbox => out.push(Do::Close),
                    _ if back => {
                        self.reading = None;
                        self.scroll = 0;
                    }
                    _ => {}
                }
                continue;
            }
            let n = reports.len();
            self.cursor = self.cursor.min(n.saturating_sub(1));
            match key {
                b"k" | b"\x1b[A" | b"\x1bOA" => self.cursor = self.cursor.saturating_sub(1),
                b"j" | b"\x1b[B" | b"\x1bOB" => {
                    self.cursor = (self.cursor + 1).min(n.saturating_sub(1))
                }
                b"\r" | b"\n" => {
                    if let Some(r) = reports.get(self.cursor) {
                        self.reading = Some(r.id);
                        self.scroll = 0;
                        if !r.read {
                            out.push(Do::Read(r.id));
                        }
                    }
                }
                _ if back => out.push(Do::Close),
                _ => {}
            }
        }
        out
    }

    pub(crate) fn draw(
        &self,
        frame: &mut ratatui::Frame,
        reports: &[RunReport],
        has_session: impl Fn(&RunReport) -> bool,
        has_job: impl Fn(&RunReport) -> bool,
        now_ms: u64,
        t: &Theme,
    ) {
        let area = frame.area();
        let rect = crate::section_rect(area);
        frame.render_widget(Clear, rect);
        let inner = rect.width.saturating_sub(4) as usize;
        let room = crate::section_room(rect, t);

        let reading = self
            .reading
            .and_then(|id| reports.iter().find(|r| r.id == id));
        let (title, lines, keys) = match (self.reading, reading) {
            (Some(_), Some(r)) => {
                let color = if r.ok { t.done } else { t.blocked };
                let run = self.run.as_ref().filter(|(id, _)| *id == r.id);
                let mut lines = vec![
                    Line::default(),
                    Line::from(vec![" ● ".fg(color), heading(r).fg(color).bold()]),
                ];
                lines.extend(fact_lines(
                    facts(r, run.and_then(|(_, run)| run.as_ref())),
                    inner,
                    t,
                ));
                lines.push(Line::default());
                if r.message.is_empty() {
                    lines.push("   The run left no message.".fg(t.muted).into());
                } else if r.is_output() {
                    lines.extend(output_lines(&r.message, inner.saturating_sub(1), t));
                } else {
                    let md = crate::markdown::render(&r.message, inner as u16, t);
                    lines.extend(md.lines.into_iter().map(|l| {
                        let mut spans = vec![" ".into()];
                        spans.extend(l.spans);
                        Line::from(spans)
                    }));
                }
                let skip = self.scroll.min(lines.len().saturating_sub(room));
                let lines: Vec<Line> = lines.into_iter().skip(skip).collect();
                let keys = Keys::page("On this report")
                    .key_if(has_job(r), "r", "run again")
                    .key_if(has_job(r), "o", "open its job")
                    .key_if(has_session(r), "s", "open its session")
                    .key("c", "reply")
                    .group("Reading")
                    .key("j k", "scroll")
                    .key("esc", "back to the reports");
                (format!(" {} ", r.job), lines, keys)
            }
            (Some(_), None) => (
                " Report ".to_owned(),
                vec![
                    Line::default(),
                    "   No such report: read ones are kept for 30 days."
                        .fg(t.muted)
                        .into(),
                ],
                Keys::page("Reports").key("esc", "back to the reports"),
            ),
            (None, _) => {
                let mut lines = vec![
                    Line::default(),
                    Line::from(vec![
                        " Reports ".fg(t.dim()).bold(),
                        format!("· {}", reports.len()).fg(t.muted),
                    ]),
                ];
                if reports.is_empty() {
                    lines.push(
                        "   None yet: a run started with `valk new --unattended JOB` files one when it ends."
                            .fg(t.muted)
                            .into(),
                    );
                }
                let cursor = self.cursor.min(reports.len().saturating_sub(1));
                let mut at_cursor = 0;
                for (i, r) in reports.iter().enumerate() {
                    let here = i == cursor;
                    if here {
                        at_cursor = lines.len();
                    }
                    lines.push(row(r, here, now_ms, inner, t));
                }
                let skip = (at_cursor + 1).saturating_sub(room);
                let lines: Vec<Line> = lines.into_iter().skip(skip).collect();
                (
                    " Reports ".to_owned(),
                    lines,
                    Keys::page("On this report")
                        .key_if(!reports.is_empty(), "↩", "read")
                        .group("On Reports")
                        .moves()
                        .key("esc", "close")
                        .key(",", "settings"),
                )
            }
        };
        let block = crate::section_block(t)
            .title(title.fg(t.fg).bold())
            .title_bottom(crate::keysheet::footer(&keys, rect, t).left_aligned());
        frame.render_widget(Paragraph::new(lines).block(block), rect);
    }
}

/// One report's row: the outcome's dot (color is state), job and outcome, its
/// first line, its age. A read one is dimmer.
pub(crate) fn row(
    r: &RunReport,
    here: bool,
    now_ms: u64,
    width: usize,
    t: &Theme,
) -> Line<'static> {
    let color = if r.ok { t.done } else { t.blocked };
    let mark = if here { "▌".fg(t.accent) } else { " ".into() };
    let name = format!("{} · {}", r.job, outcome(r));
    let when = age(r.at_ms, now_ms);
    let room = width.saturating_sub(name.chars().count() + when.chars().count() + 9);
    let name_color = if r.read { t.secondary() } else { t.fg };
    // Padded, so ages line up at the right edge as the session rows' do.
    let said = fit(&r.headline(), room);
    let pad = room.saturating_sub(said.chars().count());
    let mut line = Line::from(vec![
        mark,
        " ● ".fg(color),
        name.fg(name_color).bold(),
        "  ".into(),
        said.fg(t.secondary()),
        " ".repeat(pad).into(),
        format!("  {when}").fg(t.muted),
    ]);
    if here {
        line = line.style(style::Style::new().bg(t.selection));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(id: u64, ok: bool, read: bool) -> RunReport {
        RunReport {
            id,
            job: "mail".into(),
            job_name: None,
            session: 3,
            started: 0,
            cwd: "/".into(),
            agent: "claude".into(),
            ok,
            why: (!ok).then(|| "asked a question".into()),
            message: "Three new mails.".into(),
            at_ms: 0,
            read,
            push: Default::default(),
            place: Default::default(),
            waiting: false,
        }
    }

    fn no_job(_: &RunReport) -> Option<String> {
        None
    }

    #[test]
    fn the_list_reads_one_and_marks_it_read_once() {
        let list = [report(2, true, false), report(1, false, true)];
        let mut page = Page::list();
        let alive = |_: &RunReport| Some(3);
        assert_eq!(page.keys(b"\r", &list, alive, no_job), [Do::Read(2)]);
        assert_eq!(page.read_id(), Some(2));
        assert_eq!(page.keys(b"s", &list, alive, no_job), [Do::Attach(3)]);
        // Esc goes back to the list, then closes it.
        assert!(page.keys(b"\x1b", &list, alive, no_job).is_empty());
        assert_eq!(page.read_id(), None);
        // A read one opens without marking it again.
        assert!(page.keys(b"j\r", &list, alive, no_job).is_empty());
        assert_eq!(page.read_id(), Some(1));
        assert_eq!(
            page.keys(b"s", &list, |_| None, no_job),
            [Do::Say("its session is gone".into())]
        );
        page.keys(b"q", &list, alive, no_job);
        assert_eq!(page.keys(b"q", &list, alive, no_job), [Do::Close]);
    }

    #[test]
    fn one_opened_from_the_inbox_closes_back_to_it() {
        let list = [report(2, true, false)];
        let mut page = Page::reading(2);
        assert_eq!(page.keys(b"\x1b", &list, |_| None, no_job), [Do::Close]);
        assert_eq!(outcome(&list[0]), "done");
        assert_eq!(outcome(&report(1, false, false)), "asked a question");
    }

    #[test]
    fn a_job_report_opens_its_job_and_runs_it_again() {
        let list = [report(2, true, false)];
        let mut page = Page::reading(2);
        let mail = |_: &RunReport| Some("mail".to_owned());
        assert_eq!(
            page.keys(b"o", &list, |_| None, mail),
            [Do::OpenJob("mail".into())]
        );
        assert_eq!(
            page.keys(b"r", &list, |_| None, mail),
            [Do::RunJob("mail".into())]
        );
        // A run started by hand, or a job that's gone, has none.
        assert_eq!(
            page.keys(b"r", &list, |_| None, no_job),
            [Do::Say("mail isn't a scheduled job here".into())]
        );
        // `c` replies in a new chat, job or not (#526): `r` is Run again's.
        assert!(matches!(
            page.keys(b"c", &list, |_| None, no_job)[..],
            [Do::Reply(_)]
        ));
    }

    #[test]
    fn a_report_finds_its_job_by_name_or_an_older_reports_label() {
        let views = |names: &[&str]| -> Vec<JobView> {
            names
                .iter()
                .map(|n| crate::jobs::tests::view(n, None))
                .collect()
        };
        let named = |label: &str, name: Option<&str>| RunReport {
            job: label.into(),
            job_name: name.map(Into::into),
            ..report(1, true, false)
        };
        let jobs = views(&["mail"]);
        let jobs = Some(jobs.as_slice());
        let found = |r: RunReport| report_job(&r, jobs);
        // The daemon named it: that, while the job is there.
        assert_eq!(
            found(named("mail (fallback haiku)", Some("mail"))).as_deref(),
            Some("mail")
        );
        assert_eq!(found(named("gone", Some("gone"))), None);
        // An older report: its label, or the label less the fallback.
        assert_eq!(found(named("mail", None)).as_deref(), Some("mail"));
        assert_eq!(
            found(named("mail (fallback anthropic/haiku)", None)).as_deref(),
            Some("mail")
        );
        // Started by hand, or jobs not read yet: none.
        assert_eq!(found(named("by-hand", None)), None);
        assert_eq!(report_job(&named("mail", None), None), None);
    }
}
