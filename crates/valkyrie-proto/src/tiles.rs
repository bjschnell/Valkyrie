//! Flow as tiles (backlog #483): one for each agent and each item under way, for
//! seeing at a glance which of many needs the user. Worked out from Flow's own
//! panels, so the two never disagree; the web app mirrors it (web/src/lib/tiles.ts).

use crate::agent::HOOKED;
use crate::backlog::{Item, ItemStatus, session_work};
use crate::flow::{
    Branch, FlowStage, FlowState, Head, Panel, Seen, branch, in_flight, line, mid_turn, still_on,
};
use crate::{AgentState, SessionId, SessionInfo, Stand, WorkSide};
use std::collections::{HashMap, HashSet};

/// One agent, or one item nobody is on.
#[derive(Debug, Clone, PartialEq)]
pub struct Tile<'a> {
    /// `None` for an agent on no backlog item.
    pub item: Option<&'a Item>,
    /// The live session on it now: not one that has gone on to something else.
    pub session: Option<&'a SessionInfo>,
    /// `None` for an agent on no item, and for a feature's orchestrator.
    pub stage: Option<FlowStage>,
    pub state: FlowState,
    pub detail: String,
    pub since_ms: Option<u64>,
    /// It's its feature's orchestrator.
    pub lead: bool,
}

impl<'a> Tile<'a> {
    fn of(b: &Branch<'a>, lead: bool, seen: &Seen) -> Self {
        let here = |s: &&SessionInfo| still_on(b.item, s.id, seen) && !moved_on(b.item, s, seen);
        Tile {
            item: Some(b.item),
            session: b.session.filter(here),
            stage: (!lead).then_some(b.stage),
            state: b.state,
            detail: b.detail.clone(),
            since_ms: b.since_ms,
            lead,
        }
    }

    /// Drawn large, with words: it's the user's move, or its work has stopped.
    pub fn loud(&self) -> bool {
        matches!(
            self.state,
            FlowState::NeedsYou | FlowState::Blocked | FlowState::Stopped
        )
    }

    /// Its words, as a branch's (`Branch::line`).
    pub fn line(&self, age: impl Fn(u64) -> String) -> String {
        line(self.state, &self.detail, self.since_ms, age)
    }

    /// Where it goes in its group: the user's first, the finished last.
    fn rank(&self) -> usize {
        ORDER.iter().position(|s| *s == self.state).unwrap_or(0)
    }
}

/// The order tiles are drawn and counted in.
const ORDER: [FlowState; 7] = [
    FlowState::NeedsYou,
    FlowState::Blocked,
    FlowState::Stopped,
    FlowState::Review,
    FlowState::Waiting,
    FlowState::Working,
    FlowState::Done,
];

/// What a group of tiles is under.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Under<'a> {
    /// A feature, or the first item of a chain.
    Item(&'a Item),
    /// Items on their own.
    Alone,
    /// Agents on no backlog item.
    NoItem,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TileGroup<'a> {
    pub under: Under<'a>,
    pub tiles: Vec<Tile<'a>>,
}

impl<'a> TileGroup<'a> {
    fn new(under: Under<'a>, tiles: Vec<Tile<'a>>) -> Self {
        TileGroup { under, tiles }
    }

    fn holds(&self, item: &Item) -> bool {
        match self.under {
            Under::Item(root) => {
                root.id == item.id
                    || item.parent == Some(root.id)
                    || self
                        .tiles
                        .iter()
                        .any(|t| t.item.is_some_and(|i| i.id == item.id))
            }
            Under::Alone => true,
            Under::NoItem => false,
        }
    }
}

/// How many tiles are in each state, in the order they're drawn.
pub fn tile_tally<'t, 'a: 't>(
    tiles: impl IntoIterator<Item = &'t Tile<'a>>,
) -> Vec<(FlowState, usize)> {
    let mut counts = [0; ORDER.len()];
    for t in tiles {
        counts[t.rank()] += 1;
    }
    ORDER
        .into_iter()
        .zip(counts)
        .filter(|(_, n)| *n > 0)
        .collect()
}

/// `panels` (from `flow`, every one of them) as tiles, with the agents Flow's rows
/// leave out, so each running agent has one. Groups with something for the user come
/// first, and so do the tiles in them.
pub fn tiles<'a>(seen: Seen<'a>, panels: &[Panel<'a>]) -> Vec<TileGroup<'a>> {
    let mut groups: Vec<TileGroup<'a>> = Vec::new();
    let mut alone = TileGroup::new(Under::Alone, Vec::new());
    for p in panels {
        let lead = match &p.head {
            Head::Feature { orchestrator, .. } => orchestrator.as_ref(),
            _ => None,
        };
        let drawn = lead.map(|o| Tile::of(o, true, &seen)).into_iter();
        let drawn = drawn.chain(p.branches.iter().map(|b| Tile::of(b, false, &seen)));
        match &p.head {
            Head::Single => alone.tiles.extend(drawn),
            _ => groups.push(TileGroup::new(Under::Item(p.root()), drawn.collect())),
        }
    }
    groups.push(alone);
    let shown: HashSet<SessionId> = groups
        .iter()
        .flat_map(|g| g.tiles.iter().filter_map(|t| t.session.map(|s| s.id)))
        .collect();
    let mut no_item = TileGroup::new(Under::NoItem, Vec::new());
    let agents = seen.sessions.iter().filter(|s| {
        s.exited.is_none()
            && s.kind.is_work()
            && !s.supervisor
            && HOOKED.contains(&s.status.agent.as_str())
            && !shown.contains(&s.id)
    });
    for s in agents {
        let Some(item) = item_of(s, &seen) else {
            no_item.tiles.push(on_no_item(s, &seen));
            continue;
        };
        // A second agent on an item, or one resting on what it just finished.
        let t = Tile::of(&branch(item, Some(s), &seen), false, &seen);
        if let Some(g) = groups.iter_mut().find(|g| g.holds(item)) {
            g.tiles.push(t);
        }
    }
    groups.push(no_item);
    groups.retain(|g| !g.tiles.is_empty());
    for g in &mut groups {
        g.tiles.sort_by_key(Tile::rank);
    }
    groups.sort_by_key(|g| !g.tiles.iter().any(Tile::loud));
    groups
}

/// The item `s` is on now, the one it joined last: none once it has gone on from it.
fn item_of<'a>(s: &SessionInfo, seen: &Seen<'a>) -> Option<&'a Item> {
    session_work(seen.items, seen.boot, s.id)
        .item
        .filter(|i| in_flight(i) || i.status == ItemStatus::Shipped)
        .filter(|i| !moved_on(i, s, seen))
}

/// What Home's row for `s` says of its work (backlog #751): the item it's on, and the
/// stage its tile has, `None` for a feature it drives. Pull requests' checks change a
/// tile's state, never its stage, so `seen` may leave them out.
pub fn on_item<'a>(s: &'a SessionInfo, seen: &Seen<'a>) -> Option<(&'a Item, Option<FlowStage>)> {
    if s.exited.is_some() || !s.kind.is_work() || s.supervisor {
        return None;
    }
    let item = item_of(s, seen)?;
    let drives = !item.closed() && seen.items.iter().any(|i| i.parent == Some(item.id));
    Some((item, (!drives).then(|| branch(item, Some(s), seen).stage)))
}

/// Whether `s` has gone on from `item`, which is finished: its agent is at something
/// again, or the user prompted it since. Until then it rests on what it finished.
pub(crate) fn moved_on(item: &Item, s: &SessionInfo, seen: &Seen) -> bool {
    let finished = (item.updated + 1) * 1000;
    (item.closed() || item.pr_merged)
        && (mid_turn(s, false, seen).is_some()
            || (s.last_input_ms >= finished && s.status.since_ms >= finished))
}

/// Whose move each session on a tile is (backlog #757), for its dot wherever it's
/// listed. One on two tiles, a feature it drives and a piece it took, has the state
/// that comes first. An item's end is its session's only once the turn is over.
pub fn stands(groups: &[TileGroup], seen: &Seen) -> HashMap<SessionId, Stand> {
    let mut tiles: Vec<&Tile> = groups.iter().flat_map(|g| &g.tiles).collect();
    tiles.sort_by_key(|t| t.rank());
    let mut out = HashMap::new();
    for t in tiles {
        let Some(s) = t.session else { continue };
        let state = match t.state {
            FlowState::Done => mid_turn(s, false, seen).map_or(FlowState::Done, |(state, _)| state),
            state => state,
        };
        out.entry(s.id).or_insert(match state {
            FlowState::NeedsYou => Stand::NeedsYou,
            FlowState::Blocked => Stand::Blocked,
            FlowState::Stopped => Stand::Stopped,
            FlowState::Working => Stand::Working,
            FlowState::Waiting if s.status.state == AgentState::Paused => Stand::Paused,
            FlowState::Waiting => Stand::Waiting,
            FlowState::Review => Stand::Resting,
            FlowState::Done => Stand::Done,
        });
    }
    out
}

/// An agent on no item: its state, and no stage.
fn on_no_item<'a>(s: &'a SessionInfo, seen: &Seen) -> Tile<'a> {
    let (state, detail) = mid_turn(s, false, seen).unwrap_or_else(|| {
        let work = s.work.as_ref();
        let wrap = s.wrap.as_ref().filter(|w| !w.was);
        let you = work
            .and_then(|w| w.you.first())
            .or_else(|| wrap.and_then(|w| w.you.first()));
        match (you, work) {
            (Some(you), _) => (FlowState::NeedsYou, you.clone()),
            (None, Some(w)) if w.side == Some(WorkSide::Stalled) => {
                let why = w.line.trim_start_matches("stalled: ");
                (FlowState::Stopped, why.to_owned())
            }
            _ => (FlowState::Review, "its turn ended".into()),
        }
    });
    Tile {
        item: None,
        session: Some(s),
        stage: None,
        state,
        detail,
        since_ms: Some(s.status.since_ms),
        lead: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::flow;
    use crate::{AgentState, AgentStatus};
    use serde_json::json;
    use std::collections::HashMap;

    fn item(id: u32, sessions: &[SessionId], more: serde_json::Value) -> Item {
        let mut v = json!({
            "id": id, "number": id + 400, "title": format!("item {id}"), "project": "/w/a",
            "boot": 7, "created": 1, "updated": 100, "sessions": sessions,
            "joined": sessions.iter().map(|s| (*s, 10)).collect::<Vec<_>>(),
        });
        let more = more.as_object().unwrap().clone();
        v.as_object_mut().unwrap().extend(more);
        serde_json::from_value(v).unwrap()
    }

    /// Session `id`, in `state` since second 60.
    fn session(id: SessionId, state: AgentState) -> SessionInfo {
        let mut status = AgentStatus::new("claude", 60_000);
        status.state = state;
        serde_json::from_value(json!({
            "id": id, "name": format!("s{id}"), "command": ["claude"], "cwd": "/w/a",
            "created_unix": 1, "clients": 0, "status": status,
        }))
        .unwrap()
    }

    /// Each group: what it's under (0: on their own, -1: no item), then its tiles'
    /// items (0: none), sessions (0: none) and states.
    type Said = Vec<(i64, Vec<(u32, SessionId, FlowState)>)>;

    fn said(items: &[Item], sessions: &[SessionInfo]) -> Said {
        let flags = HashMap::new();
        let seen = Seen {
            items,
            sessions,
            boot: 7,
            flags: &flags,
            prs: &[],
            now_ms: 600_000,
        };
        tiles(seen, &flow(seen))
            .iter()
            .map(|g| {
                let under = match g.under {
                    Under::Item(i) => i64::from(i.id),
                    Under::Alone => 0,
                    Under::NoItem => -1,
                };
                let of = |t: &Tile| {
                    assert_eq!(t.stage.is_none(), t.item.is_none() || t.lead, "{t:?}");
                    let item = t.item.map_or(0, |i| i.id);
                    (item, t.session.map_or(0, |s| s.id), t.state)
                };
                (under, g.tiles.iter().map(of).collect())
            })
            .collect()
    }

    use FlowState::{Done, NeedsYou, Review, Stopped, Working};

    #[test]
    fn what_needs_you_comes_first_in_its_group_and_among_them() {
        let items = [
            item(1, &[9], json!({})),
            item(2, &[8], json!({ "parent": 1 })),
            item(3, &[7], json!({})),
            item(4, &[6], json!({})),
        ];
        let live = [
            session(9, AgentState::Working),
            session(8, AgentState::Working),
            session(7, AgentState::Working),
            session(6, AgentState::Interrupted),
            session(5, AgentState::NeedsInput),
        ];
        assert_eq!(
            said(&items, &live),
            [
                (0, vec![(4, 6, Stopped), (3, 7, Working)]),
                (-1, vec![(0, 5, NeedsYou)]),
                (1, vec![(1, 9, Working), (2, 8, Working)]),
            ]
        );
    }

    #[test]
    fn a_finished_item_stays_until_its_agent_is_prompted_again() {
        let items = [item(1, &[8], json!({ "status": "shipped" }))];
        let mut s = session(8, AgentState::Idle);
        let rests = vec![(0, vec![(1, 8, Done)])];
        assert_eq!(said(&items, std::slice::from_ref(&s)), rests);
        // Its last turn ended after the merge, with nothing typed since.
        s.status.since_ms = 200_000;
        assert_eq!(said(&items, std::slice::from_ref(&s)), rests);
        s.last_input_ms = 190_000;
        assert_eq!(
            said(&items, std::slice::from_ref(&s)),
            [(-1, vec![(0, 8, Review)])]
        );
        // What it needs is never behind a green tile, whenever it was typed into.
        s.last_input_ms = 0;
        s.status.state = AgentState::NeedsInput;
        assert_eq!(
            said(&items, std::slice::from_ref(&s)),
            [(-1, vec![(0, 8, NeedsYou)])]
        );
        // Closed, nothing holds the tile.
        assert_eq!(said(&items, &[]), []);
    }

    #[test]
    fn a_finished_piece_stays_in_its_feature_without_the_agent_that_went_on() {
        let items = [
            item(1, &[], json!({})),
            item(2, &[8], json!({ "parent": 1, "status": "shipped" })),
            item(3, &[7], json!({ "parent": 1 })),
        ];
        let live = [
            session(8, AgentState::Working),
            session(7, AgentState::Working),
        ];
        assert_eq!(
            said(&items, &live),
            [
                (1, vec![(3, 7, Working), (2, 0, Done)]),
                (-1, vec![(0, 8, Working)]),
            ]
        );
    }

    #[test]
    fn an_agent_is_on_the_item_it_took_last_and_two_on_one_each_have_a_tile() {
        let items = [
            item(1, &[8], json!({})),
            item(2, &[8, 7], json!({ "joined": [[8, 50], [7, 60]] })),
        ];
        let live = [
            session(8, AgentState::Working),
            session(7, AgentState::NeedsInput),
        ];
        assert_eq!(
            said(&items, &live),
            [(0, vec![(2, 7, NeedsYou), (1, 0, Review), (2, 8, Working)])]
        );
    }

    /// Whose move each session is, on the cases the web and the TUI are tested on too.
    #[test]
    fn whose_move_a_session_is_holds_on_the_shared_cases() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../tests/fixtures/stands.json")).unwrap();
        for c in cases {
            let list = |key: &str| c[key].as_array().cloned().unwrap_or_default();
            let items: Vec<Item> = list("items")
                .into_iter()
                .map(|v| {
                    let on: Vec<SessionId> = serde_json::from_value(v["sessions"].clone()).unwrap();
                    item(v["id"].as_u64().unwrap() as u32, &on, v)
                })
                .collect();
            let sessions: Vec<SessionInfo> = list("sessions")
                .iter()
                .map(|v| {
                    let state = serde_json::from_value(v["state"].clone()).unwrap();
                    let mut s = session(v["id"].as_u64().unwrap() as u32, state);
                    s.status.since_ms = v["since"].as_u64().unwrap_or(s.status.since_ms);
                    s.last_input_ms = v["input"].as_u64().unwrap_or(0);
                    s.work = serde_json::from_value(v["work"].clone()).unwrap();
                    s.wrap = serde_json::from_value(v["wrap"].clone()).unwrap();
                    s
                })
                .collect();
            let prs = list("prs")
                .into_iter()
                .map(|v| serde_json::from_value(v).unwrap())
                .collect::<Vec<_>>();
            let flags: HashMap<SessionId, String> =
                serde_json::from_value(c["flags"].clone()).unwrap_or_default();
            let seen = Seen {
                items: &items,
                sessions: &sessions,
                boot: 7,
                flags: &flags,
                prs: &prs,
                now_ms: 600_000,
            };
            let got = stands(&tiles(seen, &flow(seen)), &seen);
            for w in list("want") {
                let id = w["session"].as_u64().unwrap() as u32;
                let mut s = sessions.iter().find(|s| s.id == id).unwrap().clone();
                s.stand = got.get(&id).copied();
                let want: Stand = serde_json::from_value(w["stand"].clone()).unwrap();
                assert_eq!(s.stand, Some(want), "{}", c["name"]);
                let word = s.stands().label(s.status.state);
                assert_eq!(word, w["word"], "{}", c["name"]);
                assert_eq!(s.lit(false), want == Stand::NeedsYou, "{}", c["name"]);
                // What Home's row says of its item (#751): `[401, "Design"]`.
                if let Some(row) = w.get("row") {
                    let on = on_item(&s, &seen)
                        .map(|(i, stage)| json!([i.number, stage.map(FlowStage::label)]));
                    assert_eq!(json!(on), *row, "{}", c["name"]);
                }
            }
        }
    }

    #[test]
    fn without_the_daemons_word_the_state_alone_says_it() {
        let mut s = session(8, AgentState::ReviewReady);
        assert_eq!((s.stands(), s.lit(true)), (Stand::Done, true));
        s.stand = Some(Stand::Unknown);
        assert_eq!(s.stands(), Stand::Done);
        // A piece its orchestrator has isn't lit, though it's in the queue.
        s.stand = Some(Stand::Waiting);
        assert!(!s.lit(true));
        s.exited = Some(Some(0));
        assert_eq!(s.stands(), Stand::Exited);
    }

    #[test]
    fn shells_chats_and_ended_sessions_are_no_agents_at_work() {
        let mut shell = session(1, AgentState::Idle);
        shell.status.agent = "generic".into();
        let mut chat = session(2, AgentState::Working);
        chat.kind = crate::SessionKind::Chat;
        let mut over = session(3, AgentState::Exited);
        over.exited = Some(Some(0));
        let mut supervisor = session(4, AgentState::Working);
        supervisor.supervisor = true;
        assert_eq!(said(&[], &[shell, chat, over, supervisor]), []);
    }

    #[test]
    fn the_tally_counts_the_finished_too() {
        let items = [
            item(1, &[8], json!({ "status": "shipped" })),
            item(2, &[7], json!({})),
        ];
        let live = [
            session(8, AgentState::Idle),
            session(7, AgentState::Working),
        ];
        let flags = HashMap::new();
        let seen = Seen {
            items: &items,
            sessions: &live,
            boot: 7,
            flags: &flags,
            prs: &[],
            now_ms: 600_000,
        };
        let groups = tiles(seen, &flow(seen));
        assert_eq!(
            tile_tally(groups.iter().flat_map(|g| &g.tiles)),
            [(Working, 1), (Done, 1)]
        );
    }
}
