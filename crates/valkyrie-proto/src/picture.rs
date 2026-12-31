//! What an agent showed the user in its session (backlog #744): a picture, a live
//! HTML page or a link, handed over with `valk show` and kept by the daemon.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum PictureKind {
    Picture,
    /// One self-contained HTML file. It runs scripts: a client shows it sandboxed.
    Page,
    Link,
    /// From a newer build: nothing this one can open.
    #[default]
    #[serde(other)]
    Unknown,
}

impl PictureKind {
    /// The word a list shows it by.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Picture => "picture",
            Self::Page => "page",
            Self::Link => "link",
            Self::Unknown => "other",
        }
    }
}

/// One thing shown in a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Picture {
    /// Counts up within the session's conversation and is never used again.
    pub id: u32,
    pub kind: PictureKind,
    /// What the agent called it, or the file's own name.
    pub label: String,
    /// Seconds since the epoch.
    #[serde(default)]
    pub at: u64,
    /// A link's address; empty for a file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
}

/// One thing to show: a file's absolute path on the daemon's machine, or an
/// http(s) link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct NewPicture {
    pub what: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}
