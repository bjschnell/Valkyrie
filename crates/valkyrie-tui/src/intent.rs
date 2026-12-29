//! An item's intent from the backlog page (backlog #731): `I` writes it in your
//! editor, and an agent's draft is accepted (`a`) or thrown away (`D`, twice).

use crate::backlog::Do;
use crate::{App, Edited};
use anyhow::Result;
use std::path::PathBuf;
use valkyrie_proto::{Intent, Item, ItemChange, ItemStatus};

/// What `a` accepts on `item`: one thing at a time, the item before its draft
/// intent, so neither yes covers the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Accepts {
    Item,
    Intent,
}

impl Accepts {
    pub(crate) fn of(item: &Item) -> Option<Self> {
        if item.status == ItemStatus::Proposed {
            Some(Self::Item)
        } else if item.status == ItemStatus::Open && item.intent_draft.is_some() {
            Some(Self::Intent)
        } else {
            None
        }
    }
}

/// What a key does to `item`'s draft. `shown`: its text is on screen, without which
/// nothing accepts or discards it. `armed`: `D` was pressed on it just now.
pub(crate) fn settle(item: &Item, accept: bool, shown: bool, armed: bool) -> Do {
    let Some(draft) = &item.intent_draft else {
        return Do::Say(format!("#{} has no draft intent", item.number));
    };
    if !shown {
        return Do::Say("read it first: I opens it".into());
    }
    if !accept && !armed {
        return Do::Say(format!(
            "D again throws away {}'s draft intent for #{}",
            draft.by, item.number
        ));
    }
    Do::SettleIntent {
        id: item.id,
        draft: Box::new(draft.clone()),
        accept,
    }
}

impl App {
    /// Opens item `id`'s draft, else its intent, else a blank one, in your editor.
    pub(crate) async fn edit_intent(&mut self, id: u32) {
        let Some(item) = self.items.iter().find(|i| i.id == id) else {
            return self.say("that item is gone".into());
        };
        let draft = item.intent_draft.clone();
        let from = draft.clone().or_else(|| item.intent.clone());
        let title = format!("#{} intent", item.number);
        let what = Edited::Intent {
            id,
            number: item.number,
            draft: draft.map(Box::new),
        };
        self.start_edit(what, from.unwrap_or_default().form(), title)
            .await;
    }

    /// Saves what you wrote as item `id`'s intent. Your file goes only once it's
    /// saved, so a refusal never loses it.
    pub(crate) async fn save_intent(
        &mut self,
        id: u32,
        number: u32,
        draft: Option<Box<Intent>>,
        text: String,
        path: PathBuf,
    ) {
        let intent = match Intent::parse(&text) {
            Ok(i) => Box::new(i),
            Err(why) => {
                return self.say(format!("not saved, yours is in {}: {why}", path.display()));
            }
        };
        let said = match (intent.is_empty(), draft.is_some()) {
            (true, true) => "draft intent thrown away",
            (true, false) => "intent cleared",
            (false, _) => "intent saved",
        };
        match self
            .client
            .change_item(id, ItemChange::Intent { intent, draft })
            .await
        {
            Ok((item, _)) => {
                let _ = std::fs::remove_file(&path);
                self.show_item(item);
                self.say(format!("#{number} {said}"));
            }
            Err(e) => self.say(format!("not saved, yours is in {}: {e:#}", path.display())),
        }
    }

    /// Accepts or throws away the draft that was on screen; the daemon refuses if it
    /// changed since, and the push shows the new one.
    pub(crate) async fn settle_intent(
        &mut self,
        id: u32,
        draft: Box<Intent>,
        accept: bool,
    ) -> Result<()> {
        let change = match accept {
            true => ItemChange::AcceptIntent { draft },
            false => ItemChange::DiscardIntent { draft },
        };
        let (item, _) = self.client.change_item(id, change).await?;
        let did = if accept {
            "accepted: it goes into the brief"
        } else {
            "thrown away"
        };
        self.say(format!("#{} draft intent {did}", item.number));
        self.show_item(item);
        Ok(())
    }

    /// Shows `item` as the daemon answered, not at the next push.
    fn show_item(&mut self, item: Item) {
        if let Some(i) = self.items.iter_mut().find(|i| i.id == item.id) {
            *i = item;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(status: &str, draft: bool) -> Item {
        let mut i: Item = serde_json::from_value(serde_json::json!({
            "id": 9, "number": 2, "title": "t", "status": status, "created": 1, "updated": 1,
        }))
        .unwrap();
        i.intent_draft = draft.then(|| Intent {
            why: "w".into(),
            by: "claude".into(),
            ..Default::default()
        });
        i
    }

    #[test]
    fn a_accepts_the_item_first_and_only_then_its_draft() {
        assert_eq!(Accepts::of(&item("proposed", true)), Some(Accepts::Item));
        assert_eq!(Accepts::of(&item("open", true)), Some(Accepts::Intent));
        assert_eq!(Accepts::of(&item("open", false)), None);
        assert_eq!(Accepts::of(&item("shipped", true)), None);
    }

    #[test]
    fn a_draft_is_settled_only_once_its_read_and_thrown_away_on_the_second_press() {
        let i = item("open", true);
        let done = |accept| Do::SettleIntent {
            id: 9,
            draft: Box::new(i.intent_draft.clone().unwrap()),
            accept,
        };
        let said = |d: Do| matches!(d, Do::Say(_));
        assert_eq!(settle(&i, true, true, false), done(true));
        assert!(said(settle(&i, true, false, false)), "not on screen");
        assert!(said(settle(&i, false, true, false)), "the first D asks");
        assert_eq!(settle(&i, false, true, true), done(false));
        assert!(said(settle(&item("open", false), false, true, true)));
    }
}
