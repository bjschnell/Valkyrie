//! A diff split into files, as the Review page, the diff beside a session and a
//! review run's pull request (backlog #365) show it. `valkyrie_context::review`
//! reads and splits them.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct FileDiff {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub status: Change,
    pub added: usize,
    pub removed: usize,
    pub binary: bool,
    /// The hunks, from the first `@@`.
    pub patch: String,
    /// The patch was cut.
    pub cut: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Modified,
    Added,
    Deleted,
    Renamed,
    /// Not added to git yet.
    Untracked,
}
