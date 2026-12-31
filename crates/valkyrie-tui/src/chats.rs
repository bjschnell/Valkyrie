//! Chat (backlog #452): a section of its own (`g c`), as on the web. Chats are
//! sessions started in the chat folder (`~/assistant` unless the settings say
//! otherwise) on the chat agent and model, with the short start. The list has
//! the live ones and the past ones newest first, under their day; one with a
//! reply you haven't opened is bold, an ended one's too. A chat idle past the
//! settings' minutes is ended by the daemon (backlog #498). ↩ attaches (an
//! ended one resumes first, on the account it ran on, or says why it can't),
//! `n` asks the first message and starts one (tab picks its model), `/`
//! searches what was said in chats, `,` edits the chat settings. Chats stay off
//! the Inbox's Sessions; a question from one is in its Needs you. Personal job
//! runs still going (backlog #529) head the list under Job runs, ↩ attaches;
//! their reports (backlog #526) follow under Reports: ↩ reads one, `c` starts
//! a chat seeded with it.

use crate::edit::LineEdit;
use crate::theme::{Theme, state_word};
use crate::{fit, next_key};
use jiff::tz::TimeZone;
use ratatui::layout::Rect;
use ratatui::style::{self, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use std::path::PathBuf;
use valkyrie_proto::{
    AgentState, CHAT_AGENTS, ChatSettings, JobEnv, PastSession, Place, RunReport, SearchHit,
    SessionId, SessionInfo,
};

/// What a key on the page asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Do {
    Close,
    Say(String),
    Attach(SessionId),
    /// Start the past chat with this key again, then attach.
    Resume(String),
    /// Search the chats for this.
    Search(String),
    Start {
        text: String,
        model: Option<String>,
    },
    /// The settings, and the chat host when it changed (backlog #530; empty:
    /// this machine).
    Save(ChatSettings, Option<String>),
    /// Start a chat on this host: its Chat, over `valk --remote` (backlog #530).
    OnHost(String),
    /// Open Move to a project on this live chat (backlog #497).
    OpenMove {
        chat: SessionId,
        name: String,
    },
    /// Read this report (backlog #526).
    OpenReport(u64),
}

/// A chat as the list draws it: live (a session) or past (a history entry).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Row {
    pub title: String,
    /// The last thing said, or what it was about.
    pub line: String,
    /// Last activity, ms since the epoch.
    pub at_ms: u64,
    pub unread: bool,
    /// The live session's id and state.
    pub live: Option<(SessionId, AgentState)>,
    /// The past session's key, to resume it.
    pub past: Option<String>,
    /// The model a live chat runs on, when it picked one.
    pub model: Option<String>,
    /// The daemon ended it after it idled (backlog #498).
    pub idled: bool,
    /// Why it can't be started again, such as another account in the settings.
    pub cannot: Option<String>,
    /// An ended chat's moves out, oldest first (backlog #505): the selected
    /// row lists them all (#511).
    pub moves: Vec<valkyrie_proto::Moved>,
    /// A personal job run's report, not a chat (backlog #526): its id, and
    /// whether the run went ok.
    pub report: Option<(u64, bool)>,
    /// A personal job's live run, not a chat (backlog #529).
    pub run: bool,
    /// When its session started, unix seconds; 0 for a search's hit.
    pub started: u64,
}

/// What a row is, by identity, so the cursor finds it again (backlog #545).
#[derive(Debug, Clone, PartialEq)]
enum RowId {
    /// A live chat's session and when it started, which its past row shares.
    Chat(SessionId, u64),
    Past(String),
    Report(u64),
    /// A run's session and when it started, as its report names it.
    Run(SessionId, u64),
}

impl Row {
    fn id(&self) -> Option<RowId> {
        match (&self.live, &self.past, self.report) {
            (_, _, Some((id, _))) => Some(RowId::Report(id)),
            (Some((id, _)), _, _) if self.run => Some(RowId::Run(*id, self.started)),
            (Some((id, _)), _, _) => Some(RowId::Chat(*id, self.started)),
            (_, Some(key), _) => Some(RowId::Past(key.clone())),
            _ => None,
        }
    }

    /// Whether this is the past row of the chat that ran as `session` from
    /// `started`. A key ends in its session's id, and ids are used again after
    /// a restart, so when it started has to match too.
    fn was(&self, session: SessionId, started: u64) -> bool {
        self.past
            .as_ref()
            .is_some_and(|key| key.ends_with(&format!("-{session}")))
            && self.started.abs_diff(started) <= 1
    }
}

/// Chat's Job runs (backlog #529): the personal runs still going, newest first.
/// Once a run files its report, that takes its place, and opens its session.
pub(crate) fn run_rows(sessions: &[SessionInfo], reports: &[RunReport]) -> Vec<Row> {
    let reported = |s: &SessionInfo| {
        reports
            .iter()
            .any(|r| r.session == s.id && r.started == s.created_unix)
    };
    let mut rows: Vec<Row> = sessions
        .iter()
        .filter(|s| s.exited.is_none() && crate::personal_run(s) && !reported(s))
        .filter_map(|s| {
            let run = s.unattended.as_ref()?;
            Some(Row {
                title: run.job.clone(),
                line: s.status.summary.clone().unwrap_or_default(),
                at_ms: s.created_unix * 1000,
                unread: false,
                live: Some((s.id, s.status.state)),
                past: None,
                model: None,
                idled: false,
                cannot: None,
                moves: Vec::new(),
                report: None,
                run: true,
                started: s.created_unix,
            })
        })
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.at_ms));
    rows
}

/// How many report rows Chat keeps when the unread ones are fewer.
pub(crate) const CHAT_REPORTS: usize = 5;

/// Chat's Reports (backlog #526): the personal ones, newest first. All the
/// unread ones, topped up with the newest read ones to `CHAT_REPORTS` rows.
pub(crate) fn report_rows(reports: &[RunReport]) -> Vec<Row> {
    let mut mine: Vec<&RunReport> = reports
        .iter()
        // A failure waiting in Needs you is drawn there instead (#527).
        .filter(|r| r.place == Place::Personal && !crate::report_waits(r))
        .collect();
    mine.sort_by_key(|r| std::cmp::Reverse(r.at_ms));
    let unread = mine.iter().filter(|r| !r.read).count();
    let mut room = CHAT_REPORTS.saturating_sub(unread);
    mine.into_iter()
        .filter(|r| {
            !r.read || {
                let keep = room > 0;
                room = room.saturating_sub(1);
                keep
            }
        })
        .map(|r| Row {
            title: format!("{} · {}", r.job, crate::reports::outcome(r)),
            line: r.headline(),
            at_ms: r.at_ms,
            unread: !r.read,
            live: None,
            past: None,
            model: None,
            idled: false,
            cannot: None,
            moves: Vec::new(),
            report: Some((r.id, r.ok)),
            run: false,
            started: r.started,
        })
        .collect()
}

/// The first message of a chat that replies to report `r` (backlog #526):
/// what ran, how it went and when, then its message quoted.
pub(crate) fn reply_seed(r: &RunReport, tz: &TimeZone) -> String {
    let when = jiff::Timestamp::from_millisecond(r.at_ms as i64)
        .map(|ts| {
            ts.to_zoned_datetime(tz.clone())
                .strftime("%a %d %b %H:%M")
                .to_string()
        })
        .unwrap_or_default();
    let msg = r.message.trim();
    let quoted = if msg.is_empty() {
        "> (no message)".to_owned()
    } else {
        msg.lines()
            .map(|l| {
                if l.is_empty() {
                    ">".to_owned()
                } else {
                    format!("> {l}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    format!(
        "About the report from job \"{}\" ({}, {when}):\n\n{quoted}\n\n",
        r.job,
        crate::reports::outcome(r)
    )
}

/// The `--model` a chat's command line names.
fn model_of(command: &[String]) -> Option<String> {
    let at = command.iter().position(|a| a == "--model")?;
    command.get(at + 1).cloned()
}

/// A live chat has a reply you haven't opened: its turn ended unseen.
pub(crate) fn unread(s: &SessionInfo) -> bool {
    s.exited.is_none() && !s.status.seen && s.status.state == AgentState::ReviewReady
}

/// The section's rows: live chats and the past ones not running, newest first.
pub(crate) fn rows(sessions: &[SessionInfo], past: &[PastSession]) -> Vec<Row> {
    let live: Vec<&SessionInfo> = sessions
        .iter()
        .filter(|s| s.kind.is_chat() && s.exited.is_none())
        .collect();
    let mut rows: Vec<Row> = live
        .iter()
        .map(|s| Row {
            title: if s.name.is_empty() {
                "New chat".into()
            } else {
                s.name.clone()
            },
            // Moved to a project (#497): where it went says more.
            line: s
                .moved_to
                .last()
                .map(crate::move_chat::moved_line)
                .or_else(|| s.status.summary.clone())
                .unwrap_or_default(),
            at_ms: if s.status.since_ms > 0 {
                s.status.since_ms
            } else {
                s.created_unix * 1000
            },
            unread: unread(s),
            live: Some((s.id, s.status.state)),
            past: None,
            model: model_of(&s.command),
            idled: false,
            cannot: None,
            moves: Vec::new(),
            report: None,
            run: false,
            started: s.created_unix,
        })
        .collect();
    for p in past {
        let e = &p.entry;
        let running =
            e.ended_ms.is_none() && e.session.is_some_and(|id| live.iter().any(|s| s.id == id));
        if !e.chat || running {
            continue;
        }
        rows.push(Row {
            title: if e.what.is_empty() {
                "Chat".into()
            } else {
                e.what.clone()
            },
            // Moved to a project (#497), and the move read back (#505).
            line: p
                .moved_to
                .last()
                .map(crate::move_chat::moved_line)
                .unwrap_or_else(|| e.summary.clone().unwrap_or_else(|| e.detail.clone())),
            at_ms: e.last_ms,
            unread: p.unread,
            live: None,
            past: Some(e.key.clone()),
            model: None,
            idled: p.idled,
            cannot: p.cannot.clone(),
            moves: p.moved_to.clone(),
            report: None,
            run: false,
            started: p.started_ms / 1000,
        });
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.at_ms));
    rows
}

/// The search's hits that are chats, as rows: a live one attaches.
pub(crate) fn hit_rows(hits: &[SearchHit], sessions: &[SessionInfo]) -> Vec<Row> {
    hits.iter()
        .filter(|h| h.chat)
        .map(|h| {
            let live = h.session.and_then(|id| {
                sessions
                    .iter()
                    .find(|s| {
                        s.id == id && s.kind.is_chat() && s.exited.is_none() && h.ended_ms.is_none()
                    })
                    .map(|s| (s.id, s.status.state))
            });
            Row {
                title: if h.what.is_empty() {
                    "Chat".into()
                } else {
                    h.what.clone()
                },
                line: h.snippet.replace('\n', " "),
                at_ms: h.at_ms,
                unread: false,
                live,
                past: live.is_none().then(|| h.key.clone()),
                model: None,
                idled: false,
                cannot: None,
                moves: Vec::new(),
                report: None,
                run: false,
                started: 0,
            }
        })
        .collect()
}

/// Which day heading a time is under, from `now_ms`'s local day.
pub(crate) fn group(at_ms: u64, now_ms: u64, tz: &TimeZone) -> &'static str {
    let day = |ms: u64| {
        jiff::Timestamp::from_millisecond(ms as i64)
            .map(|t| t.to_zoned_datetime(tz.clone()).date())
            .ok()
    };
    let days = match (day(now_ms), day(at_ms)) {
        (Some(now), Some(at)) => (now - at).get_days(),
        _ => 0,
    };
    match days {
        ..=0 => "Today",
        1 => "Yesterday",
        2..=6 => "This week",
        _ => "Older",
    }
}

/// How the agent reads for a chat: `claude · sonnet`.
pub(crate) fn ran_label(s: &ChatSettings, model: Option<&str>) -> String {
    match model.unwrap_or(&s.model) {
        "" => s.agent.clone(),
        m => format!("{} · {m}", s.agent),
    }
}

/// The models a new chat can pick: the settings' first, then the agent's known
/// ones, as the web's chip has them.
fn model_choices(s: &ChatSettings) -> Vec<String> {
    let known: &[&str] = match s.agent.as_str() {
        "claude" => &["opus", "sonnet", "haiku"],
        _ => &[],
    };
    let mut out = vec![s.model.clone()];
    for m in known {
        if !out.iter().any(|o| o == m) {
            out.push((*m).into());
        }
    }
    out.retain(|m| !m.is_empty());
    out
}

/// `/`'s search: typed, then its hits.
#[derive(Debug, Default)]
struct Search {
    query: LineEdit,
    typing: bool,
    /// `None` until the daemon answers.
    hits: Option<Vec<SearchHit>>,
}

/// `n`'s line: the first message, and the model picked.
#[derive(Debug, Default)]
struct Ask {
    /// Replying to a report (backlog #526): its job, and the quote that goes
    /// before what's typed.
    about: Option<(String, String)>,
    text: LineEdit,
    /// Into `model_choices`; 0 is the settings' model.
    model: usize,
    paste: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Page {
    cursor: usize,
    /// The row the cursor is on: it stays there when others land above it.
    picked: Option<RowId>,
    search: Option<Search>,
    ask: Option<Ask>,
    form: Option<Form>,
    /// Past sessions, newest first; `None` until read.
    pub(crate) past: Option<Vec<PastSession>>,
    pub(crate) settings: Option<ChatSettings>,
    /// The machines a chat can start on besides this one, by name, and the one
    /// picked (backlog #530); none is this one.
    pub(crate) hosts: Vec<String>,
    pub(crate) chat_host: Option<String>,
    /// The live chats the past was read at: one ending reads it again.
    pub(crate) live_at: Vec<(SessionId, u64)>,
    /// A chat is being started or resumed: a second ↩ waits.
    pub(crate) starting: bool,
    /// Move to a project, open over the list (backlog #497); the app has its
    /// keys and draws it.
    pub(crate) moving: Option<crate::move_chat::Dialog>,
}

impl Page {
    /// On the list, with nothing typed over it: `g` is the sections'.
    pub(crate) fn at_list(&self) -> bool {
        self.ask.is_none()
            && self.form.is_none()
            && self.moving.is_none()
            && self.search.as_ref().is_none_or(|s| !s.typing)
    }

    /// Something is being typed: the keys are its, text included.
    #[cfg(test)]
    pub(crate) fn typing(&self) -> bool {
        !self.at_list()
    }

    pub(crate) fn hits_read(&mut self, query: &str, hits: Vec<SearchHit>) {
        if let Some(s) = &mut self.search
            && s.query.text().trim() == query
        {
            s.hits = Some(hits);
            self.reset_cursor();
        }
    }

    fn reset_cursor(&mut self) {
        self.cursor = 0;
        self.picked = None;
    }

    /// Where the picked row is in `shown` now. A run that ended is its report,
    /// and a chat that did its past row (backlog #776); one that's gone leaves the cursor where it was.
    fn at(&self, shown: &[Row], reports: &[RunReport]) -> usize {
        let last = self.cursor.min(shown.len().saturating_sub(1));
        let Some(picked) = &self.picked else {
            return last;
        };
        let find = |id: &RowId| shown.iter().position(|r| r.id().as_ref() == Some(id));
        if shown.get(last).and_then(Row::id).as_ref() == Some(picked) {
            return last;
        }
        find(picked)
            .or_else(|| match *picked {
                RowId::Run(session, started) => {
                    let filed = reports
                        .iter()
                        .find(|r| r.session == session && r.started == started)?;
                    find(&RowId::Report(filed.id))
                }
                RowId::Chat(session, started) => shown.iter().position(|r| r.was(session, started)),
                _ => None,
            })
            .unwrap_or(last)
    }

    fn pick(&mut self, i: usize, shown: &[Row]) {
        self.cursor = i.min(shown.len().saturating_sub(1));
        self.picked = shown.get(self.cursor).and_then(Row::id);
    }

    /// Puts the cursor back on its row, before a draw: the row drawn as picked
    /// is the one ↩ opens, whatever lands in between.
    pub(crate) fn settle(&mut self, sessions: &[SessionInfo], reports: &[RunReport]) {
        let shown = self.shown(sessions, reports);
        self.pick(self.at(&shown, reports), &shown);
    }

    /// The daemon refused the settings: say why in the dialog, and keep it open.
    pub(crate) fn refused(&mut self, why: String) {
        if let Some(f) = &mut self.form {
            f.error = Some(why);
        }
    }

    /// The settings were saved: close the dialog.
    pub(crate) fn saved(&mut self, settings: ChatSettings) {
        self.form = None;
        self.settings = Some(settings);
    }

    /// The daemon refused the new chat: the line stays, with what was typed.
    pub(crate) fn not_started(&mut self) {
        self.starting = false;
    }

    /// Asks the first message of a chat replying to a report (backlog #526):
    /// `seed` goes before what's typed.
    pub(crate) fn reply(&mut self, job: String, seed: String) {
        self.search = None;
        self.ask = Some(Ask {
            about: Some((job, seed)),
            ..Ask::default()
        });
    }

    /// The daemon's `hosts` and chat host (backlog #530).
    pub(crate) fn set_hosts(&mut self, hosts: &[String], chat_host: Option<String>) {
        self.hosts = hosts
            .iter()
            .map(|h| valkyrie_proto::host_name(h).to_owned())
            .collect();
        self.chat_host = chat_host;
    }

    /// Asks a new chat's first message.
    pub(crate) fn ask_new(&mut self) {
        self.ask = Some(Ask::default());
    }

    /// The chat started: the line goes.
    pub(crate) fn ask_done(&mut self) {
        self.starting = false;
        self.ask = None;
    }

    /// The rows on screen: the search's hits while it has them, else the
    /// personal job runs still going, their reports, and then the chats.
    pub(crate) fn shown(&self, sessions: &[SessionInfo], reports: &[RunReport]) -> Vec<Row> {
        match self.search.as_ref().and_then(|s| s.hits.as_deref()) {
            Some(hits) => hit_rows(hits, sessions),
            None => {
                let mut out = run_rows(sessions, reports);
                out.extend(report_rows(reports));
                out.extend(rows(sessions, self.past.as_deref().unwrap_or_default()));
                out
            }
        }
    }

    pub(crate) fn keys(
        &mut self,
        mut bytes: &[u8],
        sessions: &[SessionInfo],
        reports: &[RunReport],
        tz: &TimeZone,
    ) -> Vec<Do> {
        let mut out = Vec::new();
        while !bytes.is_empty() {
            if let Some(form) = &mut self.form {
                let (used, done) = form.keys(bytes);
                bytes = &bytes[used..];
                match done {
                    Some(true) => match form.settings() {
                        Ok(s) => out.push(Do::Save(s, form.host_change())),
                        Err(why) => form.error = Some(why),
                    },
                    Some(false) => self.form = None,
                    None => {}
                }
                continue;
            }
            let key = next_key(bytes);
            let whole = key.len() == bytes.len();
            bytes = &bytes[key.len()..];
            let esc = key == b"\x1b" && whole;
            if let Some(ask) = &mut self.ask {
                if ask.paste {
                    match key {
                        b"\x1b[201~" => ask.paste = false,
                        b"\r" | b"\n" | b"\t" => ask.text.insert(" "),
                        _ => ask.text.insert(&String::from_utf8_lossy(key)),
                    }
                    continue;
                }
                let choices = self
                    .settings
                    .as_ref()
                    .map(model_choices)
                    .unwrap_or_default();
                match key {
                    b"\x1b[200~" => ask.paste = true,
                    b"\r" | b"\n" if !self.starting => {
                        self.starting = true;
                        let model = (ask.model > 0)
                            .then(|| choices.get(ask.model).cloned())
                            .flatten();
                        let typed = ask.text.text().trim();
                        let text = match &ask.about {
                            Some((_, seed)) => format!("{seed}{typed}").trim_end().to_owned(),
                            None => typed.to_owned(),
                        };
                        out.push(Do::Start { text, model });
                    }
                    b"\t" if choices.len() > 1 => ask.model = (ask.model + 1) % choices.len(),
                    b"\x1b[Z" if choices.len() > 1 => {
                        ask.model = (ask.model + choices.len() - 1) % choices.len()
                    }
                    [0x03] => self.ask = None,
                    _ if esc => self.ask = None,
                    _ if key.iter().all(|&b| b >= 0x20 && b != 0x7f) => {
                        ask.text.insert(&String::from_utf8_lossy(key))
                    }
                    _ => {
                        ask.text.key(key);
                    }
                }
                continue;
            }
            if let Some(s) = &mut self.search
                && s.typing
            {
                match key {
                    b"\r" | b"\n" => {
                        let q = s.query.text().trim().to_owned();
                        if q.is_empty() {
                            self.search = None;
                        } else {
                            s.typing = false;
                            s.hits = None;
                            out.push(Do::Search(q));
                        }
                    }
                    [0x03] => self.search = None,
                    _ if esc => self.search = None,
                    _ if key.iter().all(|&b| b >= 0x20 && b != 0x7f) => {
                        s.query.insert(&String::from_utf8_lossy(key))
                    }
                    _ => {
                        s.query.key(key);
                    }
                }
                continue;
            }
            let shown = self.shown(sessions, reports);
            self.pick(self.at(&shown, reports), &shown);
            match key {
                b"k" | b"\x1b[A" | b"\x1bOA" => self.pick(self.cursor.saturating_sub(1), &shown),
                b"j" | b"\x1b[B" | b"\x1bOB" => self.pick(self.cursor + 1, &shown),
                b"\r" | b"\n" => match shown.get(self.cursor) {
                    Some(Row {
                        report: Some((id, _)),
                        ..
                    }) => out.push(Do::OpenReport(*id)),
                    _ if self.starting => {}
                    Some(Row {
                        live: Some((id, _)),
                        ..
                    }) => out.push(Do::Attach(*id)),
                    Some(Row {
                        cannot: Some(why),
                        live: None,
                        ..
                    }) => out.push(Do::Say(format!("can't start it again: {why}"))),
                    Some(Row {
                        past: Some(key), ..
                    }) => {
                        self.starting = true;
                        out.push(Do::Resume(key.clone()));
                    }
                    _ => out.push(Do::Say("no chats yet: n starts one".into())),
                },
                b"/" => {
                    let query = self.search.take().map(|s| s.query).unwrap_or_default();
                    self.search = Some(Search {
                        query,
                        typing: true,
                        hits: None,
                    });
                }
                b"n" if self.chat_host.is_some() => {
                    out.extend(self.chat_host.clone().map(Do::OnHost));
                }
                b"n" => match &self.settings {
                    Some(_) => self.ask = Some(Ask::default()),
                    None => out.push(Do::Say("reading the chat settings: a moment".into())),
                },
                b"c" => match shown.get(self.cursor).and_then(|r| r.report) {
                    Some((id, _)) => {
                        if let Some(r) = reports.iter().find(|r| r.id == id) {
                            self.reply(r.job.clone(), reply_seed(r, tz));
                        }
                    }
                    None => out.push(Do::Say("c replies to a report: pick one".into())),
                },
                b"m" => match shown.get(self.cursor) {
                    Some(Row { run: true, .. }) => {
                        out.push(Do::Say("a job's run: only a chat moves".into()))
                    }
                    Some(Row {
                        live: Some((id, _)),
                        title,
                        ..
                    }) => out.push(Do::OpenMove {
                        chat: *id,
                        name: title.clone(),
                    }),
                    Some(_) => out.push(Do::Say("open it first: only a running chat moves".into())),
                    None => {}
                },
                b"," => match &self.settings {
                    Some(s) => {
                        self.form = Some(Form::new(s, &self.hosts, self.chat_host.as_deref()))
                    }
                    None => out.push(Do::Say("reading the chat settings: a moment".into())),
                },
                // Esc leaves the hits for the list first, then the page.
                _ if (esc || key == b"q") && self.search.is_some() => {
                    self.search = None;
                    self.reset_cursor();
                }
                b"q" | [0x03] => out.push(Do::Close),
                _ if esc => out.push(Do::Close),
                _ => {}
            }
        }
        out
    }

    pub(crate) fn draw(
        &self,
        frame: &mut ratatui::Frame,
        sessions: &[SessionInfo],
        reports: &[RunReport],
        now_ms: u64,
        tz: &TimeZone,
        t: &Theme,
    ) {
        let area = frame.area();
        let rect = crate::section_rect(area);
        frame.render_widget(Clear, rect);
        let inner = rect.width.saturating_sub(4) as usize;
        let hint = |k: &'static str, w: &'static str| [k.fg(t.accent).bold(), w.fg(t.muted)];
        let room = crate::section_room(rect, t);
        let shown = self.shown(sessions, reports);
        let cursor = self.at(&shown, reports);

        let mut lines = vec![Line::default()];
        let searching = self.search.as_ref();
        if let Some(s) = searching {
            let mut spans = vec![" / ".fg(t.accent).bold()];
            if s.typing {
                spans.extend(s.query.spans(inner.saturating_sub(4), t));
            } else {
                spans.push(s.query.text().to_owned().fg(t.fg));
                spans.push(match &s.hits {
                    None => "  · searching…".fg(t.muted),
                    Some(_) => format!("  · {}", shown.len()).fg(t.muted),
                });
            }
            lines.push(Line::from(spans));
            lines.push(Line::default());
        }
        let empty = match searching {
            Some(s) if s.hits.is_some() => Some("   No chat said that."),
            Some(_) => None,
            None if self.past.is_some() => {
                Some("   No chats yet: n starts one, in the chat folder.")
            }
            None => Some("   reading…"),
        };
        if shown.is_empty()
            && let Some(e) = empty
        {
            lines.push(e.fg(t.muted).into());
        }
        let mut at_cursor = 0;
        let mut heading = "";
        for (i, r) in shown.iter().enumerate() {
            if searching.is_none() {
                let g = if r.run {
                    "Job runs"
                } else if r.report.is_some() {
                    "Reports"
                } else {
                    group(r.at_ms, now_ms, tz)
                };
                if g != heading {
                    if !heading.is_empty() {
                        lines.push(Line::default());
                    }
                    heading = g;
                    lines.push(Line::from(format!(" {g} ").fg(t.dim()).bold()));
                }
            }
            let here = i == cursor;
            if here {
                at_cursor = lines.len();
            }
            lines.push(row_line(r, here, inner, t));
            if here {
                lines.push(self.detail_line(r, inner, t));
                lines.extend(move_lines(r, inner, t));
            }
        }
        let below = 2 + shown.get(cursor).map_or(0, |r| r.moves.len());
        let skip = (at_cursor + below).saturating_sub(room);
        let lines: Vec<Line> = lines.into_iter().skip(skip).collect();

        let mut hints = Vec::new();
        let around = if searching.is_some_and(|s| s.typing) {
            hints.extend(hint(" ↩ ", "search "));
            hints.extend(hint(" esc ", "cancel "));
            ""
        } else {
            if !shown.is_empty() {
                hints.extend(hint(" ↩ ", "open "));
            }
            match &self.chat_host {
                Some(host) => {
                    hints.push(" n ".fg(t.accent).bold());
                    hints.push(format!("chat on {host} ").fg(t.muted));
                }
                None => hints.extend(hint(" n ", "new chat ")),
            }
            hints.extend(hint(" / ", "search "));
            // Five hints at most (rule 9): a live chat's move, or a report's
            // reply, over the settings, which `,` still opens.
            if shown.get(cursor).is_some_and(|r| r.report.is_some()) {
                hints.extend(hint(" c ", "reply "));
            } else if shown
                .get(cursor)
                .is_some_and(|r| r.live.is_some() && !r.run)
            {
                hints.extend(hint(" m ", "move "));
            } else {
                hints.extend(hint(" , ", "settings "));
            }
            hints.extend(hint(
                " esc ",
                if searching.is_some() {
                    "all chats "
                } else {
                    "close "
                },
            ));
            "j/k move"
        };
        let block = crate::section_block(t)
            .title(" Chat ".fg(t.fg).bold())
            .title_bottom(
                crate::page_footer(hints, around, rect.width.saturating_sub(2), t).left_aligned(),
            );
        frame.render_widget(Paragraph::new(lines).block(block), rect);
        if let Some(ask) = &self.ask {
            self.draw_ask(ask, frame, rect, t);
        }
        if let Some(form) = &self.form {
            form.draw(frame, rect, t);
        }
    }

    /// Under the selected row: `state · chat · agent model · lean · folder`.
    fn detail_line(&self, r: &Row, width: usize, t: &Theme) -> Line<'static> {
        if let Some((_, ok)) = r.report {
            let state = if ok { "done" } else { "failed" };
            return Line::from(fit(&format!("     report · {state}"), width).fg(t.muted));
        }
        if let (true, Some((_, s))) = (r.run, r.live) {
            let said = format!("     {} · job run", state_word(s));
            return Line::from(fit(&said, width).fg(t.muted));
        }
        let state = match r.live {
            Some((_, s)) => state_word(s),
            None if r.idled => "ended · idle",
            None => "ended",
        };
        let mut bits = vec![state.to_owned(), "chat".into()];
        if let Some(why) = &r.cannot {
            bits.push(format!("can't start again: {why}"));
            return Line::from(fit(&format!("     {}", bits.join(" · ")), width).fg(t.muted));
        }
        if let Some(s) = &self.settings {
            bits.push(ran_label(s, r.model.as_deref()).replace(" · ", " "));
            bits.push("lean".into());
            bits.push(tilde(&s.folder));
        }
        Line::from(fit(&format!("     {}", bits.join(" · ")), width).fg(t.muted))
    }

    fn draw_ask(&self, ask: &Ask, frame: &mut ratatui::Frame, over: Rect, t: &Theme) {
        crate::dim(frame, over, t);
        let width = over.width.saturating_sub(4).min(78);
        let height = 6.min(over.height);
        let rect = Rect::new(
            over.x + (over.width.saturating_sub(width)) / 2,
            over.y + over.height.saturating_sub(height) / 2,
            width,
            height,
        );
        frame.render_widget(Clear, rect);
        let choices = self
            .settings
            .as_ref()
            .map(model_choices)
            .unwrap_or_default();
        let mut bottom = vec![" ↩ ".fg(t.accent).bold(), "start ".fg(t.muted)];
        if choices.len() > 1 {
            bottom.extend([" tab ".fg(t.accent).bold(), "model ".fg(t.muted)]);
        }
        bottom.extend([" esc ".fg(t.accent).bold(), "cancel ".fg(t.muted)]);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(style::Style::new().fg(t.accent))
            .title(
                if ask.about.is_some() {
                    " Reply in a new chat "
                } else {
                    " New chat "
                }
                .fg(t.fg)
                .bold(),
            )
            .title_bottom(Line::from(bottom))
            .style(style::Style::new().bg(t.panel).fg(t.fg));
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        let room = inner.width.saturating_sub(3) as usize;
        let mut text = vec![" › ".fg(t.accent).bold()];
        if ask.text.text().is_empty() {
            text.push("Ask anything".fg(t.muted));
            text.extend(LineEdit::default().spans(1, t));
        } else {
            text.extend(ask.text.spans(room, t));
        }
        let ran = match &self.settings {
            Some(s) => {
                let model = (ask.model > 0)
                    .then(|| choices.get(ask.model).map(String::as_str))
                    .flatten();
                format!("   {} · lean · {}", ran_label(s, model), tilde(&s.folder))
            }
            None => String::new(),
        };
        let starting = if self.starting { "   starting…" } else { "" };
        let about = match &ask.about {
            Some((job, _)) => format!("   opens with the report from {job}, quoted"),
            None => String::new(),
        };
        let lines = vec![
            Line::from(text),
            Line::from(fit(&about, inner.width as usize).fg(t.muted)),
            Line::from(fit(&ran, inner.width as usize).fg(t.muted)),
            Line::from(starting.fg(t.muted)),
        ];
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

/// `~/assistant` for a folder under home.
fn tilde(p: &std::path::Path) -> String {
    let home = valkyrie_proto::home_dir();
    match p.strip_prefix(&home).ok().map(PathBuf::from) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => p.display().to_string(),
    }
}

/// Under a selected ended chat, each of its moves, newest first, in the web
/// card's words (backlog #511): "Moved to valkyrie · session 14", or just the
/// repo once that session is gone.
fn move_lines(r: &Row, width: usize, t: &Theme) -> Vec<Line<'static>> {
    r.moves
        .iter()
        .rev()
        .map(|m| {
            let said = crate::move_chat::moved_line(m);
            let mut chars = said.chars();
            let said: String = chars
                .next()
                .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect());
            Line::from(fit(&format!("     {said}"), width).fg(t.secondary()))
        })
        .collect()
}

/// One row: the title (bold while unread), then the last thing said.
fn row_line(r: &Row, here: bool, width: usize, t: &Theme) -> Line<'static> {
    let mark = if here { " › " } else { "   " };
    let title_room = (width / 2).max(12);
    let title = fit(&r.title, title_room);
    let used = 3 + unicode_width::UnicodeWidthStr::width(title.as_str());
    let line = fit(&r.line, width.saturating_sub(used + 3));
    let mut spans: Vec<Span<'static>> = vec![if here {
        mark.fg(t.accent).bold()
    } else {
        mark.fg(t.muted)
    }];
    spans.push(if r.unread {
        title.fg(t.fg).bold()
    } else if here {
        title.fg(t.fg)
    } else {
        title.fg(t.secondary())
    });
    if !line.is_empty() {
        spans.push(format!("  {line}").fg(t.muted));
    }
    Line::from(spans)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    /// Only while there are other machines (backlog #530).
    Host,
    Folder,
    Agent,
    Model,
    Env,
    Idle,
}

const FIELDS: [Field; 6] = [
    Field::Host,
    Field::Folder,
    Field::Agent,
    Field::Model,
    Field::Env,
    Field::Idle,
];

/// `,`'s dialog: the chat settings, which only you can change.
#[derive(Debug)]
struct Form {
    field: Field,
    /// Where new chats start: this machine, then the others by name.
    hosts: Vec<String>,
    /// Into `hosts` plus one: 0 is this machine.
    host: usize,
    host_was: usize,
    folder: LineEdit,
    agent: usize,
    model: LineEdit,
    env: LineEdit,
    idle: LineEdit,
    error: Option<String>,
}

impl Form {
    fn new(s: &ChatSettings, hosts: &[String], chat_host: Option<&str>) -> Self {
        let host = chat_host
            .and_then(|c| hosts.iter().position(|h| h == c))
            .map_or(0, |i| i + 1);
        Self {
            field: if hosts.is_empty() {
                Field::Folder
            } else {
                Field::Host
            },
            hosts: hosts.to_vec(),
            host,
            host_was: host,
            folder: LineEdit::new(s.folder.display().to_string()),
            agent: CHAT_AGENTS.iter().position(|a| *a == s.agent).unwrap_or(0),
            model: LineEdit::new(s.model.clone()),
            env: LineEdit::new(match &s.env {
                JobEnv::Inherit => String::new(),
                e => e.describe(),
            }),
            idle: LineEdit::new(s.idle_minutes.to_string()),
            error: None,
        }
    }

    fn text(&mut self) -> Option<&mut LineEdit> {
        match self.field {
            Field::Folder => Some(&mut self.folder),
            Field::Model => Some(&mut self.model),
            Field::Env => Some(&mut self.env),
            Field::Idle => Some(&mut self.idle),
            Field::Agent | Field::Host => None,
        }
    }

    /// The fields it shows.
    fn fields(&self) -> &'static [Field] {
        &FIELDS[usize::from(self.hosts.is_empty())..]
    }

    /// The chat host picked, if it isn't the one it opened on; empty is this
    /// machine.
    fn host_change(&self) -> Option<String> {
        (self.host != self.host_was).then(|| match self.host {
            0 => String::new(),
            i => self.hosts[i - 1].clone(),
        })
    }

    /// Space and the arrows on a field picked from a row.
    fn turn(&mut self, forward: bool) {
        let (at, n) = match self.field {
            Field::Host => (&mut self.host, self.hosts.len() + 1),
            _ => (&mut self.agent, CHAT_AGENTS.len()),
        };
        *at = (*at + if forward { 1 } else { n - 1 }) % n;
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
    }

    /// Takes keys until the dialog is done: how many bytes it used, and
    /// `Some(true)` to save, `Some(false)` to cancel.
    fn keys(&mut self, bytes: &[u8]) -> (usize, Option<bool>) {
        let mut used = 0;
        while used < bytes.len() {
            let rest = &bytes[used..];
            let key = next_key(rest);
            let whole = key.len() == rest.len();
            used += key.len();
            let texty = !matches!(self.field, Field::Agent | Field::Host);
            match key {
                b"\r" | b"\n" => return (used, Some(true)),
                b"\x1b" if whole => return (used, Some(false)),
                [0x03] => return (used, Some(false)),
                b"\t" | b"\x1b[B" | b"\x1bOB" => self.step(true),
                b"\x1b[Z" | b"\x1b[A" | b"\x1bOA" => self.step(false),
                b" " | b"l" | b"\x1b[C" | b"\x1bOC" if !texty => self.turn(true),
                b"h" | b"\x1b[D" | b"\x1bOD" if !texty => self.turn(false),
                _ if key.iter().all(|&b| b >= 0x20 && b != 0x7f) => {
                    if let Some(e) = self.text() {
                        e.insert(&String::from_utf8_lossy(key));
                    }
                }
                _ => {
                    if let Some(e) = self.text() {
                        e.key(key);
                    }
                }
            }
            self.error = None;
        }
        (used, None)
    }

    /// The settings the dialog says; the daemon checks them.
    fn settings(&self) -> Result<ChatSettings, String> {
        let folder = self.folder.text().trim();
        if folder.is_empty() {
            return Err("a chat runs in a folder: an absolute path, like ~/assistant's".into());
        }
        let env = self.env.text().trim();
        let idle_minutes = self
            .idle
            .text()
            .trim()
            .parse()
            .map_err(|_| "end idle chats after a whole number of minutes; 0 never does")?;
        Ok(ChatSettings {
            folder: PathBuf::from(folder),
            agent: CHAT_AGENTS[self.agent].into(),
            model: self.model.text().trim().to_owned(),
            env: if env.is_empty() {
                JobEnv::Inherit
            } else {
                JobEnv::parse(env)
            },
            idle_minutes,
        })
    }

    fn draw(&self, frame: &mut ratatui::Frame, over: Rect, t: &Theme) {
        crate::dim(frame, over, t);
        let width = over.width.saturating_sub(4).min(78);
        let height = (self.fields().len() as u16 + 6).min(over.height);
        let rect = Rect::new(
            over.x + (over.width.saturating_sub(width)) / 2,
            over.y + over.height.saturating_sub(height) / 2,
            width,
            height,
        );
        frame.render_widget(Clear, rect);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(style::Style::new().fg(t.accent))
            .title(" Chat settings ".fg(t.fg).bold())
            .title_bottom(Line::from(vec![
                " ↩ ".fg(t.accent).bold(),
                "save ".fg(t.muted),
                " tab ".fg(t.accent).bold(),
                "next ".fg(t.muted),
                " esc ".fg(t.accent).bold(),
                "cancel ".fg(t.muted),
            ]))
            .style(style::Style::new().bg(t.panel).fg(t.fg));
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        let room = inner.width.saturating_sub(16) as usize;
        let lines: Vec<Line> = self
            .fields()
            .iter()
            .map(|&field| {
                let here = field == self.field;
                let name = match field {
                    Field::Host => "chat host",
                    Field::Folder => "home folder",
                    Field::Agent => "agent",
                    Field::Model => "model",
                    Field::Env => "account",
                    Field::Idle => "idle ends",
                };
                let mark = if here { "›" } else { " " };
                let label = format!(" {mark} {name:<12}");
                let mut spans = vec![if here {
                    label.fg(t.accent).bold()
                } else {
                    label.fg(t.muted)
                }];
                match field {
                    Field::Host => {
                        let names = std::iter::once("this machine")
                            .chain(self.hosts.iter().map(String::as_str));
                        spans.extend(names.enumerate().map(|(i, h)| {
                            if i == self.host {
                                format!("● {h}  ").fg(t.fg).bold()
                            } else {
                                format!("○ {h}  ").fg(t.muted)
                            }
                        }));
                    }
                    Field::Agent => spans.extend(CHAT_AGENTS.iter().enumerate().map(|(i, a)| {
                        if i == self.agent {
                            format!("● {a}  ").fg(t.fg).bold()
                        } else {
                            format!("○ {a}  ").fg(t.muted)
                        }
                    })),
                    _ => {
                        let (edit, empty) = match field {
                            Field::Folder => (&self.folder, ""),
                            Field::Model => (&self.model, "the agent's default"),
                            Field::Idle => (&self.idle, "0: never"),
                            _ => (&self.env, "the agent's own login (inherit)"),
                        };
                        if here {
                            spans.extend(edit.spans(room, t));
                        } else if edit.text().is_empty() {
                            spans.push(empty.fg(t.muted));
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
        let below = Rect::new(
            inner.x + 3,
            inner.y + rows + 1,
            inner.width.saturating_sub(4),
            inner.height.saturating_sub(rows + 1),
        )
        .intersection(inner);
        let note = match self.field {
            Field::Host => {
                "where new chats start, for the web app too; the rest here is this machine's"
            }
            Field::Folder => "where chats run; made if it isn't there",
            Field::Agent => "space or ←/→ to change; a new chat can pick its model",
            Field::Model => "what a new chat starts on; empty is the agent's default",
            Field::Env => "an env file only you can read (chmod 600) naming the account, or empty",
            Field::Idle => {
                "minutes a chat sits idle before its agent ends; a reply resumes it; 0 never"
            }
        };
        let said = match &self.error {
            Some(e) => e.clone().fg(t.blocked),
            None => note.fg(t.muted),
        };
        frame.render_widget(
            Paragraph::new(Line::from(said)).wrap(ratatui::widgets::Wrap { trim: true }),
            below,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use valkyrie_proto::{DigestEntry, SessionKind};

    fn chat(id: SessionId, since_ms: u64, state: AgentState, seen: bool) -> SessionInfo {
        let mut s = crate::tests::info(id);
        s.kind = SessionKind::Chat;
        s.name = format!("chat {id}");
        s.status.state = state;
        s.status.since_ms = since_ms;
        s.status.seen = seen;
        s
    }

    fn past(key: &str, last_ms: u64, chat: bool, session: Option<SessionId>) -> PastSession {
        PastSession {
            entry: DigestEntry {
                key: key.into(),
                session,
                repo: String::new(),
                cwd: None,
                agent: "claude".into(),
                what: format!("about {key}"),
                item: None,
                branch: None,
                pr: None,
                outcome: valkyrie_proto::Outcome::Abandoned,
                detail: "ended".into(),
                summary: None,
                prompts: 1,
                first_ms: 0,
                last_ms,
                ended_ms: Some(last_ms),
                work: None,
                lane: valkyrie_proto::Lane::InFlight,
                chat,
                job: None,
            },
            started_ms: 0,
            cannot: None,
            regrow: None,
            unread: false,
            idled: false,
            moved_to: Vec::new(),
        }
    }

    fn report(id: u64, at_ms: u64, read: bool, place: Place) -> RunReport {
        RunReport {
            id,
            job: "news".into(),
            session: 9,
            started: 0,
            cwd: "/home/u/.hermes/scripts".into(),
            agent: "generic".into(),
            ok: id != 2,
            why: (id == 2).then(|| "exited 2".into()),
            message: format!("headline {id}\n\nmore"),
            at_ms,
            read,
            push: Default::default(),
            place,
            waiting: false,
            job_name: None,
        }
    }

    /// Personal reports head Chat under Reports (backlog #526): every unread
    /// one, topped up with read ones to five; a project's isn't there.
    #[test]
    fn personal_reports_head_the_list() {
        let mut reports: Vec<RunReport> = (1..=7)
            .map(|id| report(id, id * 10, id < 6, Place::Personal))
            .collect();
        reports.push(report(8, 999, false, Place::Project));
        let rows = report_rows(&reports);
        assert_eq!(
            rows.iter().map(|r| r.report.unwrap().0).collect::<Vec<_>>(),
            [7, 6, 5, 4, 3]
        );
        assert!(rows[0].unread && !rows[2].unread);
        assert_eq!(rows[0].title, "news · done");
        assert_eq!(rows[0].line, "headline 7");
        // A personal failure waiting in Needs you is drawn there (#527).
        let mut failed = report(9, 1000, false, Place::Personal);
        failed.ok = false;
        failed.waiting = true;
        let with = [vec![failed], reports.clone()].concat();
        assert_eq!(report_rows(&with)[0].report.unwrap().0, 7);
        let page = Page {
            past: Some(vec![past("a", 5, true, None)]),
            ..Page::default()
        };
        let shown = page.shown(&[], &reports);
        assert_eq!(shown.len(), 6);
        assert!(shown[5].report.is_none());
    }

    /// A personal job's live run heads Chat under Job runs (backlog #529): ↩
    /// attaches, it can't move, and once it exits only its report is left.
    #[test]
    fn personal_runs_head_the_list_while_they_go() {
        let run = |id: SessionId, place| {
            let mut s = crate::tests::info(id);
            s.unattended = Some(valkyrie_proto::Unattended {
                job: format!("news {id}"),
                place,
                ..Default::default()
            });
            s
        };
        let mut sessions = vec![
            run(4, Place::Personal),
            run(5, Place::Project),
            chat(1, 10, AgentState::Idle, true),
        ];
        let reports = vec![report(1, 10, false, Place::Personal)];
        let mut page = Page {
            past: Some(Vec::new()),
            settings: Some(settings()),
            ..Page::default()
        };
        let shown = page.shown(&sessions, &reports);
        assert_eq!(
            shown.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(),
            ["news 4", "news · done", "chat 1"]
        );
        let utc = TimeZone::UTC;
        assert_eq!(page.keys(b"\r", &sessions, &reports, &utc), [Do::Attach(4)]);
        assert!(matches!(
            page.keys(b"m", &sessions, &reports, &utc).as_slice(),
            [Do::Say(_)]
        ));
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 20)).unwrap();
        term.draw(|f| page.draw(f, &sessions, &reports, 0, &utc, &crate::theme::DRACULA))
            .unwrap();
        let screen: String = term
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(screen.contains("Job runs") && screen.contains("· job run"));
        assert!(!screen.contains(" m move"), "a run doesn't move");
        // Its report filed, the session still open: drawn once, as the report.
        let mut filed = report(3, 20, false, Place::Personal);
        (filed.session, filed.started) = (4, sessions[0].created_unix);
        assert!(run_rows(&sessions, &[filed.clone()]).is_empty());
        // An older session's that had its id isn't its own.
        filed.started += 1;
        assert_eq!(run_rows(&sessions, &[filed]).len(), 1);
        sessions[0].exited = Some(Some(0));
        assert!(run_rows(&sessions, &[]).is_empty());
    }

    /// The picked row stays picked when a report or a job run lands above it,
    /// and a run that ends hands the pick to its report (backlog #545).
    #[test]
    fn the_picked_row_stays_when_rows_land_above_it() {
        let utc = TimeZone::UTC;
        let mut page = Page {
            past: Some(vec![past("a", 5, true, None), past("b", 4, true, None)]),
            settings: Some(settings()),
            ..Page::default()
        };
        let mut sessions = vec![chat(1, 10, AgentState::Idle, true)];
        assert!(page.keys(b"j", &sessions, &[], &utc).is_empty());
        // A personal job fires, and another's report is filed.
        let mut run = crate::tests::info(4);
        run.unattended = Some(valkyrie_proto::Unattended {
            job: "news".into(),
            place: Place::Personal,
            ..Default::default()
        });
        sessions.push(run);
        let mut reports = vec![report(1, 10, false, Place::Personal)];
        assert_eq!(
            page.keys(b"\r", &sessions, &reports, &utc),
            [Do::Resume("a".into())]
        );
        page.starting = false;
        // j and k go on from where it is now.
        assert_eq!(
            page.keys(b"k\r", &sessions, &reports, &utc),
            [Do::Attach(1)]
        );
        // The row drawn as picked is too, before any key.
        let mut fresh = Page {
            past: Some(Vec::new()),
            ..Page::default()
        };
        fresh.settle(&sessions[..1], &[]);
        assert_eq!(
            fresh.keys(b"\r", &sessions, &reports, &utc),
            [Do::Attach(1)]
        );
        // Up to the run, which ends: its report, under a newer one, is picked.
        assert_eq!(
            page.keys(b"kk\r", &sessions, &reports, &utc),
            [Do::Attach(4)]
        );
        let run = sessions.pop().unwrap();
        let mut filed = report(3, 20, false, Place::Personal);
        (filed.session, filed.started) = (run.id, run.created_unix);
        reports.extend([filed, report(5, 30, false, Place::Personal)]);
        assert_eq!(
            page.keys(b"\r", &sessions, &reports, &utc),
            [Do::OpenReport(3)]
        );
    }

    /// A picked chat that ends is its past row now, wherever that lands
    /// (backlog #776): not another's whose session had the same id.
    #[test]
    fn the_picked_chat_stays_when_it_ends() {
        let utc = TimeZone::UTC;
        let mut page = Page {
            past: Some(vec![past("a", 5, true, None)]),
            settings: Some(settings()),
            ..Page::default()
        };
        let mut sessions = vec![
            chat(1, 30, AgentState::Idle, true),
            chat(2, 20, AgentState::Idle, true),
        ];
        sessions[1].created_unix = 500;
        assert_eq!(page.keys(b"j\r", &sessions, &[], &utc), [Do::Attach(2)]);
        sessions.pop();
        let ended = |key: &str, last_ms, started_ms| {
            let mut p = past(key, last_ms, true, None);
            p.started_ms = started_ms;
            p
        };
        page.past = Some(vec![
            ended("500000000000-2", 40, 500_400),
            ended("100000000000-2", 35, 100_000),
            past("a", 5, true, None),
        ]);
        assert_eq!(
            page.keys(b"\r", &sessions, &[], &utc),
            [Do::Resume("500000000000-2".into())]
        );
    }

    /// ↩ on a report reads it; `c` asks a first message that opens with the
    /// report quoted (backlog #526).
    #[test]
    fn a_reply_to_a_report_starts_a_chat_seeded_with_it() {
        let reports = vec![report(2, 10, false, Place::Personal)];
        let mut page = Page {
            past: Some(Vec::new()),
            settings: Some(settings()),
            ..Page::default()
        };
        let utc = TimeZone::UTC;
        assert_eq!(page.keys(b"\r", &[], &reports, &utc), [Do::OpenReport(2)]);
        assert!(page.keys(b"c", &[], &reports, &utc).is_empty());
        assert!(page.typing());
        let got = page.keys(b"why?\r", &[], &reports, &utc);
        let [Do::Start { text, model: None }] = got.as_slice() else {
            panic!("{got:?}");
        };
        assert_eq!(
            text,
            "About the report from job \"news\" (exited 2, Thu 01 Jan 00:00):\n\n> headline 2\n>\n> more\n\nwhy?"
        );
    }

    fn settings() -> ChatSettings {
        ChatSettings {
            folder: "/home/u/assistant".into(),
            agent: "claude".into(),
            model: "sonnet".into(),
            env: JobEnv::Inherit,
            idle_minutes: 15,
        }
    }

    #[test]
    fn the_list_is_live_and_past_chats_newest_first_and_an_unseen_reply_is_unread() {
        let mut work = crate::tests::info(9);
        work.status.since_ms = 99;
        let sessions = vec![
            chat(1, 10, AgentState::ReviewReady, false),
            chat(2, 30, AgentState::ReviewReady, true),
            work,
        ];
        let past = vec![past("a", 20, true, None), past("b", 40, false, None)];
        let got = rows(&sessions, &past);
        let titles: Vec<&str> = got.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, ["chat 2", "about a", "chat 1"]);
        assert!(got[2].unread && !got[0].unread);
        assert_eq!(got[1].past.as_deref(), Some("a"));
        assert_eq!(
            model_of(&["claude".into(), "--model".into(), "opus".into()]).as_deref(),
            Some("opus")
        );
    }

    /// An ended chat keeps its unread mark and says it idled; one that ran on
    /// another account says why ↩ can't start it again (backlog #498).
    #[test]
    fn an_ended_chat_keeps_its_mark_and_says_why_it_cant_come_back() {
        let mut idled = past("a", 20, true, None);
        idled.unread = true;
        idled.idled = true;
        let mut barred = past("b", 10, true, None);
        barred.cannot = Some("it ran on account /k/p.env".into());
        let mut page = Page {
            past: Some(vec![idled, barred]),
            settings: Some(settings()),
            ..Page::default()
        };
        let got = rows(&[], page.past.as_deref().unwrap());
        assert!(got[0].unread && got[0].idled && got[0].cannot.is_none());
        assert_eq!(
            page.keys(b"\r", &[], &[], &TimeZone::UTC),
            [Do::Resume("a".into())]
        );
        page.starting = false;
        assert_eq!(
            page.keys(b"j\r", &[], &[], &TimeZone::UTC),
            [Do::Say(
                "can't start it again: it ran on account /k/p.env".into()
            )]
        );
        assert!(!page.starting);
    }

    /// An ended chat's row says where it moved (backlog #505): with the session
    /// while it runs, and only the repo once it's gone (session 0, never "#0").
    #[test]
    fn an_ended_chat_says_where_it_moved_and_a_gone_session_has_no_number() {
        let moved = |session| valkyrie_proto::Moved {
            session,
            cwd: "/h/repos/valkyrie".into(),
        };
        let mut running = past("a", 20, true, None);
        running.moved_to = vec![moved(3), moved(14)];
        let mut gone = past("b", 10, true, None);
        gone.moved_to = vec![moved(0)];
        let got = rows(&[], &[running, gone]);
        assert_eq!(got[0].line, "moved to valkyrie · session 14");
        assert_eq!(got[1].line, "moved to valkyrie");
        assert!(!got[1].line.contains('#') && !got[1].line.contains('0'));
    }

    /// The selected ended chat lists every move, newest first, in the web
    /// card's words (backlog #511); one not selected keeps its single line,
    /// and ↩ still starts it again.
    #[test]
    fn the_selected_ended_chat_lists_every_move() {
        let moved = |session, repo: &str| valkyrie_proto::Moved {
            session,
            cwd: format!("/h/repos/{repo}").into(),
        };
        let mut a = past("a", 20, true, None);
        a.moved_to = vec![moved(0, "trips"), moved(14, "valkyrie")];
        let mut b = past("b", 10, true, None);
        b.moved_to = vec![moved(5, "other")];
        let mut page = Page {
            past: Some(vec![a, b]),
            ..Page::default()
        };
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        term.draw(|f| page.draw(f, &[], &[], 30, &TimeZone::UTC, &crate::theme::DRACULA))
            .unwrap();
        let buf = term.backend().buffer();
        let rows: Vec<String> = (0..24)
            .map(|y| (0..100).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        let at = |want: &str| rows.iter().position(|r| r.contains(want));
        let newest = at("Moved to valkyrie · session 14").expect("newest move");
        let oldest = at("Moved to trips").expect("gone move");
        assert!(newest < oldest, "{rows:#?}");
        assert!(!rows[oldest].contains("session"), "{rows:#?}");
        assert!(at("Moved to other").is_none(), "{rows:#?}");
        assert!(at("moved to other · session 5").is_some(), "{rows:#?}");
        assert_eq!(
            page.keys(b"\r", &[], &[], &TimeZone::UTC),
            [Do::Resume("a".into())]
        );
    }

    #[test]
    fn days_head_the_rows() {
        let tz = TimeZone::UTC;
        let day = 86_400_000;
        let now = 100 * day + 3_600_000;
        assert_eq!(group(now - 1000, now, &tz), "Today");
        assert_eq!(group(now - day, now, &tz), "Yesterday");
        assert_eq!(group(now - 3 * day, now, &tz), "This week");
        assert_eq!(group(now - 30 * day, now, &tz), "Older");
    }

    #[test]
    fn keys_start_open_resume_and_search() {
        let mut page = Page {
            past: Some(vec![past("a", 5, true, None)]),
            settings: Some(settings()),
            ..Page::default()
        };
        let sessions = vec![chat(1, 10, AgentState::ReviewReady, false)];
        assert_eq!(
            page.keys(b"\r", &sessions, &[], &TimeZone::UTC),
            [Do::Attach(1)]
        );
        assert_eq!(
            page.keys(b"j\r", &sessions, &[], &TimeZone::UTC),
            [Do::Resume("a".into())]
        );
        // A second ↩ waits on the first.
        assert!(page.keys(b"\r", &sessions, &[], &TimeZone::UTC).is_empty());
        page.starting = false;

        // `n`: the first message, tab to the next model, ↩ starts.
        assert!(page.keys(b"n", &sessions, &[], &TimeZone::UTC).is_empty());
        assert!(page.typing());
        assert_eq!(
            page.keys(b"what's up\t\r", &sessions, &[], &TimeZone::UTC),
            [Do::Start {
                text: "what's up".into(),
                model: Some("opus".into())
            }]
        );
        page.ask = None;
        page.starting = false;

        // `/` types a search; ↩ asks for it; esc goes back to the list, then out.
        assert_eq!(
            page.keys(b"/mail\r", &sessions, &[], &TimeZone::UTC),
            [Do::Search("mail".into())]
        );
        assert!(page.at_list());
        assert!(
            page.keys(b"\x1b", &sessions, &[], &TimeZone::UTC)
                .is_empty()
        );
        assert_eq!(
            page.keys(b"\x1b", &sessions, &[], &TimeZone::UTC),
            [Do::Close]
        );
    }

    #[test]
    fn the_settings_dialog_says_the_settings_and_an_empty_account_inherits() {
        let mut page = Page {
            past: Some(Vec::new()),
            settings: Some(settings()),
            ..Page::default()
        };
        assert!(page.keys(b",", &[], &[], &TimeZone::UTC).is_empty());
        // To the agent: one to the right; then the model, cleared, then the account.
        let mut keys = b"\t ".to_vec();
        keys.extend(b"\t\x15gpt-5\t/home/u/.chat.env\t\x150\r");
        let got = page.keys(&keys, &[], &[], &TimeZone::UTC);
        assert_eq!(
            got,
            [Do::Save(
                ChatSettings {
                    folder: "/home/u/assistant".into(),
                    agent: "codex".into(),
                    model: "gpt-5".into(),
                    env: JobEnv::File("/home/u/.chat.env".into()),
                    idle_minutes: 0,
                },
                None
            )]
        );
        page.refused("the chat account's env file can't be used".into());
        assert!(page.typing());
        page.saved(settings());
        assert!(page.at_list());
        assert!(page.form.is_none());
        let mut f = Form::new(&settings(), &[], None);
        assert_eq!(f.settings().unwrap().env, JobEnv::Inherit);
        assert_eq!(f.settings().unwrap().idle_minutes, 15);
        f.idle = LineEdit::new("soon".to_owned());
        assert!(f.settings().is_err(), "minutes are a number");
    }
}
