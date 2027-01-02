//! An agent asking the user to accept something (backlog #745): an item, an item's
//! draft intent, or a plan doc. It's shown where the agent asks and in Needs you, a
//! `Move` with the ask on it, and answered once for both.

use crate::{Doc, Item, SessionId};
use serde::{Deserialize, Serialize};

/// What is to be accepted. Also what names an ask: there's one for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum AskOf {
    /// A proposed item, by its `id`.
    Item { id: u32 },
    /// The draft intent on the item with this `id`, and the pieces that come with it.
    Intent { id: u32 },
    /// The plan doc with this `valk-id`.
    Plan { id: u32 },
}

/// Which of the user's answers `AnswerTold` asks about (backlog #762).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum AnswerOf {
    /// The one to the mockup on the item with this `id`.
    Mockup {
        id: u32,
    },
    Ask {
        of: AskOf,
    },
}

/// An ask waiting on the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Ask {
    pub of: AskOf,
    /// The running session that asks, where it's shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    #[serde(default)]
    pub by: String,
    /// Seconds since the epoch.
    #[serde(default)]
    pub at: u64,
    /// Changes whenever what would be accepted does. An answer names the one that
    /// was on screen.
    pub mark: String,
}

/// An ask with the thing itself, read together, so `ask.mark` is this text's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct AskShown {
    pub ask: Ask,
    /// The item, or the one whose draft intent it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<Box<Item>>,
    /// The proposed pieces a draft intent brings with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pieces: Vec<Item>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<Box<Doc>>,
}
