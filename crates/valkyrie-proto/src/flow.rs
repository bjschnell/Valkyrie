//! Flow (backlog #538): the work in flight as a graph. Each feature is an
//! orchestrator with a branch for every piece under way, each item on its own is
//! one branch, and every branch runs through the same four stages. Worked out
//! from what clients already hold; the web app mirrors it (web/src/lib/flow.ts).

use crate::backlog::{Item, ItemStatus, features, order};
use crate::{AgentState, PieceReview, PrState, SessionId, SessionInfo, Stage, WatchedPr, WorkSide};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Finished pieces a feature still draws; the rest are a count.
pub const FINISHED_DRAWN: usize = 3;
/// Pieces nobody has started that a panel names; the rest are a count.
pub const AHEAD_DRAWN: usize = 5;

/// Where a branch is. The eight stages of a wrap-up (`Stage`) folded into the
/// four a graph can show at a glance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FlowStage {
    Design,
    Building,
    PrOpen,
    Done,
}

impl FlowStage {
    pub const ALL: [FlowStage; 4] = [Self::Design, Self::Building, Self::PrOpen, Self::Done];

    pub fn label(self) -> &'static str {
        match self {
            Self::Design => "Design",
            Self::Building => "In progress",
            Self::PrOpen => "PR open",
            Self::Done => "Done",
        }
    }

    fn of(stage: Stage) -> Self {
        match stage {
            Stage::Shaping | Stage::Planning => Self::Design,
            Stage::Building | Stage::Verifying => Self::Building,
            Stage::InPr | Stage::YourReview => Self::PrOpen,
            Stage::Merged | Stage::Shipped => Self::Done,
        }
    }
}

/// What's happening at a branch's current stage: whose move it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlowState {
    /// An agent's turn is running right now, and never otherwise.
    Working,
    /// Nobody's move: CI is running, or a rate limit is waited out.
    Waiting,
    NeedsYou,
    Blocked,
    /// Its work ended partway: interrupted, gone quiet mid-turn, not committed or
    /// pushed, or its pull request closed without merging.
    Stopped,
    /// Its agent finished with no pull request to say so (a spike, say), or nobody is
    /// on it: what it left is for the user to look at.
    Review,
    Done,
}

/// One item's way through the stages.
#[derive(Debug, Clone, PartialEq)]
pub struct Branch<'a> {
    pub item: &'a Item,
    /// The live session on it.
    pub session: Option<&'a SessionInfo>,
    pub stage: FlowStage,
    pub state: FlowState,
    /// What it's doing, or what it waits for; may be empty. For `Review`, how the
    /// agent left it, which `line` leaves out.
    pub detail: String,
    /// When it entered `state` (ms since the epoch), where that's known.
    pub since_ms: Option<u64>,
}

impl Branch<'_> {
    /// The words under its circle: "Running 12m, tests 41/50", "You: merge PR
    /// #523". `age` writes the time since a moment, as the client does elsewhere.
    pub fn line(&self, age: impl Fn(u64) -> String) -> String {
        line(self.state, &self.detail, self.since_ms, age)
    }
}

/// `Branch::line`, for a tile too (`crate::tiles`).
pub(crate) fn line(
    state: FlowState,
    detail: &str,
    since_ms: Option<u64>,
    age: impl Fn(u64) -> String,
) -> String {
    let age = since_ms.map(age);
    let ago = age.as_ref().map_or(String::new(), |a| format!(" {a} ago"));
    let timed = |head: String| match detail.is_empty() {
        true => head,
        false => format!("{head}, {detail}"),
    };
    let said = |word: &str| match detail.is_empty() {
        true => word.to_owned(),
        false => format!("{word}: {detail}"),
    };
    match state {
        FlowState::Working => timed(match age {
            Some(a) => format!("Running {a}"),
            None => "Running".into(),
        }),
        FlowState::Stopped => timed(format!("Stopped{ago}")),
        FlowState::Review => "To review".into(),
        FlowState::Waiting => said("Waiting"),
        FlowState::NeedsYou => said("You"),
        FlowState::Blocked => said("Blocked"),
        FlowState::Done => format!("{detail}{ago}"),
    }
}

/// What heads a panel.
#[derive(Debug, Clone, PartialEq)]
pub enum Head<'a> {
    /// An item with pieces: its live session is the orchestrator, and `None` when
    /// there's none, which the graph shows as off.
    Feature {
        root: &'a Item,
        orchestrator: Option<Branch<'a>>,
    },
    /// Items that come after one another with no item over them all, so there's
    /// nothing to orchestrate: named for the first.
    Chain { root: &'a Item },
    /// One item on its own.
    Single,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Panel<'a> {
    pub head: Head<'a>,
    /// What's under way, the oldest first, then the newest finished.
    pub branches: Vec<Branch<'a>>,
    /// Finished pieces not drawn.
    pub finished: usize,
    /// Pieces nobody has started, in the order to work them.
    pub ahead: Vec<Ahead<'a>>,
}

/// A piece nobody has started.
#[derive(Debug, Clone, PartialEq)]
pub struct Ahead<'a> {
    pub item: &'a Item,
    /// The numbers of what it comes after, unfinished.
    pub after: Vec<u32>,
}

impl Ahead<'_> {
    /// Where it stands: "Next", "After #402", "To accept".
    pub fn word(&self) -> String {
        if self.item.status == ItemStatus::Proposed {
            return "To accept".into();
        }
        if self.after.is_empty() {
            return if self.item.kept() { "Yours" } else { "Next" }.into();
        }
        let after: Vec<String> = self.after.iter().map(|n| format!("#{n}")).collect();
        let yours = if self.item.kept() {
            "Yours, after"
        } else {
            "After"
        };
        format!("{yours} {}", after.join(", "))
    }
}

impl<'a> Panel<'a> {
    /// The item it's named for.
    pub fn root(&self) -> &'a Item {
        match &self.head {
            Head::Feature { root, .. } | Head::Chain { root } => root,
            Head::Single => self.branches[0].item,
        }
    }

    /// How many branches are in each state, in the order to say them: yours first.
    pub fn tally(&self) -> Vec<(FlowState, usize)> {
        [
            FlowState::NeedsYou,
            FlowState::Blocked,
            FlowState::Stopped,
            FlowState::Review,
            FlowState::Waiting,
            FlowState::Working,
        ]
        .into_iter()
        .map(|s| (s, self.branches.iter().filter(|b| b.state == s).count()))
        .filter(|(_, n)| *n > 0)
        .collect()
    }
}

impl FlowState {
    /// The word a panel's tally says after its count.
    pub fn tally_word(self, n: usize) -> &'static str {
        match self {
            Self::NeedsYou if n == 1 => "needs you",
            Self::NeedsYou => "need you",
            Self::Blocked => "blocked",
            Self::Stopped => "stopped",
            Self::Review => "to review",
            Self::Waiting => "waiting",
            Self::Working => "running",
            Self::Done => "done",
        }
    }
}

/// What the graph is worked out from.
#[derive(Clone, Copy)]
pub struct Seen<'a> {
    pub items: &'a [Item],
    pub sessions: &'a [SessionInfo],
    /// The daemon's boot: an item's session ids count only on the one they're from.
    pub boot: u64,
    /// The supervisor's flags, by session: the reason each shows.
    pub flags: &'a HashMap<SessionId, String>,
    /// The PR poll's last read; empty until it's asked for.
    pub prs: &'a [WatchedPr],
    pub now_ms: u64,
}

/// Every panel: the features first, then the items on their own, each in the
/// order to work them.
pub fn flow<'a>(seen: Seen<'a>) -> Vec<Panel<'a>> {
    let items = seen.items;
    let by_order = order(items);
    let mut pieces: HashMap<u32, Vec<&'a Item>> = HashMap::new();
    let ids: HashMap<u32, &'a Item> = items.iter().map(|i| (i.id, i)).collect();
    for i in items {
        if let Some(p) = i.parent.filter(|p| ids.contains_key(p) && *p != i.id) {
            pieces.entry(p).or_default().push(i);
        }
    }
    let mut grouped: HashSet<u32> = HashSet::new();
    let mut heads: Vec<Panel<'a>> = Vec::new();
    for root in items {
        let Some(under) = pieces.get(&root.id) else {
            continue;
        };
        grouped.insert(root.id);
        grouped.extend(under.iter().map(|i| i.id));
        let orchestrator = session_of(root, &seen).map(|s| branch(root, Some(s), &seen));
        if root.closed() || (orchestrator.is_none() && !under.iter().any(|i| in_flight(i))) {
            continue;
        }
        let mut p = panel(Head::Feature { root, orchestrator }, under, &seen);
        hand_to_orchestrator(&mut p, &seen);
        let any = |s: &[FlowState]| p.branches.iter().any(|b| s.contains(&b.state));
        let busy = any(&[FlowState::Working]);
        let moving = busy || any(&[FlowState::Waiting, FlowState::NeedsYou]);
        if let Head::Feature {
            orchestrator: Some(o),
            ..
        } = &mut p.head
            && moving
            && matches!(o.state, FlowState::Stopped | FlowState::Review)
            && o.session.is_some_and(|s| {
                matches!(s.status.state, AgentState::ReviewReady | AgentState::Idle)
            })
        {
            // Between turns while its pieces move: that's its job, not a stop.
            let on = if busy {
                "its agents are working"
            } else {
                "news on its pieces"
            };
            (o.state, o.detail) = (FlowState::Waiting, on.into());
        }
        heads.push(p);
    }
    for f in features(items) {
        let nodes: Vec<&'a Item> = f
            .nodes
            .iter()
            .map(|(_, i)| *i)
            .filter(|i| !grouped.contains(&i.id))
            .collect();
        // One under way is an item on its own: the chain adds nothing to it.
        if nodes.iter().filter(|i| in_flight(i)).count() < 2 {
            continue;
        }
        grouped.extend(nodes.iter().map(|i| i.id));
        heads.push(panel(Head::Chain { root: nodes[0] }, &nodes, &seen));
    }
    heads.sort_by(|a, b| by_order(a.root(), b.root()));
    let mut singles: Vec<&'a Item> = items
        .iter()
        .filter(|i| !grouped.contains(&i.id) && in_flight(i))
        .collect();
    singles.sort_by(|a, b| by_order(a, b));
    heads.extend(
        singles
            .into_iter()
            .map(|i| panel(Head::Single, &[i], &seen)),
    );
    heads
}

/// How long a resting orchestrator has to pick up what a piece left before it's the
/// user's: past the five minutes a question of its own holds its news back.
pub const TAKES_MS: u64 = 6 * 60_000;

/// Whether what `piece`'s agent left on `item` is for the feature's orchestrator
/// `lead` to pick up, not the user (backlog #427, #574): while its turn runs, or
/// for `TAKES_MS` after either stopped. Not what it handed over in its wrap-up,
/// nor a dialog, which only the user can answer. A `review` of its pull request
/// that just settled is left for it too (backlog #571). A piece the user keeps is
/// theirs at once (backlog #572).
pub fn led(
    item: &Item,
    piece: Option<&SessionInfo>,
    review: Option<&PieceReview>,
    lead: &SessionInfo,
    now_ms: u64,
) -> bool {
    if item.kept()
        || piece.is_some_and(|s| s.id == lead.id || s.status.state == AgentState::NeedsInput)
    {
        return false;
    }
    let pr = item.pr.as_deref().and_then(pr_number);
    let handed = lead.wrap.as_ref().is_some_and(|w| {
        w.you
            .iter()
            .any(|y| names(y, item.number) || pr.is_some_and(|n| names(y, n)))
    });
    if handed {
        return false;
    }
    match lead.status.state {
        AgentState::Working => true,
        AgentState::ReviewReady | AgentState::Idle => {
            let stopped = piece.map_or(0, |s| s.status.since_ms);
            let left = stopped.max(review.map_or(0, |r| r.since_ms));
            now_ms.saturating_sub(left.max(lead.status.since_ms)) < TAKES_MS
        }
        _ => false,
    }
}

/// A piece that stopped or asks for something waits on the orchestrator while it's
/// `led`.
fn hand_to_orchestrator(p: &mut Panel, seen: &Seen) {
    let Head::Feature {
        orchestrator: Some(Branch {
            session: Some(lead),
            ..
        }),
        ..
    } = p.head
    else {
        return;
    };
    for b in &mut p.branches {
        let yours = matches!(
            b.state,
            FlowState::NeedsYou | FlowState::Stopped | FlowState::Review
        );
        let review = review_of(b.item, seen);
        if yours && led(b.item, b.session, review, lead, seen.now_ms) {
            (b.state, b.detail) = (FlowState::Waiting, "the feature orchestrator".into());
        }
    }
}

/// The review of `item`'s pull request, as last heard.
fn review_of<'a>(item: &Item, seen: &Seen<'a>) -> Option<&'a PieceReview> {
    let url = item.pr.as_deref()?;
    seen.prs.iter().find(|p| p.url == url)?.review.as_ref()
}

/// The open pull requests nobody is asked to merge yet, whatever their review says
/// (backlog #592), each with its repository: their checks are running, or the poll
/// hasn't read them since an item recorded them. One it can't read is no reason to
/// wait: that may never end.
pub fn unchecked<'a>(
    items: &'a [Item],
    prs: &'a [WatchedPr],
) -> impl Iterator<Item = (Option<&'a Path>, &'a str)> {
    let running = prs
        .iter()
        .filter(|p| p.state == PrState::Pending)
        .map(|p| (Some(p.project.as_path()), p.url.as_str()));
    let unread = items
        .iter()
        .filter(|i| !i.closed() && !i.pr_merged && !i.pr_closed)
        .filter_map(|i| Some((i.project.as_deref(), i.pr.as_deref()?)))
        .filter(|(_, url)| !prs.iter().any(|p| p.url == *url));
    running.chain(unread)
}

/// What the merge of `p` waits for beside its checks: the review of a feature's
/// piece, then what GitHub itself refuses it for, a draft or a required review not
/// given (backlog #816). `None` when you can be asked for it.
pub fn held(p: &WatchedPr) -> Option<String> {
    let review = p.review.as_ref().filter(|r| r.holds);
    review
        .map(|r| r.note.clone())
        .or_else(|| p.approval.as_ref()?.holds(&pr_name(&p.url)))
}

/// Whether `text` asks you for a merge ("merge PR #12") that waits on a review or
/// on checks: every pull request it names is one of `held`, or it names none and
/// `own` is.
pub fn merge_waits(text: &str, own: Option<u32>, held: &[u32]) -> bool {
    if held.is_empty() || !text.trim_start().to_lowercase().starts_with("merge") {
        return false;
    }
    let mut named = text
        .split('#')
        .skip(1)
        .filter_map(|t| {
            let end = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
            t[..end].parse::<u32>().ok()
        })
        .peekable();
    match named.peek() {
        None => own.is_some_and(|n| held.contains(&n)),
        Some(_) => named.all(|n| held.contains(&n)),
    }
}

/// Whether `text` names `#n`, and not `#n` as the start of a longer number.
pub fn names(text: &str, n: u32) -> bool {
    let tag = format!("#{n}");
    text.match_indices(&tag)
        .any(|(at, _)| !text[at + tag.len()..].starts_with(|c: char| c.is_ascii_digit()))
}

fn panel<'a>(head: Head<'a>, items: &[&'a Item], seen: &Seen<'a>) -> Panel<'a> {
    let mut going: Vec<&'a Item> = items.iter().copied().filter(|i| in_flight(i)).collect();
    going.sort_by_key(|i| i.id);
    let closed = items.iter().filter(|i| i.closed()).count();
    let mut shipped: Vec<&'a Item> = items
        .iter()
        .copied()
        .filter(|i| i.status == ItemStatus::Shipped)
        .collect();
    shipped.sort_by_key(|i| std::cmp::Reverse((i.updated, i.id)));
    shipped.truncate(FINISHED_DRAWN);
    let mut ahead: Vec<Ahead<'a>> = items
        .iter()
        .filter(|i| !i.closed() && !in_flight(i))
        .map(|i| {
            let waits = i.waiting_on(seen.items);
            let on = seen.items.iter().filter(|x| waits.contains(&x.id));
            Ahead {
                item: i,
                after: on.map(|x| x.number).collect(),
            }
        })
        .collect();
    let by_order = order(seen.items);
    ahead.sort_by(|a, b| by_order(a.item, b.item));
    Panel {
        head,
        finished: closed - shipped.len(),
        ahead,
        branches: going
            .into_iter()
            .chain(shipped)
            .map(|i| branch(i, session_of(i, seen), seen))
            .collect(),
    }
}

/// Under way: started or with a pull request, and not finished. One an agent only
/// proposed waits for the user, so it isn't.
pub fn in_flight(i: &Item) -> bool {
    let accepted = i.status == ItemStatus::Open || i.agent_filed();
    accepted && (i.pr.is_some() || !i.sessions.is_empty())
}

/// Whether `item` is under way and `flow` draws it: not a piece of a closed feature.
pub fn in_flow(item: &Item, seen: Seen) -> bool {
    let draws = |p: &Panel| {
        matches!(&p.head, Head::Feature { root, .. } if root.id == item.id)
            || p.branches.iter().any(|b| b.item.id == item.id)
    };
    in_flight(item) && flow(seen).iter().any(draws)
}

/// The newest of an item's sessions still running.
fn session_of<'a>(item: &Item, seen: &Seen<'a>) -> Option<&'a SessionInfo> {
    if item.boot != seen.boot {
        return None;
    }
    item.sessions.iter().rev().find_map(|id| {
        seen.sessions
            .iter()
            .find(|s| s.id == *id && s.exited.is_none())
    })
}

/// Whether `session` is on `item` now, rather than gone on to one it joined later:
/// its state and stage are then the later one's.
pub(crate) fn still_on(item: &Item, session: SessionId, seen: &Seen) -> bool {
    let at = item.joined_at(session).unwrap_or(0);
    !seen.items.iter().any(|i| {
        i.id != item.id
            && i.boot == seen.boot
            && i.parent != Some(item.id)
            && i.sessions.contains(&session)
            && i.joined_at(session).unwrap_or(0) > at
    })
}

pub fn pr_number(url: &str) -> Option<u32> {
    let (_, n) = url.rsplit_once("/pull/")?;
    n.trim_end_matches('/').parse().ok()
}

/// `PR #523` from its URL.
pub(crate) fn pr_name(url: &str) -> String {
    pr_number(url).map_or_else(|| "the PR".into(), |n| format!("PR #{n}"))
}

const CLOSED: &str = "PR closed without merging";

/// Where one item stands, for the lists that show it on its own: Backlog and
/// Features say the state Flow does (backlog #688). `None` when it isn't under way.
pub fn stands<'a>(item: &'a Item, seen: &Seen<'a>) -> Option<Branch<'a>> {
    in_flight(item).then(|| branch(item, session_of(item, seen), seen))
}

/// Whether the agent on `item` stopped to ask the user something before building it, to
/// approve its plan, say: theirs to answer, with nothing to review yet (backlog #753).
/// A flag on it doesn't change that.
pub fn asks_at_design(item: &Item, items: &[Item], sessions: &[SessionInfo], boot: u64) -> bool {
    let flags = HashMap::new();
    let seen = Seen {
        items,
        sessions,
        boot,
        flags: &flags,
        prs: &[],
        now_ms: 0,
    };
    in_flight(item) && {
        let b = branch(item, session_of(item, &seen), &seen);
        b.stage == FlowStage::Design && b.state == FlowState::NeedsYou
    }
}

/// The supervisor's flag on it, in its first words, when that's what blocks it.
pub fn flag_word<'a>(at: &Branch, seen: &Seen<'a>) -> Option<&'a str> {
    let s = at.session.filter(|_| at.state == FlowState::Blocked)?;
    seen.flags.get(&s.id)?.split(':').next()
}

/// The word for work under way, in every list that shows an item on its own (Backlog,
/// Features, `valk todo list`). They don't read a pull request's checks, so one that's
/// open says so, and Flow says whose move it is.
pub fn word(item: &Item, state: FlowState, flag: Option<&str>) -> String {
    match state {
        FlowState::Waiting if pr_waits(item, state) => {
            match item.pr.as_deref().and_then(pr_number) {
                Some(n) => format!("PR #{n} open"),
                None => "PR open".into(),
            }
        }
        FlowState::Blocked => flag.unwrap_or("blocked").into(),
        FlowState::Done => "merged".into(),
        state => state.tally_word(1).into(),
    }
}

/// Its pull request is open and it's nobody's move, as far as those lists know.
pub fn pr_waits(item: &Item, state: FlowState) -> bool {
    state == FlowState::Waiting && item.pr.is_some() && !item.pr_closed
}

pub(crate) fn branch<'a>(
    item: &'a Item,
    live: Option<&'a SessionInfo>,
    seen: &Seen<'a>,
) -> Branch<'a> {
    let made = |stage, state, detail: String, since_ms| Branch {
        item,
        session: live,
        stage,
        state,
        detail,
        since_ms,
    };
    // Merged and not shipped yet is the user's, as Needs you has it (`moves.rs`), while
    // the agent that did it rests on it. With pieces open it ships after them, by itself.
    let to_ship = || {
        let s = live.filter(|s| still_on(item, s.id, seen))?;
        let open = |i: &Item| i.parent == Some(item.id) && i.id != item.id && !i.closed();
        let rests = !item.closed()
            && mid_turn(s, false, seen).is_none()
            && !crate::tiles::moved_on(item, s, seen)
            && !seen.items.iter().any(open);
        rests.then(|| {
            let (ship, since) = (format!("ship #{}", item.number), s.status.since_ms);
            made(FlowStage::Done, FlowState::NeedsYou, ship, Some(since))
        })
    };
    if item.closed() || item.pr_merged {
        if let Some(b) = to_ship() {
            return b;
        }
        let word = match item.status {
            ItemStatus::Shipped => "Shipped",
            ItemStatus::Dropped => "Dropped",
            _ => "Merged",
        };
        let at = Some(item.updated * 1000);
        return made(FlowStage::Done, FlowState::Done, word.into(), at);
    }
    let on = live.filter(|s| still_on(item, s.id, seen));
    let open_pr = item.pr.as_deref().filter(|_| !item.pr_closed);
    // A wrap-up from before it joined this item is about another one.
    let joined_ms = on.and_then(|s| item.joined_at(s.id)).unwrap_or(0) * 1000;
    let wrap = on
        .and_then(|s| s.wrap.as_ref())
        .filter(|w| w.at_ms >= joined_ms);
    let work = on.and_then(|s| s.work.as_ref());
    let stage = match (open_pr, work.and_then(|w| w.stage), wrap) {
        // The checked stage, then the PR, are facts; the wrap-up is what it said.
        (_, Some(s), _) => FlowStage::of(s),
        (Some(_), ..) => FlowStage::PrOpen,
        (None, None, Some(w)) => w.stage.map_or(FlowStage::Building, FlowStage::of),
        (None, None, None) => FlowStage::Building,
    };
    if stage == FlowStage::Done {
        return to_ship().unwrap_or_else(|| made(stage, FlowState::Done, "Merged".into(), None));
    }
    let of_pr = || {
        let url = open_pr?;
        let name = pr_name(url);
        Some(match seen.prs.iter().find(|p| p.url == url) {
            Some(p) => match p.state {
                PrState::Red | PrState::Conflicting => (FlowState::Blocked, p.detail.clone()),
                PrState::Pending => (FlowState::Waiting, format!("checks on {name}")),
                PrState::Green => match (held(p), &p.review) {
                    (Some(why), _) => (FlowState::Waiting, why),
                    (None, Some(r)) => (FlowState::NeedsYou, format!("merge {name} ({})", r.note)),
                    (None, None) => (FlowState::NeedsYou, format!("merge {name}")),
                },
                PrState::Unknown => (FlowState::Waiting, format!("{name} open")),
            },
            None => (FlowState::Waiting, format!("{name} open")),
        })
    };
    let waits: Vec<u32> = seen
        .prs
        .iter()
        .filter(|p| Some(&p.project) == item.project.as_ref())
        .filter(|p| held(p).is_some())
        .map(|p| p.url.as_str())
        .chain(
            unchecked(seen.items, seen.prs)
                .filter(|(project, _)| *project == item.project.as_deref())
                .map(|(_, url)| url),
        )
        .filter_map(pr_number)
        .collect();
    let Some(s) = on else {
        let (state, detail) = of_pr().unwrap_or_else(|| match item.pr_closed {
            true => (FlowState::Stopped, CLOSED.into()),
            false => match &item.stopped {
                Some(why) => (FlowState::Stopped, why.clone()),
                None => (FlowState::Review, "no agent on it".into()),
            },
        });
        return made(stage, state, detail, None);
    };
    let since = Some(s.status.since_ms);
    let checking = wrap.is_some_and(|w| w.stage == Some(Stage::Verifying));
    let (state, detail) = mid_turn(s, checking, seen).unwrap_or_else(|| {
        let you = work
            .map(|w| &w.you)
            .filter(|y| !y.is_empty())
            .or(wrap.filter(|w| !w.was).map(|w| &w.you))
            .into_iter()
            .flatten()
            .find(|y| !merge_waits(y, item.pr.as_deref().and_then(pr_number), &waits))
            .cloned();
        let asked = work.is_some_and(|w| w.side == Some(WorkSide::AskedYou));
        if let Some(you) = you.clone().filter(|_| asked) {
            (FlowState::NeedsYou, you)
        } else if let Some((FlowState::Blocked, why)) = of_pr() {
            (FlowState::Blocked, why)
        } else if let Some(you) = you {
            (FlowState::NeedsYou, you)
        } else if let Some(pr) = of_pr() {
            pr
        } else {
            let why = work
                .filter(|w| w.side == Some(WorkSide::Stalled))
                .map(|w| w.line.trim_start_matches("stalled: ").to_owned())
                .or(item.pr_closed.then(|| CLOSED.into()));
            match why {
                Some(why) => (FlowState::Stopped, why),
                None => (FlowState::Review, "its turn ended".into()),
            }
        }
    });
    made(stage, state, detail, since)
}

/// What a session's own state says, whatever it works on; `None` once its turn ended.
pub(crate) fn mid_turn(
    s: &SessionInfo,
    checking: bool,
    seen: &Seen,
) -> Option<(FlowState, String)> {
    let summary = s.status.summary.clone().unwrap_or_default();
    let flag = seen.flags.get(&s.id);
    Some(match s.status.state {
        AgentState::NeedsInput if summary.is_empty() => {
            (FlowState::NeedsYou, "answer its question".into())
        }
        AgentState::NeedsInput => (FlowState::NeedsYou, summary),
        // What's stuck comes first, a turn running or not: only a dialog is before it.
        _ if flag.is_some() => (FlowState::Blocked, flag.cloned().unwrap_or_default()),
        AgentState::Working => {
            let what = match &s.report {
                Some(r) => r.clone(),
                None if checking => "verifying".into(),
                None => String::new(),
            };
            (FlowState::Working, what)
        }
        AgentState::Blocked => (FlowState::Blocked, summary),
        AgentState::Paused => (FlowState::Waiting, "rate limit to reset".into()),
        AgentState::Stale => (FlowState::Stopped, "no output".into()),
        AgentState::Interrupted => (FlowState::Stopped, "interrupted".into()),
        AgentState::ReviewReady | AgentState::Idle | AgentState::Exited | AgentState::Unknown => {
            return None;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AgentStatus, Work, Wrap};
    use serde_json::json;

    const BOOT: u64 = 7;

    fn item(id: u32) -> Item {
        serde_json::from_value(json!({
            "id": id, "number": id + 400, "title": format!("item {id}"), "project": "/w/a",
            "boot": BOOT, "created": 1, "updated": id,
        }))
        .unwrap()
    }

    /// Item `id` with session `s` on it since second 10.
    fn on(id: u32, s: SessionId) -> Item {
        let mut i = item(id);
        i.sessions = vec![s];
        i.join(s, 10);
        i
    }

    fn piece(mut i: Item, parent: u32) -> Item {
        i.parent = Some(parent);
        i
    }

    fn pr(mut i: Item, n: u32) -> Item {
        i.pr = Some(format!("https://github.com/o/r/pull/{n}"));
        i
    }

    fn session(id: SessionId, state: AgentState) -> SessionInfo {
        let mut status = AgentStatus::new("claude", 60_000);
        status.state = state;
        serde_json::from_value(json!({
            "id": id, "name": format!("s{id}"), "command": ["claude"], "cwd": "/w/a",
            "created_unix": 1, "clients": 0, "status": status,
        }))
        .unwrap()
    }

    fn watched(n: u32, state: PrState, detail: &str) -> WatchedPr {
        serde_json::from_value(json!({
            "url": format!("https://github.com/o/r/pull/{n}"), "project": "/w/a",
            "state": state, "detail": detail, "read_at": 1,
        }))
        .unwrap()
    }

    struct World {
        items: Vec<Item>,
        sessions: Vec<SessionInfo>,
        flags: HashMap<SessionId, String>,
        prs: Vec<WatchedPr>,
        now_ms: u64,
    }

    impl World {
        fn new(items: Vec<Item>, sessions: Vec<SessionInfo>) -> Self {
            World {
                items,
                sessions,
                flags: HashMap::new(),
                prs: Vec::new(),
                // Long after every session's last move.
                now_ms: 600_000,
            }
        }
        fn flow(&self) -> Vec<Panel<'_>> {
            flow(Seen {
                items: &self.items,
                sessions: &self.sessions,
                boot: BOOT,
                flags: &self.flags,
                prs: &self.prs,
                now_ms: self.now_ms,
            })
        }
        /// The only branch: its stage, state and line, five minutes in.
        fn one(&self) -> (FlowStage, FlowState, String) {
            let p = self.flow();
            assert_eq!((p.len(), p[0].branches.len()), (1, 1), "{p:#?}");
            let b = &p[0].branches[0];
            (b.stage, b.state, b.line(|_| "5m".into()))
        }
    }

    #[test]
    fn a_feature_has_its_orchestrator_and_a_branch_for_each_piece_under_way() {
        let mut shipped: Vec<Item> = (20..25).map(|i| piece(item(i), 1)).collect();
        for i in &mut shipped {
            i.status = ItemStatus::Shipped;
        }
        let mut waits = piece(item(4), 1);
        waits.blocked_by = vec![2];
        let mut items = vec![
            on(1, 9),
            piece(on(2, 8), 1),
            piece(item(3), 1),
            waits,
            on(6, 5),
        ];
        items.extend(shipped);
        let mut w = World::new(
            items,
            vec![
                session(9, AgentState::Working),
                session(8, AgentState::Working),
                session(5, AgentState::Working),
            ],
        );
        let panels = w.flow();
        assert_eq!(panels.len(), 2);
        let p = &panels[0];
        let Head::Feature { root, orchestrator } = &p.head else {
            panic!("{p:?}")
        };
        assert_eq!(root.id, 1);
        assert_eq!(orchestrator.as_ref().unwrap().state, FlowState::Working);
        let ids: Vec<u32> = p.branches.iter().map(|b| b.item.id).collect();
        assert_eq!(
            ids,
            [2, 24, 23, 22],
            "under way, then the newest three finished"
        );
        assert_eq!(p.finished, 2);
        let ahead: Vec<_> = p.ahead.iter().map(|a| (a.item.id, a.word())).collect();
        assert_eq!(ahead, [(3, "Next".into()), (4, "After #402".into())]);
        assert_eq!(p.tally(), [(FlowState::Working, 1)]);
        assert_eq!(
            (&panels[1].head, panels[1].root().id),
            (&Head::Single, 6),
            "an item on its own comes after"
        );

        // Between turns while its agents work, it isn't stopped.
        w.sessions[0].status.state = AgentState::Idle;
        let Head::Feature { orchestrator, .. } = &w.flow()[0].head else {
            panic!()
        };
        assert_eq!(orchestrator.as_ref().unwrap().state, FlowState::Waiting);

        // Its session gone, the root is still there: off.
        w.sessions.remove(0);
        let panels = w.flow();
        assert!(matches!(
            panels[0].head,
            Head::Feature {
                orchestrator: None,
                ..
            }
        ));
    }

    /// While the orchestrator works, what its pieces' agents left is its to pick
    /// up; what it handed over, and a dialog, stay the user's (backlog #427).
    #[test]
    fn a_piece_waits_on_an_orchestrator_at_work() {
        let mut w = World::new(
            vec![
                on(1, 9),
                piece(pr(on(2, 8), 12), 1),
                piece(on(3, 7), 1),
                piece(on(4, 6), 1),
            ],
            vec![
                session(9, AgentState::Working),
                session(8, AgentState::Idle),
                session(7, AgentState::Idle),
                session(6, AgentState::NeedsInput),
            ],
        );
        w.prs = vec![watched(12, PrState::Green, "")];
        let states = |w: &World| -> Vec<(FlowState, String)> {
            let p = w.flow();
            let b = p[0].branches.iter();
            b.map(|b| (b.state, b.detail.clone())).collect()
        };
        let its = (FlowState::Waiting, "the feature orchestrator".to_owned());
        let now = states(&w);
        assert_eq!((&now[0], &now[1]), (&its, &its));
        assert_eq!(now[2].0, FlowState::NeedsYou, "a dialog is the user's");
        // It checked the PR and said so: the user's to merge. `#123` isn't `#12`.
        for (you, left) in [
            ("merge PR #123", FlowState::Waiting),
            ("merge PR #12", FlowState::NeedsYou),
        ] {
            w.sessions[0].wrap = Some(Wrap {
                you: vec![you.into()],
                ..Default::default()
            });
            assert_eq!(states(&w)[0].0, left, "{you}");
        }
        // One the user keeps is theirs at once (backlog #572).
        w.sessions[0].wrap = None;
        w.items[1].mine = true;
        let now = states(&w);
        assert_eq!(now[0], (FlowState::NeedsYou, "merge PR #12".into()));
        assert_eq!(now[1], its);
        w.items[1].mine = false;
        // Its turn over, what it left is the user's, and it waits for news.
        w.sessions[0].status.state = AgentState::Idle;
        let now = states(&w);
        assert_eq!(now[0], (FlowState::NeedsYou, "merge PR #12".into()));
        assert_eq!(now[1].0, FlowState::Review);
        assert_eq!(w.flow()[0].tally()[1], (FlowState::Review, 1));
        let panels = w.flow();
        let Head::Feature { orchestrator, .. } = &panels[0].head else {
            panic!()
        };
        assert_eq!(orchestrator.as_ref().unwrap().state, FlowState::Waiting);

        // Just stopped, it can still be woken for them (backlog #574); not at a
        // dialog of its own.
        drop(panels);
        w.now_ms = 60_000 + 5 * 60_000;
        let now = states(&w);
        assert_eq!((&now[0], &now[1]), (&its, &its));
        assert_eq!(now[2].0, FlowState::NeedsYou);
        w.sessions[0].status.state = AgentState::NeedsInput;
        assert_eq!(states(&w)[0].0, FlowState::NeedsYou);
    }

    #[test]
    fn only_work_under_way_is_drawn() {
        let mut proposed = on(3, 8);
        proposed.status = ItemStatus::Proposed;
        let mut dropped = on(4, 8);
        dropped.status = ItemStatus::Dropped;
        let w = World::new(
            vec![item(1), piece(item(2), 1), proposed, dropped],
            vec![session(8, AgentState::Working)],
        );
        assert!(w.flow().is_empty());
    }

    /// Backlog #571: you aren't asked to merge a piece while it's reviewed, with an
    /// orchestrator or without; settled, its orchestrator gets to it first.
    #[test]
    fn a_review_holds_the_merge_until_it_settles() {
        let one = pr(piece(on(2, 8), 1), 12);
        let mut w = World::new(
            vec![on(1, 9), one],
            vec![session(9, AgentState::Idle), session(8, AgentState::Idle)],
        );
        w.prs = vec![watched(12, PrState::Green, "")];
        let review = |holds, note: &str, since_ms| {
            Some(PieceReview {
                holds,
                note: note.into(),
                since_ms,
            })
        };
        let at = |w: &World| {
            let b = w.flow()[0].branches[0].clone();
            (b.state, b.detail)
        };
        w.prs[0].review = review(true, "review of PR #12", 590_000);
        let waits = (FlowState::Waiting, "review of PR #12".to_owned());
        assert_eq!(at(&w), waits);
        // Its wrap-up asks for the merge all the same.
        w.sessions[1].wrap = Some(Wrap {
            you: vec!["merge PR #12".into()],
            at_ms: 60_000,
            ..Default::default()
        });
        assert_eq!(at(&w), waits);
        // So does its orchestrator's, with another that's ready.
        w.sessions[0].wrap = w.sessions[1].wrap.clone();
        let lead_asks = |w: &World| match &w.flow()[0].head {
            Head::Feature { orchestrator, .. } => orchestrator.as_ref().unwrap().state,
            _ => panic!(),
        };
        assert_eq!(lead_asks(&w), FlowState::Waiting);
        w.sessions[0].wrap.as_mut().unwrap().you = vec!["merge PR #12, then #13".into()];
        assert_eq!(lead_asks(&w), FlowState::NeedsYou);
        w.sessions[0].wrap = None;
        let lead = w.sessions.remove(0);
        assert_eq!(at(&w), waits);
        w.sessions[0].wrap = None;
        w.prs[0].review = review(false, "reviewed", 590_000);
        let yours = (FlowState::NeedsYou, "merge PR #12 (reviewed)".to_owned());
        assert_eq!(at(&w), yours);
        w.sessions.push(lead);
        assert_eq!(
            at(&w),
            (FlowState::Waiting, "the feature orchestrator".into())
        );
        w.now_ms += TAKES_MS;
        assert_eq!(at(&w), yours);
    }

    #[test]
    fn a_chain_without_a_parent_has_no_orchestrator() {
        let mut second = on(2, 8);
        second.blocked_by = vec![1];
        let mut w = World::new(vec![pr(item(1), 5), second], Vec::new());
        let panels = w.flow();
        assert_eq!(panels.len(), 1);
        assert!(matches!(panels[0].head, Head::Chain { root } if root.id == 1));
        // With one of them not under way, the other stands alone.
        w.items[0].pr = None;
        assert_eq!(w.flow()[0].head, Head::Single);
    }

    #[test]
    fn working_is_said_only_while_a_turn_runs() {
        let at = |state| World::new(vec![on(1, 8)], vec![session(8, state)]).one();
        use FlowStage::Building;
        assert_eq!(
            at(AgentState::Working),
            (Building, FlowState::Working, "Running 5m".into())
        );
        assert_eq!(
            at(AgentState::Stale),
            (
                Building,
                FlowState::Stopped,
                "Stopped 5m ago, no output".into()
            )
        );
        assert_eq!(
            at(AgentState::Idle),
            (Building, FlowState::Review, "To review".into()),
            "finished, with no pull request"
        );
        assert_eq!(at(AgentState::Interrupted).2, "Stopped 5m ago, interrupted");
        assert_eq!(at(AgentState::Paused).2, "Waiting: rate limit to reset");
        assert_eq!(at(AgentState::NeedsInput).2, "You: answer its question");
        assert_eq!(at(AgentState::Blocked).1, FlowState::Blocked);
        assert_eq!(World::new(vec![on(1, 8)], vec![]).one().2, "To review");
    }

    #[test]
    fn a_live_status_says_what_the_agent_does_and_the_last_wrap_its_stage() {
        let mut s = session(8, AgentState::Working);
        s.wrap = Some(Wrap {
            stage: Some(Stage::Verifying),
            at_ms: 20_000,
            was: true,
            ..Wrap::default()
        });
        let mut w = World::new(vec![on(1, 8)], vec![s]);
        assert_eq!(w.one().2, "Running 5m, verifying");
        w.sessions[0].report = Some("tests 41/50".into());
        assert_eq!(w.one().2, "Running 5m, tests 41/50");
        w.sessions[0].wrap.as_mut().unwrap().stage = Some(Stage::Planning);
        assert_eq!(w.one().0, FlowStage::Design);
        // A wrap-up from before it joined this item was about another.
        w.sessions[0].wrap.as_mut().unwrap().at_ms = 5_000;
        assert_eq!(w.one().0, FlowStage::Building);
    }

    #[test]
    fn a_pr_says_whose_move_it_is() {
        let mut w = World::new(vec![pr(on(1, 8), 5)], vec![session(8, AgentState::Idle)]);
        let mut at = |state, detail: &str| {
            w.prs = vec![watched(5, state, detail)];
            w.one()
        };
        use FlowStage::PrOpen;
        assert_eq!(
            at(PrState::Green, ""),
            (PrOpen, FlowState::NeedsYou, "You: merge PR #5".into())
        );
        assert_eq!(
            at(PrState::Pending, ""),
            (
                PrOpen,
                FlowState::Waiting,
                "Waiting: checks on PR #5".into()
            )
        );
        assert_eq!(
            at(PrState::Red, "CI red on PR #5: web"),
            (
                PrOpen,
                FlowState::Blocked,
                "Blocked: CI red on PR #5: web".into()
            )
        );
        // Red, but its agent is on it: working.
        w.sessions[0].status.state = AgentState::Working;
        assert_eq!(w.one().1, FlowState::Working);
        // Nobody on it: the PR still says.
        w.sessions.clear();
        assert_eq!(w.one().1, FlowState::Blocked);
        w.prs.clear();
        assert_eq!(w.one().2, "Waiting: PR #5 open");
        w.items[0].pr_closed = true;
        assert_eq!(
            w.one(),
            (
                FlowStage::Building,
                FlowState::Stopped,
                "Stopped, PR closed without merging".into()
            )
        );
        w.sessions = vec![session(8, AgentState::Idle)];
        assert_eq!(w.one().2, "Stopped 5m ago, PR closed without merging");
        w.sessions.clear();
        w.items[0].pr_merged = true;
        assert_eq!(
            w.one(),
            (FlowStage::Done, FlowState::Done, "Merged 5m ago".into())
        );
    }

    /// Backlog #592: a merge the wrap-up asks for waits for the PR's checks, and for
    /// its first read; what else it asks doesn't.
    #[test]
    fn a_merge_waits_for_the_checks() {
        let mut s = session(8, AgentState::Idle);
        let asks = |you: &[&str]| {
            Some(Wrap {
                you: you.iter().map(|y| (*y).to_owned()).collect(),
                at_ms: 60_000,
                ..Wrap::default()
            })
        };
        s.wrap = asks(&["merge PR #5"]);
        let mut w = World::new(vec![pr(on(1, 8), 5)], vec![s]);
        assert_eq!(w.one().2, "Waiting: PR #5 open");
        w.prs = vec![watched(5, PrState::Pending, "")];
        assert_eq!(w.one().2, "Waiting: checks on PR #5");
        // One the user keeps waits just the same.
        w.items[0].mine = true;
        assert_eq!(w.one().2, "Waiting: checks on PR #5");
        w.sessions[0].wrap = asks(&["merge PR #5", "decide: pnpm or npm"]);
        assert_eq!(w.one().2, "You: decide: pnpm or npm");
        w.sessions[0].wrap = asks(&["merge PR #5"]);
        // `gh` can't say: better asked than never.
        for state in [PrState::Green, PrState::Unknown] {
            w.prs = vec![watched(5, state, "")];
            assert_eq!(w.one().2, "You: merge PR #5", "{state:?}");
        }
        // An orchestrator's wrap-up asks for its piece's.
        w.items = vec![on(1, 8), piece(pr(item(2), 5), 1)];
        let lead = |w: &World| match &w.flow()[0].head {
            Head::Feature { orchestrator, .. } => orchestrator.as_ref().unwrap().state,
            _ => panic!(),
        };
        assert_eq!(lead(&w), FlowState::NeedsYou);
        w.prs = vec![watched(5, PrState::Pending, "")];
        assert_eq!(lead(&w), FlowState::Waiting);
        w.prs.clear();
        assert_eq!(lead(&w), FlowState::Waiting);
    }

    /// Backlog #816: GitHub refuses to merge a draft, and one whose required review
    /// isn't given, however green; a review nobody requires holds nothing.
    #[test]
    fn a_merge_github_refuses_isnt_asked_for() {
        let mut s = session(8, AgentState::Idle);
        let mut w = World::new(vec![pr(on(1, 8), 5)], vec![s.clone()]);
        s.wrap = Some(Wrap {
            you: vec!["merge PR #5".into()],
            at_ms: 60_000,
            ..Wrap::default()
        });
        let yours = "You: merge PR #5";
        for (approval, want) in [
            (json!({"state": "draft"}), "Waiting: PR #5 to leave draft"),
            (
                json!({"state": "waiting", "required": true}),
                "Waiting: review of PR #5",
            ),
            (
                json!({"state": "waiting", "from": ["ann", "acme/web"], "required": true}),
                "Waiting: review of PR #5 from ann, acme/web",
            ),
            (
                json!({"state": "changes_requested", "required": true}),
                "Waiting: changes requested on PR #5",
            ),
            (json!({"state": "waiting", "from": ["ann"]}), yours),
            (json!({"state": "changes_requested"}), yours),
            (json!({"state": "approved"}), yours),
            (json!({"state": "not_needed"}), yours),
        ] {
            let mut p = watched(5, PrState::Green, "");
            p.approval = Some(serde_json::from_value(approval.clone()).unwrap());
            w.prs = vec![p];
            assert_eq!(w.one().2, want, "{approval}");
            // Its wrap-up asking for the merge changes nothing.
            let quiet = std::mem::replace(&mut w.sessions[0], s.clone());
            assert_eq!(w.one().2, want, "wrapped up, {approval}");
            w.sessions[0] = quiet;
        }
    }

    #[test]
    fn a_question_comes_before_the_pr_and_a_stall_says_why() {
        let mut s = session(8, AgentState::ReviewReady);
        s.work = Some(Work {
            stage: Some(Stage::InPr),
            side: Some(WorkSide::AskedYou),
            you: vec!["answer: pnpm or npm?".into()],
            ..Work::default()
        });
        let mut w = World::new(vec![pr(on(1, 8), 5)], vec![s]);
        w.prs = vec![watched(5, PrState::Red, "CI red")];
        assert_eq!(w.one().2, "You: answer: pnpm or npm?");
        w.items[0].pr = None;
        w.sessions[0].work = Some(Work {
            stage: Some(Stage::Building),
            side: Some(WorkSide::Stalled),
            line: "stalled: commits not pushed".into(),
            ..Work::default()
        });
        assert_eq!(w.one().2, "Stopped 5m ago, commits not pushed");
        w.flags.insert(8, "PR #5 conflicts with main".into());
        assert_eq!(w.one().2, "Blocked: PR #5 conflicts with main");
        // A turn running doesn't hide it; a dialog comes first.
        w.sessions[0].status.state = AgentState::Working;
        assert_eq!(w.one().1, FlowState::Blocked);
        w.sessions[0].status.state = AgentState::NeedsInput;
        assert_eq!(w.one().1, FlowState::NeedsYou);
    }

    #[test]
    fn a_session_gone_on_to_another_item_doesnt_speak_for_this_one() {
        let mut second = on(2, 8);
        second.join(8, 50);
        let w = World::new(
            vec![pr(on(1, 8), 5), second],
            vec![session(8, AgentState::Working)],
        );
        let panels = w.flow();
        assert_eq!(panels[0].branches[0].state, FlowState::Waiting);
        assert_eq!(panels[1].branches[0].state, FlowState::Working);
    }

    #[test]
    fn a_kept_piece_nobody_started_is_yours() {
        let (one, mut two) = (item(2), item(3));
        two.parent = Some(1);
        two.mine = true;
        let word = |after: Vec<u32>| Ahead { item: &two, after }.word();
        assert_eq!(word(vec![]), "Yours");
        assert_eq!(word(vec![402]), "Yours, after #402");
        let next = Ahead {
            item: &one,
            after: vec![],
        };
        assert_eq!(next.word(), "Next");
    }
}
