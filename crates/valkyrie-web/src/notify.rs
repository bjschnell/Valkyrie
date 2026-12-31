//! When to buzz the phone. The server watches the daemon's queue. A session that
//! starts needing you (or stops on a failure) becomes pending. Once you're away it
//! is pushed, once, to every subscribed device. A turn that just finished never
//! is: it's on the board when you look, and a buzz for each one buried the pushes
//! that needed you (backlog #361). "Away" means:
//! - no keypress in Valkyrie for `AWAY`: into a session, or on the TUI's own
//!   screens (the daemon's presence, which the TUI keeps fresh);
//! - no web app is on screen (an app on screen shows the inbox itself, and anything
//!   it showed counts as seen);
//! - the item has been waiting `GRACE` (a desk that answers at once never pushes).
//!
//! A supervisor's flag (ADR-0019 §5) names its reason, and one still unseen an
//! hour after its push pushes once more.
//!
//! What was pushed and then dealt with at the desk is closed on the phone with the
//! next push (`Note::clear`): a push can't be silent (iOS revokes those), so the
//! next one carries it.
//!
//! An unattended run's report (backlog #450) is another matter: its job said
//! whether to push (always, on failure, never), so it goes at once, away or
//! not, as a `valk notify` does. Only a failed one that waits (#527), its
//! job's latest failure, counts on the badge, until it's read or a later run
//! of its job ends.
//!
//! A job an agent proposed (backlog #522) is something you asked for, often from
//! the phone: it pushes at once as a request, unless a web app is on screen,
//! and counts on the badge until it's answered, which closes it on the phone.
//!
//! A chat's reply (backlog #530) pushes by the same away rule, once per turn, and
//! is closed once it's read. It waits on nobody, so it's never on the badge.
//!
//! A disk that starts running low (backlog #542) pushes at once too, unless a
//! web app is on screen, and counts as one on the badge, as the app's one row,
//! until every disk has room again. One already low at the start only counts.
//! The daemon's toast for it (`Notice::disk`) says the same, so it isn't pushed.
//!
//! The same rules run for each other host this server follows (`relay`, backlog
//! #456): its notes say which machine (`Note::on_host`), and the badge counts
//! every host's waiting items.

use crate::App;
use crate::auth::Subscription;
use crate::push::{MAX_PAYLOAD, Outcome, Refused, Unreached, Urgency};
use crate::resend;
use anyhow::Result;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use valkyrie_proto::client::{Client, DaemonInfo};
use valkyrie_proto::disk::bytes;
use valkyrie_proto::{
    AgentState, AskKind, ChatReply, ClientBuild, Decision, Item, ItemStatus, JobProposal,
    LaunchOffer, LowDisk, NoticeSound, QueueItem, RunReport, ServerMsg, SessionId,
};

/// How long without a keypress before you count as away: long enough to read a
/// diff or a plan at the desk without the phone starting to collect pushes.
const AWAY_MS: u64 = 180_000;
/// How long an item waits before it may push.
const GRACE_MS: u64 = 20_000;
/// How long a pushed flag may go unseen before it pushes once more.
const REMIND_MS: u64 = 3_600_000;
/// How long a disk must have had room before running low is news again: a
/// restarted daemon says it has no low disk until it has looked, and one at the
/// limit crosses it with every build.
const DISK_REARM_MS: u64 = 600_000;
/// How often pending items are checked against the above.
const TICK: Duration = Duration::from_secs(5);
/// How long a push service keeps an undelivered message: a prompt still matters
/// later, the rest mostly don't.
const TTL_ASK: Duration = Duration::from_secs(12 * 3600);
const TTL_DONE: Duration = Duration::from_secs(3600);

/// What the service worker gets; it shows `title` and `body` and opens `session`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Note {
    pub title: String,
    pub body: String,
    pub session: Option<SessionId>,
    pub seq: u64,
    /// Notifications with one tag replace each other: one per session.
    pub tag: String,
    /// Everything waiting on you, as the open app counts it (#251), for the app
    /// icon's badge.
    pub badge: usize,
    #[serde(skip)]
    pub urgency: Urgency,
    /// Nothing better to say than "bell": the screen's last line says more.
    #[serde(skip)]
    pub from_screen: bool,
    /// Tags of earlier pushes dealt with since: the service worker closes them
    /// before showing this one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub clear: Vec<String>,
    /// Where a tap opens, when it isn't `session`'s page (a report's).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl Note {
    /// This note as one from host `host`: its title says so, its
    /// tags (its own and those it closes) are that host's, so they never close or
    /// replace home's, and a tap opens that host's session, or its report's page
    /// (`#/report/7@box`, backlog #503), or its chat (backlog #530). A notice opens the Inbox.
    pub fn on_host(mut self, host: &str) -> Note {
        self.title = format!("{} · on {host}", self.title);
        self.tag = format!("{}@{host}", self.tag);
        for t in &mut self.clear {
            *t = format!("{t}@{host}");
        }
        self.url = Some(match (self.session, self.url.take()) {
            (Some(id), _) => format!("/#/s/{id}@{host}"),
            (None, Some(page))
                if page.starts_with("/#/report/") || page.starts_with("/#/chat/") =>
            {
                format!("{page}@{host}")
            }
            _ => "/".into(),
        });
        // Nobody reads its screen from here (a watch link can't).
        self.from_screen = false;
        self
    }

    /// How long the push is worth delivering.
    pub(crate) fn ttl(&self) -> Duration {
        match self.urgency {
            Urgency::High => TTL_ASK,
            Urgency::Normal => TTL_DONE,
        }
    }

    pub fn payload(&self) -> Vec<u8> {
        let mut note = self.clone();
        loop {
            let bytes = serde_json::to_vec(&note).unwrap_or_default();
            if bytes.len() <= MAX_PAYLOAD || note.body.is_empty() {
                return bytes;
            }
            let keep = note.body.chars().count() / 2;
            note.body = note.body.chars().take(keep).collect::<String>() + "…";
        }
    }
}

struct Pending {
    item: QueueItem,
    since_ms: u64,
}

/// The decisions, apart from any I/O.
#[derive(Default)]
pub struct Watch {
    /// The latest transition looked at, per session: each is pushed at most once.
    handled: HashMap<SessionId, u64>,
    pending: HashMap<SessionId, Pending>,
    queue_len: usize,
    /// Moves in the Inbox (backlog #359).
    moves_len: usize,
    /// The rest of what waits on you, as the app's attention queue counts it
    /// (#251): decisions to review, and the backlog's records (see `records`).
    proposals_len: usize,
    records_len: usize,
    started: bool,
    /// Decisions waiting on review, by (project, id, updated): each is news once.
    decisions_known: std::collections::HashSet<(std::path::PathBuf, u32, u64)>,
    /// New ones since the last push about them, and when the first arrived.
    decisions_new: Vec<((std::path::PathBuf, u32, u64), String)>,
    decisions_since: u64,
    decisions_started: bool,
    /// Flags pushed and not seen yet, with when they push again: once each.
    reminders: HashMap<SessionId, (QueueItem, u64)>,
    /// Launch offers seen, by id: each is news once.
    launches_known: std::collections::HashSet<u64>,
    /// New ones not pushed yet, and when each arrived.
    launches_new: Vec<(LaunchOffer, u64)>,
    launches_started: bool,
    /// What's on the phone now: each session's pushed transition, the ready items
    /// pushed, and whether decisions were. Once dealt with, its tag is closed.
    shown: HashMap<SessionId, u64>,
    launches_shown: std::collections::HashSet<u32>,
    decisions_shown: bool,
    /// Tags to close with the next push.
    closing: Vec<String>,
    /// Reports seen, by id: each is news once (backlog #450).
    reports_known: std::collections::HashSet<u64>,
    /// Reports pushed and not read yet: read, they're closed on the phone.
    reports_shown: std::collections::HashSet<u64>,
    reports_started: bool,
    /// Job proposals seen, by id: each is news once (backlog #522).
    jobs_known: std::collections::HashSet<u64>,
    /// Pushed and not answered yet: answered, they're closed on the phone.
    jobs_shown: std::collections::HashSet<u64>,
    jobs_started: bool,
    jobs_len: usize,
    /// Failed runs waiting in Needs you (backlog #527).
    failed_len: usize,
    /// Chats' unread replies seen, by chat (backlog #530): each turn is news once.
    replies_known: HashMap<String, u64>,
    /// New ones not pushed yet, and when each arrived.
    replies_new: Vec<(ChatReply, u64)>,
    /// Pushed and not read yet: read, they're closed on the phone.
    replies_shown: HashMap<String, u64>,
    replies_started: bool,
    /// Disks that ran low, by path (backlog #542): `None` while low, else since
    /// when each has had room.
    disks_known: HashMap<std::path::PathBuf, Option<u64>>,
    disks_started: bool,
    disk_low: bool,
    /// Whether agents wait for memory (backlog #593): one row in the app, so one
    /// on the badge. Never a push: they go by themselves.
    memory_low: bool,
    disk_shown: bool,
}

impl Watch {
    /// Takes in one of a daemon's pushes, home's or a followed host's (`relay`),
    /// or the desktop app's (backlog #647), so all watch the same things (backlog
    /// #524): what to send at once. The badge may have changed either way. The
    /// only way in from outside: a new kind handled here reaches them all.
    pub fn take(&mut self, msg: &ServerMsg, visible: bool, now_ms: u64) -> Vec<Note> {
        match msg {
            ServerMsg::Queue {
                items,
                moves,
                replies,
            } => {
                self.queue(items, visible, now_ms);
                self.replies(replies, visible, now_ms);
                // A move counts on the badge, never as a push (#359).
                self.moves(valkyrie_proto::Move::count(moves));
            }
            ServerMsg::Proposals { items } => self.proposals(items, visible, now_ms),
            ServerMsg::Items { items, launches } => {
                self.records(items);
                self.launches(launches, visible, now_ms);
            }
            ServerMsg::Reports { items } => return self.reports(items),
            ServerMsg::Jobs { proposals, .. } => return self.job_proposals(proposals, visible),
            ServerMsg::Disk { low } => {
                return self.disks(low, visible, now_ms).into_iter().collect();
            }
            ServerMsg::Memory { low } => self.memory_low = low.is_some(),
            // `Disk` says it too.
            ServerMsg::Notice { disk: true, .. } => {}
            ServerMsg::Notice { text, sound, .. } => {
                return vec![self.notice(text, *sound, now_ms)];
            }
            _ => {}
        }
        Vec::new()
    }

    /// The tags of pushes dealt with since the last one, which the next closes.
    pub(crate) fn closing(&self) -> &[String] {
        &self.closing
    }

    /// The push for a `valk notify`. Always sent, even with the app open: nothing in
    /// the app shows a notice. Its tag is its own, so notices don't replace each
    /// other; asking for you is urgent.
    fn notice(&mut self, text: &str, sound: Option<NoticeSound>, now_ms: u64) -> Note {
        Note {
            title: "Valkyrie".into(),
            body: text.into(),
            session: None,
            seq: 0,
            tag: format!("notice-{now_ms}"),
            badge: self.badge(),
            urgency: if sound == Some(NoticeSound::Request) {
                Urgency::High
            } else {
                Urgency::Normal
            },
            from_screen: false,
            clear: std::mem::take(&mut self.closing),
            url: None,
        }
    }

    /// A new queue from the daemon. `visible`: a web app is on screen.
    fn queue(&mut self, items: &[QueueItem], visible: bool, now_ms: u64) {
        // A step the quota holds waits for its reset, not for you (backlog #306).
        self.queue_len = items.iter().filter(|i| !step_held(i)).count();
        // Gone from the queue, or moved on: nothing to push for it.
        self.pending.retain(|id, p| {
            items
                .iter()
                .any(|i| i.session == *id && i.status.seq == p.item.status.seq)
        });
        // Seen, moved on or gone: no reminder.
        self.reminders.retain(|id, (r, _)| {
            items.iter().any(|i| {
                i.session == *id
                    && i.status.seq == r.status.seq
                    && !i.status.seen
                    && i.flag.is_some()
            })
        });
        // Pushed, then answered or moved on: close it on the phone.
        let closing = &mut self.closing;
        self.shown.retain(|id, seq| {
            let still = items
                .iter()
                .any(|i| i.session == *id && i.status.seq == *seq);
            if !still {
                closing.push(format!("s{id}"));
            }
            still
        });
        for item in items {
            let seq = item.status.seq;
            // Not news until the quota resets, and then it is.
            if step_held(item) {
                self.pending.remove(&item.session);
                self.reminders.remove(&item.session);
                self.handled.remove(&item.session);
                continue;
            }
            if self.handled.insert(item.session, seq) == Some(seq) {
                // The same transition, filled in since (a flag's step): push that.
                if let Some(p) = self.pending.get_mut(&item.session) {
                    p.item = item.clone();
                }
                if let Some((r, _)) = self.reminders.get_mut(&item.session) {
                    *r = item.clone();
                }
                continue;
            }
            // What was already waiting when the server started isn't news.
            if self.started && !visible && worth_a_push(item) {
                tracing::debug!(session = item.session, seq, "pending a push");
                self.pending.insert(
                    item.session,
                    Pending {
                        item: item.clone(),
                        since_ms: now_ms,
                    },
                );
            }
        }
        self.started = true;
    }

    /// Chats' unread replies (backlog #530): a new one is pending, as a session
    /// that needs you is. One read, or that the chat went on from, since its push
    /// is closed with the next push.
    fn replies(&mut self, items: &[ChatReply], visible: bool, now_ms: u64) {
        let still = |key: &str, seq: u64| items.iter().any(|r| r.key == key && r.seq == seq);
        self.replies_new.retain(|(r, _)| still(&r.key, r.seq));
        let closing = &mut self.closing;
        self.replies_shown.retain(|key, seq| {
            let unread = still(key, *seq);
            if !unread {
                closing.push(format!("chat-{key}"));
            }
            unread
        });
        for r in items {
            if self.replies_known.get(&r.key) == Some(&r.seq) {
                // The same turn, its summary filled in since: push that.
                if let Some((p, _)) = self.replies_new.iter_mut().find(|(p, _)| p.key == r.key) {
                    *p = r.clone();
                }
                continue;
            }
            self.replies_known.insert(r.key.clone(), r.seq);
            // What was already unread when the server started isn't news.
            if self.replies_started && !visible {
                self.replies_new.push((r.clone(), now_ms));
            }
        }
        self.replies_known
            .retain(|key, _| items.iter().any(|r| r.key == *key));
        self.replies_started = true;
    }

    /// The reports of unattended runs (backlog #450): a new unread one pushes at
    /// once if its job's policy says so. One read since its push is closed with
    /// the next push. What was there when the server started isn't news.
    fn reports(&mut self, items: &[RunReport]) -> Vec<Note> {
        self.failed_len = items.iter().filter(|r| waits(r)).count();
        let closing = &mut self.closing;
        self.reports_shown.retain(|id| {
            let unread = items.iter().any(|r| r.id == *id && !r.read);
            if !unread {
                closing.push(format!("report-{id}"));
            }
            unread
        });
        let mut notes = Vec::new();
        for r in items.iter().rev() {
            if !self.reports_known.insert(r.id) || !self.reports_started {
                continue;
            }
            if r.read || !r.push.pushes(r.ok) {
                continue;
            }
            self.reports_shown.insert(r.id);
            notes.push(report_note(r, self.badge()));
        }
        self.reports_known
            .retain(|id| items.iter().any(|r| r.id == *id));
        self.reports_started = true;
        if let Some(first) = notes.first_mut() {
            first.clear = std::mem::take(&mut self.closing);
        }
        notes
    }

    /// The jobs agents proposed (backlog #522): a new one pushes at once, as a
    /// request, unless the app is on screen to show it. Each counts on the
    /// badge; one answered since its push is closed with the next push. What
    /// was there when the server started isn't news.
    fn job_proposals(&mut self, items: &[JobProposal], visible: bool) -> Vec<Note> {
        self.jobs_len = items.len();
        let closing = &mut self.closing;
        self.jobs_shown.retain(|id| {
            let still = items.iter().any(|p| p.id == *id);
            if !still {
                closing.push(format!("job-{id}"));
            }
            still
        });
        let mut notes = Vec::new();
        for p in items {
            if !self.jobs_known.insert(p.id) || !self.jobs_started || visible {
                continue;
            }
            self.jobs_shown.insert(p.id);
            let what = if p.was.is_some() {
                format!("A change to the job {}", p.job.name)
            } else {
                format!("A new job: {}", p.job.name)
            };
            let from = match &p.session_name {
                Some(s) => format!("{} in {s}", p.by),
                None => p.by.clone(),
            };
            notes.push(Note {
                title: format!("{what}, to approve"),
                body: format!("{} · from {from}", p.job.cron),
                session: None,
                seq: 0,
                tag: format!("job-{}", p.id),
                badge: self.badge(),
                urgency: Urgency::High,
                from_screen: false,
                clear: Vec::new(),
                url: Some("/#/".into()),
            });
        }
        self.jobs_known
            .retain(|id| items.iter().any(|p| p.id == *id));
        self.jobs_started = true;
        if let Some(first) = notes.first_mut() {
            first.clear = std::mem::take(&mut self.closing);
        }
        notes
    }

    /// The disks running low (backlog #542): one that just started pushes at once,
    /// unless the app is on screen to show it. All of them are one row in the
    /// app, so one on the badge and one push, closed once every disk has room.
    fn disks(&mut self, low: &[LowDisk], visible: bool, now_ms: u64) -> Option<Note> {
        self.disk_low = !low.is_empty();
        if !self.disk_low && std::mem::take(&mut self.disk_shown) {
            self.closing.push("disk".into());
        } else if self.disk_low && self.closing.iter().any(|t| t == "disk") {
            // Low again before anything closed it on the phone: it still holds.
            self.closing.retain(|t| t != "disk");
            self.disk_shown = true;
        }
        for (path, room_since) in &mut self.disks_known {
            if !low.iter().any(|d| d.path == *path) {
                room_since.get_or_insert(now_ms);
            }
        }
        self.disks_known
            .retain(|_, since| since.is_none_or(|at| now_ms.saturating_sub(at) < DISK_REARM_MS));
        let mut news = false;
        for d in low {
            news |= self.disks_known.insert(d.path.clone(), None).is_none();
        }
        if !std::mem::replace(&mut self.disks_started, true) || !news || visible {
            return None;
        }
        self.disk_shown = true;
        let lines: Vec<String> = low
            .iter()
            .map(|d| {
                format!(
                    "{} free of {} under {}",
                    bytes(d.free),
                    bytes(d.total),
                    d.path.display()
                )
            })
            .collect();
        Some(Note {
            title: "Disk low".into(),
            body: lines.join(" · "),
            session: None,
            seq: 0,
            tag: "disk".into(),
            badge: self.badge(),
            urgency: Urgency::High,
            from_screen: false,
            clear: std::mem::take(&mut self.closing),
            url: Some("/#/".into()),
        })
    }

    /// How many moves the Inbox lists: counted on the badge, never pushed, since
    /// becoming your move is no news on its own (doc 14, backlog #359).
    fn moves(&mut self, n: usize) {
        self.moves_len = n;
    }

    /// The decisions waiting on review: new ones are pending, as
    /// sessions are, so you hear about them once you're away.
    fn proposals(&mut self, items: &[Decision], visible: bool, now_ms: u64) {
        let keys: std::collections::HashSet<_> = items
            .iter()
            .map(|d| (d.project.clone(), d.id, d.updated))
            .collect();
        // Reviewed meanwhile: no longer news. First, so a new one arriving in the
        // same push starts its own grace.
        self.decisions_new.retain(|(key, _)| keys.contains(key));
        for d in items {
            let key = (d.project.clone(), d.id, d.updated);
            if self.decisions_known.contains(&key) || !self.decisions_started || visible {
                continue;
            }
            if self.decisions_new.is_empty() {
                self.decisions_since = now_ms;
            }
            self.decisions_new.push((key, d.title.clone()));
        }
        if items.is_empty() && std::mem::take(&mut self.decisions_shown) {
            self.closing.push("decisions".into());
        }
        self.proposals_len = items.len();
        self.decisions_known = keys;
        self.decisions_started = true;
    }

    /// The ready items the supervisor offers to start: a new one is
    /// news once, after the same grace, so one you start or leave at once, or that
    /// the next look replaces, stays quiet.
    fn launches(&mut self, offers: &[LaunchOffer], visible: bool, now_ms: u64) {
        // One the quota holds isn't news until that resets (backlog #306).
        let ids: std::collections::HashSet<u64> = offers
            .iter()
            .filter(|o| o.held.is_none())
            .map(|o| o.id)
            .collect();
        self.launches_new.retain(|(o, _)| ids.contains(&o.id));
        let closing = &mut self.closing;
        self.launches_shown.retain(|item| {
            let still = offers.iter().any(|o| o.item == *item);
            if !still {
                closing.push(format!("launch-{item}"));
            }
            still
        });
        for o in offers {
            if o.held.is_some()
                || self.launches_known.contains(&o.id)
                || !self.launches_started
                || visible
            {
                continue;
            }
            self.launches_new.push((o.clone(), now_ms));
        }
        self.launches_known = ids;
        self.launches_started = true;
    }

    /// The backlog's share of what waits on you, as the app counts it (#251): each
    /// item agents filed that nobody kept or dropped. Not the ready items offered
    /// to start: nothing is blocked on them (#687).
    fn records(&mut self, items: &[Item]) {
        self.records_len = items
            .iter()
            .filter(|i| i.status == ItemStatus::Proposed && !i.agent_filed())
            .count();
    }

    /// The app icon's badge: how many wait on you, as the open app counts them.
    pub(crate) fn badge(&self) -> usize {
        self.queue_len
            + self.moves_len
            + self.proposals_len
            + self.records_len
            + self.jobs_len
            + self.failed_len
            + usize::from(self.disk_low)
            + usize::from(self.memory_low)
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
            || !self.decisions_new.is_empty()
            || !self.reminders.is_empty()
            || !self.launches_new.is_empty()
            || !self.replies_new.is_empty()
    }

    /// What to push now. `last_input_ms`: the latest keypress into any session.
    pub fn due(&mut self, now_ms: u64, last_input_ms: u64, visible: bool) -> Vec<Note> {
        if visible {
            // On screen in the app's inbox: seen.
            self.pending.clear();
            self.decisions_new.clear();
            self.launches_new.clear();
            self.replies_new.clear();
            return Vec::new();
        }
        if now_ms.saturating_sub(last_input_ms) < AWAY_MS {
            return Vec::new();
        }
        let ready: Vec<SessionId> = self
            .pending
            .iter()
            .filter(|(_, p)| now_ms.saturating_sub(p.since_ms) >= GRACE_MS)
            .map(|(id, _)| *id)
            .collect();
        let badge = self.badge();
        let mut notes: Vec<Note> = Vec::new();
        for p in ready.iter().filter_map(|id| self.pending.remove(id)) {
            if p.item.flag.is_some() {
                self.reminders
                    .insert(p.item.session, (p.item.clone(), now_ms + REMIND_MS));
            }
            self.shown.insert(p.item.session, p.item.status.seq);
            notes.push(note(&p.item, badge));
        }
        // Flags pushed an hour ago and still unseen: once more, then not again.
        let again: Vec<SessionId> = self
            .reminders
            .iter()
            .filter(|(_, (_, at))| now_ms >= *at)
            .map(|(id, _)| *id)
            .collect();
        for id in again {
            if let Some((item, _)) = self.reminders.remove(&id) {
                let mut n = note(&item, badge);
                n.title = format!("Still waiting: {}", n.title);
                notes.push(n);
            }
        }
        notes.sort_by_key(|n| n.session);
        let (ripe, young): (Vec<_>, Vec<_>) = std::mem::take(&mut self.replies_new)
            .into_iter()
            .partition(|(_, at)| now_ms.saturating_sub(*at) >= GRACE_MS);
        self.replies_new = young;
        for (r, _) in ripe {
            self.replies_shown.insert(r.key.clone(), r.seq);
            notes.push(Note {
                title: format!("{} · replied", r.name),
                body: r.text.clone(),
                session: None,
                seq: r.seq,
                tag: format!("chat-{}", r.key),
                badge,
                urgency: Urgency::Normal,
                from_screen: false,
                clear: Vec::new(),
                // By its history key: the chat may have ended by the tap.
                url: Some(format!("/#/chat/p/{}", r.key)),
            });
        }
        let (ripe, young): (Vec<_>, Vec<_>) = std::mem::take(&mut self.launches_new)
            .into_iter()
            .partition(|(_, at)| now_ms.saturating_sub(*at) >= GRACE_MS);
        self.launches_new = young;
        for (o, _) in ripe {
            self.launches_shown.insert(o.item);
            notes.push(Note {
                title: format!("Ready to start: #{} {}", o.number, o.title),
                body: o.why.clone(),
                session: None,
                seq: 0,
                tag: format!("launch-{}", o.item),
                badge: self.badge(),
                urgency: Urgency::Normal,
                from_screen: false,
                clear: Vec::new(),
                url: None,
            });
        }
        if !self.decisions_new.is_empty() && now_ms.saturating_sub(self.decisions_since) >= GRACE_MS
        {
            let titles: Vec<String> = std::mem::take(&mut self.decisions_new)
                .into_iter()
                .map(|(_, title)| title)
                .collect();
            self.decisions_shown = true;
            notes.push(Note {
                title: match titles.len() {
                    1 => "A decision to review".into(),
                    n => format!("{n} decisions to review"),
                },
                body: titles.join(" · "),
                session: None,
                seq: 0,
                tag: "decisions".into(),
                badge: self.badge(),
                urgency: Urgency::Normal,
                from_screen: false,
                clear: Vec::new(),
                url: None,
            });
        }
        // What was dealt with since the last push rides on each of these: any one
        // that arrives closes it.
        if !notes.is_empty() {
            let clear = std::mem::take(&mut self.closing);
            // Not another of these: it would go with the old one it replaces.
            let tags: Vec<String> = notes.iter().map(|n| n.tag.clone()).collect();
            for n in &mut notes {
                n.clear = clear
                    .iter()
                    .filter(|t| **t == n.tag || !tags.contains(t))
                    .cloned()
                    .collect();
            }
        }
        notes
    }
}

/// Whether the step offered on `item` waits for the plan's quota.
fn step_held(item: &QueueItem) -> bool {
    let step = item.flag.as_ref().and_then(|f| f.step.as_ref());
    step.is_some_and(|s| s.held.is_some())
}

/// Needing you always is; stopping on a failure is only if you didn't watch it. A
/// finished turn never is (backlog #361).
fn worth_a_push(item: &QueueItem) -> bool {
    let s = &item.status;
    match s.state {
        AgentState::NeedsInput => !(s.seen && s.ask == Some(AskKind::Bell)),
        AgentState::Blocked => !s.seen,
        _ => false,
    }
}

/// Whether a report waits in Needs you (#527), as the app counts it.
fn waits(r: &RunReport) -> bool {
    r.waiting && !r.read && !r.ok
}

/// A report's push: its job and outcome, then the run's first line. A failure
/// is urgent; nothing is waiting on an answer either way.
fn report_note(r: &RunReport, badge: usize) -> Note {
    let outcome = match (&r.why, r.ok) {
        (_, true) => "done".to_owned(),
        (Some(why), false) => why.clone(),
        (None, false) => "failed".to_owned(),
    };
    Note {
        title: format!("{} · {outcome}", r.job),
        body: r.headline(),
        session: None,
        seq: 0,
        tag: format!("report-{}", r.id),
        badge,
        urgency: if r.ok { Urgency::Normal } else { Urgency::High },
        from_screen: false,
        clear: Vec::new(),
        url: Some(format!("/#/report/{}", r.id)),
    }
}

fn note(item: &QueueItem, badge: usize) -> Note {
    let s = &item.status;
    let what = match (s.state, s.ask) {
        (AgentState::NeedsInput, Some(AskKind::Permission)) => "wants permission",
        (AgentState::NeedsInput, Some(AskKind::Question)) => "has a question",
        (AgentState::NeedsInput, _) => "needs you",
        (AgentState::Blocked, _) => "stopped",
        _ => "done",
    };
    let agent = match s.agent.as_str() {
        "claude" => "Claude",
        "codex" => "Codex",
        "pi" => "Pi",
        "copilot" => "Copilot",
        _ => "",
    };
    // A supervisor's flag names its reason, and what it offers to do about it.
    if let Some(flag) = &item.flag {
        let body = match &flag.step {
            Some(step) => format!("Offers: {} ({})", step.action.label(), step.why),
            None => String::new(),
        };
        return Note {
            title: format!("{} · {}", item.name, flag.reason),
            body,
            session: Some(item.session),
            seq: s.seq,
            tag: format!("s{}", item.session),
            badge,
            urgency: Urgency::Normal,
            from_screen: false,
            clear: Vec::new(),
            url: None,
        };
    }
    Note {
        title: if agent.is_empty() {
            format!("{} · {what}", item.name)
        } else {
            format!("{} · {agent} {what}", item.name)
        },
        body: s.summary.clone().unwrap_or_default(),
        session: Some(item.session),
        seq: s.seq,
        tag: format!("s{}", item.session),
        badge,
        urgency: if s.state == AgentState::NeedsInput {
            Urgency::High
        } else {
            Urgency::Normal
        },
        from_screen: s.summary.is_none() || matches!(s.ask, Some(AskKind::Bell | AskKind::Screen)),
        clear: Vec::new(),
        url: None,
    }
}

/// The last line with words on it, for a notification's body.
/// A screen's last line with something on it: what a notification says when
/// the agent gave nothing better (`Note::from_screen`).
pub fn last_line(screen: &str) -> Option<String> {
    let line = screen
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| l.chars().any(char::is_alphanumeric))?;
    Some(if line.chars().count() > 160 {
        line.chars().take(160).collect::<String>() + "…"
    } else {
        line.to_owned()
    })
}

/// Watches the daemon for as long as the server runs, reconnecting after an
/// upgrade or restart.
pub(crate) async fn run(app: Arc<App>) {
    let mut watch = Watch::default();
    let mut daemon = None;
    loop {
        if let Err(e) = watch_daemon(&app, &mut watch, &mut daemon).await {
            tracing::debug!("queue watch: {e:#}");
        }
        // Whatever takes the socket next has to say it's a development daemon again.
        app.set_dev(false);
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

async fn watch_daemon(
    app: &Arc<App>,
    watch: &mut Watch,
    daemon: &mut Option<DaemonInfo>,
) -> Result<()> {
    let (client, mut pushes) = Client::connect(&app.socket).await?;
    let info = client.hello_as(ClientBuild::this("web")).await?;
    app.set_dev(info.dev);
    // Another protocol is only followed to the daemon's own binary: this one,
    // unreplaced, would just fail to start against it.
    let upgraded = daemon
        .as_ref()
        .is_some_and(|before| info.upgraded_from(before))
        || (info.protocol != valkyrie_proto::PROTOCOL && info.follow(None).is_some());
    *daemon = Some(info.clone());
    if upgraded {
        *app.upgraded_to.lock().unwrap() = Some(info);
        app.upgraded.notify_one();
    }
    client.watch_queue().await?;
    // Relays notices as pushes without being counted as someone who sees them. An
    // older daemon doesn't know them, and the queue still works.
    let _ = client.watch_notices(false).await;
    let mut tick = tokio::time::interval(TICK);
    loop {
        tokio::select! {
            msg = pushes.recv() => match msg {
                Some(msg) => {
                    for mut note in watch.take(&msg, app.visible(), now_ms()) {
                        note.badge = app.badge_total(None, watch.badge());
                        let d = resend::push(app, &note).await;
                        tracing::info!(tag = note.tag, sent = d.sent, of = d.subscribed, "pushed");
                    }
                    app.resend.lock().unwrap().dealt_with(watch.closing());
                    app.badge_total(None, watch.badge());
                }
                None => anyhow::bail!("daemon connection closed"),
            },
            _ = tick.tick() => {
                if !watch.has_pending() {
                    continue;
                }
                // Your last keystroke, into a session or on a TUI's own screens.
                let last_input = client.presence().await?;
                for mut note in watch.due(now_ms(), last_input, app.visible()) {
                    if note.from_screen
                        && let Some(id) = note.session
                        && let Ok(text) = client.dump(id).await
                        && let Some(line) = last_line(&text)
                    {
                        note.body = line;
                    }
                    note.badge = app.badge_total(None, watch.badge());
                    let d = resend::push(app, &note).await;
                    tracing::info!(session = note.session, sent = d.sent, of = d.subscribed, "pushed");
                }
            }
        }
    }
}

/// How one notification went.
#[derive(Debug, Default, Serialize)]
pub struct Delivery {
    pub subscribed: usize,
    pub sent: usize,
    pub errors: Vec<String>,
    /// Those another try may still reach.
    #[serde(skip)]
    pub(crate) held: Vec<Held>,
}

/// A push that didn't arrive, though another try may.
#[derive(Debug)]
pub(crate) struct Held {
    pub sub: Subscription,
    /// Its push service asked not to be tried again sooner.
    pub after: Duration,
    /// What the push service said, if it was reached.
    pub refused: Option<String>,
}

impl Held {
    /// There's no other try: a refusal now counts for Settings.
    pub(crate) fn give_up(&self, app: &App) {
        if let Some(why) = &self.refused {
            keep_refusal(app, &self.sub, why);
        }
    }
}

fn keep_refusal(app: &App, sub: &Subscription, why: &str) {
    if let Err(e) = app.store.refused(sub, why, now_ms()) {
        tracing::warn!("couldn't keep the refusal for Settings: {e:#}");
    }
}

/// Pushes once, with no other try, to every subscribed device, or only to
/// `device`'s.
pub(crate) async fn send(app: &App, note: &Note, device: Option<&str>) -> Delivery {
    let mut subs = app.store.subscriptions();
    subs.retain(|s| device.is_none_or(|d| s.device == d));
    let delivery = send_to(app, note, subs).await;
    for held in &delivery.held {
        held.give_up(app);
    }
    delivery
}

/// Pushes once to each of `subs`; forgets those the push service says are gone.
/// The caller tries the `held` again, or gives them up.
pub(crate) async fn send_to(app: &App, note: &Note, subs: Vec<Subscription>) -> Delivery {
    let mut delivery = Delivery::default();
    let Some(sender) = &app.push else {
        delivery
            .errors
            .push("notifications are off on this server".into());
        return delivery;
    };
    let payload = note.payload();
    delivery.subscribed = subs.len();
    for sub in subs {
        match sender
            .send(&sub, &payload, &note.tag, note.urgency, note.ttl())
            .await
        {
            Ok(Outcome::Sent) => delivery.sent += 1,
            Ok(Outcome::Gone) => {
                tracing::info!("push subscription gone; dropping it");
                let _ = app.store.unsubscribe(&sub.endpoint);
            }
            Err(e) => {
                tracing::warn!("push failed: {e:#}");
                delivery.errors.push(format!("{e:#}"));
                if let Some(refused) = e.downcast_ref::<Refused>() {
                    match refused.retry_after {
                        Some(after) => delivery.held.push(Held {
                            sub,
                            after,
                            refused: Some(refused.why.clone()),
                        }),
                        None => keep_refusal(app, &sub, &refused.why),
                    }
                } else if e.is::<Unreached>() {
                    delivery.held.push(Held {
                        sub,
                        after: Duration::ZERO,
                        refused: None,
                    });
                }
            }
        }
    }
    delivery
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod wording_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use valkyrie_proto::AgentStatus;

    fn item(session: SessionId, state: AgentState, seq: u64, seen: bool) -> QueueItem {
        QueueItem {
            holds: 0,
            session,
            name: format!("proj{session}"),
            auto_name: false,
            cwd: "/".into(),
            status: AgentStatus {
                agent: "claude".into(),
                state,
                ask: (state == AgentState::NeedsInput).then_some(AskKind::Permission),
                summary: Some("Bash: cargo test".into()),
                seq,
                seen,
                ..AgentStatus::default()
            },
            flag: None,
            report: None,
            wrap: None,
            work: None,
        }
    }

    fn run_report(id: u64, ok: bool, push: valkyrie_proto::PushPolicy, read: bool) -> RunReport {
        RunReport {
            id,
            job: "mail".into(),
            job_name: None,
            session: 7,
            started: 0,
            cwd: "/".into(),
            agent: "claude".into(),
            ok,
            why: (!ok).then(|| "asked a question".into()),
            message: "\nWhich inbox?\nmore".into(),
            at_ms: 0,
            read,
            push,
            place: Default::default(),
            waiting: false,
        }
    }

    #[test]
    fn a_report_pushes_once_by_its_jobs_policy_and_never_counts() {
        use valkyrie_proto::PushPolicy::*;
        let mut w = Watch::default();
        // What was there at start isn't news.
        assert!(w.reports(&[run_report(1, false, Always, false)]).is_empty());
        let list = [
            run_report(6, true, Never, false),
            run_report(5, false, Never, false),
            run_report(4, true, OnFailure, false),
            run_report(3, false, OnFailure, false),
            run_report(2, true, Always, false),
            run_report(1, false, Always, false),
        ];
        let notes = w.reports(&list);
        let tags: Vec<_> = notes.iter().map(|n| n.tag.as_str()).collect();
        assert_eq!(tags, ["report-2", "report-3"]);
        assert_eq!(notes[0].title, "mail · done");
        assert_eq!(notes[1].title, "mail · asked a question");
        assert_eq!(notes[1].body, "Which inbox?");
        assert_eq!(notes[1].url.as_deref(), Some("/#/report/3"));
        assert_eq!(notes[1].urgency, Urgency::High);
        assert_eq!(notes[0].badge, 0);
        // Once each.
        assert!(w.reports(&list).is_empty());
        // Read at the desk: closed with the next push, whatever it is.
        let mut read = list.to_vec();
        read[4].read = true;
        assert!(w.reports(&read).is_empty());
        let mut next = vec![run_report(7, false, Always, false)];
        next.extend(read);
        let notes = w.reports(&next);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].clear, ["report-2"]);
    }

    fn chat_reply(key: &str, seq: u64) -> ChatReply {
        ChatReply {
            key: key.into(),
            name: "weekend plans".into(),
            text: "Try the coast".into(),
            seq,
        }
    }

    /// A chat's reply (backlog #530) pushes once per turn, only while you're
    /// away and after the grace, never counts, and closes once it's read.
    #[test]
    fn a_chats_reply_pushes_once_when_away_and_never_counts() {
        let mut w = Watch::default();
        let t = 1_000_000;
        // Unread before the server started: no news.
        w.replies(&[chat_reply("1-1", 4)], false, t);
        assert!(w.due(t + GRACE_MS, 0, false).is_empty());
        let both = [chat_reply("1-1", 4), chat_reply("2-1", 7)];
        // As a daemon's push brings them, home's or a followed host's.
        let push = ServerMsg::Queue {
            items: Vec::new(),
            moves: Vec::new(),
            replies: both.to_vec(),
        };
        assert!(w.take(&push, false, t).is_empty(), "never at once");
        assert!(w.has_pending());
        assert!(w.due(t + GRACE_MS - 1, 0, false).is_empty(), "the grace");
        assert!(
            w.due(t + GRACE_MS, t, false).is_empty(),
            "typing at the desk"
        );
        let notes = w.due(t + GRACE_MS, 0, false);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].title, "weekend plans · replied");
        assert_eq!(notes[0].body, "Try the coast");
        assert_eq!(notes[0].badge, 0);
        assert_eq!(notes[0].url.as_deref(), Some("/#/chat/p/2-1"));
        let far = notes[0].clone().on_host("box");
        assert_eq!(far.url.as_deref(), Some("/#/chat/p/2-1@box"));
        assert_eq!(far.tag, "chat-2-1@box");
        // The same turn again: once.
        w.replies(&both, false, t);
        assert!(!w.has_pending());
        // Read, then another turn: a new push, closing the old one.
        w.replies(&both[..1], false, t);
        w.replies(&[chat_reply("1-1", 4), chat_reply("2-1", 9)], false, t);
        let notes = w.due(t + GRACE_MS, 0, false);
        assert_eq!(notes[0].clear, ["chat-2-1"]);
        // Read within the grace, or on screen: never pushed.
        w.replies(&[chat_reply("3-1", 1)], false, t);
        w.replies(&[], false, t);
        assert!(!w.has_pending());
        w.replies(&[chat_reply("4-1", 1)], true, t);
        assert!(!w.has_pending());
    }

    /// A failed run that waits (backlog #527) counts on the badge until it's
    /// read or settled; other reports never do.
    #[test]
    fn a_waiting_failure_counts_until_read_or_settled() {
        use valkyrie_proto::PushPolicy::*;
        let mut w = Watch::default();
        let waiting = |id, read| RunReport {
            waiting: true,
            ..run_report(id, false, Never, read)
        };
        let mut list = vec![
            waiting(3, false),
            run_report(2, false, Never, false),
            waiting(1, true),
        ];
        w.reports(&list);
        assert_eq!(w.badge(), 1);
        list.insert(0, waiting(4, false));
        assert!(w.reports(&list).is_empty(), "its job said never push");
        assert_eq!(w.badge(), 2);
        list[1].waiting = false;
        list[0].read = true;
        w.reports(&list);
        assert_eq!(w.badge(), 0);
    }

    /// A job an agent proposed (backlog #522) pushes at once as a request,
    /// unless the app is on screen; it counts on the badge, and once answered
    /// it's closed with the next push.
    #[test]
    fn a_proposed_job_pushes_at_once_and_counts_until_answered() {
        use valkyrie_proto::{Job, JobEnv, JobRun};
        let proposal = |id: u64| JobProposal {
            id,
            job: Job {
                name: format!("job{id}"),
                cron: "@daily".into(),
                folder: "/h".into(),
                profile: None,
                push: Default::default(),
                timeout_secs: None,
                paused: false,
                quiet: false,
                reports: None,
                run: JobRun::Command {
                    argv: vec!["true".into()],
                    env: JobEnv::Inherit,
                },
            },
            was: None,
            by: "claude".into(),
            session: None,
            session_name: Some("assistant".into()),
            made_ms: 0,
        };
        let mut w = Watch::default();
        // What was there at start isn't news, but it counts.
        assert!(w.job_proposals(&[proposal(1)], false).is_empty());
        assert_eq!(w.badge(), 1);
        let notes = w.job_proposals(&[proposal(1), proposal(2)], false);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].title, "A new job: job2, to approve");
        assert_eq!(notes[0].body, "@daily · from claude in assistant");
        assert_eq!(notes[0].urgency, Urgency::High);
        assert_eq!(notes[0].tag, "job-2");
        assert_eq!(w.badge(), 2);
        // Once each; on screen, none.
        assert!(
            w.job_proposals(&[proposal(1), proposal(2)], false)
                .is_empty()
        );
        assert!(
            w.job_proposals(&[proposal(2), proposal(3)], true)
                .is_empty()
        );
        // Answered: closed with the next push.
        let notes = w.job_proposals(&[proposal(4)], false);
        assert_eq!(notes[0].clear, ["job-2"]);
        assert_eq!(w.badge(), 1);
    }

    /// A disk that starts running low (backlog #542) pushes once, from `Disk` and
    /// not the toast beside it, and counts as one until every disk has room.
    #[test]
    fn a_low_disk_pushes_once_and_counts_until_theres_room() {
        let disk = |paths: &[&str]| ServerMsg::Disk {
            low: paths
                .iter()
                .map(|p| LowDisk {
                    path: p.into(),
                    free: 8_200_000_000,
                    total: 1_800_000_000_000,
                })
                .collect(),
        };
        let mut w = Watch::default();
        // Low at the start isn't news, but it counts.
        assert!(w.take(&disk(&["/a"]), false, 0).is_empty());
        assert_eq!(w.badge(), 1);
        let notes = w.take(&disk(&["/a", "/b"]), false, 1);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].title, "Disk low");
        assert!(
            notes[0].body.ends_with("8.2 GB free of 1.8 TB under /b"),
            "{}",
            notes[0].body
        );
        assert_eq!((notes[0].tag.as_str(), notes[0].badge), ("disk", 1));
        assert_eq!(notes[0].urgency, Urgency::High);
        let toast = ServerMsg::Notice {
            text: "Disk low: 8.2 GB free".into(),
            sound: None,
            disk: true,
        };
        assert!(w.take(&toast, false, 2).is_empty());
        // A restarted daemon has none until it has looked: not news again, and
        // the push on the phone still holds.
        assert!(w.take(&disk(&[]), false, 3).is_empty());
        assert_eq!(w.badge(), 0);
        assert!(w.take(&disk(&["/a", "/b"]), false, 4).is_empty());
        assert_eq!(w.badge(), 1);
        assert!(w.notice("x", None, 5).clear.is_empty());
        // Room again: closed with the next push.
        w.take(&disk(&[]), false, 6);
        assert_eq!(w.notice("x", None, 7).clear, ["disk"]);
        // Low once more after a while is news, unless it's on screen.
        let later = 6 + DISK_REARM_MS;
        assert_eq!(w.take(&disk(&["/a"]), false, later).len(), 1);
        assert!(w.take(&disk(&["/a", "/c"]), true, later + 1).is_empty());
    }

    /// Another host's note says which, keeps its tags apart from home's, and a
    /// tap opens that host's session (backlog #456).
    #[test]
    fn a_far_hosts_note_names_it_and_opens_its_session() {
        let mut w = Watch::default();
        w.queue(&[], false, 0);
        w.queue(&[item(3, AgentState::NeedsInput, 1, false)], false, AWAY_MS);
        let mut n = w.due(AWAY_MS + GRACE_MS, 0, false).remove(0);
        n.clear = vec!["s2".into()];
        n.from_screen = true;
        let n = n.on_host("box");
        assert!(n.title.ends_with(" · on box"), "{}", n.title);
        assert_eq!(n.tag, "s3@box");
        assert_eq!(n.clear, ["s2@box"]);
        assert_eq!(n.url.as_deref(), Some("/#/s/3@box"));
        assert!(!n.from_screen, "nobody reads a far screen");
    }

    /// A far host's report opens its own page there (backlog #503), and a far
    /// notice still opens the Inbox.
    #[test]
    fn a_far_hosts_report_opens_its_page_there() {
        use valkyrie_proto::PushPolicy::Always;
        let mut w = Watch::default();
        w.reports(&[]);
        let n = w.reports(&[run_report(7, false, Always, false)]).remove(0);
        let n = n.on_host("box");
        assert_eq!(n.url.as_deref(), Some("/#/report/7@box"));
        assert_eq!(n.tag, "report-7@box");
        let notice = w.notice("deploy done", None, 0).on_host("box");
        assert_eq!(notice.url.as_deref(), Some("/"));
    }

    #[test]
    fn a_notice_is_its_own_push_and_asking_is_urgent() {
        let mut w = Watch::default();
        w.queue(&[item(1, AgentState::NeedsInput, 1, false)], false, 0);
        let n = w.notice("deploy done", Some(NoticeSound::Request), 7);
        assert_eq!(
            (n.title.as_str(), n.body.as_str()),
            ("Valkyrie", "deploy done")
        );
        assert_eq!((n.session, n.tag.as_str(), n.badge), (None, "notice-7", 1));
        assert_eq!(n.urgency, Urgency::High);
        for sound in [Some(NoticeSound::Done), None] {
            assert_eq!(w.notice("x", sound, 8).urgency, Urgency::Normal);
        }
        assert_ne!(w.notice("x", None, 8).tag, w.notice("x", None, 9).tag);
    }

    const AWAY: u64 = 1_000_000; // last keypress long before `now`

    fn decision(id: u32, title: &str) -> Decision {
        Decision {
            id,
            project: "/r".into(),
            title: title.into(),
            body: String::new(),
            kind: Default::default(),
            status: Default::default(),
            created: 0,
            updated: 1,
            supersedes: None,
            superseded_by: None,
            pinned: false,
            scope: Vec::new(),
            proposed_scope: None,
            scope_asked: false,
            provenance: Default::default(),
            fresh: Default::default(),
        }
    }

    #[test]
    fn new_decisions_push_once_together_when_you_are_away() {
        let mut w = Watch::default();
        w.proposals(&[decision(1, "Old one")], false, 0);
        w.proposals(
            &[decision(1, "Old one"), decision(2, "Use pnpm")],
            false,
            AWAY,
        );
        w.proposals(
            &[
                decision(1, "Old one"),
                decision(2, "Use pnpm"),
                decision(3, "No pkill -f"),
            ],
            false,
            AWAY + 1,
        );
        assert!(w.has_pending());
        assert!(w.due(AWAY + 1_000, 0, false).is_empty(), "within the grace");
        let notes = w.due(AWAY + GRACE_MS, 0, false);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].title, "2 decisions to review");
        assert_eq!(notes[0].body, "Use pnpm · No pkill -f");
        assert_eq!(notes[0].session, None);
        assert!(w.due(AWAY + 2 * GRACE_MS, 0, false).is_empty(), "once");
        // Reviewed before the push: nothing to say.
        w.proposals(&[decision(4, "Another"), decision(5, "Kept")], false, AWAY);
        w.proposals(&[decision(5, "Kept")], false, AWAY + 1);
        let notes = w.due(AWAY + GRACE_MS * 3, 0, false);
        assert_eq!(notes[0].title, "A decision to review");
        assert_eq!(notes[0].body, "Kept");
        w.proposals(&[decision(6, "Gone")], false, AWAY);
        w.proposals(&[], false, AWAY + 1);
        assert!(w.due(AWAY + GRACE_MS * 3, 0, false).is_empty());
    }

    #[test]
    fn the_badge_counts_everything_the_app_counts() {
        let backlog = |id: u32, project: &str, status: ItemStatus| -> Item {
            let mut i: Item = serde_json::from_str(&format!(
                r#"{{"id":{id},"title":"t","created":0,"updated":0}}"#
            ))
            .unwrap();
            (i.project, i.status) = (Some(project.into()), status);
            i
        };
        let mut w = Watch::default();
        w.queue(&[item(1, AgentState::NeedsInput, 1, false)], false, 0);
        w.proposals(&[decision(1, "a"), decision(2, "b")], false, 0);
        // Each item agents filed counts. One an agent took for its own work isn't
        // waiting on you, nor is one you kept.
        let mut taken = backlog(4, "/r/api", ItemStatus::Proposed);
        (taken.filed_by, taken.taken) = (Some((1, 9)), vec![9]);
        let items = [
            backlog(1, "/r/api", ItemStatus::Proposed),
            backlog(2, "/r/api", ItemStatus::Proposed),
            backlog(3, "/r/web", ItemStatus::Proposed),
            taken,
            backlog(5, "/r/web", ItemStatus::Open),
        ];
        let launches = vec![
            serde_json::from_str(
                r#"{"id":1,"project":"/r/api","item":9,"number":9,"title":"t","agent":"claude","why":"next","made":1}"#,
            )
            .unwrap(),
        ];
        let items = items.to_vec();
        w.take(&ServerMsg::Items { items, launches }, false, 0);
        // 1 session + 2 decisions + 3 filed items, and not the offer to start (#687).
        assert_eq!(w.notice("x", None, 1).badge, 6);
        w.records(&[]);
        w.proposals(&[], false, 0);
        assert_eq!(w.notice("x", None, 1).badge, 1);
    }

    #[test]
    fn a_ready_item_pushes_once_after_the_grace_unless_answered() {
        let offer = |id: u64, item: u32| LaunchOffer {
            id,
            project: "/r".into(),
            item,
            number: item,
            title: format!("item {item}"),
            agent: "claude".into(),
            model: String::new(),
            why: "next in the backlog; 1 of 3 agent sessions running".into(),
            waived: Vec::new(),
            made: 0,
            held: None,
        };
        let mut w = Watch::default();
        // Waiting when the server started: not news.
        w.launches(&[offer(1, 4)], false, 0);
        w.launches(&[offer(1, 4), offer(2, 5)], false, AWAY);
        assert!(w.due(AWAY + 1_000, 0, false).is_empty(), "within the grace");
        let notes = w.due(AWAY + GRACE_MS, 0, false);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].title, "Ready to start: #5 item 5");
        assert!(notes[0].body.contains("1 of 3"));
        assert!(w.due(AWAY + 2 * GRACE_MS, 0, false).is_empty(), "once");
        // Started or left before the push: nothing to say.
        w.launches(&[offer(3, 6)], false, AWAY);
        w.launches(&[], false, AWAY + 1);
        assert!(!w.has_pending());
    }

    /// Backlog #306: what the week's quota holds is no push and no badge until it
    /// resets, then one push.
    #[test]
    fn what_the_quota_holds_pushes_once_it_resets() {
        use valkyrie_proto::{Flag, QuotaHeld, Step, StepAction};
        let why = |held: bool| {
            held.then(|| QuotaHeld {
                why: "the week's quota is at 100%".into(),
                resets_at: Some(9),
            })
        };
        let offer = |held: bool| LaunchOffer {
            id: 2,
            project: "/r".into(),
            item: 5,
            number: 5,
            title: "item 5".into(),
            agent: "claude".into(),
            model: String::new(),
            why: "next".into(),
            waived: Vec::new(),
            made: 0,
            held: why(held),
        };
        let flagged = |held: bool| {
            let mut i = item(1, AgentState::Blocked, 7, false);
            i.flag = Some(Flag {
                reason: "PR #98 conflicts with main".into(),
                pr: "https://github.com/o/r/pull/98".into(),
                seq: 7,
                step: Some(Step {
                    action: StepAction::MergeBase,
                    why: "conflicting".into(),
                    alt: None,
                    held: why(held),
                }),
                working: false,
                conflict: None,
            });
            i
        };
        let mut w = Watch::default();
        w.queue(&[], false, 0);
        w.launches(&[], false, 0);
        w.queue(&[flagged(true)], false, AWAY);
        w.launches(&[offer(true)], false, AWAY);
        assert!(!w.has_pending());
        assert_eq!(w.badge(), 0);
        w.queue(&[flagged(false)], false, AWAY);
        w.launches(&[offer(false)], false, AWAY);
        assert_eq!(w.badge(), 1);
        let notes = w.due(AWAY + GRACE_MS, 0, false);
        let mut titles: Vec<_> = notes.iter().map(|n| n.title.as_str()).collect();
        titles.sort_unstable();
        assert_eq!(
            titles,
            [
                "Ready to start: #5 item 5",
                "proj1 · PR #98 conflicts with main"
            ]
        );
        w.launches(&[offer(false)], false, AWAY + GRACE_MS + 1);
        assert!(w.due(AWAY + 2 * GRACE_MS, 0, false).is_empty(), "once");
    }

    #[test]
    fn a_prompt_pushes_once_when_you_are_away() {
        let mut w = Watch::default();
        w.queue(&[], false, 0);
        w.queue(&[item(1, AgentState::NeedsInput, 5, false)], false, AWAY);
        assert!(w.due(AWAY + 1_000, 0, false).is_empty(), "within the grace");
        let notes = w.due(AWAY + GRACE_MS, 0, false);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].title, "proj1 · Claude wants permission");
        assert_eq!(notes[0].body, "Bash: cargo test");
        assert_eq!(notes[0].urgency, Urgency::High);
        assert!(w.due(AWAY + 2 * GRACE_MS, 0, false).is_empty(), "once");
        // The same transition again is not news; the next one is.
        w.queue(&[item(1, AgentState::NeedsInput, 5, false)], false, AWAY);
        assert!(!w.has_pending());
        w.queue(&[item(1, AgentState::Blocked, 6, false)], false, AWAY);
        assert!(w.has_pending());
    }

    #[test]
    fn a_flag_names_its_reason_and_reminds_once_an_hour_on() {
        use valkyrie_proto::{Flag, Step, StepAction};
        let flagged = |step: bool, seen: bool| {
            let mut i = item(1, AgentState::Blocked, 7, seen);
            i.flag = Some(Flag {
                reason: "PR #98 conflicts with main".into(),
                pr: "https://github.com/o/r/pull/98".into(),
                seq: 7,
                step: step.then(|| Step {
                    action: StepAction::MergeBase,
                    why: "the branch conflicts with its base".into(),
                    alt: None,
                    held: None,
                }),
                working: !step,
                conflict: None,
            });
            i
        };
        let mut w = Watch::default();
        w.queue(&[], false, 0);
        w.queue(&[flagged(false, false)], false, AWAY);
        // Its step is worked out within the grace: the push says it.
        w.queue(&[flagged(true, false)], false, AWAY + 1);
        let notes = w.due(AWAY + GRACE_MS, 0, false);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].title, "proj1 · PR #98 conflicts with main");
        assert_eq!(
            notes[0].body,
            "Offers: ask its agent to merge the base in (the branch conflicts with its base)"
        );
        assert!(w.has_pending(), "a reminder waits");
        assert!(w.due(AWAY + GRACE_MS + REMIND_MS - 1, 0, false).is_empty());
        let again = w.due(AWAY + GRACE_MS + REMIND_MS, 0, false);
        assert_eq!(again.len(), 1);
        assert!(
            again[0].title.starts_with("Still waiting: proj1 · PR #98"),
            "{}",
            again[0].title
        );
        assert!(
            w.due(AWAY + GRACE_MS + 3 * REMIND_MS, 0, false).is_empty(),
            "once"
        );
        // Seen meanwhile: no reminder.
        let mut w = Watch::default();
        w.queue(&[], false, 0);
        w.queue(&[flagged(true, false)], false, AWAY);
        assert_eq!(w.due(AWAY + GRACE_MS, 0, false).len(), 1);
        w.queue(&[flagged(true, true)], false, AWAY + GRACE_MS + 1);
        assert!(!w.has_pending());
        assert!(w.due(AWAY + GRACE_MS + REMIND_MS, 0, false).is_empty());
    }

    #[test]
    fn typing_holds_it_back_until_you_stop() {
        let mut w = Watch::default();
        w.queue(&[], false, 0);
        w.queue(&[item(1, AgentState::NeedsInput, 1, true)], false, AWAY);
        let now = AWAY + GRACE_MS;
        assert!(w.due(now, now - 1_000, false).is_empty(), "at the keyboard");
        assert_eq!(
            w.due(now + AWAY_MS, now - 1_000, false).len(),
            1,
            "walked off"
        );
    }

    #[test]
    fn answered_or_shown_in_the_app_is_not_pushed() {
        let mut w = Watch::default();
        w.queue(&[], false, 0);
        w.queue(&[item(1, AgentState::NeedsInput, 1, false)], false, AWAY);
        w.queue(&[], false, AWAY + 1); // answered at the desk
        assert!(w.due(AWAY + GRACE_MS, 0, false).is_empty());

        w.queue(&[item(2, AgentState::NeedsInput, 1, false)], false, AWAY);
        assert!(w.due(AWAY + GRACE_MS, 0, true).is_empty(), "app on screen");
        assert!(
            w.due(AWAY + 2 * GRACE_MS, 0, false).is_empty(),
            "already seen"
        );

        w.queue(&[item(3, AgentState::NeedsInput, 1, false)], true, AWAY);
        assert!(!w.has_pending(), "arrived while the app was open");
    }

    #[test]
    fn a_finish_you_watched_and_old_news_stay_quiet() {
        let mut w = Watch::default();
        w.queue(&[item(1, AgentState::NeedsInput, 1, false)], false, 0);
        assert!(!w.has_pending(), "waiting before the server started");
        w.queue(&[item(2, AgentState::ReviewReady, 1, true)], false, AWAY);
        assert!(!w.has_pending(), "finished while you watched");
        w.queue(&[item(3, AgentState::Interrupted, 1, false)], false, AWAY);
        assert!(!w.has_pending(), "a guess, not worth a buzz");
    }

    #[test]
    fn a_finished_turn_never_buzzes_the_phone() {
        let mut w = Watch::default();
        w.queue(&[], false, 0);
        w.queue(&[item(1, AgentState::ReviewReady, 1, false)], false, AWAY);
        assert!(!w.has_pending(), "done is on the board, not worth a buzz");
        assert!(w.due(AWAY + GRACE_MS, 0, false).is_empty());
        // Stopping on a failure still needs you.
        w.queue(&[item(2, AgentState::Blocked, 1, false)], false, AWAY);
        assert_eq!(w.due(AWAY + GRACE_MS, 0, false).len(), 1);
    }

    #[test]
    fn reading_at_the_desk_for_a_couple_of_minutes_is_not_away() {
        let mut w = Watch::default();
        w.queue(&[], false, 0);
        w.queue(&[item(1, AgentState::NeedsInput, 1, false)], false, AWAY);
        let now = AWAY + GRACE_MS;
        assert!(
            w.due(now, now - 120_000, false).is_empty(),
            "two minutes on a diff"
        );
        assert_eq!(w.due(now + AWAY_MS, now, false).len(), 1, "walked off");
    }

    #[test]
    fn a_push_closes_the_ones_you_dealt_with_since() {
        let ask = |id| item(id, AgentState::NeedsInput, 1, false);
        let mut w = Watch::default();
        w.queue(&[], false, 0);
        w.queue(&[ask(1), ask(2)], false, AWAY);
        let first = w.due(AWAY + GRACE_MS, 0, false);
        assert_eq!(first.len(), 2);
        assert!(first.iter().all(|n| n.clear.is_empty()));
        // Back at the desk: #1 answered, #2 still waiting. Then #3 asks.
        let t = AWAY + GRACE_MS;
        w.queue(&[ask(2)], false, t + 1);
        w.queue(&[ask(2), ask(3)], false, t + 2);
        let next = w.due(t + 2 + GRACE_MS, 0, false);
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].session, Some(3));
        assert_eq!(next[0].clear, vec!["s1".to_owned()]);
        // Said once; a notice carries what's handled since, too.
        w.queue(&[ask(3)], false, t + 3 + GRACE_MS);
        assert_eq!(
            w.notice("deploy done", None, 9).clear,
            vec!["s2".to_owned()]
        );
        assert!(w.notice("again", None, 10).clear.is_empty());
    }

    #[test]
    fn pushes_that_go_together_never_close_each_other() {
        let asks = |id, seq| item(id, AgentState::NeedsInput, seq, false);
        let mut w = Watch::default();
        w.queue(&[], false, 0);
        w.queue(&[asks(7, 1), asks(8, 1)], false, AWAY);
        assert_eq!(w.due(AWAY + GRACE_MS, 0, false).len(), 2);
        // 8 was answered; 7 too, and asks again as 9 does.
        w.queue(&[asks(7, 2), asks(9, 1)], false, 2 * AWAY);
        let notes = w.due(2 * AWAY + GRACE_MS, 0, false);
        let tags: Vec<_> = notes.iter().map(|n| n.tag.as_str()).collect();
        assert_eq!(tags, ["s7", "s9"]);
        let mut clear = notes[0].clear.clone();
        clear.sort();
        assert_eq!(clear, ["s7", "s8"], "its own old one, and what's answered");
        assert_eq!(notes[1].clear, ["s8"]);
    }

    #[test]
    fn a_handled_ready_item_or_reviewed_decisions_are_closed_too() {
        let offer = |id: u64| LaunchOffer {
            id,
            project: "/r".into(),
            item: id as u32,
            number: id as u32,
            title: "Tab rename".into(),
            agent: "claude".into(),
            model: String::new(),
            why: "ready".into(),
            waived: Vec::new(),
            made: 0,
            held: None,
        };
        let mut w = Watch::default();
        w.launches(&[], false, 0);
        w.proposals(&[], false, 0);
        w.launches(&[offer(4)], false, AWAY);
        w.proposals(&[decision(1, "Use pnpm")], false, AWAY);
        assert_eq!(w.due(AWAY + GRACE_MS, 0, false).len(), 2);
        w.launches(&[], false, AWAY + GRACE_MS + 1);
        w.proposals(&[], false, AWAY + GRACE_MS + 1);
        let mut clear = w.notice("x", None, 1).clear;
        clear.sort();
        assert_eq!(clear, vec!["decisions".to_owned(), "launch-4".to_owned()]);
    }

    #[test]
    fn a_bell_says_what_the_screen_says() {
        let mut bell = item(1, AgentState::NeedsInput, 1, false);
        bell.status.ask = Some(AskKind::Bell);
        assert!(note(&bell, 1).from_screen);
        assert!(!note(&item(1, AgentState::NeedsInput, 1, false), 1).from_screen);
        assert_eq!(
            last_line("$ ./deploy.sh\nApprove the deploy? [y/N] \n\n  ──── \n"),
            Some("Approve the deploy? [y/N]".into())
        );
        assert_eq!(last_line("\n  \n"), None);
    }

    #[test]
    fn a_long_summary_is_cut_to_fit_a_push() {
        let mut n = note(&item(1, AgentState::NeedsInput, 1, false), 1);
        n.body = "é".repeat(5000);
        let bytes = n.payload();
        assert!(bytes.len() <= MAX_PAYLOAD);
        let back: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(back["body"].as_str().unwrap().ends_with('…'));
        assert_eq!(back["session"], 1);
    }
}
