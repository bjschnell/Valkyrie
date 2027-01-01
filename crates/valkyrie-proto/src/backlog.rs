//! The backlog (DESIGN §8.12): bugs, features, chores, spikes and tech debt written down for later,
//! each of which can start an agent session on itself.

use crate::{
    Intent, IntentAnswer, IntentEdit, Meant, MeantAnswer, PlaceAt, Placed, Refining, SeenPiece,
    SessionId,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// What sort of work an item is; it picks the brief its agent starts with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Bug,
    #[default]
    Feature,
    Chore,
    /// Exploration: the agent investigates and writes up what it found, no
    /// production code.
    Spike,
    /// Tech debt: behaviour-preserving cleanup, no features or fixes mixed in.
    Debt,
}

impl ItemKind {
    pub const ALL: [ItemKind; 5] = [
        Self::Bug,
        Self::Feature,
        Self::Chore,
        Self::Spike,
        Self::Debt,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bug => "bug",
            Self::Feature => "feature",
            Self::Chore => "chore",
            Self::Spike => "spike",
            Self::Debt => "debt",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// How soon an item should be done: `P0` first. Within a lane, items are worked
/// in this order (`order`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Default,
)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    P0,
    P1,
    #[default]
    P2,
    P3,
}

impl Priority {
    pub const ALL: [Priority; 4] = [Self::P0, Self::P1, Self::P2, Self::P3];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::P0 => "p0",
            Self::P1 => "p1",
            Self::P2 => "p2",
            Self::P3 => "p3",
        }
    }

    /// `p1` or `P1`; a bare `1` too.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        let s = s.strip_prefix('p').unwrap_or(&s);
        Self::ALL.into_iter().find(|p| &p.as_str()[1..] == s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ItemStatus {
    /// Not done yet, whether or not an agent has started on it.
    #[default]
    Open,
    Shipped,
    /// Not going to happen; kept so the list remembers it.
    Dropped,
    /// Written down by an agent, waiting for the user to accept it before it can
    /// be started.
    Proposed,
}

impl ItemStatus {
    pub const ALL: [ItemStatus; 4] = [Self::Open, Self::Shipped, Self::Dropped, Self::Proposed];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Shipped => "shipped",
            Self::Dropped => "dropped",
            Self::Proposed => "proposed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Item {
    /// Numbered from 1 across every project, so `valk todo launch 12` needs no folder.
    /// The key everything stores and sends; what people read and type is `number`.
    pub id: u32,
    /// The number within its repository, from 1: the `#N` a person sees. Items with
    /// no repository share one count. 0 only on an item written before there were
    /// numbers; the backlog fills those in when it loads them.
    #[serde(default)]
    pub number: u32,
    pub title: String,
    #[serde(default)]
    pub body: String,
    /// What it's for (backlog #731), the user's or accepted by them: it goes into
    /// briefs beside the body, which it never rewrites.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<Intent>,
    /// One an agent wrote that the user hasn't accepted: in no brief, and withheld
    /// from every agent but its author (ADR-0007).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent_draft: Option<Intent>,
    /// The user's answer to a change of its intent, until its agent hears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent_answer: Option<IntentAnswer>,
    /// The agent refining it (backlog #732), while its session lives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refining: Option<Refining>,
    /// Its last open piece shipped or was dropped while it was held (`held`): it ships
    /// once that ends with no new intent.
    #[serde(default, skip_serializing_if = "is_false")]
    pub ship_due: bool,
    /// Whether it's what the user meant (backlog #747): on one that shipped with an
    /// accepted intent and isn't a piece.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meant: Option<Meant>,
    /// The commit its pull request merged as, into another branch than the default
    /// one, until that commit is in the default branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lands: Option<String>,
    /// The item the user said wasn't what they meant, which filed this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_meant: Option<u32>,
    #[serde(default)]
    pub kind: ItemKind,
    #[serde(default)]
    pub status: ItemStatus,
    #[serde(default)]
    pub priority: Priority,
    /// Where the user put it by hand (backlog #579), which it sorts by instead of
    /// its priority; the priority stays as it is, and changing it clears this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Placed>,
    /// Items to finish first. Advisory: one still open sorts this below the ready
    /// ones and is named in its brief, but nothing refuses a take or launch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<u32>,
    /// The item it's a piece of (backlog #235): one level deep, in the same
    /// repository. A child is a whole item of its own (branch, pull request,
    /// ship); the parent groups them, and ships itself once every child is shipped
    /// or dropped and its own pull request, if it has one, has merged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u32>,
    /// Its pull request merged while some of its children were still open: it
    /// waits for them instead of shipping.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pr_merged: bool,
    /// The repository it's for; `None` until one is picked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<PathBuf>,
    /// Screenshots and files, copied into the backlog's own folder.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<PathBuf>,
    /// `human`, or the agent that wrote it down.
    #[serde(default)]
    pub by: String,
    /// Sessions started on it, oldest first. Ids are only meaningful to the daemon
    /// that started them: a restarted one reuses them, so clients match on `boot`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<SessionId>,
    /// The daemon `boot` that `sessions` belong to.
    #[serde(default)]
    pub boot: u64,
    /// Those of `sessions` that took it (`valk todo take`) rather than being
    /// launched on it: open to any agent, so their notes stay out of the brief.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub taken: Vec<SessionId>,
    /// When each of `sessions` last took or was launched on it, in seconds: the
    /// item a session is on is the one it joined last, which a note on an older
    /// one doesn't change (`updated` does). Pairs, not a map: a map's number keys
    /// are strings in JSON, which a tagged message can't read back as numbers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joined: Vec<(SessionId, u64)>,
    /// The branch and checkout its first launch made, reused by later ones; or
    /// the branch a take recorded (`branch_taken`), with no checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// `branch` was set by `valk todo take`, not a launch: the user may replace it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub branch_taken: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout: Option<PathBuf>,
    /// The pull request, an `https://` URL, as `valk todo take --pr` recorded it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<String>,
    /// The daemon last read `pr` as closed without merging: it waits for the user
    /// to drop or relaunch the item. Cleared when the PR reads open again, or a
    /// take records another.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pr_closed: bool,
    /// Why the last session on it ended partway ("interrupted", "uncommitted
    /// changes"), kept once the session is gone (backlog #698). Cleared when a
    /// session starts on it, or its last one ends with nothing left undone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
    /// The daemon `boot` and session of the agent that wrote it down (`valk todo
    /// add`, with or without `--take`). That session may take it while it's still
    /// proposed: its own find, which the user said to go ahead with in that
    /// session, or its own work tracked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filed_by: Option<(u64, SessionId)>,
    /// Shipped or dropped while still proposed: the user never accepted it, so
    /// reopening it makes it proposed again rather than open.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unaccepted: bool,
    /// Accepted through the plan doc with this id (backlog #364): a piece the
    /// plan's session filed under the plan's item after the user approved it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_plan: Option<u32>,
    /// The user keeps this piece for themselves (backlog #572): no agent but the
    /// one on it launches it, types into it or drops it, and Valkyrie starts and
    /// reviews nothing on it. Set by the user only (`ItemChange::Mine`), on a piece
    /// of a feature; read it through `kept`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub mine: bool,
    /// On a feature: whether a second agent reviews its pieces' pull requests
    /// (backlog #635), over the `piece_reviews` setting, which holds without one.
    /// Set by the user only (`ItemChange::Reviews`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviews: Option<bool>,
    /// Handoffs left on it, oldest first: what an agent did and what's left, or
    /// the user's own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<ItemNote>,
    /// The steps recorded on it (backlog #733), without their proof. `None` from a
    /// daemon that keeps none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<crate::ItemSteps>,
    /// The agent and model its last launch ran: the next launch of that agent
    /// keeps the model unless it's given another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<ItemLaunch>,
    /// Seconds since the epoch.
    pub created: u64,
    pub updated: u64,
}

impl Item {
    /// When `session` last took or was launched on it (`joined`).
    pub fn joined_at(&self, session: SessionId) -> Option<u64> {
        self.joined
            .iter()
            .find_map(|&(s, at)| (s == session).then_some(at))
    }

    /// Records `session` taking or being launched on it `now`.
    pub fn join(&mut self, session: SessionId, now: u64) {
        self.joined.retain(|&(s, _)| s != session);
        self.joined.push((session, now));
    }

    /// Written down and taken by an agent for its own work, and not accepted yet:
    /// it follows its session like an open item, and shipping it accepts it.
    /// Filed but not taken, it waits in Proposed like any other proposal.
    pub fn agent_filed(&self) -> bool {
        self.status == ItemStatus::Proposed && self.filed_by.is_some() && !self.taken.is_empty()
    }

    /// Its children in `items`, the oldest first.
    pub fn children<'a>(&self, items: &'a [Item]) -> Vec<&'a Item> {
        items.iter().filter(|i| i.parent == Some(self.id)).collect()
    }

    /// How many of its children are shipped or dropped, of how many it has: the
    /// `2/5` a parent shows.
    pub fn progress(&self, items: &[Item]) -> (usize, usize) {
        let children = self.children(items);
        let done = children.iter().filter(|c| c.closed()).count();
        (done, children.len())
    }

    /// Shipped or dropped.
    pub fn closed(&self) -> bool {
        matches!(self.status, ItemStatus::Shipped | ItemStatus::Dropped)
    }

    /// An unfinished piece the user keeps for themselves (`mine`).
    pub fn kept(&self) -> bool {
        self.mine && self.parent.is_some() && !self.closed()
    }

    /// Those of `blocked_by` not shipped or dropped yet, as found in `items`; one
    /// deleted is gone, so it waits on nothing.
    pub fn waiting_on(&self, items: &[Item]) -> Vec<u32> {
        self.blocked_by
            .iter()
            .copied()
            .filter(|id| {
                items.iter().any(|i| {
                    i.id == *id && matches!(i.status, ItemStatus::Open | ItemStatus::Proposed)
                })
            })
            .collect()
    }
}

/// The order to work items in, the first first: those waiting on nothing, then by
/// priority, then the oldest, one the user placed where they put it. Every client sorts a lane by it, so the top of the
/// backlog is the same wherever you look.
pub fn order(items: &[Item]) -> impl Fn(&Item, &Item) -> std::cmp::Ordering + '_ {
    move |a, b| {
        let waits = |i: &Item| !i.waiting_on(items).is_empty();
        waits(a)
            .cmp(&waits(b))
            .then_with(|| a.sorts_at().cmp(&b.sorts_at()))
    }
}

/// Why an item is in a session's work (backlog #346).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkRole {
    /// A piece of the session's item, or one it comes after: the work isn't done
    /// until these are.
    Required,
    /// Written down by the session while it worked.
    Related,
}

impl WorkRole {
    pub fn as_str(self) -> &'static str {
        match self {
            WorkRole::Required => "required",
            WorkRole::Related => "related",
        }
    }
}

/// What's left of a session's work (backlog #346): the item it's on, the parent
/// that item is a piece of, and the items that hang off it, what's left first.
#[derive(Debug, Default, PartialEq)]
pub struct SessionWork<'a> {
    pub item: Option<&'a Item>,
    pub parent: Option<&'a Item>,
    pub rows: Vec<(WorkRole, &'a Item)>,
}

impl SessionWork<'_> {
    /// No item and nothing filed: there's no work to show.
    pub fn is_empty(&self) -> bool {
        self.item.is_none() && self.rows.is_empty()
    }

    /// Rows not shipped or dropped yet: the required ones of a session on an
    /// item (what it filed along the way doesn't hold its chain open, #362), or
    /// everything an ad-hoc session filed.
    pub fn left(&self) -> usize {
        self.left_items().len()
    }

    /// Those rows, in order.
    pub fn left_items(&self) -> Vec<&Item> {
        self.rows
            .iter()
            .filter(|(role, i)| !i.closed() && (self.item.is_none() || *role == WorkRole::Required))
            .map(|(_, i)| *i)
            .collect()
    }

    /// The line under the list: `2 left`, `only #346 left`, or `all clear`.
    pub fn tally(&self) -> String {
        match (self.left(), self.item) {
            (0, Some(item)) if !item.closed() => format!("only #{} left", item.number),
            (0, _) => "all clear".into(),
            (n, _) => format!("{n} left"),
        }
    }
}

/// What shipping `item` from its session leaves behind, for the confirm (backlog
/// #792): a pull request not seen merged (`work`, the session's checked read, may
/// know of a merge before the item does), pieces still open, an agent mid-turn.
/// Mirrored by `shipWarnings` in web/src/lib/backlog.ts.
pub fn ship_warnings(
    item: &Item,
    items: &[Item],
    state: crate::AgentState,
    work: Option<&crate::Work>,
) -> Vec<String> {
    let mut out = Vec::new();
    let merged = item.pr_merged || work.is_some_and(|w| w.stage == Some(crate::Stage::Merged));
    if let Some(url) = item.pr.as_deref().filter(|_| !merged) {
        out.push(format!("{} not seen merged", crate::flow::pr_name(url)));
    }
    let (done, all) = item.progress(items);
    match all - done {
        0 => {}
        1 => out.push("1 piece open".into()),
        n => out.push(format!("{n} pieces open")),
    }
    if state == crate::AgentState::Working {
        out.push("agent still working".into());
    }
    out
}

/// Whether closing `session` may take a worktree away: an item of its shipped and
/// still has one (backlog #792). Closed through `CloseOut`, it goes if it's clean
/// and merged.
pub fn shipped_checkout(items: &[Item], boot: u64, session: SessionId) -> bool {
    items.iter().any(|i| {
        i.status == ItemStatus::Shipped
            && i.checkout.is_some()
            && i.boot == boot
            && i.sessions.contains(&session)
    })
}

/// The work of `session` on the daemon `boot`: the item it joined last, then its
/// pieces, what it comes after and the other pieces of its parent (required: its
/// chain, #362), then what the session filed (related). Shipped and dropped rows stay, after the rest, so a finished
/// chain reads as finished rather than empty.
pub fn session_work(items: &[Item], boot: u64, session: SessionId) -> SessionWork<'_> {
    let item = items
        .iter()
        .filter(|i| i.boot == boot && i.sessions.contains(&session))
        .max_by_key(|i| (i.joined_at(session).unwrap_or(0), i.updated));
    let parent = item
        .and_then(|i| i.parent)
        .and_then(|p| items.iter().find(|i| i.id == p));
    let mut found: Vec<(WorkRole, &Item)> = Vec::new();
    if let Some(item) = item {
        found.extend(
            item.children(items)
                .into_iter()
                .map(|c| (WorkRole::Required, c)),
        );
        found.extend(
            item.blocked_by
                .iter()
                .filter_map(|id| items.iter().find(|i| i.id == *id))
                .map(|b| (WorkRole::Required, b)),
        );
        if let Some(parent) = parent {
            found.extend(
                parent
                    .children(items)
                    .into_iter()
                    .map(|c| (WorkRole::Required, c)),
            );
        }
    }
    found.extend(
        items
            .iter()
            .filter(|i| i.filed_by == Some((boot, session)))
            .map(|f| (WorkRole::Related, f)),
    );
    // Each once, by its first reason; never the item itself or its parent.
    let mut rows: Vec<(WorkRole, &Item)> = Vec::new();
    for (role, it) in found {
        let shown = [item, parent].iter().flatten().any(|i| i.id == it.id)
            || rows.iter().any(|(_, r)| r.id == it.id);
        if !shown {
            rows.push((role, it));
        }
    }
    // Stable: what's left first, then what's done; required before related in each.
    rows.sort_by_key(|(role, i)| (i.closed(), *role == WorkRole::Related));
    SessionWork { item, parent, rows }
}

/// What to start first for `item` to have its turn (backlog #578): what it still
/// waits on, followed back through what those wait on (and a feature among them
/// into its unfinished pieces) to the ones that wait on nothing, in the order to
/// work them. Empty when `item` waits on nothing, or only on a loop.
pub fn start_first<'a>(item: &Item, items: &'a [Item]) -> Vec<&'a Item> {
    let mut seen = std::collections::HashSet::from([item.id]);
    let mut stack = item.waiting_on(items);
    let mut out = Vec::new();
    while let Some(id) = stack.pop() {
        let Some(at) = items
            .iter()
            .find(|i| i.id == id)
            .filter(|_| seen.insert(id))
        else {
            continue;
        };
        let mut before = at.waiting_on(items);
        before.extend(
            at.children(items)
                .iter()
                .filter(|c| !c.closed())
                .map(|c| c.id),
        );
        if before.is_empty() {
            out.push(at);
        }
        stack.extend(before);
    }
    out.sort_by(|a, b| order(items)(a, b));
    out
}

/// The unfinished items that wait on `item`, directly or through one another
/// (backlog #578): the rest of the chain it starts, the nearest first.
pub fn chain_after<'a>(item: &Item, items: &'a [Item]) -> Vec<&'a Item> {
    let mut seen = std::collections::HashSet::from([item.id]);
    let mut out: Vec<&Item> = Vec::new();
    let mut from = vec![item.id];
    while !from.is_empty() {
        let mut next: Vec<&Item> = items
            .iter()
            .filter(|i| !i.closed() && i.blocked_by.iter().any(|b| from.contains(b)))
            .filter(|i| seen.insert(i.id))
            .collect();
        next.sort_by_key(|i| i.id);
        from = next.iter().map(|i| i.id).collect();
        out.extend(next);
    }
    out
}

/// How many unfinished items wait on any of `on`, directly or through one another
/// (backlog #758): what's held up while those wait on the user. A closed item holds
/// nothing up, and a feature waiting for its pieces isn't counted.
pub fn held_up(on: &[&Item], items: &[Item]) -> u32 {
    let behind: std::collections::HashSet<u32> = on
        .iter()
        .filter(|i| !i.closed())
        .flat_map(|i| chain_after(i, items))
        .map(|i| i.id)
        .filter(|id| !on.iter().any(|i| i.id == *id))
        .collect();
    behind.len() as u32
}

/// `holding up 2 pieces`; `None` when nothing waits.
pub fn holding_up(holds: u32) -> Option<String> {
    match holds {
        0 => None,
        1 => Some("holding up 1 piece".into()),
        n => Some(format!("holding up {n} pieces")),
    }
}

/// Where a session or a move goes among those in Needs you (backlog #758), the first
/// first: what holds other work up, then sessions, then moves, each by who has waited
/// longest. `web/src/lib/attention.ts` mirrors it.
pub fn needs_order(holds: u32, session: bool, since_ms: u64) -> (u8, u64) {
    let group = match (holds, session) {
        (1.., _) => 0,
        (0, true) => 1,
        (0, false) => 2,
    };
    (group, since_ms)
}

/// The item `item` hangs under in a feature tree (backlog #408): the item it's a
/// piece of, else the first item it waits on, in its own repository. One place
/// only, so an item waiting on two features' pieces doesn't glue them into one;
/// its other waits stay its `after` tags.
pub fn tree_parent<'a>(item: &Item, items: &'a [Item]) -> Option<&'a Item> {
    let find = |id: u32| {
        items
            .iter()
            .find(|i| i.id == id && i.id != item.id && i.project == item.project)
    };
    match item.parent {
        Some(p) => find(p),
        None => item.blocked_by.iter().find_map(|&b| find(b)),
    }
}

/// A feature of several items (backlog #408): a root and every item that hangs
/// under it (`tree_parent`), as a tree.
#[derive(Debug, PartialEq)]
pub struct Feature<'a> {
    pub root: &'a Item,
    /// Every item in it, the root first, in tree order: each straight after the
    /// item it hangs under, the oldest sibling first. With its depth, the root 0.
    pub nodes: Vec<(usize, &'a Item)>,
}

/// A row of a feature drawn as a tree (backlog #484), under its root.
#[derive(Debug, PartialEq)]
pub struct TreeRow<'a> {
    pub item: &'a Item,
    /// How deep it's drawn: 1 right under the root, at most the `deepest` asked for.
    pub depth: usize,
    /// For each level between the root and its own, whether the line there goes on
    /// past this row to another one.
    pub rails: Vec<bool>,
    /// The last under the row it hangs from.
    pub last: bool,
}

impl<'a> Feature<'a> {
    /// The items a fold hides (backlog #484): finished, with nothing unfinished
    /// under them. The root is never one.
    pub fn folded(&self) -> Vec<&'a Item> {
        (1..self.nodes.len())
            .filter(|&i| self.folds(i))
            .map(|i| self.nodes[i].1)
            .collect()
    }

    fn folds(&self, at: usize) -> bool {
        let (depth, item) = self.nodes[at];
        item.closed()
            && self.nodes[at + 1..]
                .iter()
                .take_while(|(d, _)| *d > depth)
                .all(|(_, i)| i.closed())
    }

    /// Its rows under the root, with the folded ones when `open`. An item deeper
    /// than `deepest` is drawn at that depth.
    pub fn tree(&self, open: bool, deepest: usize) -> Vec<TreeRow<'a>> {
        let kept: Vec<(usize, &'a Item)> = (1..self.nodes.len())
            .filter(|&i| open || !self.folds(i))
            .map(|i| (self.nodes[i].0.min(deepest.max(1)), self.nodes[i].1))
            .collect();
        // Whether another row comes at `depth` before one nearer the root.
        let goes_on = |at: usize, depth: usize| {
            kept[at + 1..]
                .iter()
                .find(|(d, _)| *d <= depth)
                .is_some_and(|(d, _)| *d == depth)
        };
        kept.iter()
            .enumerate()
            .map(|(at, &(depth, item))| TreeRow {
                item,
                depth,
                rails: (1..depth).map(|d| goes_on(at, d)).collect(),
                last: !goes_on(at, depth),
            })
            .collect()
    }

    /// The items its progress counts (backlog #578). An item split into pieces isn't
    /// one of them, so its root is left out; the root of a chain made with `--after`
    /// alone is work like the rest, so it counts.
    pub fn pieces(&self) -> &[(usize, &'a Item)] {
        let split = self.nodes[1..]
            .iter()
            .any(|(_, i)| i.parent == Some(self.root.id));
        &self.nodes[usize::from(split)..]
    }

    /// How many of its pieces are shipped or dropped, of how many it has.
    pub fn progress(&self) -> (usize, usize) {
        let pieces = self.pieces();
        let done = pieces.iter().filter(|(_, i)| i.closed()).count();
        (done, pieces.len())
    }

    /// Every item in it shipped or dropped.
    pub fn finished(&self) -> bool {
        self.nodes.iter().all(|(_, i)| i.closed())
    }

    pub fn contains(&self, id: u32) -> bool {
        self.nodes.iter().any(|(_, i)| i.id == id)
    }

    /// The item to start next: open, never started, waiting on nothing
    /// unfinished, the first in the order to work them (`order`). The root, or one
    /// with unfinished pieces of its own, only when nothing else is ready: the
    /// pieces are its work (backlog #484).
    pub fn next(&self, items: &[Item]) -> Option<&'a Item> {
        let order = order(items);
        self.nodes
            .iter()
            .map(|(_, i)| *i)
            .filter(|i| {
                i.status == ItemStatus::Open
                    && i.sessions.is_empty()
                    && i.pr.is_none()
                    && i.waiting_on(items).is_empty()
            })
            .min_by(|a, b| {
                let led = |i: &Item| {
                    i.id == self.root.id || i.children(items).iter().any(|c| !c.closed())
                };
                led(a).cmp(&led(b)).then_with(|| order(a, b))
            })
    }

    /// When it last changed: its newest item's `updated`.
    pub fn updated(&self) -> u64 {
        self.nodes.iter().map(|(_, i)| i.updated).max().unwrap_or(0)
    }
}

/// Every feature in `items` (backlog #408): each tree of two items or more, the
/// unfinished first in the order to work their roots, then the finished, the
/// most recently changed first.
pub fn features(items: &[Item]) -> Vec<Feature<'_>> {
    let by_id: std::collections::HashMap<u32, &Item> = items.iter().map(|i| (i.id, i)).collect();
    // `tree_parent` for each, by a map rather than a search.
    let up: Vec<Option<u32>> = items
        .iter()
        .map(|item| {
            let find = |id: u32| {
                by_id
                    .get(&id)
                    .filter(|i| i.id != item.id && i.project == item.project)
                    .map(|i| i.id)
            };
            match item.parent {
                Some(p) => find(p),
                None => item.blocked_by.iter().find_map(|&b| find(b)),
            }
        })
        .collect();
    // Each item's children, the oldest first.
    let mut kids: std::collections::HashMap<u32, Vec<&Item>> = Default::default();
    for (i, u) in items.iter().zip(&up) {
        if let Some(u) = u {
            kids.entry(*u).or_default().push(i);
        }
    }
    for k in kids.values_mut() {
        k.sort_by_key(|i| i.id);
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    // Roots by id, then whatever a loop of waits left unreached, from its oldest.
    let mut starts: Vec<&Item> = items
        .iter()
        .zip(&up)
        .filter(|(_, u)| u.is_none())
        .map(|(i, _)| i)
        .collect();
    starts.sort_by_key(|i| i.id);
    let mut rest: Vec<&Item> = items.iter().collect();
    rest.sort_by_key(|i| i.id);
    for root in starts.into_iter().chain(rest) {
        if seen.contains(&root.id) {
            continue;
        }
        let nodes = grow(root, &kids, &mut seen);
        if nodes.len() > 1 {
            out.push(Feature { root, nodes });
        }
    }
    let order = order(items);
    out.sort_by(|a, b| {
        a.finished().cmp(&b.finished()).then_with(|| {
            if a.finished() {
                b.updated().cmp(&a.updated())
            } else {
                order(a.root, b.root)
            }
        })
    });
    out
}

/// The tree under `root`, depth first, children oldest first, each item once.
fn grow<'a>(
    root: &'a Item,
    kids: &std::collections::HashMap<u32, Vec<&'a Item>>,
    seen: &mut std::collections::HashSet<u32>,
) -> Vec<(usize, &'a Item)> {
    let mut nodes = Vec::new();
    let mut stack = vec![(0, root)];
    while let Some((depth, at)) = stack.pop() {
        if !seen.insert(at.id) {
            continue;
        }
        nodes.push((depth, at));
        // Reversed onto the stack, so the oldest comes off first.
        let under = kids.get(&at.id).map_or(&[][..], |k| &k[..]);
        stack.extend(under.iter().rev().map(|k| (depth + 1, *k)));
    }
    nodes
}

/// The feature item `id` is in, if it's in one.
pub fn feature_of(items: &[Item], id: u32) -> Option<Feature<'_>> {
    features(items).into_iter().find(|f| f.contains(id))
}

/// Of what `item` waits on, those whose pull request is still open (backlog
/// #408): with its own PR open too, theirs should merge first.
pub fn merge_after<'a>(item: &Item, items: &'a [Item]) -> Vec<&'a Item> {
    if item.pr.is_none() || item.closed() {
        return Vec::new();
    }
    item.blocked_by
        .iter()
        .filter_map(|&b| items.iter().find(|i| i.id == b))
        .filter(|b| b.pr.is_some() && !b.closed() && !b.pr_closed && !b.pr_merged)
        .collect()
}

/// What an item was last launched with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ItemLaunch {
    /// `claude` or `codex`.
    pub agent: String,
    /// Empty for the agent's own default.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ItemNote {
    /// Seconds since the epoch.
    pub at: u64,
    /// `human`, or the agent that left it.
    pub by: String,
    pub text: String,
    /// Left by an agent on an item it took rather than was launched for: shown,
    /// but never put into a launch's brief (ADR-0007).
    #[serde(default, skip_serializing_if = "is_false")]
    pub taken: bool,
    /// Left by an agent on an item it was neither launched for nor took, from
    /// work elsewhere: shown, never in a brief, and kept out of the prompts that
    /// judge the item. `taken` is set with it, so older builds keep it out of a
    /// brief too.
    #[serde(default, skip_serializing_if = "is_false")]
    pub aside: bool,
    /// For an aside, the item that agent was on, when it was on one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<u32>,
    /// `from`'s number in its repository, as people know it; 0 on a note from
    /// before numbers, which then shows the id.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub from_number: u32,
}

impl ItemNote {
    /// Whether it goes into the brief of the item's next launch: the user's, or
    /// from an earlier launch of the item. Anything else could be a way into a
    /// prompt the user starts.
    pub fn in_brief(&self) -> bool {
        !self.taken && !self.aside
    }

    /// Where an agent's note came from when that kept it out of the brief, as
    /// the CLI and TUI label it.
    pub fn origin(&self) -> Option<String> {
        match (self.aside, self.from, self.taken) {
            (true, Some(from), _) => Some(format!(
                "while on #{}",
                if self.from_number == 0 {
                    from
                } else {
                    self.from_number
                }
            )),
            (true, None, _) => Some("from outside the item".into()),
            (false, _, true) => Some("from a take".into()),
            _ => None,
        }
    }
}

pub(crate) fn is_zero(n: &u32) -> bool {
    *n == 0
}

pub(crate) fn is_false(b: &bool) -> bool {
    !b
}

/// What an item's checkout holds, read from git rather than taken from the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ItemFacts {
    pub branch: String,
    /// Commits on it that the repository's own checkout doesn't have.
    pub ahead: u32,
    /// The newest of them, `<short hash> <subject>`, at most ten.
    pub commits: Vec<String>,
    /// `git diff --shortstat` against where it started, e.g. `3 files changed, 40
    /// insertions(+), 2 deletions(-)`; empty when nothing changed.
    pub diff: String,
    /// Files changed or untracked but not committed.
    pub dirty: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct NewItem {
    /// May be empty: then the body's first line is the title.
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub kind: ItemKind,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub priority: Priority,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<u32>,
    /// The item it's a piece of; it goes in that item's repository, whatever `cwd` says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u32>,
    /// A folder inside the repository it's for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// Files to keep with it (an upload's path, or any file the daemon can read).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum ItemChange {
    /// Rewords it, or moves it to another repository. Only what's given changes,
    /// so an edit made from an older copy doesn't put back what it didn't touch.
    Edit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<ItemKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        priority: Option<Priority>,
        /// The whole list, replacing the one it has; empty clears it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocked_by: Option<Vec<u32>>,
        /// The item it's a piece of (protocol 46); `0` makes it stand alone again.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<u32>,
    },
    /// Ships, drops or reopens it. Shipping also takes away a worktree its launch
    /// made, when nothing is left in it.
    Status { status: ItemStatus },
    /// Accepts a proposed item as it was read (backlog #745): refused if `mark`
    /// (`Ask::mark`) isn't its own any more. The user only.
    Accept { mark: String },
    /// Puts a started item back in the backlog (protocol 28): the user only. The
    /// daemon stops every live session on it and the item forgets them, so it
    /// reads as not started; its branch and checkout stay for the next launch.
    /// Refused for one with a pull request, or that nothing started on.
    Return,
    /// Keeps an unfinished piece of a feature for the user, or hands it back to the
    /// feature's orchestrator (backlog #572): the user only.
    Mine { on: bool },
    /// Has a second agent review the pull requests of this feature's pieces, or not
    /// (backlog #635): the user only, since it spends quota.
    Reviews { on: bool },
    /// Puts an unfinished item somewhere else in its lane, or back where its priority
    /// has it (backlog #579): the user only.
    Place { to: PlaceAt },
    /// Writes its intent (backlog #731). The user's is accepted as it's saved, and
    /// an empty one clears it. From an agent it's always a draft, replacing any
    /// that waits. `draft` is the draft the user edited to get here, which it
    /// settles: refused if that changed since, and saved empty it discards the
    /// draft and leaves the accepted one.
    Intent {
        intent: Box<Intent>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        draft: Option<Box<Intent>>,
        /// As `AcceptIntent` has it, for the draft it settles.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pieces: Option<Vec<SeenPiece>>,
    },
    /// Changes lines of the intent that's agreed (backlog #746). An agent's waits as
    /// the draft, joining a change of its own that waits already; the user's is made
    /// as it's sent. Refused when it changes nothing.
    ChangeIntent { edits: Vec<IntentEdit> },
    /// Accepts `draft`, the one that was on screen: refused if it changed since.
    /// The user only.
    AcceptIntent {
        draft: Box<Intent>,
        /// The proposed pieces on screen with it (backlog #732), accepted with it:
        /// refused if they aren't the ones there now. `None` from a client that
        /// shows none leaves them proposed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pieces: Option<Vec<SeenPiece>>,
    },
    /// Throws `draft` away, likewise, and drops its pieces.
    DiscardIntent {
        draft: Box<Intent>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pieces: Option<Vec<SeenPiece>>,
    },
    /// Says whether a shipped item is what the user meant (backlog #747): the user
    /// only. A no files a new item with `words`, linked to this one (`Meant::item`).
    Meant {
        answer: MeantAnswer,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        words: String,
    },
}

/// A ready item the supervisor offers to start: open,
/// nobody on it, its blockers shipped or dropped (or the model judged it doesn't
/// need the one left), with room under the repository's `max_running`. One per
/// repository at most. The user starts it or leaves it (`ClientMsg::AnswerLaunch`);
/// once they've started two this way, a policy can start them without asking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct LaunchOffer {
    /// Changes whenever the repository's offer is replaced, so an answer meant for
    /// an older one is refused.
    pub id: u64,
    /// The repository's root.
    pub project: PathBuf,
    pub item: u32,
    /// The item's number in its repository, as people know it.
    #[serde(default)]
    pub number: u32,
    /// The item's title, for a push or a banner.
    pub title: String,
    /// The agent and model it starts on: the item's last launch, else claude on
    /// its own default model.
    pub agent: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// One line: why this item, now.
    pub why: String,
    /// Unfinished blockers the model judged it doesn't need first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waived: Vec<u32>,
    /// Seconds since the epoch.
    pub made: u64,
    /// No policy starts it until the quota resets; the user still can (backlog
    /// #306; optional, so no protocol bump).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<crate::QuotaHeld>,
}

/// An item `ShipMerged` shipped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ShippedItem {
    pub id: u32,
    /// Its number in its repository.
    #[serde(default)]
    pub number: u32,
    pub title: String,
    /// The branch judged, and whether a take set it rather than a launch.
    #[serde(default)]
    pub branch: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub branch_taken: bool,
    /// An agent filed it and the user hasn't accepted it: shipping it is the
    /// acceptance (`Item::agent_filed`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub filed: bool,
    /// What its branch was found merged into, e.g. `origin/main`.
    pub against: String,
    /// What else happened (its worktree taken away, or why it was kept).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// An open item with a branch that `ShipMerged` left open, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct KeptItem {
    pub id: u32,
    /// Its number in its repository; 0 for an item that's gone.
    #[serde(default)]
    pub number: u32,
    pub title: String,
    /// `not merged`, `branch fix/x not found`, `no commits of its own`, …
    pub why: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_return_is_a_bare_tag() {
        let back: ItemChange = serde_json::from_str(r#"{"do":"return"}"#).unwrap();
        assert_eq!(back, ItemChange::Return);
        assert_eq!(serde_json::to_string(&back).unwrap(), r#"{"do":"return"}"#);
    }

    #[test]
    fn an_edit_carries_only_what_it_changes() {
        let edit: ItemChange = serde_json::from_str(r#"{"do":"edit","title":"x"}"#).unwrap();
        let ItemChange::Edit {
            title,
            body,
            kind,
            cwd,
            ..
        } = &edit
        else {
            panic!("{edit:?}");
        };
        assert_eq!(
            (title.as_deref(), body, kind, cwd),
            (Some("x"), &None, &None, &None)
        );
        assert_eq!(
            serde_json::to_string(&edit).unwrap(),
            r#"{"do":"edit","title":"x"}"#
        );
        // An older client sends every field, and still gets them all changed.
        let full: ItemChange =
            serde_json::from_str(r#"{"do":"edit","title":"x","body":"y","kind":"bug","cwd":null}"#)
                .unwrap();
        assert!(matches!(
            full,
            ItemChange::Edit {
                body: Some(_),
                kind: Some(ItemKind::Bug),
                ..
            }
        ));
    }

    fn item(id: u32, priority: Priority, blocked_by: Vec<u32>, status: ItemStatus) -> Item {
        let mut i: Item = serde_json::from_str(&format!(
            r#"{{"id":{id},"title":"t","created":0,"updated":0}}"#
        ))
        .unwrap();
        (i.priority, i.blocked_by, i.status) = (priority, blocked_by, status);
        i
    }

    #[test]
    fn items_are_worked_ready_first_then_by_priority_then_oldest() {
        use ItemStatus::*;
        let items = vec![
            item(1, Priority::P2, vec![], Open),
            item(2, Priority::P0, vec![5], Open), // waits on #5, still open
            item(3, Priority::P1, vec![6], Open), // #6 shipped: ready
            item(4, Priority::P1, vec![], Open),
            item(5, Priority::P3, vec![], Open),
            item(6, Priority::P0, vec![], Shipped),
            item(7, Priority::P2, vec![99], Open), // #99 deleted: ready
        ];
        let mut sorted = items.clone();
        sorted.sort_by(order(&items));
        let ids: Vec<u32> = sorted.iter().map(|i| i.id).collect();
        assert_eq!(ids, [6, 3, 4, 1, 7, 5, 2]);
        assert_eq!(items[1].waiting_on(&items), [5]);
    }

    /// An item on the daemon `boot` 7 with `sessions`, `number` = id + 300.
    fn on(id: u32, status: ItemStatus, sessions: &[SessionId]) -> Item {
        let mut i = item(id, Priority::P2, vec![], status);
        i.number = id + 300;
        i.boot = 7;
        i.sessions = sessions.to_vec();
        i
    }

    fn work_ids(w: &SessionWork) -> Vec<(&'static str, u32)> {
        w.rows.iter().map(|(r, i)| (r.as_str(), i.id)).collect()
    }

    #[test]
    fn a_sessions_work_is_its_items_pieces_what_it_waits_on_then_what_it_filed() {
        use ItemStatus::*;
        let mut main = on(46, Open, &[5]);
        main.blocked_by = vec![10];
        let mut done_piece = on(24, Shipped, &[]);
        done_piece.parent = Some(46);
        let mut piece = on(25, Open, &[]);
        piece.parent = Some(46);
        let mut filed = on(65, Proposed, &[]);
        filed.filed_by = Some((7, 5));
        // Filed by the same session number on an older daemon: another session.
        let mut stale = on(66, Proposed, &[]);
        stale.filed_by = Some((6, 5));
        // A piece it also filed is listed once, as required.
        let mut both = on(26, Open, &[]);
        (both.parent, both.filed_by) = (Some(46), Some((7, 5)));
        let items = vec![
            main,
            done_piece,
            piece,
            on(10, Open, &[]),
            filed,
            stale,
            both,
        ];
        let w = session_work(&items, 7, 5);
        assert_eq!(w.item.map(|i| i.id), Some(46));
        assert_eq!(w.parent, None);
        assert_eq!(
            work_ids(&w),
            [
                ("required", 25),
                ("required", 26),
                ("required", 10),
                ("related", 65),
                ("required", 24)
            ]
        );
        // What it filed is listed, but doesn't hold its chain open (#362).
        assert_eq!((w.left(), w.tally().as_str()), (3, "3 left"));
    }

    #[test]
    fn the_other_pieces_of_its_parent_are_its_chain_too() {
        use ItemStatus::*;
        let mut mine = on(2, Shipped, &[5]);
        mine.parent = Some(1);
        let mut next = on(3, Open, &[]);
        next.parent = Some(1);
        let mut later = on(4, Open, &[]);
        (later.parent, later.blocked_by) = (Some(1), vec![3]);
        let items = vec![on(1, Open, &[]), mine, next, later];
        let w = session_work(&items, 7, 5);
        assert_eq!(work_ids(&w), [("required", 3), ("required", 4)]);
        let left: Vec<u32> = w.left_items().iter().map(|i| i.number).collect();
        assert_eq!((left, w.tally()), (vec![303, 304], "2 left".into()));
    }

    #[test]
    fn a_session_is_on_the_item_it_joined_last_and_sees_its_parent() {
        use ItemStatus::*;
        let mut first = on(1, Open, &[5]);
        first.joined = vec![(5, 100)];
        let mut piece = on(2, Open, &[5]);
        (piece.joined, piece.parent) = (vec![(5, 200)], Some(9));
        let items = vec![first, piece, on(9, Open, &[])];
        let w = session_work(&items, 7, 5);
        assert_eq!(w.item.map(|i| i.id), Some(2));
        assert_eq!(w.parent.map(|i| i.id), Some(9));
        // Its parent isn't a row: the head names it.
        assert!(w.rows.is_empty());
        assert_eq!(w.tally(), "only #302 left");
        // Another daemon's session 5 isn't this one.
        assert!(session_work(&items, 8, 5).is_empty());
    }

    #[test]
    fn a_finished_chain_reads_all_clear() {
        use ItemStatus::*;
        let main = on(1, Shipped, &[5]);
        let mut piece = on(2, Dropped, &[]);
        piece.parent = Some(1);
        let items = vec![main, piece];
        let w = session_work(&items, 7, 5);
        assert_eq!((w.left(), w.tally().as_str()), (0, "all clear"));
        // An ad-hoc session that only filed: no item, its finds are the work.
        let mut filed = on(3, Open, &[]);
        filed.filed_by = Some((7, 6));
        let items = vec![filed];
        let w = session_work(&items, 7, 6);
        assert_eq!(
            (w.item, work_ids(&w), w.tally()),
            (None, vec![("related", 3)], "1 left".into())
        );
    }

    #[test]
    fn old_items_read_as_p2_waiting_on_nothing() {
        let i: Item =
            serde_json::from_str(r#"{"id":1,"title":"t","created":0,"updated":0}"#).unwrap();
        assert_eq!((i.priority, i.blocked_by.len()), (Priority::P2, 0));
        assert_eq!(serde_json::to_value(Priority::P1).unwrap(), "p1");
        assert_eq!(
            ["P0", "1", " p3 ", "p4", ""].map(Priority::parse),
            [
                Some(Priority::P0),
                Some(Priority::P1),
                Some(Priority::P3),
                None,
                None
            ]
        );
    }

    /// An item crosses the wire inside tagged messages (`Reply::Item`), which
    /// can't read a JSON map's string keys back as numbers: `joined` must survive.
    #[test]
    fn joined_survives_a_tagged_reply() {
        let mut item: Item = serde_json::from_value(serde_json::json!({
            "id": 1, "title": "t", "created": 0, "updated": 0, "sessions": [2, 3],
        }))
        .unwrap();
        item.join(2, 10);
        item.join(3, 20);
        item.join(2, 30);
        let reply = crate::ServerMsg::Ok {
            req: 1,
            reply: crate::Reply::Item {
                item: Box::new(item.clone()),
                note: None,
            },
        };
        let back: crate::ServerMsg =
            serde_json::from_slice(&serde_json::to_vec(&reply).unwrap()).unwrap();
        assert_eq!(back, reply);
        assert_eq!((item.joined_at(2), item.joined_at(3)), (Some(30), Some(20)));
        assert_eq!(item.joined_at(4), None);
    }

    /// Item `id`, `number` = id + 400, in repository `repo`.
    fn piece(id: u32, repo: &str, after: Vec<u32>, status: ItemStatus) -> Item {
        let mut i = item(id, Priority::P2, after, status);
        (i.number, i.project) = (id + 400, Some(repo.into()));
        i
    }

    fn shape(f: &Feature) -> Vec<(usize, u32)> {
        f.nodes.iter().map(|(d, i)| (*d, i.id)).collect()
    }

    #[test]
    fn a_feature_is_a_tree_of_pieces_and_what_waits_on_them() {
        use ItemStatus::*;
        let mut grouped = piece(20, "a", vec![], Open);
        grouped.parent = Some(1);
        let items = vec![
            piece(1, "a", vec![], Shipped),
            piece(2, "a", vec![1], Shipped),
            piece(3, "a", vec![2], Open),
            piece(4, "a", vec![1], Open),
            // Waits on two features' items: it hangs under the first only.
            piece(5, "a", vec![3, 7], Open),
            piece(6, "a", vec![], Open),
            piece(7, "a", vec![6], Open),
            // Alone, or waiting on another repository's item: no feature.
            piece(8, "a", vec![], Open),
            piece(9, "b", vec![1], Open),
            grouped,
        ];
        let all = features(&items);
        assert_eq!(all.len(), 2);
        assert_eq!(
            shape(&all[0]),
            [(0, 1), (1, 2), (2, 3), (3, 5), (1, 4), (1, 20)]
        );
        assert_eq!(shape(&all[1]), [(0, 6), (1, 7)]);
        // #1 was split (#20 is a piece of it), so it isn't counted as one.
        assert_eq!(all[0].progress(), (1, 5));
        // A chain with no parent counts every item, its first too.
        assert_eq!(all[1].progress(), (0, 2));
        assert_eq!(feature_of(&items, 7).map(|f| f.root.id), Some(6));
        assert!(feature_of(&items, 8).is_none());
        assert!(feature_of(&items, 9).is_none());
    }

    /// Mirrored in web/src/lib/backlog.test.ts: the two must agree.
    #[test]
    fn a_waiting_item_knows_what_starts_its_chain() {
        use ItemStatus::*;
        let mut split = piece(12, "a", vec![11], Open);
        split.parent = Some(10);
        let mut free = piece(11, "a", vec![], Open);
        free.parent = Some(10);
        let items = vec![
            // A chain with no parent, its first item shipped.
            piece(1, "a", vec![], Shipped),
            piece(2, "a", vec![1], Open),
            piece(3, "a", vec![2], Open),
            piece(4, "a", vec![3], Open),
            // Waits on two chains, one in another repository.
            piece(5, "b", vec![], Open),
            piece(6, "a", vec![4, 5], Open),
            // After a feature: its first piece comes first, not the feature.
            piece(10, "a", vec![], Open),
            free,
            split,
            piece(13, "a", vec![10], Open),
            // A loop has no first.
            piece(20, "a", vec![21], Open),
            piece(21, "a", vec![20], Open),
        ];
        let at = |id: u32| items.iter().find(|i| i.id == id).unwrap();
        let ids = |found: Vec<&Item>| found.iter().map(|i| i.id).collect::<Vec<_>>();
        let first = |id| ids(start_first(at(id), &items));
        assert_eq!(first(2), [0; 0], "ready");
        assert_eq!(first(3), [2]);
        assert_eq!(first(4), [2], "not #3, which waits too");
        assert_eq!(first(6), [2, 5]);
        assert_eq!(first(13), [11]);
        assert_eq!(first(20), [0; 0]);
        let after = |id| ids(chain_after(at(id), &items));
        assert_eq!(after(2), [3, 4, 6]);
        assert_eq!(after(6), [0; 0]);
        assert_eq!(after(20), [21]);
    }

    #[test]
    fn a_feature_names_its_next_item_and_finished_ones_go_last() {
        use ItemStatus::*;
        let mut started = piece(3, "a", vec![1], Open);
        started.sessions = vec![4];
        let mut urgent = piece(5, "a", vec![1], Open);
        urgent.priority = Priority::P0;
        let items = vec![
            piece(1, "a", vec![], Shipped),
            piece(2, "a", vec![1], Open),
            started,
            piece(4, "a", vec![3], Open), // waits on #3, still open
            urgent,
            piece(10, "a", vec![], Shipped),
            piece(11, "a", vec![10], Dropped),
        ];
        let all = features(&items);
        assert_eq!(all.iter().map(|f| f.root.id).collect::<Vec<_>>(), [1, 10]);
        assert_eq!(all[0].next(&items).map(|i| i.id), Some(5));
        assert!(all[1].finished());
        assert_eq!(all[1].next(&items), None);
        // A piece before the item it's a piece of, whatever their priorities.
        let mut piece = item(21, Priority::P3, vec![], Open);
        piece.parent = Some(20);
        let mut items = vec![item(20, Priority::P0, vec![], Open), piece];
        assert_eq!(features(&items)[0].next(&items).map(|i| i.id), Some(21));
        items[1].sessions = vec![4];
        assert_eq!(features(&items)[0].next(&items).map(|i| i.id), Some(20));
    }

    /// Mirrored in web/src/lib/backlog.test.ts: the two must agree.
    #[test]
    fn a_feature_folds_its_finished_items_and_draws_the_rest_as_a_tree() {
        use ItemStatus::*;
        let p = |id: u32, after: Vec<u32>, status| item(id, Priority::P2, after, status);
        let items = vec![
            p(1, vec![], Open),
            p(2, vec![1], Shipped), // with 3 open under it: stays
            p(3, vec![2], Open),
            p(4, vec![3], Open),
            p(5, vec![1], Shipped), // folds, and what's under it
            p(6, vec![5], Dropped),
            p(7, vec![1], Open),
        ];
        let all = features(&items);
        let shape = |open, deepest| {
            all[0]
                .tree(open, deepest)
                .iter()
                .map(|r| (r.item.id, r.depth, r.rails.clone(), r.last))
                .collect::<Vec<_>>()
        };
        let ids = |items: Vec<&Item>| items.iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(ids(all[0].folded()), [5, 6]);
        assert_eq!(
            shape(false, 9),
            [
                (2, 1, vec![], false),
                (3, 2, vec![true], true),
                (4, 3, vec![true, false], true),
                (7, 1, vec![], true),
            ]
        );
        assert_eq!(
            shape(true, 9)[3..],
            [
                (5, 1, vec![], false),
                (6, 2, vec![true], true),
                (7, 1, vec![], true),
            ]
        );
        // Too deep to draw: beside what it hangs under.
        assert_eq!(
            shape(false, 2)[1..3],
            [(3, 2, vec![true], false), (4, 2, vec![true], true)]
        );
    }

    #[test]
    fn what_waits_behind_is_the_whole_chain_each_once() {
        let open = |id, after| item(id, Priority::P2, after, ItemStatus::Open);
        let mut piece = open(6, vec![]);
        piece.parent = Some(1);
        let items = [
            open(1, vec![]),
            open(2, vec![1]),
            open(3, vec![2, 1]),
            item(4, Priority::P2, vec![1], ItemStatus::Shipped),
            open(5, vec![4]),
            piece,
            item(7, Priority::P2, vec![], ItemStatus::Shipped),
            open(8, vec![7]),
        ];
        assert_eq!(
            held_up(&[&items[0]], &items),
            2,
            "not its piece, nor past 4"
        );
        assert_eq!(held_up(&[&items[0], &items[1]], &items), 1, "3, once");
        assert_eq!(
            held_up(&[&items[5]], &items),
            0,
            "its feature isn't counted"
        );
        assert_eq!(held_up(&[&items[6]], &items), 0, "shipped");
        assert_eq!(holding_up(0), None);
        assert_eq!(holding_up(1).unwrap(), "holding up 1 piece");
        assert_eq!(holding_up(2).unwrap(), "holding up 2 pieces");
    }

    #[test]
    fn a_loop_of_waits_is_still_one_feature_each_item_once() {
        use ItemStatus::*;
        let items = vec![
            piece(1, "a", vec![2], Open),
            piece(2, "a", vec![1], Open),
            piece(3, "a", vec![3], Open), // waits on itself: alone
        ];
        let all = features(&items);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].progress(), (0, 2));
    }

    #[test]
    fn a_pr_merges_after_the_open_prs_of_what_it_waits_on() {
        use ItemStatus::*;
        let pr = |mut i: Item| {
            i.pr = Some(format!("https://github.com/o/r/pull/{}", i.id));
            i
        };
        let mut merged = pr(piece(3, "a", vec![], Open));
        merged.pr_merged = true;
        let items = vec![
            pr(piece(1, "a", vec![], Open)),
            pr(piece(2, "a", vec![], Shipped)),
            merged,
            piece(4, "a", vec![], Open), // no PR
            pr(piece(5, "a", vec![1, 2, 3, 4], Open)),
            piece(6, "a", vec![1], Open), // no PR of its own
        ];
        let ids = |i: &Item| {
            merge_after(i, &items)
                .iter()
                .map(|b| b.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&items[4]), [1]);
        assert!(ids(&items[5]).is_empty());
    }
}
