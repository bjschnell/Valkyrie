//! A bug an agent couldn't reproduce, in Needs you (backlog #735): a row from the
//! item, with what was tried, so it waits there after its session is gone.

use crate::moves::Running;
use valkyrie_proto::{Door, Item, Move, MoveKind};

/// The rows for `items`, whoever is on them.
pub fn waiting(items: &[Item]) -> Vec<Move> {
    let row = |i: &Item| {
        let un = i.unreproduced()?;
        Some(Move {
            kind: MoveKind::Answer,
            text: format!("couldn't reproduce #{}", i.number),
            what: format!("{} · tried: {}", i.title, un.tried),
            door: Door::Item { id: i.id },
            quiet: false,
            from: Vec::new(),
            sessions: Vec::new(),
            marks: Vec::new(),
            last_ms: un.at * 1000,
            since_ms: None,
            holds: 0,
            ask: None,
        })
    };
    items.iter().filter_map(row).collect()
}

/// Adds them to `moves`, what the `running` sessions leave on the user. Not while a
/// session on the item is mid-turn: it's trying again. What its session asks about
/// the item joins the row instead of being another.
pub fn add(moves: &mut Vec<Move>, items: &[Item], running: &[Running]) {
    for mut row in waiting(items) {
        let on = |r: &&Running| {
            let item = r.item.as_ref().map(|i| i.id);
            matches!(row.door, Door::Item { id } if item == Some(id))
        };
        let on: Vec<&Running> = running.iter().filter(on).collect();
        if on.iter().any(|r| r.busy) {
            continue;
        }
        moves.retain(|m| {
            let asks = matches!(m.kind, MoveKind::Answer | MoveKind::Other);
            // One another session asks as well stays its own.
            let its = m.from.iter().all(|k| on.iter().any(|r| r.key == *k));
            if !asks || m.from.is_empty() || !its {
                return true;
            }
            row.what += &format!(" · {}", m.text);
            row.from.extend(m.from.iter().cloned());
            row.joined_by(m.since(), m.last_ms);
            false
        });
        moves.push(row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(status: &str) -> Item {
        serde_json::from_value(serde_json::json!({
            "id": 40, "number": 4, "title": "Sort order", "kind": "bug", "status": status,
            "created": 1, "updated": 1,
            "steps": {"count": 1, "unreproduced": {"step": 1, "at": 3, "tried": "Firefox"}},
        }))
        .unwrap()
    }

    fn on(busy: bool) -> Running {
        Running {
            id: 7,
            key: "7-1".into(),
            busy,
            item: Some(item("open")),
            ..Default::default()
        }
    }

    fn asks(from: &str, kind: MoveKind) -> Move {
        Move {
            since_ms: None,
            holds: 0,
            ask: None,
            kind,
            text: "answer: which browser?".into(),
            what: String::new(),
            door: Door::Session { id: 7 },
            quiet: false,
            from: vec![from.into()],
            sessions: Vec::new(),
            marks: Vec::new(),
            last_ms: 9000,
        }
    }

    #[test]
    fn it_waits_on_the_user_with_what_was_tried_until_its_closed() {
        let got = waiting(&[item("open"), item("proposed"), item("dropped")]);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].text, "couldn't reproduce #4");
        assert_eq!(got[0].what, "Sort order · tried: Firefox");
        assert_eq!(got[0].door, Door::Item { id: 40 });
    }

    #[test]
    fn its_session_asking_too_is_one_row_and_one_at_work_is_none() {
        let mut moves = vec![
            asks("7-1", MoveKind::Answer),
            asks("8-1", MoveKind::Answer),
            asks("7-1", MoveKind::Merge),
        ];
        add(&mut moves, &[item("open")], &[on(false)]);
        assert_eq!(moves.len(), 3);
        let row = moves.last().unwrap();
        assert_eq!(
            row.what,
            "Sort order · tried: Firefox · answer: which browser?"
        );
        assert_eq!(
            (&row.from[..], row.last_ms),
            (&["7-1".to_owned()][..], 9000)
        );

        let mut moves = Vec::new();
        add(&mut moves, &[item("open")], &[on(true)]);
        assert!(moves.is_empty());
        add(&mut moves, &[item("open")], &[]);
        assert_eq!(moves.len(), 1, "its session gone, it still waits");
    }
}
