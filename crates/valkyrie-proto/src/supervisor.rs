//! What the supervisor did (backlog #180, protocol 43): each step it offered and
//! you answered, or a policy took without asking, newest first, for the
//! supervisor page.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// One thing the supervisor did, or offered and got an answer to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SupervisorEntry {
    /// Seconds since the epoch.
    pub at: u64,
    /// The repository it was in.
    pub project: PathBuf,
    /// One line: "you took: fix CI on PR #101", "policy #12: started #45".
    pub said: String,
    /// The policy that took it without asking; `None` when you answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<u32>,
    /// The pull request it was about, as a URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<String>,
}

/// What the PR poll last read of a pull request it watches (backlog #181,
/// protocol 44).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct WatchedPr {
    pub url: String,
    /// The repository it's in.
    pub project: PathBuf,
    /// The backlog item it was read from; `None`: found from a session's branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub state: PrState,
    /// One line: "CI red on PR #101: lint", "checks still running".
    pub detail: String,
    /// When it was read, seconds since the epoch.
    pub read_at: u64,
    /// Where it comes in the order to merge its repository's open PRs, from 1;
    /// `None` when it's the only one there (backlog #215; optional, so no
    /// protocol bump).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<u32>,
    /// One line on how it meets the repository's other open PRs: "merge after
    /// #236: both change src/foo.rs"; `None` when it collides with none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_note: Option<String>,
    /// Where the review of a feature's piece is (backlog #571); `None` when it
    /// gets none (optional, so no protocol bump).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<PieceReview>,
}

/// The review a second agent gives a piece's green pull request (backlog #571),
/// as far as it bears on asking you to merge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PieceReview {
    /// You aren't asked to merge yet.
    pub holds: bool,
    /// Held, what it waits for ("review of PR #12"); else how it ended
    /// ("reviewed", "not reviewed in time").
    pub note: String,
    /// When that became so (ms since the epoch).
    pub since_ms: u64,
}

/// An open pull request, as the poll read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum PrState {
    /// Every check passed and it merges cleanly.
    Green,
    /// Checks still running, or GitHub hasn't worked out whether it merges.
    Pending,
    /// A check failed.
    Red,
    /// It conflicts with its base (red too, maybe).
    Conflicting,
    /// `gh` couldn't read it this time (offline, signed out, too slow).
    Unknown,
}

impl PrState {
    pub fn label(self) -> &'static str {
        match self {
            PrState::Green => "green",
            PrState::Pending => "pending",
            PrState::Red => "red",
            PrState::Conflicting => "conflicting",
            PrState::Unknown => "unread",
        }
    }
}

/// `SupervisorWatch`'s reply, for a client to hold.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Watch {
    pub prs: Vec<WatchedPr>,
    pub polled_at: Option<u64>,
    pub next_at: Option<u64>,
    pub on: bool,
}

/// One merge-ready pull request in a review run (backlog #365, doc 15 G4): what
/// the user reads before pressing merge, comment or skip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PrReview {
    pub url: String,
    /// Its title on GitHub; empty when `gh` didn't say.
    #[serde(default)]
    pub title: String,
    /// What the PR poll last read of it: CI state, its place in the merge order
    /// and the PRs it collides with.
    pub watched: WatchedPr,
    /// Its session's wrap-up: what it did, what it says is left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<crate::wrap::Wrap>,
    /// Its running session, which hears a comment; `None`: it has ended, and a
    /// comment resumes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<crate::SessionId>,
    /// Its diff against its base, as GitHub has it.
    #[serde(default)]
    pub files: Vec<crate::diff::FileDiff>,
    /// Files whose patch was left out to keep the reply small.
    #[serde(default)]
    pub omitted: usize,
    /// Why there's no diff (`gh` failed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_error: Option<String>,
    /// The proof for each of its item's checks (backlog #736); `None` when it has
    /// no item or that has none (optional, so no protocol bump).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<crate::PrProof>,
}
