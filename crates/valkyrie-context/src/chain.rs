//! Chain-continue (backlog #363, doc 15 G2): when a session's item ships, the
//! next piece of its own chain. That's a sibling under the same parent, or an
//! item whose `after` link this ship cleared. The pure part: which piece is
//! next, whether a reply says to go on to it, and how many items a session can
//! carry before a fresh one takes over. The daemon decides the rest.
//!
//! Phase 2 (backlog #366): while a session's pull request waits on the user's
//! review, the next piece of its chain that doesn't wait on that PR
//! ([`independent`]).

use std::collections::HashSet;
use valkyrie_proto::{Item, ItemStatus, order};

/// The `continue` policy's own takes (on `shipped`) before the `review` one can
/// be proposed: chain-continue has to have run for a while first (backlog #366).
pub const RAN: usize = 3;

/// Items one session works before the next piece goes to a fresh session with
/// its brief and the last wrap, to keep context small.
pub const PER_SESSION: usize = 3;

/// What follows a shipped item in its chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next<'a> {
    /// Nothing else is in its chain.
    End,
    /// This piece is free to start.
    Ready(&'a Item),
    /// The chain stops here: its first piece waits on these items, which aren't
    /// finished.
    Waits(&'a Item, Vec<&'a Item>),
}

/// The next piece of `shipped`'s chain among `items`. It has to be open
/// (accepted), in the same repository, with nobody on it (`busy`), and not
/// waiting on its pull request's review. It's the first such piece in `valk todo
/// next` order that waits on nothing unfinished, or else the first piece, which
/// waits.
pub fn next<'a>(shipped: &Item, items: &'a [Item], busy: &HashSet<u32>) -> Next<'a> {
    let mut pieces: Vec<&Item> = free(shipped, items, busy)
        .into_iter()
        .filter(|i| {
            (shipped.parent.is_some() && i.parent == shipped.parent)
                || i.blocked_by.contains(&shipped.id)
        })
        .collect();
    pieces.sort_by(|a, b| order(items)(a, b));
    if let Some(ready) = pieces.iter().find(|i| i.waiting_on(items).is_empty()) {
        return Next::Ready(ready);
    }
    match pieces.first() {
        Some(first) => {
            let on = first
                .waiting_on(items)
                .into_iter()
                .filter_map(|id| items.iter().find(|i| i.id == id))
                .collect();
            Next::Waits(first, on)
        }
        None => Next::End,
    }
}

/// The open pieces in `of`'s repository nobody's on (`busy`) that have no pull
/// request waiting on review.
fn free<'a>(of: &Item, items: &'a [Item], busy: &HashSet<u32>) -> Vec<&'a Item> {
    items
        .iter()
        .filter(|i| i.id != of.id && i.status == ItemStatus::Open)
        .filter(|i| i.project == of.project)
        .filter(|i| !busy.contains(&i.id))
        .filter(|i| i.pr.is_none() || i.pr_closed)
        .collect()
}

/// The piece of `waiting`'s chain a session can start while `waiting`'s pull
/// request sits in review (backlog #366): a sibling under the same parent that's
/// free to start and has no after-link on `waiting`, direct or through other
/// unfinished items. `waiting_on` already counts `waiting` as unfinished, so a
/// piece after it isn't ready. The first in `valk todo next` order.
pub fn independent<'a>(waiting: &Item, items: &'a [Item], busy: &HashSet<u32>) -> Option<&'a Item> {
    waiting.parent?;
    let mut pieces: Vec<&Item> = free(waiting, items, busy)
        .into_iter()
        .filter(|i| i.parent == waiting.parent)
        .filter(|i| i.waiting_on(items).is_empty())
        .collect();
    pieces.sort_by(|a, b| order(items)(a, b));
    pieces.first().copied()
}

/// Whether a reply to a wrap-up that named the next piece says to go on to it:
/// "next", "keep going", "start on the next one", "do #12 next". Only a short
/// reply counts. A long one is a new instruction.
pub fn says_continue(prompt: &str) -> bool {
    const IS: &[&str] = &[
        "next",
        "next one",
        "next please",
        "go on",
        "continue",
        "keep going",
        "carry on",
        "onward",
        "onwards",
    ];
    const HAS: &[&str] = &[
        "start on the next",
        "start the next",
        "do the next",
        "take the next",
        "on to the next",
        "onto the next",
        "move on to",
        "keep going",
        "carry on",
        "next one",
    ];
    let p = prompt.trim().to_lowercase().replace('’', "'");
    if p.chars().count() > 120 {
        return false;
    }
    let bare = p.trim_end_matches(['.', '!', '?', ' ']);
    IS.contains(&bare)
        || HAS.iter().any(|s| p.contains(s))
        || (p.contains("next") && p.contains('#') && p.chars().any(|c| c.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(id: u32, status: ItemStatus, parent: Option<u32>, after: &[u32]) -> Item {
        let mut i: Item = serde_json::from_value(json!({
            "id": id, "number": id, "title": format!("item {id}"), "created": id,
            "updated": id, "project": "/repo",
        }))
        .unwrap();
        i.status = status;
        i.parent = parent;
        i.blocked_by = after.to_vec();
        i
    }

    fn ready(n: Next) -> Option<u32> {
        match n {
            Next::Ready(i) => Some(i.id),
            _ => None,
        }
    }

    #[test]
    fn a_sibling_or_an_item_this_ship_cleared_is_next() {
        use ItemStatus::{Open, Proposed, Shipped};
        let none = HashSet::new();
        // #2 shipped under #1; #3 is its sibling, #5 is someone else's.
        let items = vec![
            item(1, Open, None, &[]),
            item(2, Shipped, Some(1), &[]),
            item(3, Open, Some(1), &[]),
            item(5, Open, None, &[]),
        ];
        assert_eq!(ready(next(&items[1], &items, &none)), Some(3));
        // Nobody else's work: a sibling someone's on isn't next, nor a proposal.
        assert_eq!(next(&items[1], &items, &HashSet::from([3])), Next::End);
        let mut proposed = items.clone();
        proposed[2].status = Proposed;
        assert_eq!(next(&proposed[1], &proposed, &none), Next::End);

        // No parent: an item whose after-link it cleared.
        let items = vec![
            item(2, Shipped, None, &[]),
            item(3, Open, None, &[2]),
            item(4, Open, None, &[]),
        ];
        assert_eq!(ready(next(&items[0], &items, &none)), Some(3));
        // In another repository, it isn't this chain's.
        let mut elsewhere = items.clone();
        elsewhere[1].project = Some("/other".into());
        assert_eq!(next(&elsewhere[0], &elsewhere, &none), Next::End);
    }

    #[test]
    fn the_chain_stops_at_a_piece_waiting_outside_it() {
        use ItemStatus::{Open, Shipped};
        let none = HashSet::new();
        // #3 also waits on #9, which isn't finished: the chain stops at #3.
        let items = vec![
            item(2, Shipped, None, &[]),
            item(3, Open, None, &[2, 9]),
            item(9, Open, None, &[]),
        ];
        let Next::Waits(piece, on) = next(&items[0], &items, &none) else {
            panic!("not waiting");
        };
        assert_eq!((piece.id, on.iter().map(|i| i.id).collect()), (3, vec![9]));
        // A ready sibling comes before a waiting one.
        let items = vec![
            item(2, Shipped, Some(1), &[]),
            item(3, Open, Some(1), &[9]),
            item(4, Open, Some(1), &[]),
            item(9, Open, None, &[]),
        ];
        assert_eq!(ready(next(&items[0], &items, &none)), Some(4));
    }

    #[test]
    fn an_independent_piece_is_a_ready_sibling_not_after_the_waiting_one() {
        use ItemStatus::Open;
        let none = HashSet::new();
        // #2 waits on review under #1. #3 is after it, #4 is after #3, #5 is free.
        let mut items = vec![
            item(1, Open, None, &[]),
            item(2, Open, Some(1), &[]),
            item(3, Open, Some(1), &[2]),
            item(4, Open, Some(1), &[3]),
            item(5, Open, Some(1), &[]),
        ];
        items[1].pr = Some("https://github.com/o/r/pull/2".into());
        let found =
            |items: &[Item], busy: &HashSet<u32>| independent(&items[1], items, busy).map(|i| i.id);
        assert_eq!(found(&items, &none), Some(5));
        // Someone's on #5: nothing else is free of #2.
        assert_eq!(found(&items, &HashSet::from([5])), None);
        // A sibling with a pull request of its own waits on review too.
        let mut reviewed = items.clone();
        reviewed[4].pr = Some("https://github.com/o/r/pull/5".into());
        assert_eq!(found(&reviewed, &none), None);
        // An item merely after it, with no parent in common, isn't independent.
        let loose = vec![item(2, Open, None, &[]), item(3, Open, None, &[])];
        assert_eq!(independent(&loose[0], &loose, &none), None);
    }

    #[test]
    fn short_replies_that_say_go_on_count() {
        for yes in [
            "next",
            "Next!",
            "keep going",
            "start on the next one",
            "ok, do #12 next",
            "Carry on.",
            "great, move on to the next piece",
        ] {
            assert!(says_continue(yes), "{yes}");
        }
        for no in [
            "what did you file?",
            "go ahead",
            "stop here",
            "what's next for the TUI rows? I think the layout needs work",
            &format!("next {}", "x".repeat(200)),
        ] {
            assert!(!says_continue(no), "{no}");
        }
    }
}
