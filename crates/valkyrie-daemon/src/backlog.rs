//! The backlog (DESIGN §8.12): items written down for later, each of which starts
//! an agent on itself in a worktree of its own.

use crate::context::Peer;
use crate::lock::Locked;
use crate::mockups::About;
use crate::work::{Check, Pr, PrLookup};
use crate::{Registry, worktree};
use anyhow::{Result, bail};
use std::path::PathBuf;
use std::sync::Arc;
use valkyrie_context::backlog;
use valkyrie_context::lifecycle::accepted_via;
use valkyrie_proto::{
    AgentState, Item, ItemChange, ItemLaunch, ItemStatus, KeptItem, NewItem, Reply, SessionId,
    SessionInfo, ShippedItem, Size, SpawnSpec,
};

/// How many of `item`'s pieces in `items` are still open: a parent with any
/// waits for them rather than shipping.
fn open_pieces(item: &Item, items: &[Item]) -> usize {
    item.children(items).iter().filter(|c| !c.closed()).count()
}

/// Whether making `piece` wait on `after` instead only adds open pieces of its
/// feature, and only takes away pieces of it (or items since deleted): a link to
/// anything else is the user's, and stays as it is.
fn orders_pieces(piece: &Item, after: &[u32], items: &[Item]) -> bool {
    let find = |id: &u32| items.iter().find(|i| i.id == *id);
    let added = after.iter().filter(|b| !piece.blocked_by.contains(b));
    let mut removed = piece.blocked_by.iter().filter(|b| !after.contains(b));
    added
        .map(find)
        .all(|i| i.is_some_and(|i| i.parent == piece.parent && !i.closed()))
        && removed.all(|b| find(b).is_none_or(|i| i.parent == piece.parent))
}

fn closed(status: ItemStatus) -> bool {
    matches!(status, ItemStatus::Shipped | ItemStatus::Dropped)
}

/// Every item, pushed to queue watchers with the queue.
pub(crate) type Items = Arc<Vec<Item>>;

/// The moves that come from the items themselves, to tell when they'd say something
/// else.
fn own_moves(items: &[Item], now: u64) -> Vec<valkyrie_proto::Move> {
    let mut moves = valkyrie_context::moves::drafts(items);
    moves.extend(valkyrie_context::unreproduced::waiting(items));
    moves.extend(valkyrie_context::mockups::waiting(items));
    moves.extend(valkyrie_context::meant::waiting(items, now));
    moves
}

/// What the counts of what's held up are read from (backlog #758), to tell when they
/// may have changed: the unfinished items, what each comes after, and its PR.
fn held_by(items: &[Item]) -> impl Iterator<Item = (u32, &[u32], Option<&str>)> {
    let open = items.iter().filter(|i| !i.closed());
    open.map(|i| (i.id, &i.blocked_by[..], i.pr.as_deref()))
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Registry {
    pub(crate) fn items(&self) -> Reply {
        Reply::Items {
            items: self.backlog.locked().load(),
            launches: self.dispatch.locked().pending(),
        }
    }

    /// Pushes the items to queue watchers, if they changed.
    pub(crate) fn refresh_items(&self) {
        // The dispatch watcher looks again: an item may be ready, or taken.
        self.dispatch_kick.notify_one();
        let items = self.backlog.locked().load();
        self.settle_asks(&items);
        self.items.send_if_modified(|current| {
            let changed = **current != items;
            if changed {
                // A draft intent written or settled is a move, or no longer one, and
                // so is a bug nobody could reproduce.
                let now = now_secs();
                if own_moves(current, now) != own_moves(&items, now)
                    || !held_by(current).eq(held_by(&items))
                {
                    self.host.changed.notify_one();
                }
                *current = Arc::new(items);
            }
            changed
        });
    }

    /// `reply` without the draft intents its reader mustn't see: an agent's reads
    /// none but its own (ADR-0007). Every answered request goes through here, so one
    /// that returns an item can't forget to.
    pub(crate) fn hide_drafts(&self, mut reply: Reply, peer: Option<Peer>) -> Reply {
        let items: &mut [Item] = match &mut reply {
            Reply::Item { item, .. } => std::slice::from_mut(&mut **item),
            Reply::Items { items, .. } => items,
            _ => return reply,
        };
        if items.iter().any(|i| i.intent_draft.is_some()) {
            let caller = self.caller(peer);
            if caller.agent.is_some() {
                let reader = caller.session.as_ref().map(|s| s.id);
                for i in items {
                    valkyrie_context::intent::withhold(i, reader, self.boot);
                }
            }
        }
        reply
    }

    /// Keeps on `session`'s item whether it ended partway, once, as it ends: with
    /// the session gone, nothing else says so (backlog #698). An item it moved on
    /// from stays as it was.
    pub(crate) fn note_end(&self, session: &crate::session::Session) {
        if !session.note_end() {
            return;
        }
        let Some(item) = self.item_of(session.id) else {
            return;
        };
        let why = session.partway();
        let noted = self.backlog.locked().stopped(item.id, why.as_deref());
        match noted {
            Ok(Some(_)) => self.refresh_items(),
            Ok(None) => {}
            Err(e) => tracing::warn!(id = item.id, "couldn't record how it ended: {e:#}"),
        }
    }

    /// Writes an item down: an agent's is proposed until the user accepts it. With
    /// `take` (its branch and pull request), it's also taken for the caller's
    /// session in the same step, as `take_item` would: an agent tracking work it
    /// does that nobody planned. The card follows that session; its text still
    /// never becomes a prompt the user launches until they accept it (ADR-0012).
    pub(crate) fn add_item(
        &self,
        new: &NewItem,
        take: Option<(Option<&str>, Option<&str>)>,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        let caller = self.caller(peer);
        let by = caller.agent.unwrap_or_else(|| "human".into());
        // A piece of a plan the user approved comes in accepted (backlog #364):
        // only from the session that wrote the plan, under the plan's item.
        let session = caller.session.as_ref().filter(|_| by != "human");
        let plans = match (session, new.parent) {
            (Some(s), Some(_)) => self.plans_of(s),
            _ => Vec::new(),
        };
        let backlog = self.backlog.locked();
        let via_plan = match (session, new.parent) {
            (Some(s), Some(parent)) if !plans.is_empty() => {
                let items = backlog.load();
                let on = self.item_of_in(&items, s.info().id).map(|i| i.id);
                accepted_via(&plans, parent, on, &items)
            }
            _ => None,
        };
        let item = match take {
            // An agent in a session records which, so it may take its own find
            // once the user says to go ahead (ADR-0018).
            None => {
                let filed_by = session.map(|s| (self.boot, s.info().id));
                backlog.add_via(new, &by, filed_by, via_plan, now_secs())?
            }
            Some((branch, pr)) => {
                let Some(session) = caller.session else {
                    bail!("add --take from inside a valk session");
                };
                let info = session.info();
                if let Some(branch) = branch {
                    worktree::valid(branch)?;
                }
                if let Some(pr) = pr {
                    backlog::pr_url(pr)?;
                }
                let project = valkyrie_context::project::in_git(&info.cwd)
                    .then(|| valkyrie_context::project::root(&info.cwd));
                let now = now_secs();
                let filed = backlog.add_via(new, &by, Some((self.boot, info.id)), via_plan, now)?;
                backlog.taken(filed.id, info.id, self.boot, &[], branch, pr, project, now)?
            }
        };
        drop(backlog);
        if let Some(doc) = via_plan {
            tracing::info!(id = item.id, doc, "backlog item accepted via plan");
        }
        tracing::info!(
            id = item.id,
            by,
            taken = take.is_some(),
            "backlog item added"
        );
        self.refresh_items();
        Ok(Reply::Item {
            item: Box::new(item),
            note: None,
        })
    }

    /// An agent may drop an item it filed itself (not once shipped, which is the
    /// user's), and reword one it filed that's still proposed, which the user
    /// reads before accepting; the rest (accepting, shipping, rewording one the
    /// user will launch, touching the user's or another agent's card) is the
    /// user's (ADR-0018). The agent driving a feature also orders its open pieces
    /// among themselves (backlog #586). The caller is worked out first, and the
    /// change judged on the item under the same lock that writes it: an accept or
    /// ship landing meanwhile can't let through what it would refuse (backlog #61).
    pub(crate) async fn change_item(
        self: &Arc<Self>,
        id: u32,
        change: ItemChange,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        let caller = self.caller(peer);
        let session = caller.session.as_ref().map(|s| (self.boot, s.info().id));
        let (item, was, was_parent) = {
            let backlog = self.backlog.locked();
            let current = backlog.get(id)?;
            let own = caller.agent.is_some() && session.is_some() && current.filed_by == session;
            if caller.agent.is_none()
                && matches!(
                    change,
                    ItemChange::Status { .. } | ItemChange::Accept { .. }
                )
            {
                valkyrie_context::refine::alone(&current, &backlog.load())?;
            }
            match &change {
                // Even one it filed: most pieces are their orchestrator's filing.
                ItemChange::Status {
                    status: ItemStatus::Dropped,
                } if current.kept() => caller.vouch("dropping a piece the user keeps")?,
                ItemChange::Mine { .. } => caller.vouch("keeping a piece or handing it back")?,
                ItemChange::Reviews { .. } => {
                    caller.vouch("turning a feature's reviews on or off")?
                }
                ItemChange::Status {
                    status: ItemStatus::Dropped,
                } if own && current.status != ItemStatus::Shipped => {}
                ItemChange::Status {
                    status: ItemStatus::Dropped,
                } => caller.vouch("dropping a backlog item another filed, or a shipped one")?,
                ItemChange::Edit { .. } if own && current.status == ItemStatus::Proposed => {}
                ItemChange::Edit {
                    blocked_by: Some(after),
                    title: None,
                    body: None,
                    kind: None,
                    cwd: None,
                    priority: None,
                    parent: None,
                } if self.drives(session, &current, &backlog.load()) => {
                    if !orders_pieces(&current, after, &backlog.load()) {
                        caller.vouch(
                            "ordering a piece against anything but its feature's open pieces",
                        )?
                    }
                }
                ItemChange::Edit { .. } if current.status == ItemStatus::Proposed => {
                    caller.vouch("rewording a proposal another filed")?
                }
                ItemChange::Edit { .. } => caller.vouch("rewording an accepted backlog item")?,
                ItemChange::Return => caller.vouch("returning a backlog item")?,
                // Even one it filed: the order is the user's, as priority is.
                ItemChange::Place { .. } => caller.vouch("moving a backlog item in its lane")?,
                // An agent's is only ever a draft, kept as one below.
                ItemChange::Intent { .. } => {
                    if caller.agent.is_some() && self.rewrites(session, &current) {
                        bail!(
                            "#{} has an agreed intent: propose the lines that change, with `valk todo intent {} --add \"<line>\"`, `--reword \"<line>\" \"<new>\"` or `--drop \"<line>\"`",
                            current.number,
                            current.number
                        );
                    }
                }
                ItemChange::ChangeIntent { .. } => {}
                ItemChange::Accept { .. } => caller.vouch("accepting a backlog item")?,
                ItemChange::AcceptIntent { .. } => caller.vouch("accepting an intent")?,
                ItemChange::DiscardIntent { .. } => caller.vouch("discarding a draft intent")?,
                ItemChange::Meant { .. } => caller.vouch("saying whether it's what you meant")?,
                ItemChange::Status { status } => caller.vouch(match (current.status, status) {
                    (ItemStatus::Proposed, ItemStatus::Open) => "accepting a backlog item",
                    (_, ItemStatus::Shipped) => "shipping a backlog item",
                    _ => "reopening a backlog item",
                })?,
            }
            // Asked before the item forgets them; stopped only once it agrees to go back.
            let running = match change {
                ItemChange::Return => self.holders(&current, None),
                _ => Vec::new(),
            };
            let item = match (&change, &caller.agent) {
                (ItemChange::Intent { intent, .. }, Some(by)) => {
                    let session = caller.session.as_ref().map(|s| s.id);
                    backlog.draft_intent(id, intent, by, session, self.boot, now_secs())?
                }
                (ItemChange::ChangeIntent { edits }, Some(by)) => {
                    let session = caller.session.as_ref().map(|s| s.id);
                    backlog.draft_change(id, edits, by, session, self.boot, now_secs())?
                }
                _ => backlog.change(id, &change, now_secs())?,
            };
            drop(backlog);
            for s in running {
                // Gone already is as good as stopped.
                if let Err(e) = self.kill_session(s) {
                    tracing::warn!(id, session = s, "returned item's session: {e}");
                }
            }
            (item, current.status, current.parent)
        };
        if was == ItemStatus::Proposed
            && item.status == ItemStatus::Open
            && !self.filer_asked(&item)
        {
            self.tell_filer(&item);
        }
        let (item, note) = self.after_change(item).await?;
        // A piece shipped, dropped, reopened or moved: its group, and the one it
        // left, follow.
        let reopened = closed(was) && !item.closed();
        for parent in [item.parent, was_parent].into_iter().flatten() {
            // A proposal dropped while its feature is still being agreed isn't what
            // finishes it: the feature may have been open with all its pieces done.
            let held = || {
                let up = self.backlog.locked().get(parent);
                up.is_ok_and(|p| p.held().is_some())
            };
            if item.unaccepted && held() {
                continue;
            }
            self.roll_up(parent, reopened).await;
        }
        // A discard may be all it waited on to ship: said, as it leaves the board.
        let (item, note) = match self.let_go(id).await {
            Some(shipped) => {
                let why = shipped.notes.last().map(|n| n.text.clone());
                (shipped, note.or(why))
            }
            None => (item, note),
        };
        self.refresh_items();
        let note = match &change {
            ItemChange::Meant { .. } => note.or_else(|| self.filed_note(&item)),
            _ => note.or_else(|| self.answer_note(About::Intent, &item)),
        };
        self.tell_answers();
        Ok(Reply::Item {
            item: Box::new(item),
            note,
        })
    }

    /// `filed as #15 The total is off`, once a no to "Is this what you meant?" filed it.
    fn filed_note(&self, item: &Item) -> Option<String> {
        let id = item.meant.as_ref()?.item?;
        let filed = self.backlog.locked().get(id).ok()?;
        Some(format!("filed as #{} {}", filed.number, filed.title))
    }

    /// Whether an intent `session`'s agent sends for `item` would write over what's
    /// agreed (backlog #746), and not say it anew: its refining agent's does.
    fn rewrites(&self, session: Option<(u64, SessionId)>, item: &Item) -> bool {
        let refines = |(boot, id)| {
            let mut r = item.refining.iter();
            r.any(|r| (r.boot, r.session) == (boot, id))
        };
        let builds = |(boot, id)| item.boot == boot && item.sessions.contains(&id);
        item.agreed().is_some()
            && !session.is_some_and(refines)
            && (item.intent.is_some() || session.is_some_and(builds))
    }

    /// Ships item `id` if its last piece finished while it was held and nothing holds
    /// it now (backlog #732). An accepted intent is more to build, so that clears it.
    pub(crate) async fn let_go(&self, id: u32) -> Option<Item> {
        let item = self.backlog.locked().get(id).ok()?;
        match item.ship_due && item.held().is_none() {
            true => self.roll_up(id, false).await,
            false => None,
        }
    }

    /// Keeps a group's parent in step with its pieces (backlog #235). Once every
    /// piece is shipped or dropped, an open parent ships too, with a note saying
    /// so, unless it was started on its own and its pull request hasn't merged:
    /// that work ships when its PR does. A piece just reopened (`reopened`) while
    /// its parent is shipped reopens the parent; nothing else does, so a parent
    /// the user shipped by hand stays shipped. Returns the parent as it is then,
    /// if changed.
    pub(crate) async fn roll_up(&self, parent: u32, reopened: bool) -> Option<Item> {
        let items = self.backlog.locked().load();
        let p = items.iter().find(|i| i.id == parent)?;
        let children = p.children(&items);
        if children.is_empty() {
            return None;
        }
        let open = children.iter().filter(|c| !c.closed()).count();
        // Proposals nobody took up finish nothing by being dropped (backlog #732).
        if children.iter().all(|c| c.unaccepted) {
            return None;
        }
        // Still being agreed: it waits for that, whatever is only proposed with it.
        if p.held().is_some() {
            let mut real = children
                .iter()
                .filter(|c| !c.unaccepted && c.comes_with(&items).is_none())
                .peekable();
            if real.peek().is_some() && real.all(|c| c.closed()) {
                let due = self.backlog.locked().ship_due(parent);
                if let Err(e) = due {
                    tracing::warn!(parent, "couldn't note that a group is done: {e:#}");
                }
            }
            return None;
        }
        let (status, text) = match p.status {
            ItemStatus::Open if open == 0 => {
                let own_work = p.pr.is_some() || !p.sessions.is_empty() || p.branch.is_some();
                if own_work && !p.pr_merged {
                    return None;
                }
                let n = children.len();
                (
                    ItemStatus::Shipped,
                    format!("Shipped: all {n} of its pieces are shipped or dropped."),
                )
            }
            ItemStatus::Shipped if reopened && open > 0 => (
                ItemStatus::Open,
                format!("Reopened: {open} of its pieces are open again."),
            ),
            _ => return None,
        };
        let shipping = status == ItemStatus::Shipped;
        let p = p.clone();
        let changed = if shipping {
            match self.ship_one(&p).await? {
                Ok((item, _)) => item,
                Err(e) => {
                    tracing::warn!(parent, "couldn't ship a finished group: {e:#}");
                    return None;
                }
            }
        } else {
            let open = ItemChange::Status { status };
            match self.backlog.locked().change(parent, &open, now_secs()) {
                Ok(item) => item,
                Err(e) => {
                    tracing::warn!(parent, "couldn't reopen a group: {e:#}");
                    return None;
                }
            }
        };
        let noted = self.backlog.locked().note(
            parent,
            "valkyrie",
            &text,
            backlog::NoteOrigin::Brief,
            now_secs(),
        );
        tracing::info!(parent, shipping, "a group followed its pieces");
        Some(noted.unwrap_or(changed))
    }

    /// Tells the session that filed `item`, if it's still running, that the user
    /// accepted it, on its next prompt, so the loop ADR-0018 starts closes without
    /// the user relaying it by hand (backlog #53).
    fn tell_filer(&self, item: &Item) {
        let Some((boot, id)) = item.filed_by else {
            return;
        };
        if boot != self.boot {
            return;
        }
        if let Some(session) = self.get(id).ok().filter(|s| !s.exited()) {
            session.filed_accepted(item.id);
        }
    }

    /// What `session`'s agent is told of the items it filed that the user
    /// accepted since its last prompt: one line each, for those still open and
    /// nobody's on (it may have taken one already, or another session did).
    pub(crate) fn accepted_for(&self, session: &crate::session::Session) -> Vec<String> {
        let ids = session.take_accepted();
        if ids.is_empty() {
            return Vec::new();
        }
        let backlog = self.backlog.locked();
        ids.into_iter()
            .filter_map(|id| backlog.get(id).ok())
            .filter(|item| item.status == ItemStatus::Open && self.holders(item, None).is_empty())
            .map(|item| backlog::accepted(&item))
            .collect()
    }

    /// Takes the worktree of an item just shipped away, if it has one; returns the
    /// item as it is then, and what happened to that.
    async fn after_change(&self, mut item: Item) -> Result<(Item, Option<String>)> {
        let id = item.id;
        let mut note = None;
        if item.status == ItemStatus::Shipped && item.checkout.is_some() {
            let (removed, said) = self.take_checkout(&item, true).await?;
            if removed {
                item = self.backlog.locked().cleared(id, now_secs())?;
            }
            note = Some(said);
        }
        Ok((item, note))
    }

    /// The sessions other than `mine` still running on `item` on this daemon, by
    /// launch or take, newest first.
    pub(crate) fn holders(&self, item: &Item, mine: Option<SessionId>) -> Vec<SessionId> {
        if item.boot != self.boot {
            return Vec::new();
        }
        item.sessions
            .iter()
            .rev()
            .copied()
            .filter(|&s| Some(s) != mine && self.get(s).is_ok_and(|s| !s.exited()))
            .collect()
    }

    /// Whether `item` may be taken or launched (`how`) by the caller, whose own
    /// session (`mine`: on a launch, only the user's) doesn't count: several agents on one backlog mustn't end up
    /// on the same item. Refused while a launch is starting a session on it, or
    /// while another live session is on it, naming that one, unless the caller
    /// hands it over: the user's steal, or the user's launch over sessions that
    /// only took it (a take never locks the user out). Returns the sessions it's
    /// handed over from, which leave the item; they keep running.
    pub(crate) fn claim(
        &self,
        item: &Item,
        mine: Option<SessionId>,
        agent: bool,
        caller: Option<SessionId>,
        how: Claim,
    ) -> Result<Vec<SessionId>> {
        let id = item.id;
        let number = item.number;
        if self.launching.locked().contains(&id) {
            bail!("#{number} is being launched right now; try again in a moment");
        }
        let holders = self.holders(item, mine);
        let Some(&newest) = holders.first() else {
            return Ok(holders);
        };
        let launched = holders.iter().find(|s| !item.taken.contains(s)).copied();
        let hand_over = match how {
            Claim::Take { steal } => steal,
            Claim::Launch => !agent && launched.is_none(),
        };
        if hand_over {
            return Ok(holders);
        }
        let or = match how {
            _ if agent && caller == Some(blocker_of(how, launched, newest)) => {
                "you're already on it"
            }
            _ if agent => "leave it to that session",
            Claim::Take { .. } => "stop it first or take it with --steal",
            Claim::Launch => "attach to it, or stop it first",
        };
        let blocker = blocker_of(how, launched, newest);
        let Ok(session) = self.get(blocker) else {
            bail!("#{number} is already being worked on in session {blocker}; {or}");
        };
        let info = session.info();
        let agent = session.agent_behind().unwrap_or_else(|| {
            let program = info.command.first().map(PathBuf::from).unwrap_or_default();
            program
                .file_name()
                .map_or("shell".into(), |n| n.to_string_lossy().into_owned())
        });
        let mut name = backlog::one_line(&info.name);
        if name.chars().count() > 24 {
            name = format!("{}…", name.chars().take(23).collect::<String>());
        }
        bail!(
            "#{number} is already being worked on in session {} ({}, \"{name}\"); {or}",
            info.id,
            backlog::one_line(&agent)
        );
    }

    /// Claims item `id` for the caller's session, as a launch links one, so its
    /// lane follows that session and the session may leave notes on it. Agents may:
    /// it's how one working through accepted items outside a launch says which it's
    /// on. The session's own folder is never recorded as the checkout, since it may
    /// be the main one; `checkout`, a linked worktree of the item's repository on
    /// its branch that the session made itself, is (backlog #411), so shipping
    /// takes it away as it does a launch's. One session at a time: another live one
    /// on it refuses the take, unless the user `steal`s it, which hands it to their
    /// session.
    pub(crate) async fn take_item(
        &self,
        id: u32,
        branch: Option<&str>,
        pr: Option<&str>,
        checkout: Option<PathBuf>,
        steal: bool,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        if steal {
            self.vouch(peer, "taking an item from another session")?;
        }
        let caller = self.caller(peer);
        let Some(session) = caller.session else {
            bail!("take it from inside a valk session");
        };
        let item = self.backlog.locked().get(id)?;
        let info = session.info();
        match item.status {
            ItemStatus::Open => {}
            // Its own work, written down with `add --take`: the session that filed
            // it may take it again (to record the pull request) before it's accepted.
            ItemStatus::Proposed if item.filed_by == Some((self.boot, info.id)) => {}
            ItemStatus::Proposed => bail!(self.ask_instead(&item, peer)),
            other => bail!("#{} is {}; reopen it first", item.number, other.as_str()),
        }
        // Ship merged judges an item by its branch, so which branch it is can't be
        // an agent's to steer: a launch's is fixed, and one a take recorded only
        // the user replaces.
        if let Some(branch) = branch.filter(|b| item.branch.as_deref() != Some(*b)) {
            let current = item.branch.as_deref().unwrap_or_default();
            if item.checkout.is_some() || (item.branch.is_some() && !item.branch_taken) {
                bail!(
                    "#{} is on {current}, its launch's branch, which stays",
                    item.number
                );
            }
            if item.branch.is_some() && caller.agent.is_some() {
                bail!(
                    "#{} is already on {current}; only the user changes that",
                    item.number
                );
            }
            worktree::valid(branch)?;
        }
        let project = valkyrie_context::project::in_git(&info.cwd)
            .then(|| valkyrie_context::project::root(&info.cwd));
        let feature = self.feature_on(info.id);
        let checkout = match checkout {
            Some(dir) => {
                let Some(on) = branch.or(item.branch.as_deref()).map(str::to_owned) else {
                    bail!("#{} has no branch; take it with --branch too", item.number);
                };
                let repo = item.project.clone().or_else(|| project.clone());
                let dir = tokio::task::spawn_blocking(move || {
                    worktree::own_checkout(&dir, repo.as_deref(), &on)
                })
                .await??;
                Some(dir)
            }
            None => None,
        };
        // Checked and recorded under one lock, so two takes can't both find it free.
        let item = {
            let backlog = self.backlog.locked();
            let item = backlog.get(id)?;
            // An agent the user started by hand may record that it's on a piece they
            // keep; the feature's own agents may not help themselves to it.
            if caller.agent.is_some()
                && item.kept()
                && feature.is_some_and(|(on, root)| on != id && Some(root) == item.parent)
            {
                bail!("{}", kept_from(&item));
            }
            // A launch's, or one an earlier take recorded, stays its checkout.
            let same = |had: &PathBuf| {
                checkout
                    .as_ref()
                    .is_none_or(|dir| valkyrie_proto::canonical(had).is_ok_and(|had| had == *dir))
            };
            if let Some(had) = item.checkout.as_ref().filter(|had| !same(had)) {
                bail!(
                    "#{} already has its checkout in {}",
                    item.number,
                    had.display()
                );
            }
            let from = self.claim(
                &item,
                Some(info.id),
                caller.agent.is_some(),
                Some(info.id),
                Claim::Take { steal },
            )?;
            let taken = backlog.taken(
                id,
                info.id,
                self.boot,
                &from,
                branch,
                pr,
                project,
                now_secs(),
            )?;
            match checkout {
                Some(dir) => backlog.checked_out(id, dir, now_secs())?,
                None => taken,
            }
        };
        let by = caller.agent.unwrap_or_else(|| "human".into());
        tracing::info!(id, session = info.id, by, "backlog item taken");
        self.refresh_items();
        Ok(Reply::Item {
            item: Box::new(item),
            note: None,
        })
    }

    /// Writes an item down for a live agent session started outside the backlog
    /// and links it there, the user only (`ClientMsg::AdoptSession`). Its agent is
    /// told on its next prompt, having no `VALK_ITEM`.
    pub(crate) async fn adopt_session(
        &self,
        id: SessionId,
        title: Option<String>,
        kind: valkyrie_proto::ItemKind,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        self.vouch(peer, "adopting a session into the backlog")?;
        let session = self.get(id)?;
        let info = session.info();
        if session.exited() {
            bail!("session {id} has exited");
        }
        if !valkyrie_proto::agent::HOOKED.contains(&info.status.agent.as_str()) {
            bail!(
                "session {id} isn't running {}; only an agent's lane can follow it",
                valkyrie_proto::agent::hooked_list()
            );
        }
        if let Some(on) = self.item_of(id) {
            bail!("session {id} is already on #{}", on.number);
        }
        let title = title
            .or_else(|| session.own_name())
            .or_else(|| session.activity().prompt().map(short_title))
            .filter(|t| !t.trim().is_empty());
        let Some(title) = title else {
            bail!("session {id} has no name or prompt to title it by; give it a title");
        };
        let cwd = info.cwd.clone();
        let branch = tokio::task::spawn_blocking(move || adopted_branch(&cwd)).await?;
        let new = NewItem {
            title,
            body: String::new(),
            kind,
            cwd: Some(info.cwd.clone()),
            ..NewItem::default()
        };
        let item = {
            let backlog = self.backlog.locked();
            // Checked again under the lock that records it, as a take is.
            if let Some(on) = self.item_of_in(&backlog.load(), id) {
                bail!("session {id} is already on #{}", on.number);
            }
            let now = now_secs();
            let added = backlog.add(&new, "human", now)?;
            backlog.adopted(added.id, id, self.boot, branch.as_deref(), now)?
        };
        session.adopt_into_item(item.id);
        tracing::info!(
            id = item.id,
            session = id,
            "adopted a session into the backlog"
        );
        self.refresh_items();
        Ok(Reply::Item {
            item: Box::new(item),
            note: None,
        })
    }

    /// The item the caller's session is on (`ClientMsg::MyItem`).
    pub(crate) fn my_item(&self, peer: Option<Peer>) -> Result<Reply> {
        let Some(session) = self.caller(peer).session else {
            bail!("not in a valk session; say which item");
        };
        let id = session.info().id;
        let Some(item) = self.item_of(id) else {
            bail!("this session isn't on a backlog item; say which");
        };
        Ok(Reply::Item {
            item: Box::new(item),
            note: None,
        })
    }

    /// The item live session `id` is on: the one it took or was launched on last,
    /// when several.
    pub(crate) fn item_of(&self, id: SessionId) -> Option<Item> {
        let items = self.backlog.locked().load();
        self.item_of_in(&items, id)
    }

    pub(crate) fn item_of_in(&self, items: &[Item], id: SessionId) -> Option<Item> {
        items
            .iter()
            .filter(|i| i.boot == self.boot && i.sessions.contains(&id))
            .filter(|i| matches!(i.status, ItemStatus::Open | ItemStatus::Proposed))
            // Written before `joined` was: when it was last touched, as it was.
            .max_by_key(|i| (i.joined_at(id).unwrap_or(i.updated), i.updated))
            .cloned()
    }

    /// The item `session` joined last, finished or not, and the feature it belongs
    /// to: itself, or the one it's a piece of.
    fn feature_on(&self, session: SessionId) -> Option<(u32, u32)> {
        let items = self.backlog.locked().load();
        let on = items
            .iter()
            .filter(|i| i.boot == self.boot && i.sessions.contains(&session))
            .max_by_key(|i| (i.joined_at(session).unwrap_or(i.updated), i.updated))?;
        Some((on.id, on.parent.unwrap_or(on.id)))
    }

    /// Refuses an agent (its session `from`) typing into `to` while `to`'s tab is on
    /// a piece the user keeps (backlog #572). The tab's own agent may.
    pub(crate) fn keep_out(&self, from: Option<SessionId>, to: SessionId) -> Result<()> {
        if from.is_some_and(|f| f == to || self.same_tab(f, to)) {
            return Ok(());
        }
        let items = self.backlog.locked().load();
        let kept = items.iter().filter(|i| i.kept() && i.boot == self.boot);
        for item in kept {
            let on = |s: &SessionId| {
                (*s == to || self.same_tab(*s, to))
                    && self
                        .item_of_in(&items, *s)
                        .is_some_and(|now| now.id == item.id)
            };
            if item.sessions.iter().any(on) {
                bail!("{}", kept_from(item));
            }
        }
        Ok(())
    }

    /// Ships every open item whose branch is merged into the default branch as
    /// last fetched, the user only: shipping is theirs, this is just many at once.
    /// Anyone may ask what would ship (`dry_run`); `only` ships just those items,
    /// what the user was shown, each judged again. Each is judged by its own
    /// branch, which a launch's worktree shares with the repository, whatever
    /// that worktree holds now: a session may have taken it on to the next item
    /// (backlog #241). Each goes as `valk todo ship` would, so a launch's clean
    /// worktree goes too, and one still in use stays (#238). The daemon doesn't
    /// fetch: it has no credentials of the user's to fetch with, and the CLI and
    /// TUI fetch before asking.
    pub(crate) async fn ship_merged(
        &self,
        dry_run: bool,
        only: Option<Vec<u32>>,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        if !dry_run {
            self.vouch(peer, "shipping backlog items")?;
        }
        let all = self.backlog.locked().load();
        let mut shipped = Vec::new();
        let mut kept = Vec::new();
        let mut judged = Vec::new();
        for item in all.clone() {
            if only.as_ref().is_some_and(|ids| !ids.contains(&item.id)) {
                continue;
            }
            let (Some(project), Some(branch)) = (item.project.clone(), item.branch.clone()) else {
                continue;
            };
            // An agent's own work it filed and took ships too: the user's confirm
            // is the acceptance.
            if item.status != ItemStatus::Open && !item.agent_filed() {
                continue;
            }
            let filed = item.agent_filed();
            let (id, title) = (item.id, item.title.clone());
            judged.push(id);
            let open = open_pieces(&item, &all);
            if open > 0 {
                kept.push(KeptItem {
                    id,
                    number: item.number,
                    title,
                    why: format!("{open} of its pieces still open"),
                });
                continue;
            }
            let (judged_branch, branch_taken) = (branch.clone(), item.branch_taken);
            let merged =
                tokio::task::spawn_blocking(move || worktree::branch_merged(&project, &branch))
                    .await?;
            let against = match merged {
                Ok(against) => against,
                Err(why) => {
                    kept.push(KeptItem {
                        id,
                        number: item.number,
                        title,
                        why,
                    });
                    continue;
                }
            };
            if dry_run {
                shipped.push(ShippedItem {
                    id,
                    number: item.number,
                    title,
                    branch: judged_branch.clone(),
                    branch_taken,
                    filed,
                    against,
                    note: None,
                });
                continue;
            }
            let Some(done) = self.ship_judged(&item).await else {
                let why = "changed since it was checked".to_owned();
                kept.push(KeptItem {
                    id,
                    number: item.number,
                    title,
                    why,
                });
                continue;
            };
            match done {
                Ok((_, note)) => shipped.push(ShippedItem {
                    id,
                    number: item.number,
                    title,
                    branch: judged_branch.clone(),
                    branch_taken,
                    filed,
                    against,
                    note: note.filter(|n| !n.is_empty()),
                }),
                Err(e) => kept.push(KeptItem {
                    id,
                    number: item.number,
                    title,
                    why: format!("{e:#}"),
                }),
            }
        }
        // Asked for by number, but no longer open with a branch.
        for id in only.unwrap_or_default() {
            if !judged.contains(&id) {
                let why = "no longer open with a branch".to_owned();
                kept.push(KeptItem {
                    id,
                    number: 0,
                    title: String::new(),
                    why,
                });
            }
        }
        if !shipped.is_empty() && !dry_run {
            tracing::info!(shipped = shipped.len(), "shipped merged backlog items");
            self.refresh_items();
        }
        Ok(Reply::Shipped { shipped, kept })
    }

    /// Ships `judged` as `ship` does (its worktree and merged branch go by the same
    /// rules), but only as it was judged: `None` if it was shipped, dropped, or
    /// moved to another branch, checkout or pull request meanwhile. Shipped while
    /// proposed, it's marked unaccepted (ADR-0012 §3). Who may is the caller's to
    /// check: the user's `ship --merged`, or the daemon on a merged PR.
    async fn ship_judged(&self, judged: &Item) -> Option<Result<(Item, Option<String>)>> {
        let done = self.ship_one(judged).await;
        if let (Some(Ok((item, _))), Some(parent)) = (&done, judged.parent)
            && item.status == ItemStatus::Shipped
        {
            self.roll_up(parent, false).await;
        }
        done
    }

    /// `ship_judged` without its group following.
    async fn ship_one(&self, judged: &Item) -> Option<Result<(Item, Option<String>)>> {
        let id = judged.id;
        let changed = {
            let backlog = self.backlog.locked();
            match backlog.get(id) {
                Ok(now)
                    if now.status == judged.status
                        && now.branch == judged.branch
                        && now.checkout == judged.checkout
                        && now.pr == judged.pr =>
                {
                    let ship = ItemChange::Status {
                        status: ItemStatus::Shipped,
                    };
                    backlog.change(id, &ship, now_secs())
                }
                _ => return None,
            }
        };
        Some(match changed {
            Ok(item) => self.after_change(item).await,
            Err(e) => Err(e),
        })
    }

    /// Ships every open or proposed item whose pull request GitHub reports merged,
    /// with a note on its card naming the PR (ADR-0015 §2): the user's merge is
    /// the review, and the merge guard (#40) keeps merging theirs. A PR closed
    /// without merging ships nothing and is marked `pr_closed` for the board (open
    /// again, the mark goes); one `lookup` can't read (no `gh`, another host,
    /// offline) changes nothing, and `ship --merged` still covers those. `lookup` asks
    /// about a PR's URL from a directory, and may block. Returns how many shipped.
    pub(crate) async fn ship_merged_prs(&self, lookup: PrLookup) -> usize {
        let items = self.backlog.locked().load();
        let mut shipped = 0;
        let mut changed = false;
        for item in items.iter().cloned() {
            // Merged already, waiting on its pieces: nothing left to read.
            if !matches!(item.status, ItemStatus::Open | ItemStatus::Proposed) || item.pr_merged {
                continue;
            }
            let Some(url) = item.pr.clone() else {
                continue;
            };
            // `gh pr view <url>` needs no repository, but its own is the likeliest
            // to have the host's credentials configured.
            let dir = item
                .project
                .clone()
                .filter(|p| p.is_dir())
                .unwrap_or_else(std::env::temp_dir);
            let ask = Arc::clone(&lookup);
            let asked = url.clone();
            let asked_ms = crate::session::now_ms();
            let pr = tokio::task::spawn_blocking(move || ask(&dir, &asked))
                .await
                .unwrap_or(Pr::Unknown);
            // A merge this poll read may have left it conflicting (backlog #215).
            let pr = self.foresee(&url, pr);
            self.settle_pr(&pr);
            // What its sessions' rows check their wrap-ups against (backlog #355).
            self.saw_item_pr(&item, &pr);
            // A piece's green head is reviewed before the user is asked (#571).
            self.review_seen(&item, &items, &url, &pr, asked_ms).await;
            let held = self.review_shown(&url).is_some_and(|r| r.holds);
            // Green, waiting on the user: its session may take the next piece (#366).
            if !held
                && let Some(valkyrie_context::lifecycle::PrSeen::Open { green: true, .. }) =
                    crate::lifecycle::seen(&pr)
            {
                self.in_review(&item, &url);
            }
            let id = item.id;
            self.watching.locked().saw(
                &url,
                item.project.clone().unwrap_or_default(),
                Some(id),
                item.branch.clone(),
                &pr,
                now_secs(),
            );
            if let Some(review) = self.review_shown(&url) {
                let one = std::collections::HashMap::from([(url.clone(), review)]);
                self.watching.locked().add_reviews(one);
            }
            // How the steps policies took turned out, before a new flag can follow.
            self.judge_steps(&url, &pr);
            if let Pr::Open {
                url: pr_url,
                failed,
                conflicts,
                ..
            } = &pr
                && let Some(summary) = pr_summary(&url, failed, conflicts.as_deref())
                && !self.too_early(&url, &pr)
            {
                for (session, seq) in self.flag_pr(&item, pr_url, &summary) {
                    self.offer_step(
                        &crate::supervise::Watched::of_item(&item),
                        session,
                        seq,
                        &summary,
                        &pr,
                    )
                    .await;
                }
            }
            let (base, commit) = match &pr {
                // What `gh` leaves out is the branch's own head, in that branch too.
                Pr::Merged {
                    base, head, commit, ..
                } if commit.is_empty() => (base.clone(), head.clone()),
                Pr::Merged { base, commit, .. } => (base.clone(), commit.clone()),
                _ => Default::default(),
            };
            let closed = match pr {
                Pr::Merged { .. } => None,
                Pr::Closed { .. } => Some(true),
                Pr::Open { .. } => Some(false),
                Pr::None | Pr::Unknown => continue,
            };
            if let Some(closed) = closed {
                match self.backlog.locked().pr_closed(id, &url, closed) {
                    Ok(Some(_)) => changed = true,
                    Ok(None) => {}
                    Err(e) => tracing::warn!(id, "couldn't record its PR's state: {e:#}"),
                }
                continue;
            }
            if self.lands_later(&item, &base, &commit).await
                && let Err(e) = self.backlog.locked().lands(id, &url, &commit)
            {
                tracing::warn!(id, "couldn't record where its PR merged: {e:#}");
            }
            // Read again: a piece shipped earlier in this pass may have been its last.
            let open = open_pieces(&item, &self.backlog.locked().load());
            if open > 0 {
                let text = format!(
                    "PR {url} merged; it ships once its {open} open pieces are shipped or dropped."
                );
                let backlog = self.backlog.locked();
                match backlog.pr_merged(id, &url) {
                    Ok(Some(_)) => {
                        changed = true;
                        if let Err(e) = backlog.note(
                            id,
                            "valkyrie",
                            &text,
                            backlog::NoteOrigin::Brief,
                            now_secs(),
                        ) {
                            tracing::warn!(id, "couldn't note the merge on its card: {e:#}");
                        }
                    }
                    Ok(None) => {}
                    Err(e) => tracing::warn!(id, "couldn't record its PR merged: {e:#}"),
                }
                continue;
            }
            // Before it ships: shipping takes the checkout off the card.
            let own = self.item_sessions(&item);
            let note = match self.ship_judged(&item).await {
                None => continue,
                Some(Err(e)) => {
                    tracing::warn!(id, "couldn't ship on a merged PR: {e:#}");
                    continue;
                }
                Some(Ok((_, note))) => note.filter(|n| !n.is_empty()),
            };
            let mut text = format!("Shipped: PR {url} merged.");
            if let Some(note) = note {
                text = format!("{text}\n{note}");
            }
            if let Err(e) = self.backlog.locked().note(
                id,
                "valkyrie",
                &text,
                backlog::NoteOrigin::Brief,
                now_secs(),
            ) {
                tracing::warn!(id, "couldn't note the ship on its card: {e:#}");
            }
            tracing::info!(id, pr = url, "shipped a backlog item: its PR merged");
            shipped += 1;
            // Its sessions are the branch watch's from now on: not news there again.
            self.supervisor.locked().open_seen.remove(&url);
            if let Some(root) = Self::root_of(&item) {
                self.announce_merge(&url, &base, &own, &root, Some(&item));
            }
        }
        if shipped > 0 || changed {
            self.refresh_items();
        }
        shipped
    }

    /// Whether `item`'s pull request, merged into `base` as `commit`, isn't in the
    /// default branch yet. Not when either branch isn't known: it's done as far as
    /// anyone can tell.
    async fn lands_later(&self, item: &Item, base: &str, commit: &str) -> bool {
        let Some(root) = Self::root_of(item).filter(|_| !base.is_empty() && !commit.is_empty())
        else {
            return false;
        };
        let (base, commit) = (base.to_owned(), commit.to_owned());
        let later = move || {
            worktree::default_branch(&root).is_some_and(|main| main != base)
                && !worktree::landed(&root, &commit)
        };
        tokio::task::spawn_blocking(later).await.unwrap_or(false)
    }

    /// Asks about the shipped items whose work has reached the default branch since,
    /// as last fetched (backlog #747), and takes the questions that ran out off Needs
    /// you.
    pub(crate) async fn land(&self) {
        let items = self.backlog.locked().load();
        let on_the_way: Vec<(u32, PathBuf, String)> = items
            .iter()
            .filter_map(|i| Some((i.id, Self::root_of(i)?, i.lands.clone()?)))
            .collect();
        if !on_the_way.is_empty() {
            let read = move || {
                let mut arrived = on_the_way;
                arrived.retain(|(_, root, commit)| worktree::landed(root, commit));
                arrived.into_iter().map(|(id, _, at)| (id, at)).collect()
            };
            let arrived: Vec<_> = tokio::task::spawn_blocking(read).await.unwrap_or_default();
            if !arrived.is_empty() {
                if let Err(e) = self.backlog.locked().landed(&arrived, now_secs()) {
                    tracing::warn!("couldn't record what reached the default branch: {e:#}");
                }
                self.refresh_items();
            }
        }
        let shown = Arc::clone(&self.queue.borrow());
        let shown = shown.1.iter().filter(|m| m.quiet).count();
        if shown != valkyrie_context::meant::waiting(&items, now_secs()).len() {
            self.host.changed.notify_one();
        }
    }

    /// Shows an item's idle sessions as blocked on its pull request: red CI
    /// (backlog #67), since ci-fix only sees CI that finished before the agent
    /// stopped and CI usually fails minutes after; or a conflict with its base
    /// (#69), which comes when other work merges, long after the agent's last
    /// stop. Seen once, the same flag isn't raised again; it's raised anew when the
    /// session goes idle again or `summary` changes (`Session::flag_blocked`).
    /// Returns the sessions whose step is to be worked out, each with the transition
    /// that raised its flag: those it flagged, and any an upgrade cut short.
    fn flag_pr(&self, item: &Item, url: &str, summary: &str) -> Vec<(SessionId, u64)> {
        if item.boot != self.boot {
            return Vec::new();
        }
        let mut flagged = Vec::new();
        for &id in &item.sessions {
            let Ok(session) = self.get(id) else {
                continue;
            };
            if let Some(seq) = session.flag_pr(url, summary) {
                tracing::info!(
                    item = item.id,
                    session = id,
                    pr = url,
                    summary,
                    "flagged a PR"
                );
                flagged.push((id, seq));
            } else if let Some(seq) = self.unfinished_offer(&session, summary) {
                flagged.push((id, seq));
            }
        }
        flagged
    }

    /// `pr` as the poll read it. Once it merged, closed, or has every check done
    /// with nothing red or conflicting, the sessions blocked over it rest again
    /// (backlog #692), so they can be prompted.
    pub(crate) fn settle_pr(&self, pr: &Pr) {
        let url = match pr {
            Pr::Merged { url, .. } | Pr::Closed { url } => url,
            Pr::Open {
                url,
                failed,
                conflicts: None,
                settled: true,
                ..
            } if failed.is_empty() => url,
            _ => return,
        };
        for session in self.all() {
            if session.unblock_pr(url) {
                let id = session.info().id;
                tracing::info!(session = id, pr = url, "took back a PR's flag");
                self.drop_offer(id);
                self.reraise_tangles(id);
            }
        }
    }

    /// Reads the pull requests sessions are blocked over that this pass hasn't: one
    /// whose item shipped or moved on, or whose session left its branch.
    pub(crate) async fn read_blocked_prs(&self, lookup: PrLookup) {
        let mut asked = std::collections::HashSet::new();
        for session in self.all() {
            let Some(url) = session.blocked_pr() else {
                continue;
            };
            if self.watching.locked().read_now(&url) || !asked.insert(url.clone()) {
                continue;
            }
            let dir = Some(session.info().cwd)
                .filter(|d| d.is_dir())
                .unwrap_or_else(std::env::temp_dir);
            let ask = Arc::clone(&lookup);
            let pr = tokio::task::spawn_blocking(move || ask(&dir, &url))
                .await
                .unwrap_or(Pr::Unknown);
            self.settle_pr(&pr);
        }
    }

    /// Deletes item `id`, for the user only, since it can't be undone (drop is the
    /// one an agent may use). Its worktree goes as when shipped; one with work
    /// still in it keeps the item too.
    pub(crate) async fn delete_item(
        self: &Arc<Self>,
        id: u32,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        self.vouch(peer, "deleting a backlog item")?;
        let item = self.backlog.locked().get(id)?;
        // A session that took it may be on other work: only a launch's counts.
        let running = item.boot == self.boot
            && item
                .sessions
                .iter()
                .filter(|s| !item.taken.contains(s))
                .any(|&s| self.get(s).is_ok_and(|s| !s.exited()));
        if running {
            bail!(
                "an agent is still running on #{}; stop it first",
                item.number
            );
        }
        let mut note = None;
        if item.checkout.is_some() {
            // Its branch stays if it isn't merged, so unmerged work doesn't keep
            // the worktree as shipping does: else nothing could delete the item.
            let (removed, said) = self.take_checkout(&item, false).await?;
            if !removed {
                bail!("{said}; ship or drop #{} instead", item.number);
            }
            note = Some(said);
        }
        let item = self.backlog.locked().delete(id)?;
        self.drop_refiner(&item);
        tracing::info!(id, "backlog item deleted");
        if let Some(parent) = item.parent {
            self.roll_up(parent, false).await;
        }
        self.refresh_items();
        Ok(Reply::Item {
            item: Box::new(item),
            note,
        })
    }

    /// Takes an item's worktree away if nothing runs in it and it's clean, with its
    /// branch if that's merged. Says whether the worktree is gone, and what happened.
    /// A worktree on another branch stays; so, with `unmerged`, does one holding
    /// commits not in the default branch (backlog #238).
    pub(crate) async fn take_checkout(
        &self,
        item: &Item,
        unmerged: bool,
    ) -> Result<(bool, String)> {
        let (Some(project), Some(checkout)) = (item.project.clone(), item.checkout.clone()) else {
            return Ok((true, String::new()));
        };
        // Where each runs now, and where it started: a session launched here and
        // moved on to a follow-up item, or whose program runs elsewhere for now,
        // still comes back. Compared canonically: the OS spells a session's folder
        // resolved (case and short names on Windows, links), the card as made.
        let canonical =
            |p: &std::path::Path| valkyrie_proto::canonical(p).unwrap_or_else(|_| p.to_path_buf());
        let inside = canonical(&checkout);
        let busy = self.listed().iter().any(|s| {
            !s.exited()
                && [s.info().cwd, s.started_in().to_path_buf()]
                    .iter()
                    .any(|at| canonical(at).starts_with(&inside))
        });
        if busy {
            return Ok((
                false,
                format!(
                    "kept {}: a session is still running in it",
                    checkout.display()
                ),
            ));
        }
        let branch = item.branch.clone();
        Ok(tokio::task::spawn_blocking(move || {
            if checkout.is_dir()
                && let Some(why) =
                    worktree::kept_for(&project, &checkout, branch.as_deref(), unmerged)
            {
                return (false, format!("kept {}: {why}", checkout.display()));
            }
            // Merged, squash merges included: then the branch goes too, though
            // `git branch -d` would keep a squashed one.
            let merged = worktree::merged_head(&project, &checkout);
            worktree::remove(&project, &checkout, branch.as_deref(), merged.as_deref())
        })
        .await?)
    }

    /// Leaves a note on item `id`, from anyone. An agent's reaches the item's
    /// next brief only on an item its own session was launched for: a brief is a
    /// prompt the user starts, so one from anywhere else, a take included, is
    /// shown on the card and kept out of it. One from an agent on another item
    /// says which, so the user can follow it back.
    pub(crate) fn note_item(&self, id: u32, text: &str, peer: Option<Peer>) -> Result<Reply> {
        let caller = self.caller(peer);
        let by = caller.agent.clone().unwrap_or_else(|| "human".into());
        let mut origin = backlog::NoteOrigin::Brief;
        if caller.agent.is_some() {
            let item = self.backlog.locked().get(id)?;
            let session = caller.session.as_ref().map(|s| s.info().id);
            let on = session.filter(|s| item.boot == self.boot && item.sessions.contains(s));
            origin = match on {
                // Any agent may take any accepted item, so its notes inform the
                // user but never reach a prompt the user starts.
                Some(s) if item.taken.contains(&s) => backlog::NoteOrigin::Take,
                Some(_) => backlog::NoteOrigin::Brief,
                None => {
                    backlog::NoteOrigin::Aside(session.and_then(|s| self.item_of(s)).map(|i| i.id))
                }
            };
        }
        let item = self
            .backlog
            .locked()
            .note(id, &by, text, origin, now_secs())?;
        tracing::info!(id, by, "backlog note left");
        self.refresh_items();
        Ok(Reply::Item {
            item: Box::new(item),
            note: None,
        })
    }

    /// What item `id`'s checkout holds now, from git.
    pub(crate) async fn item_facts(&self, id: u32) -> Result<Reply> {
        let item = self.backlog.locked().get(id)?;
        let facts = match (item.project, item.checkout) {
            (Some(repo), Some(checkout)) => {
                tokio::task::spawn_blocking(move || worktree::facts(&repo, &checkout)).await?
            }
            _ => None,
        };
        Ok(Reply::ItemFacts { facts })
    }

    /// The session on `piece` now, for an orchestrator's brief: "session 12,
    /// working".
    fn running_on(&self, piece: &Item) -> Option<String> {
        if piece.boot != self.boot {
            return None;
        }
        piece.sessions.iter().rev().find_map(|id| {
            let s = self.get(*id).ok().filter(|s| !s.exited())?;
            let state = match s.info().status.state {
                // "done" is its turn, not the piece.
                AgentState::ReviewReady => AgentState::Idle,
                state => state,
            };
            Some(format!("session {id}, {}", state.label()))
        })
    }

    /// Starts `agent` on item `id`: in the checkout an earlier launch made if it's
    /// still there, else in a new worktree on the item's branch (or the repository
    /// itself without `worktree`). `model` as `ClientMsg::LaunchItem` has it.
    /// Returns the spawn's reply.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn launch_item(
        self: &Arc<Self>,
        id: u32,
        agent: &str,
        model: Option<String>,
        worktree: bool,
        size: Size,
        env: Vec<(String, Option<String>)>,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        if !valkyrie_proto::agent::BRIEFED.contains(&agent) {
            bail!(
                "an item starts {}, not {agent}",
                valkyrie_proto::agent::briefed_list()
            );
        }
        let item = self.backlog.locked().get(id)?;
        let model = match model {
            Some(model) => model.trim().to_owned(),
            None => item
                .launch
                .as_ref()
                .filter(|l| l.agent == agent)
                .map(|l| l.model.clone())
                .unwrap_or_default(),
        };
        check_model(&model)?;
        match item.status {
            ItemStatus::Open => {}
            ItemStatus::Proposed => bail!(self.ask_instead(&item, peer)),
            other => bail!("#{} is {}; reopen it first", item.number, other.as_str()),
        }
        let Some(project) = item.project.clone() else {
            bail!(
                "#{} has no folder yet; pick the repository it's for",
                item.number
            );
        };
        let caller = self.caller(peer);
        // One session on an item at a time; held from here until the new one is
        // recorded on it, so a take or launch meanwhile is refused too.
        // The user's own session doesn't count; an agent's does, so it can't put a
        // second live session on an item it holds.
        let mine = match caller.agent {
            None => caller.session.as_ref().map(|s| s.info().id),
            Some(_) => None,
        };
        let (from, _launching) = {
            let backlog = self.backlog.locked();
            let item = backlog.get(id)?;
            if caller.agent.is_some() && item.kept() {
                bail!("{}", kept_from(&item));
            }
            // Agents, policies and chains wait for the user here (backlog #732).
            if caller.agent.is_some()
                && let Some(held) = item.held()
            {
                bail!("#{}: {}", item.number, held.says());
            }
            let from = self.claim(
                &item,
                mine,
                caller.agent.is_some(),
                caller.session.as_ref().map(|s| s.info().id),
                Claim::Launch,
            )?;
            // Low on memory, only the user starts one (backlog #593). Last, so what
            // waiting wouldn't change is said first.
            let key = format!("item {id}");
            match caller.agent {
                Some(_) => self.memory_room(&key, &format!("#{} {}", item.number, item.title))?,
                None => self.memory_let(&key),
            }
            self.launching.locked().insert(id);
            (from, Launching(self, id))
        };
        let branch = item
            .branch
            .clone()
            .unwrap_or_else(|| backlog::branch(&item));
        let (cwd, new_worktree) = match &item.checkout {
            Some(checkout) if checkout.is_dir() => (checkout.clone(), None),
            _ if worktree => (project.clone(), Some(branch.clone())),
            _ => (project.clone(), None),
        };
        let mut name: String = format!("#{} {}", item.number, item.title)
            .chars()
            .take(40)
            .collect();
        name = name.trim_end().to_owned();
        let mut env = env;
        // The item it's on, for `valk todo show` in the session.
        env.push(("VALK_ITEM".into(), Some(id.to_string())));
        let items = self.backlog.locked().load();
        let on = |piece: &Item| self.running_on(piece);
        let lead = self.lead_of(&item, &items);
        let brief = backlog::brief_with(&item, &items, &on, &lead);
        let spec = SpawnSpec {
            command: agent_command(agent, &model, brief),
            cwd: Some(cwd),
            name: Some(name),
            size,
            env,
            worktree: new_worktree.clone(),
            hidden: false,
            ..Default::default()
        };
        let registry = Arc::clone(self);
        let reply = crate::in_worktree(spec, move |spec| crate::spawn(&registry, spec)).await?;
        let Reply::Session { info } = &reply else {
            return Ok(reply);
        };
        let checkout = new_worktree.map(|b| (b, checkout_of(info)));
        self.backlog
            .locked()
            .launched(id, info.id, self.boot, &from, checkout, now_secs())?;
        let launch = ItemLaunch {
            agent: agent.to_owned(),
            model,
        };
        self.backlog.locked().launched_with(id, launch)?;
        self.orchestrators.locked().launched(&item, &items, info.id);
        tracing::info!(id, session = info.id, "launched a backlog item");
        self.refresh_items();
        // Its brief said what the user made of the mockup, and what's agreed now.
        self.answer_heard(About::Mockup, &item);
        self.answer_heard(About::Intent, &item);
        Ok(reply)
    }
}

/// An item's title from what its session was last asked: one line, kept short.
/// What's wrong with an open pull request, short enough for the queue: "CI red
/// on PR #N: <the checks that failed>", "PR #N conflicts with <base>", or both.
/// `None` when it's neither.
pub(crate) fn pr_summary(url: &str, failed: &[Check], conflicts: Option<&str>) -> Option<String> {
    const SHOWN: usize = 3;
    let pr = url
        .rsplit_once("/pull/")
        .map_or("its pull request".to_owned(), |(_, n)| format!("PR #{n}"));
    let red = (!failed.is_empty()).then(|| {
        let mut names: Vec<&str> = failed.iter().take(SHOWN).map(|c| c.name.as_str()).collect();
        let more = failed.len().saturating_sub(SHOWN);
        let more = (more > 0).then(|| format!("{more} more"));
        names.extend(more.as_deref());
        names.join(", ")
    });
    Some(match (conflicts, red) {
        (None, None) => return None,
        (None, Some(red)) => format!("CI red on {pr}: {red}"),
        (Some(base), None) => format!("{pr} conflicts with {base}"),
        (Some(base), Some(red)) => format!("{pr} conflicts with {base}; CI red: {red}"),
    })
}

fn short_title(prompt: &str) -> String {
    const MAX: usize = 80;
    let prompt = backlog::one_line(prompt);
    let prompt = prompt.trim();
    if prompt.chars().count() <= MAX {
        return prompt.to_owned();
    }
    let cut: String = prompt.chars().take(MAX - 1).collect();
    format!("{}…", cut.trim_end())
}

/// The branch an adopted session's checkout is on, unless it's the repository's
/// default (work there has no branch of its own to ship by) or detached.
fn adopted_branch(cwd: &std::path::Path) -> Option<String> {
    if !valkyrie_context::project::in_git(cwd) {
        return None;
    }
    let branch = worktree::git_out(cwd, &["symbolic-ref", "--quiet", "--short", "HEAD"]).ok()?;
    let default = worktree::default_branch(&valkyrie_context::project::root(cwd));
    (!branch.is_empty() && default.as_deref() != Some(branch.as_str())).then_some(branch)
}

/// The command that starts `agent` on `brief`, on `model` unless it's empty.
/// What tests start instead of a real agent: `sleep`, never `claude` itself.
#[cfg(test)]
pub(crate) static AGENT_STANDIN: std::sync::Mutex<Option<Vec<String>>> =
    std::sync::Mutex::new(None);

pub(crate) fn agent_command(agent: &str, model: &str, brief: String) -> Vec<String> {
    #[cfg(test)]
    if let Some(standin) = AGENT_STANDIN.locked().clone() {
        return standin;
    }
    valkyrie_proto::agent::brief_command(agent, model, brief)
}

/// Why an agent is refused a piece the user keeps.
pub(crate) fn kept_from(item: &Item) -> String {
    format!(
        "the user keeps #{} for themselves: leave it to them",
        item.number
    )
}

/// Refuses a model name that isn't one: it goes on the agent's command line, so
/// it mustn't read as a flag or carry spaces.
pub(crate) fn check_model(model: &str) -> Result<()> {
    const MAX: usize = 100;
    let fits = |c: char| c.is_ascii_alphanumeric() || "._-:/[]@".contains(c);
    if model.len() > MAX || model.starts_with('-') || !model.chars().all(fits) {
        bail!("{model:?} isn't a model name");
    }
    Ok(())
}

/// The session a refused claim names: the launch's own, else the newest holder.
fn blocker_of(how: Claim, launched: Option<SessionId>, newest: SessionId) -> SessionId {
    match how {
        Claim::Launch => launched.unwrap_or(newest),
        Claim::Take { .. } => newest,
    }
}

/// What `Registry::claim` is asked for.
#[derive(Clone, Copy)]
pub(crate) enum Claim {
    /// A take; `steal` (the user's) hands the item over from whoever has it.
    Take {
        steal: bool,
    },
    Launch,
}

/// Marks an item as being launched until dropped, whatever becomes of the launch.
struct Launching<'a>(&'a Registry, u32);

impl Drop for Launching<'_> {
    fn drop(&mut self) {
        self.0.launching.locked().remove(&self.1);
    }
}

/// The new worktree's top: the session starts there, since it was asked for at the
/// repository's root.
fn checkout_of(info: &SessionInfo) -> PathBuf {
    valkyrie_context::project::checkout(&info.cwd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn a_model_goes_on_the_command_line_as_each_agent_takes_it() {
        let brief = || "the brief".to_owned();
        assert_eq!(
            agent_command("claude", "", brief()),
            ["claude", "the brief"]
        );
        assert_eq!(
            agent_command("claude", "opus", brief()),
            ["claude", "--model", "opus", "the brief"]
        );
        assert_eq!(
            agent_command("codex", "gpt-5-codex", brief()),
            ["codex", "-m", "gpt-5-codex", "the brief"]
        );
        // pi takes the brief as its first message too (backlog #428).
        assert_eq!(
            agent_command("pi", "anthropic/claude-sonnet-4-5", brief()),
            ["pi", "--model", "anthropic/claude-sonnet-4-5", "the brief"]
        );
        // Copilot takes its first message only as -i (backlog #443).
        assert_eq!(
            agent_command("copilot", "", brief()),
            ["copilot", "-i", "the brief"]
        );
    }

    #[test]
    fn only_a_model_name_reaches_the_command_line() {
        for ok in ["", "opus", "claude-opus-5-5", "claude-sonnet-4-5[1m]", "o3"] {
            assert!(check_model(ok).is_ok(), "{ok}");
        }
        for bad in ["--dangerously-skip-permissions", "opus haiku", "a;b", "x\n"] {
            assert!(check_model(bad).is_err(), "{bad}");
        }
        assert!(check_model(&"a".repeat(101)).is_err());
    }

    #[test]
    fn nothing_claims_an_item_while_a_launch_is_starting_on_it() {
        let dir = std::env::temp_dir().join(format!("valkyrie-claim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            std::path::Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        let new = NewItem {
            title: "x".into(),
            body: String::new(),
            kind: Default::default(),
            cwd: None,
            attachments: Vec::new(),
            ..Default::default()
        };
        let item = registry.backlog.locked().add(&new, "human", 1).unwrap();
        let take = |steal| registry.claim(&item, Some(3), false, Some(3), Claim::Take { steal });
        assert_eq!(take(false).unwrap(), Vec::<SessionId>::new());
        {
            registry.launching.locked().insert(item.id);
            let _launching = Launching(&registry, item.id);
            for steal in [false, true] {
                let refused = take(steal).unwrap_err().to_string();
                assert!(refused.contains("being launched right now"), "{refused}");
            }
            let refused = registry.claim(&item, None, false, None, Claim::Launch);
            assert!(refused.is_err(), "nor a second launch");
        }
        // Its guard dropped, whatever became of the launch: free again.
        assert!(take(false).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Backlog #731: the live push and every reply hide a draft from an agent that
    /// didn't write it, and show the user it; the user's queue names it.
    #[tokio::test]
    async fn a_draft_intents_text_is_pushed_to_the_user_and_no_other_agent() {
        let dir = std::env::temp_dir().join(format!("valkyrie-draft-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            std::path::Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        let id = {
            let b = registry.backlog.locked();
            let new = NewItem {
                title: "x".into(),
                ..Default::default()
            };
            let id = b.add(&new, "human", 1).unwrap().id;
            let draft = valkyrie_proto::Intent {
                why: "SECRET".into(),
                ..Default::default()
            };
            b.draft_intent(id, &draft, "claude", Some(4), registry.boot, 2)
                .unwrap();
            id
        };
        registry.refresh_items();
        for (reader, reads) in [
            (None, true),
            (Some(Some(4)), true),
            (Some(Some(5)), false),
            (Some(None), false),
        ] {
            let (out, mut got) = tokio::sync::mpsc::channel(32);
            let task = tokio::spawn(crate::forward_queue(Arc::clone(&registry), reader, out));
            let said = loop {
                let msg = got.recv().await.expect("the items are pushed");
                if matches!(*msg, valkyrie_proto::ServerMsg::Items { .. }) {
                    break serde_json::to_string(&*msg).unwrap();
                }
            };
            task.abort();
            assert_eq!(said.contains("SECRET"), reads, "{reader:?}: {said}");
            assert!(said.contains("intent_draft"), "that one waits is no secret");
        }
        // With no peer to tell who asks, it's an agent's (fail closed).
        for reply in [registry.items(), registry.note_item(id, "n", None).unwrap()] {
            let said = serde_json::to_string(&registry.hide_drafts(reply, None)).unwrap();
            assert!(!said.contains("SECRET"), "{said}");
        }
        let moves = registry.compute_moves();
        assert_eq!(moves[0].text, "accept intent for #1", "{moves:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_merged_pr_ships_its_item_and_nothing_else_does() {
        let dir = std::env::temp_dir().join(format!("valkyrie-prship-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            std::path::Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        let new = |title: &str| NewItem {
            title: title.into(),
            body: String::new(),
            kind: Default::default(),
            cwd: None,
            attachments: Vec::new(),
            ..Default::default()
        };
        let url = |n: u32| format!("https://github.com/o/r/pull/{n}");
        let (merged, closed, unknown, proposed, none) = {
            let b = registry.backlog.locked();
            let with_pr = |title: &str, n: u32, filed_by: Option<(u64, SessionId)>| {
                let by = if filed_by.is_some() {
                    "claude"
                } else {
                    "human"
                };
                let item = b.add_filed(&new(title), by, filed_by, 1).unwrap();
                if filed_by.is_none() {
                    let open = ItemChange::Status {
                        status: ItemStatus::Open,
                    };
                    b.change(item.id, &open, 1).unwrap();
                }
                let pr = url(n);
                b.taken(item.id, 3, 7, &[], None, Some(&pr), None, 1)
                    .unwrap()
                    .id
            };
            let ids = (
                with_pr("merged", 1, None),
                with_pr("closed", 2, None),
                with_pr("unknown", 3, None),
                with_pr("an agent's own", 4, Some((7, 3))),
            );
            let none = b.add(&new("no pr"), "human", 1).unwrap().id;
            (ids.0, ids.1, ids.2, ids.3, none)
        };
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        let lookup: PrLookup = Arc::new(move |_, pr| {
            seen.locked().push(pr.to_owned());
            let url = pr.to_owned();
            match pr.rsplit('/').next() {
                Some("1" | "4") => Pr::merged(url),
                Some("2") => Pr::Closed { url },
                _ => Pr::Unknown,
            }
        });
        assert_eq!(registry.ship_merged_prs(lookup.clone()).await, 2);
        let get = |id| registry.backlog.locked().get(id).unwrap();
        let item = get(merged);
        assert_eq!(item.status, ItemStatus::Shipped);
        assert!(!item.unaccepted);
        let note = item.notes.last().unwrap();
        assert_eq!(note.by, "valkyrie");
        assert!(note.text.contains(&url(1)), "{}", note.text);
        // Merged accepts the work, not the proposal: reopened, it's proposed again.
        let item = get(proposed);
        assert_eq!((item.status, item.unaccepted), (ItemStatus::Shipped, true));
        for id in [closed, unknown] {
            assert_eq!(get(id).status, ItemStatus::Open);
            assert!(get(id).notes.is_empty());
        }
        assert_eq!(get(none).status, ItemStatus::Open);
        // Closed is marked for the board; unreadable says nothing either way.
        assert!(get(closed).pr_closed);
        assert!(!get(unknown).pr_closed);
        // Only items with a PR are asked about; shipped ones aren't asked again.
        assert_eq!(asked.locked().len(), 4);
        assert_eq!(registry.ship_merged_prs(lookup).await, 0);
        assert_eq!(*asked.locked(), [1, 2, 3, 4, 2, 3].map(url).to_vec());
        // Reopened on GitHub, the mark goes.
        let reopened: PrLookup = Arc::new(|_, pr| Pr::Open {
            url: pr.to_owned(),
            failed: vec![],
            conflicts: None,
            head: String::new(),
            settled: true,
            author: String::new(),
        });
        assert_eq!(registry.ship_merged_prs(reopened).await, 0);
        assert!(!get(closed).pr_closed);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Backlog #747: merged into the default branch it's asked about at once; into
    /// another, once that reaches it. Only the user may answer.
    #[tokio::test]
    async fn its_asked_about_once_its_in_the_default_branch() {
        let dir = std::env::temp_dir().join(format!("valkyrie-meant-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &str| {
            let out = std::process::Command::new("git")
                .current_dir(&repo)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args.split(' '))
                .output()
                .unwrap();
            assert!(out.status.success(), "{args}: {out:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        git("init -q -b main");
        git("commit -q --allow-empty -m start");
        git("checkout -q -b next");
        std::fs::write(repo.join("a"), "a").unwrap();
        git("add a");
        git("commit -q -m work");
        let at = git("rev-parse HEAD");
        git("checkout -q main");
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            std::path::Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        let url = |n: u32| format!("https://github.com/o/r/pull/{n}");
        let (direct, stacked) = {
            let b = registry.backlog.locked();
            let add = |n: u32| {
                let new = NewItem {
                    title: format!("item {n}"),
                    cwd: Some(repo.clone()),
                    ..Default::default()
                };
                let id = b.add(&new, "human", 1).unwrap().id;
                let intent = valkyrie_proto::Intent {
                    why: "w".into(),
                    ..Default::default()
                };
                let set = ItemChange::Intent {
                    intent: Box::new(intent),
                    draft: None,
                    pieces: None,
                };
                b.change(id, &set, 1).unwrap();
                b.taken(id, 3, 7, &[], None, Some(&url(n)), None, 1)
                    .unwrap();
                id
            };
            (add(1), add(2))
        };
        let lookup: PrLookup = Arc::new(move |_, pr| match pr.ends_with("/1") {
            true => Pr::merged(pr),
            false => Pr::Merged {
                url: pr.into(),
                base: "next".into(),
                head: String::new(),
                commit: at.clone(),
                author: "me".into(),
            },
        });
        assert_eq!(registry.ship_merged_prs(lookup).await, 2);
        registry.land().await;
        let asks = || -> Vec<String> {
            let moves = registry.compute_moves();
            moves.into_iter().map(|m| m.text).collect()
        };
        assert_eq!(asks(), ["is #1 what you meant?"]);
        let get = |id| registry.backlog.locked().get(id).unwrap();
        assert_eq!(get(stacked).status, ItemStatus::Shipped);
        git("merge -q --no-ff -m merge next");
        registry.land().await;
        assert_eq!(asks(), ["is #1 what you meant?", "is #2 what you meant?"]);
        assert_eq!(get(stacked).lands, None);

        let no = ItemChange::Meant {
            answer: valkyrie_proto::MeantAnswer::No,
            words: "not this".into(),
        };
        let refused = registry.change_item(direct, no, None).await.unwrap_err();
        assert!(refused.to_string().contains("is for the user"), "{refused}");
        assert!(get(direct).meant_open().is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Backlog #235: a group's parent ships with its last piece, waits on its
    /// pieces when its own PR merges first, and reopens when a piece does.
    #[tokio::test]
    async fn a_group_ships_with_its_last_piece() {
        let dir = std::env::temp_dir().join(format!("valkyrie-group-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            std::path::Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        let url = |n: u32| format!("https://github.com/o/r/pull/{n}");
        let (plan, one, two, own, piece) = {
            let b = registry.backlog.locked();
            let add = |title: &str, parent| {
                let new = NewItem {
                    title: title.into(),
                    parent,
                    ..Default::default()
                };
                b.add(&new, "human", 1).unwrap().id
            };
            let with_pr = |id, n| {
                b.taken(id, 3, 7, &[], None, Some(&url(n)), None, 1)
                    .unwrap();
            };
            let plan = add("plan", None);
            let (one, two) = (add("one", Some(plan)), add("two", Some(plan)));
            let own = add("has its own PR", None);
            let piece = add("its piece", Some(own));
            with_pr(one, 1);
            with_pr(own, 2);
            with_pr(piece, 3);
            (plan, one, two, own, piece)
        };
        let get = |id| registry.backlog.locked().get(id).unwrap();
        let merged = |which: &'static [&'static str]| -> PrLookup {
            Arc::new(move |_, pr| match pr.rsplit('/').next() {
                Some(n) if which.contains(&n) => Pr::merged(pr.to_owned()),
                _ => Pr::Unknown,
            })
        };
        // #2's PR merges and it ships; #4's merges too, but #4 waits on its piece.
        assert_eq!(registry.ship_merged_prs(merged(&["1", "2"])).await, 1);
        assert_eq!(get(one).status, ItemStatus::Shipped);
        assert_eq!(get(plan).status, ItemStatus::Open, "#3 is still open");
        let waiting = get(own);
        assert_eq!(waiting.status, ItemStatus::Open);
        assert!(waiting.pr_merged);
        assert!(waiting.notes.last().unwrap().text.contains("1 open pieces"));
        // Its piece's PR merges: the piece ships, and so does the parent.
        assert_eq!(registry.ship_merged_prs(merged(&["3"])).await, 1);
        assert_eq!(get(piece).status, ItemStatus::Shipped);
        assert_eq!(get(own).status, ItemStatus::Shipped);
        // The last piece of the plan is dropped: the plan, with no work of its
        // own, ships with a note saying why.
        let set = |id, status| {
            registry
                .backlog
                .locked()
                .change(id, &ItemChange::Status { status }, 2)
                .unwrap();
        };
        set(two, ItemStatus::Dropped);
        registry.roll_up(plan, false).await.unwrap();
        let shipped = get(plan);
        assert_eq!(shipped.status, ItemStatus::Shipped);
        assert!(
            shipped
                .notes
                .last()
                .unwrap()
                .text
                .contains("all 2 of its pieces")
        );
        // Pieces only proposed finish nothing by being dropped (#732), nor does the
        // last one going while its draft intent waits.
        let split = |draft: bool| {
            let b = registry.backlog.locked();
            let new = |parent| NewItem {
                title: "split".into(),
                parent,
                ..Default::default()
            };
            let up = b.add(&new(None), "human", 1).unwrap().id;
            let by = (!draft).then_some((7, 3));
            let who = if draft { "human" } else { "claude" };
            let piece = b.add_filed(&new(Some(up)), who, by, 1).unwrap().id;
            if draft {
                let why = valkyrie_proto::Intent {
                    why: "w".into(),
                    ..Default::default()
                };
                b.draft_intent(up, &why, "claude", Some(3), 7, 1).unwrap();
            }
            let status = ItemStatus::Dropped;
            b.change(piece, &ItemChange::Status { status }, 2).unwrap();
            up
        };
        for draft in [false, true] {
            let up = split(draft);
            assert!(registry.roll_up(up, false).await.is_none(), "{draft}");
            assert_eq!(get(up).status, ItemStatus::Open);
        }
        // Nothing changes on a roll-up with nothing reopened...
        assert!(registry.roll_up(plan, false).await.is_none());
        // ...but a piece reopened reopens it.
        set(two, ItemStatus::Open);
        registry.roll_up(plan, true).await.unwrap();
        assert_eq!(get(plan).status, ItemStatus::Open);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A PR that goes red after its session's last stop shows that session as
    /// blocked (backlog #67), once, and so does one that conflicts with its base
    /// after main moved (#69); a busy session, or another boot's, is left be.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_red_or_conflicting_pr_flags_its_idle_session() {
        let dir = std::env::temp_dir().join(format!("valkyrie-red-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            std::path::Path::new("/bin/true"),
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
            let s = registry.get(info.id).unwrap();
            s.as_agent("claude");
            s
        };
        let (idle, busy, old, behind) = (spawn(), spawn(), spawn(), spawn());
        let url = |n: u32| format!("https://github.com/o/r/pull/{n}");
        let with_pr = |session: &Arc<crate::session::Session>, n: u32, boot: u64| {
            let b = registry.backlog.locked();
            let new = NewItem {
                title: format!("item {n}"),
                ..Default::default()
            };
            let item = b.add(&new, "human", 1).unwrap();
            let open = ItemChange::Status {
                status: ItemStatus::Open,
            };
            b.change(item.id, &open, 1).unwrap();
            let id = session.info().id;
            b.taken(item.id, id, boot, &[], None, Some(&url(n)), None, 1)
                .unwrap()
                .id
        };
        with_pr(&idle, 1, registry.boot);
        with_pr(&busy, 2, registry.boot);
        with_pr(&old, 3, registry.boot + 1);
        with_pr(&behind, 4, registry.boot);
        // A turn under way: news of its PR waits for it to stop.
        busy.hook(
            "claude",
            1,
            serde_json::json!({"hook_event_name": "UserPromptSubmit", "prompt": "fix it"}),
        );
        let check = |name: &str| Check {
            name: name.into(),
            url: String::new(),
            run: None,
            cancelled: false,
        };
        // PR #4 is green but six merges landed on main since it was pushed.
        let red: PrLookup = Arc::new(move |_, pr| {
            let behind = pr.ends_with("/4");
            Pr::Open {
                url: pr.to_owned(),
                failed: if behind {
                    vec![]
                } else {
                    vec![check("windows"), check("lint")]
                },
                conflicts: behind.then(|| "main".to_owned()),
                head: String::new(),
                settled: true,
                author: String::new(),
            }
        });
        let state = |s: &Arc<crate::session::Session>| s.info().status;
        assert_eq!(registry.ship_merged_prs(red.clone()).await, 0);
        let flagged = state(&idle);
        assert_eq!(flagged.state, AgentState::Blocked);
        assert_eq!(
            flagged.summary.as_deref(),
            Some("CI red on PR #1: windows, lint")
        );
        assert!(!flagged.seen);
        assert_eq!(state(&busy).state, AgentState::Working);
        assert_eq!(state(&old).state, AgentState::Idle);
        let conflicted = state(&behind);
        assert_eq!(conflicted.state, AgentState::Blocked);
        assert_eq!(
            conflicted.summary.as_deref(),
            Some("PR #4 conflicts with main")
        );
        // Each flag offers its step: red outside Actions can only be
        // fixed, a conflict merges the base in; nothing on a busy session.
        {
            use crate::context::{AS_CALLER, Caller};
            use valkyrie_proto::StepAction;
            let flag = |s: &Arc<crate::session::Session>| registry.flag_of(s, s.info().id);
            let red_flag = flag(&idle).unwrap();
            let red_step = red_flag.step.clone().unwrap();
            assert_eq!(red_step.action, StepAction::CiFix);
            assert!(
                red_step.why.contains("isn't GitHub Actions"),
                "{}",
                red_step.why
            );
            assert_eq!(red_flag.pr, url(1));
            let conflict = flag(&behind).unwrap();
            assert_eq!(
                conflict.step.as_ref().unwrap().action,
                StepAction::MergeBase
            );
            assert!(flag(&busy).is_none() && flag(&old).is_none());
            let queued = registry.compute_queue();
            let row = queued
                .iter()
                .find(|q| q.session == behind.info().id)
                .unwrap();
            assert_eq!(row.flag.as_ref(), Some(&conflict));
            let as_caller = |agent: Option<&str>| {
                let agent = agent.map(str::to_owned);
                AS_CALLER.with(|c| {
                    *c.borrow_mut() = Some(Box::new(move || Caller {
                        agent: agent.clone(),
                        session: None,
                        bridge: false,
                        desktop: false,
                    }))
                });
            };
            let behind_id = behind.info().id;
            as_caller(Some("claude"));
            let refused = registry
                .take_step(behind_id, conflict.seq, StepAction::MergeBase, None)
                .await;
            assert!(refused.is_err_and(|e| e.to_string().contains("is for the user")));
            as_caller(None);
            let stale = registry
                .take_step(behind_id, conflict.seq + 1, StepAction::MergeBase, None)
                .await;
            assert!(stale.is_err_and(|e| e.to_string().contains("moved on")));
            let other = registry
                .take_step(behind_id, conflict.seq, StepAction::Rerun, None)
                .await;
            assert!(other.is_err_and(|e| e.to_string().contains("isn't offered")));
            let Reply::StepTaken { said } = registry
                .take_step(behind_id, conflict.seq, StepAction::MergeBase, None)
                .await
                .unwrap()
            else {
                panic!("no StepTaken");
            };
            assert_eq!(said, format!("asked session {behind_id} to merge main in"));
            // Taken, it isn't offered again; the flag stays until the agent starts.
            let taken = flag(&behind).unwrap();
            assert!(taken.step.is_none() && !taken.working);
            // Left: the flag stays, the offer goes.
            registry
                .take_step(idle.info().id, red_flag.seq, StepAction::Leave, None)
                .await
                .unwrap();
            let left = flag(&idle).unwrap();
            assert_eq!(left.reason, red_flag.reason);
            assert!(left.step.is_none());
            AS_CALLER.with(|c| *c.borrow_mut() = None);
        }
        // Looked at, it isn't raised again while the PR stays red.
        idle.mark_seen(flagged.seq);
        assert_eq!(registry.ship_merged_prs(red).await, 0);
        assert_eq!(state(&idle).seq, flagged.seq);
        assert!(state(&idle).seen);
        // Still running says nothing.
        let running: PrLookup = Arc::new(|_, pr| Pr::Open {
            url: pr.to_owned(),
            failed: vec![],
            conflicts: None,
            head: String::new(),
            settled: false,
            author: String::new(),
        });
        registry.ship_merged_prs(running).await;
        assert_eq!(state(&busy).state, AgentState::Working);
        assert_eq!(state(&idle).seq, flagged.seq);
        // Still blocked on its red CI when main moves: the new reason replaces the
        // old flag, and shows as news again.
        let conflicting: PrLookup = Arc::new(move |_, pr| Pr::Open {
            url: pr.to_owned(),
            failed: vec![check("windows")],
            conflicts: Some("main".to_owned()),
            head: String::new(),
            settled: true,
            author: String::new(),
        });
        registry.ship_merged_prs(conflicting.clone()).await;
        let both = state(&idle);
        assert_eq!(
            both.summary.as_deref(),
            Some("PR #1 conflicts with main; CI red: windows")
        );
        assert!(both.seq > flagged.seq && !both.seen);
        idle.mark_seen(both.seq);
        registry.ship_merged_prs(conflicting).await;
        assert_eq!(state(&idle).seq, both.seq);

        for s in [idle, busy, old, behind] {
            s.kill();
        }
        // Best effort: on Windows a just-killed child can still hold the dir.
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Backlog #302: a session with several red PRs is flagged once over each, not
    /// again on every poll as they replace each other; a new reason on one is
    /// still news, and one PR settled shows what's still wrong with another.
    #[cfg(unix)]
    #[tokio::test]
    async fn several_red_prs_flag_their_session_once_each() {
        let dir = std::env::temp_dir().join(format!("valkyrie-reds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            std::path::Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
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
        let s = registry.get(info.id).unwrap();
        s.as_agent("claude");
        for n in [1, 2] {
            let b = registry.backlog.locked();
            let new = NewItem {
                title: format!("item {n}"),
                ..Default::default()
            };
            let item = b.add(&new, "human", 1).unwrap();
            let open = ItemChange::Status {
                status: ItemStatus::Open,
            };
            b.change(item.id, &open, 1).unwrap();
            let url = format!("https://github.com/o/r/pull/{n}");
            b.taken(
                item.id,
                info.id,
                registry.boot,
                &[],
                None,
                Some(&url),
                None,
                1,
            )
            .unwrap();
        }
        // What's red on PR #1 and on PR #2; nothing is green.
        let reds = |one: Option<&'static str>, two: Option<&'static str>| -> PrLookup {
            Arc::new(move |_, pr| Pr::Open {
                url: pr.to_owned(),
                failed: if pr.ends_with("/1") { one } else { two }
                    .into_iter()
                    .map(|name| Check {
                        name: name.into(),
                        url: String::new(),
                        run: None,
                        cancelled: false,
                    })
                    .collect(),
                conflicts: None,
                head: String::new(),
                settled: true,
                author: String::new(),
            })
        };
        let status = || s.info().status;
        let start = status().seq;
        registry
            .ship_merged_prs(reds(Some("lint"), Some("web")))
            .await;
        let first = status();
        assert_eq!(first.state, AgentState::Blocked);
        assert_eq!(first.seq, start + 2, "one flag for each");
        s.mark_seen(first.seq);
        for _ in 0..3 {
            registry
                .ship_merged_prs(reds(Some("lint"), Some("web")))
                .await;
        }
        assert_eq!(status().seq, first.seq, "raised again: {:?}", status());
        assert!(status().seen);
        // Not said before.
        registry
            .ship_merged_prs(reds(Some("windows"), Some("web")))
            .await;
        let news = status();
        assert_eq!(news.seq, first.seq + 1);
        assert_eq!(news.summary.as_deref(), Some("CI red on PR #1: windows"));
        // PR #1 is green: the session is still blocked, over the other.
        registry.ship_merged_prs(reds(None, Some("web"))).await;
        assert_eq!(status().summary.as_deref(), Some("CI red on PR #2: web"));
        // Red again for the same reason, after it was green.
        registry
            .ship_merged_prs(reds(Some("windows"), Some("web")))
            .await;
        assert_eq!(
            status().summary.as_deref(),
            Some("CI red on PR #1: windows")
        );
        s.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An item says why its last session left it partway once the session is gone
    /// (backlog #698), whether the user closed it or its agent quit.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_item_keeps_how_its_last_session_ended() {
        let dir = std::env::temp_dir().join(format!("valkyrie-ended-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            std::path::Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        let publisher = tokio::spawn(crate::publish_queue(registry.clone()));
        let start = |hooks: &[&str]| {
            let spec = SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                cwd: Some(dir.clone()),
                size: Size { cols: 40, rows: 10 },
                ..Default::default()
            };
            let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
                panic!("no session");
            };
            let s = registry.get(info.id).unwrap();
            s.as_agent("claude");
            for (at, name) in (1..).zip(hooks) {
                let hook = serde_json::json!({"hook_event_name": name, "prompt": "go"});
                s.hook("claude", at, hook);
            }
            s
        };
        let id = {
            let b = registry.backlog.locked();
            let new = NewItem {
                title: "x".into(),
                ..Default::default()
            };
            b.add(&new, "human", 1).unwrap().id
        };
        let on = |s: &Arc<crate::session::Session>| {
            let b = registry.backlog.locked();
            b.launched(id, s.id, registry.boot, &[], None, 1).unwrap();
        };
        let why = || registry.backlog.locked().get(id).unwrap().stopped;

        let cut = start(&["UserPromptSubmit"]);
        on(&cut);
        registry.kill_session(cut.id).unwrap();
        assert_eq!(why().as_deref(), Some("closed mid-turn"));
        let sent = registry.items.borrow().clone();
        assert_eq!(sent[0].stopped, why(), "clients hear of it");

        // One that finished leaves nothing to say.
        let done = start(&["UserPromptSubmit", "Stop"]);
        on(&done);
        assert_eq!(why(), None, "a new session is on it");
        registry.kill_session(done.id).unwrap();
        assert_eq!(why(), None);

        // Its agent quits mid-turn: the hook it sends reads as idle, and the program
        // ends by itself.
        let quit = start(&["UserPromptSubmit", "SessionEnd"]);
        on(&quit);
        quit.kill();
        for _ in 0..200 {
            if why().is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(why().as_deref(), Some("closed mid-turn"));
        publisher.abort();
        // Best effort: on Windows a just-killed child can still hold the dir.
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pr_summary_names_the_pr_its_conflict_and_a_few_checks() {
        let check = |name: &str| Check {
            name: name.into(),
            url: String::new(),
            run: None,
            cancelled: false,
        };
        let url = "https://github.com/o/r/pull/101";
        let one = [check("windows")];
        let summary = |url, failed, conflicts| pr_summary(url, failed, conflicts).unwrap();
        assert_eq!(summary(url, &one, None), "CI red on PR #101: windows");
        let five: Vec<Check> = ["a", "b", "c", "d", "e"].map(check).to_vec();
        assert_eq!(
            summary("https://example.com/x", &five, None),
            "CI red on its pull request: a, b, c, 2 more"
        );
        // Conflicting with its base (backlog #69), alone or with red CI.
        assert_eq!(
            summary(url, &[], Some("main")),
            "PR #101 conflicts with main"
        );
        assert_eq!(
            summary(url, &one, Some("main")),
            "PR #101 conflicts with main; CI red: windows"
        );
        // Green, or still running, and merging cleanly: nothing to say.
        assert_eq!(pr_summary(url, &[], None), None);
    }

    /// The user accepts an agent's proposal while the daemon works out that the
    /// agent rewording or dropping it filed it (backlog #61): the change is judged
    /// against the item as it is when written, not as it was a moment before.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_change_is_judged_on_the_item_as_written() {
        use crate::context::{AS_CALLER, Caller};
        let dir = std::env::temp_dir().join(format!("valkyrie-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            std::path::Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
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
        let session = registry.get(info.id).unwrap();
        let new = |title: &str| NewItem {
            title: title.into(),
            body: String::new(),
            kind: Default::default(),
            cwd: None,
            attachments: Vec::new(),
            ..Default::default()
        };
        let filed = |title: &str| {
            registry
                .backlog
                .locked()
                .add_filed(&new(title), "claude", Some((registry.boot, info.id)), 1)
                .unwrap()
                .id
        };
        let (reworded, dropped) = (filed("reworded"), filed("dropped"));
        let open = ItemChange::Status {
            status: ItemStatus::Open,
        };
        let ship = ItemChange::Status {
            status: ItemStatus::Shipped,
        };
        // The agent that filed both; as it's worked out, the user accepts #1 and
        // ships #2.
        let (r2, s2) = (Arc::clone(&registry), Arc::clone(&session));
        AS_CALLER.with(|c| {
            *c.borrow_mut() = Some(Box::new(move || {
                let b = r2.backlog.locked();
                for (id, change) in [(reworded, &open), (dropped, &ship)] {
                    if b.get(id).unwrap().status == ItemStatus::Proposed {
                        b.change(id, change, 2).unwrap();
                    }
                }
                Caller {
                    agent: Some("claude".into()),
                    session: Some(Arc::clone(&s2)),
                    bridge: false,
                    desktop: false,
                }
            }))
        });
        let edit = ItemChange::Edit {
            parent: None,
            priority: None,
            blocked_by: None,
            title: Some("Hijacked".into()),
            body: None,
            kind: None,
            cwd: None,
        };
        let refused = registry.change_item(reworded, edit, None).await;
        assert!(refused.is_err(), "reworded an accepted item: {refused:?}");
        let drop = ItemChange::Status {
            status: ItemStatus::Dropped,
        };
        let refused = registry.change_item(dropped, drop, None).await;
        assert!(refused.is_err(), "dropped a shipped item: {refused:?}");
        AS_CALLER.with(|c| *c.borrow_mut() = None);
        let get = |id| registry.backlog.locked().get(id).unwrap();
        assert_eq!(get(reworded).title, "reworded");
        assert_eq!(get(reworded).status, ItemStatus::Open);
        assert_eq!(get(dropped).status, ItemStatus::Shipped);
        session.kill();
        // Best effort: on Windows a just-killed child can still hold the dir.
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_session_that_filed_an_item_hears_once_when_the_user_accepts_it() {
        use crate::context::{AS_CALLER, Caller};
        let dir = std::env::temp_dir().join(format!("valkyrie-accepted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            std::path::Path::new("/bin/true"),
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
        let (filer, gone) = (spawn(), spawn());
        let file = |title: &str, by: Option<SessionId>| {
            let new = NewItem {
                title: title.into(),
                ..Default::default()
            };
            let filed_by = by.map(|s| (registry.boot, s));
            let who = if by.is_some() { "claude" } else { "human" };
            registry
                .backlog
                .locked()
                .add_filed(&new, who, filed_by, 1)
                .unwrap()
                .id
        };
        let mine = file("Mine", Some(filer.info().id));
        let taken = file("Taken", Some(filer.info().id));
        let users = file("The user's", None);
        let orphan = file("Orphan", Some(gone.info().id));
        gone.kill();
        while !gone.exited() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        // The user, at the board.
        AS_CALLER.with(|c| {
            *c.borrow_mut() = Some(Box::new(|| Caller {
                agent: None,
                session: None,
                bridge: false,
                desktop: false,
            }))
        });
        let accept = || ItemChange::Status {
            status: ItemStatus::Open,
        };
        for id in [mine, taken, users, orphan] {
            registry.change_item(id, accept(), None).await.unwrap();
        }
        // An edit to an accepted item isn't an accept: no second notice.
        registry
            .change_item(
                mine,
                ItemChange::Edit {
                    parent: None,
                    priority: None,
                    blocked_by: None,
                    title: Some("Mine".into()),
                    body: None,
                    kind: None,
                    cwd: None,
                },
                None,
            )
            .await
            .unwrap();
        assert!(
            gone.take_accepted().is_empty(),
            "told a session that's gone"
        );
        // Taken by the filer before its next prompt: nothing to tell about that one.
        registry
            .backlog
            .locked()
            .taken(
                taken,
                filer.info().id,
                registry.boot,
                &[],
                None,
                None,
                None,
                2,
            )
            .unwrap();
        let said = registry.accepted_for(&filer);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].contains(&format!("accepted #{mine} “Mine” you filed")),
            "{}",
            said[0]
        );
        assert!(
            said[0].contains(&format!("valk todo take {mine}")),
            "{}",
            said[0]
        );
        assert!(registry.accepted_for(&filer).is_empty(), "said twice");
        filer.kill();
        // Best effort: on Windows a just-killed child can still hold the dir.
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_session_is_on_the_item_it_took_last_not_the_one_it_last_noted() {
        let dir = std::env::temp_dir().join(format!("valkyrie-item-of-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            std::path::Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        let session = 5;
        let (first, second) = {
            let backlog = registry.backlog.locked();
            let add = |title: &str| {
                let new = NewItem {
                    title: title.into(),
                    ..Default::default()
                };
                backlog.add(&new, "human", 1).unwrap().id
            };
            let (first, second) = (add("First"), add("Second"));
            let boot = registry.boot;
            backlog
                .taken(first, session, boot, &[], Some("fix/a"), None, None, 10)
                .unwrap();
            backlog
                .taken(second, session, boot, &[], Some("fix/b"), None, None, 20)
                .unwrap();
            (first, second)
        };
        assert_eq!(registry.item_of(session).map(|i| i.id), Some(second));
        // A handoff left on the first, still open, after moving on (backlog #74).
        registry
            .backlog
            .locked()
            .note(first, "claude", "done here", backlog::NoteOrigin::Take, 30)
            .unwrap();
        assert_eq!(registry.item_of(session).map(|i| i.id), Some(second));
        // Taking the first again, say to record its PR, is moving back to it.
        registry
            .backlog
            .locked()
            .taken(
                first,
                session,
                registry.boot,
                &[],
                None,
                Some("https://github.com/o/r/pull/1"),
                None,
                40,
            )
            .unwrap();
        assert_eq!(registry.item_of(session).map(|i| i.id), Some(first));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Backlog #238: shipping takes an item's worktree only when nothing is still
    /// using it. A session started there (though its program has gone elsewhere),
    /// or in it under another spelling of its path, keeps it; so does a checkout
    /// switched to another item's branch, or holding commits not in the default
    /// branch. One git can't take whole is left whole, not half-deleted.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_shipped_worktree_stays_while_anything_still_uses_it() {
        use std::os::unix::fs::PermissionsExt;
        use std::path::Path;
        let dir = std::env::temp_dir().join(format!("valkyrie-inuse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let real = dir.join("real");
        std::fs::create_dir_all(real.join("app")).unwrap();
        let real = valkyrie_proto::canonical(&real).unwrap();
        // How the checkout was spelled when it was made: not as the OS reports a
        // session's folder (Windows' short names and case, a symlink here).
        let link = dir.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let git = |at: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(at)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
        };
        let main = real.join("app");
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["commit", "-q", "--allow-empty", "-m", "init"]);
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
        let spawn = |command: &str, cwd: &Path| {
            let spec = SpawnSpec {
                command: vec!["sh".into(), "-c".into(), command.into()],
                cwd: Some(cwd.to_path_buf()),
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
            info.id
        };
        // A worktree for item `n` on `branch`, recorded through the link.
        let launched = |n: u32, branch: &str| {
            let name = format!("app-{n}");
            git(
                &main,
                &["worktree", "add", "-q", "-b", branch, &format!("../{name}")],
            );
            let new = NewItem {
                title: format!("item {n}"),
                cwd: Some(main.clone()),
                ..Default::default()
            };
            let b = registry.backlog.locked();
            let id = b.add(&new, "human", 1).unwrap().id;
            let open = ItemChange::Status {
                status: ItemStatus::Open,
            };
            b.change(id, &open, 1).unwrap();
            let checkout = Some((branch.to_owned(), link.join(&name)));
            let item = b.launched(id, 99, registry.boot, &[], checkout, 1).unwrap();
            (item, real.join(name))
        };
        let ship = |item: Item| {
            let registry = &registry;
            async move {
                let (item, note) = registry.ship_one(&item).await.unwrap().unwrap();
                assert_eq!(item.status, ItemStatus::Shipped);
                (item, note.unwrap_or_default())
            }
        };

        // 1. A session runs in it, as the OS spells its folder.
        let (inside, at) = launched(1, "fix/1-a");
        let s = spawn("exec sleep 30", &at);
        // 2. A session was launched in it, and its program runs elsewhere now.
        let (moved, moved_at) = launched(2, "fix/2-b");
        let m = spawn("cd / && exec sleep 30", &moved_at);
        // Let the ticks read where each runs now.
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        for (item, at) in [(inside, &at), (moved, &moved_at)] {
            let (card, note) = ship(item).await;
            assert!(at.join(".git").exists(), "{note}");
            assert!(note.contains("a session is still running in it"), "{note}");
            assert!(card.checkout.is_some(), "the card keeps its checkout");
        }
        registry.kill_session(s).unwrap();
        registry.kill_session(m).unwrap();

        // 3. Switched to another item's branch, clean, nothing running.
        let (switched, switched_at) = launched(3, "fix/3-c");
        git(&switched_at, &["switch", "-q", "-c", "fix/4-next"]);
        let (_, note) = ship(switched).await;
        assert!(switched_at.join(".git").exists(), "{note}");
        assert!(note.contains("on fix/4-next, not fix/3-c"), "{note}");

        // 4. Commits not in the default branch.
        let (ahead, ahead_at) = launched(5, "fix/5-e");
        git(&ahead_at, &["commit", "-q", "--allow-empty", "-m", "wip"]);
        let (_, note) = ship(ahead).await;
        assert!(ahead_at.join(".git").exists(), "{note}");
        assert!(note.contains("not merged"), "{note}");

        // 5. Something holds its folder (Windows: a shell in it), so git can't
        // take it whole: it stays whole, not emptied.
        let (held, held_at) = launched(6, "fix/6-f");
        std::fs::write(held_at.join("README"), "hi\n").unwrap();
        git(&held_at, &["add", "README"]);
        git(&held_at, &["commit", "-q", "-m", "readme"]);
        git(&main, &["merge", "-q", "--ff-only", "fix/6-f"]);
        let perms = |mode| std::fs::set_permissions(&real, std::fs::Permissions::from_mode(mode));
        perms(0o555).unwrap();
        let (_, note) = ship(held).await;
        perms(0o755).unwrap();
        assert!(held_at.join(".git").exists(), "{note}");
        assert!(held_at.join("README").exists(), "{note}");
        assert!(note.starts_with("kept "), "{note}");

        // 6. Done with and nothing on it: it goes, with its merged branch.
        let (done, done_at) = launched(7, "fix/7-g");
        let (card, note) = ship(done).await;
        assert!(!done_at.exists(), "{note}");
        assert_eq!(card.checkout, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Backlog #241: a session that took an item's worktree on to the next item
    /// leaves it on another branch. `ship --merged` judges the item by its own
    /// branch all the same, ships it once that's merged, and keeps the worktree
    /// for the work now in it (#238).
    #[tokio::test]
    async fn ship_merged_judges_an_item_by_its_branch_in_a_reused_worktree() {
        use std::path::Path;
        let dir = std::env::temp_dir().join(format!("valkyrie-reused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app")).unwrap();
        let dir = valkyrie_proto::canonical(&dir).unwrap();
        let main = dir.join("app");
        let git = |at: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(at)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
        };
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["commit", "-q", "--allow-empty", "-m", "init"]);
        git(
            &main,
            &["worktree", "add", "-q", "-b", "fix/1-a", "../app-1"],
        );
        let at = dir.join("app-1");
        std::fs::write(at.join("a.txt"), "a").unwrap();
        git(&at, &["add", "a.txt"]);
        git(&at, &["commit", "-q", "-m", "a"]);
        git(&main, &["merge", "-q", "--ff-only", "fix/1-a"]);
        // The session moved on to the next item in the same folder.
        git(&at, &["switch", "-q", "-c", "fix/2-next"]);
        git(&at, &["commit", "-q", "--allow-empty", "-m", "next"]);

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
        let id = {
            let b = registry.backlog.locked();
            let new = NewItem {
                title: "a".into(),
                cwd: Some(main.clone()),
                ..Default::default()
            };
            let id = b.add(&new, "human", 1).unwrap().id;
            let open = ItemChange::Status {
                status: ItemStatus::Open,
            };
            b.change(id, &open, 1).unwrap();
            let checkout = Some(("fix/1-a".to_owned(), at.clone()));
            b.launched(id, 99, registry.boot, &[], checkout, 1).unwrap();
            id
        };
        // What would ship (anyone may ask; shipping is the user's, and this
        // test runs under an agent), then shipped as `ship --merged` does.
        let Reply::Shipped { shipped, kept } =
            registry.ship_merged(true, None, None).await.unwrap()
        else {
            panic!("not a ship reply");
        };
        assert!(kept.is_empty(), "{kept:?}");
        assert_eq!(shipped.len(), 1, "{shipped:?}");
        let item = registry.backlog.locked().get(id).unwrap();
        let (_, note) = registry.ship_judged(&item).await.unwrap().unwrap();
        let note = note.unwrap_or_default();
        assert!(note.contains("it's on fix/2-next, not fix/1-a"), "{note}");
        assert!(at.join(".git").exists(), "the worktree stays: {note}");
        let card = registry.backlog.locked().get(id).unwrap();
        assert_eq!(card.status, ItemStatus::Shipped);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
