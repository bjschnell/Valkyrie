//! Project decisions (ADR-0007): the daemon is their only writer, and it decides who
//! is asking. A connection from inside a session running an agent can propose but
//! never accept, whatever environment it claims.

use crate::lock::Locked;
use crate::session::Session;
use crate::{Registry, foreground};
use anyhow::{Result, bail};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use valkyrie_proto::{NewDecision, Provenance, Reply, ReviewAction};

/// A connecting process, pinned by its start time so a reused pid can't stand in
/// for it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Peer {
    pid: i32,
    started: Option<u64>,
}

impl Peer {
    pub(crate) fn pid(&self) -> i32 {
        self.pid
    }

    pub(crate) fn of(stream: &valkyrie_proto::ipc::Stream) -> Option<Peer> {
        let pid = valkyrie_proto::ipc::peer_pid(stream)?;
        Some(Peer {
            pid,
            started: foreground::started(pid),
        })
    }
}

/// Who is asking: a human, or an agent (or what may be one).
#[derive(Clone)]
pub(crate) struct Caller {
    /// `None`: a human.
    pub(crate) agent: Option<String>,
    pub(crate) session: Option<Arc<Session>>,
    /// A human only as the `valk web` bridge: for its paired devices, not itself.
    pub(crate) bridge: bool,
    /// The desktop app, started from a dock or a menu: no terminal, and no agent
    /// above it. Not a human for anything but pairing its own window, which it
    /// asks for only once someone has pressed Pair in it (ADR-0020 §5).
    pub(crate) desktop: bool,
}

impl Caller {
    /// Refuses `what` unless the caller is a human.
    pub(crate) fn vouch(&self, what: &str) -> Result<()> {
        if let Some(agent) = &self.agent {
            bail!("{what} is for the user, not {agent}: run it from your own terminal");
        }
        Ok(())
    }

    /// Refuses `what` unless a person is at this very process: at its terminal,
    /// or at the desktop app's window.
    pub(crate) fn vouch_in_person(&self, what: &str) -> Result<()> {
        // The desktop app has no terminal to be at. It asks only after someone
        // pressed Pair in its window, and an agent above it was ruled out when
        // the caller was worked out. For its own pairing and nothing else: a
        // `valk web pair` run under the app's name gets no code this way.
        if self.desktop && what == valkyrie_proto::VOUCH_DESKTOP_PAIRING {
            return Ok(());
        }
        if let Some(agent) = &self.agent {
            bail!("{what} is for the user, not {agent}: run it from your own terminal");
        }
        if self.bridge {
            bail!("{what} is for the user, not a detached process: run it from your own terminal");
        }
        Ok(())
    }

    fn agent(name: &str) -> Caller {
        Caller {
            agent: Some(name.into()),
            session: None,
            bridge: false,
            desktop: false,
        }
    }
}

/// Why `d` is flagged, if it is and hasn't changed since: a flag found before a
/// review (confirmed, edited) doesn't outlive it.
fn flag(
    stale: &HashMap<(PathBuf, u32), (String, u64)>,
    d: &valkyrie_proto::Decision,
) -> Option<String> {
    let (why, updated) = stale.get(&(d.project.clone(), d.id))?;
    (*updated == d.updated).then(|| why.clone())
}

/// Unreviewed text never reaches an agent (ADR-0007 §4): it sees that a proposal
/// waits, by its title, not the body it would follow.
pub(crate) fn withhold(d: &mut valkyrie_proto::Decision) {
    if d.status == valkyrie_proto::DecisionStatus::Proposed {
        d.body = WITHHELD.into();
    }
}

const WITHHELD: &str = "(A proposal the user hasn't reviewed yet: its text isn't shown to agents. \
                        Read it in the TUI, the web app or your own terminal.)";

pub(crate) fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
thread_local! {
    /// Tests stand in for a caller here, and may act while the daemon works it out.
    pub(crate) static AS_CALLER: std::cell::RefCell<Option<Box<dyn Fn() -> Caller>>> =
        const { std::cell::RefCell::new(None) };
}

/// `AS_CALLER` for every thread, since some requests are answered off the
/// connection's. Only for a test in a process of its own (`requests_tests`).
#[cfg(test)]
pub(crate) static EVERY_CALLER: std::sync::Mutex<Option<Caller>> = std::sync::Mutex::new(None);

impl Registry {
    /// Works out who `peer` is (ADR-0007 §4), failing closed: anything it can't
    /// show is a human's counts as an agent's. A human is a process outside every
    /// agent, either in a session no agent runs, started or typed into, or on a
    /// terminal of its own, or the `valk web` bridge (whose devices a human paired).
    pub(crate) fn caller(&self, peer: Option<Peer>) -> Caller {
        #[cfg(test)]
        if let Some(caller) = AS_CALLER.with(|c| c.borrow().as_ref().map(|f| f())) {
            return caller;
        }
        #[cfg(test)]
        if let Some(caller) = EVERY_CALLER.locked().clone() {
            return caller;
        }
        let Some(peer) = peer.filter(|p| p.pid > 0) else {
            return Caller::agent("unknown");
        };
        // Gone, or its pid reused since it connected (a fork whose parent left).
        if peer.started.is_none() || foreground::started(peer.pid) != peer.started {
            return Caller::agent("unknown");
        }
        // The daemon's own web server, pinned by its start, speaks for the devices
        // the user paired, whoever started the daemon: asked before the agents and
        // sessions above it (backlog #327). Not a `--dev` daemon's, which lets
        // anyone in with the public `dev-token`: below, it's told by what's above it.
        let server = crate::web::is_server(peer.pid, peer.started);
        if server && !self.dev {
            return Caller {
                agent: None,
                session: None,
                bridge: true,
                desktop: false,
            };
        }
        let sessions: Vec<Arc<Session>> = self.all().into_iter().filter(|s| !s.exited()).collect();
        let by_pid: HashMap<i32, &Arc<Session>> = sessions
            .iter()
            .filter_map(|s| Some((s.pid()? as i32, s)))
            .collect();
        let mut seen_agent = None;
        let mut session = None;
        let chain = foreground::ancestry(peer.pid);
        for &pid in &chain {
            if seen_agent.is_none() {
                seen_agent = foreground::agent_running(pid).map(str::to_owned);
            }
            if let Some(s) = by_pid.get(&pid) {
                session = Some(Arc::clone(s));
                break;
            }
        }
        // A process that left its parents (`(valk decide &)`, nohup, disown) keeps
        // its controlling terminal.
        let tty = foreground::tty(peer.pid);
        if session.is_none()
            && let Some(tty) = tty
        {
            session = sessions.iter().find(|s| s.tty() == Some(tty)).cloned();
        }
        // One that left its terminal too (setsid, a double fork) or has terminals
        // of its own (a tmux or screen server) still carries the session's
        // `VALK_SESSION` (backlog #322).
        let mut closed = false;
        if session.is_none() {
            match self.session_by_env(&chain, &sessions) {
                Some(Some(s)) => session = Some(s),
                Some(None) => closed = true,
                None => {}
            }
        }
        let mut bridge = false;
        let mut desktop = false;
        // The far end of another machine's `valk --remote`, come in over SSH.
        let remote = (session.is_none() && seen_agent.is_none() && tty.is_none())
            .then(|| foreground::remote_bridge(peer.pid))
            .flatten();
        let agent = match &session {
            // Nobody is at an unattended run (backlog #450, #451), whatever it
            // runs: a plain command's script is no more the user than an
            // agent is, so it can't merge, ship or accept.
            Some(s) if s.unattended() => {
                Some(seen_agent.unwrap_or_else(|| "an unattended run".to_owned()))
            }
            Some(s) => seen_agent.or_else(|| s.agent_behind()),
            None if seen_agent.is_some() => seen_agent,
            // Whoever ran there, it can't be told now: fail closed.
            None if closed => Some("a process from a closed session".into()),
            // A terminal of its own: someone at a keyboard.
            None if tty.is_some() => None,
            // A `--dev` daemon's web server, with no agent above it.
            None if server => {
                bridge = true;
                None
            }
            None if remote.is_some() => remote.clone().flatten(),
            None if foreground::is_desktop_app(peer.pid) => {
                desktop = true;
                Some("the desktop app".into())
            }
            // No terminal and no session: daemonized, so whoever started it is unknown.
            None => Some("detached".into()),
        };
        Caller {
            agent,
            session,
            bridge,
            desktop,
        }
    }

    /// The live session named by the `VALK_SESSION` and `VALK_SESSION_STARTED`
    /// the nearest process in `chain` (the peer, then those above it) was
    /// started with. `Some(None)`: they name one this daemon doesn't run now (an
    /// id used again since a restart has another stamp), or the stamp is
    /// missing. `None`: no such variable, or one another daemon's session set
    /// (its `VALK_SOCKET` isn't this one).
    fn session_by_env(
        &self,
        chain: &[i32],
        sessions: &[Arc<Session>],
    ) -> Option<Option<Arc<Session>>> {
        let (pid, id) = chain
            .iter()
            .find_map(|&pid| Some((pid, foreground::env_var(pid, "VALK_SESSION")?)))?;
        let socket = foreground::env_var(pid, "VALK_SOCKET")?;
        if Path::new(&socket) != self.host.socket {
            return None;
        }
        let id = id.trim().parse::<valkyrie_proto::SessionId>().ok();
        let started = foreground::env_var(pid, crate::session::STARTED_ENV)
            .and_then(|s| s.trim().parse::<u64>().ok());
        Some(
            sessions
                .iter()
                .find(|s| Some(s.id) == id && Some(s.created_unix()) == started)
                .cloned(),
        )
    }

    /// What's waiting on review: proposals, then active decisions flagged as
    /// possibly out of date.
    pub(crate) fn refresh_proposals(&self) {
        let store = self.context.locked();
        let mut items = store.proposals();
        let stale = self.stale.locked();
        let mut flagged: Vec<_> = stale.keys().map(|(root, _)| root.clone()).collect();
        flagged.sort();
        flagged.dedup();
        for root in flagged {
            for mut d in store.load(&root) {
                d.fresh.review = flag(&stale, &d);
                if d.status != valkyrie_proto::DecisionStatus::Active || d.fresh.review.is_none() {
                    continue;
                }
                // Already here with a proposed scope: one card, out of date first.
                match items
                    .iter_mut()
                    .find(|i| i.project == d.project && i.id == d.id)
                {
                    Some(item) => item.fresh.review = d.fresh.review,
                    None => items.push(d),
                }
            }
        }
        drop((stale, store));
        self.proposals.send_if_modified(|current| {
            let changed = **current != items;
            if changed {
                *current = Arc::new(items);
            }
            changed
        });
    }

    pub(crate) fn decide(&self, new: NewDecision, peer: Option<Peer>) -> Result<Reply> {
        let caller = self.caller(peer);
        let provenance = Provenance {
            by: caller.agent.clone().unwrap_or_else(|| "human".into()),
            session: caller.session.as_ref().map(|s| s.info().name),
            conversation: caller.session.as_ref().and_then(|s| s.conversation()),
            // Worked out here, never taken from the client: it reaches `git diff`.
            commit: valkyrie_context::project::head(&new.cwd),
            cwd: Some(new.cwd.clone()),
        };
        let decision = self.context.locked().decide(&new, provenance, now_secs())?;
        tracing::info!(
            id = decision.id,
            project = %decision.project.display(),
            by = decision.provenance.by,
            status = decision.status.as_str(),
            "decision recorded"
        );
        self.refresh_proposals();
        Ok(Reply::Decision {
            decision: Box::new(decision),
        })
    }

    /// Forgets the retro's lesson on a past-session moment, leaving a tombstone.
    /// Anyone may; who did is recorded.
    pub(crate) fn forget_label(
        &self,
        cwd: &Path,
        moment: &str,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        let caller = self.caller(peer);
        let root = valkyrie_context::project::root(cwd);
        let by = if caller.agent.is_some() {
            "agent"
        } else {
            "user"
        };
        let session = caller.session.as_ref().map(|s| s.info().name);
        let tombstone =
            self.context
                .locked()
                .forget_label(&root, moment, by, session, now_secs())?;
        tracing::info!(call = tombstone.call, project = %root.display(), by, "lesson forgotten");
        Ok(Reply::LabelForgotten { tombstone })
    }

    /// The retro's lessons in the project holding `cwd`, or in every project,
    /// newest first (#425). Staleness runs `git`: call it off the async threads.
    pub(crate) fn lessons(&self, cwd: Option<&Path>) -> Reply {
        let labels: Vec<(PathBuf, valkyrie_proto::Label)> = {
            let store = self.context.locked();
            let roots = match cwd {
                Some(cwd) => vec![valkyrie_context::project::root(cwd)],
                None => store.projects(),
            };
            roots
                .into_iter()
                .flat_map(|root| {
                    store
                        .labels(&root)
                        .into_iter()
                        .map(move |l| (root.clone(), l))
                })
                .collect()
        };
        // After the lock: one `git diff` per lesson that names a file.
        let mut lessons: Vec<valkyrie_proto::Lesson> = labels
            .into_iter()
            .map(|(project, label)| valkyrie_proto::Lesson {
                stale: valkyrie_context::labels::staleness(&project, &label),
                project,
                label,
            })
            .collect();
        lessons.sort_by_key(|l| std::cmp::Reverse(l.label.created));
        Reply::Lessons { lessons }
    }

    /// Only a human may act on decisions; through the `valk web` bridge, that is
    /// one of the devices they paired.
    pub(crate) fn vouch(&self, peer: Option<Peer>, what: &str) -> Result<()> {
        self.caller(peer).vouch(what)
    }

    /// A human at this process's own terminal, as `Vouch` asks before a pairing code
    /// is shown. The bridge's exemption is for its devices, not for `valk web`
    /// itself: one started detached (`setsid valk web`) has no terminal and no
    /// agent above it, yet anyone may have started it.
    pub(crate) fn vouch_in_person(&self, peer: Option<Peer>, what: &str) -> Result<()> {
        self.caller(peer).vouch_in_person(what)
    }

    pub(crate) fn review(
        &self,
        project: &Path,
        id: u32,
        action: &ReviewAction,
        seen: Option<u64>,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        // A proposed scope is only a proposal (ADR-0014 §2): it waits on the user
        // like an agent's decision does.
        if !matches!(action, ReviewAction::ProposeScope { .. }) {
            self.vouch(peer, "reviewing decisions")?;
        }
        // Before taking the lock: it runs `git`.
        let head = valkyrie_context::project::head(project);
        let decision = self
            .context
            .locked()
            .review(project, id, action, seen, head, now_secs())?;
        if matches!(
            action,
            ReviewAction::Confirm
                | ReviewAction::Retire
                | ReviewAction::Restore
                | ReviewAction::Reopen
                | ReviewAction::Edit { .. }
        ) {
            self.stale.locked().remove(&(project.to_path_buf(), id));
        }
        tracing::info!(
            id,
            project = %project.display(),
            status = decision.status.as_str(),
            "decision reviewed"
        );
        self.refresh_proposals();
        Ok(Reply::Decision {
            decision: Box::new(decision),
        })
    }

    /// What `id`'s agent should hear about the other agents in its repository, once:
    /// empty when there's nothing new.
    pub(crate) fn siblings(&self, id: valkyrie_proto::SessionId) -> Result<Reply> {
        use crate::activity::{Sibling, tell};
        use valkyrie_context::project;
        let me = self.get(id)?;
        let mine = me.info();
        let root = project::root(&mine.cwd);
        let my_checkout = project::checkout(&mine.cwd);
        let others: Vec<_> = self
            .listed()
            .into_iter()
            .filter(|s| s.info().id != id && !s.exited())
            .filter_map(|s| {
                let agent = s.agent_behind()?;
                let info = s.info();
                (project::root(&info.cwd) == root).then(|| {
                    let checkout = project::checkout(&info.cwd);
                    (
                        info,
                        agent,
                        (checkout != my_checkout).then_some(checkout),
                        s.driven(),
                        s.activity(),
                    )
                })
            })
            .collect();
        let siblings: Vec<Sibling> = others
            .iter()
            .map(|(info, agent, checkout, driven, activity)| Sibling {
                name: &info.name,
                agent,
                state: info.status.state.label(),
                checkout: checkout.as_deref(),
                driven: *driven,
                activity,
            })
            .collect();
        let now = crate::session::now_ms();
        let mut text = tell(&root, &my_checkout, &me.activity(), &siblings, now)
            .filter(|text| me.tell(text))
            .unwrap_or_default();
        // Codex's PreToolUse context isn't known to reach it (backlog #67), so it
        // hears what others changed in the files it changed on its next prompt.
        if me.agent_behind().as_deref() == Some("codex") {
            let foreign = me.foreign();
            for file in &foreign.mine {
                if let Some(warn) = crate::overlap::warning(&foreign, file, None, |k| me.tell(k)) {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(&warn);
                }
            }
        }
        // A conflict it doesn't own: who does, and to build around it (#349).
        if let Some(says) = crate::overlap::instruction(&me.foreign(), |k| me.tell(k)) {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&says);
        }
        // A definition its new code relies on, changing on another agent's
        // branch (#351).
        if let Some(says) = crate::contract::note(&me.foreign().tripwires, |k| me.tell(k)) {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&says);
        }
        // Adopted into the backlog, or its finds accepted, since its last prompt:
        // said once, first.
        let adopted = me
            .take_adopted()
            .and_then(|item| self.backlog.locked().get(item).ok());
        let mut said: Vec<String> = adopted
            .map(|item| valkyrie_context::backlog::adopted(&item))
            .into_iter()
            .collect();
        said.extend(self.accepted_for(&me));
        said.extend(self.comments_for(&me));
        said.extend(me.take_merged());
        said.extend(self.answers_for(&me));
        // A second look its hooks haven't handed over on a tool call (#352).
        let pending = valkyrie_context::ghost::pending(&self.host.socket, id);
        if let Some(look) = valkyrie_context::ghost::claim(&pending) {
            me.ghost_delivered();
            said.push(look);
        }
        // A peer's fix for its last failure, if no tool call claimed it (#353).
        let fix = valkyrie_context::peerfix::pending(&self.host.socket, id);
        if let Some(fix) = valkyrie_context::peerfix::claim(&fix) {
            said.push(fix);
        }
        if !said.is_empty() {
            if !text.is_empty() {
                said.push(text);
            }
            text = said.join("\n");
        }
        // The supervisor session hears the whole roster on every prompt:
        // it's what it works from.
        if me.is_supervisor() {
            let roster = self.roster(id);
            text = match text.is_empty() {
                true => roster,
                false => format!("{roster}\n{text}"),
            };
        }
        Ok(Reply::Text { text })
    }

    /// Which sessions' corrections are read (DESIGN §6.3); only a human changes it.
    pub(crate) fn auto(
        &self,
        mode: Option<valkyrie_proto::AutoMode>,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        let dir = &self.host.context_dir;
        if let Some(mode) = mode {
            self.vouch(peer, "changing what Valkyrie reads")?;
            crate::extract::set_mode(dir, mode)?;
        }
        Ok(Reply::Text {
            text: crate::extract::mode(dir).as_str().to_owned(),
        })
    }

    /// Every active policy and habit that kept going lately, with how often it
    /// was overridden and what the user said instead (backlog #309).
    pub(crate) fn overrides(&self) -> Reply {
        use valkyrie_context::outcome;
        let now = now_secs();
        let store = self.context.locked();
        let policies = store
            .projects()
            .iter()
            .flat_map(|root| {
                let records = store.outcomes(root, now);
                let mut found: Vec<_> = store
                    .load(root)
                    .iter()
                    .filter(|d| {
                        d.status == valkyrie_proto::DecisionStatus::Active
                            && d.kind == valkyrie_proto::DecisionKind::Policy
                    })
                    .filter_map(|d| outcome::summary(&records, d, outcome::SHOW_QUOTED))
                    .collect();
                found.sort_by_key(|p| p.id);
                found
            })
            .collect();
        Reply::Overrides { policies }
    }

    /// The review queue (backlog #550): a card per active decision of the
    /// project holding `cwd` and the user's habits, or of every project. The
    /// logs are read under the store's lock; git runs after it, off this thread.
    pub(crate) async fn decision_cards(&self, cwd: Option<PathBuf>) -> Result<Reply> {
        let now = now_secs();
        let user = valkyrie_context::project::user();
        let projects: Vec<_> = {
            let store = self.context.locked();
            let roots = match &cwd {
                Some(cwd) => {
                    let root = valkyrie_context::project::root(cwd);
                    let mut roots = vec![root.clone()];
                    if root != user {
                        roots.push(user.clone());
                    }
                    roots
                }
                None => store.projects(),
            };
            roots
                .into_iter()
                .map(|root| {
                    let decisions = store.load(&root);
                    let logs = store.review_logs(&root, &decisions, now);
                    (root, decisions, logs)
                })
                .collect()
        };
        let cards = tokio::task::spawn_blocking(move || {
            let mut all: Vec<_> = projects
                .iter()
                .flat_map(|(root, decisions, logs)| {
                    valkyrie_context::evidence::project_cards(root, decisions, logs, now)
                })
                .collect();
            valkyrie_context::evidence::sort(&mut all);
            all
        })
        .await?;
        Ok(Reply::DecisionCards { cards })
    }

    /// The decisions of the project holding `cwd`, or of every project.
    pub(crate) fn decisions(&self, cwd: Option<PathBuf>, peer: Option<Peer>) -> Reply {
        let agent = self.caller(peer).agent.is_some();
        let store = self.context.locked();
        let decisions = match cwd {
            Some(cwd) => store.load(&valkyrie_context::project::root(&cwd)),
            None => store
                .projects()
                .iter()
                .flat_map(|root| store.load(root))
                .collect(),
        };
        let stale = self.stale.locked();
        let decisions = decisions
            .into_iter()
            .map(|mut d| {
                d.fresh.review = flag(&stale, &d);
                if agent {
                    withhold(&mut d);
                }
                d
            })
            .collect();
        Reply::Decisions { decisions }
    }

    /// Works out which active decisions may be out of date (DESIGN §6.4), every
    /// project at once; `git` runs off the async threads.
    pub(crate) async fn check_stale(&self, only: Option<PathBuf>, fresh: std::time::Duration) {
        // One check at a time: the timer, the CLI and MCP calls would only repeat it.
        let _one = self.stale_check.lock().await;
        let roots: Vec<PathBuf> = match only {
            Some(root) => vec![root],
            None => self.context.locked().projects(),
        };
        // Checked lately, at the same `HEAD`: nothing can have changed but the clock.
        let heads = tokio::task::spawn_blocking(move || {
            roots
                .into_iter()
                .map(|r| {
                    let head = valkyrie_context::project::head(&r);
                    (r, head)
                })
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        let roots: Vec<(PathBuf, Option<String>)> = {
            let checked = self.stale_checked.locked();
            heads
                .into_iter()
                .filter(|(r, head)| {
                    checked
                        .get(r)
                        .is_none_or(|(at, was)| at.elapsed() >= fresh || was != head)
                })
                .collect()
        };
        if roots.is_empty() {
            return;
        }
        let now = now_secs();
        // Skills no agent read while the project was worked in:
        // asked about first, and retired only once the question went unanswered
        // for long, so they don't pile up. Counting only: no model.
        let mut idle = Vec::new();
        let mut active = Vec::new();
        {
            use valkyrie_context::skill;
            let store = self.context.locked();
            for (root, _) in &roots {
                let used = store.skill_use(root);
                let mut flagged = std::collections::BTreeMap::new();
                let mut gone = Vec::new();
                for d in store.load(root) {
                    if let Some(days) = skill::idle(&d, &used, now) {
                        if skill::retire_due(&d, &used, now) {
                            gone.push(d);
                            continue;
                        }
                        let asked = used.flagged.get(&(d.id, d.updated)).copied().unwrap_or(now);
                        flagged.insert((d.id, d.updated), asked);
                        let left =
                            (asked + skill::ASKED_DAYS * 86_400).saturating_sub(now) / 86_400;
                        idle.push((
                            (d.project.clone(), d.id),
                            (
                                format!(
                                    "no agent read it in {days} days of work here; keep it, or retire it (retired in {left} days if left unread)"
                                ),
                                d.updated,
                            ),
                        ));
                    }
                    if d.status == valkyrie_proto::DecisionStatus::Active {
                        active.push(d);
                    }
                }
                for d in &gone {
                    match store.review(root, d.id, &ReviewAction::Retire, None, None, now) {
                        Ok(_) => tracing::info!(id = d.id, "retired a skill no agent read"),
                        Err(e) => {
                            tracing::warn!(id = d.id, "couldn't retire an unread skill: {e:#}")
                        }
                    }
                }
                // Only what's idle now stays flagged: a read, a confirmation or an
                // edit asks afresh next time.
                if used.since != 0 && used.flagged != flagged {
                    let saved = store.update_skill_use(root, now, |u| u.flagged = flagged);
                    if let Err(e) = saved {
                        tracing::warn!("couldn't note idle skills: {e:#}");
                    }
                }
            }
        }
        let mut found = tokio::task::spawn_blocking(move || {
            active
                .into_iter()
                .filter_map(|d| {
                    let why = valkyrie_context::stale::review(&d.project, &d, now)?;
                    Some(((d.project.clone(), d.id), (why, d.updated)))
                })
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        // A skill both changed and unread: the staleness says more.
        for (key, why) in idle {
            if !found.iter().any(|(k, _)| *k == key) {
                found.push((key, why));
            }
        }
        {
            let mut stale = self.stale.locked();
            stale.retain(|(root, _), _| !roots.iter().any(|(r, _)| r == root));
            stale.extend(found);
            let mut checked = self.stale_checked.locked();
            for (root, head) in roots {
                checked.insert(root, (std::time::Instant::now(), head));
            }
        }
        self.refresh_proposals();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use valkyrie_proto::{Decision, DecisionStatus};

    fn decision(status: &str) -> Decision {
        serde_json::from_value(serde_json::json!({
            "id": 1, "project": "/r", "title": "Cut a release", "body": "1. run it",
            "kind": "skill", "status": status, "created": 1, "updated": 1,
        }))
        .unwrap()
    }

    /// A process left behind by a session, outside its tree and terminal (a
    /// shell that backgrounded it and exited, in a session of its own), as
    /// `setsid valk web &` or a tmux server leaves one. Its pid.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn left_behind(session: &str, stamp: Option<u64>, socket: &Path) -> i32 {
        use std::os::unix::process::CommandExt;
        let mut sh = std::process::Command::new("sh");
        sh.args(["-c", "sleep 30 >/dev/null 2>&1 & echo $!"])
            .env("VALK_SESSION", session)
            .env_remove(crate::session::STARTED_ENV)
            .env("VALK_SOCKET", socket)
            .stdin(std::process::Stdio::null());
        if let Some(stamp) = stamp {
            sh.env(crate::session::STARTED_ENV, stamp.to_string());
        }
        // SAFETY: setsid is async-signal-safe.
        unsafe {
            sh.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let out = sh.output().unwrap();
        String::from_utf8(out.stdout)
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn a_process_that_left_its_session_still_counts_as_its_sessions() {
        use valkyrie_proto::{Size, SpawnSpec};
        let dir = std::env::temp_dir().join(format!("valkyrie-left-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("v.sock");
        let (registry, _) = crate::new_registry(
            socket.clone(),
            &dir.join("state"),
            Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        let spawn = || {
            let spec = SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                cwd: Some(dir.clone()),
                name: None,
                size: Size { cols: 40, rows: 10 },
                env: Vec::new(),
                worktree: None,
                hidden: false,
                ..Default::default()
            };
            let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
                panic!("no session");
            };
            registry.get(info.id).unwrap()
        };
        let agents = spawn();
        agents.driven_by("claude");
        let humans = spawn();
        // Ids are used again after a restart; the stamp tells the sessions apart.
        let (a, h) = (agents.id.to_string(), humans.id.to_string());
        let earlier = left_behind(&h, Some(humans.created_unix() - 60), &socket);
        // From a session started before sessions were stamped.
        let unstamped = left_behind(&h, None, &socket);
        let from_agents = left_behind(&a, Some(agents.created_unix()), &socket);
        let from_humans = left_behind(&h, Some(humans.created_unix()), &socket);
        let from_closed = left_behind("999", Some(humans.created_unix()), &socket);
        let elsewhere = Path::new("/elsewhere.sock");
        let from_elsewhere = left_behind(&a, Some(agents.created_unix()), elsewhere);
        let who = |pid: i32| {
            let c = registry.caller(Some(Peer {
                pid,
                started: foreground::started(pid),
            }));
            (c.agent, c.session.map(|s| s.id))
        };
        let closed = Some("a process from a closed session".to_string());
        assert_eq!(who(from_agents), (Some("claude".into()), Some(agents.id)));
        assert_eq!(who(from_humans), (None, Some(humans.id)));
        assert_eq!(who(from_closed), (closed.clone(), None));
        assert_eq!(who(earlier), (closed.clone(), None));
        assert_eq!(who(unstamped), (closed, None));
        // Another daemon's session: nothing to go on here, so whatever the
        // OS's tree and tty say, as before (detached on Linux; macOS may still
        // report a terminal after setsid).
        let (agent, session) = who(from_elsewhere);
        assert_eq!(session, None);
        assert!(!matches!(
            agent.as_deref(),
            Some("claude" | "a process from a closed session")
        ));
        for pid in [
            earlier,
            unstamped,
            from_agents,
            from_humans,
            from_closed,
            from_elsewhere,
        ] {
            // SAFETY: a plain signal to a process this test left behind.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        for s in [agents, humans] {
            s.kill();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The daemon's web server speaks for the devices the user paired, whoever
    /// started the daemon (backlog #327): an agent's shell, or one in a session
    /// that has closed since. A `--dev` daemon's takes the public `dev-token`,
    /// so there it still counts as the agent above it (ADR-0010).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn paired_devices_are_the_user_when_an_agents_shell_started_the_daemon() {
        use std::io::BufRead as _;
        use std::os::unix::process::CommandExt as _;
        let _one = crate::web::ONE_SERVER.locked();
        let dir = std::env::temp_dir().join(format!("valkyrie-bridge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let registry = |name: &str, dev: bool| {
            let dir = dir.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let (registry, _) = crate::new_registry(
                dir.join("v.sock"),
                &dir.join("state"),
                Path::new("/bin/true"),
                1,
                0,
                7,
                dev,
            )
            .unwrap();
            registry
        };
        let (real, dev) = (registry("real", false), registry("dev", true));
        // A `claude` with the web server below it, as the daemon it started has.
        let mut claude = std::process::Command::new("sh")
            .arg0("claude")
            .args(["-c", "sleep 30 >/dev/null 2>&1 & echo $!; wait"])
            .env_remove("VALK_SESSION")
            .stdout(std::process::Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let mut line = String::new();
        std::io::BufReader::new(claude.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let under_claude: i32 = line.trim().parse().unwrap();
        let from_closed = left_behind("999", Some(1), &dir.join("real/v.sock"));
        let who = |registry: &Registry, pid: i32| {
            registry.caller(Some(Peer {
                pid,
                started: foreground::started(pid),
            }))
        };

        // Any other process there is the agent's.
        let other = who(&real, under_claude);
        assert_eq!(
            (other.agent.as_deref(), other.bridge),
            (Some("claude"), false)
        );

        for pid in [under_claude, from_closed] {
            crate::web::server(Some(pid as u32));
            let bridge = who(&real, pid);
            assert_eq!((bridge.agent.as_deref(), bridge.bridge), (None, true));
            bridge.vouch("changing the web server").unwrap();
            // For its devices, not for a pairing of its own.
            assert!(bridge.vouch_in_person("pairing a phone").is_err());
        }
        crate::web::server(Some(under_claude as u32));
        let public = who(&dev, under_claude);
        assert_eq!(
            (public.agent.as_deref(), public.bridge),
            (Some("claude"), false)
        );
        crate::web::server(None);

        // SAFETY: plain signals to the group and the process this test started.
        unsafe {
            libc::kill(-(claude.id() as i32), libc::SIGKILL);
            libc::kill(from_closed, libc::SIGKILL);
        }
        claude.wait().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Nothing an unattended run starts is the user (backlog #451): a plain
    /// command job's script can't merge, ship or accept, though a shell in an
    /// ordinary session is someone at a keyboard.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn an_unattended_runs_programs_are_never_the_user() {
        use valkyrie_proto::{Size, SpawnSpec, Unattended};
        let dir = std::env::temp_dir().join(format!("valkyrie-unattended-{}", std::process::id()));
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
        let spawn = |unattended: Option<Unattended>| {
            let spec = SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                cwd: Some(dir.clone()),
                size: Size { cols: 40, rows: 10 },
                unattended,
                ..Default::default()
            };
            let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
                panic!("no session");
            };
            registry.get(info.id).unwrap()
        };
        let job = spawn(Some(Unattended {
            job: "backup".into(),
            job_name: None,
            push: Default::default(),
            quiet: false,
            ..Default::default()
        }));
        let desk = spawn(None);
        let who = |s: &Arc<Session>| {
            let pid = s.pid().unwrap() as i32;
            registry
                .caller(Some(Peer {
                    pid,
                    started: foreground::started(pid),
                }))
                .agent
        };
        assert_eq!(who(&job).as_deref(), Some("an unattended run"));
        assert_eq!(who(&desk), None);
        let refused = registry
            .caller(Some(Peer {
                pid: job.pid().unwrap() as i32,
                started: foreground::started(job.pid().unwrap() as i32),
            }))
            .vouch("merging a pull request")
            .unwrap_err();
        assert!(refused.to_string().contains("is for the user"), "{refused}");
        for s in [job, desk] {
            s.kill();
        }
        registry.host.reports.wait_filed(1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn lessons_list_every_projects_newest_first_and_forgetting_drops_one() {
        let dir = std::env::temp_dir().join(format!("valkyrie-lessons-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (api, web) = (dir.join("api"), dir.join("web"));
        for repo in [&api, &web] {
            std::fs::create_dir_all(repo.join(".git")).unwrap();
        }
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
        let label = |repo: &Path, call: &str, text: &str, at: u64| {
            let root = valkyrie_context::project::root(repo);
            let new = valkyrie_context::labels::NewLabel {
                conversation: "3a345b16-fa32".into(),
                call: call.into(),
                text: text.into(),
                sig: "d51a2d6a955ae9cc".into(),
                by: "valkyrie".into(),
                session: Some("#271".into()),
                commit: Some("abc1234".into()),
                cwd: root.clone(),
            };
            registry.context.locked().label(&root, new, at).unwrap();
        };
        label(&api, "toolu_01A", "Use gh api --jq", 1);
        label(&web, "toolu_01B", "Talk over the raw socket", 2);
        let Reply::Lessons { lessons } = registry.lessons(None) else {
            panic!("not lessons");
        };
        let calls: Vec<&str> = lessons.iter().map(|l| l.label.call.as_str()).collect();
        assert_eq!(calls, ["toolu_01B", "toolu_01A"]);
        assert_eq!(lessons[1].project, valkyrie_context::project::root(&api));
        assert_eq!(lessons[0].label.session, "#271");
        // One project's, as the CLI would ask from inside it.
        let Reply::Lessons { lessons } = registry.lessons(Some(&api)) else {
            panic!("not lessons");
        };
        assert_eq!(lessons.len(), 1);
        // Forgotten by the ref a row carries: gone from the list.
        let moment = valkyrie_proto::Label::moment_ref("3a345b16-fa32", "toolu_01A");
        registry.forget_label(&api, &moment, None).unwrap();
        let Reply::Lessons { lessons } = registry.lessons(None) else {
            panic!("not lessons");
        };
        assert_eq!(lessons.len(), 1);
        assert_eq!(lessons[0].label.call, "toolu_01B");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agents_get_a_proposals_title_but_not_its_body() {
        let mut proposed = decision("proposed");
        withhold(&mut proposed);
        assert_eq!(proposed.title, "Cut a release");
        assert_eq!(proposed.body, WITHHELD);
        for status in ["active", "retired"] {
            let mut d = decision(status);
            withhold(&mut d);
            assert_eq!(d.body, "1. run it");
            assert_eq!(d.status, DecisionStatus::parse(status).unwrap());
        }
    }

    fn caller(agent: Option<&str>, bridge: bool, desktop: bool) -> Caller {
        Caller {
            agent: agent.map(str::to_owned),
            session: None,
            bridge,
            desktop,
        }
    }

    /// A pairing code goes to a person at the process that asked: at its
    /// terminal, or at the desktop app's window, and to nothing else.
    #[test]
    fn a_pairing_is_vouched_for_at_a_terminal_or_the_desktop_apps_window() {
        let what = valkyrie_proto::VOUCH_DESKTOP_PAIRING;
        assert!(caller(None, false, false).vouch_in_person(what).is_ok());
        // The app from a dock: no terminal, but someone pressed Pair in it.
        let app = caller(Some("the desktop app"), false, true);
        assert!(app.vouch_in_person(what).is_ok());
        // Its own pairing only: not a phone's, not a browser's, not the setup's.
        for other in [
            "pairing a phone",
            "pairing this browser",
            "setting up the web app",
        ] {
            let refused = app.vouch_in_person(other).unwrap_err().to_string();
            assert!(refused.contains("not the desktop app"), "{refused}");
        }
        // And it is no human for anything else: decisions stay the user's.
        let refused = app.vouch("reviewing decisions").unwrap_err().to_string();
        assert!(refused.contains("not the desktop app"), "{refused}");
        for other in [
            caller(Some("claude"), false, false),
            caller(Some("detached"), false, false),
            caller(None, true, false),
        ] {
            assert!(other.vouch_in_person(what).is_err());
        }
    }
}
