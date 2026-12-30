//! The user's other machines as this TUI sees them (ADR-0026 §4-5, backlog
//! #532): each of `hosts`, followed read-only over the watch link home holds
//! for it. `valk` does the following (`on_follow_hosts`) and this keeps the
//! latest of what each host said. The TUI never sees a link's token, and a
//! host is changed over `valk --remote` only.
//!
//! They're followed for as long as the TUI runs: Jobs lists their jobs, and the
//! Inbox's Needs you what waits on you there ([`Needs`], backlog #541). A list
//! that needs more of a host keeps that push in [`Host::take`] too: every push a
//! queue watcher gets comes through here.

use crate::theme::Theme;
use crate::{age, job_proposals, now_ms, reports, short_path};
use ratatui::style::Stylize;
use ratatui::text::Line;
use tokio::sync::mpsc::UnboundedReceiver;
use valkyrie_proto::{
    Decision, HostNews, HostSaid, Item, ItemStatus, JobProposal, JobView, LaunchOffer, LowDisk,
    LowMemory, Move, PROTOCOL, QueueItem, RunReport, ServerMsg, SessionId,
};

/// How a host's link stands.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) enum Link {
    /// Nothing said yet.
    #[default]
    Asking,
    Linked,
    /// Home holds no watch link for it.
    NotLinked,
    /// It no longer takes home's link.
    Refused,
    /// It speaks this other protocol.
    Outdated(u32),
    /// Not reached, and why.
    Away(String),
}

/// One of `hosts`, and the latest it said. Nothing outlasts its link: a host
/// that's gone shows as gone, not as it was.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Host {
    /// As `hosts` holds it: a name, maybe with `:port`.
    pub entry: String,
    pub link: Link,
    /// Its jobs; none until it says.
    pub jobs: Option<Vec<JobView>>,
    pub needs: Needs,
}

/// What waits on you on another host (backlog #541), by the same rules as
/// home's Needs you. Read-only: it's answered there.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Needs {
    pub disk: Vec<LowDisk>,
    pub memory: Option<LowMemory>,
    pub queue: Vec<QueueItem>,
    pub moves: Vec<Move>,
    /// Jobs' failed runs still waiting, oldest first.
    pub failed: Vec<RunReport>,
    pub decisions: Vec<Decision>,
    pub jobs: Vec<JobProposal>,
    pub launches: Vec<LaunchOffer>,
    /// Items agents filed that nobody has kept or dropped, oldest first.
    pub filed: Vec<Item>,
}

/// A row of a host's in Needs you: home's kinds, batched as home's are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Row {
    Disk,
    Memory,
    Session(SessionId),
    /// By its place in the host's moves.
    Move(usize),
    Failed(u64),
    Decide,
    Job(u64),
    Filed,
    Ready,
}

/// The kinds of rows, in the order Needs you draws them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Disk,
    Memory,
    Session,
    Move,
    Failed,
    Decide,
    Job,
    Filed,
    Ready,
}

/// The items agents filed that wait on you, oldest first. A piece proposed with a
/// draft intent waits with that (#732).
pub(crate) fn filed(items: &[Item]) -> Vec<&Item> {
    let mut filed: Vec<&Item> = items
        .iter()
        .filter(|i| {
            i.status == ItemStatus::Proposed && !i.agent_filed() && i.comes_with(items).is_none()
        })
        .collect();
    filed.sort_by_key(|i| i.created);
    filed
}

impl Needs {
    /// How many wait: a batched row counts its items, the disks are one, and the
    /// offers to start none (#687).
    pub(crate) fn count(&self) -> usize {
        usize::from(!self.disk.is_empty())
            + usize::from(self.memory.is_some())
            + self.queue.iter().filter(|q| !crate::step_held(q)).count()
            + self.moves.len()
            + self.failed.len()
            + self.decisions.len()
            + self.jobs.len()
            + self.filed.len()
    }

    /// Its rows of one kind, in order.
    pub(crate) fn rows(&self, kind: Kind) -> Vec<Row> {
        let one = |row: Row, none: bool| if none { Vec::new() } else { vec![row] };
        match kind {
            Kind::Disk => one(Row::Disk, self.disk.is_empty()),
            Kind::Memory => one(Row::Memory, self.memory.is_none()),
            Kind::Session => self.queue.iter().map(|q| Row::Session(q.session)).collect(),
            Kind::Move => (0..self.moves.len()).map(Row::Move).collect(),
            Kind::Failed => self.failed.iter().map(|r| Row::Failed(r.id)).collect(),
            Kind::Decide => one(Row::Decide, self.decisions.is_empty()),
            Kind::Job => self.jobs.iter().map(|p| Row::Job(p.id)).collect(),
            Kind::Ready => one(Row::Ready, self.launches.is_empty()),
            Kind::Filed => one(Row::Filed, self.filed.is_empty()),
        }
    }

    /// Keeps what Needs you reads of a push.
    fn take(&mut self, msg: ServerMsg) {
        match msg {
            ServerMsg::Queue { items, moves, .. } => {
                self.queue = items;
                self.moves = moves;
            }
            ServerMsg::Proposals { items } => self.decisions = items,
            ServerMsg::Items { items, launches } => {
                self.filed = filed(&items).into_iter().cloned().collect();
                self.launches = launches;
            }
            ServerMsg::Reports { mut items } => {
                items.retain(crate::report_waits);
                items.reverse();
                self.failed = items;
            }
            ServerMsg::Jobs { proposals, .. } => self.jobs = proposals,
            ServerMsg::Disk { low } => self.disk = low,
            ServerMsg::Memory { low } => self.memory = low,
            _ => {}
        }
    }

    /// `row` drawn as home's is, naming `host`.
    pub(crate) fn line(
        &self,
        row: Row,
        host: &str,
        now: u64,
        spin: usize,
        width: usize,
        t: &Theme,
    ) -> Line<'static> {
        let on = Some(host);
        match row {
            Row::Disk => Some(crate::disk_row(on, &self.disk, width, t)),
            Row::Memory => Some(crate::memory_row(on, self.memory.as_ref(), now, width, t)),
            Row::Session(id) => (self.queue.iter().find(|q| q.session == id))
                .map(|q| crate::inbox_queue_row(on, q, None, now, spin, width, t)),
            Row::Move(i) => (self.moves.get(i)).map(|m| crate::move_row(on, m, now, width, t)),
            Row::Failed(id) => (self.failed.iter().find(|r| r.id == id))
                .map(|r| crate::failed_row(on, r, now, width, t)),
            Row::Decide => Some(crate::decide_row(on, &self.decisions, now, width, t)),
            Row::Job(id) => (self.jobs.iter().find(|p| p.id == id))
                .map(|p| crate::job_row(on, p, now, width, t)),
            Row::Ready => Some(crate::ready_row(on, &self.launches, now, width, t)),
            Row::Filed => {
                let filed: Vec<&Item> = self.filed.iter().collect();
                Some(crate::filed_row(on, &filed, now, width, t))
            }
        }
        .unwrap_or_default()
    }

    /// The preview of `row`: its title, then what it says.
    pub(crate) fn detail(&self, row: Row, t: &Theme) -> (String, Vec<Line<'static>>) {
        match row {
            Row::Disk => ("disk low".into(), crate::disk_lines(&self.disk, t)),
            Row::Memory => match &self.memory {
                Some(low) => (low.title().into(), crate::memory_lines(low, t)),
                None => Default::default(),
            },
            Row::Session(id) => match self.queue.iter().find(|q| q.session == id) {
                Some(q) => (q.name.clone(), session_lines(q, t)),
                None => Default::default(),
            },
            Row::Move(i) => match self.moves.get(i) {
                Some(m) => ("your move".into(), crate::move_lines(m, t)),
                None => Default::default(),
            },
            Row::Failed(id) => match self.failed.iter().find(|r| r.id == id) {
                Some(r) => (format!("{} failed", r.job), reports::failed_lines(r, t)),
                None => Default::default(),
            },
            Row::Decide => {
                let n = self.decisions.len();
                let s = if n == 1 { "" } else { "s" };
                (
                    format!("{n} decision{s}"),
                    decision_lines(&self.decisions, t),
                )
            }
            Row::Job(id) => match self.jobs.iter().find(|p| p.id == id) {
                Some(p) => (job_proposals::title(p), job_proposals::lines(p, t)),
                None => Default::default(),
            },
            Row::Ready => (
                "ready to start, offered by the supervisor".into(),
                crate::ready_lines(&self.launches, t),
            ),
            Row::Filed => {
                let filed: Vec<&Item> = self.filed.iter().collect();
                (
                    "filed by agents, not accepted yet".into(),
                    crate::filed_lines(&filed, t),
                )
            }
        }
    }
}

/// A waiting session's preview: how it stands and what it says. Its screen isn't
/// on the watch link.
fn session_lines(q: &QueueItem, t: &Theme) -> Vec<Line<'static>> {
    let s = &q.status;
    let mut lines = vec![Line::from(vec![
        format!(
            "{} {}",
            crate::state_icon(s.state, 0),
            crate::state_word(s.state)
        )
        .fg(t.state(s.state))
        .bold(),
        format!(
            "  {}  ·  {}  ·  {}",
            s.agent,
            short_path(&q.cwd),
            age(s.since_ms, now_ms())
        )
        .fg(t.muted),
    ])];
    let flag = q.flag.as_ref().map(|f| f.reason.clone());
    let said = [s.summary.clone(), flag, q.report.clone()];
    lines.extend(said.into_iter().flatten().map(|l| Line::from(l.fg(t.fg))));
    lines
}

/// The decisions in full, one after another.
fn decision_lines(decisions: &[Decision], t: &Theme) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for d in decisions {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(Line::from(vec![
            d.title.clone().fg(t.fg).bold(),
            format!(" #{}", d.id).fg(t.muted),
        ]));
        lines.push(Line::from(
            format!(
                "{}  ·  {} · {}",
                d.kind.as_str(),
                crate::proposer(d),
                crate::scope_name(&d.project, short_path)
            )
            .fg(t.muted),
        ));
        lines.extend(
            d.body
                .lines()
                .map(|l| Line::from(l.to_owned().fg(t.secondary()))),
        );
    }
    lines
}

impl Host {
    pub(crate) fn new(entry: String) -> Self {
        Self {
            entry,
            ..Self::default()
        }
    }

    /// Its machine name, without the port.
    pub(crate) fn name(&self) -> &str {
        crate::connections::name(&self.entry)
    }

    fn take(&mut self, said: HostSaid) {
        let link = match said {
            HostSaid::Push(msg) => {
                if let ServerMsg::Jobs { jobs, .. } = &*msg {
                    self.jobs = Some(jobs.clone());
                }
                return self.needs.take(*msg);
            }
            HostSaid::Linked => Link::Linked,
            HostSaid::NotLinked => Link::NotLinked,
            HostSaid::Refused => Link::Refused,
            HostSaid::Outdated(theirs) => Link::Outdated(theirs),
            HostSaid::Away(why) => Link::Away(why),
        };
        *self = Self {
            link,
            ..Self::new(std::mem::take(&mut self.entry))
        };
    }

    /// Why there's nothing of it to list, in a line.
    pub(crate) fn why(&self) -> String {
        match &self.link {
            Link::Asking => "checking…".into(),
            Link::Linked => "connected".into(),
            Link::NotLinked => "not linked: turn on its pushes in the web app".into(),
            Link::Refused => "refused home's link: turn its pushes on again in the web app".into(),
            Link::Outdated(theirs) => {
                format!("outdated: it speaks protocol {theirs}, this app {PROTOCOL}; upgrade one")
            }
            Link::Away(why) => format!("unreachable: {why}"),
        }
    }
}

/// Every host followed. Dropping it stops the following.
#[derive(Debug, Default)]
pub(crate) struct Far {
    pub hosts: Vec<Host>,
    news: Option<UnboundedReceiver<HostNews>>,
}

impl Far {
    /// Starts following `entries`, if this program can.
    pub(crate) fn follow(entries: Vec<String>, how: Option<crate::FollowHosts>) -> Self {
        Self {
            hosts: entries.iter().cloned().map(Host::new).collect(),
            news: how.map(|follow| follow(entries)),
        }
    }

    /// Whether these are the hosts followed.
    pub(crate) fn follows(&self, entries: &[String]) -> bool {
        self.hosts.iter().map(|h| &h.entry).eq(entries)
    }

    /// How many wait on you across the hosts.
    pub(crate) fn need_you(&self) -> usize {
        self.hosts.iter().map(|h| h.needs.count()).sum()
    }

    /// The hosts nothing is known of, by name: what waits there isn't listed.
    pub(crate) fn unheard(&self) -> Vec<&str> {
        self.hosts
            .iter()
            .filter(|h| !matches!(h.link, Link::Linked | Link::Asking))
            .map(Host::name)
            .collect()
    }

    /// News already here, if any.
    pub(crate) fn ready(&mut self) -> Option<HostNews> {
        self.news.as_mut()?.try_recv().ok()
    }

    /// The next news; never, once there's none to come. Cancel-safe.
    pub(crate) async fn next(&mut self) -> HostNews {
        if let Some(news) = &mut self.news {
            if let Some(news) = news.recv().await {
                return news;
            }
            self.news = None;
        }
        std::future::pending().await
    }

    pub(crate) fn take(&mut self, news: HostNews) {
        if let Some(h) = self.hosts.iter_mut().find(|h| h.entry == news.entry) {
            h.take(news.said);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn news(entry: &str, said: HostSaid) -> HostNews {
        HostNews {
            entry: entry.into(),
            said,
        }
    }

    /// A host's jobs go with its link: one that went away shows none of what
    /// it last said, and comes back with what it says next.
    #[test]
    fn a_host_that_goes_away_takes_its_jobs_with_it() {
        let mut far = Far::follow(vec!["box:7900".into(), "lap".into()], None);
        let jobs = || {
            HostSaid::Push(Box::new(ServerMsg::Jobs {
                jobs: Vec::new(),
                proposals: Vec::new(),
            }))
        };
        far.take(news("box:7900", HostSaid::Linked));
        far.take(news("box:7900", jobs()));
        assert_eq!(far.hosts[0].jobs, Some(Vec::new()));
        assert_eq!(far.hosts[0].name(), "box");
        assert_eq!(far.hosts[1].link, Link::Asking);
        far.take(news("box:7900", HostSaid::Away("asleep".into())));
        assert_eq!(far.hosts[0].jobs, None);
        assert_eq!(far.hosts[0].entry, "box:7900");
        assert_eq!(far.hosts[0].why(), "unreachable: asleep");
        // One that isn't listed is nobody's.
        far.take(news("other", jobs()));
        assert_eq!(far.hosts.len(), 2);
    }
}
