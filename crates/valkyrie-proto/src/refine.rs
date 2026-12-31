//! Refine (backlog #732): an agent reads the code, says an item back as a draft
//! intent and proposes the pieces of work too big for one pull request. The item
//! stays where it is meanwhile: its refining agent isn't one of its `sessions`.

use crate::{Item, ItemStatus, SessionId};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Fewer words than this, with nothing agreed, is thin: Refine is suggested.
pub const THIN_WORDS: usize = 25;

/// What to say when the daemon is from before Refine.
pub const TOO_OLD: &str =
    "this daemon runs an older Valkyrie that can't refine items: update it first (`valk upgrade`)";

/// Whether `error` is a daemon not knowing the request.
pub fn unknown(error: &str) -> bool {
    error.contains("couldn't read `refine_item`")
}

/// The agent refining an item. The daemon forgets it once its session is gone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Refining {
    /// The session, on the daemon `boot`.
    pub session: SessionId,
    #[serde(default)]
    pub boot: u64,
    /// `claude`, or another agent an item can start.
    #[serde(default)]
    pub agent: String,
    /// The throwaway checkout it reads the code in, on no branch.
    #[serde(default)]
    pub checkout: PathBuf,
    /// Seconds since the epoch.
    #[serde(default)]
    pub at: u64,
    /// The user accepted, edited or discarded its draft: it closes once nobody is
    /// using it. A newer draft from it takes this back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub settled: bool,
}

/// A proposed piece as it was on screen when its item's draft was settled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SeenPiece {
    pub id: u32,
    pub title: String,
    #[serde(default)]
    pub body: String,
}

impl SeenPiece {
    pub fn of(item: &Item) -> Self {
        Self {
            id: item.id,
            title: item.title.clone(),
            body: item.body.clone(),
        }
    }
}

/// Why nothing starts an item by itself. The user's own launch is never held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    Refining,
    Draft,
    /// A change to what's agreed (backlog #746).
    Change,
}

impl Held {
    pub fn says(self) -> &'static str {
        match self {
            Self::Refining => "Being refined, so it won't start by itself",
            Self::Change => "A change to its intent waits on you, so it won't start by itself",
            Self::Draft => "Draft intent waits on you, so it won't start by itself",
        }
    }
}

impl Item {
    /// Whether an agent is refining it, its draft not settled yet.
    pub fn being_refined(&self) -> bool {
        self.refining.as_ref().is_some_and(|r| !r.settled)
    }

    /// Why it doesn't start by itself, on an open item.
    pub fn held(&self) -> Option<Held> {
        if self.status != ItemStatus::Open {
            return None;
        }
        if self.being_refined() {
            return Some(Held::Refining);
        }
        self.intent_draft.as_ref().map(|d| match d.is_change() {
            true => Held::Change,
            false => Held::Draft,
        })
    }

    /// The pieces proposed along with its waiting draft: settled with it, all of
    /// them or none. One an agent took for its own work isn't a proposal, and a change
    /// to an agreed intent comes with none: a yes to that covers nothing else.
    pub fn draft_pieces<'a>(&self, items: &'a [Item]) -> Vec<&'a Item> {
        let draft = self.intent_draft.as_ref().filter(|d| !d.is_change());
        if self.status != ItemStatus::Open || draft.is_none() {
            return Vec::new();
        }
        let proposed = |i: &&Item| i.is_proposal();
        self.children(items).into_iter().filter(proposed).collect()
    }

    fn is_proposal(&self) -> bool {
        self.status == ItemStatus::Proposed && self.filed_by.is_some() && self.taken.is_empty()
    }

    /// The item being refined, or whose draft waits, that this is a proposed piece
    /// of: it's answered there, so it doesn't wait on the user by itself.
    pub fn comes_with<'a>(&self, items: &'a [Item]) -> Option<&'a Item> {
        let up = items.iter().find(|i| Some(i.id) == self.parent)?;
        let agreeing = matches!(up.held(), Some(Held::Refining | Held::Draft));
        (self.is_proposal() && agreeing).then_some(up)
    }

    /// Too little written to build from, with nothing agreed: what suggests Refine.
    pub fn thin(&self) -> bool {
        self.status == ItemStatus::Open
            && self.sessions.is_empty()
            && self.refining.is_none()
            && self.intent.is_none()
            && self.intent_draft.is_none()
            && self.checks().is_empty()
            && self.attachments.is_empty()
            && [&self.title, &self.body]
                .iter()
                .map(|t| t.split_whitespace().count())
                .sum::<usize>()
                < THIN_WORDS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u32, more: serde_json::Value) -> Item {
        let mut v = serde_json::json!({
            "id": id, "number": id, "title": "Saved carts", "created": 1, "updated": 1,
        });
        v.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn only_a_short_untouched_item_is_thin() {
        assert!(item(1, serde_json::json!({})).thin());
        let long = "word ".repeat(THIN_WORDS);
        for not in [
            serde_json::json!({"body": long}),
            serde_json::json!({"body": "Done when:\n- it saves"}),
            serde_json::json!({"intent": {"why": "w"}}),
            serde_json::json!({"intent_draft": {"why": "w"}}),
            serde_json::json!({"status": "proposed"}),
            serde_json::json!({"sessions": [3]}),
            serde_json::json!({"attachments": ["/a.png"]}),
            serde_json::json!({"refining": {"session": 3}}),
        ] {
            assert!(!item(1, not.clone()).thin(), "{not}");
        }
    }

    #[test]
    fn an_item_is_held_while_refined_or_while_its_draft_waits() {
        let held = |v| item(1, v).held();
        assert_eq!(held(serde_json::json!({})), None);
        let refining = serde_json::json!({"refining": {"session": 3}, "intent_draft": {}});
        assert_eq!(held(refining), Some(Held::Refining));
        let settled = serde_json::json!({"refining": {"session": 3, "settled": true}});
        assert_eq!(held(settled), None);
        let draft = serde_json::json!({"intent_draft": {"why": "w"}});
        assert_eq!(held(draft), Some(Held::Draft));
    }

    #[test]
    fn a_drafts_pieces_are_the_proposals_under_it() {
        let parent = item(1, serde_json::json!({"intent_draft": {"why": "w"}}));
        let piece = |id, more: serde_json::Value| {
            let mut i = item(id, more);
            i.parent = Some(1);
            i
        };
        let agents = serde_json::json!({"status": "proposed", "filed_by": [7, 3]});
        let mut taken = piece(3, agents.clone());
        taken.taken = vec![3];
        let items = [
            piece(2, agents),
            taken,
            piece(4, serde_json::json!({"status": "open"})),
        ];
        let got: Vec<u32> = parent.draft_pieces(&items).iter().map(|i| i.id).collect();
        assert_eq!(got, [2]);
        // Those wait with it, already while it's being refined.
        let refined = item(1, serde_json::json!({"refining": {"session": 3}}));
        for up in [parent.clone(), refined] {
            let all = [&[up], &items[..]].concat();
            let with = |i: &&Item| i.comes_with(&all).is_some();
            let ids: Vec<u32> = all.iter().filter(with).map(|i| i.id).collect();
            assert_eq!(ids, [2]);
        }
        assert!(
            item(1, serde_json::json!({}))
                .draft_pieces(&items)
                .is_empty()
        );
    }
}
