//! "Is this what you meant?" (backlog #747): when an item is asked about, its row in
//! Needs you, and what an answer does.

use crate::backlog::Backlog;
use anyhow::{Result, bail};
use valkyrie_proto::meant::ASKED_FOR;
use valkyrie_proto::{
    Door, Item, ItemStatus, Meant, MeantAnswer, Move, MoveKind, NewItem, Priority,
};

/// The rows for `items`, each for a week from when it was asked. Nothing waits on an
/// answer, so they're `quiet`.
pub fn waiting(items: &[Item], now: u64) -> Vec<Move> {
    let row = |i: &Item| {
        let asked = i.meant_open()?;
        (now < asked + ASKED_FOR).then(|| Move {
            kind: MoveKind::Other,
            text: format!("is #{} what you meant?", i.number),
            what: i.title.clone(),
            door: Door::Item { id: i.id },
            sessions: Vec::new(),
            from: Vec::new(),
            sessions: Vec::new(),
            marks: Vec::new(),
            last_ms: asked * 1000,
            since_ms: None,
            holds: 0,
            quiet: true,
        })
    };
    items.iter().filter_map(row).collect()
}

/// Whether `item`, shipped, has nothing left on its way to the default branch: its own
/// pull request, or a piece's.
fn landed(item: &Item, items: &[Item]) -> bool {
    let shipped = |c: &&&Item| c.status == ItemStatus::Shipped;
    let pieces = item.children(items);
    item.lands.is_none() && pieces.iter().filter(shipped).all(|c| c.lands.is_none())
}

/// What a launch on an item a no filed says of the one it's about.
pub(crate) fn brief(item: &Item, items: &[Item], excerpt: fn(&str) -> String) -> String {
    let Some(was) = item
        .not_meant
        .and_then(|id| items.iter().find(|i| i.id == id))
    else {
        return String::new();
    };
    let mut text = format!(
        "\nI wrote this after #{} {} shipped: it wasn't what I meant, and this says how. `valk todo show {}` has what was built.\n",
        was.number, was.title, was.number
    );
    if let Some(intent) = &was.intent {
        text.push_str("\nWhat we had agreed for it:\n\n");
        text.push_str(&excerpt(&intent.text()));
        text.push('\n');
    }
    text
}

impl Backlog {
    /// Follows a status just set on `item`: shipped with an accepted intent, it's to be
    /// asked about, once. Not a piece, whose feature is asked about whole, nor a
    /// feature that built nothing. Open again, an unanswered question goes.
    pub(crate) fn ask_meant(&self, item: &mut Item, now: u64) {
        if item.status != ItemStatus::Shipped {
            item.lands = None;
            item.meant.take_if(|m| m.answer.is_none());
            return;
        }
        if item.meant.is_some() || item.intent.is_none() || item.parent.is_some() {
            return;
        }
        let items = self.load();
        let pieces = item.children(&items);
        let built = pieces.iter().any(|c| c.status == ItemStatus::Shipped);
        if !pieces.is_empty() && !built && item.pr.is_none() {
            return;
        }
        item.meant = Some(Meant {
            asked: landed(item, &items).then_some(now),
            ..Default::default()
        });
    }

    /// Records that item `id`'s pull request `pr` merged as `commit` into a branch that
    /// isn't the default one. Ignored if the item has since moved to another PR.
    pub fn lands(&self, id: u32, pr: &str, commit: &str) -> Result<()> {
        let mut item = self.get(id)?;
        if item.pr.as_deref() == Some(pr) && !commit.is_empty() {
            item.lands = Some(commit.to_owned());
            self.write(&item)?;
        }
        Ok(())
    }

    /// Takes in `arrived`: items, by id, whose commit (`Item::lands`) is in the default
    /// branch now. Those with nothing left on the way are asked about from `now`.
    pub fn landed(&self, arrived: &[(u32, String)], now: u64) -> Result<()> {
        for (id, commit) in arrived {
            let mut item = self.get(*id)?;
            if item.lands.as_ref() == Some(commit) {
                item.lands = None;
                self.write(&item)?;
            }
        }
        let items = self.load();
        for item in &items {
            let waits = item.meant.as_ref().is_some_and(|m| m.asked.is_none());
            if waits && item.status == ItemStatus::Shipped && landed(item, &items) {
                let mut item = item.clone();
                item.meant.get_or_insert_default().asked = Some(now);
                self.write(&item)?;
            }
        }
        Ok(())
    }

    /// Keeps the user's answer on `item`; a no files a new item with their `words`.
    /// `updated` stays: it's when the item shipped.
    pub(crate) fn meant(
        &self,
        mut item: Item,
        answer: MeantAnswer,
        words: &str,
        now: u64,
    ) -> Result<Item> {
        let n = item.number;
        let Some(meant) = item
            .meant
            .as_mut()
            .filter(|_| item.status == ItemStatus::Shipped)
        else {
            bail!("#{n} isn't asked about: only an item that shipped with an accepted intent is");
        };
        match meant.answer {
            Some(MeantAnswer::Yes) => bail!("you said #{n} is what you meant already"),
            Some(MeantAnswer::No) => bail!("you said #{n} isn't what you meant already"),
            Some(MeantAnswer::Dismissed) | None => {}
        }
        if answer == MeantAnswer::No {
            if words.trim().is_empty() {
                bail!("say what's different from what you meant");
            }
            let new = NewItem {
                body: words.to_owned(),
                kind: item.kind,
                cwd: item.project.clone(),
                priority: Priority::default(),
                ..Default::default()
            };
            let mut filed = self.add(&new, "human", now)?;
            filed.not_meant = Some(item.id);
            self.write(&filed)?;
            meant.item = Some(filed.id);
        }
        meant.answer = Some(answer);
        meant.at = Some(now);
        self.write(&item)?;
        Ok(item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use valkyrie_proto::{Intent, ItemChange, ItemKind};

    struct At(std::path::PathBuf, Backlog);

    impl Drop for At {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl At {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("valk-meant-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let backlog = Backlog::new(&dir);
            Self(dir, backlog)
        }

        fn item(&self, title: &str, parent: Option<u32>, intent: bool) -> u32 {
            let new = NewItem {
                title: title.into(),
                kind: ItemKind::Chore,
                parent,
                ..Default::default()
            };
            let id = self.1.add(&new, "human", 1).unwrap().id;
            if intent {
                let intent = Intent {
                    why: "see where the money goes".into(),
                    ..Default::default()
                };
                let set = ItemChange::Intent {
                    intent: Box::new(intent),
                    draft: None,
                    pieces: None,
                };
                self.1.change(id, &set, 1).unwrap();
            }
            id
        }

        fn to(&self, id: u32, status: ItemStatus, now: u64) -> Item {
            let to = ItemChange::Status { status };
            self.1.change(id, &to, now).unwrap()
        }

        fn say(&self, id: u32, answer: MeantAnswer, words: &str) -> Result<Item> {
            let words = words.to_owned();
            self.1.change(id, &ItemChange::Meant { answer, words }, 90)
        }

        fn rows(&self, now: u64) -> Vec<String> {
            let rows = waiting(&self.1.load(), now);
            rows.into_iter().map(|m| m.text).collect()
        }
    }

    use ItemStatus::{Dropped, Open, Shipped};

    #[test]
    fn a_shipped_item_with_an_intent_asks_for_a_week_and_no_other_does() {
        let at = At::new("asks");
        let (with, without) = (at.item("a", None, true), at.item("b", None, false));
        let dropped = at.item("c", None, true);
        assert!(at.rows(10).is_empty(), "nothing has shipped");
        at.to(with, Shipped, 10);
        at.to(without, Shipped, 10);
        at.to(dropped, Dropped, 10);
        assert_eq!(at.rows(10), ["is #1 what you meant?"]);
        assert_eq!(at.rows(9 + ASKED_FOR).len(), 1);
        assert!(at.rows(10 + ASKED_FOR).is_empty());
        // Off Needs you, it can still be answered on the item.
        let said = at.say(with, MeantAnswer::Yes, "").unwrap();
        assert_eq!(said.meant.unwrap().answer, Some(MeantAnswer::Yes));
        assert_eq!(said.updated, 10, "still when it shipped");
        assert!(at.say(without, MeantAnswer::Yes, "").is_err());
    }

    #[test]
    fn it_asks_once_whatever_happens_after_the_answer() {
        let at = At::new("once");
        let id = at.item("a", None, true);
        at.to(id, Shipped, 10);
        at.to(id, Open, 11);
        assert!(at.rows(11).is_empty(), "open again");
        at.to(id, Shipped, 12);
        assert_eq!(at.rows(12).len(), 1);
        at.say(id, MeantAnswer::Dismissed, "").unwrap();
        assert!(at.rows(12).is_empty());
        at.to(id, Open, 13);
        at.to(id, Shipped, 14);
        assert!(at.rows(14).is_empty());
        // Dismissed isn't an answer; yes and no are.
        at.say(id, MeantAnswer::Yes, "").unwrap();
        assert!(at.say(id, MeantAnswer::No, "x").is_err());
    }

    #[test]
    fn a_feature_is_asked_about_whole_once_every_piece_is_in() {
        let at = At::new("feature");
        let feature = at.item("f", None, true);
        let (one, two) = (
            at.item("1", Some(feature), true),
            at.item("2", Some(feature), true),
        );
        let pr = "https://github.com/o/r/pull/1";
        let take = |id| at.1.taken(id, 1, 1, &[], None, Some(pr), None, 5).unwrap();
        take(one);
        at.1.lands(one, pr, "abc").unwrap();
        at.to(one, Shipped, 10);
        at.to(two, Shipped, 10);
        at.to(feature, Shipped, 10);
        assert!(at.rows(10).is_empty(), "a piece is still on its way");
        at.1.landed(&[(one, "other".into())], 20).unwrap();
        assert!(at.rows(20).is_empty(), "not that commit");
        at.1.landed(&[(one, "abc".into())], 30).unwrap();
        assert_eq!(at.rows(30), ["is #1 what you meant?"]);
        assert_eq!(at.1.get(feature).unwrap().meant_open(), Some(30));
        assert!(at.1.get(two).unwrap().meant.is_none());
    }

    #[test]
    fn a_feature_whose_pieces_were_all_dropped_built_nothing_to_ask_about() {
        let at = At::new("dropped");
        let feature = at.item("f", None, true);
        let piece = at.item("1", Some(feature), false);
        at.to(piece, Dropped, 10);
        at.to(feature, Shipped, 10);
        assert!(at.1.get(feature).unwrap().meant.is_none());
    }

    #[test]
    fn a_no_files_the_words_as_they_are_linked_both_ways() {
        let at = At::new("no");
        let id = at.item("Spending", None, true);
        at.to(id, Shipped, 10);
        assert!(at.say(id, MeantAnswer::No, " \n").is_err(), "say how");
        let words = "The total leaves out the shared card.\n\nIt's  lower than what we spent.";
        let was = at.say(id, MeantAnswer::No, words).unwrap();
        assert!(at.rows(90).is_empty());
        let filed = at.1.get(was.meant.unwrap().item.unwrap()).unwrap();
        assert_eq!(filed.title, "The total leaves out the shared card.");
        assert_eq!(filed.body, "It's  lower than what we spent.");
        assert_eq!((filed.status, filed.kind), (Open, ItemKind::Chore));
        assert_eq!((filed.not_meant, filed.parent), (Some(id), None));
        assert_eq!(at.1.get(id).unwrap().status, Shipped, "it stays shipped");

        let brief = crate::backlog::brief(&filed, &at.1.load());
        assert!(brief.contains("after #1 Spending shipped: it wasn't what I meant"));
        assert!(brief.contains("see where the money goes"), "{brief}");
        // The item it's about gone, it stands on its own.
        at.1.delete(id).unwrap();
        assert!(!crate::backlog::brief(&filed, &at.1.load()).contains("what I meant"));
    }
}
