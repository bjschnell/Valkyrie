//! The backlog page (DESIGN §8.12): `b` on the home screen, or in tab mode over a
//! session. The same lanes as the web board, as one list, since four columns don't
//! fit a terminal; the selected item's detail beside or below it.

use crate::edit::LineEdit;
use crate::intent::{self, Accepts};
use crate::keysheet::Keys;
use crate::meant;
use crate::mockup;
use crate::refine;
use crate::search::{Search, Searched};
use crate::theme::Theme;
use crate::{fit, next_key};
use ratatui::layout::Rect;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{self, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use unicode_width::UnicodeWidthStr;
use valkyrie_proto::flow::{FlowState, Panel, Seen, flow};
use valkyrie_proto::tiles::{Tile, TileGroup, Under, tiles};
use valkyrie_proto::{
    AgentState, Feature, Held, Intent, Item, ItemFacts, ItemKind, ItemLaunch, ItemStatus, KeptItem,
    LaunchOffer, PlaceAt, Priority, SeenPiece, SessionId, SessionInfo, ShippedItem, WatchedPr,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lane {
    Proposed,
    Needs,
    Running,
    Review,
    Backlog,
    Done,
    /// A row of the Features stop standing for finished ones it hides (backlog #484),
    /// with the feature's root. No item's own lane.
    Fold,
    /// A tile of Flow's for an agent on no item (backlog #483): `tiles::stand_in`.
    Agent,
}

impl Lane {
    /// Top to bottom: what waits on the user first.
    const ORDER: [Lane; 6] = [
        Lane::Needs,
        Lane::Review,
        Lane::Proposed,
        Lane::Running,
        Lane::Backlog,
        Lane::Done,
    ];

    pub(crate) fn title(self) -> &'static str {
        match self {
            // What the user does with it, not where it came from (#435).
            Lane::Proposed => "to accept",
            Lane::Needs => "needs you",
            Lane::Running => "running",
            Lane::Review => "review",
            Lane::Backlog => "backlog",
            Lane::Done => "done",
            Lane::Fold => "finished",
            Lane::Agent => "no backlog item",
        }
    }

    pub(crate) fn color(self, t: &Theme) -> style::Color {
        match self {
            Lane::Proposed => t.accent_dim(),
            Lane::Needs => t.needs,
            Lane::Running => t.working,
            Lane::Review => t.review(),
            Lane::Backlog => t.muted,
            Lane::Done | Lane::Fold | Lane::Agent => t.muted,
        }
    }
}

/// The newest of an item's sessions still running on this daemon.
pub(crate) fn live<'a>(
    item: &Item,
    sessions: &'a [SessionInfo],
    boot: u64,
) -> Option<&'a SessionInfo> {
    if item.boot != boot {
        return None;
    }
    item.sessions
        .iter()
        .rev()
        .find_map(|id| sessions.iter().find(|s| s.id == *id && s.exited.is_none()))
}

/// An open item whose live sessions only took it: the user's launch hands it over,
/// as `valk todo launch` does, so `↩` launches and `o` opens the session. A take
/// never locks the user out.
pub(crate) fn taken_only(item: &Item, sessions: &[SessionInfo], boot: u64) -> bool {
    if item.status != ItemStatus::Open || item.boot != boot {
        return false;
    }
    let mut live = item
        .sessions
        .iter()
        .filter(|id| sessions.iter().any(|s| s.id == **id && s.exited.is_none()));
    let first = live.next();
    first.is_some()
        && first
            .into_iter()
            .chain(live)
            .all(|id| item.taken.contains(id))
}

/// Where an item stands, from its newest live session: as the web board works it out.
/// One with a pull request open waits on review whatever that session does, unless
/// it needs you: a session that took several items would show them all running.
/// An agent's own work it filed and took follows its session though not accepted.
/// `all` is every item: a session's wrap-up is about the one it joined last.
pub(crate) fn lane(item: &Item, all: &[Item], sessions: &[SessionInfo], boot: u64) -> Lane {
    match item.status {
        ItemStatus::Proposed if !item.agent_filed() => return Lane::Proposed,
        ItemStatus::Proposed => {}
        ItemStatus::Shipped | ItemStatus::Dropped => return Lane::Done,
        ItemStatus::Open => {}
    }
    if let Some(s) = live(item, sessions, boot) {
        return match s.status.state {
            AgentState::NeedsInput | AgentState::Blocked => Lane::Needs,
            // It ended its turn to ask about its plan: nothing to review yet.
            _ if valkyrie_proto::flow::asks_at_design(item, all, sessions, boot) => Lane::Needs,
            _ if item.pr.is_some() => Lane::Review,
            // An Esc-interrupted turn finished nothing: it isn't up for review, and
            // a rate-limited one carries on by itself.
            AgentState::Working
            | AgentState::Stale
            | AgentState::Interrupted
            | AgentState::Paused => Lane::Running,
            _ => Lane::Review,
        };
    }
    if item.pr.is_some() || !item.sessions.is_empty() {
        Lane::Review
    } else {
        Lane::Backlog
    }
}

/// Where work under way stands, as Flow has it (backlog #688), with the first words of
/// the supervisor's flag when that's what blocks it.
pub(crate) struct Stands {
    pub(crate) state: FlowState,
    flag: Option<String>,
}

/// `None` for an item nobody has started, or a finished one: its lane says it all.
pub(crate) fn stands(item: &Item, seen: &Seen) -> Option<Stands> {
    let b = valkyrie_proto::flow::stands(item, seen)?;
    Some(Stands {
        state: b.state,
        flag: valkyrie_proto::flow::flag_word(&b, seen).map(str::to_owned),
    })
}

/// What a list with no pull requests' checks works states out from: one that's open
/// says so, and Flow says whose move it is.
pub(crate) fn seen<'a>(
    items: &'a [Item],
    sessions: &'a [SessionInfo],
    boot: u64,
    flags: &'a HashMap<SessionId, String>,
) -> Seen<'a> {
    Seen {
        items,
        sessions,
        boot,
        flags,
        prs: &[],
        now_ms: 0,
    }
}

/// Where an item stands, in the words and color Flow and the web have (`rowState`,
/// backlog #578).
pub(crate) fn work_state(item: &Item, seen: &Seen, t: &Theme) -> (String, style::Color) {
    let lane = lane(item, seen.items, seen.sessions, seen.boot);
    let at = stands(item, seen);
    (
        state_word(item, lane, seen.items, at.as_ref()),
        state_color(item, lane, at.as_ref(), t),
    )
}

pub(crate) fn state_word(item: &Item, lane: Lane, all: &[Item], at: Option<&Stands>) -> String {
    if let Some(at) = at {
        return valkyrie_proto::flow::word(item, at.state, at.flag.as_deref());
    }
    match lane {
        Lane::Done => item.status.as_str().into(),
        Lane::Backlog if item.status == ItemStatus::Proposed => Lane::Proposed.title().into(),
        Lane::Backlog => match &tags(item, &item.waiting_on(all), all)[..] {
            [] => "ready".into(),
            [one] => format!("after {one}"),
            [one, rest @ ..] => format!("after {one} +{}", rest.len()),
        },
        _ => lane.title().into(),
    }
}

pub(crate) fn state_color(item: &Item, lane: Lane, at: Option<&Stands>, t: &Theme) -> style::Color {
    match at {
        Some(at) if valkyrie_proto::flow::pr_waits(item, at.state) => t.review(),
        Some(at) => crate::flow::color(at.state, t),
        None => lane.color(t),
    }
}

/// The first of what `item`'s chain waits on (`valkyrie_proto::start_first`) to name:
/// one that can start now, else one to accept, else one already under way.
fn first_to_start<'a>(
    item: &Item,
    all: &'a [Item],
    sessions: &[SessionInfo],
    boot: u64,
) -> Option<(Lane, &'a Item)> {
    valkyrie_proto::start_first(item, all)
        .into_iter()
        .map(|i| (lane(i, all, sessions, boot), i))
        .min_by_key(|(l, _)| match l {
            Lane::Backlog => 0,
            Lane::Proposed => 1,
            _ => 2,
        })
}

/// `start #3 first`, or where #3 stands when it's already under way.
fn first_says(item: &Item, (lane, first): (Lane, &Item), all: &[Item]) -> String {
    let tag = tag(item, first.id, all);
    match lane {
        Lane::Backlog => format!("start {tag} first"),
        Lane::Proposed => format!("accept {tag} first"),
        Lane::Needs => format!("{tag} needs you"),
        Lane::Review => format!("{tag} is in review"),
        Lane::Running | Lane::Done | Lane::Fold | Lane::Agent => {
            format!("{tag} is {}", lane.title())
        }
    }
}

/// What a waiting `item` waits on, for a launch of it: `#6 waits on #3`, and where #3
/// stands when it's under way (`#6 waits on #3, which is running`).
fn waits_says(item: &Item, all: &[Item], sessions: &[SessionInfo], boot: u64) -> Option<String> {
    let waits = item.waiting_on(all);
    // A loop has no first.
    let first = first_to_start(item, all, sessions, boot);
    let on = tag(item, first.map_or(*waits.first()?, |(_, i)| i.id), all);
    let stands = match first {
        Some((Lane::Running, _)) => ", which is running",
        Some((Lane::Needs, _)) => ", which needs you",
        Some((Lane::Review, _)) => ", which is in review",
        _ => "",
    };
    Some(format!("#{} waits on {on}{stands}", item.number))
}

/// What `↩` or `c` (`key`) says on a waiting item before a second press starts it.
pub(crate) fn early_says(
    id: u32,
    key: &str,
    all: &[Item],
    sessions: &[SessionInfo],
    boot: u64,
) -> Option<String> {
    let item = all.iter().find(|i| i.id == id)?;
    let waits = waits_says(item, all, sessions, boot)?;
    Some(format!("{waits}: {key} again starts it anyway"))
}

/// The detail pane's say on `item`'s chain (backlog #578): what it waits on, by title,
/// and what to start first; or, for the one that starts a chain, what comes after.
fn chain_lines(
    item: &Item,
    at: Lane,
    all: &[Item],
    sessions: &[SessionInfo],
    boot: u64,
    t: &Theme,
) -> Vec<Line<'static>> {
    if matches!(at, Lane::Done | Lane::Proposed | Lane::Fold | Lane::Agent) {
        return Vec::new();
    }
    let waits = item.waiting_on(all);
    if waits.is_empty() {
        let after: Vec<u32> = valkyrie_proto::chain_after(item, all)
            .iter()
            .map(|i| i.id)
            .collect();
        if after.is_empty() {
            return Vec::new();
        }
        let more = match after.len() {
            0..=3 => String::new(),
            n => format!(" +{}", n - 3),
        };
        let first = tags(item, &after[..after.len().min(3)], all).join(", ");
        let n = after.len() + 1;
        return vec![Line::from(
            format!(" first of {n}, before {first}{more}").fg(t.secondary()),
        )];
    }
    if at != Lane::Backlog {
        let after = tags(item, &waits, all).join(", ");
        return vec![Line::from(
            format!(" meant to come after {after}").fg(t.muted),
        )];
    }
    let title = |id: u32| {
        all.iter()
            .find(|i| i.id == id)
            .map_or("", |i| i.title.as_str())
    };
    let mut out: Vec<Line> = waits
        .iter()
        .map(|&id| Line::from(format!(" after {} {}", tag(item, id, all), title(id)).fg(t.muted)))
        .collect();
    if let Some(first) = first_to_start(item, all, sessions, boot) {
        out.push(Line::from(vec![
            format!(" {}", first_says(item, first, all)).fg(t.fg).bold(),
            format!(": {}", first.1.title).fg(t.fg),
        ]));
    }
    out
}

/// Items in page order, each with its lane: by lane, then in the order to work
/// them (`valkyrie_proto::order`), the done ones newest first. Only the newest few
/// done ones.
#[cfg(test)]
pub(crate) fn rows(items: &[Item], sessions: &[SessionInfo], boot: u64) -> Vec<(Lane, Item)> {
    rows_of(items, items, sessions, boot, |_| false)
}

/// `rows` for `shown`, those of `all` the page lists: what an item waits on may be
/// in a repository it doesn't show. Each row's `blocked_by` is cut to the items it
/// still waits on, which is all a row says of them. The ones `first` picks are at the
/// top of their lane, and of the ready or the waiting ones in the backlog's.
pub(crate) fn rows_of(
    shown: &[Item],
    all: &[Item],
    sessions: &[SessionInfo],
    boot: u64,
    first: impl Fn(&Item) -> bool,
) -> Vec<(Lane, Item)> {
    let mut out: Vec<(Lane, Item)> = shown
        .iter()
        .map(|i| (lane(i, all, sessions, boot), i.clone()))
        .collect();
    let rank = |l: Lane| Lane::ORDER.iter().position(|&o| o == l).unwrap_or(0);
    let order = valkyrie_proto::order(all);
    let waits = |l: Lane, i: &Item| l == Lane::Backlog && !i.waiting_on(all).is_empty();
    out.sort_by(|(la, a), (lb, b)| {
        rank(*la)
            .cmp(&rank(*lb))
            .then_with(|| waits(*la, a).cmp(&waits(*lb, b)))
            .then_with(|| first(b).cmp(&first(a)))
            .then_with(|| match la {
                Lane::Done => b.updated.cmp(&a.updated).then(b.id.cmp(&a.id)),
                _ => order(a, b),
            })
    });
    // A done item waits on nothing worth showing, as the web card has it.
    for (lane, item) in &mut out {
        item.blocked_by = match lane {
            Lane::Done => Vec::new(),
            _ => item.waiting_on(all),
        };
    }
    // Sorted newest first: the newest few done ones stay.
    let mut done = 0;
    out.retain(|(l, _)| {
        done += usize::from(*l == Lane::Done);
        *l != Lane::Done || done <= DONE_SHOWN
    });
    out
}

/// Done items shown at the bottom of the page.
/// The longest escape sequence held over to the next read while typing.
const HELD_MAX: usize = 32;

const DONE_SHOWN: usize = 5;

/// Which rows the page shows (spec: Backlog). The Board's own, stepped through with
/// `t`: every lane, then the ones that need nothing first, the ones agents are on,
/// and the ones in review. Features is a tab, and Flow a section (backlog #750).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Filter {
    #[default]
    All,
    Ready,
    Running,
    Review,
    /// Each feature as a tree (backlog #408): an item and what hangs under it.
    Features,
    /// The work in flight as a graph (backlog #538), drawn by `crate::flow`.
    Flow,
}

impl Filter {
    /// The Board's filter, in the order `t` goes through it.
    pub(crate) const ALL: [Filter; 4] =
        [Filter::All, Filter::Ready, Filter::Running, Filter::Review];

    /// Whether it's Flow or Features, which draw their own rows, rather than the
    /// Board's lanes.
    pub(crate) fn is_work(self) -> bool {
        matches!(self, Filter::Flow | Filter::Features)
    }

    /// The Board's next filter after this one, and round again.
    fn next(self) -> Filter {
        let at = Filter::ALL.iter().position(|f| *f == self).unwrap_or(0);
        Filter::ALL[(at + 1) % Filter::ALL.len()]
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::Ready => "Ready",
            Filter::Running => "Running",
            Filter::Review => "Review",
            Filter::Features => "Features",
            Filter::Flow => "Flow",
        }
    }

    /// Whether a row in `lane` (its `blocked_by` worked out) shows. Ready is
    /// what `valk todo next` would pick from: in the backlog, waiting on
    /// nothing unfinished. Proposed and done items show under All only.
    pub(crate) fn shows(self, lane: Lane, item: &Item) -> bool {
        match self {
            Filter::All => true,
            Filter::Ready => lane == Lane::Backlog && item.blocked_by.is_empty(),
            Filter::Running => matches!(lane, Lane::Running | Lane::Needs),
            Filter::Review => lane == Lane::Review,
            // Their rows are `features::rows` and `flow::rows`, not a cut of the lanes.
            Filter::Features | Filter::Flow => true,
        }
    }

    /// What it says when it shows nothing.
    fn none(self) -> &'static str {
        match self {
            Filter::All => "nothing written down: n adds a bug or an idea",
            Filter::Ready => "nothing ready: every open item waits on another, or is under way",
            Filter::Running => "no agent is on an item",
            Filter::Review => "nothing in review",
            Filter::Flow => "nothing in flight: ↩ on a ready item starts an agent on it",
            Filter::Features => {
                "no features: one is an item and what comes after it (--after) or is a piece of it (--parent)"
            }
        }
    }
}

/// The repository `/` finds an item by, in lower case.
fn repo_of(item: &Item) -> String {
    item.project
        .as_ref()
        .and_then(|p| p.file_name())
        .map_or_else(
            || "no folder".into(),
            |n| n.to_string_lossy().to_lowercase(),
        )
}

/// `word` as an item's number, with the repository before its `#`, if any: `12`,
/// `#12`, `api#12`.
fn as_number(word: &str) -> Option<(&str, &str)> {
    let (repo, n) = word.rsplit_once('#').unwrap_or(("", word));
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then_some((repo, n))
}

/// Whether `word`, in lower case, is `item`'s number.
fn names(word: &str, item: &Item) -> bool {
    as_number(word).is_some_and(|(repo, n)| {
        n == item.number.to_string() && (repo.is_empty() || repo == repo_of(item))
    })
}

/// The agent on a tile's row, which names no other (`tiles::rows`).
fn on_it(item: &Item, sessions: &[SessionInfo]) -> Option<SessionId> {
    let id = *item.sessions.last()?;
    let live = |s: &&SessionInfo| s.id == id && s.exited.is_none();
    sessions.iter().find(live).map(|s| s.id)
}

/// Whether `/` with `query` finds `item`: every word is in its title, description,
/// kind or repository, or is its number. A word with a `#` and a number is only ever
/// a number: `#12` isn't #120. The web board follows the same rules
/// (`web/src/lib/backlogSearch.ts`), tested on the same cases.
fn finds(query: &str, item: &Item) -> bool {
    let query = query.to_lowercase();
    // Every row asks on every draw: no text to build when nothing is searched.
    if query.trim().is_empty() {
        return true;
    }
    let text = [
        item.title.as_str(),
        &item.body,
        item.kind.as_str(),
        &repo_of(item),
    ]
    .join("\n")
    .to_lowercase();
    query.split_whitespace().all(|w| {
        let number = w.contains('#') && as_number(w).is_some();
        w == "#" || names(w, item) || (!number && text.contains(w))
    })
}

/// Whether `query` finds `item` by its number: it's the one asked for, so it goes first.
fn named(query: &str, item: &Item) -> bool {
    query
        .to_lowercase()
        .split_whitespace()
        .any(|w| names(w, item))
        && finds(query, item)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Typing {
    /// A new item: Tab cycles its kind.
    Add { kind: ItemKind, text: LineEdit },
    /// A handoff note on item `id`.
    Note {
        id: u32,
        number: u32,
        text: LineEdit,
    },
    /// What should change on the mockup recorded as `step` by the agent `by` (#734).
    Changes {
        id: u32,
        number: u32,
        step: u32,
        by: String,
        text: LineEdit,
    },
    /// What's different from what you meant by item `id` (#747).
    Meant {
        id: u32,
        number: u32,
        text: LineEdit,
    },
    /// Item `id`'s title, its kind with Tab and its repository with Shift-Tab; the
    /// body stays as it is. `was` holds all three as the prompt opened, so only
    /// what changed here is sent.
    Edit {
        id: u32,
        number: u32,
        kind: ItemKind,
        project: Option<PathBuf>,
        text: LineEdit,
        was: (String, ItemKind, Option<PathBuf>),
    },
    /// `L`'s window: what item `id` launches with.
    Launch(LaunchForm),
    /// A repository to add by path (`^R` in an edit, backlog #240): Enter adds it
    /// and goes back to `back` with it picked, Esc goes back as it was.
    Repo { text: LineEdit, back: Box<Typing> },
}

/// A field of the launch window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field {
    Agent,
    Model,
    Worktree,
    /// On a feature: whether a second agent reviews its pieces' pull requests.
    Reviews,
}

/// Claude Code's own aliases, which follow its newest models; Tab steps through
/// them. Codex's names change too often to keep a list of: it's typed.
const CLAUDE_MODELS: [&str; 4] = ["", "opus", "sonnet", "haiku"];

/// What `L` launches item `id` with: the agent and model its last launch ran, to
/// start with, and a new worktree unless an earlier launch's is reused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LaunchForm {
    pub(crate) id: u32,
    /// `id`'s number in its repository, for the title.
    pub(crate) number: u32,
    pub(crate) agent: &'static str,
    /// Empty for the agent's own default.
    pub(crate) model: LineEdit,
    pub(crate) worktree: bool,
    /// No checkout of an earlier launch to go back to, so `worktree` decides.
    pub(crate) fresh: bool,
    pub(crate) field: Field,
    /// On a feature with open pieces: whether their pull requests are reviewed
    /// (backlog #635), as picked here and as it was.
    pub(crate) reviews: Option<(bool, bool)>,
    /// What it was last launched with, for the model when the agent changes back.
    last: Option<ItemLaunch>,
}

/// The agent item `item` was last launched with, claude if never (decision #46):
/// `↩` and `L` both start from it.
pub(crate) fn last_agent(item: &Item) -> &'static str {
    item.launch
        .as_ref()
        .and_then(|l| briefed(&l.agent))
        .unwrap_or("claude")
}

/// `agent` as one an item can start on (`valkyrie_proto::agent::BRIEFED`).
pub(crate) fn briefed(agent: &str) -> Option<&'static str> {
    valkyrie_proto::agent::BRIEFED
        .iter()
        .copied()
        .find(|a| *a == agent)
}

/// Whether a second agent reviews the pull requests of `item`'s pieces (backlog
/// #635): as it says, else as the setting does. `None` with no piece open.
pub(crate) fn reviewed(item: &Item, all: &[Item], setting: bool) -> Option<bool> {
    let leads = all.iter().any(|i| i.parent == Some(item.id) && !i.closed());
    (leads && !item.closed()).then(|| item.reviews.unwrap_or(setting))
}

impl Typing {
    /// The prompt's keys, while it's open.
    fn shown_keys(&self) -> Keys {
        match self {
            Typing::Add { .. } => Keys::typing("New item")
                .key("↩", "add")
                .key("alt ↩", "add and refine")
                .key("tab", "change the kind")
                .key("esc", "cancel"),
            Typing::Edit { number, .. } => Keys::typing(format!("Edit #{number}"))
                .key("↩", "save")
                .key("tab", "change the kind")
                .key("shift-tab", "change the repo")
                .key("^r", "add a repo")
                .key("esc", "cancel"),
            Typing::Repo { .. } => Keys::typing("Add a repo")
                .key("↩", "add")
                .key("esc", "back"),
            Typing::Note { number, .. } => Keys::typing(format!("Note on #{number}"))
                .key("↩", "note")
                .key("esc", "cancel"),
            Typing::Changes { by, number, .. } => {
                Keys::typing(format!("What should change on #{number}"))
                    .key("↩", format!("send to {by}"))
                    .key("esc", "cancel")
            }
            Typing::Meant { number, .. } => Keys::typing(format!("What's different on #{number}"))
                .key("↩", "file it")
                .key("esc", "cancel"),
            Typing::Launch(form) => {
                let keys = Keys::typing(format!("Launch #{}", form.number))
                    .key("↩", "launch")
                    .key("↑ ↓", "next field");
                match form.field {
                    Field::Model => keys.key("tab", "next model"),
                    _ => keys.key("space", "change"),
                }
                .key("esc", "cancel")
            }
        }
    }
}

impl LaunchForm {
    pub(crate) fn new(item: &Item) -> Self {
        let agent = last_agent(item);
        let mut form = Self {
            id: item.id,
            number: item.number,
            agent,
            model: LineEdit::default(),
            worktree: true,
            fresh: item.checkout.is_none(),
            field: Field::Model,
            reviews: None,
            last: item.launch.clone(),
        };
        form.model = LineEdit::new(form.last_model());
        form
    }

    /// The model the item's last launch of this agent ran.
    fn last_model(&self) -> String {
        self.last
            .as_ref()
            .filter(|l| l.agent == self.agent)
            .map(|l| l.model.clone())
            .unwrap_or_default()
    }

    pub(crate) fn fields(&self) -> &'static [Field] {
        match (self.fresh, self.reviews.is_some()) {
            (true, true) => &[Field::Agent, Field::Model, Field::Worktree, Field::Reviews],
            (false, true) => &[Field::Agent, Field::Model, Field::Reviews],
            (true, false) => &[Field::Agent, Field::Model, Field::Worktree],
            (false, false) => &[Field::Agent, Field::Model],
        }
    }

    fn step(&mut self, down: bool) {
        let fields = self.fields();
        let at = fields.iter().position(|f| *f == self.field).unwrap_or(0);
        let at = if down {
            (at + 1).min(fields.len() - 1)
        } else {
            at.saturating_sub(1)
        };
        self.field = fields[at];
    }

    /// Steps to the next agent (the one before without `on`), or flips the
    /// worktree; the model follows the agent.
    fn change(&mut self, on: bool) {
        match self.field {
            Field::Agent => {
                let all = valkyrie_proto::agent::BRIEFED;
                let at = all.iter().position(|a| *a == self.agent).unwrap_or(0);
                let step = if on { 1 } else { all.len() - 1 };
                self.agent = all[(at + step) % all.len()];
                self.model = LineEdit::new(self.last_model());
            }
            Field::Worktree => self.worktree = !self.worktree,
            Field::Reviews => {
                if let Some((on, _)) = &mut self.reviews {
                    *on = !*on;
                }
            }
            Field::Model => {}
        }
    }

    /// The next of the agent's known models after the one typed.
    fn next_model(&mut self) {
        let known: &[&str] = if self.agent == "claude" {
            &CLAUDE_MODELS
        } else {
            &[""]
        };
        let now = self.model.text().trim();
        let next = match known.iter().position(|m| *m == now) {
            Some(at) => known[(at + 1) % known.len()],
            None => known[0],
        };
        self.model = LineEdit::new(next);
    }

    /// The launch, after the choice of reviews when it changed.
    fn launch(&self) -> Vec<Do> {
        let reviews = self
            .reviews
            .filter(|(on, was)| on != was)
            .map(|(on, _)| Do::Reviews(self.id, on));
        let launch = Do::Launch {
            id: self.id,
            agent: self.agent,
            model: Some(self.model.text().trim().to_owned()),
            worktree: self.worktree,
        };
        reviews.into_iter().chain([launch]).collect()
    }
}

impl Typing {
    /// A new item, a bug until Tab says otherwise (`n`, and the capture key).
    pub(crate) fn add() -> Typing {
        Typing::Add {
            kind: ItemKind::Bug,
            text: LineEdit::default(),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Page {
    pub(crate) cursor: usize,
    pub(crate) typing: Option<Typing>,
    /// `x` was pressed once on this item: deleting has no undo, so it takes two.
    pub(crate) armed: Option<u32>,
    /// `D` was pressed once on this item's draft intent, likewise.
    pub(crate) discarding: Option<u32>,
    /// `B` was pressed once on this item with an agent running on it: sending it
    /// back stops that agent, so it takes two.
    pub(crate) returning: Option<u32>,
    /// `↩` or `c` was pressed once on this item, which waits on another (backlog #578):
    /// starting it before its turn takes the same key twice.
    pub(crate) early: Option<(u32, u8)>,
    /// What `S` found merged, waiting on a second `S` to ship exactly these.
    pub(crate) ship_armed: Option<Vec<u32>>,
    /// The selected item's facts, for `(id, updated)`, read when the cursor lands.
    pub(crate) facts: Option<(u32, u64, Option<ItemFacts>)>,
    /// The selected item's steps (#733), read likewise.
    pub(crate) steps: Option<crate::work_steps::Loaded>,
    /// The mockup `v` opened last (#734), by item and step: only that one can `a`
    /// approve.
    pub(crate) opened: Option<(u32, u32)>,
    /// Whether the detail ran past its pane as last drawn.
    cut: std::cell::Cell<bool>,
    /// The pieces proposed with the selected item's draft (#732), as last drawn.
    proposed: std::cell::RefCell<Option<refine::Shown>>,
    /// Opened by the capture key straight into a new item: the page closes once
    /// it's added or cancelled.
    pub(crate) capture: bool,
    /// Which rows show: the Board's filter (`t`), or Features or Flow.
    pub(crate) filter: Filter,
    /// `/`: items whose title, number, kind or repository has every word.
    pub(crate) search: Search,
    /// Inside a bracketed paste while typing; `true` right after a line break, so
    /// a run of them, and the indent after, becomes one space.
    paste: Option<bool>,
    /// An escape sequence a read cut off while typing, joined to the next read so
    /// a paste's end marker split in two is still seen.
    held: Vec<u8>,
    /// The start of a character a read cut off, while typing.
    partial: Vec<u8>,
    /// The Features stop's folds that are open (backlog #484): a feature's root, or
    /// `features::FINISHED`.
    unfolded: HashSet<u32>,
    /// For the Flow stop: tiles, not rows (backlog #483; `t`, kept in the settings).
    pub(crate) tiles: bool,
    /// The tile the cursor is on: they move as agents change state, and it with them.
    on_tile: Option<(u32, Option<SessionId>)>,
    /// For the Flow stop: the PR poll's last read, asked for while it's shown.
    pub(crate) prs: Vec<WatchedPr>,
    /// The reasons of the supervisor's flags, by session.
    pub(crate) flags: HashMap<SessionId, String>,
    /// The features with open pieces, each with whether a second agent reviews
    /// their pull requests (`reviewed`), as of the last keys.
    pub(crate) features: HashMap<u32, bool>,
    /// The daemon's `piece_reviews`, for the features that don't say.
    pub(crate) reviews_on: bool,
    /// Ready items the supervisor offers to start, as last pushed.
    pub(crate) launches: Vec<LaunchOffer>,
    /// The repositories an edit can move an item to: the daemon's list and every
    /// item's, by name.
    pub(crate) roots: Vec<PathBuf>,
    /// Under 100 columns, the selected item's detail is the screen: the first
    /// ↩ opens it, Esc goes back to the list (spec: Layout by width).
    pub(crate) reading: bool,
    /// How wide the page was last drawn, for whether ↩ opens the detail
    /// first; 0 before the first draw (wide).
    cols: std::cell::Cell<u16>,
    /// Where the rows were drawn, for a click (backlog #281).
    pub(crate) hits: crate::RowHits,
    /// Where Flow drew each feature's name, with its root: a click opens it.
    names: std::cell::RefCell<Vec<(Rect, u32)>>,
    /// Drawn under the section's tabs, which a session has none of.
    pub(crate) under_tabs: std::cell::Cell<bool>,
}

impl Page {
    /// On the list itself, nothing typed or open over it: where section keys
    /// (`g b`, `[ ]`) are the app's, not the page's.
    pub(crate) fn at_list(&self) -> bool {
        self.typing.is_none() && !self.search.typing && !self.reads()
    }

    /// The feature whose name Flow drew at `x`,`y`, by its root.
    pub(crate) fn name_at(&self, x: u16, y: u16) -> Option<u32> {
        let names = self.names.borrow();
        let at = ratatui::layout::Position::new(x, y);
        names.iter().find(|(r, _)| r.contains(at)).map(|n| n.1)
    }

    /// Puts Features' cursor on the feature item `id` is in, opening the finished
    /// ones' fold when it's in there.
    pub(crate) fn show_feature(
        &mut self,
        id: u32,
        items: &[Item],
        sessions: &[SessionInfo],
        boot: u64,
    ) {
        let feats = valkyrie_proto::features(items);
        let Some(f) = feats
            .iter()
            .find(|f| f.nodes.iter().any(|(_, i)| i.id == id))
        else {
            return;
        };
        if f.finished() {
            self.unfolded.insert(crate::features::FINISHED);
        }
        let rows = self.feature_rows(items, sessions, boot);
        let root = |(l, i): &(Lane, Item)| *l != Lane::Fold && i.id == f.root.id;
        self.cursor = rows.iter().position(root).unwrap_or(0);
    }

    /// The Flow stop's panels (backlog #538): the ones with an item `/` matches.
    pub(crate) fn panels<'a>(
        &'a self,
        items: &'a [Item],
        sessions: &'a [SessionInfo],
        boot: u64,
    ) -> Vec<Panel<'a>> {
        let mut panels = flow(self.flow_seen(items, sessions, boot));
        panels.retain(|p| self.holds(p.root()) || p.branches.iter().any(|b| self.holds(b.item)));
        panels
    }

    fn flow_seen<'a>(
        &'a self,
        items: &'a [Item],
        sessions: &'a [SessionInfo],
        boot: u64,
    ) -> Seen<'a> {
        Seen {
            items,
            sessions,
            boot,
            flags: &self.flags,
            prs: &self.prs,
            now_ms: crate::now_ms(),
        }
    }

    /// The Flow stop's tiles (backlog #483): a feature's all, when `/` matches it or one
    /// of them, and else the ones it matches.
    pub(crate) fn tile_groups<'a>(
        &'a self,
        items: &'a [Item],
        sessions: &'a [SessionInfo],
        boot: u64,
    ) -> Vec<TileGroup<'a>> {
        let seen = self.flow_seen(items, sessions, boot);
        let mut groups = tiles(seen, &flow(seen));
        let held = |t: &Tile| match t.item {
            Some(i) => self.holds(i),
            None => crate::tiles::stand_in(t).is_some_and(|i| self.holds(&i)),
        };
        for g in &mut groups {
            match g.under {
                Under::Item(root) if self.holds(root) || g.tiles.iter().any(held) => {}
                _ => g.tiles.retain(held),
            }
        }
        groups.retain(|g| !g.tiles.is_empty());
        groups
    }

    /// Puts the cursor on item `id` in Flow's `rows`: on `session`'s own tile, where the
    /// item has one for each agent on it.
    pub(crate) fn show_in_flow(&mut self, id: u32, session: SessionId, rows: &[(Lane, Item)]) {
        let of = |(l, i): &(Lane, Item)| *l != Lane::Agent && i.id == id;
        let own = rows
            .iter()
            .position(|r| self.tiles && of(r) && r.1.sessions.last() == Some(&session));
        self.cursor = own.or_else(|| rows.iter().position(of)).unwrap_or(0);
        self.on_tile = rows.get(self.cursor).map(crate::tiles::name_of);
    }

    /// Keeps the cursor on its tile as `rows` move under it.
    pub(crate) fn follow_tile(&mut self, rows: &[(Lane, Item)]) {
        if self.filter != Filter::Flow || !self.tiles {
            return;
        }
        let at = |on| rows.iter().position(|r| crate::tiles::name_of(r) == on);
        self.cursor = self
            .on_tile
            .and_then(at)
            .unwrap_or(self.cursor)
            .min(rows.len().saturating_sub(1));
        self.on_tile = rows.get(self.cursor).map(crate::tiles::name_of);
    }

    /// The Flow stop's rows.
    pub(crate) fn flow_rows(
        &self,
        items: &[Item],
        sessions: &[SessionInfo],
        boot: u64,
    ) -> Vec<(Lane, Item)> {
        if self.tiles {
            let groups = self.tile_groups(items, sessions, boot);
            return crate::tiles::rows(&groups, items, |i| lane(i, items, sessions, boot));
        }
        let panels = self.panels(items, sessions, boot);
        crate::flow::rows(&panels, items, |i| lane(i, items, sessions, boot))
    }

    /// The Features stop's rows. While `/` narrows them nothing hides.
    pub(crate) fn feature_rows(
        &self,
        items: &[Item],
        sessions: &[SessionInfo],
        boot: u64,
    ) -> Vec<(Lane, Item)> {
        let open = |fold: u32| self.unfolded.contains(&fold);
        let folds = self.search.query.is_empty();
        crate::features::rows(
            items,
            |i| self.holds(i),
            folds.then_some(&open as &dyn Fn(u32) -> bool),
            |i| lane(i, items, sessions, boot),
        )
    }

    /// The item's detail is the screen: opened narrow, and still narrow.
    fn reads(&self) -> bool {
        self.reading && self.narrow()
    }

    /// The selected item's text is on screen: beside the list, or opened over it.
    /// Flow has no detail.
    fn shows_detail(&self) -> bool {
        self.filter != Filter::Flow && (self.reading || !self.narrow())
    }

    /// Whether a draft intent is read here, or the key that shows it. In Flow `↩` starts
    /// an agent, so there it's the editor.
    fn draft_shown(&self) -> Result<(), &'static str> {
        match self.filter {
            _ if self.shows_detail() => Ok(()),
            Filter::Flow => Err("I opens it"),
            _ => Err("↩ shows it"),
        }
    }

    fn mockup_seen(&self, shown: bool) -> mockup::Seen<'_> {
        mockup::Seen {
            loaded: self.steps.as_ref(),
            opened: self.opened,
            shown,
            whole: !self.cut.get(),
            draws: crate::picture_view::draws_here(),
            browser: crate::links::has_desktop(),
        }
    }

    /// One pane with a detail to open: under 100 columns, as last drawn. Flow has
    /// no detail.
    fn narrow(&self) -> bool {
        self.filter != Filter::Flow && (1..100).contains(&self.cols.get())
    }
}

/// `bytes` as text after what `partial` holds, keeping a character cut off at the
/// end for the next read.
pub(crate) fn decode(partial: &mut Vec<u8>, bytes: &[u8]) -> String {
    partial.extend_from_slice(bytes);
    let whole = match std::str::from_utf8(partial) {
        Ok(_) => partial.len(),
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        Err(_) => partial.len(),
    };
    let text = String::from_utf8_lossy(&partial[..whole]).into_owned();
    partial.drain(..whole);
    text
}

/// What a key on the page asks the app to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Do {
    Close,
    /// `model` as `ClientMsg::LaunchItem` has it: `None` is as last time.
    Launch {
        id: u32,
        agent: &'static str,
        model: Option<String>,
        worktree: bool,
    },
    Attach(SessionId),
    Status(u32, ItemStatus),
    /// Back to the backlog: stops its sessions, `ItemChange::Return`.
    Return(u32),
    /// Keep a piece for the user (`true`) or hand it back: `ItemChange::Mine`.
    Mine(u32, bool),
    /// Has a feature's pull requests reviewed or not: `ItemChange::Reviews`.
    Reviews(u32, bool),
    /// Somewhere else in its lane, or back in priority order: `ItemChange::Place`.
    Place(u32, PlaceAt),
    /// The item's intent, its draft if one waits, in your editor; and the pieces
    /// proposed with that draft, accepted as it's saved.
    EditIntent(u32, Option<Vec<SeenPiece>>),
    /// Has `agent` say the item back (backlog #732), or goes to the one that is.
    Refine {
        id: u32,
        agent: &'static str,
    },
    /// Accepts (`true`) or throws away the draft that was on screen.
    SettleIntent {
        id: u32,
        draft: Box<Intent>,
        accept: bool,
        pieces: Option<Vec<SeenPiece>>,
    },
    /// Opens a mockup's pictures and pages: what `a` can then approve.
    OpenMockup {
        id: u32,
        step: u32,
        /// `(name, title)` of each.
        images: Vec<(String, String)>,
        links: Vec<String>,
    },
    /// Your answer to the mockup recorded as `step`, and to no newer one.
    AnswerMockup {
        id: u32,
        step: u32,
        approved: bool,
        comment: String,
    },
    /// Whether item `id` is what you meant; a no files `words` as a new item.
    Meant {
        id: u32,
        answer: valkyrie_proto::MeantAnswer,
        words: String,
    },
    Delete(u32),
    Add {
        kind: ItemKind,
        text: String,
        /// Then have it said back (`Refine`).
        refine: bool,
    },
    Note {
        id: u32,
        text: String,
    },
    /// Only what was changed: `None` leaves it as it is.
    Edit {
        id: u32,
        kind: Option<ItemKind>,
        title: Option<String>,
        priority: Option<Priority>,
        /// Moves it to this repository.
        cwd: Option<PathBuf>,
    },
    /// Show Flow as tiles or as rows from now on.
    Tiles(bool),
    /// Show the feature this item is in, in Features (backlog #750).
    Feature(u32),
    /// Open or close the fold in the feature with this root (`Lane::Fold`).
    Fold(u32),
    /// Fetch, then ask what's merged, to show before shipping it.
    CheckMerged,
    /// Ship these, the ones shown, if they're still merged.
    ShipMerged(Vec<u32>),
    /// Add this repository to the list, then type `back` again with it picked.
    AddRepo {
        path: String,
        back: Box<Typing>,
    },
    /// Start (`R`) or leave (`X`) the ready item the supervisor offers.
    AnswerLaunch {
        project: PathBuf,
        id: u64,
        item: u32,
        launch: bool,
    },
    /// Say what this waiting item waits on, and that `key` again starts it anyway.
    Early {
        id: u32,
        key: &'static str,
    },
    Say(String),
}

impl Page {
    /// Opens or closes a fold on the Features stop (`Do::Fold`).
    pub(crate) fn fold(&mut self, root: u32, all: &[Item]) {
        let fold = crate::features::fold_of(root, all);
        if !self.unfolded.remove(&fold) {
            self.unfolded.insert(fold);
        }
    }

    /// Whether `/` leaves `item` in (`finds`).
    pub(crate) fn holds(&self, item: &Item) -> bool {
        finds(&self.search.query, item)
    }

    /// Whether `/` finds `item` by its number.
    pub(crate) fn names(&self, item: &Item) -> bool {
        named(&self.search.query, item)
    }

    /// Puts the cursor on the first of `rows` a search names, if it names one.
    pub(crate) fn land(&mut self, rows: &[(Lane, Item)]) {
        if let Some(at) = rows
            .iter()
            .position(|(l, i)| *l != Lane::Fold && self.names(i))
        {
            self.cursor = at;
        }
    }

    /// Handles `keys` against `rows` (from `rows`), returning what to do, in order.
    pub(crate) fn keys(
        &mut self,
        keys: &[u8],
        rows: &[(Lane, Item)],
        sessions: &[SessionInfo],
        boot: u64,
    ) -> Vec<Do> {
        let mut out = Vec::new();
        let mut typed = Vec::new();
        let was = (self.tiles, self.search.query.clone());
        let joined = [std::mem::take(&mut self.held).as_slice(), keys].concat();
        let mut keys: &[u8] = &joined;
        while !keys.is_empty() {
            // alt ↩ on a new item: add it, then have it said back.
            let refine = self.paste.is_none()
                && matches!(self.typing, Some(Typing::Add { .. }))
                && matches!(keys, [0x1b, b'\r' | b'\n', ..]);
            if refine {
                keys = &keys[1..];
            }
            let key = next_key(keys);
            let whole = key.len() == keys.len();
            keys = &keys[key.len()..];
            // Like `x x`: any other key, typing included, and it's not shipped.
            if key != b"S" || self.typing.is_some() {
                self.ship_armed = None;
            }
            if let Some(typing) = &mut self.typing {
                // A CSI sequence the read cut off waits for the rest, but only so
                // long: past `HELD_MAX` it's not a sequence, and Esc must still work.
                let cut = key.len() <= HELD_MAX
                    && (key.len() == 2 || !(0x40..=0x7e).contains(&key[key.len() - 1]));
                if whole && key.starts_with(b"\x1b[") && cut {
                    self.held = key.to_vec();
                    break;
                }
                // Esc or ^C on its own ends a paste whose end marker never came, and
                // then does what it always does: the prompt can't trap you.
                if (whole && key == b"\x1b") || key == [0x03] {
                    self.paste = None;
                }
                // The launch window's other fields take keys of their own; a paste
                // there goes into the model, the one field that takes text.
                if let Typing::Launch(form) = typing
                    && form.field != Field::Model
                    && self.paste.is_none()
                    && key != b"\x1b[200~"
                {
                    match key {
                        b"\r" | b"\n" => {
                            out.extend(form.launch());
                            self.typing = None;
                        }
                        b"\x1b" if whole => self.typing = None,
                        [0x03] => self.typing = None,
                        b" " | b"l" | b"\x1b[C" | b"\x1bOC" => form.change(true),
                        b"h" | b"\x1b[D" | b"\x1bOD" => form.change(false),
                        b"k" | b"\x1b[A" | b"\x1bOA" => form.step(false),
                        b"j" | b"\x1b[B" | b"\x1bOB" | b"\t" => form.step(true),
                        _ => {}
                    }
                    if self.typing.is_none() {
                        self.held.clear();
                    }
                    continue;
                }
                let launching = matches!(typing, Typing::Launch(_));
                let editing = matches!(typing, Typing::Edit { .. });
                let adding_repo = matches!(typing, Typing::Repo { .. });
                let text = match typing {
                    Typing::Add { text, .. }
                    | Typing::Note { text, .. }
                    | Typing::Changes { text, .. }
                    | Typing::Meant { text, .. }
                    | Typing::Edit { text, .. }
                    | Typing::Repo { text, .. } => text,
                    Typing::Launch(form) => &mut form.model,
                };
                // A paste is text, its line breaks spaces: a pasted error doesn't end
                // the prompt and run its other lines as keys.
                if let Some(after_break) = &mut self.paste {
                    match key {
                        b"\x1b[201~" => self.paste = None,
                        b"\r" | b"\n" | b"\t" => {
                            if !*after_break {
                                typed.push(b' ');
                            }
                            *after_break = true;
                        }
                        // The next line's indent goes into that one space too.
                        b" " if *after_break => {}
                        [b] if *b >= 0x20 && *b != 0x7f => {
                            typed.push(*b);
                            *after_break = false;
                        }
                        _ => {}
                    }
                    continue;
                }
                if key == b"\x1b[200~" {
                    self.paste = Some(false);
                    continue;
                }
                if key.len() == 1 && key[0] >= 0x20 && key[0] != 0x7f {
                    typed.push(key[0]);
                    continue;
                }
                text.insert(&decode(&mut self.partial, &std::mem::take(&mut typed)));
                match key {
                    b"\r" | b"\n" => {
                        let typing = self.typing.take().unwrap();
                        match typing {
                            Typing::Add { kind, text } if !text.text().trim().is_empty() => {
                                out.push(Do::Add {
                                    kind,
                                    text: text.text().trim().into(),
                                    refine,
                                });
                            }
                            Typing::Note { id, text, .. } if !text.text().trim().is_empty() => {
                                out.push(Do::Note {
                                    id,
                                    text: text.text().trim().into(),
                                });
                            }
                            Typing::Changes { id, step, text, .. }
                                if !text.text().trim().is_empty() =>
                            {
                                out.push(Do::AnswerMockup {
                                    id,
                                    step,
                                    approved: false,
                                    comment: text.text().trim().into(),
                                });
                            }
                            // It says nothing without them.
                            changes @ Typing::Changes { .. } => {
                                self.typing = Some(changes);
                                out.push(Do::Say("say what should change, or esc".into()));
                            }
                            Typing::Meant { id, text, .. } if !text.text().trim().is_empty() => {
                                out.push(Do::Meant {
                                    id,
                                    answer: valkyrie_proto::MeantAnswer::No,
                                    words: text.text().trim().into(),
                                });
                            }
                            meant @ Typing::Meant { .. } => {
                                self.typing = Some(meant);
                                out.push(Do::Say("say what's different, or esc".into()));
                            }
                            Typing::Edit {
                                id,
                                kind,
                                project,
                                text,
                                was,
                                ..
                            } if !text.text().trim().is_empty() => {
                                let title = text.text().trim();
                                let title = (title != was.0).then(|| title.to_owned());
                                let kind = (kind != was.1).then_some(kind);
                                let cwd = project.filter(|p| Some(p) != was.2.as_ref());
                                if title.is_some() || kind.is_some() || cwd.is_some() {
                                    out.push(Do::Edit {
                                        id,
                                        kind,
                                        title,
                                        priority: None,
                                        cwd,
                                    });
                                }
                            }
                            Typing::Launch(form) => out.extend(form.launch()),
                            Typing::Repo { text, back } if !text.text().trim().is_empty() => {
                                out.push(Do::AddRepo {
                                    path: text.text().trim().into(),
                                    back,
                                });
                            }
                            // Nothing typed: back to the edit.
                            Typing::Repo { back, .. } => self.typing = Some(*back),
                            _ => {}
                        }
                    }
                    [0x12] if editing => {
                        let back = Box::new(self.typing.take().unwrap());
                        self.typing = Some(Typing::Repo {
                            text: LineEdit::new(String::new()),
                            back,
                        });
                    }
                    b"\x1b[Z" => {
                        if let Typing::Edit { project, .. } = typing {
                            let at = project
                                .as_ref()
                                .and_then(|p| self.roots.iter().position(|r| r == p));
                            let next = at.map_or(0, |i| i + 1);
                            if !self.roots.is_empty() {
                                *project = Some(self.roots[next % self.roots.len()].clone());
                            }
                        }
                    }
                    b"\t" => {
                        if let Typing::Add { kind, .. } | Typing::Edit { kind, .. } = typing {
                            let at = ItemKind::ALL.iter().position(|k| k == kind).unwrap_or(0);
                            *kind = ItemKind::ALL[(at + 1) % ItemKind::ALL.len()];
                        }
                        if let Typing::Launch(form) = typing {
                            form.next_model();
                        }
                    }
                    b"\x1b[A" | b"\x1bOA" | b"\x1b[B" | b"\x1bOB" if launching => {
                        if let Typing::Launch(form) = typing {
                            form.step(key[key.len() - 1] == b'B');
                        }
                    }
                    b"\x1b" | [0x03] if adding_repo && (whole || key == [0x03]) => {
                        if let Some(Typing::Repo { back, .. }) = self.typing.take() {
                            self.typing = Some(*back);
                        }
                    }
                    b"\x1b" if whole => self.typing = None,
                    [0x03] => self.typing = None,
                    k => {
                        text.key(k);
                    }
                }
                if self.typing.is_none() {
                    self.partial.clear();
                    self.paste = None;
                    self.held.clear();
                    // A capture is over: the rest of the read is no command.
                    if self.capture {
                        break;
                    }
                }
                continue;
            }
            let searching = self.search.typing;
            match self.search.key(key, whole) {
                Searched::No => {}
                // The search ended: the rest of the read would act on rows
                // listed before it narrowed them.
                _ if searching && !self.search.typing => {
                    self.cursor = 0;
                    break;
                }
                Searched::Kept => continue,
                Searched::Changed => {
                    self.cursor = 0;
                    self.armed = None;
                    continue;
                }
            }
            let here = rows.get(self.cursor).map(|(l, i)| (*l, i));
            // A fold's row opens and closes; it's no item to act on.
            if let Some((Lane::Fold, root)) = here
                && matches!(key, b"\r" | b"\n")
            {
                // Its rows change under the cursor: the rest of the read would act on
                // the old ones.
                out.push(Do::Fold(root.id));
                break;
            }
            if key == b"t" && !self.filter.is_work() {
                self.filter = self.filter.next();
                (self.cursor, self.armed) = (0, None);
                // Its rows change, as a fold's do.
                break;
            }
            if key == b"T" && self.filter == Filter::Flow {
                out.push(match here {
                    Some((Lane::Agent, _)) => Do::Say("that agent is on no backlog item".into()),
                    Some((_, item)) => Do::Feature(item.id),
                    None => continue,
                });
                break;
            }
            if key == b"t" && self.filter == Filter::Flow {
                self.tiles = !self.tiles;
                (self.cursor, self.on_tile) = (0, None);
                // Its rows change, as a fold's do.
                out.push(Do::Tiles(self.tiles));
                break;
            }
            // A tile opens the agent on it, however it came to its item.
            if self.filter == Filter::Flow
                && self.tiles
                && matches!(key, b"\r" | b"\n" | b"o")
                && let Some(s) = here.and_then(|(_, i)| on_it(i, sessions))
            {
                out.push(Do::Attach(s));
                continue;
            }
            // Narrow: the first ↩ reads the item, Esc goes back to the list.
            match key {
                b"\x1b" if whole && self.reads() => {
                    self.reading = false;
                    continue;
                }
                b"\r" | b"\n" if self.narrow() && !self.reads() && here.is_some() => {
                    self.reading = true;
                    continue;
                }
                _ => {}
            }
            if key != b"x" {
                self.armed = None;
            }
            if key != b"D" {
                self.discarding = None;
            }
            if key != b"B" {
                self.returning = None;
            }
            if self.early.is_some_and(|(_, k)| key != [k]) {
                self.early = None;
            }
            match key {
                b"k" | b"\x1b[A" | b"\x1bOA" => self.cursor = self.cursor.saturating_sub(1),
                b"j" | b"\x1b[B" | b"\x1bOB" => {
                    self.cursor = (self.cursor + 1).min(rows.len().saturating_sub(1))
                }
                b"g" => self.cursor = 0,
                b"G" => self.cursor = rows.len().saturating_sub(1),
                b"n" => {
                    self.typing = Some(Typing::Add {
                        kind: ItemKind::Bug,
                        text: LineEdit::default(),
                    })
                }
                b"R" | b"X" => out.push(match self.waiting_launch(rows) {
                    Some(o) => Do::AnswerLaunch {
                        project: o.project.clone(),
                        id: o.id,
                        item: o.item,
                        launch: key == b"R",
                    },
                    None => Do::Say("the supervisor offers nothing to start".into()),
                }),
                b"S" => out.push(match self.ship_armed.take() {
                    Some(ids) => Do::ShipMerged(ids),
                    None => Do::CheckMerged,
                }),
                b"q" | b"b" | [0x03] => out.push(Do::Close),
                b"\x1b" if whole => out.push(Do::Close),
                // A held key's presses can come in one read: one move of that many.
                b"<" | b">" => {
                    let more = keys.iter().take_while(|k| **k == key[0]).count();
                    keys = &keys[more..];
                    if here.is_none() {
                        continue;
                    }
                    out.push(self.reorder(rows, key == b"<", more + 1));
                    // The rows change under the cursor, as a fold's do.
                    break;
                }
                _ => {
                    let item = here.filter(|(l, _)| !matches!(l, Lane::Fold | Lane::Agent));
                    let Some((lane, item)) = item else {
                        continue;
                    };
                    out.extend(self.on_item(key, lane, item, sessions, boot));
                }
            }
        }
        match &mut self.typing {
            Some(
                Typing::Add { text, .. }
                | Typing::Note { text, .. }
                | Typing::Changes { text, .. }
                | Typing::Meant { text, .. }
                | Typing::Edit { text, .. }
                | Typing::Repo { text, .. },
            ) => text.insert(&decode(&mut self.partial, &typed)),
            Some(Typing::Launch(form)) => form.model.insert(&decode(&mut self.partial, &typed)),
            None => {}
        }
        // A search or `t` changes the rows: the cursor starts over on the new ones.
        let same = was == (self.tiles, self.search.query.clone());
        self.on_tile = rows
            .get(self.cursor)
            .filter(|_| same)
            .map(crate::tiles::name_of);
        out
    }

    /// Moves the selected item `by` rows up or down its part of the board: a lane, and
    /// of the backlog's the ready ones or the waiting ones, which stay apart.
    fn reorder(&self, rows: &[(Lane, Item)], up: bool, by: usize) -> Do {
        if self.filter.is_work() {
            return Do::Say("the order is changed on the Backlog page".into());
        }
        if !self.search.query.is_empty() {
            return Do::Say("clear the search to move it: esc".into());
        }
        let part = |(l, i): &(Lane, Item)| (*l, *l == Lane::Backlog && !i.blocked_by.is_empty());
        let (lane, item) = &rows[self.cursor];
        let num = item.number;
        match lane {
            Lane::Done => return Do::Say(format!("#{num} is done: the newest are first")),
            Lane::Proposed => return Do::Say("accept it first: a".into()),
            _ => {}
        }
        let mine = part(&rows[self.cursor]);
        let start = rows.iter().position(|r| part(r) == mine).unwrap_or(0);
        let mut rest: Vec<&Item> = rows
            .iter()
            .filter(|r| part(r) == mine)
            .map(|(_, i)| i)
            .collect();
        let from = self.cursor - start;
        let to = match up {
            true => from.saturating_sub(by),
            false => (from + by).min(rest.len() - 1),
        };
        if to == from {
            let end = if up { "first" } else { "last" };
            return Do::Say(format!("#{num} is already {end} here"));
        }
        rest.remove(from);
        let at = match rest.get(to) {
            // The top of what's ready is the top of everything.
            Some(_) if to == 0 && mine == (Lane::Backlog, false) => PlaceAt::Top,
            Some(next) => PlaceAt::Before { id: next.id },
            None => PlaceAt::After {
                id: rest[to - 1].id,
            },
        };
        Do::Place(item.id, at)
    }

    /// The repository a launch offer is about: the selected item's.
    fn scope(&self, rows: &[(Lane, Item)]) -> Option<PathBuf> {
        rows.get(self.cursor).and_then(|(_, i)| i.project.clone())
    }

    fn launch_form(&self, item: &Item) -> LaunchForm {
        LaunchForm {
            reviews: self.features.get(&item.id).map(|&on| (on, on)),
            ..LaunchForm::new(item)
        }
    }

    fn on_item(
        &mut self,
        key: &[u8],
        lane: Lane,
        item: &Item,
        sessions: &[SessionInfo],
        boot: u64,
    ) -> Vec<Do> {
        let id = item.id;
        let num = item.number;
        let live = live(item, sessions, boot).map(|s| s.id);
        let hand_over = taken_only(item, sessions, boot);
        let launchable = item.status == ItemStatus::Open && (live.is_none() || hand_over);
        // One that waits on another starts on the second press (`rows_of` cut
        // `blocked_by` to what's unfinished); a ready one on the first.
        let asks = lane == Lane::Backlog
            && !item.blocked_by.is_empty()
            && item.project.is_some()
            && self.early != key.first().map(|&k| (id, k));
        // Only where the question is on screen.
        if self.shows_detail() {
            if let Some(answer) = meant::press(item, key) {
                return vec![answer];
            }
            if key == b"C" && item.meant_open().is_some() {
                self.typing = meant::no(item);
                return Vec::new();
            }
        }
        let act = match key {
            b"\r" | b"\n" => match live {
                Some(s) if !hand_over => Do::Attach(s),
                _ if item.status == ItemStatus::Proposed => Do::Say("accept it first: a".into()),
                _ if !launchable => {
                    Do::Say(format!("#{num} is {}: o reopens it", item.status.as_str()))
                }
                _ if item.project.is_none() => {
                    Do::Say(format!("#{num} has no folder yet: pick one in the web app"))
                }
                _ if asks => {
                    self.early = Some((id, key[0]));
                    Do::Early { id, key: "↩" }
                }
                // The feature orchestrator's window: it says what reviews cost, first.
                _ if self.features.contains_key(&id) => {
                    let mut form = self.launch_form(item);
                    form.field = Field::Reviews;
                    self.typing = Some(Typing::Launch(form));
                    return Vec::new();
                }
                _ => Do::Launch {
                    id,
                    agent: last_agent(item),
                    model: None,
                    worktree: true,
                },
            },
            b"c" if launchable && asks => {
                self.early = Some((id, b'c'));
                Do::Early { id, key: "c" }
            }
            b"c" if launchable && item.project.is_some() => Do::Launch {
                id,
                agent: "codex",
                model: None,
                worktree: true,
            },
            b"L" if launchable && item.project.is_some() => {
                self.typing = Some(Typing::Launch(self.launch_form(item)));
                return Vec::new();
            }
            b"L" if item.status == ItemStatus::Proposed => Do::Say("accept it first: a".into()),
            b"L" if !launchable && live.is_some() => {
                Do::Say(format!("an agent is on #{num}: ↩ opens it"))
            }
            b"L" if !launchable => {
                Do::Say(format!("#{num} is {}: o reopens it", item.status.as_str()))
            }
            b"L" => Do::Say(format!("#{num} has no folder yet: pick one in the web app")),
            b"a" if Accepts::of(item) == Some(Accepts::Item) => Do::Status(id, ItemStatus::Open),
            b"a" if Accepts::of(item) == Some(Accepts::Intent) => {
                let pieces = self.proposed.borrow();
                intent::settle(item, true, self.draft_shown(), false, pieces.as_ref())
            }
            b"a" if Accepts::of(item) == Some(Accepts::Mockup) => {
                mockup::approve(item, self.mockup_seen(self.shows_detail()))
            }
            b"v" if item.mockup_waiting().is_some() => {
                mockup::view(item, self.mockup_seen(self.shows_detail()))
            }
            b"C" if item.mockup_waiting().is_some() => {
                self.typing = mockup::changes(item);
                return Vec::new();
            }
            b"D" => {
                let armed = self.discarding.take() == Some(id);
                let shown = self.draft_shown();
                if item.intent_draft.is_some() && shown.is_ok() && !armed {
                    self.discarding = Some(id);
                }
                let pieces = self.proposed.borrow();
                intent::settle(item, false, shown, armed, pieces.as_ref())
            }
            b"I" if item.closed() => {
                Do::Say(format!("#{num} is {}: o reopens it", item.status.as_str()))
            }
            b"I" => match intent::its(item, self.proposed.borrow().as_ref()) {
                Ok(pieces) => Do::EditIntent(id, pieces),
                Err(why) => why,
            },
            b"H" => refine::press(item),
            b"\x1b[6~" | b"\x1b[5~" => {
                if let Some(shown) = self.proposed.borrow_mut().as_mut() {
                    // `draw` stops it at the end.
                    shown.top = match key {
                        b"\x1b[6~" => shown.top.saturating_add(10),
                        _ => shown.top.saturating_sub(10),
                    };
                }
                return Vec::new();
            }
            b"s" if item.status == ItemStatus::Open || item.agent_filed() => {
                Do::Status(id, ItemStatus::Shipped)
            }
            b"d" if item.status != ItemStatus::Dropped => Do::Status(id, ItemStatus::Dropped),
            b"B" if item.sessions.is_empty() => Do::Say(format!("#{num} isn't started")),
            b"B" if item.pr.is_some() => {
                Do::Say(format!("#{num} has a pull request: ship or drop it"))
            }
            b"B" if live.is_some() && self.returning != Some(id) => {
                self.returning = Some(id);
                Do::Say(format!("B again stops its agent and returns #{num}"))
            }
            b"B" if matches!(lane, Lane::Done | Lane::Proposed) => {
                Do::Say(format!("#{num} is {}", lane.title()))
            }
            b"B" => {
                self.returning = None;
                Do::Return(id)
            }
            b"K" if item.parent.is_none() => Do::Say(format!("#{num} isn't a piece of a feature")),
            b"K" if item.closed() => {
                Do::Say(format!("#{num} is {}: o reopens it", item.status.as_str()))
            }
            b"K" => Do::Mine(id, !item.kept()),
            b"V" => match self.features.get(&id) {
                Some(on) => Do::Reviews(id, !on),
                None => Do::Say(format!("#{num} isn't a feature with open pieces")),
            },
            b"P" if item.place.is_none() => Do::Say(format!("#{num} is in priority order")),
            b"P" if item.closed() => {
                Do::Say(format!("#{num} is {}: o reopens it", item.status.as_str()))
            }
            b"P" => Do::Place(id, PlaceAt::Priority),
            // Up toward p0, down toward p3; nothing past either end.
            b"+" | b"=" | b"-" if lane != Lane::Done => {
                let at = Priority::ALL.iter().position(|&p| p == item.priority);
                let to = match (key, at) {
                    (b"-", Some(i)) => Priority::ALL.get(i + 1),
                    (_, Some(i)) => i.checked_sub(1).and_then(|i| Priority::ALL.get(i)),
                    (_, None) => None,
                };
                match to {
                    Some(&p) => Do::Edit {
                        id,
                        kind: None,
                        title: None,
                        priority: Some(p),
                        cwd: None,
                    },
                    None => Do::Say(format!("#{num} is already {}", item.priority.as_str())),
                }
            }
            b"o" if lane == Lane::Done => Do::Status(id, ItemStatus::Open),
            b"o" if live.is_some() => Do::Attach(live.unwrap_or_default()),
            b"N" => {
                self.typing = Some(Typing::Note {
                    id,
                    number: item.number,
                    text: LineEdit::default(),
                });
                return Vec::new();
            }
            b"e" => {
                self.typing = Some(Typing::Edit {
                    id,
                    number: item.number,
                    kind: item.kind,
                    project: item.project.clone(),
                    text: LineEdit::new(item.title.clone()),
                    was: (item.title.clone(), item.kind, item.project.clone()),
                });
                return Vec::new();
            }
            b"x" if live.is_some() => Do::Say(format!("an agent is still running on #{num}")),
            b"x" if self.armed == Some(id) => {
                self.armed = None;
                Do::Delete(id)
            }
            b"x" => {
                self.armed = Some(id);
                Do::Say(format!("x again deletes #{num} for good"))
            }
            _ => return Vec::new(),
        };
        vec![act]
    }

    /// The page's keys as it stands: the prompt's while one is open, else the selected
    /// row's, the primary first, then the page's.
    fn shown_keys(
        &self,
        rows: &[(Lane, Item)],
        all: &[Item],
        sessions: &[SessionInfo],
        boot: u64,
        narrow: bool,
    ) -> Keys {
        if let Some(typing) = &self.typing {
            return typing.shown_keys();
        }
        if self.search.typing {
            return self.search.shown_keys();
        }
        let in_flow = self.filter == Filter::Flow;
        let read = narrow && !self.reading;
        let keys = match rows.get(self.cursor) {
            None => Keys::default(),
            Some((Lane::Fold, _)) => Keys::page("On this group").key("↩", "show or hide"),
            Some((Lane::Agent, _)) => Keys::page("On this agent").key("↩", "open"),
            Some((lane, item)) => {
                let on = match lane {
                    Lane::Backlog if item.blocked_by.is_empty() => "ready",
                    Lane::Backlog => "waiting on another",
                    lane => lane.title(),
                };
                let keys = Keys::page(format!("On #{}, {on}", item.number));
                // Narrow, on the list: ↩ reads the item first.
                let keys = keys.key_if(read, "↩", "details");
                self.item_keys(keys, *lane, item, all, sessions, boot, narrow)
            }
        };
        let keys = keys
            .group(match self.filter {
                Filter::Flow => "On Flow",
                Filter::Features => "On Features",
                _ => "On Backlog",
            })
            .key_if(self.reading && narrow, "esc", "back to the list")
            .key("n", "new item")
            .key("/", "search");
        let offers = self.waiting_launch(rows).is_some();
        keys.key_if(offers, "R", "start what the supervisor offers")
            .key_if(offers, "X", "leave it")
            .key_if(!in_flow, "[ ]", "tabs")
            .key_if(!self.filter.is_work(), "t", "the next filter")
            .key_if(in_flow, "t", if self.tiles { "rows" } else { "tiles" })
            .moves()
            .sections()
    }

    /// What acts on `item`, added to `keys`: only what works on it as it is.
    #[allow(clippy::too_many_arguments)]
    fn item_keys(
        &self,
        keys: Keys,
        lane: Lane,
        item: &Item,
        all: &[Item],
        sessions: &[SessionInfo],
        boot: u64,
        narrow: bool,
    ) -> Keys {
        let in_flow = self.filter == Filter::Flow;
        let handed = taken_only(item, sessions, boot);
        let live = live(item, sessions, boot).is_some();
        let open = item.status == ItemStatus::Open;
        let launchable = open && (!live || handed);
        let placed = item.project.is_some();
        let tile = in_flow && self.tiles && on_it(item, sessions).is_some();
        let first = if live && !handed || tile {
            "open"
        } else if in_flow && item.children(all).iter().any(|c| !c.closed()) {
            "start feature orchestrator"
        } else if lane == Lane::Review {
            "relaunch"
        } else {
            "launch"
        };
        // A draft intent or a mockup on screen: its answers come first.
        let shown = !in_flow && (self.reading || !narrow);
        let asks = shown
            .then(|| {
                intent::keys(item, first, item.draft_pieces(all).len())
                    .map(Vec::from)
                    .or_else(|| mockup::keys(item, self.mockup_seen(shown), first))
                    .or_else(|| meant::keys(item))
            })
            .flatten();
        let keys = keys
            .keys(asks.unwrap_or_default())
            .key_if(Accepts::of(item) == Some(Accepts::Item), "a", "accept")
            .key_if(lane == Lane::Done, "o", "reopen")
            .key_if(live || launchable && placed, "↩", first)
            .key_if(launchable && placed, "L", "launch with…")
            .key_if(handed, "o", "open its session")
            .key_if(
                lane == Lane::Backlog && placed,
                "H",
                crate::refine::word(item),
            )
            .key("e", "edit")
            .key_if(!item.closed(), "I", "edit its intent")
            .key("N", "note")
            .key_if(open || item.agent_filed(), "s", "ship");
        let keys = match reviewed(item, all, self.reviews_on) {
            Some(true) => keys.key("V", "PR reviews off"),
            Some(false) => keys.key("V", "PR reviews on"),
            None => keys,
        };
        let piece = item.parent.is_some() && !item.closed();
        let keep = match item.kept() {
            true => "hand it to the orchestrator",
            false => "keep it for yourself",
        };
        let returns = !item.sessions.is_empty()
            && item.pr.is_none()
            && !matches!(lane, Lane::Done | Lane::Proposed);
        let moves = !self.filter.is_work() && !matches!(lane, Lane::Done | Lane::Proposed);
        keys.key_if(in_flow, "T", "its feature")
            .key_if(piece, "K", keep)
            .key_if(returns, "B", "return to the backlog")
            .key_if(lane != Lane::Done, "+ -", "priority")
            .key_if(moves, "< >", "move up · down")
            .key_if(
                item.place.is_some() && !item.closed(),
                "P",
                "back in priority order",
            )
            .key_if(item.status != ItemStatus::Dropped, "d", "drop")
            .key_if(!live, "x", "delete")
            .key_if(lane == Lane::Done, "S", "ship merged")
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(
        &self,
        frame: &mut ratatui::Frame,
        rows: &[(Lane, Item)],
        all: &[Item],
        sessions: &[SessionInfo],
        boot: u64,
        now: u64,
        t: &Theme,
    ) {
        let area = frame.area();
        // Nearly the whole screen, a margin around it so it reads as over what's under.
        let rect = match self.under_tabs.get() {
            true => crate::tabbed_rect(area),
            false => crate::section_rect(area),
        };
        frame.render_widget(Clear, rect);
        self.hits.clear();
        self.names.borrow_mut().clear();
        let here = rows.get(self.cursor);
        // Flow is one pane at any width: its rows have no detail to read first.
        let in_flow = self.filter == Filter::Flow;
        let as_tiles = in_flow && self.tiles;
        let narrow = rect.width.saturating_sub(2) < 100 && !in_flow;
        let keys = self.shown_keys(rows, all, sessions, boot, narrow);
        let footer = crate::keysheet::footer(&keys, rect, t);
        let open = rows
            .iter()
            .filter(|(l, _)| !matches!(l, Lane::Done | Lane::Fold | Lane::Agent))
            .count();
        // The folder most rows are for: the title names it, so they don't. Flow and
        // Features draw their own rows.
        let usual = match self.filter.is_work() {
            true => None,
            false => crate::usual(rows.iter().map(|(_, i)| folder(i))),
        };
        let mostly = usual.as_ref().map(|name| {
            let all = rows.iter().all(|(_, i)| folder(i) == *name);
            format!("· {} {name} ", if all { "in" } else { "mostly" })
        });
        // The page's name where no tab says it; Features' tab does.
        let name = match (self.filter, self.under_tabs.get()) {
            (Filter::Flow, _) => " Flow ",
            (_, true) => " ",
            (Filter::Features, false) => " Features ",
            (_, false) => " Backlog ",
        };
        // The Board's filter: every stop, or the one it's on where there's no room.
        let stops: Vec<Span> = Filter::ALL
            .iter()
            .flat_map(|f| {
                let said = match *f == self.filter {
                    true => f.label().fg(t.accent).bold(),
                    false => f.label().fg(t.dim()),
                };
                [said, " · ".fg(t.muted)]
            })
            .take(2 * Filter::ALL.len() - 1)
            .chain(["  t".fg(t.accent).bold(), "    ".into()])
            .collect();
        let stop: Vec<Span> = vec![self.filter.label().fg(t.accent).bold(), " ".into()];
        let (stops, stop) = match self.filter.is_work() {
            true => (vec![], vec![]),
            false => (stops, stop),
        };
        let wide = |spans: &[Span]| spans.iter().map(Span::width).sum::<usize>();
        let rest =
            name.len() + format!("{open} open ").len() + mostly.as_ref().map_or(0, |m| m.width());
        let offers = self.waiting_launch(rows).map(|o| {
            let repo = crate::base_name(&o.project);
            let (n, name) = (o.number, crate::fit(&repo, 16));
            // Held for the quota (backlog #306): R still starts it.
            let (ready, anyway) = match &o.held {
                Some(_) => ("held", " anyway"),
                None => ("ready", ""),
            };
            let whole = match &o.held {
                Some(h) => format!(
                    " {name}#{n} {}: R starts it anyway, X leaves it ",
                    crate::held_line(h)
                ),
                None => format!(" {name}#{n} ready: R starts it, X leaves it "),
            };
            let short = format!(
                " {}#{n} {ready}: R starts{anyway}, X leaves ",
                crate::fit(&repo, 10)
            );
            [whole, short]
        });
        // Where they don't all fit, the offer is said shorter, then the filter: only the
        // offer names its two keys.
        let fits =
            |stops: &[Span], offer: &str| wide(stops) + rest + offer.width() < rect.width as usize;
        let (stops, offer) = match offers {
            None if fits(&stops, "") => (stops, None),
            None => (stop, None),
            Some([whole, _]) if fits(&stops, &whole) => (stops, Some(whole)),
            Some([_, short]) if fits(&stops, &short) => (stops, Some(short)),
            Some([whole, _]) if fits(&stop, &whole) => (stop, Some(whole)),
            Some([_, short]) => (stop, Some(short)),
        };
        let block = crate::section_block(t)
            .title(Line::from(
                [
                    vec![name.fg(t.fg).bold()],
                    stops,
                    vec![format!("{open} open ").fg(t.muted)],
                    mostly.map_or(vec![], |m| vec![m.fg(t.muted)]),
                    offer.map_or(vec![], |o| vec![o.fg(t.accent).bold()]),
                ]
                .concat(),
            ))
            .title_bottom(footer.left_aligned());
        let inner = block.inner(rect);
        frame.render_widget(block, rect);

        // The widths every section shares (spec: Layout by width); under 100
        // columns one pane, the list or the item read on its own.
        self.cols.set(inner.width);
        let (list, detail) = if in_flow {
            // Not even measured: `list_and_detail` draws the rule between the two.
            (inner, None)
        } else {
            match crate::list_and_detail(frame, inner, t) {
                (list, Some(detail)) => (list, Some(detail)),
                (_, None) if self.reading && here.is_some() => (Rect::default(), Some(inner)),
                (list, None) => (list, None),
            }
        };
        let prompt = self.typing.as_ref();
        let prompt = prompt.filter(|t| !matches!(t, Typing::Launch(_)));
        // What should change is written under what it's about (#734). Any prompt is, where
        // the item is all there is on screen.
        let (detail, under) = match (detail, prompt) {
            (Some(detail), Some(typing))
                if list.is_empty()
                    || matches!(typing, Typing::Changes { .. } | Typing::Meant { .. }) =>
            {
                let [detail, under] =
                    Layout::vertical([Constraint::Fill(1), Constraint::Length(3)]).areas(detail);
                (Some(detail), Some((under, typing)))
            }
            (detail, _) => (detail, None),
        };

        // Under the tiles, the selected one in words.
        let (list, words) = match as_tiles && here.is_some() && list.height > 3 {
            true => {
                let [list, _, words] = Layout::vertical([
                    Constraint::Fill(1),
                    Constraint::Length(1),
                    Constraint::Length(1),
                ])
                .areas(list);
                (list, Some(words))
            }
            false => (list, None),
        };

        // The list, with a heading over each lane; rows slide to keep the cursor in view.
        let mut lines: Vec<Line> = Vec::new();
        if self.search.shown() {
            lines.push(self.search.line(t));
        }
        let mut cursor_line = 0;
        let mut last = None;
        let mut clickable = Vec::new();
        let trees = self.filter == Filter::Features;
        // Worked out once a draw: every row asks.
        let feats = valkyrie_proto::features(all);
        let seen = seen(all, sessions, boot, &self.flags);
        let mut places = Vec::new();
        // Flow's feature names: line, first column, width and root.
        let mut names: Vec<(usize, u16, u16, u32)> = Vec::new();
        if as_tiles {
            let groups = self.tile_groups(all, sessions, boot);
            let drawn = crate::tiles::draw(&groups, self.cursor, list.width, now, t);
            let above = lines.len();
            cursor_line = above + drawn.cursor_line;
            places.extend(drawn.places.iter().map(|&(line, x, w, row)| {
                (above + line, x, w, row as isize - self.cursor as isize)
            }));
            names.extend(
                drawn
                    .names
                    .iter()
                    .map(|&(l, x, w, id)| (above + l, x, w, id)),
            );
            lines.extend(drawn.lines);
            let here = groups.iter().flat_map(|g| &g.tiles).nth(self.cursor);
            if let (Some(tile), Some(words)) = (here, words) {
                frame.render_widget(crate::tiles::said(tile, now, words.width, t), words);
            }
        } else if in_flow {
            let panels = self.panels(all, sessions, boot);
            let drawn = crate::flow::draw(&panels, self.cursor, list.width, now, t);
            let above = lines.len();
            names.extend(
                drawn
                    .names
                    .iter()
                    .map(|&(l, x, w, id)| (above + l, x, w, id)),
            );
            cursor_line = above + drawn.cursor_line;
            clickable.extend(
                drawn
                    .rows
                    .iter()
                    .map(|&(at, row)| (above + at, row as isize - self.cursor as isize)),
            );
            lines.extend(drawn.lines);
        }
        if trees {
            let seen = crate::features::Seen {
                all,
                sessions,
                boot,
                flags: &self.flags,
                now,
                t,
            };
            let drawn = crate::features::draw(rows, self.cursor, list.width, &seen);
            let above = lines.len();
            cursor_line = above + drawn.cursor_line;
            clickable.extend(
                drawn
                    .rows
                    .iter()
                    .map(|&(at, row)| (above + at, row as isize - self.cursor as isize)),
            );
            lines.extend(drawn.lines);
        }
        for (i, (lane, item)) in rows.iter().enumerate().filter(|_| !in_flow && !trees) {
            // The backlog in two: what's ready, then what waits on another (#578).
            let waits = *lane == Lane::Backlog && !item.blocked_by.is_empty();
            if last != Some((*lane, waits)) {
                if last.is_some() {
                    lines.push(Line::default());
                }
                let n = rows
                    .iter()
                    .filter(|(l, i)| {
                        l == lane && (*l != Lane::Backlog || waits != i.blocked_by.is_empty())
                    })
                    .count();
                let title = match (lane, waits) {
                    (Lane::Backlog, true) => "waiting on another",
                    (Lane::Backlog, false) => "ready",
                    _ => lane.title(),
                };
                lines.push(Line::from(vec![
                    format!(" {title} ").fg(t.dim()).bold(),
                    format!("{n}").fg(t.muted),
                ]));
                last = Some((*lane, waits));
            }
            if i == self.cursor {
                cursor_line = lines.len();
            }
            clickable.push((lines.len(), i as isize - self.cursor as isize));
            // `after #4` says it already when #4 is the one to start.
            let hint = first_to_start(item, all, sessions, boot)
                .filter(|(l, first)| {
                    waits && (*l != Lane::Backlog || item.blocked_by != [first.id])
                })
                .map(|first| first_says(item, first, all))
                .or_else(|| match item.held().filter(|_| *lane == Lane::Backlog)? {
                    Held::Refining => Some("being refined".into()),
                    Held::Draft => Some("draft intent waits".into()),
                    Held::Change => Some("intent change waits".into()),
                })
                .or_else(|| Some(format!("with #{}'s draft", item.comes_with(all)?.number)));
            let at = stands(item, &seen);
            lines.push(item_line(
                item,
                *lane,
                &state_word(item, *lane, all, at.as_ref()),
                state_color(item, *lane, at.as_ref(), t),
                &group_tag(item, &feats),
                hint.as_deref().unwrap_or(""),
                usual.as_deref(),
                i == self.cursor,
                list.width,
                t,
            ));
        }
        if rows.is_empty() {
            lines.push(Line::default());
            let none = if self.search.query.is_empty() {
                let none = match as_tiles {
                    true => "no agents at work: each one you start shows here as a tile",
                    false => self.filter.none(),
                };
                format!("  {none}")
            } else {
                format!("  nothing matches “{}”: esc clears it", self.search.query)
            };
            lines.push(Line::from(fit(&none, list.width as usize).fg(t.muted)));
        }
        if let Some(typing) = prompt.filter(|_| under.is_none()) {
            lines.push(Line::default());
            lines.push(typing_line(typing, list.width as usize, t));
            cursor_line = lines.len() - 1;
        }
        let room = list.height.max(1) as usize;
        let top = cursor_line.saturating_sub(room.saturating_sub(2));
        // While a prompt or the search takes text, a click is no move.
        if self.typing.is_none() && !self.search.typing {
            self.hits.record(list, top, &clickable);
            self.hits.record_places(list, top, &places);
            let seen = names.iter().filter_map(|&(line, x, w, id)| {
                let y = line
                    .checked_sub(top)
                    .filter(|y| *y < list.height as usize)?;
                Some((Rect::new(list.x + x, list.y + y as u16, w, 1), id))
            });
            self.names.borrow_mut().extend(seen);
        }
        frame.render_widget(Paragraph::new(lines).scroll((top as u16, 0)), list);

        if let (Some((Lane::Fold, root)), Some(detail)) = (here, detail) {
            let pane = Block::new().padding(ratatui::widgets::Padding::horizontal(1));
            let text = crate::features::fold_lines(root.id, all, t);
            frame.render_widget(
                Paragraph::new(text).block(pane).wrap(Wrap { trim: false }),
                detail,
            );
        } else if let (Some((lane, item)), Some(detail)) = (here, detail) {
            let facts = self
                .facts
                .as_ref()
                .filter(|(id, updated, _)| *id == item.id && *updated == item.updated)
                .and_then(|(_, _, f)| f.as_ref());
            // The Features tab says what it waits on; the board, the chain below.
            let at = stands(item, &seen);
            let (said, blocked) = if trees && at.is_none() {
                (None, tags(item, &item.blocked_by, all))
            } else {
                let word = state_word(item, *lane, all, at.as_ref());
                (Some(word), Vec::new())
            };
            let mut text = detail_lines(
                item,
                *lane,
                said.as_deref(),
                !trees,
                live(item, sessions, boot),
                facts,
                &blocked,
                now,
                t,
            );
            let at =
                text.len() - tail_lines(item, now, t).len() - intent::lines(item, now, t).len();
            let writes = matches!(self.typing, Some(Typing::Meant { .. }));
            text.splice(at..at, meant::lines(item, all, writes, now, t));
            let pieces = all.iter().any(|i| i.parent == Some(item.id));
            let mut steps = mockup::lines(item, self.mockup_seen(true), now, t);
            steps.extend(crate::work_steps::lines(
                item,
                pieces,
                self.steps.as_ref(),
                now,
                t,
            ));
            let step_lines = steps.len();
            let at = text.len() - note_lines(item, now, t).len();
            text.splice(at..at, steps);
            // Its feature, under the title and state lines: drawn whole unless
            // the Features list already shows it (an item is drawn once).
            // Nor when all it has are proposals, in full under its draft.
            let proposed = item.draft_pieces(all).len();
            let shown = trees && feats.iter().any(|f| f.contains(item.id) && !f.finished())
                || proposed > 0 && proposed == item.children(all).len();
            let group = if shown {
                Vec::new()
            } else {
                feature_lines(item, &feats, &seen, t)
            };
            let at = text.len().min(2);
            text.splice(at..at, group);
            if !trees {
                text.splice(at..at, chain_lines(item, *lane, all, sessions, boot, t));
            }
            if *lane == Lane::Backlog {
                text.splice(at..at, refine::lines(item, self.typing.is_some(), now, t));
            }
            let pieces = refine::piece_lines(item, all, t);
            let has_pieces = !pieces.is_empty();
            if has_pieces {
                // Under the draft they came with, over an intent accepted before it.
                let accepted = Item {
                    intent_draft: None,
                    refining: None,
                    ship_due: false,
                    meant: None,
                    lands: None,
                    not_meant: None,
                    ..item.clone()
                };
                let below = tail_lines(item, now, t).len()
                    + step_lines
                    + intent::lines(&accepted, now, t).len();
                let at = text.len() - below;
                text.splice(at..at, pieces);
            }
            let intent_end = text.len() - tail_lines(item, now, t).len() - step_lines;
            let steps_end = text.len() - note_lines(item, now, t).len();
            let more = intent::cut_off(item, &text[..steps_end], intent_end, step_lines, detail);
            self.cut.set(more.is_some());
            let mut top = 0;
            let mut more = more;
            {
                let mut proposed = self.proposed.borrow_mut();
                let mut shown = refine::Shown::of(item, all, proposed.take());
                if has_pieces {
                    let last = refine::last_top(&text[..steps_end], detail);
                    top = shown.scrolled(last, detail.height);
                    // The row that says so is over the last line it hides.
                    more = (top < last).then(|| "pgdn goes on".to_owned());
                }
                *proposed = Some(shown);
            }
            // A column's width from the rule `list_and_detail` drew.
            let pane = Block::new().padding(ratatui::widgets::Padding::horizontal(1));
            frame.render_widget(
                Paragraph::new(text)
                    .block(pane)
                    .wrap(Wrap { trim: false })
                    .scroll((top, 0)),
                detail,
            );
            if let Some(what) = more {
                intent::draw_more(frame, detail, &what, t);
            }
        }
        if let Some((under, typing)) = under {
            let pane = Block::new().padding(ratatui::widgets::Padding::horizontal(1));
            let width = under.width.saturating_sub(2) as usize;
            let mut lines = vec![Line::default()];
            lines.extend(match typing {
                Typing::Changes { number, text, .. } | Typing::Meant { number, text, .. } => {
                    let label = match typing {
                        Typing::Meant { .. } => format!(" What's different on #{number}"),
                        _ => format!(" What should change on #{number}"),
                    };
                    let mut typed = vec![" ".into()];
                    typed.extend(text.spans(width.saturating_sub(2), t));
                    vec![Line::from(label.fg(t.accent).bold()), Line::from(typed)]
                }
                other => vec![typing_line(other, width, t)],
            });
            frame.render_widget(Paragraph::new(lines).block(pane), under);
        }
        if let Some(Typing::Launch(form)) = &self.typing {
            let waits = all
                .iter()
                .find(|i| i.id == form.id)
                .filter(|i| lane(i, all, sessions, boot) == Lane::Backlog)
                .and_then(|i| waits_says(i, all, sessions, boot));
            launch_window(frame, rect, form, waits.as_deref(), t);
        }
    }

    /// The launch offer to show: the selected item's repository's, else the
    /// first.
    fn waiting_launch(&self, rows: &[(Lane, Item)]) -> Option<&LaunchOffer> {
        let scope = self.scope(rows);
        self.launches
            .iter()
            .find(|o| Some(&o.project) == scope.as_ref())
            .or(self.launches.first())
    }
}

/// `L`'s window, over the middle of the page: a row per field, the one being
/// changed marked, and a line on what it does.
fn launch_window(
    frame: &mut ratatui::Frame,
    over: Rect,
    form: &LaunchForm,
    waits: Option<&str>,
    t: &Theme,
) {
    crate::dim(frame, over, t);
    let fields = form.fields();
    let width = over.width.saturating_sub(4).min(56);
    let height = (fields.len() as u16 + 4 + u16::from(waits.is_some())).min(over.height);
    let rect = Rect::new(
        over.x + (over.width - width) / 2,
        over.y + over.height.saturating_sub(height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, rect);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(style::Style::new().fg(t.accent))
        .title(format!(" Launch #{} ", form.number).fg(t.fg).bold())
        .style(style::Style::new().bg(t.panel).fg(t.fg));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let room = inner.width.saturating_sub(12) as usize;
    let mut lines: Vec<Line> = fields
        .iter()
        .map(|field| {
            let here = *field == form.field;
            let name = match field {
                Field::Agent => "agent",
                Field::Model => "model",
                Field::Worktree => "worktree",
                Field::Reviews => "reviews",
            };
            let mark = if here { "›" } else { " " };
            let label = format!(" {mark} {name:<9}");
            let mut spans = vec![if here {
                label.fg(t.accent).bold()
            } else {
                label.fg(t.muted)
            }];
            match field {
                Field::Agent => spans.extend(valkyrie_proto::agent::BRIEFED.iter().map(|&a| {
                    if a == form.agent {
                        format!("● {a}  ").fg(t.fg).bold()
                    } else {
                        format!("○ {a}  ").fg(t.muted)
                    }
                })),
                Field::Model if here => spans.extend(form.model.spans(room, t)),
                Field::Model if form.model.text().trim().is_empty() => {
                    spans.push("default".fg(t.muted))
                }
                Field::Model => spans.push(form.model.text().to_owned().fg(t.fg)),
                Field::Worktree => spans.push(
                    if form.worktree {
                        "its own"
                    } else {
                        "the repository itself"
                    }
                    .fg(t.fg),
                ),
                Field::Reviews => spans.push(
                    match form.reviews {
                        Some((true, _)) => "on: a second agent checks each PR",
                        _ => "off",
                    }
                    .fg(t.fg),
                ),
            }
            Line::from(spans)
        })
        .collect();
    lines.push(Line::default());
    let note = match form.field {
        Field::Model if form.agent == "claude" => "empty is the default; tab: opus, sonnet, haiku",
        Field::Model if form.agent == "pi" => "as pi names it (provider/id); empty is its default",
        Field::Model if form.agent == "copilot" => "as copilot names it; empty is auto",
        Field::Model => "as codex names it; empty is its default",
        Field::Reviews => "a second agent on each PR: uses more quota",
        _ if !form.fresh => "goes back to its earlier checkout",
        Field::Agent => "the model follows the agent",
        Field::Worktree => "a new worktree on its branch, or none",
    };
    lines.push(Line::from(format!("   {note}").fg(t.muted)));
    if let Some(waits) = waits {
        let says = format!("   {waits}; ↩ starts it anyway");
        lines.push(Line::from(fit(&says, inner.width as usize).fg(t.fg)));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

/// What `S`'s answer was, for how to word it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Said {
    /// Really shipped.
    Shipped,
    /// Found merged, the page waiting on a second `S`.
    Confirm,
    /// Found merged, with the page closed meanwhile: nothing waits.
    Found,
}

/// What to do with `S`'s answer: the ids to arm the page with, if any, and the
/// line to say. Worded from what was asked (`asking`, a dry run), never from
/// whether the page is still open; only an open page is armed.
pub(crate) fn answer(
    asking: bool,
    page_open: bool,
    shipped: &[ShippedItem],
    kept: &[KeptItem],
    unfetched: usize,
) -> (Option<Vec<u32>>, String) {
    let said = match (asking, page_open) {
        (false, _) => Said::Shipped,
        (true, true) => Said::Confirm,
        (true, false) => Said::Found,
    };
    let arm = (said == Said::Confirm && !shipped.is_empty())
        .then(|| shipped.iter().map(|s| s.id).collect());
    (arm, shipped_summary(shipped, kept, unfetched, said))
}

/// `S`'s one line: `ship #1 fix/a, #4 fix/b (take), #6 fix/c (take, agent-filed)?
/// S again; 2 not merged; #9 branch fix/x not found`, then `shipped #1 #4`. A
/// branch a take set is marked, since an agent chose it, and an item an agent
/// filed that the user hasn't accepted, since shipping it accepts it. `unfetched` repositories were judged as last fetched.
pub(crate) fn shipped_summary(
    shipped: &[ShippedItem],
    kept: &[KeptItem],
    unfetched: usize,
    said: Said,
) -> String {
    let ids: Vec<String> = shipped.iter().map(|s| format!("#{}", s.number)).collect();
    let branches: Vec<String> = shipped
        .iter()
        .map(|s| {
            let marks: Vec<&str> = [(s.branch_taken, "take"), (s.filed, "agent-filed")]
                .into_iter()
                .filter_map(|(on, mark)| on.then_some(mark))
                .collect();
            match marks.is_empty() {
                true => format!("#{} {}", s.number, s.branch),
                false => format!("#{} {} ({})", s.number, s.branch, marks.join(", ")),
            }
        })
        .collect();
    let mut parts = vec![match (shipped, said) {
        ([], Said::Shipped) => "nothing shipped".to_owned(),
        ([], _) => "nothing merged to ship".to_owned(),
        (_, Said::Confirm) => format!("ship {}? S again", branches.join(", ")),
        (_, Said::Found) => format!("merged: {} (b, then S S to ship)", branches.join(", ")),
        (_, Said::Shipped) => format!("shipped {}", ids.join(" ")),
    }];
    let not_merged = kept.iter().filter(|k| k.why == "not merged").count();
    if not_merged > 0 {
        parts.push(format!("{not_merged} not merged"));
    }
    for k in kept.iter().filter(|k| k.why != "not merged") {
        parts.push(format!("#{} {}", k.number, k.why));
    }
    if unfetched > 0 {
        parts.push(format!("{unfetched} not fetched, judged as last fetched"));
    }
    parts.join("; ")
}

/// ` ↳#3` for an item of the feature #3 heads, ` 2/5` on that feature's root
/// with two of its five items shipped or dropped (backlog #235, #408), else
/// nothing.
fn group_tag(item: &Item, feats: &[Feature]) -> String {
    let Some(f) = feats.iter().find(|f| f.contains(item.id)) else {
        return String::new();
    };
    if f.root.id != item.id {
        return format!(" ↳#{}", f.root.number);
    }
    let (done, of) = f.progress();
    format!(" {done}/{of}")
}

/// The detail pane's say on `item`'s feature (backlog #408): how far it is and
/// what's next, then its whole tree, each item with where it stands, `item`
/// marked.
fn feature_lines(item: &Item, feats: &[Feature], seen: &Seen, t: &Theme) -> Vec<Line<'static>> {
    let Some(f) = feats.iter().find(|f| f.contains(item.id)) else {
        return Vec::new();
    };
    let (done, of) = f.progress();
    let next = f.next(seen.items);
    let mut head = format!(" feature {done}/{of} done");
    if let Some(n) = next {
        head.push_str(&format!(" · next #{}", n.number));
    }
    let mut out = vec![Line::from(head.fg(t.accent).bold())];
    for (depth, i) in &f.nodes {
        let (word, color) = work_state(i, seen, t);
        let mark = if i.id == item.id { "›" } else { " " };
        let fg = if i.closed() { t.muted } else { t.fg };
        out.push(Line::from(vec![
            format!(" {mark} {}#{} ", "  ".repeat(*depth), i.number).fg(t.muted),
            i.title.clone().fg(fg),
            format!(" {word}").fg(color),
            if i.kept() { " · yours" } else { "" }.fg(t.muted),
        ]));
    }
    out
}

/// What people call the items `ids` name, seen from `item` (decision #73): `#3`
/// for one in its repository, `repo#3` for one in another, `#id` for one gone.
fn tags(item: &Item, ids: &[u32], all: &[Item]) -> Vec<String> {
    ids.iter().map(|&id| tag(item, id, all)).collect()
}

fn tag(item: &Item, id: u32, all: &[Item]) -> String {
    match all.iter().find(|i| i.id == id) {
        Some(i) if i.project == item.project => format!("#{}", i.number),
        Some(i) => {
            let repo = i
                .project
                .as_deref()
                .and_then(|p| p.file_name())
                .map_or("no-folder".into(), |n| n.to_string_lossy().into_owned());
            format!("{repo}#{}", i.number)
        }
        None => format!("#{id}"),
    }
}

/// The columns of a row's state: `PR #1234 open`, and a space.
const STATE: usize = 14;
/// The least of a title a row keeps to say what to start first.
const TITLE_MIN: usize = 16;

/// The folder an item is for, by name.
fn folder(item: &Item) -> String {
    item.project
        .as_ref()
        .and_then(|p| p.file_name())
        .map_or("no folder".into(), |n| n.to_string_lossy().into_owned())
}

/// Whether the heading over `lane`'s rows says `state` already (#686).
fn heading_says(lane: Lane, state: &str) -> bool {
    state == lane.title()
        || matches!(
            (lane, state),
            (Lane::Review, "to review") | (Lane::Backlog, "ready")
        )
}

/// `state`: where it stands, as `state_word` and `state_color` have it, left out where the heading says
/// it. `usual`: the folder the page's title names, so the row doesn't. `hint`: what to start first, said
/// where the title keeps `TITLE_MIN` columns, without the folder if it must.
#[allow(clippy::too_many_arguments)]
fn item_line(
    item: &Item,
    lane: Lane,
    state: &str,
    color: style::Color,
    group: &str,
    hint: &str,
    usual: Option<&str>,
    selected: bool,
    width: u16,
    t: &Theme,
) -> Line<'static> {
    let folder = folder(item);
    let head = format!(" #{:<4}", item.number);
    let prio = format!("{:<3}", item.priority.as_str());
    let kind = format!("{:<8}", item.kind.as_str());
    // One nobody accepted says so whatever its lane: an agent's own filed work
    // runs and goes to review before the user accepts it (#435).
    let (state, state_fg) = if item.status == ItemStatus::Proposed {
        (Lane::Proposed.title(), Lane::Proposed.color(t))
    } else {
        (state, color)
    };
    let state = match heading_says(lane, state) {
        true => String::new(),
        false => format!("  {}", fit(state, STATE)),
    };
    let mut folder = match usual == Some(folder.as_str()) {
        true => String::new(),
        false => format!("  {}", fit(&folder, 16)),
    };
    let mut hint = match hint {
        "" => String::new(),
        hint => format!("  {hint}"),
    };
    let yours = if item.kept() { " yours" } else { "" };
    let fixed = head.len()
        + prio.len()
        + kind.len()
        + state.chars().count()
        + group.chars().count()
        + yours.len()
        + 1;
    let room = |hint: &str, folder: &str| {
        (width as usize).saturating_sub(fixed + hint.chars().count() + folder.chars().count())
    };
    if !hint.is_empty() && room(&hint, &folder) < TITLE_MIN {
        if room(&hint, "") >= TITLE_MIN {
            folder.clear();
        } else {
            hint.clear();
        }
    }
    if room(&hint, &folder) == 0 {
        folder.clear();
    }
    let room = room(&hint, &folder);
    let title_fg = match lane {
        Lane::Done => t.muted,
        Lane::Backlog if !item.blocked_by.is_empty() => t.secondary(),
        _ => t.fg,
    };
    let mut line = Line::from(vec![
        head.fg(t.muted),
        prio.fg(t.muted),
        kind.fg(t.muted),
        // Padded, so what follows lines up at the right.
        format!("{:<room$}", fit(&item.title, room)).fg(title_fg),
        group.to_owned().fg(t.accent),
        yours.fg(t.fg),
        state.fg(state_fg),
        hint.fg(t.secondary()),
        folder.fg(t.muted),
    ]);
    if selected {
        let pad = (width as usize).saturating_sub(line.width());
        line.spans.push(" ".repeat(pad).into());
        line = t
            .lift_faint(line)
            .style(style::Style::new().bg(t.selection));
    }
    line
}

fn typing_line(typing: &Typing, width: usize, t: &Theme) -> Line<'static> {
    // Kinds are words, not colors: the label is the accent, as any prompt's.
    let (label, color, text) = match typing {
        Typing::Add { kind, text } => (format!(" new {} ", kind.as_str()), t.accent, text),
        Typing::Note { number, text, .. } => (format!(" note on #{number} "), t.accent, text),
        Typing::Changes { number, text, .. } => {
            let label = format!(" what should change on #{number} ");
            (label, t.accent, text)
        }
        Typing::Meant { number, text, .. } => {
            (format!(" what's different on #{number} "), t.accent, text)
        }
        Typing::Edit {
            number,
            kind,
            project,
            text,
            was,
            ..
        } => (
            match project.as_ref().filter(|p| Some(*p) != was.2.as_ref()) {
                Some(p) => format!(
                    " #{number} {} → {} ",
                    kind.as_str(),
                    p.file_name().map_or_else(
                        || p.display().to_string(),
                        |n| n.to_string_lossy().into_owned()
                    )
                ),
                None => format!(" #{number} {} ", kind.as_str()),
            },
            t.accent,
            text,
        ),
        Typing::Launch(form) => (format!(" #{} model ", form.number), t.accent, &form.model),
        Typing::Repo { text, .. } => (" add repo, path ".to_owned(), t.accent, text),
    };
    let room = width.saturating_sub(label.chars().count() + 1);
    let mut spans = vec![label.fg(color).bold(), " ".into()];
    spans.extend(text.spans(room, t));
    Line::from(spans)
}

/// The selected item in full: its state (`said`, or its lane's name), body, facts and
/// notes. `board`: it's read on the board, not in Features or Flow.
#[allow(clippy::too_many_arguments)]
fn detail_lines(
    item: &Item,
    lane: Lane,
    said: Option<&str>,
    board: bool,
    live: Option<&SessionInfo>,
    facts: Option<&ItemFacts>,
    blocked: &[String],
    now: u64,
    t: &Theme,
) -> Vec<Line<'static>> {
    let word = said.unwrap_or(lane.title());
    let mut out = vec![
        Line::from(vec![
            format!(" #{} ", item.number).fg(t.muted),
            item.title.clone().fg(t.fg).bold(),
        ]),
        Line::from(vec![
            format!(" {word} ").fg(t.dim()).bold(),
            match (
                lane == Lane::Review && item.pr.is_some() && !word.starts_with("PR "),
                item.pr_closed,
            ) {
                (true, true) => "· PR closed ".fg(t.muted),
                (true, false) => "· PR open ".fg(t.muted),
                (false, _) => match &item.stopped {
                    Some(why) if live.is_none() && lane == Lane::Review && item.pr.is_none() => {
                        format!("· {why} ").fg(t.muted)
                    }
                    _ => "".into(),
                },
            },
            format!("· {} ", item.priority.as_str()).fg(t.muted),
            match live {
                Some(s) => format!(
                    "· tab {} {} ",
                    s.id,
                    crate::theme::stand_word(s.stands(), s.status.state)
                )
                .fg(t.muted),
                None => "".into(),
            },
            item.branch
                .clone()
                .map_or("".into(), |b| format!("· {b}").fg(t.muted)),
        ]),
    ];
    if lane == Lane::Proposed {
        out.push(Line::from(
            format!(" by {}, waiting on you", item.by).fg(t.accent),
        ));
    } else if item.agent_filed() {
        out.push(Line::from(
            format!(" agent-filed by {}, not accepted yet: a", item.by).fg(t.accent),
        ));
    } else if let Some(d) = item.via_plan {
        out.push(Line::from(
            format!(" by {}, accepted via plan (doc {d})", item.by).fg(t.muted),
        ));
    }
    if item.kept() {
        out.push(Line::from(
            " yours, its PR gets no separate review: K hands it back".fg(t.fg),
        ));
    } else if item.parent.is_some() && !item.closed() {
        out.push(Line::from(
            " K keeps it for yourself, with no separate review of its PR".fg(t.muted),
        ));
    }
    // Not in Features or Flow: the order is the board's.
    if board && item.place.is_some() && !item.closed() {
        out.push(Line::from(
            " placed by you: P puts it back in priority order".fg(t.muted),
        ));
    }
    if !blocked.is_empty() {
        out.push(Line::from(
            format!(" after {}, not finished yet", blocked.join(", ")).fg(t.muted),
        ));
    }
    if let Some(pr) = &item.pr {
        out.push(Line::from(format!(" pr: {pr}").fg(t.muted)));
    }
    if let Some(l) = item.launch.as_ref().filter(|l| !l.model.is_empty()) {
        out.push(Line::from(
            format!(" launches {} on {}", l.agent, l.model).fg(t.muted),
        ));
    }
    if let Some(f) = facts {
        let mut parts = vec![match f.ahead {
            1 => "1 commit".to_owned(),
            n => format!("{n} commits"),
        }];
        if !f.diff.is_empty() {
            parts.push(f.diff.clone());
        }
        if f.dirty > 0 {
            parts.push(format!("{} not committed", f.dirty));
        }
        out.push(Line::default());
        out.push(Line::from(
            format!(" {}", parts.join(" · ")).fg(t.working).bold(),
        ));
        for c in f.commits.iter().take(5) {
            out.push(Line::from(format!("   {c}").fg(t.muted)));
        }
    }
    if !item.body.is_empty() {
        out.push(Line::default());
        for l in item.body.lines().take(8) {
            out.push(Line::from(format!(" {l}").fg(t.fg)));
        }
    }
    out.extend(intent::lines(item, now, t));
    out.extend(tail_lines(item, now, t));
    out
}

/// What the detail ends with: the files and the last notes.
fn tail_lines(item: &Item, now: u64, t: &Theme) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for a in &item.attachments {
        let name = a
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push(Line::from(format!(" ⎘ {name}").fg(t.muted)));
    }
    out.extend(note_lines(item, now, t));
    out
}

/// What the detail ends with: the last notes.
fn note_lines(item: &Item, now: u64, t: &Theme) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for n in item.notes.iter().rev().take(3) {
        let by = if n.by == "human" { "you" } else { &n.by };
        let ago = crate::age(n.at * 1000, now);
        out.push(Line::default());
        let origin = n.origin().map(|o| format!(" · {o}")).unwrap_or_default();
        out.push(Line::from(
            format!(" {by} · {ago}{origin}").fg(t.muted).bold(),
        ));
        for l in n.text.lines() {
            out.push(Line::from(format!(" {l}").fg(t.fg)));
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use valkyrie_proto::AgentStatus;

    /// A piece accepted through a plan says which (backlog #364).
    #[test]
    fn a_piece_accepted_via_a_plan_names_it() {
        let piece = Item {
            by: "claude".into(),
            via_plan: Some(21),
            mine: false,
            reviews: None,
            ..item(4, 0)
        };
        let t = crate::theme::DRACULA;
        let text: Vec<String> =
            detail_lines(&piece, Lane::Backlog, None, false, None, None, &[], 0, &t)
                .iter()
                .map(|l| l.to_string())
                .collect();
        assert_eq!(
            text[2], " by claude, accepted via plan (doc 21)",
            "{text:?}"
        );
    }

    pub(crate) fn item(id: u32, updated: u64) -> Item {
        Item {
            steps: None,
            place: None,
            parent: None,
            pr_merged: false,
            priority: Default::default(),
            blocked_by: Vec::new(),
            id,
            number: id,
            title: format!("item {id}"),
            body: String::new(),
            kind: ItemKind::Bug,
            status: ItemStatus::Open,
            project: Some("/r/app".into()),
            attachments: Vec::new(),
            by: "human".into(),
            sessions: Vec::new(),
            boot: 7,
            taken: Vec::new(),
            branch: None,
            branch_taken: false,
            checkout: None,
            pr: None,
            filed_by: None,
            unaccepted: false,
            via_plan: None,
            intent: None,
            intent_draft: None,
            intent_answer: None,
            refining: None,
            ship_due: false,
            meant: None,
            lands: None,
            not_meant: None,
            mine: false,
            reviews: None,
            pr_closed: false,
            stopped: None,
            joined: Default::default(),
            notes: Vec::new(),
            launch: None,
            created: 0,
            updated,
        }
    }

    /// The list is as wide as every section's (spec: Layout by width), and
    /// under 100 columns the item is a screen of its own: ↩ reads it, ↩ there
    /// launches, Esc goes back (backlog #279).
    #[test]
    fn the_list_is_the_spec_width_and_narrow_reads_one_item() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let mut one = item(1, 1);
        one.body = "the long story".into();
        let rows = rows(&[one, item(2, 1)], &[], 7);
        let all: Vec<Item> = rows.iter().map(|(_, i)| i.clone()).collect();
        let t = crate::theme::DRACULA;
        let screen = |page: &Page, w: u16, h: u16| -> Vec<String> {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|f| page.draw(f, &rows, &all, &[], 7, 0, &t))
                .unwrap();
            let buffer = terminal.backend().buffer();
            buffer
                .content()
                .chunks(w as usize)
                .map(|r| r.iter().map(|c| c.symbol()).collect())
                .collect()
        };
        let mut page = Page::default();
        // Wide: the list as wide as `list_and_detail` makes every section's,
        // in the page's inner area (a column in from the edge): 56 under 140
        // inner columns, 62 from 140.
        for (width, list) in [(140, 56), (160, 62)] {
            let wide = screen(&page, width, 40);
            let rule = wide
                .iter()
                .find_map(|r| r.chars().position(|c| c == '│'))
                .expect("a rule between list and detail");
            assert_eq!(rule, 1 + list, "{width}: {wide:#?}");
            assert!(wide.join("\n").contains("the long story"));
        }

        // Narrow: the list alone, no detail under it.
        let narrow = screen(&page, 80, 24);
        let text = narrow.join("\n");
        assert!(
            !text.contains("the long story") && !text.contains('│'),
            "{text}"
        );
        assert!(crate::keysheet::said().starts_with("↩ details · "));
        // ↩ reads the item; ↩ there launches; Esc is back at the list.
        assert!(page.keys(b"\r", &rows, &[], 7).is_empty());
        assert!(page.reading && !page.at_list());
        let text = screen(&page, 80, 24).join("\n");
        assert!(
            text.contains("the long story") && crate::keysheet::said().contains("esc back"),
            "{text}"
        );
        assert!(!text.contains("item 2"), "the item alone: {text}");
        assert!(matches!(
            page.keys(b"\r", &rows, &[], 7)[..],
            [Do::Launch { id: 1, .. }]
        ));
        assert!(page.keys(b"\x1b", &rows, &[], 7).is_empty());
        assert!(!page.reading && page.at_list());
        assert_eq!(page.keys(b"\x1b", &rows, &[], 7), [Do::Close]);
    }

    /// Flow has no detail pane, so no rule beside one, at any width (backlog #768).
    #[test]
    fn flow_has_no_divider_and_the_pages_with_a_detail_keep_theirs() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let t = crate::theme::DRACULA;
        let mut running = item(2, 1);
        running.parent = Some(1);
        running.sessions = vec![4];
        let busy = vec![item(1, 1), running];
        let sessions = [session(4, AgentState::Working)];
        // How many lines of the page have the rule in its column.
        let ruled = |filter, tiles, all: &[Item], w: u16| {
            let page = Page {
                filter,
                tiles,
                ..Page::default()
            };
            let rows = match filter {
                Filter::Flow => page.flow_rows(all, &sessions, 7),
                Filter::Features => page.feature_rows(all, &sessions, 7),
                _ => rows(all, &sessions, 7),
            };
            assert_eq!(rows.is_empty(), all.is_empty(), "{filter:?} at {w}");
            let mut terminal = Terminal::new(TestBackend::new(w, 30)).unwrap();
            terminal
                .draw(|f| page.draw(f, &rows, all, &sessions, 7, 0, &t))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let list = match w - 2 {
                0..140 => 56,
                140..200 => 62,
                _ => 72,
            };
            let at = |y| &buffer[(1 + list, y)];
            (0..30)
                .filter(|&y| at(y).symbol() == "│" && at(y).fg == t.border)
                .count()
        };
        for w in [80, 100, 102, 140, 160, 240] {
            for tiles in [false, true] {
                for all in [&busy[..], &[]] {
                    let n = ruled(Filter::Flow, tiles, all, w);
                    assert_eq!(n, 0, "Flow at {w}, tiles {tiles}, {} items", all.len());
                }
            }
        }
        for w in [102, 140, 160, 240] {
            for filter in [Filter::All, Filter::Features] {
                assert!(ruled(filter, false, &busy, w) > 20, "{filter:?} at {w}");
            }
        }
    }

    /// An intent (backlog #731) reads under the item's words, and the footer names
    /// which of the two `a` accepts. Without one the page is as it was.
    #[test]
    fn a_draft_intent_shows_with_its_answers_and_an_item_without_one_is_as_it_was() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let t = crate::theme::DRACULA;
        let screen = |one: &Item, reading: bool, w: u16, h: u16| -> String {
            let rows = rows(std::slice::from_ref(one), &[], 7);
            let page = Page {
                reading,
                ..Page::default()
            };
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|f| page.draw(f, &rows, std::slice::from_ref(one), &[], 7, 60_000, &t))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let lines: Vec<String> = buffer
                .content()
                .chunks(w as usize)
                .map(|r| r.iter().map(|c| c.symbol()).collect())
                .chain([crate::keysheet::said()])
                .collect();
            lines.join("\n")
        };
        let mut one = item(1, 1);
        one.body = "keep tabs still".into();
        let plain = screen(&one, true, 80, 40);
        assert!(
            plain.contains("↩ launch · L launch with… · H refine · e edit · I edit its intent")
        );
        assert!(!plain.contains("Draft intent"), "{plain}");

        let draft = valkyrie_proto::Intent {
            why: "you lose your place".into(),
            done_when: vec!["the tab stays".into(), "it holds after a restart".into()],
            by: "claude".into(),
            ..Default::default()
        };
        one.intent_draft = Some(draft.clone());
        let text = screen(&one, true, 80, 40);
        for said in [
            "Draft intent by claude",
            "a accepts it · I edits it · D discards it",
            "Why",
            "- it holds after a restart",
            "↩ launch · a accept intent · I edit intent · D discard intent · e edit",
        ] {
            assert!(text.contains(said), "{said}: {text}");
        }
        assert!(!text.contains("Not doing"), "an empty part: {text}");
        assert!(!text.contains("there's more"), "{text}");
        // The narrow list hasn't shown it, so its keys offer no answer to it.
        assert!(!screen(&one, false, 80, 40).contains("accept intent"));
        assert!(screen(&one, false, 160, 40).contains("a accept intent"));

        // Proposed too: `a` is the item's, and says so.
        one.status = ItemStatus::Proposed;
        let text = screen(&one, true, 80, 40);
        assert!(
            text.contains("a accept item · I edit intent · D discard intent · e edit"),
            "{text}"
        );
        assert!(text.contains("accept the item first (a), then this"));

        // Too long for the screen: it says so, and what opens the rest.
        one.status = ItemStatus::Open;
        one.intent_draft.as_mut().unwrap().done_when =
            (1..=20).map(|n| format!("check {n}")).collect();
        let text = screen(&one, true, 80, 24);
        assert!(
            text.contains("there's more: I opens all of it") && !text.contains("check 20"),
            "{text}"
        );

        // Its steps (backlog #733) are under the intent, over the notes. Out of sight
        // they count too, and `I` doesn't open them, so it names what shows both.
        let mut stepped = one.clone();
        stepped.intent_draft.as_mut().unwrap().done_when.truncate(1);
        stepped.sessions = vec![3];
        stepped.steps = Some(Default::default());
        stepped.notes = vec![valkyrie_proto::ItemNote {
            text: "left: nothing".into(),
            ..Default::default()
        }];
        let text = screen(&stepped, true, 80, 40);
        let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("no {s}: {text}"));
        assert!(at("keep tabs still") < at("Draft intent"), "{text}");
        assert!(at("Draft intent") < at("Steps: none reported"), "{text}");
        assert!(at("Steps: none reported") < at("left: nothing"), "{text}");
        assert!(!text.contains("there's more"), "only notes follow: {text}");
        let foot = |i: &Item| {
            (10..40)
                .map(|h| screen(i, true, 80, h))
                .filter(|s| !s.contains("Steps: none reported"))
                .collect::<Vec<_>>()
        };
        let cut = foot(&stepped);
        assert!(cut.len() > 1);
        for text in cut {
            assert!(
                text.contains("there's more: valk todo show 1 has all of it"),
                "{text}"
            );
        }
        // Without an intent, too.
        stepped.intent_draft = None;
        for text in foot(&stepped) {
            assert!(text.contains("there's more: valk todo show 1"), "{text}");
        }

        // Accepted: no answers left, the item's own footer back.
        one.intent = Some(draft);
        one.intent_draft = None;
        let text = screen(&one, true, 80, 40);
        assert!(text.contains("Intent by claude, accepted by you · I edits it"));
        assert!(
            text.contains("L launch with…") && !text.contains("Draft"),
            "{text}"
        );
    }

    #[test]
    fn r_starts_the_offered_ready_item_and_x_leaves_it() {
        let rows = rows(&[item(1, 1), item(2, 1)], &[], 7);
        let mut page = Page::default();
        let press = |page: &mut Page, k: &[u8]| page.keys(k, &rows, &[], 7);
        assert!(matches!(&press(&mut page, b"R")[..], [Do::Say(s)] if s.contains("nothing")));
        page.launches = vec![LaunchOffer {
            id: 5,
            project: "/r/app".into(),
            item: 2,
            number: 2,
            title: "item 2".into(),
            agent: "claude".into(),
            model: String::new(),
            why: "next in the backlog; 0 of 3 agent sessions running".into(),
            waived: Vec::new(),
            made: 0,
            held: None,
        }];
        let answer = |launch| Do::AnswerLaunch {
            project: "/r/app".into(),
            id: 5,
            item: 2,
            launch,
        };
        assert_eq!(press(&mut page, b"R"), [answer(true)]);
        assert_eq!(press(&mut page, b"X"), [answer(false)]);
        // None offered: R says so.
        page.launches.clear();
        assert!(matches!(&press(&mut page, b"R")[..], [Do::Say(_)]));
    }

    #[test]
    fn enter_relaunches_on_the_agent_it_last_ran() {
        let launch = |agent| {
            vec![Do::Launch {
                id: 1,
                agent,
                model: None,
                worktree: true,
            }]
        };
        let enter = |item: Item| Page::default().keys(b"\r", &rows(&[item], &[], 7), &[], 7);
        assert_eq!(
            enter(item(1, 1)),
            launch("claude"),
            "never launched: claude"
        );
        let mut codex = item(1, 1);
        codex.launch = Some(ItemLaunch {
            agent: "codex".into(),
            model: "gpt-5.5".into(),
        });
        // The daemon fills in the model it last ran with that agent.
        assert_eq!(enter(codex), launch("codex"));
    }

    /// Backlog #635: starting a feature orchestrator asks about reviews first, and
    /// `V` turns them on or off for one that runs.
    #[test]
    fn a_feature_asks_about_reviews_before_it_starts() {
        let rows = rows(&[item(1, 1), item(2, 1)], &[], 7);
        let mut page = Page {
            features: HashMap::from([(1, false)]),
            ..Page::default()
        };
        let at = |id| rows.iter().position(|(_, i)| i.id == id).unwrap();
        page.cursor = at(1);
        let press = |page: &mut Page, k: &[u8]| page.keys(k, &rows, &[], 7);
        let launches = |todo: &[Do]| matches!(todo, [Do::Launch { id: 1, .. }]);
        assert!(press(&mut page, b"\r").is_empty(), "asks first");
        assert!(launches(&press(&mut page, b"\r")), "off as it was");
        assert!(press(&mut page, b"\r ").is_empty());
        let todo = press(&mut page, b"\r");
        assert_eq!(todo[0], Do::Reviews(1, true));
        assert!(launches(&todo[1..]));
        assert_eq!(press(&mut page, b"V"), [Do::Reviews(1, true)]);

        page.cursor = at(2);
        assert!(matches!(press(&mut page, b"V")[..], [Do::Say(_)]));
        assert!(matches!(
            press(&mut page, b"\r")[..],
            [Do::Launch { id: 2, .. }]
        ));
    }

    #[test]
    fn l_opens_a_window_that_launches_with_a_model() {
        let rows = rows(&[item(1, 1)], &[], 7);
        let mut page = Page::default();
        let press = |page: &mut Page, k: &[u8]| page.keys(k, &rows, &[], 7);
        let launch = |agent, model: &str, worktree| {
            vec![Do::Launch {
                id: 1,
                agent,
                model: Some(model.to_owned()),
                worktree,
            }]
        };
        // It opens on the model, the agent's default; Tab steps through the aliases.
        assert!(press(&mut page, b"L").is_empty());
        assert!(matches!(&page.typing, Some(Typing::Launch(f)) if f.field == Field::Model));
        assert!(press(&mut page, b"\t\t").is_empty());
        assert_eq!(press(&mut page, b"\r"), launch("claude", "sonnet", true));
        assert_eq!(page.typing, None, "launching closes it");

        // Typed, in two reads, and the worktree turned off two fields down.
        assert!(press(&mut page, b"Lclaude-opus").is_empty());
        assert!(press(&mut page, b"-5-5\x1b[B").is_empty());
        assert!(
            press(&mut page, b" ").is_empty(),
            "a space flips the worktree"
        );
        assert_eq!(
            press(&mut page, b"\r"),
            launch("claude", "claude-opus-5-5", false)
        );

        // Up to the agent: codex, whose model starts at its default.
        assert!(press(&mut page, b"Lopus\x1b[A").is_empty());
        assert!(press(&mut page, b"l\x1b[B").is_empty());
        assert!(
            press(&mut page, b"gpt-5").is_empty(),
            "typed on the model field"
        );
        assert_eq!(press(&mut page, b"\r"), launch("codex", "gpt-5", true));

        // Esc gives up, and the keys are the page's again.
        assert!(press(&mut page, b"L").is_empty());
        assert!(press(&mut page, b"\x1b").is_empty());
        assert_eq!(page.typing, None);
        assert_eq!(press(&mut page, b"\x1b"), [Do::Close]);
    }

    #[test]
    fn the_launch_window_starts_from_the_last_launch() {
        let launched = Item {
            launch: Some(ItemLaunch {
                agent: "codex".into(),
                model: "gpt-5-codex".into(),
            }),
            checkout: Some("/r/app-fix-1".into()),
            ..item(1, 1)
        };
        let rows = rows(&[launched], &[], 7);
        let mut page = Page::default();
        let press = |page: &mut Page, k: &[u8]| page.keys(k, &rows, &[], 7);
        assert!(press(&mut page, b"L").is_empty());
        let Some(Typing::Launch(form)) = &page.typing else {
            panic!("{:?}", page.typing)
        };
        assert_eq!((form.agent, form.model.text()), ("codex", "gpt-5-codex"));
        // Its earlier checkout is reused: no worktree field to move to.
        assert_eq!(form.fields(), [Field::Agent, Field::Model]);
        assert!(press(&mut page, b"\x1b[B\x1b[B").is_empty());
        // Back to claude, which it never ran: claude's own default.
        assert!(press(&mut page, b"\x1b[Ah").is_empty());
        let Some(Typing::Launch(form)) = &page.typing else {
            panic!()
        };
        assert_eq!((form.agent, form.model.text()), ("claude", ""));
        // A pasted name lands in the model, whichever field it's on.
        assert!(press(&mut page, b"\x1b[200~opus\x1b[201~").is_empty());
        assert_eq!(
            press(&mut page, b"\r"),
            [Do::Launch {
                id: 1,
                agent: "claude",
                model: Some("opus".into()),
                worktree: true,
            }]
        );
    }

    /// Pi takes a brief too (backlog #428): the agent field steps through all
    /// three, both ways, and an item last run on pi starts on it again.
    #[test]
    fn the_launch_window_steps_through_pi() {
        let on_pi = Item {
            launch: Some(ItemLaunch {
                agent: "pi".into(),
                model: "anthropic/claude-sonnet-4-5".into(),
            }),
            ..item(1, 1)
        };
        assert_eq!(last_agent(&on_pi), "pi");
        let mut form = LaunchForm::new(&on_pi);
        assert_eq!(form.model.text(), "anthropic/claude-sonnet-4-5");
        form.field = Field::Agent;
        form.change(true);
        assert_eq!((form.agent, form.model.text()), ("copilot", ""));
        form.change(true);
        assert_eq!((form.agent, form.model.text()), ("claude", ""));
        form.change(false);
        assert_eq!(form.agent, "copilot");
        form.change(false);
        assert_eq!(form.agent, "pi");
        form.change(false);
        assert_eq!(form.agent, "codex");
        form.change(true);
        assert_eq!(
            (form.agent, form.model.text()),
            ("pi", "anthropic/claude-sonnet-4-5")
        );
        assert_eq!(
            form.launch(),
            [Do::Launch {
                id: 1,
                agent: "pi",
                model: Some("anthropic/claude-sonnet-4-5".into()),
                worktree: true,
            }]
        );
        // An agent no item can start on reads as never launched.
        let shell = Item {
            launch: Some(ItemLaunch {
                agent: "shell".into(),
                model: String::new(),
            }),
            ..item(1, 1)
        };
        assert_eq!(last_agent(&shell), "claude");
    }

    #[test]
    fn l_says_why_when_it_cant_launch() {
        let proposed = Item {
            status: ItemStatus::Proposed,
            ..item(1, 1)
        };
        let rows = rows(&[proposed], &[], 7);
        let mut page = Page::default();
        assert!(matches!(page.keys(b"L", &rows, &[], 7)[..], [Do::Say(_)]));
        assert_eq!(page.typing, None);
    }

    fn session(id: SessionId, state: AgentState) -> SessionInfo {
        SessionInfo {
            id,
            name: String::new(),
            auto_name: false,
            command: vec![],
            cwd: "/".into(),
            pid: None,
            created_unix: 0,
            title: None,
            clients: 0,
            exited: None,
            status: AgentStatus {
                state,
                ..AgentStatus::default()
            },
            last_input_ms: 0,
            chat: None,
            overlap: None,
            report: None,
            ghost: None,
            wrap: None,
            work: None,
            goal: None,
            supervisor: false,
            board: None,
            profile: Default::default(),
            unattended: None,
            kind: Default::default(),
            origin: None,
            moved_to: Vec::new(),
            started_by: None,
            stand: None,
            shown: None,
            merge_confirm: None,
        }
    }

    #[test]
    fn rows_put_what_waits_on_you_first_and_only_a_few_done() {
        let stuck = Item {
            sessions: vec![3],
            ..item(1, 1)
        };
        let running = Item {
            sessions: vec![4],
            ..item(2, 9)
        };
        let review = Item {
            sessions: vec![9],
            checkout: Some("/r/app-fix-3".into()),
            ..item(3, 2)
        };
        let proposed = Item {
            status: ItemStatus::Proposed,
            by: "claude".into(),
            ..item(4, 3)
        };
        let fresh = item(5, 4);
        let mut all = vec![fresh, proposed, running, review, stuck];
        all.extend((10..20).map(|i| Item {
            status: ItemStatus::Shipped,
            ..item(i, i as u64)
        }));
        let sessions = [
            session(3, AgentState::NeedsInput),
            session(4, AgentState::Working),
        ];
        let rows = rows(&all, &sessions, 7);
        let order: Vec<(Lane, u32)> = rows.iter().map(|(l, i)| (*l, i.id)).take(5).collect();
        assert_eq!(
            order,
            [
                (Lane::Needs, 1),
                (Lane::Review, 3),
                (Lane::Proposed, 4),
                (Lane::Running, 2),
                (Lane::Backlog, 5)
            ]
        );
        let done: Vec<u32> = rows
            .iter()
            .filter(|(l, _)| *l == Lane::Done)
            .map(|(_, i)| i.id)
            .collect();
        assert_eq!(done, [19, 18, 17, 16, 15], "the newest five");
        // A restarted daemon's session 3 is someone else's: the item waits on review.
        assert_eq!(lane(&rows[0].1, &[], &sessions, 8), Lane::Review);
    }

    #[test]
    fn enter_launches_over_sessions_that_only_took_it_and_o_opens_them() {
        let took = Item {
            sessions: vec![3, 4],
            taken: vec![4],
            ..item(1, 1)
        };
        let working = |id| session(id, AgentState::Working);
        // Only a take is live: the user's launch hands it over; o still attaches.
        let rows = rows(std::slice::from_ref(&took), &[working(4)], 7);
        let mut page = Page::default();
        assert_eq!(
            page.keys(b"\r", &rows, &[working(4)], 7),
            [Do::Launch {
                id: 1,
                agent: "claude",
                model: None,
                worktree: true,
            }]
        );
        assert_eq!(page.keys(b"o", &rows, &[working(4)], 7), [Do::Attach(4)]);
        // Its launched session is live too: that one holds it, so ↩ attaches.
        let live = [working(3), working(4)];
        let rows = super::rows(&[took], &live, 7);
        assert_eq!(page.keys(b"\r", &rows, &live, 7), [Do::Attach(4)]);
    }

    #[test]
    fn an_agents_own_filed_work_follows_its_session_until_accepted() {
        let filed = Item {
            status: ItemStatus::Proposed,
            by: "claude".into(),
            sessions: vec![4],
            taken: vec![4],
            filed_by: Some((7, 4)),
            ..item(1, 1)
        };
        let working = [session(4, AgentState::Working)];
        assert_eq!(lane(&filed, &[], &working, 7), Lane::Running);
        assert_eq!(
            lane(&filed, &[], &[session(4, AgentState::NeedsInput)], 7),
            Lane::Needs
        );
        let pr = Item {
            pr: Some("https://github.com/o/r/pull/7".into()),
            ..filed.clone()
        };
        assert_eq!(lane(&pr, &[], &working, 7), Lane::Review);
        // Proposed by an agent without taking it: waits on the user, as before.
        let proposed = Item {
            filed_by: None,
            unaccepted: false,
            via_plan: None,
            intent: None,
            intent_draft: None,
            intent_answer: None,
            refining: None,
            ship_due: false,
            meant: None,
            lands: None,
            not_meant: None,
            mine: false,
            reviews: None,
            pr_closed: false,
            stopped: None,
            joined: Default::default(),
            ..filed.clone()
        };
        assert_eq!(lane(&proposed, &[], &working, 7), Lane::Proposed);
        // Filed by an agent that hasn't taken it (yet): a proposal too.
        let untaken = Item {
            sessions: Vec::new(),
            taken: Vec::new(),
            ..filed.clone()
        };
        assert_eq!(lane(&untaken, &[], &[], 7), Lane::Proposed);
        let t = crate::theme::DRACULA;
        let text: Vec<String> =
            detail_lines(&filed, Lane::Running, None, false, None, None, &[], 0, &t)
                .iter()
                .map(|l| l.to_string())
                .collect();
        assert!(text[2].contains("agent-filed by claude"), "{text:?}");
        // Its row says it still waits on the user's accept, in any lane (#435).
        let row = |item: &Item, lane| -> String {
            item_line(
                item,
                lane,
                &state_word(item, lane, &[], None),
                lane.color(&t),
                "",
                "",
                None,
                false,
                90,
                &t,
            )
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect()
        };
        for l in [Lane::Running, Lane::Review, Lane::Needs] {
            assert!(
                row(&filed, l).contains("to accept"),
                "{l:?}: {}",
                row(&filed, l)
            );
        }
        assert!(
            !row(&untaken, Lane::Proposed).contains("to accept"),
            "its heading says it"
        );
        let accepted = Item {
            status: ItemStatus::Open,
            ..filed.clone()
        };
        assert!(
            !row(&accepted, Lane::Running).contains("to accept"),
            "accepted, and its heading says it's running"
        );
        // Never launched before it's accepted; accepting it is a key away.
        let rows = rows(&[filed], &[], 7);
        assert_eq!(rows[0].0, Lane::Review, "taken: it waits on review");
        let mut page = Page::default();
        assert_eq!(
            page.keys(b"\r", &rows, &[], 7),
            [Do::Say("accept it first: a".into())]
        );
        assert_eq!(
            page.keys(b"a", &rows, &[], 7),
            [Do::Status(1, ItemStatus::Open)]
        );
    }

    /// What `a` accepts leads the keys, whoever wrote the item down (#763).
    #[test]
    fn an_item_to_accept_says_so_first() {
        for taken in [vec![], vec![4]] {
            let mut one = item(1, 1);
            one.status = ItemStatus::Proposed;
            one.filed_by = Some((1, 4));
            one.taken = taken;
            let rows = rows(std::slice::from_ref(&one), &[], 7);
            let all = std::slice::from_ref(&one);
            let page = Page {
                cursor: rows.iter().position(|(_, i)| i.id == 1).unwrap(),
                ..Page::default()
            };
            let mut term =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
            term.draw(|f| page.draw(f, &rows, all, &[], 7, 60_000, &crate::theme::DRACULA))
                .unwrap();
            let said = crate::keysheet::said();
            assert!(said.starts_with("a accept · "), "{said}");
        }
    }

    #[test]
    fn an_interrupted_session_is_not_review_ready_until_it_has_a_pull_request() {
        let taken = Item {
            sessions: vec![4],
            ..item(1, 1)
        };
        // Esc-interrupted mid-turn: nothing in it is complete, so it isn't up for review.
        assert_eq!(
            lane(&taken, &[], &[session(4, AgentState::Interrupted)], 7),
            Lane::Running
        );
        // A finished turn is.
        assert_eq!(
            lane(&taken, &[], &[session(4, AgentState::ReviewReady)], 7),
            Lane::Review
        );
        let pr = Item {
            pr: Some("https://github.com/o/r/pull/7".into()),
            ..taken
        };
        assert_eq!(
            lane(&pr, &[], &[session(4, AgentState::Interrupted)], 7),
            Lane::Review
        );
    }

    #[test]
    fn an_agent_asking_about_its_plan_needs_you_not_a_review() {
        use valkyrie_proto::{Stage, Wrap};
        let on = |id, joined| {
            let mut i = Item {
                sessions: vec![4],
                ..item(id, 1)
            };
            i.join(4, joined);
            i
        };
        let at = |items: &[Item], stage, you: &[&str], at_ms| {
            let mut s = session(4, AgentState::ReviewReady);
            s.wrap = Some(Wrap {
                stage: Some(stage),
                you: you.iter().map(|y| (*y).to_owned()).collect(),
                at_ms,
                ..Wrap::default()
            });
            let rows = rows(items, &[s], 7);
            rows.iter().find(|(_, i)| i.id == 1).unwrap().0
        };
        let one = [on(1, 10)];
        let plan = ["approve the plan"];
        assert_eq!(at(&one, Stage::Planning, &plan, 20_000), Lane::Needs);
        assert_eq!(at(&one, Stage::Shaping, &plan, 20_000), Lane::Needs);
        // Asking nothing, or past the plan, what it left is there to review.
        assert_eq!(at(&one, Stage::Planning, &[], 20_000), Lane::Review);
        assert_eq!(at(&one, Stage::Building, &["look"], 20_000), Lane::Review);
        // The plan of another item: one it was on before this one, or went on to after.
        assert_eq!(at(&one, Stage::Planning, &plan, 5_000), Lane::Review);
        let two = [on(1, 10), on(2, 15)];
        assert_eq!(at(&two, Stage::Planning, &plan, 20_000), Lane::Review);
    }

    #[test]
    fn a_pull_request_open_waits_on_review_unless_its_session_needs_you() {
        let pr = |id| Item {
            sessions: vec![4],
            pr: Some("https://github.com/o/r/pull/7".into()),
            ..item(id, 1)
        };
        let lane_with = |state| lane(&pr(1), &[], &[session(4, state)], 7);
        assert_eq!(lane_with(AgentState::Working), Lane::Review);
        assert_eq!(lane_with(AgentState::Idle), Lane::Review);
        assert_eq!(lane_with(AgentState::NeedsInput), Lane::Needs);
        assert_eq!(lane_with(AgentState::Blocked), Lane::Needs);
        // Gone, or a restarted daemon's: still waiting on review.
        assert_eq!(lane(&pr(1), &[], &[], 7), Lane::Review);
        let shipped = Item {
            status: ItemStatus::Shipped,
            ..pr(1)
        };
        assert_eq!(lane(&shipped, &[], &[], 7), Lane::Done);
        let t = crate::theme::DRACULA;
        let text: Vec<String> =
            detail_lines(&pr(1), Lane::Review, None, false, None, None, &[], 0, &t)
                .iter()
                .map(|l| l.to_string())
                .collect();
        assert!(text[1].contains("review · PR open"), "{text:?}");
    }

    #[test]
    fn enter_launches_or_opens_and_proposals_need_accepting() {
        let fresh = item(1, 3);
        let live = Item {
            sessions: vec![4],
            ..item(2, 2)
        };
        let proposed = Item {
            status: ItemStatus::Proposed,
            ..item(3, 1)
        };
        let sessions = [session(4, AgentState::Working)];
        let rows = rows(&[fresh, live, proposed], &sessions, 7);
        let mut page = Page::default();
        let press = |page: &mut Page, k: &[u8]| page.keys(k, &rows, &sessions, 7);
        // Proposed first, then running, then the backlog.
        assert!(matches!(press(&mut page, b"\r")[..], [Do::Say(_)]));
        assert_eq!(press(&mut page, b"a"), [Do::Status(3, ItemStatus::Open)]);
        assert_eq!(press(&mut page, b"j\r"), [Do::Attach(4)]);
        assert_eq!(
            press(&mut page, b"j\r"),
            [Do::Launch {
                id: 1,
                agent: "claude",
                model: None,
                worktree: true,
            }]
        );
        assert_eq!(
            press(&mut page, b"c"),
            [Do::Launch {
                id: 1,
                agent: "codex",
                model: None,
                worktree: true,
            }]
        );
        assert_eq!(press(&mut page, b"s"), [Do::Status(1, ItemStatus::Shipped)]);
        assert_eq!(press(&mut page, b"\x1b"), [Do::Close]);
    }

    #[test]
    fn capital_k_keeps_a_piece_and_hands_it_back() {
        let mut piece = item(2, 1);
        piece.parent = Some(1);
        let press = |i: &Item| {
            let lane = lane(i, &[], &[], 7);
            Page::default().keys(b"K", &[(lane, i.clone())], &[], 7)
        };
        let said = |i: &Item| -> String {
            detail_lines(
                i,
                Lane::Backlog,
                None,
                false,
                None,
                None,
                &[],
                1,
                &crate::theme::DRACULA,
            )
            .iter()
            .map(|l| format!("{l}\n"))
            .collect()
        };
        assert_eq!(press(&piece), [Do::Mine(2, true)]);
        assert!(said(&piece).contains("K keeps it for yourself, with no separate review"));
        piece.mine = true;
        assert_eq!(press(&piece), [Do::Mine(2, false)]);
        assert!(said(&piece).contains("no separate review: K hands it"));
        for width in [60, 80] {
            let t = crate::theme::DRACULA;
            let line = item_line(
                &piece,
                Lane::Backlog,
                "ready",
                Lane::Backlog.color(&t),
                " ↳#1",
                "",
                None,
                true,
                width,
                &t,
            );
            assert!(line.to_string().contains(" yours"), "{line}");
            assert_eq!(line.width(), width as usize);
        }
        piece.status = ItemStatus::Shipped;
        assert!(matches!(press(&piece)[..], [Do::Say(_)]));
        assert!(matches!(press(&item(1, 1))[..], [Do::Say(_)]), "no piece");
    }

    #[test]
    fn back_to_backlog_stops_a_running_agent_on_the_second_press() {
        let mut started = item(1, 1);
        started.sessions = vec![4];
        let mut kept = item(2, 1);
        kept.checkout = Some("/r/app-wt".into());
        let sessions = [session(4, AgentState::Working)];
        let rows = rows(&[started.clone(), kept.clone()], &sessions, 7);
        // A worktree alone is no start: the item is in the backlog, nothing to return.
        assert_eq!(
            rows.iter().find(|(_, i)| i.id == 2).unwrap().0,
            Lane::Backlog
        );
        let mut page = Page::default();
        let press = |page: &mut Page, k: &[u8]| page.keys(k, &rows, &sessions, 7);
        assert!(
            matches!(press(&mut page, b"B")[..], [Do::Say(_)]),
            "running: asks first"
        );
        assert_eq!(press(&mut page, b"B"), [Do::Return(1)]);
        // Another key in between disarms it.
        press(&mut page, b"B");
        press(&mut page, b"+");
        assert!(matches!(press(&mut page, b"B")[..], [Do::Say(_)]));
        // Not started: said, never sent.
        let at = rows.iter().position(|(_, i)| i.id == 2).unwrap();
        page.cursor = at;
        assert!(matches!(press(&mut page, b"B")[..], [Do::Say(_)]));
    }

    #[test]
    fn delete_takes_two_presses_and_typing_adds_and_notes() {
        let rows = rows(&[item(1, 1)], &[], 7);
        let mut page = Page::default();
        let press = |page: &mut Page, k: &[u8]| page.keys(k, &rows, &[], 7);
        assert!(matches!(press(&mut page, b"x")[..], [Do::Say(_)]));
        assert!(press(&mut page, b"k").is_empty(), "another key disarms it");
        assert!(matches!(press(&mut page, b"x")[..], [Do::Say(_)]));
        assert_eq!(press(&mut page, b"x"), [Do::Delete(1)]);

        // n, then a title typed in two reads with a non-ASCII letter; Tab makes it a feature.
        assert!(press(&mut page, b"nCaf\xc3").is_empty());
        assert!(press(&mut page, b"\xa9 \x7f\tsoon").is_empty());
        assert_eq!(
            press(&mut page, b"\r"),
            [Do::Add {
                kind: ItemKind::Feature,
                text: "Cafésoon".into(),
                refine: false,
            }]
        );
        assert!(
            press(&mut page, b"Nlooks good\x1b").is_empty(),
            "esc drops the note"
        );
        assert_eq!(
            press(&mut page, b"Nship it\r"),
            [Do::Note {
                id: 1,
                text: "ship it".into()
            }]
        );
        assert_eq!(page.typing, None);

        // The cursor moves: a word typed back at the start, and Delete there.
        assert!(press(&mut page, b"nbug\x1b[Hold \x1b[3~").is_empty());
        assert_eq!(
            press(&mut page, b"\r"),
            [Do::Add {
                kind: ItemKind::Bug,
                text: "old ug".into(),
                refine: false,
            }]
        );
    }

    #[test]
    fn ctrl_r_in_an_edit_adds_a_repository_by_path() {
        let rows = rows(&[item(1, 1)], &[], 7);
        let mut page = Page::default();
        let press = |page: &mut Page, k: &[u8]| page.keys(k, &rows, &[], 7);
        assert!(press(&mut page, b"e\x12").is_empty());
        assert!(matches!(&page.typing, Some(Typing::Repo { .. })));
        // Esc goes back to the edit, not out of it.
        assert!(press(&mut page, b"\x1b").is_empty());
        assert!(matches!(&page.typing, Some(Typing::Edit { id: 1, .. })));
        // A pasted path, then Enter: added, with the edit to go back to.
        let got = press(&mut page, b"\x12\x1b[200~~/far/away/app\x1b[201~\r");
        let [Do::AddRepo { path, back }] = got.as_slice() else {
            panic!("expected an add, got {got:?}");
        };
        assert_eq!(path, "~/far/away/app");
        assert!(matches!(**back, Typing::Edit { id: 1, .. }));
        assert_eq!(
            page.typing, None,
            "the app puts the edit back once it's added"
        );
        // Nothing typed: straight back to the edit.
        assert!(press(&mut page, b"e\x12\r").is_empty());
        assert!(matches!(&page.typing, Some(Typing::Edit { id: 1, .. })));
    }

    #[test]
    fn e_edits_the_title_and_kind_in_place() {
        let rows = rows(&[item(1, 1)], &[], 7);
        let mut page = Page::default();
        let press = |page: &mut Page, k: &[u8]| page.keys(k, &rows, &[], 7);
        let title = rows[0].1.title.clone();
        assert!(press(&mut page, b"e").is_empty());
        assert!(
            matches!(&page.typing, Some(Typing::Edit { id: 1, text, .. }) if text.text() == title),
            "starts from the title, cursor at its end"
        );
        assert!(
            press(&mut page, b"\x1b").is_empty(),
            "esc keeps it as it was"
        );
        assert_eq!(page.typing, None);
        assert_eq!(
            press(&mut page, b"e\x1b[H\x1b[3~X\t\r"),
            [Do::Edit {
                priority: None,
                cwd: None,
                id: 1,
                kind: Some(ItemKind::Feature),
                title: Some(format!("X{}", title.chars().skip(1).collect::<String>())),
            }]
        );
        // Only what changed here goes, so a title changed elsewhere meanwhile stays.
        assert_eq!(
            press(&mut page, b"e\t\r"),
            [Do::Edit {
                priority: None,
                cwd: None,
                id: 1,
                kind: Some(ItemKind::Feature),
                title: None,
            }]
        );
        // Shift-Tab steps through the repositories to move it to; the page's own
        // stays put unless it's picked, and picking it again sends nothing.
        page.roots = vec!["/r/app".into(), "/r/web".into()];
        assert_eq!(
            press(
                &mut page,
                b"e\x1b[Z
"
            ),
            [Do::Edit {
                priority: None,
                cwd: Some("/r/web".into()),
                id: 1,
                kind: None,
                title: None,
            }],
            "moved to the next repository"
        );
        assert!(
            press(
                &mut page,
                b"e\x1b[Z\x1b[Z
"
            )
            .is_empty(),
            "round to where it was: nothing changed"
        );
        assert!(
            press(&mut page, b"e\r").is_empty(),
            "nothing changed, nothing sent"
        );
        assert!(
            press(&mut page, b"e\x15\r").is_empty(),
            "a blank title isn't saved"
        );
    }

    #[test]
    fn capital_s_asks_then_ships_what_it_showed_but_not_while_typing() {
        let rows = rows(&[item(1, 1)], &[], 7);
        let mut page = Page::default();
        let press = |page: &mut Page, k: &[u8]| page.keys(k, &rows, &[], 7);
        assert_eq!(press(&mut page, b"S"), [Do::CheckMerged]);
        assert_eq!(
            page.keys(b"S", &[], &[], 7),
            [Do::CheckMerged],
            "with nothing selected too"
        );
        // What the check found arms it: the second S ships exactly those.
        page.ship_armed = Some(vec![1, 4]);
        assert_eq!(press(&mut page, b"S"), [Do::ShipMerged(vec![1, 4])]);
        assert_eq!(press(&mut page, b"S"), [Do::CheckMerged], "once");
        page.ship_armed = Some(vec![1]);
        assert!(press(&mut page, b"j").is_empty());
        assert_eq!(
            press(&mut page, b"S"),
            [Do::CheckMerged],
            "another key disarms"
        );
        page.ship_armed = Some(vec![1]);
        assert!(press(&mut page, b"NSent").is_empty(), "typed into the note");
        assert_eq!(page.ship_armed, None);
        assert_eq!(
            press(&mut page, b"\r"),
            [Do::Note {
                id: 1,
                text: "Sent".into()
            }]
        );
    }

    #[test]
    fn the_ship_merged_summary_counts_what_stayed() {
        let shipped = |id| ShippedItem {
            id,
            number: id,
            title: String::new(),
            branch: format!("fix/{id}"),
            branch_taken: id == 4,
            filed: id == 6,
            against: "origin/main".into(),
            note: None,
        };
        let kept = |id, why: &str| KeptItem {
            number: id,
            id,
            title: String::new(),
            why: why.into(),
        };
        assert_eq!(
            shipped_summary(
                &[shipped(1), shipped(4)],
                &[
                    kept(2, "not merged"),
                    kept(3, "not merged"),
                    kept(9, "no commits of its own")
                ],
                0,
                Said::Shipped
            ),
            "shipped #1 #4; 2 not merged; #9 no commits of its own"
        );
        let found = [shipped(1), shipped(4)];
        assert_eq!(
            shipped_summary(&found, &[kept(2, "not merged")], 0, Said::Confirm),
            "ship #1 fix/1, #4 fix/4 (take)? S again; 1 not merged"
        );
        let filed = ShippedItem {
            branch_taken: true,
            ..shipped(6)
        };
        assert_eq!(
            shipped_summary(&[filed], &[], 0, Said::Confirm),
            "ship #6 fix/6 (take, agent-filed)? S again"
        );
        assert_eq!(
            shipped_summary(&found, &[], 0, Said::Found),
            "merged: #1 fix/1, #4 fix/4 (take) (b, then S S to ship)"
        );
        assert_eq!(
            shipped_summary(&[], &[], 1, Said::Confirm),
            "nothing merged to ship; 1 not fetched, judged as last fetched"
        );
        assert_eq!(
            shipped_summary(&[], &[], 0, Said::Shipped),
            "nothing shipped"
        );
    }

    #[test]
    fn an_answer_arms_only_an_open_page_and_says_shipped_only_when_it_did() {
        let found = [ShippedItem {
            id: 1,
            number: 1,
            title: String::new(),
            branch: "fix/a".into(),
            branch_taken: false,
            filed: false,
            against: "origin/main".into(),
            note: None,
        }];
        assert_eq!(
            answer(true, true, &found, &[], 0),
            (Some(vec![1]), "ship #1 fix/a? S again".into())
        );
        assert_eq!(
            answer(true, false, &found, &[], 0),
            (None, "merged: #1 fix/a (b, then S S to ship)".into())
        );
        assert_eq!(
            answer(false, true, &found, &[], 0),
            (None, "shipped #1".into())
        );
        assert_eq!(
            answer(false, false, &[], &[], 0),
            (None, "nothing shipped".into())
        );
        assert_eq!(
            answer(true, true, &[], &[], 0),
            (None, "nothing merged to ship".into())
        );
    }

    #[test]
    fn the_detail_shows_the_pull_request() {
        let t = crate::theme::DRACULA;
        let pr = "https://github.com/o/r/pull/7";
        let taken = Item {
            pr: Some(pr.into()),
            ..item(1, 1)
        };
        let text: Vec<String> =
            detail_lines(&taken, Lane::Review, None, false, None, None, &[], 0, &t)
                .iter()
                .map(|l| l.to_string())
                .collect();
        assert!(text.contains(&format!(" pr: {pr}")), "{text:?}");
    }

    #[test]
    fn the_new_item_label_is_the_accent_whatever_its_kind() {
        let t = crate::theme::DRACULA;
        let label = |kind| {
            let typing = Typing::Add {
                kind,
                text: LineEdit::default(),
            };
            typing_line(&typing, 40, &t).spans[0].style.fg
        };
        assert_eq!(label(ItemKind::Bug), Some(t.accent));
        assert_eq!(label(ItemKind::Feature), Some(t.accent));
    }

    #[test]
    fn slash_finds_what_the_web_boards_search_does() {
        #[derive(serde::Deserialize)]
        struct Row {
            id: u32,
            number: u32,
            title: String,
            body: String,
            kind: ItemKind,
            project: Option<PathBuf>,
        }
        #[derive(serde::Deserialize)]
        struct Case {
            query: String,
            finds: Vec<u32>,
            named: Vec<u32>,
        }
        #[derive(serde::Deserialize)]
        struct Cases {
            items: Vec<Row>,
            cases: Vec<Case>,
        }
        // `web/src/lib/backlogSearch.test.ts` runs the same ones.
        let Cases { items, cases } =
            serde_json::from_str(include_str!("../tests/fixtures/backlog-search.json")).unwrap();
        let items: Vec<Item> = items
            .into_iter()
            .map(|r| Item {
                number: r.number,
                title: r.title,
                body: r.body,
                kind: r.kind,
                project: r.project,
                ..item(r.id, 1)
            })
            .collect();
        let ids = |keep: &dyn Fn(&Item) -> bool| -> Vec<u32> {
            items.iter().filter(|i| keep(i)).map(|i| i.id).collect()
        };
        for c in cases {
            assert_eq!(ids(&|i| finds(&c.query, i)), c.finds, "“{}”", c.query);
            assert_eq!(ids(&|i| named(&c.query, i)), c.named, "“{}”", c.query);
        }
    }

    #[test]
    fn the_item_a_search_names_tops_its_part_and_takes_the_cursor() {
        let says = |id, updated| Item {
            title: "12px off".into(),
            ..item(id, updated)
        };
        let done = |id| Item {
            status: ItemStatus::Shipped,
            ..says(id, u64::from(id))
        };
        // #12 waits on #1: it tops the waiting ones, under every ready one.
        let mut items = vec![says(1, 1), says(2, 1), says(3, 1), says(12, 1)];
        items[2].blocked_by = vec![1];
        items[3].blocked_by = vec![1];
        let mut page = Page::default();
        page.search.query = "12".into();
        let order = |items: &[Item], page: &Page| -> Vec<(Lane, Item)> {
            rows_of(items, items, &[], 7, |i| page.names(i))
        };
        let ids = |rows: &[(Lane, Item)]| rows.iter().map(|(_, i)| i.id).collect::<Vec<_>>();
        let rows = order(&items, &page);
        assert_eq!(ids(&rows), [1, 2, 12, 3]);
        page.land(&rows);
        assert_eq!(page.cursor, 2);
        // An old done one isn't cut by the newest few.
        let items: Vec<Item> = (12..=20).map(done).collect();
        assert_eq!(ids(&order(&items, &page)), [12, 20, 19, 18, 17]);
        // Naming nothing leaves the order and the cursor.
        page.search.query = "off".into();
        let rows = order(&items, &page);
        assert_eq!(ids(&rows), [20, 19, 18, 17, 16]);
        page.land(&rows);
        assert_eq!(page.cursor, 2);
    }

    #[test]
    fn slash_narrows_by_title_number_kind_and_repository_and_r_t_are_gone() {
        let of = |id, kind, repo: Option<&str>, title: &str| Item {
            kind,
            title: title.into(),
            project: repo.map(PathBuf::from),
            ..item(id, 1)
        };
        let items = [
            of(1, ItemKind::Bug, Some("/w/api"), "Login drops the token"),
            of(2, ItemKind::Feature, Some("/w/api"), "Dark mode"),
            of(3, ItemKind::Bug, Some("/w/web"), "Toasts overlap"),
            of(4, ItemKind::Chore, None, "Tidy the scripts"),
        ];
        let mut page = Page {
            cursor: 2,
            ..Page::default()
        };
        let shown = |page: &Page| {
            items
                .iter()
                .filter(|i| page.holds(i))
                .map(|i| i.id)
                .collect::<Vec<_>>()
        };
        // r and t aren't filters any more: rename and nothing.
        assert!(page.keys(b"rt", &[], &[], 7).is_empty());
        assert_eq!(shown(&page), [1, 2, 3, 4]);
        assert!(page.keys(b"/api bug", &[], &[], 7).is_empty());
        assert!(
            page.search.typing && !page.at_list(),
            "[ ] and g type while typing"
        );
        assert_eq!(shown(&page), [1]);
        assert_eq!(page.cursor, 0, "a new search starts at the top");
        // ↩ keeps it; Esc on the list clears it before it closes the page.
        assert!(page.keys(b"\r", &[], &[], 7).is_empty());
        assert!(page.at_list());
        assert!(page.keys(b"\x1b", &[], &[], 7).is_empty());
        assert_eq!(shown(&page), [1, 2, 3, 4]);
        assert_eq!(page.keys(b"\x1b", &[], &[], 7), [Do::Close]);
        // ↩ then a key in the same read: nothing runs on the stale rows.
        let rows = rows(&items, &[], 7);
        assert!(page.keys(b"/login\rd", &rows, &[], 7).is_empty());
        page.keys(b"\x1b", &rows, &[], 7);
        // By number, and the folder-less by "no folder".
        page.keys(b"/#3\r", &[], &[], 7);
        assert_eq!(shown(&page), [3]);
        page.keys(b"\x1b", &[], &[], 7);
        page.keys(b"/no folder\r", &[], &[], 7);
        assert_eq!(shown(&page), [4]);
        // A new item starts as a bug, whatever is shown.
        page.keys(b"n", &[], &[], 7);
        assert!(matches!(
            page.typing,
            Some(Typing::Add {
                kind: ItemKind::Bug,
                ..
            })
        ));
    }

    #[test]
    fn t_steps_through_the_boards_filter_and_round() {
        let mut page = Page {
            cursor: 3,
            ..Page::default()
        };
        let mut seen = Vec::new();
        for _ in 0..4 {
            assert_eq!(page.keys(b"t", &[], &[], 7), []);
            seen.push(page.filter);
        }
        assert_eq!(
            seen,
            [Filter::Ready, Filter::Running, Filter::Review, Filter::All]
        );
        assert_eq!(page.cursor, 0, "on the new rows");
        // Features has none, and `T` is Flow's.
        page.filter = Filter::Features;
        assert_eq!(page.keys(b"tT", &[], &[], 7), []);
        assert_eq!(page.filter, Filter::Features);
    }

    #[test]
    fn a_features_name_in_flow_leads_to_it_as_does_its_key() {
        use ratatui::{Terminal, backend::TestBackend};
        let live = |id| {
            let mut s = crate::tests::info(id);
            s.status.state = AgentState::Working;
            s
        };
        let sessions = [live(5), live(6)];
        let mut all = vec![item(1, 1), item(2, 1), item(3, 1)];
        (all[1].parent, all[1].sessions) = (Some(1), vec![5]);
        all[2].sessions = vec![6];
        all.iter_mut().for_each(|i| i.boot = 7);
        for tiles in [false, true] {
            let mut page = Page {
                filter: Filter::Flow,
                tiles,
                ..Page::default()
            };
            let rows = page.flow_rows(&all, &sessions, 7);
            let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
            term.draw(|f| {
                page.draw(f, &rows, &all, &sessions, 7, 0, &crate::theme::VALKYRIE);
            })
            .unwrap();
            let (at, root) = page.names.borrow()[0];
            assert_eq!((root, page.names.borrow().len()), (1, 1), "tiles {tiles}");
            assert_eq!(page.name_at(at.x, at.y), Some(1));
            assert_eq!(page.name_at(at.right(), at.y), None);
            let buffer = term.backend().buffer();
            let said: String = (at.x..at.right())
                .map(|x| buffer[(x, at.y)].symbol())
                .collect();
            assert_eq!(said, all[0].title);
            let row = rows.iter().position(|(_, i)| i.id == 2).unwrap();
            page.cursor = row;
            assert_eq!(page.keys(b"T", &rows, &sessions, 7), [Do::Feature(2)]);
        }
        let mut page = Page {
            filter: Filter::Features,
            ..Page::default()
        };
        page.show_feature(2, &all, &sessions, 7);
        let rows = page.feature_rows(&all, &sessions, 7);
        assert_eq!(rows[page.cursor].1.id, 1);
        // A finished one is in a fold, which opens for it.
        for i in &mut all[..2] {
            i.status = ItemStatus::Shipped;
        }
        page.show_feature(2, &all, &sessions, 7);
        let rows = page.feature_rows(&all, &sessions, 7);
        assert_eq!(
            (rows[page.cursor].0, rows[page.cursor].1.id),
            (Lane::Done, 1)
        );
    }

    #[test]
    fn the_filter_row_maps_onto_lanes() {
        let mut blocked = item(5, 1);
        blocked.blocked_by = vec![4];
        let free = item(6, 1);
        let shows = |f: Filter, lane| {
            [&free, &blocked]
                .iter()
                .filter(|i| f.shows(lane, i))
                .map(|i| i.id)
                .collect::<Vec<_>>()
        };
        for lane in Lane::ORDER {
            assert_eq!(shows(Filter::All, lane), [6, 5], "All shows {lane:?}");
        }
        assert_eq!(
            shows(Filter::Ready, Lane::Backlog),
            [6],
            "not one that waits"
        );
        assert!(shows(Filter::Ready, Lane::Proposed).is_empty());
        assert_eq!(shows(Filter::Running, Lane::Running).len(), 2);
        assert_eq!(shows(Filter::Running, Lane::Needs).len(), 2);
        assert!(shows(Filter::Running, Lane::Review).is_empty());
        assert_eq!(shows(Filter::Review, Lane::Review).len(), 2);
        for f in [Filter::Ready, Filter::Running, Filter::Review] {
            assert!(shows(f, Lane::Done).is_empty(), "{f:?} has no done");
            assert!(shows(f, Lane::Proposed).is_empty(), "{f:?} has no proposed");
        }
    }

    /// Backlog #484: ↩ on a fold opens or closes it, and no item key acts on it.
    #[test]
    fn a_fold_only_opens_and_closes() {
        let done = |id: u32, parent| Item {
            status: ItemStatus::Shipped,
            parent,
            ..item(id, 1)
        };
        let mut open = item(3, 1);
        open.parent = Some(1);
        let all = vec![item(1, 1), done(2, Some(1)), open];
        let mut page = Page {
            filter: Filter::Features,
            cursor: 1,
            ..Default::default()
        };
        let rows = page.feature_rows(&all, &[], 7);
        assert_eq!(rows[1].0, Lane::Fold);
        assert!(page.keys(b"dsxeN", &rows, &[], 7).is_empty());
        assert_eq!(page.typing, None);
        assert_eq!(page.keys(b"\r", &rows, &[], 7), [Do::Fold(1)]);
        page.fold(1, &all);
        assert_eq!(page.feature_rows(&all, &[], 7).len(), rows.len() + 1);
        page.fold(1, &all);
        assert_eq!(page.feature_rows(&all, &[], 7), rows);
    }

    /// Backlog #235: a piece points at its group, the group counts its pieces.
    #[test]
    fn a_group_shows_its_progress_and_its_pieces_point_at_it() {
        let t = crate::theme::DRACULA;
        let numbered = |id, number| Item {
            number,
            ..item(id, 1)
        };
        let mut parent = numbered(10, 1);
        let mut one = numbered(11, 2);
        let mut two = numbered(12, 3);
        one.parent = Some(parent.id);
        two.parent = Some(parent.id);
        two.status = ItemStatus::Shipped;
        parent.title = "the plan".into();
        let all = vec![parent.clone(), one.clone(), two.clone()];
        // #1 was split into pieces, so it isn't counted as one (backlog #578).
        let feats = valkyrie_proto::features(&all);
        assert_eq!(group_tag(&parent, &feats), " 1/2");
        assert_eq!(
            group_tag(&one, &feats),
            " ↳#1",
            "the parent's number, not its id"
        );
        assert_eq!(group_tag(&numbered(13, 4), &feats), "");
        let text = |i: &Item| -> Vec<String> {
            feature_lines(i, &feats, &seen(&all, &[], 7, &HashMap::new()), &t)
                .iter()
                .map(|l| l.to_string())
                .collect()
        };
        let lines = text(&one);
        assert_eq!(lines[0], " feature 1/2 done · next #2");
        assert!(lines[1].contains("#1 the plan"), "{lines:?}");
        assert!(
            lines[2].starts_with(" ›   #2"),
            "marked, one step in: {lines:?}"
        );
        assert!(
            lines[3].contains("#3") && lines[3].contains("shipped"),
            "{lines:?}"
        );
        assert!(text(&numbered(13, 4)).is_empty());
    }

    /// Backlog #688: the same item has the same word and color on all three screens.
    #[test]
    fn an_item_reads_the_same_in_backlog_flow_and_features() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use valkyrie_proto::{Work, WorkSide};
        let t = &crate::theme::DRACULA;
        let on = |state| Some(session(4, state));
        let mut stalled = session(4, AgentState::ReviewReady);
        stalled.work = Some(Work {
            side: Some(WorkSide::Stalled),
            line: "stalled: uncommitted changes".into(),
            ..Work::default()
        });
        let pr = "https://github.com/o/r/pull/9".to_owned();
        let with = |f: &dyn Fn(&mut Item)| {
            let mut spike = item(2, 1);
            spike.kind = ItemKind::Spike;
            spike.parent = Some(1);
            spike.sessions = vec![4];
            f(&mut spike);
            spike
        };
        let plain = || with(&|_| ());
        let closed = with(&|i| (i.pr, i.pr_closed) = (Some(pr.clone()), true));
        let cut_off = with(&|i| i.stopped = Some("interrupted".into()));
        let merged = with(&|i| (i.pr, i.pr_merged) = (Some(pr.clone()), true));
        for (spike, live, word, color) in [
            // Finished, with no pull request: its agent there, then gone.
            (plain(), on(AgentState::ReviewReady), "to review", t.muted),
            (plain(), on(AgentState::Idle), "to review", t.muted),
            (plain(), None, "to review", t.muted),
            // Ended partway.
            (plain(), on(AgentState::Interrupted), "stopped", t.stopped),
            (plain(), on(AgentState::Stale), "stopped", t.stopped),
            (plain(), Some(stalled), "stopped", t.stopped),
            (closed, None, "stopped", t.stopped),
            // Its session is gone, and the item kept why it stopped (#698).
            (cut_off, None, "stopped", t.stopped),
            (merged, None, "merged", t.done),
            (plain(), on(AgentState::Working), "running", t.working),
            (plain(), on(AgentState::Blocked), "blocked", t.blocked),
            (plain(), on(AgentState::NeedsInput), "needs you", t.needs),
        ] {
            let sessions: Vec<SessionInfo> = live.into_iter().collect();
            let all = [item(1, 1), spike.clone()];
            let said = |filter, flow: &str| {
                let page = Page {
                    filter,
                    ..Page::default()
                };
                let rows = match filter {
                    Filter::Flow => page.flow_rows(&all, &sessions, 7),
                    Filter::Features => page.feature_rows(&all, &sessions, 7),
                    _ => rows(&all, &sessions, 7),
                };
                let mut terminal = Terminal::new(TestBackend::new(140, 30)).unwrap();
                terminal
                    .draw(|f| page.draw(f, &rows, &all, &sessions, 7, 0, t))
                    .unwrap();
                let buffer = terminal.backend().buffer().clone();
                let lines = buffer.content().chunks(140).map(|r| {
                    let text: Vec<&str> = r.iter().map(|c| c.symbol()).collect();
                    (text, r)
                });
                // The word somewhere on the screen, in its color.
                lines.into_iter().any(|(text, cells)| {
                    (0..text.len())
                        .any(|at| text[at..].concat().starts_with(flow) && cells[at].fg == color)
                })
            };
            let mut flow = word.to_owned();
            flow[..1].make_ascii_uppercase();
            if word == "needs you" {
                flow = "You:".into();
            }
            let case = format!("{word}: {:?}", sessions.first().map(|s| s.status.state));
            assert!(said(Filter::Flow, &flow), "Flow, {case}");
            assert!(said(Filter::Features, word), "Features, {case}");
            // The board's heading says `to review` and the like for its row.
            let lane = lane(&spike, &[], &sessions, 7);
            let seen = [item(1, 1), spike.clone()];
            let flags = HashMap::new();
            let board = work_state(&spike, &super::seen(&seen, &sessions, 7, &flags), t);
            assert_eq!(board, (word.to_owned(), color), "Backlog, {case}");
            assert!(
                heading_says(lane, word) || said(Filter::All, word),
                "Backlog, {case}"
            );
        }
    }

    #[test]
    fn each_row_shows_its_state_and_still_fits_the_width() {
        let t = crate::theme::DRACULA;
        for lane in Lane::ORDER {
            for width in [40u16, 80] {
                let one = item(1, 1);
                let word = state_word(&one, lane, &[], None);
                let line = item_line(
                    &one,
                    lane,
                    &word,
                    lane.color(&t),
                    " ↳#2",
                    "",
                    None,
                    true,
                    width,
                    &t,
                );
                let text = line.to_string();
                assert_eq!(
                    text.contains(&word),
                    !heading_says(lane, &word),
                    "{lane:?} at {width}: {text:?}"
                );
                assert_eq!(
                    line.width(),
                    width as usize,
                    "{lane:?} at {width}: {text:?}"
                );
            }
        }
    }

    /// Backlog #686: a row spends its width on the title, not on what the page says once.
    #[test]
    fn rows_leave_out_what_the_page_says_once() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let t = crate::theme::DRACULA;
        let named = |id: u32, repo: &str, title: &str| Item {
            project: Some(PathBuf::from("/r").join(repo)),
            title: title.into(),
            ..item(id, 1)
        };
        let long = "Always-on assistant host: Valkyrie replaces the gateway";
        let mut review = named(1, "app", long);
        review.sessions = vec![9];
        let mut open = named(2, "app", "Pair checks the address");
        open.pr = Some("https://github.com/o/app/pull/20".into());
        let mut all = vec![
            review,
            open,
            named(3, "app", "A stats page"),
            named(4, "other", "Elsewhere"),
        ];
        let mut page = Page {
            launches: vec![
                serde_json::from_value(serde_json::json!({
                    "id": 4, "project": "/r/other", "item": 4, "number": 4, "title": "Elsewhere", "agent": "claude", "why": "", "made": 0,
                }))
                .unwrap(),
            ],
            ..Page::default()
        };
        let screen = |page: &Page, all: &[Item], w: u16| {
            let rows = rows(all, &[], 7);
            let mut terminal = Terminal::new(TestBackend::new(w, 30)).unwrap();
            terminal
                .draw(|f| page.draw(f, &rows, all, &[], 7, 0, &t))
                .unwrap();
            let cells = terminal.backend().buffer().content().chunks(w as usize);
            cells
                .map(|r| r.iter().map(|c| c.symbol()).collect::<String>())
                .collect::<Vec<_>>()
        };
        for (w, shows) in [(70, 40), (80, 55), (100, 25), (140, 34)] {
            let s = screen(&page, &all, w);
            let text = s.join("\n");
            let row = |tag: &str| s.iter().find(|l| l.contains(tag)).unwrap();
            let start: String = long.chars().take(shows).collect();
            assert!(row(" #1 ").contains(&start), "{w}: {text}");
            // The list alone: beside it, the detail says what it likes.
            let list = |tag: &str| row(tag).split('│').next().unwrap().to_string();
            assert!(!list(" #1 ").contains("to review"), "{w}: {text}");
            assert!(list(" #2 ").contains("PR #20 open"), "{w}: {text}");
            assert!(!list(" #3 ").contains("ready"), "{w}: {text}");
            // The odd one out says its repository, the rest leave it to the title.
            assert!(!list(" #3 ").contains("app"), "{w}: {text}");
            assert!(list(" #4 ").contains("other"), "{w}: {text}");
            assert!(text.contains("4 open · mostly app"), "{w}: {text}");
            assert!(text.contains("other#4 ready: R starts"), "{w}: {text}");
            assert!(text.contains("X leaves"), "{w}: {text}");
        }
        // One repository in all: the title says so. No usual one: every row does.
        page.launches.clear();
        all.pop();
        assert!(
            screen(&page, &all, 100)
                .join("\n")
                .contains("3 open · in app")
        );
        all[0].project = Some("/r/other".into());
        all.pop();
        let s = screen(&page, &all, 100);
        assert!(!s.join("\n").contains("mostly"), "{s:#?}");
        assert!(
            s.iter().any(|l| l.contains("#2 ") && l.contains("app")),
            "{s:#?}"
        );
    }

    /// Backlog #578: a chain made with `--after` alone, no parent.
    fn chain() -> Vec<Item> {
        let mut all: Vec<Item> = (2..=4).map(|id| item(id, 1)).collect();
        all[1].blocked_by = vec![2];
        all[2].blocked_by = vec![3];
        all
    }

    #[test]
    fn a_waiting_row_says_what_to_start_first() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let t = crate::theme::DRACULA;
        let screen = |all: &[Item], sessions: &[SessionInfo], cursor, w: u16| {
            let rows = rows(all, sessions, 7);
            let page = Page {
                cursor,
                ..Page::default()
            };
            let mut terminal = Terminal::new(TestBackend::new(w, 30)).unwrap();
            terminal
                .draw(|f| page.draw(f, &rows, all, sessions, 7, 0, &t))
                .unwrap();
            let cells = terminal.backend().buffer().content().chunks(w as usize);
            cells
                .map(|r| r.iter().map(|c| c.symbol()).collect::<String>())
                .collect::<Vec<_>>()
        };
        let mut all = chain();
        let narrow = screen(&all, &[], 0, 96);
        let row = |id: u32, s: &[String]| {
            let tag = format!("#{id}  ");
            s.iter().find(|l| l.contains(&tag)).cloned().unwrap()
        };
        let text = narrow.join("\n");
        assert!(text.contains(" ready 1"), "{text}");
        assert!(text.contains(" waiting on another 2"), "{text}");
        assert!(
            !row(2, &narrow).contains("ready"),
            "its heading does: {text}"
        );
        assert!(row(3, &narrow).contains("after #2"), "{text}");
        let last = row(4, &narrow);
        assert!(
            last.contains("after #3") && last.contains("start #2 first"),
            "{text}"
        );
        // Beside its detail the list is tight: the pane says it, by title.
        let wide = screen(&all, &[], 2, 160).join("\n");
        assert!(wide.contains("start #2 first: item 2"), "{wide}");
        let first = screen(&all, &[], 0, 160).join("\n");
        assert!(first.contains("first of 3, before #3, #4"), "{first}");
        // Under way already: it says so, and doesn't offer to start it.
        all[0].sessions = vec![9];
        let on = [session(9, AgentState::Working)];
        let s = screen(&all, &on, 0, 96);
        assert!(row(4, &s).contains("#2 is running"), "{s:#?}");
        assert!(row(3, &s).contains("#2 is running"), "{s:#?}");
        assert!(!s.join("\n").contains("start #2"), "{s:#?}");
        let said = early_says(3, "↩", &all, &on, 7).unwrap();
        assert_eq!(
            said,
            "#3 waits on #2, which is running: ↩ again starts it anyway"
        );
    }

    #[test]
    fn a_waiting_item_starts_on_the_second_press_and_a_ready_one_on_the_first() {
        let all = chain();
        let rows = rows(&all, &[], 7);
        let press = |page: &mut Page, k: &[u8]| page.keys(k, &rows, &[], 7);
        let mut page = Page::default();
        assert!(matches!(
            press(&mut page, b"\r")[..],
            [Do::Launch { id: 2, .. }]
        ));
        page.cursor = 2;
        for (key, name) in [(b"\r", "↩"), (b"c", "c")] {
            assert_eq!(press(&mut page, key), [Do::Early { id: 4, key: name }]);
            assert!(matches!(
                press(&mut page, key)[..],
                [Do::Launch { id: 4, .. }]
            ));
            page.early = None;
        }
        // Another key, or another item, and it asks again.
        press(&mut page, b"\r");
        press(&mut page, b"kj");
        assert!(matches!(press(&mut page, b"\r")[..], [Do::Early { .. }]));
        assert!(matches!(press(&mut page, b"c")[..], [Do::Early { .. }]));
        // `L`'s window says so itself: ↩ there starts it.
        press(&mut page, b"L");
        assert!(matches!(
            press(&mut page, b"\r")[..],
            [Do::Launch { id: 4, .. }]
        ));
        assert_eq!(
            early_says(4, "↩", &all, &[], 7).unwrap(),
            "#4 waits on #2: ↩ again starts it anyway"
        );
    }

    #[test]
    fn a_stray_csi_before_esc_does_not_hold_the_prompt() {
        let mut page = Page {
            typing: Some(Typing::add()),
            ..Page::default()
        };
        page.keys(b"\x1b[\x1b", &[], &[], 7);
        assert!(page.typing.is_none(), "Esc cancels at once");
        assert!(page.held.is_empty());
    }

    #[test]
    fn a_cut_sequence_is_held_only_briefly() {
        let mut page = Page {
            typing: Some(Typing::add()),
            ..Page::default()
        };
        page.keys(b"\x1b[1;", &[], &[], 7);
        assert_eq!(page.held, b"\x1b[1;");
        let mut page = Page {
            typing: Some(Typing::add()),
            ..Page::default()
        };
        page.keys(&[b"\x1b[".as_slice(), &[b'1'; 40]].concat(), &[], &[], 7);
        assert!(page.held.is_empty(), "past the cap it isn't held");
    }

    #[test]
    fn a_lane_is_in_the_order_to_work_it_and_plus_minus_move_priority() {
        let mut urgent = item(1, 1);
        urgent.priority = Priority::P0;
        let mut waits = item(2, 9);
        waits.priority = Priority::P0;
        waits.blocked_by = vec![3, 4];
        let later = item(3, 5);
        let mut gone = item(4, 1);
        gone.status = ItemStatus::Shipped;
        let all = [urgent, waits, later, gone];
        let rows = rows(&all, &[], 7);
        let order: Vec<(Lane, u32)> = rows.iter().map(|(l, i)| (*l, i.id)).collect();
        assert_eq!(
            order,
            [
                (Lane::Backlog, 1),
                (Lane::Backlog, 3),
                (Lane::Backlog, 2),
                (Lane::Done, 4)
            ]
        );
        // The row keeps only what's still open of what it waits on.
        assert_eq!(rows[2].1.blocked_by, [3]);
        let t = crate::theme::DRACULA;
        let word = state_word(&rows[2].1, Lane::Backlog, &all, None);
        let line: String = item_line(
            &rows[2].1,
            Lane::Backlog,
            &word,
            Lane::Backlog.color(&t),
            "",
            "",
            None,
            false,
            90,
            &t,
        )
        .spans
        .iter()
        .map(|s| s.content.as_ref())
        .collect();
        assert!(line.contains("p0") && line.contains("after #3"), "{line}");
        // Backlog #239: named by its number in the repository, not the global id;
        // one in another repository by that repository too.
        let mut here = item(20, 1);
        here.number = 2;
        let mut there = item(21, 1);
        there.number = 5;
        there.project = Some("/r/other".into());
        let mut waits = item(22, 1);
        waits.blocked_by = vec![20, 21, 99];
        let all = [here, there, waits.clone()];
        assert_eq!(
            tags(&waits, &waits.blocked_by, &all),
            ["#2", "other#5", "#99"]
        );

        let mut page = Page::default();
        let edit = |priority| Do::Edit {
            id: 3,
            kind: None,
            title: None,
            priority: Some(priority),
            cwd: None,
        };
        page.cursor = 1;
        assert_eq!(page.keys(b"+", &rows, &[], 7), [edit(Priority::P1)]);
        assert_eq!(page.keys(b"-", &rows, &[], 7), [edit(Priority::P3)]);
        page.cursor = 0;
        assert!(
            matches!(&page.keys(b"+", &rows, &[], 7)[..], [Do::Say(s)] if s.contains("already p0"))
        );
    }

    /// Backlog #579.
    #[test]
    fn angle_brackets_move_an_item_within_its_part_of_the_board() {
        let mut waits = item(4, 1);
        waits.blocked_by = vec![1];
        let mut waits_too = item(5, 1);
        waits_too.blocked_by = vec![1];
        let mut done = item(6, 1);
        done.status = ItemStatus::Shipped;
        let all = [item(1, 1), item(2, 1), item(3, 1), waits, waits_too, done];
        let rows = rows(&all, &[], 7);
        let ids: Vec<u32> = rows.iter().map(|(_, i)| i.id).collect();
        assert_eq!(ids, [1, 2, 3, 4, 5, 6]);
        let mut page = Page::default();
        let mut press = |at: usize, keys: &[u8]| {
            page.cursor = at;
            page.keys(keys, &rows, &[], 7)
        };
        assert_eq!(press(2, b"<"), [Do::Place(3, PlaceAt::Before { id: 2 })]);
        // Held down, and past the end: as far as its part goes.
        assert_eq!(press(2, b"<<<<"), [Do::Place(3, PlaceAt::Top)]);
        assert_eq!(press(0, b">"), [Do::Place(1, PlaceAt::Before { id: 3 })]);
        assert_eq!(press(0, b">>>"), [Do::Place(1, PlaceAt::After { id: 3 })]);
        // The top of what waits isn't the top of everything.
        assert_eq!(press(4, b"<"), [Do::Place(5, PlaceAt::Before { id: 4 })]);
        for (at, key, says) in [
            (0, b"<", "already first"),
            (2, b">", "already last"),
            (3, b"<", "already first"),
            (5, b"<", "is done"),
        ] {
            assert!(matches!(&press(at, key)[..], [Do::Say(s)] if s.contains(says)));
        }
        page.cursor = 1;
        page.search.query = "x".into();
        assert!(
            matches!(&page.keys(b"<", &rows, &[], 7)[..], [Do::Say(s)] if s.contains("search"))
        );
    }

    #[test]
    fn a_placed_item_says_so_and_p_puts_it_back() {
        let mut i = item(1, 1);
        let said = |i: &Item| -> String {
            detail_lines(
                i,
                Lane::Backlog,
                Some("ready"),
                true,
                None,
                None,
                &[],
                0,
                &crate::theme::DRACULA,
            )
            .iter()
            .flat_map(|l| l.spans.iter().map(|s| s.content.to_string()))
            .collect()
        };
        let press = |i: &Item| Page::default().keys(b"P", &[(Lane::Backlog, i.clone())], &[], 7);
        assert!(!said(&i).contains("placed by you"));
        assert!(matches!(&press(&i)[..], [Do::Say(_)]));
        i.place = Some(valkyrie_proto::Placed { band: 0, at: 1 });
        assert!(said(&i).contains("P puts it back in priority order"));
        assert_eq!(press(&i), [Do::Place(1, PlaceAt::Priority)]);
    }
}
