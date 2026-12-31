//! "Is this what you meant?" (backlog #747): asked once of an item with an accepted
//! intent, after its work is in the default branch.

use crate::{Item, ItemStatus};
use serde::{Deserialize, Serialize};

/// How long the question stays in Needs you, in seconds. It stays on the item.
pub const ASKED_FOR: u64 = 7 * 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum MeantAnswer {
    Yes,
    No,
    /// Not saying: it isn't asked again, though it can still be answered.
    Dismissed,
}

/// The question on a shipped item, and what the user said. Times in seconds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Meant {
    /// When its work was in the default branch; `None` while some of it is still on
    /// its way there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<MeantAnswer>,
    /// When it was answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    /// The item a no filed, by its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<u32>,
}

impl Item {
    /// The question while it's open: asked, and neither answered nor dismissed.
    pub fn meant_open(&self) -> Option<u64> {
        let m = self.meant.as_ref()?;
        let open = self.status == ItemStatus::Shipped && m.answer.is_none();
        m.asked.filter(|_| open)
    }
}
