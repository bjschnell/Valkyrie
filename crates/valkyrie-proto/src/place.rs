//! Where the user put a backlog item by hand (backlog #579): a drag on the web, `<`
//! and `>` on the TUI. A place is a manual change to where priority sorts an item, so
//! it's kept as the band of a priority and a position in it, beside the unplaced
//! ones, which sort as their own priority and age. Only the item moved is written, so
//! the others, those a filter hides included, keep their order. `web/src/lib/place.ts`
//! is the same rules, for showing a drop before the daemon answers.

use serde::{Deserialize, Serialize};

use crate::{Item, Priority};

/// Between two unplaced items in a band: item N is at N times this. Wide enough to
/// halve a gap twenty times, small enough that any id's position is exact in
/// JavaScript.
const STEP: i64 = 1 << 20;

/// Above every priority's band: an item put at the very top.
const TOP: u8 = 0;

/// Where an item sorts instead of by its priority and age.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Placed {
    /// 0 above every priority, else 1 to 4: among the p0s to the p3s.
    pub band: u8,
    /// Lower is earlier. An unplaced item is at its id times 2^20.
    pub at: i64,
}

/// Where to put an item (`ItemChange::Place`), named by an item the user sees: the
/// daemon works out the position, so a list that's filtered or a moment old is enough.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum PlaceAt {
    /// Above everything, a p0 written down later included.
    Top,
    /// Right before this item.
    Before { id: u32 },
    /// After this one, the last of its list. Never ahead of the items of its own
    /// priority on that account: it goes before those at most.
    After { id: u32 },
    /// Back to priority order.
    Priority,
}

fn band(priority: Priority) -> u8 {
    1 + Priority::ALL
        .iter()
        .position(|&p| p == priority)
        .unwrap_or(0) as u8
}

impl Item {
    /// What it sorts by (`order`): its place, or its priority and age.
    pub(crate) fn sorts_at(&self) -> (Placed, u32) {
        let unplaced = Placed {
            band: band(self.priority),
            at: i64::from(self.id) * STEP,
        };
        (self.place.unwrap_or(unplaced), self.id)
    }
}

/// The places to write to put item `id` at `to`: its own, and only when the gap it
/// goes in is full, those of the placed items around it, spread out in the same
/// order. `None` when the item `to` names isn't there.
pub fn place(items: &[Item], id: u32, to: PlaceAt) -> Option<Vec<(u32, Option<Placed>)>> {
    let item = items.iter().find(|i| i.id == id)?;
    let others = || items.iter().filter(|i| i.id != id);
    let find = |id: u32| others().find(|i| i.id == id).map(|i| i.sorts_at());
    // The band to go in, and the item there to go right before; none, at its end.
    let (band, before) = match to {
        PlaceAt::Priority => return Some(vec![(id, None)]),
        PlaceAt::Top => (TOP, Some(None)),
        PlaceAt::Before { id } => {
            let next = find(id)?;
            (next.0.band, Some(Some(next)))
        }
        PlaceAt::After { id } => {
            let last = find(id)?;
            let own = band(item.priority);
            if own > last.0.band {
                (own, Some(None))
            } else {
                let next = others()
                    .map(Item::sorts_at)
                    .filter(|k| k.0.band == last.0.band && *k > last)
                    .min();
                (last.0.band, next.map(Some))
            }
        }
    };
    let mut row: Vec<(Placed, u32, bool)> = others()
        .map(|i| (i.sorts_at(), i.place.is_some()))
        .filter(|((p, _), _)| p.band == band)
        .map(|((p, id), placed)| (p, id, placed))
        .collect();
    row.sort_unstable();
    let index = match before {
        None => row.len(),
        Some(None) => 0,
        Some(Some(next)) => row.iter().position(|r| (r.0, r.1) == next)?,
    };
    let at = |i: usize| row[i].0.at;
    let one = |at| Some(vec![(id, Some(Placed { band, at }))]);
    match (index.checked_sub(1), (index < row.len()).then_some(index)) {
        (None, None) => return one(i64::from(id) * STEP),
        (None, Some(next)) => return one(at(next) - STEP),
        // Half a step: ahead of the item written down next, not level with it.
        (Some(prev), None) => return one(at(prev) + STEP / 2),
        (Some(prev), Some(next)) if at(next) - at(prev) >= 2 => {
            return one(at(prev) + (at(next) - at(prev)) / 2);
        }
        _ => {}
    }
    // No room: spread the placed ones on either side over the gap between the
    // unplaced ones around them, which don't move.
    let first = row[..index].iter().rposition(|r| !r.2).map_or(0, |i| i + 1);
    let end = row[index..]
        .iter()
        .position(|r| !r.2)
        .map_or(row.len(), |i| index + i);
    let mut ids: Vec<u32> = row[first..end].iter().map(|r| r.1).collect();
    ids.insert(index - first, id);
    let parts = ids.len() as i64 + 1;
    let (low, high) = match (
        first.checked_sub(1).map(at),
        (end < row.len()).then(|| at(end)),
    ) {
        (Some(low), Some(high)) => (low, high),
        (Some(low), None) => (low, low + STEP * parts),
        (None, Some(high)) => (high - STEP * parts, high),
        (None, None) => (0, STEP * parts),
    };
    let spread = |i: usize| low + (high - low) / parts * (i as i64 + 1);
    Some(
        ids.iter()
            .enumerate()
            .map(|(i, &id)| {
                (
                    id,
                    Some(Placed {
                        band,
                        at: spread(i),
                    }),
                )
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::order;

    /// The cases `web/src/lib/place.test.ts` runs too, so the two can't drift.
    const CASES: &str = include_str!("../tests/fixtures/backlog-place.json");

    #[derive(Deserialize)]
    struct Case {
        name: String,
        /// Each item's id and priority.
        items: Vec<(u32, Priority)>,
        /// Each a new item, or a move.
        steps: Vec<Step>,
        order: Vec<u32>,
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Step {
        Add { add: (u32, Priority) },
        Move { id: u32, to: PlaceAt },
    }

    fn item((id, priority): (u32, Priority)) -> Item {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": "t", "priority": priority, "status": "open",
            "created": 0, "updated": 0,
        }))
        .unwrap()
    }

    fn ids(items: &[Item]) -> Vec<u32> {
        let mut sorted = items.to_vec();
        sorted.sort_by(order(items));
        sorted.iter().map(|i| i.id).collect()
    }

    fn go(items: &mut [Item], id: u32, to: PlaceAt) -> usize {
        let places = place(items, id, to).unwrap();
        for (id, place) in &places {
            items.iter_mut().find(|i| i.id == *id).unwrap().place = *place;
        }
        places.len()
    }

    #[test]
    fn the_shared_cases_hold() {
        for case in serde_json::from_str::<Vec<Case>>(CASES).unwrap() {
            let mut items: Vec<Item> = case.items.into_iter().map(item).collect();
            for step in case.steps {
                match step {
                    Step::Add { add } => items.push(item(add)),
                    Step::Move { id, to } => {
                        go(&mut items, id, to);
                    }
                }
            }
            assert_eq!(ids(&items), case.order, "{}", case.name);
        }
    }

    #[test]
    fn drops_in_one_gap_never_run_out_of_room_or_move_the_others() {
        let mut items: Vec<Item> = (1..=60).map(|id| item((id, Priority::P2))).collect();
        let mut spread = 0;
        // Each goes right before #2, so the gap above it halves every time.
        for id in 3..=60 {
            spread += usize::from(go(&mut items, id, PlaceAt::Before { id: 2 }) > 1);
        }
        assert!(spread > 0, "the gap filled up at least once");
        let want: Vec<u32> = std::iter::once(1).chain(3..=60).chain([2]).collect();
        assert_eq!(ids(&items), want);
        // The two never moved are still unplaced.
        assert!(items[..2].iter().all(|i| i.place.is_none()));
    }

    #[test]
    fn a_place_beside_an_item_that_is_gone_is_refused() {
        let items = [item((1, Priority::P2))];
        assert_eq!(place(&items, 1, PlaceAt::Before { id: 9 }), None);
        assert_eq!(place(&items, 1, PlaceAt::After { id: 1 }), None);
        assert_eq!(place(&items, 9, PlaceAt::Top), None);
    }
}
