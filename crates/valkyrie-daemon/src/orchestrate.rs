//! A feature's orchestrator, kept driving (backlog #427). The agent on an item
//! with pieces acts only during its own turn, so the daemon wakes it when one of
//! its pieces needs a move: it stopped, asked something in its reply, went red or
//! green, finished, or became ready to start. What it's told is what Flow shows
//! (`valkyrie_proto::flow`), so it and the user see the same thing.
//!
//! The changes of a moment go in one message, typed only while the orchestrator
//! rests, five minutes after a question to the user at the soonest, never with the supervisor or Context off
//! or the week's quota spent. A state is told once, so nothing repeats while
//! nothing moves. A piece waiting on a permission or a dialog is the user's and
//! isn't told.
//!
//! While it lives, its pieces are its own to start (`driven`): the ready watcher
//! and chain-continue leave them. The sessions of its finished pieces are closed
//! once they've been clean for as long as auto-close waits.

use crate::Registry;
use crate::lock::Locked;
use crate::session::Typed;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use valkyrie_context::backlog::{self, Lead};
use valkyrie_context::project;
use valkyrie_proto::flow::{self, Branch, FlowState, Head, Seen};
use valkyrie_proto::{
    AgentState, Doc, DocKind, Item, ItemStatus, PromptSent, SessionId, SessionInfo, WorkSide,
};

const EVERY: Duration = Duration::from_secs(5);
/// How long news holds still before it's told, so a policy's step or a second
/// piece's stop comes first.
const SETTLE: Duration = Duration::from_secs(15);
/// After a key in the orchestrator's session, its composer may hold a draft.
const TYPING: Duration = Duration::from_secs(60);
/// How long its question to the user holds news back: longer, and one question
/// would stop the whole feature.
const ASKED: Duration = Duration::from_secs(5 * 60);
/// How long news that didn't send waits before it's typed again: it may still be
/// in the input box, for whoever looks to send.
const UNSENT: Duration = Duration::from_secs(5 * 60);
/// How long the orchestrator's row says what woke it.
const SHOWN_SECS: u64 = 30 * 60;

/// By piece: what to tell of it, and the key that says whether it was told.
type News = BTreeMap<u32, (String, String)>;

/// Kept in `<state>/orchestrate.json`, so a restart doesn't tell it all again.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Book {
    /// By feature.
    features: HashMap<u32, Told>,
    /// The sessions `Registry::led` last named, to publish the moves when one
    /// becomes the user's just by time passing.
    #[serde(skip)]
    led: HashSet<SessionId>,
    #[serde(skip)]
    path: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Told {
    session: SessionId,
    /// It has been told how to drive: by its launch's brief, or its first wake.
    briefed: bool,
    /// The key last told of each piece.
    pieces: HashMap<u32, String>,
    /// News not told yet, and since when it has read the same.
    #[serde(skip)]
    held: Option<(Vec<String>, Instant)>,
    /// News typed in, not told until its turn begins (backlog #588).
    #[serde(skip)]
    typing: Option<Typing>,
}

struct Typing {
    typed: Typed,
    at: Instant,
    /// The key of each piece in it.
    pieces: Vec<(u32, String)>,
    /// What it says, for the event log.
    reason: String,
    /// Its pieces' numbers, for the orchestrator's row.
    on: String,
}

impl std::fmt::Debug for Typing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Typing")
            .field("pieces", &self.pieces)
            .finish_non_exhaustive()
    }
}

impl Book {
    pub(crate) fn load(path: PathBuf) -> Self {
        let mut book: Book = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        book.path = path;
        book
    }

    fn save(&self) {
        let write = || -> anyhow::Result<()> {
            if let Some(dir) = self.path.parent() {
                valkyrie_proto::ensure_private_dir(dir)?;
            }
            let tmp = self.path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
            Ok(std::fs::rename(&tmp, &self.path)?)
        };
        if let Err(e) = write() {
            tracing::warn!("couldn't save what orchestrators were told: {e:#}");
        }
    }

    /// `session` was launched on `item`: with pieces open, its brief said how to
    /// drive them and which were ready.
    pub(crate) fn launched(&mut self, item: &Item, items: &[Item], session: SessionId) {
        let pieces = item.children(items);
        if pieces.iter().all(|c| c.closed()) {
            return;
        }
        let keyed = pieces.iter().filter_map(|c| match c.kept() {
            true => Some((c.id, KEPT.to_owned())),
            false => ready(c, items).then(|| (c.id, READY.to_owned())),
        });
        let told = Told {
            session,
            briefed: true,
            pieces: keyed.collect(),
            held: None,
            typing: None,
        };
        self.features.insert(item.id, told);
        self.save();
    }

    /// The daemon restarted: what each orchestrator was told goes on under the id
    /// it came back as. `relinked` and `was` are as `Backlog::restored` has them.
    pub(crate) fn restored(
        &mut self,
        relinked: &[(u32, u64)],
        was: &HashMap<(u64, SessionId), SessionId>,
    ) {
        self.features.retain(|id, told| {
            let of = relinked.iter().find(|(item, _)| item == id);
            let now = of.and_then(|(_, boot)| was.get(&(*boot, told.session)));
            if let Some(now) = now {
                told.session = *now;
            }
            now.is_some()
        });
        self.save();
    }
}

/// Whether `now`, the key of a piece's news, only says that a turn ended which
/// `told` was already about: a restored session doesn't know what it last said,
/// so its stop reads plainer than it did (backlog #615).
fn same_stop(told: &str, now: &str) -> bool {
    let turn = now.strip_prefix("stopped: its turn ended ");
    turn.is_some_and(|n| told.rsplit_once(' ').is_some_and(|(_, was)| was == n))
}

const READY: &str = "ready";
/// A piece the user keeps (backlog #572): told along with other news, never on
/// its own. Handed back, it's news.
const KEPT: &str = "kept";
const HANDED_BACK: &str = "handed back";

/// Accepted, nobody on it, waiting on nothing.
fn ready(i: &Item, items: &[Item]) -> bool {
    i.status == ItemStatus::Open
        && i.sessions.is_empty()
        && i.pr.is_none()
        && i.waiting_on(items).is_empty()
}

/// What there is to say of each piece of `root` now. `prompts` counts a session's
/// prompts, so a second stop after another prompt is news again; `settling` says
/// a step on it is still being worked out.
fn news(
    root: &Item,
    me: SessionId,
    branches: &[Branch],
    items: &[Item],
    prompts: &dyn Fn(SessionId) -> u64,
    settling: &dyn Fn(SessionId) -> bool,
) -> News {
    let mut out = News::new();
    for c in root.children(items) {
        let name = format!("#{} {}", c.number, backlog::one_line(&c.title));
        if c.closed() {
            let is = c.status.as_str();
            out.insert(c.id, (is.to_owned(), format!("{name}: {is}")));
            continue;
        }
        if c.kept() {
            let line = format!("{name}: {}, leave it to them", backlog::KEPT);
            out.insert(c.id, (KEPT.to_owned(), line));
            continue;
        }
        if ready(c, items) {
            out.insert(c.id, (READY.to_owned(), format!("{name}: ready to start")));
            continue;
        }
        let Some(b) = branches.iter().find(|b| b.item.id == c.id) else {
            continue;
        };
        let on = b.session.map(|s| s.id);
        if on == Some(me)
            || on.is_some_and(settling)
            || b.session.is_some_and(|s| {
                // At a dialog, or mid-turn: there's nothing to do about it yet.
                matches!(
                    s.status.state,
                    AgentState::NeedsInput | AgentState::Working | AgentState::Paused
                )
            })
        {
            continue;
        }
        let word = match b.state {
            // Finished or partway, its agent stopped, and what's next is this one's call.
            FlowState::Stopped | FlowState::Review => "stopped",
            // Merged, it ships by itself or by the user: nothing for the orchestrator.
            FlowState::NeedsYou if b.stage == flow::FlowStage::Done => continue,
            FlowState::NeedsYou => "waits",
            FlowState::Blocked => "blocked",
            FlowState::Working | FlowState::Waiting | FlowState::Done => continue,
        };
        let detail: String = backlog::one_line(&b.detail).chars().take(200).collect();
        let at = on.map_or(String::new(), |id| format!(" (session {id})"));
        let key = format!("{word}: {detail} {}", on.map_or(0, prompts));
        out.insert(c.id, (key, format!("{name}: {word}: {detail}{at}")));
    }
    out
}

impl Registry {
    /// The orchestrator of each feature with one: the live agent session on the
    /// feature's own item, by the item's id. One that went on to a piece of the
    /// feature still drives it.
    fn orchestrator_of(&self, root: &Item, items: &[Item]) -> Option<SessionId> {
        if root.closed() || root.boot != self.boot || root.children(items).is_empty() {
            return None;
        }
        root.sessions.iter().rev().copied().find(|id| {
            let live = self
                .get(*id)
                .is_ok_and(|s| !s.exited() && s.agent_behind().is_some() && s.runs_agent());
            live && self
                .item_of_in(items, *id)
                .is_some_and(|on| on.id == root.id || on.parent == Some(root.id))
        })
    }

    /// Whether `session` (its boot and id) drives the feature `item` is an open
    /// piece of. The supervisor being off only stops the waking.
    pub(crate) fn drives(
        &self,
        session: Option<(u64, SessionId)>,
        item: &Item,
        items: &[Item],
    ) -> bool {
        let root = item.parent.and_then(|p| items.iter().find(|i| i.id == p));
        !item.closed()
            && session.is_some()
            && root
                .and_then(|r| self.orchestrator_of(r, items))
                .map(|id| (self.boot, id))
                == session
    }

    /// Every piece of a feature a live agent drives, with that agent's session.
    /// None with the supervisor or Context off: nothing would wake it then.
    pub(crate) fn driven(&self, items: &[Item]) -> HashMap<u32, SessionId> {
        if !self.may_type() {
            return HashMap::new();
        }
        let roots: HashSet<u32> = items.iter().filter_map(|i| i.parent).collect();
        let by: HashMap<u32, SessionId> = items
            .iter()
            .filter(|i| roots.contains(&i.id))
            .filter_map(|r| Some((r.id, self.orchestrator_of(r, items)?)))
            .collect();
        items
            .iter()
            .filter_map(|i| Some((i.id, *by.get(&i.parent?)?)))
            .collect()
    }

    /// The sessions on pieces whose orchestrator has what they ask for, as Flow
    /// shows it (`flow::led`).
    pub(crate) fn led(&self, items: &[Item]) -> HashSet<SessionId> {
        let driven = self.driven(items);
        if driven.is_empty() {
            return HashSet::new();
        }
        let now = crate::session::now_ms();
        self.listed()
            .iter()
            .filter(|s| !s.exited())
            .map(|s| s.info())
            .filter(|info| {
                self.item_of_in(items, info.id).is_some_and(|on| {
                    let lead = driven.get(&on.id).and_then(|id| self.get(*id).ok());
                    let review = on.pr.as_deref().and_then(|url| self.review_shown(url));
                    lead.is_some_and(|l| {
                        flow::led(&on, Some(info), review.as_ref(), &l.info(), now)
                    })
                })
            })
            .map(|info| info.id)
            .collect()
    }

    /// Publishes the moves again when a piece became the user's, or stopped being.
    fn hand_back(&self, items: &[Item]) {
        let led = self.led(items);
        let mut book = self.orchestrators.locked();
        if book.led != led {
            book.led = led;
            self.host.changed.notify_one();
        }
    }

    pub(crate) fn may_type(&self) -> bool {
        let sup = self.supervisor.locked();
        sup.on() && sup.context_on.unwrap_or(crate::supervise::context_on)()
    }

    /// Who drives the feature `item` is a piece of, for its brief.
    pub(crate) fn lead_of(&self, item: &Item, items: &[Item]) -> Lead {
        let Some(root) = item.parent.and_then(|p| items.iter().find(|i| i.id == p)) else {
            return Lead::default();
        };
        // A doc is tied to the item its session joined last, so one the
        // orchestrator wrote may sit under a piece it took (#587). It's known by
        // its conversation, or by the name its launch gave it: a restart renumbers
        // sessions and leaves the feature linked to none.
        let wrote: Vec<u32> = self
            .orchestrator_of(root, items)
            .and_then(|id| self.get(id).ok())
            .map(|s| self.plans_of(&s).iter().map(|p| p.id).collect())
            .unwrap_or_default();
        let launched_as = format!("#{} ", root.number);
        let of_feature = |d: &Doc| {
            d.item == Some(root.id)
                || (root.children(items).iter().any(|c| d.item == Some(c.id))
                    && (wrote.contains(&d.id)
                        || d.session
                            .as_ref()
                            .is_some_and(|s| s.starts_with(&launched_as))))
        };
        let docs = self.docs.locked().list().unwrap_or_default();
        Lead {
            session: (!item.kept())
                .then(|| self.driven(items).get(&item.id).copied())
                .flatten(),
            docs: docs
                .into_iter()
                .filter(|d| d.kind == DocKind::Plan && d.id > 0 && of_feature(d))
                .map(|d| (d.id, d.title))
                .collect(),
        }
    }

    /// One look at every feature with an orchestrator: tells it what moved.
    pub(crate) fn orchestrate_tick(&self, settle: Duration) {
        let items = self.backlog.locked().load();
        self.hand_back(&items);
        if !self.may_type() {
            return;
        }
        let sessions: Vec<SessionInfo> = self.listed().iter().map(|s| s.info()).collect();
        let mut settling = HashSet::new();
        let mut flags = HashMap::new();
        for s in &sessions {
            let flag = self.get(s.id).ok().and_then(|x| self.flag_of(&x, s.id));
            if let Some(flag) = flag {
                if flag.working {
                    settling.insert(s.id);
                }
                flags.insert(s.id, flag.reason);
            }
        }
        let prs = self.watching.locked().all();
        let panels = flow::flow(Seen {
            items: &items,
            sessions: &sessions,
            boot: self.boot,
            flags: &flags,
            prs: &prs,
            // Past the time a piece's stop reads as the orchestrator's: that stop
            // is the news.
            now_ms: u64::MAX,
        });
        let mut live = HashSet::new();
        for p in &panels {
            let Head::Feature { root, .. } = &p.head else {
                continue;
            };
            let Some(me) = self.orchestrator_of(root, &items) else {
                continue;
            };
            live.insert(root.id);
            let prompts = |id| self.get(id).map_or(0, |s| s.prompts());
            let mut now = news(root, me, &p.branches, &items, &prompts, &|id| {
                settling.contains(&id)
            });
            for (id, (_, line)) in &mut now {
                let piece = items.iter().find(|i| i.id == *id);
                if let Some(said) = piece.and_then(|i| self.review_said(i)) {
                    line.push_str(&format!("; {said}"));
                }
            }
            self.tell(root, me, now, &items, settle);
        }
        let mut book = self.orchestrators.locked();
        let before = book.features.len();
        // A feature between orchestrators starts over with the next one.
        book.features.retain(|id, _| live.contains(id));
        if book.features.len() != before {
            book.save();
        }
    }

    /// Wakes `me` with what of `now` it hasn't been told, once that has held
    /// still and it can be typed into.
    fn tell(&self, root: &Item, me: SessionId, mut now: News, items: &[Item], settle: Duration) {
        let Ok(session) = self.get(me) else { return };
        let mut book = self.orchestrators.locked();
        if book.features.get(&root.id).is_none_or(|t| t.session != me) {
            // It took the item, or an older daemon launched it. It knows where
            // things stand but not that the pieces nobody's on are its to start.
            let pieces = now
                .iter()
                .filter(|(_, (key, _))| key != READY && key != KEPT);
            let told = Told {
                session: me,
                pieces: pieces.map(|(id, (key, _))| (*id, key.clone())).collect(),
                ..Default::default()
            };
            book.features.insert(root.id, told);
            book.save();
        }
        let told = book.features.get_mut(&root.id).expect("just put there");
        if let Some(t) = &told.typing {
            match session.went(&t.typed) {
                None => return,
                Some(PromptSent::Began) => {
                    let t = told.typing.take().expect("just seen");
                    told.pieces.extend(t.pieces);
                    told.briefed = true;
                    book.save();
                    session.report(Some(t.on), SHOWN_SECS);
                    session.log_step(json!({
                        "trigger": "pieces",
                        "reason": t.reason,
                        "action": "wake",
                        "auto": true,
                    }));
                    tracing::info!(session = me, item = root.id, "woke an orchestrator");
                }
                Some(_) if t.at.elapsed() < UNSENT.min(settle * 20) => return,
                Some(_) => told.typing = None,
            }
        }
        let told = book.features.get_mut(&root.id).expect("just put there");
        for c in root.children(items) {
            if told.pieces.get(&c.id).is_some_and(|k| k == KEPT) {
                now.entry(c.id).or_insert_with(|| {
                    let line = format!(
                        "#{} {}: the user handed it back to you",
                        c.number,
                        backlog::one_line(&c.title)
                    );
                    (HANDED_BACK.to_owned(), line)
                });
            }
        }
        let fresh: Vec<(&u32, &(String, String))> = now
            .iter()
            .filter(|(id, (key, _))| {
                let was = told.pieces.get(id);
                !was.is_some_and(|was| was == key || same_stop(was, key))
            })
            .collect();
        if fresh.iter().all(|(_, (key, _))| key == KEPT) {
            told.held = None;
            return;
        }
        let keys: Vec<String> = fresh
            .iter()
            .map(|(id, n)| format!("{id} {}", n.0))
            .collect();
        let since = match &told.held {
            Some((held, since)) if *held == keys => *since,
            _ => {
                let at = Instant::now();
                told.held = Some((keys, at));
                at
            }
        };
        let info = session.info();
        let asked = info
            .work
            .as_ref()
            .is_some_and(|w| w.side == Some(WorkSide::AskedYou));
        let drafting = crate::session::now_ms().saturating_sub(info.last_input_ms)
            < TYPING.min(settle * 4).as_millis() as u64;
        let resting = crate::session::now_ms().saturating_sub(info.status.since_ms);
        let hold = asked && resting < ASKED.as_millis() as u64;
        if since.elapsed() < settle || !session.resting() || hold || drafting {
            return;
        }
        let agent = session.agent_behind().unwrap_or_default();
        if let Some(why) = self.quota_why(&agent, crate::session::now_ms() / 1000) {
            tracing::debug!(session = me, why, "orchestrator's news held");
            return;
        }
        let what = format!("news for {}", info.name);
        if (self.memory_held(&format!("news {me}"), &what, Some(me))).is_some() {
            return;
        }
        let root_dir = project::root(&info.cwd);
        let running = self.running(items).get(&root_dir).copied().unwrap_or(0);
        let max = self
            .dispatch
            .locked()
            .max
            .unwrap_or_else(crate::dispatch::max_running);
        let room = format!("{running} of {max} agent sessions running here, you included.");
        let lines: Vec<String> = fresh.iter().map(|(_, (_, line))| line.clone()).collect();
        let numbers: Vec<String> = root
            .children(items)
            .iter()
            .filter(|c| fresh.iter().any(|(id, _)| **id == c.id))
            .map(|c| format!("#{}", c.number))
            .collect();
        let done = root.children(items).iter().all(|c| c.closed());
        let mut text = backlog::woken(root, &lines, &room, told.briefed, done);
        if asked {
            text.push_str("The user hasn't answered your last question yet: it still stands.\n");
        }
        let pieces = fresh
            .iter()
            .map(|(id, (key, _))| (**id, key.clone()))
            .collect();
        told.held = None;
        // A flag it showed was about its own PR; this is the next thing it does.
        told.typing = Some(Typing {
            typed: session.prompt(&text),
            at: Instant::now(),
            pieces,
            reason: lines.join("; "),
            on: format!("on {}", numbers.join(" ")),
        });
    }

    /// Closes the sessions of driven features' finished pieces, with their clean
    /// worktrees, once they've been clean and at rest for `wait` ms. One with work
    /// left in it (uncommitted, unpushed, a PR open, a question) has no close-out
    /// and stays.
    pub(crate) async fn close_driven(self: &Arc<Self>, now: u64, wait: u64) {
        let items = self.backlog.locked().load();
        let driven = self.driven(&items);
        let mut due = Vec::new();
        for s in self.listed() {
            let info = s.info();
            let id = info.id;
            if s.exited() || s.agent_behind().is_none() || info.clients > 0 {
                continue;
            }
            let on: Vec<&Item> = items
                .iter()
                .filter(|i| i.boot == self.boot && i.sessions.contains(&id))
                .collect();
            let finished = !on.is_empty()
                && on.iter().all(|i| {
                    i.status == ItemStatus::Shipped
                        && !i.mine
                        && driven.get(&i.id).is_some_and(|by| *by != id)
                });
            let shipped = on.iter().map(|i| i.updated * 1000).max().unwrap_or(0);
            let since = shipped.max(info.status.since_ms).max(info.last_input_ms);
            let rests = matches!(
                info.status.state,
                AgentState::Idle | AgentState::ReviewReady
            );
            if finished && rests && s.close_out().0.is_some() && now.saturating_sub(since) >= wait {
                due.push(s);
            }
        }
        for s in due {
            let id = s.info().id;
            s.log_step(json!({
                "trigger": "clear",
                "reason": "its piece shipped and nothing is left in it",
                "action": "close",
                "auto": true,
            }));
            match self.close_tidy(id).await {
                Ok(said) => tracing::info!(session = id, said, "closed a finished piece's session"),
                Err(e) => tracing::warn!(session = id, "couldn't close a piece's session: {e:#}"),
            }
        }
    }
}

pub(crate) async fn run(registry: Arc<Registry>) {
    // In a debug build, `$VALK_ORCHESTRATE_MS` for trying it out.
    let settle = std::env::var("VALK_ORCHESTRATE_MS")
        .ok()
        .filter(|_| cfg!(debug_assertions))
        .and_then(|ms| ms.parse().ok())
        .map_or(SETTLE, Duration::from_millis);
    let mut interval = tokio::time::interval(EVERY.min(settle));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        registry.orchestrate_tick(settle);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::session::Session;
    use std::path::Path;
    use valkyrie_proto::{ItemChange, NewItem, Reply, Size, SpawnSpec};

    struct World {
        dir: PathBuf,
        repo: PathBuf,
        registry: Arc<Registry>,
    }

    impl World {
        fn new(tag: &str) -> World {
            let dir = std::env::temp_dir().join(format!("valkyrie-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("app")).unwrap();
            let dir = valkyrie_proto::canonical(&dir).unwrap();
            let repo = dir.join("app");
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["commit", "-q", "--allow-empty", "-m", "init"],
            ] {
                let ok = std::process::Command::new("git")
                    .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                    .args(args)
                    .current_dir(&repo)
                    .status()
                    .unwrap();
                assert!(ok.success());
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
            crate::extract::set_mode(&registry.host.context_dir, valkyrie_proto::AutoMode::Off)
                .unwrap();
            registry.supervisor.locked().context_on = Some(|| true);
            World {
                dir,
                repo,
                registry,
            }
        }

        fn item(&self, parent: Option<u32>, after: &[u32]) -> u32 {
            let b = self.registry.backlog.locked();
            let new = NewItem {
                title: "work".into(),
                cwd: Some(self.repo.clone()),
                parent,
                blocked_by: after.to_vec(),
                ..Default::default()
            };
            let id = b.add(&new, "human", 1).unwrap().id;
            let status = ItemStatus::Open;
            b.change(id, &ItemChange::Status { status }, 1).unwrap();
            id
        }

        /// A stand-in agent on item `id`, at rest.
        fn on(&self, id: u32) -> Arc<Session> {
            self.start(id, vec!["sleep".into(), "30".into()])
        }

        /// One a restarted daemon resumes: its program is called `claude`.
        fn resumable(&self, id: u32) -> Arc<Session> {
            use std::os::unix::fs::PermissionsExt;
            let program = self.dir.join("claude");
            if !program.exists() {
                std::fs::write(&program, "#!/bin/sh\nexec sleep 30\n").unwrap();
                let runs = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(&program, runs).unwrap();
            }
            let s = self.start(id, vec![program.to_str().unwrap().into()]);
            s.set_conversation(Some(format!("c{id}")));
            s
        }

        /// The daemon restarts, not by an upgrade: another boot, and session ids
        /// from 1 again.
        fn restart(&mut self) {
            crate::restore::save_now(&self.registry).unwrap();
            for s in self.registry.all() {
                s.kill();
            }
            let (registry, _) = crate::new_registry(
                self.dir.join("v.sock"),
                &self.dir.join("state"),
                Path::new("/bin/true"),
                1,
                0,
                self.registry.boot + 1,
                false,
            )
            .unwrap();
            registry.supervisor.locked().context_on = Some(|| true);
            crate::restore::restore(&registry, &registry.restore_file);
            self.registry = registry;
        }

        /// The one session on item `id` now.
        fn session_on(&self, id: u32) -> Arc<Session> {
            let item = self.registry.backlog.locked().get(id).unwrap();
            assert_eq!(
                item.boot, self.registry.boot,
                "still linked to the old boot"
            );
            assert_eq!(item.sessions.len(), 1, "{:?}", item.sessions);
            self.registry.get(item.sessions[0]).unwrap()
        }

        fn start(&self, id: u32, command: Vec<String>) -> Arc<Session> {
            let spec = SpawnSpec {
                command,
                cwd: Some(self.repo.clone()),
                name: None,
                size: Size { cols: 80, rows: 10 },
                env: Vec::new(),
                worktree: None,
                hidden: false,
                ..Default::default()
            };
            let Reply::Session { info } = crate::spawn(&self.registry, spec).unwrap() else {
                panic!("no session");
            };
            let b = self.registry.backlog.locked();
            b.launched(id, info.id, self.registry.boot, &[], None, 1)
                .unwrap();
            drop(b);
            let s = self.registry.get(info.id).unwrap();
            s.driven_by("claude");
            stop(&s);
            s
        }

        fn ship(&self, id: u32) {
            let status = ItemStatus::Shipped;
            let b = self.registry.backlog.locked();
            b.change(id, &ItemChange::Status { status }, 2).unwrap();
        }

        /// What `s` was woken with, each time.
        fn woken(&self, s: &Session) -> Vec<String> {
            let log = self
                .dir
                .join(format!("state/sessions/{}.events.jsonl", s.key()));
            std::fs::read_to_string(log)
                .unwrap_or_default()
                .lines()
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                .filter(|v| v["k"] == "supervisor" && v["action"] == "wake")
                .map(|v| v["reason"].as_str().unwrap().to_owned())
                .collect()
        }

        /// `s` takes up the news typed into it, for one turn.
        fn take(&self, s: &Arc<Session>) {
            work(s);
            self.tick();
            stop(s);
        }

        fn tick(&self) {
            self.registry.orchestrate_tick(Duration::ZERO);
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn event(s: &Arc<Session>, name: &str) {
        let v = json!({"hook_event_name": name, "prompt": "go", "last_assistant_message": "ok"});
        s.hook("claude", 1, v);
    }
    fn work(s: &Arc<Session>) {
        event(s, "UserPromptSubmit");
    }
    fn stop(s: &Arc<Session>) {
        event(s, "Stop");
    }

    /// Each move of a piece wakes the orchestrator once, and only at rest: a stop,
    /// a piece now ready, and the end.
    #[tokio::test]
    async fn an_orchestrator_is_woken_once_for_each_move_of_its_pieces() {
        let w = World::new("orchestrate");
        let root = w.item(None, &[]);
        let one = w.item(Some(root), &[]);
        let two = w.item(Some(root), &[one]);
        let (lead, agent) = (w.on(root), w.on(one));
        work(&agent);
        w.tick();
        assert!(w.woken(&lead).is_empty(), "nothing moved");

        stop(&agent);
        w.tick();
        w.tick();
        w.take(&lead);
        w.tick();
        let said = w.woken(&lead);
        assert_eq!(said.len(), 1, "once: {said:?}");
        assert!(said[0].starts_with("#2 work: stopped"), "{said:?}");
        // The same words after another prompt are another stop.
        work(&agent);
        w.tick();
        stop(&agent);
        // Not into its own turn: told when that ends.
        work(&lead);
        w.tick();
        assert_eq!(w.woken(&lead).len(), 1);
        stop(&lead);
        w.tick();
        w.take(&lead);
        assert_eq!(w.woken(&lead).len(), 2);

        // One ships and the next is ready: one message.
        w.ship(one);
        w.tick();
        w.take(&lead);
        let said = w.woken(&lead);
        assert_eq!(said.len(), 3, "{said:?}");
        assert_eq!(said[2], "#2 work: shipped; #3 work: ready to start");
        // The ready one is its to start, not the ready watcher's.
        w.registry.dispatch_tick().await;
        let offered = w.registry.dispatch.locked().pending();
        assert!(offered.is_empty(), "{offered:?}");
        w.registry.supervisor.locked().context_on = Some(|| false);
        w.ship(two);
        w.tick();
        assert_eq!(w.woken(&lead).len(), 3, "Context off");
        w.registry.supervisor.locked().context_on = Some(|| true);
        w.tick();
        w.take(&lead);
        assert_eq!(w.woken(&lead)[3], "#3 work: shipped");
    }

    /// A shell the orchestrator opened, on the feature's item after it, isn't
    /// taken for the orchestrator: the news goes on to the agent (backlog #645).
    #[tokio::test]
    async fn a_shell_on_the_feature_is_not_its_orchestrator() {
        let w = World::new("orchestrate-shell");
        let root = w.item(None, &[]);
        let one = w.item(Some(root), &[]);
        let (lead, agent) = (w.on(root), w.on(one));
        let spec = SpawnSpec {
            command: vec!["sleep".into(), "30".into()],
            cwd: Some(w.repo.clone()),
            size: Size { cols: 80, rows: 10 },
            ..Default::default()
        };
        let Reply::Session { info } = crate::spawn(&w.registry, spec).unwrap() else {
            panic!("no session");
        };
        let shell = w.registry.get(info.id).unwrap();
        shell.driven_by("claude");
        {
            let b = w.registry.backlog.locked();
            b.taken(root, info.id, w.registry.boot, &[], None, None, None, 2)
                .unwrap();
            assert_eq!(b.get(root).unwrap().sessions, [lead.id, shell.id]);
        }
        work(&agent);
        w.tick();
        stop(&agent);
        w.tick();
        w.take(&lead);
        assert_eq!(w.woken(&lead).len(), 1);
        assert!(w.woken(&shell).is_empty());
    }

    /// What a piece asks is its orchestrator's, not a move of the user's, until it
    /// hands it over or goes away (#574).
    #[tokio::test]
    async fn a_piece_asks_its_orchestrator_before_the_user() {
        let w = World::new("orchestrate-led");
        let root = w.item(None, &[]);
        let one = w.item(Some(root), &[]);
        let (lead, agent) = (w.on(root), w.on(one));
        work(&agent);
        let asks =
            json!({"hook_event_name": "Stop", "last_assistant_message": "Shall I go ahead?"});
        agent.hook("claude", 1, asks);
        w.registry.reclassify(&agent);
        let from_piece = || {
            let moves = w.registry.compute_moves();
            moves.iter().any(|m| m.from.contains(&agent.key()))
        };
        assert!(!from_piece(), "{:?}", w.registry.compute_moves());
        w.registry.supervisor.locked().context_on = Some(|| false);
        assert!(from_piece(), "nothing would wake the orchestrator");
        w.registry.supervisor.locked().context_on = Some(|| true);
        assert!(!from_piece());
        w.registry.sessions.locked().remove(&lead.info().id);
        assert!(from_piece(), "its orchestrator is gone");
    }

    /// Backlog #758: a session and a move say how many items wait behind theirs, and
    /// one more or one fewer has the queue sent again.
    #[tokio::test]
    async fn what_waits_behind_an_item_is_counted_and_kept_up_to_date() {
        let w = World::new("orchestrate-holds");
        let r = &w.registry;
        let (free, held) = (w.item(None, &[]), w.item(None, &[]));
        let next = w.item(None, &[held]);
        let (first, agent) = (w.on(free), w.on(held));
        let ends = json!({"hook_event_name": "Stop", "last_assistant_message": "Shall I?"});
        for s in [&first, &agent] {
            work(s);
            s.hook("claude", 1, ends.clone());
            r.reclassify(s);
        }
        let moves = || {
            let moves = r.compute_moves();
            let said = moves.iter().map(|m| (m.from[0].clone(), m.holds));
            said.collect::<Vec<_>>()
        };
        assert_eq!(moves(), [(agent.key(), 1), (first.key(), 0)]);
        let sent_again = async || {
            let changed = r.host.changed.notified();
            r.refresh_items();
            let soon = std::time::Duration::from_millis(500);
            tokio::time::timeout(soon, changed).await.is_ok()
        };
        sent_again().await;
        assert!(!sent_again().await, "nothing changed");
        let last = w.item(None, &[next]);
        assert!(sent_again().await, "one more waits");
        assert_eq!(moves()[0], (agent.key(), 2));
        w.ship(last);
        assert!(sent_again().await, "one fewer");
        assert_eq!(moves()[0], (agent.key(), 1));

        agent.hook("claude", 1, json!({"hook_event_name": "StopFailure"}));
        first.hook("claude", 1, json!({"hook_event_name": "StopFailure"}));
        let queue = r.compute_queue();
        let got: Vec<_> = queue.iter().map(|q| (q.session, q.holds)).collect();
        assert_eq!(got, [(agent.id, 1), (first.id, 0)]);
    }

    /// Backlog #757: every session a move in Needs you comes from shows it, and one its
    /// orchestrator has doesn't. A chat has no say in it.
    #[tokio::test]
    async fn whose_move_a_session_is_agrees_with_needs_you() {
        use valkyrie_proto::Stand;
        let w = World::new("orchestrate-stands");
        let r = &w.registry;
        let root = w.item(None, &[]);
        let (one, alone) = (w.item(Some(root), &[]), w.item(None, &[]));
        let (lead, piece, own) = (w.on(root), w.on(one), w.resumable(alone));
        // Needs you as it's pushed, then the list a client reads.
        let stand = |s: &Session| {
            r.refresh_items();
            let all = (r.compute_queue(), r.compute_moves(), Vec::new());
            r.queue.send_replace(Arc::new(all));
            let list = r.standing();
            let got = list.iter().find(|i| i.id == s.id).unwrap().stand;
            for l in list.iter().filter(|l| l.stand != Some(Stand::Working)) {
                let key = r.get(l.id).unwrap().key();
                let moved = r.queue.borrow().1.iter().any(|m| m.from.contains(&key));
                assert!(!moved || l.stand == Some(Stand::NeedsYou), "{l:?}");
            }
            got.unwrap()
        };
        let asks = |s: &Arc<Session>| {
            work(s);
            let ends = json!({"hook_event_name": "Stop", "last_assistant_message": "Shall I?"});
            s.hook("claude", 1, ends);
            r.reclassify(s);
        };
        assert_eq!(stand(&own), Stand::Resting, "nothing for the user");
        asks(&own);
        assert_eq!(stand(&own), Stand::NeedsYou);
        asks(&piece);
        assert_eq!(stand(&piece), Stand::Waiting, "its orchestrator has it");
        r.sessions.locked().remove(&lead.id);
        assert_eq!(stand(&piece), Stand::NeedsYou, "its orchestrator is gone");
        work(&own);
        assert_eq!(stand(&own), Stand::Working);
        stop(&own);
        r.reclassify(&own);
        let ship = ItemChange::Status {
            status: ItemStatus::Shipped,
        };
        let now = crate::session::now_ms() / 1000;
        r.backlog.locked().change(alone, &ship, now).unwrap();
        assert_eq!(stand(&own), Stand::Done);
    }

    /// Backlog #765: a piece stopped partway (Esc, or gone quiet) is no card in Needs
    /// you while its orchestrator has it, as Flow says. A failed turn is one: Flow
    /// says blocked.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_stopped_piece_is_no_card_while_its_orchestrator_has_it() {
        use std::os::unix::fs::PermissionsExt;
        use valkyrie_proto::{AgentState as S, Stand};
        let w = World::new("orchestrate-stopped");
        let r = &w.registry;
        let root = w.item(None, &[]);
        let (one, two) = (w.item(Some(root), &[]), w.item(Some(root), &[]));
        // Claude back at its prompt, which is all an Esc leaves: no hook fires.
        let claude = w.dir.join("claude");
        std::fs::write(&claude, "#!/bin/sh\necho '❯ '\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let lead = w.on(root);
        let esc = w.start(one, vec![claude.to_str().unwrap().into()]);
        let quiet = w.on(two);
        let state = |s: &Session| s.info().status.state;
        let card = |s: &Session| r.compute_queue().iter().any(|q| q.session == s.id);
        let stand = |s: &Session| {
            r.refresh_items();
            let list = r.standing();
            list.iter().find(|i| i.id == s.id).unwrap().stand.unwrap()
        };
        work(&lead);
        work(&esc);
        let from = Instant::now();
        while state(&esc) != S::Interrupted {
            assert!(from.elapsed() < Duration::from_secs(10), "{:?}", esc.info());
            tokio::time::sleep(Duration::from_millis(20)).await;
            let now = crate::session::now_ms();
            esc.tick(now + 1_000);
            esc.tick(now + 30_000);
        }
        work(&quiet);
        quiet.tick(crate::session::now_ms() + valkyrie_agents::STALE_AFTER_MS + 1_000);
        assert_eq!(state(&quiet), S::Stale);
        for s in [&esc, &quiet] {
            assert_eq!(stand(s), Stand::Waiting, "Flow: its orchestrator has it");
            assert!(!card(s), "{:?}", r.compute_queue());
        }

        // One the user keeps is theirs, and so is any once the orchestrator is gone.
        let keep = |on| {
            let b = r.backlog.locked();
            b.change(one, &ItemChange::Mine { on }, 2).unwrap();
        };
        keep(true);
        assert!(card(&esc) && !card(&quiet));
        keep(false);
        assert!(!card(&esc));
        let fails = json!({"hook_event_name": "StopFailure", "error": "server_error"});
        quiet.hook("claude", 2, fails);
        assert_eq!((state(&quiet), stand(&quiet)), (S::Blocked, Stand::Blocked));
        assert!(card(&quiet), "a failed turn");
        r.sessions.locked().remove(&lead.id);
        assert!(card(&esc), "its orchestrator is gone");
    }

    /// Backlog #592: a wrap-up's "merge PR #12" is nobody's move until the poll read
    /// the PR green: neither before its first read nor while its checks run. A
    /// question beside it is.
    #[tokio::test]
    async fn a_merge_is_news_once_its_checks_pass() {
        const URL: &str = "https://github.com/o/r/pull/12";
        let w = World::new("orchestrate-checks");
        let r = &w.registry;
        let root = w.item(None, &[]);
        let one = w.item(Some(root), &[]);
        let (lead, agent) = (w.on(root), w.on(one));
        work(&agent);
        w.tick();
        let pr = Some(URL);
        let id = agent.info().id;
        r.backlog
            .locked()
            .taken(one, id, r.boot, &[], None, pr, None, 2)
            .unwrap();
        let wraps = |you: &[&str]| {
            agent.set_wrap(Some(valkyrie_proto::Wrap {
                you: you.iter().map(|y| (*y).to_owned()).collect(),
                ..Default::default()
            }));
        };
        let poll = async |settled| {
            let read = move |_: &Path, url: &str| crate::work::Pr::Open {
                url: url.into(),
                failed: Vec::new(),
                conflicts: None,
                head: String::new(),
                settled,
                author: String::new(),
            };
            r.ship_merged_prs(Arc::new(read)).await;
        };
        // The user's moves as they'd be with nobody driving the piece.
        let yours = || {
            r.reclassify(&agent);
            r.supervisor.locked().context_on = Some(|| false);
            let moves = r.compute_moves();
            r.supervisor.locked().context_on = Some(|| true);
            moves.into_iter().map(|m| m.text).collect::<Vec<_>>()
        };
        let none = Vec::<String>::new();
        wraps(&["merge PR #12"]);
        stop(&agent);
        w.tick();
        w.take(&lead);
        assert_eq!(w.woken(&lead), none, "not read yet");
        assert_eq!(yours(), none);
        poll(false).await;
        w.tick();
        w.take(&lead);
        assert_eq!(w.woken(&lead), none, "checks running");
        assert_eq!(yours(), none);

        poll(true).await;
        for _ in 0..2 {
            w.tick();
            w.take(&lead);
        }
        let said = w.woken(&lead);
        assert_eq!(said.len(), 1, "once: {said:?}");
        assert!(said[0].starts_with("#2 work: waits: merge PR #12"));
        assert_eq!(yours(), ["merge PR #12"]);

        // Running again, with a question beside the merge.
        poll(false).await;
        work(&agent);
        wraps(&["merge PR #12", "decide: pnpm or npm"]);
        stop(&agent);
        w.tick();
        w.take(&lead);
        let said = w.woken(&lead);
        assert!(said[1].starts_with("#2 work: waits: decide: pnpm or npm"));
        assert_eq!(yours(), ["decide: pnpm or npm"]);
    }

    /// Backlog #588: news typed into the orchestrator whose turn never began is
    /// still news.
    #[tokio::test]
    async fn news_counts_as_told_once_its_turn_begins() {
        let w = World::new("orchestrate-unsent");
        let root = w.item(None, &[]);
        let one = w.item(Some(root), &[]);
        let (lead, agent) = (w.on(root), w.on(one));
        work(&agent);
        w.tick();
        stop(&agent);
        w.tick();
        let told = |w: &World| {
            let book = w.registry.orchestrators.locked();
            book.features[&root].pieces.get(&one).cloned()
        };
        assert_eq!(told(&w), None, "typed, but no turn began");
        // Given up on, it's typed again.
        let at = || {
            let book = w.registry.orchestrators.locked();
            book.features[&root].typing.as_ref().map(|t| t.at)
        };
        let (first, from) = (at().unwrap(), Instant::now());
        while at().is_none_or(|t| t == first) {
            assert!(from.elapsed() < Duration::from_secs(10), "never again");
            tokio::time::sleep(Duration::from_millis(50)).await;
            w.tick();
        }
        assert_eq!(told(&w), None);
        work(&lead);
        w.tick();
        assert!(told(&w).is_some_and(|k| k.starts_with("stopped")));
    }

    /// News that just changed, or a turn under way since, waits to settle.
    #[tokio::test]
    async fn news_holds_still_before_its_told_and_a_dialog_isnt_told() {
        let w = World::new("orchestrate-hold");
        let root = w.item(None, &[]);
        let one = w.item(Some(root), &[]);
        let (lead, agent) = (w.on(root), w.on(one));
        work(&agent);
        w.tick();
        stop(&agent);
        w.registry.orchestrate_tick(Duration::from_secs(60));
        assert!(w.woken(&lead).is_empty());
        work(&agent);
        agent.hook(
            "claude",
            1,
            json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash",
                   "tool_input": {"command": "rm x"}}),
        );
        assert_eq!(agent.info().status.state, AgentState::NeedsInput);
        w.tick();
        assert!(w.woken(&lead).is_empty(), "a permission is the user's");
    }

    /// Backlog #572: a piece the user keeps. No agent off it launches it, types into
    /// it or drops it; only its feature's agents are kept from taking it; and only
    /// the user says whose it is.
    #[tokio::test]
    async fn a_kept_piece_is_left_to_the_user() {
        use crate::context::{AS_CALLER, Caller};
        *crate::backlog::AGENT_STANDIN.locked() = Some(vec!["sleep".into(), "30".into()]);
        let w = World::new("orchestrate-kept");
        let r = &w.registry;
        let root = w.item(None, &[]);
        let mine = w.item(Some(root), &[]);
        let two = w.item(Some(root), &[]);
        let side = w.item(None, &[]);
        let (lead, helper) = (w.on(root), w.on(two));
        let (stranger, agent) = (w.on(side), w.on(mine));
        let act_as = |agent: Option<&'static str>, by: Option<&Arc<Session>>| {
            let session = by.cloned();
            AS_CALLER.with(|c| {
                *c.borrow_mut() = Some(Box::new(move || Caller {
                    agent: agent.map(str::to_owned),
                    session: session.clone(),
                    bridge: false,
                    desktop: false,
                }))
            });
        };
        let keep = async |on| r.change_item(mine, ItemChange::Mine { on }, None).await;
        let types = |by: &Arc<Session>| {
            let keys = r.let_type(&agent, Some(by), Some("claude"), b"x").is_ok();
            let prompt = r.type_prompt(agent.info().id, "x", Some(by), Some("claude"));
            assert_eq!(keys, prompt.is_ok());
            keys
        };
        act_as(Some("claude"), Some(&lead));
        assert!(keep(true).await.is_err(), "not an agent's to say");
        assert!(types(&lead), "not kept yet");
        act_as(None, None);
        keep(true).await.unwrap();
        act_as(Some("claude"), Some(&agent));
        assert!(keep(false).await.is_err(), "nor to hand back");

        assert!(!types(&lead) && !types(&helper) && !types(&stranger));
        assert!(types(&agent), "its own agent");
        assert!(r.let_type(&agent, None, Some("unknown"), b"x").is_err());
        assert!(r.let_type(&agent, None, None, b"x").is_ok(), "the user");
        assert!(
            r.let_type(&helper, Some(&lead), Some("claude"), b"x")
                .is_ok()
        );

        // Nobody on it: the user launches it, agents and policies don't.
        r.sessions.locked().remove(&agent.info().id);
        let size = Size { cols: 80, rows: 10 };
        let launch = async || {
            r.launch_item(mine, "claude", None, false, size, Vec::new(), None)
                .await
        };
        let drops = ItemChange::Status {
            status: ItemStatus::Dropped,
        };
        for by in [&lead, &helper, &stranger] {
            act_as(Some("claude"), Some(by));
            let said = launch().await.unwrap_err().to_string();
            assert!(said.contains("the user keeps #2"), "{said}");
            assert!(r.change_item(mine, drops.clone(), None).await.is_err());
        }
        // Even the one that filed it.
        act_as(Some("claude"), Some(&lead));
        let filed = NewItem {
            title: "filed".into(),
            parent: Some(root),
            ..Default::default()
        };
        let Reply::Item { item: filed, .. } = r.add_item(&filed, None, None).unwrap() else {
            panic!("no item");
        };
        act_as(None, None);
        let on = ItemChange::Mine { on: true };
        r.change_item(filed.id, on, None).await.unwrap();
        act_as(Some("claude"), Some(&lead));
        assert!(r.change_item(filed.id, drops.clone(), None).await.is_err());
        // Reviews spend the user's quota: not an agent's to turn on (backlog #635).
        let reviews = ItemChange::Reviews { on: true };
        assert!(r.change_item(root, reviews.clone(), None).await.is_err());
        act_as(None, None);
        r.change_item(root, reviews, None).await.unwrap();

        // Its feature's agents can't take it, one whose piece has shipped included.
        let take = async || r.take_item(mine, None, None, None, false, None).await;
        for by in [&lead, &helper] {
            act_as(Some("claude"), Some(by));
            let said = take().await.unwrap_err().to_string();
            assert!(said.contains("the user keeps #2"), "{said}");
        }
        w.ship(two);
        act_as(Some("claude"), Some(&helper));
        assert!(take().await.is_err());
        // One the user started by hand may, and then it's the piece's own.
        act_as(Some("claude"), Some(&stranger));
        take().await.unwrap();
        take().await.unwrap();
        r.let_type(&stranger, Some(&stranger), Some("claude"), b"x")
            .unwrap();
        assert!(
            r.let_type(&stranger, Some(&lead), Some("claude"), b"x")
                .is_err()
        );
        r.sessions.locked().remove(&stranger.info().id);
        act_as(None, None);
        assert!(launch().await.is_ok(), "the user's launch");
        AS_CALLER.with(|c| *c.borrow_mut() = None);
    }

    /// Backlog #572: what a kept piece does is no news, and handing it back is. The
    /// ready watcher doesn't start it either, with or without an orchestrator.
    #[tokio::test]
    async fn a_kept_piece_wakes_nobody_until_its_handed_back() {
        let w = World::new("orchestrate-kept-news");
        let root = w.item(None, &[]);
        let mine = w.item(Some(root), &[]);
        let next = w.item(Some(root), &[mine]);
        let keep = |id, on| {
            let b = w.registry.backlog.locked();
            b.change(id, &ItemChange::Mine { on }, 2).unwrap();
        };
        keep(mine, true);
        w.registry.dispatch_tick().await;
        let offered = w.registry.dispatch.locked().pending();
        assert!(offered.iter().all(|o| o.item != mine), "{offered:?}");

        let (lead, agent) = (w.on(root), w.on(mine));
        w.tick();
        work(&agent);
        w.tick();
        stop(&agent);
        w.tick();
        assert!(w.woken(&lead).is_empty(), "{:?}", w.woken(&lead));
        let items = w.registry.backlog.locked().load();
        assert!(w.registry.led(&items).is_empty());
        let item = items.iter().find(|i| i.id == mine).unwrap();
        assert_eq!(w.registry.lead_of(item, &items).session, None);

        // It goes along with other news; what waited on it is news once it ships.
        let other = w.item(Some(root), &[]);
        w.tick();
        w.take(&lead);
        let said = w.woken(&lead);
        assert_eq!(
            said,
            ["#2 work: kept by the user, leave it to them; #4 work: ready to start"]
        );
        work(&agent);
        keep(mine, false);
        w.tick();
        w.take(&lead);
        assert_eq!(
            w.woken(&lead)[1..],
            ["#2 work: the user handed it back to you"]
        );
        stop(&agent);
        w.tick();
        w.take(&lead);
        assert!(w.woken(&lead)[2].starts_with("#2 work: stopped"));
        keep(mine, true);
        w.ship(mine);
        w.tick();
        w.take(&lead);
        assert_eq!(
            w.woken(&lead)[3],
            "#2 work: shipped; #3 work: ready to start"
        );
        let _ = (next, other);
    }

    /// Backlog #586: the agent driving a feature orders its open pieces, accepted
    /// or not. Their words and priority, and every other item, stay the user's.
    #[tokio::test]
    async fn an_orchestrator_orders_its_own_open_pieces_and_nothing_else() {
        let w = World::new("orchestrate-order");
        let root = w.item(None, &[]);
        let outside = w.item(None, &[]);
        let one = w.item(Some(root), &[]);
        let two = w.item(Some(root), &[outside]);
        let done = w.item(Some(root), &[]);
        w.ship(done);
        let proposed = {
            let new = NewItem {
                title: "found".into(),
                cwd: Some(w.repo.clone()),
                parent: Some(root),
                ..Default::default()
            };
            let b = w.registry.backlog.locked();
            b.add(&new, "claude", 1).unwrap().id
        };
        let other = w.item(None, &[]);
        let theirs = w.item(Some(other), &[]);
        let (lead, agent) = (w.on(root), w.on(one));

        let edit = async |by: &Arc<Session>, id: u32, v: serde_json::Value| {
            let mut v = v;
            if v.get("do").is_none() {
                v["do"] = "edit".into();
            }
            let change: ItemChange = serde_json::from_value(v).unwrap();
            let by = Arc::clone(by);
            crate::context::AS_CALLER.with(|c| {
                *c.borrow_mut() = Some(Box::new(move || crate::context::Caller {
                    agent: Some("claude".into()),
                    session: Some(Arc::clone(&by)),
                    bridge: false,
                    desktop: false,
                }))
            });
            let said = w.registry.change_item(id, change, None).await;
            crate::context::AS_CALLER.with(|c| *c.borrow_mut() = None);
            said.map(|_| ()).map_err(|e| e.to_string())
        };
        let after = |id: u32| w.registry.backlog.locked().get(id).unwrap().blocked_by;

        // Set and cleared, keeping the link the user made to an item outside.
        edit(&lead, two, json!({"blocked_by": [outside, one]}))
            .await
            .unwrap();
        assert_eq!(after(two), [outside, one]);
        edit(&lead, two, json!({"blocked_by": [outside]}))
            .await
            .unwrap();
        assert_eq!(after(two), [outside]);
        edit(&lead, proposed, json!({"blocked_by": [two]}))
            .await
            .unwrap();
        assert_eq!(after(proposed), [two]);
        // The supervisor off stops the waking, not the driving.
        w.registry.supervisor.locked().context_on = Some(|| false);
        edit(&lead, proposed, json!({"blocked_by": []}))
            .await
            .unwrap();
        assert!(after(proposed).is_empty());

        for (by, id, change) in [
            (&lead, two, json!({"title": "x"})),
            (&lead, two, json!({"body": "x"})),
            (&lead, two, json!({"kind": "bug"})),
            (&lead, two, json!({"priority": "p0"})),
            (&lead, two, json!({"parent": 0})),
            // Where it goes in its lane is the user's, as its priority is (#579).
            (&lead, two, json!({"do": "place", "to": {"at": "top"}})),
            (
                &lead,
                two,
                json!({"blocked_by": [outside, one], "title": "x"}),
            ),
            (&lead, two, json!({"blocked_by": []})),
            (&lead, one, json!({"blocked_by": [outside]})),
            (&lead, one, json!({"blocked_by": [done]})),
            (&lead, one, json!({"blocked_by": [theirs]})),
            (&lead, done, json!({"blocked_by": [one]})),
            (&lead, theirs, json!({"blocked_by": [one]})),
            (&lead, outside, json!({"blocked_by": [one]})),
            (&lead, root, json!({"blocked_by": [outside]})),
            // A piece's own agent doesn't drive the feature.
            (&agent, two, json!({"blocked_by": [outside, one]})),
        ] {
            let said = edit(by, id, change.clone()).await.unwrap_err();
            assert!(said.contains("is for the user"), "#{id} {change}: {said}");
        }
    }

    /// Backlog #587: a doc is tied to the item its session joined last, so the
    /// feature's plan may sit under a piece its orchestrator took. It's in the
    /// brief all the same, after a daemon restart too; a piece's own plan isn't.
    #[tokio::test]
    async fn a_brief_names_the_orchestrators_plan_whichever_piece_it_was_on() {
        let w = World::new("orchestrate-plan");
        let root = w.item(None, &[]);
        let (one, two) = (w.item(Some(root), &[]), w.item(Some(root), &[]));
        let three = w.item(Some(root), &[]);
        let (lead, builder) = (w.on(root), w.on(two));
        lead.set_conversation(Some("conv-lead".into()));
        builder.set_conversation(Some("conv-builder".into()));
        let write = |by: &Arc<Session>, title: &str| {
            let by = Arc::clone(by);
            crate::context::AS_CALLER.with(|c| {
                *c.borrow_mut() = Some(Box::new(move || crate::context::Caller {
                    agent: Some("claude".into()),
                    session: Some(Arc::clone(&by)),
                    bridge: false,
                    desktop: false,
                }))
            });
            let new = valkyrie_proto::NewDoc {
                cwd: w.repo.clone(),
                title: title.into(),
                kind: DocKind::Plan,
                global: false,
                body: "# Plan\n".into(),
            };
            let said = w.registry.write_doc(new, None).unwrap();
            crate::context::AS_CALLER.with(|c| *c.borrow_mut() = None);
            let Reply::Doc { doc } = said else {
                panic!("no doc");
            };
            doc.item
        };
        let named = |registry: &Registry| {
            let items = registry.backlog.locked().load();
            let piece = items.iter().find(|i| i.id == three).unwrap();
            let docs = registry.lead_of(piece, &items).docs;
            let mut titles: Vec<String> = docs.into_iter().map(|(_, t)| t).collect();
            titles.sort();
            titles
        };

        assert_eq!(write(&lead, "on the feature"), Some(root));
        // The orchestrator takes a piece, and plans the feature from there.
        w.registry
            .backlog
            .locked()
            .taken(
                one,
                lead.info().id,
                w.registry.boot,
                &[],
                None,
                None,
                None,
                5,
            )
            .unwrap();
        assert_eq!(write(&lead, "on a piece"), Some(one));
        assert_eq!(write(&builder, "the piece's own"), Some(two));
        assert_eq!(named(&w.registry), ["on a piece", "on the feature"]);
        w.ship(one);
        assert_eq!(named(&w.registry), ["on a piece", "on the feature"]);

        // Restarted: its session has another id, and the feature isn't linked to
        // it. The name its launch gave it is what says whose plan it was.
        let number = w.registry.backlog.locked().get(root).unwrap().number;
        w.registry
            .backlog
            .locked()
            .taken(
                two,
                lead.info().id,
                w.registry.boot,
                &[],
                None,
                None,
                None,
                6,
            )
            .unwrap();
        lead.rename(Some(format!("#{number} work")));
        assert_eq!(write(&lead, "from its launch"), Some(two));
        let (again, _) = crate::new_registry(
            w.dir.join("v2.sock"),
            &w.dir.join("state"),
            Path::new("/bin/true"),
            1,
            0,
            8,
            false,
        )
        .unwrap();
        assert_eq!(named(&again), ["from its launch", "on the feature"]);
    }

    /// A restart gives every session another id; the restored orchestrator still
    /// drives its feature, and its pieces' agents are still on them (#615).
    #[tokio::test]
    async fn a_restored_orchestrator_still_drives_its_feature() {
        let mut w = World::new("orchestrate-restart");
        let root = w.item(None, &[]);
        let (one, two) = (w.item(Some(root), &[]), w.item(Some(root), &[]));
        let other = w.item(None, &[]);
        // Doesn't come back, so the ids after it shift.
        let gone = w.on(other);
        let (lead, agent) = (w.resumable(root), w.resumable(one));
        let was = lead.info().id;
        agent.set_started_by(was);
        lead.set_started_by(gone.info().id);
        let items = w.registry.backlog.locked().load();
        assert_eq!(w.registry.driven(&items).get(&two), Some(&was));

        w.restart();
        let items = w.registry.backlog.locked().load();
        let by = w.registry.driven(&items).get(&two).copied();
        assert!(by.is_some(), "nobody drives the feature");
        assert_ne!(by, Some(was), "the ids didn't shift");
        assert_eq!(by, Some(w.session_on(root).info().id));
        let piece = items.iter().find(|i| i.id == two).unwrap();
        assert_eq!(w.registry.lead_of(piece, &items).session, by);
        assert_eq!(w.session_on(one).conversation(), agent.conversation());
        assert_eq!(w.session_on(one).info().started_by, by, "not renumbered");
        // Its starter's old id is someone else's now.
        assert_eq!(w.session_on(root).info().started_by, None);
    }

    /// A restart isn't news: what the orchestrator was told stays told, though the
    /// pieces' sessions no longer know what they last said. A turn it cut off is.
    #[tokio::test]
    async fn a_restart_repeats_no_old_news() {
        let mut w = World::new("orchestrate-old-news");
        let root = w.item(None, &[]);
        let (one, two) = (w.item(Some(root), &[]), w.item(Some(root), &[]));
        w.item(Some(root), &[]);
        w.on(w.item(None, &[]));
        let (lead, asks, cut) = (w.resumable(root), w.resumable(one), w.resumable(two));
        work(&cut);
        w.tick();
        w.take(&lead);
        work(&asks);
        w.tick();
        let question =
            json!({"hook_event_name": "Stop", "last_assistant_message": "Shall I go ahead?"});
        asks.hook("claude", 1, question);
        w.registry.reclassify(&asks);
        w.tick();
        w.take(&lead);
        let said = w.woken(&lead);
        let last = said.last().unwrap();
        assert!(last.contains("Shall I go ahead?"), "{said:?}");
        w.tick();
        assert_eq!(w.woken(&lead).len(), said.len());
        // Told of no stop of `cut`'s turn: it's still at it.
        work(&cut);

        w.restart();
        let on = |id| w.session_on(id);
        let (lead, asks, cut) = (on(root), on(one), on(two));
        for s in [&lead, &asks, &cut] {
            let v = json!({"hook_event_name": "SessionStart", "source": "resume"});
            s.hook("claude", 1, v);
        }
        w.tick();
        w.take(&lead);
        let said = w.woken(&lead);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].starts_with("#3 work: stopped"), "{said:?}");
        assert!(!said[0].contains("; "), "old news again: {said:?}");
        // The next stop of the piece is news as ever.
        work(&asks);
        w.tick();
        stop(&asks);
        w.tick();
        w.take(&lead);
        assert!(w.woken(&lead)[1].starts_with("#2 work: stopped"));
    }

    /// A session that couldn't come back keeps its item for the restart it does,
    /// and is never taken for a newer one with its number.
    #[tokio::test]
    async fn a_session_that_comes_back_a_restart_later_finds_its_item() {
        let mut w = World::new("orchestrate-late");
        let (one, two) = (w.item(None, &[]), w.item(None, &[]));
        // The try that fails uses up the first number.
        w.on(w.item(None, &[]));
        let late = w.resumable(one);
        // Its program is away while the daemon starts.
        let (program, away) = (w.dir.join("claude"), w.dir.join("away"));
        std::fs::rename(&program, &away).unwrap();
        w.restart();
        assert!(w.registry.all().is_empty());
        std::fs::rename(&away, &program).unwrap();
        let newer = w.resumable(two);
        assert_eq!(newer.info().id, late.info().id, "the same number");

        w.restart();
        assert_eq!(w.session_on(one).conversation(), late.conversation());
        assert_eq!(w.session_on(two).conversation(), newer.conversation());
    }

    /// A finished piece's session goes once it's been clean a while; one with
    /// work left in it stays.
    #[tokio::test]
    async fn a_finished_pieces_clean_session_is_closed() {
        let w = World::new("orchestrate-close");
        let root = w.item(None, &[]);
        let (one, two) = (w.item(Some(root), &[]), w.item(Some(root), &[]));
        w.item(Some(root), &[]);
        let (lead, clean, left) = (w.on(root), w.on(one), w.on(two));
        w.ship(one);
        w.ship(two);
        clean.read_clean();
        for s in [&clean, &left] {
            w.registry.reclassify(s);
        }
        let now = crate::session::now_ms();
        w.registry.close_driven(now, 60_000).await;
        assert!(w.registry.get(clean.info().id).is_ok(), "too soon");
        w.registry.close_driven(now + 61_000, 60_000).await;
        assert!(w.registry.get(clean.info().id).is_err(), "still open");
        assert!(w.registry.get(left.info().id).is_ok(), "never read clean");
        assert!(w.registry.get(lead.info().id).is_ok());
    }
}
