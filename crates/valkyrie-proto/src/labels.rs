//! The retro's lessons on past-session moments (ADR-0025): a label per failed
//! tool call, shown as that search hit's headline. Never injected on its own.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The retro's lesson on one past-session moment (ADR-0025 §2), stored in
/// `<state dir>/context/<project>/labels.json`. Keyed by the failed tool call:
/// relabelling a moment replaces its lesson, so two never sit side by side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Label {
    /// The Claude conversation the moment is in.
    pub conversation: String,
    /// The failed call's id (`toolu_…`): what the label is keyed by.
    pub call: String,
    /// The lesson: a title on the first line, then a sentence or two.
    pub text: String,
    /// The failure signature of the moment, as `failures.jsonl` has it.
    pub sig: String,
    /// `valkyrie` for the retro's.
    pub by: String,
    /// The Valkyrie session it was written in, or `none`.
    pub session: String,
    /// The checkout's `HEAD` when it was written.
    #[serde(default)]
    pub commit: Option<String>,
    /// The files its text names, found when it was written (ADR-0017 §6).
    #[serde(default)]
    pub anchors: Vec<String>,
    pub created: u64,
}

impl Label {
    /// How a moment is named on a search hit and to `valk sessions forget`: the
    /// conversation's first 8 characters, then the call id's first 14.
    pub fn moment_ref(conversation: &str, call: &str) -> String {
        let conv: String = conversation.chars().take(8).collect();
        let call: String = call.chars().take(14).collect();
        format!("{conv}:{call}")
    }
}

/// What forgetting a label leaves in `labels-forgotten.jsonl`, so the retro
/// doesn't write it again (ADR-0025 §4). The text is gone: only hashes of its
/// words are kept, enough to recognise it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct LabelTombstone {
    pub conversation: String,
    pub call: String,
    pub sig: String,
    /// Hashes of the words that carry its meaning, sorted.
    pub words: Vec<String>,
    /// `agent` or `user`.
    pub by: String,
    pub session: String,
    pub at: u64,
}

/// A lesson as Memory's Lessons tab lists it (#425): the label, the project it's
/// in, and why it may be out of date.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Lesson {
    /// The project's root, where `valk sessions forget` runs for it.
    pub project: PathBuf,
    pub label: Label,
    /// A file it names was deleted or changed a lot since it was written.
    #[serde(default)]
    pub stale: Option<String>,
}
