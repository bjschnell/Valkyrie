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
    /// How far its checks are (backlog #800; this and the fields below are
    /// optional, so no protocol bump).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<PrChecks>,
    /// Where its review by people stands on GitHub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<PrApproval>,
    /// Somebody else opened it: it's read for the item that names it, and isn't one
    /// of the user's open pull requests to list.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub theirs: bool,
}

impl WatchedPr {
    /// Its review and how far its checks are, in a line: "approved · 5 of 8 checks
    /// done, started 3m ago". `ago` words a time in seconds since the epoch. `None`
    /// from a daemon that says neither.
    pub fn progress(&self, ago: impl Fn(u64) -> String) -> Option<String> {
        let checks = self.checks.as_ref().map(|c| match (c.total, c.started_at) {
            (0, _) => "no checks".to_owned(),
            (_, None) => format!("{} of {} checks done", c.done, c.total),
            (_, Some(at)) => format!(
                "{} of {} checks done, started {} ago",
                c.done,
                c.total,
                ago(at)
            ),
        });
        let parts: Vec<String> = self
            .approval
            .as_ref()
            .map(PrApproval::label)
            .into_iter()
            .chain(checks)
            .collect();
        (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
    }
}

/// The checks on a pull request's newest commit, commit statuses included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PrChecks {
    pub done: u32,
    /// Those GitHub lists so far: a job that waits for another shows up once that
    /// one is done. None: 0.
    pub total: u32,
    /// When the first started, seconds since the epoch; `None` while none has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<u64>,
}

/// Where a pull request's review by people stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PrApproval {
    pub state: Approval,
    /// Who it waits for: logins and teams. Empty when nobody was asked, and in any
    /// state but `Waiting`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<String>,
    /// `Waiting` or `ChangesRequested` where the repository requires the review:
    /// GitHub refuses the merge until it's given (backlog #816; optional, so no
    /// protocol bump).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Approval {
    Draft,
    Waiting,
    ChangesRequested,
    Approved,
    /// The repository requires no review, and nobody was asked or gave one.
    NotNeeded,
}

impl PrApproval {
    /// What `pr` ("PR #12") waits for before GitHub will merge it; `None` when its
    /// review is no reason to wait.
    pub fn holds(&self, pr: &str) -> Option<String> {
        match self.state {
            Approval::Draft => Some(format!("{pr} to leave draft")),
            Approval::Waiting if self.required => Some(match self.from.is_empty() {
                true => format!("review of {pr}"),
                false => format!("review of {pr} from {}", self.from.join(", ")),
            }),
            Approval::ChangesRequested if self.required => {
                Some(format!("changes requested on {pr}"))
            }
            _ => None,
        }
    }

    pub fn label(&self) -> String {
        match self.state {
            Approval::Draft => "draft".into(),
            Approval::Waiting if self.from.is_empty() => {
                "waiting for review, nobody asked yet".into()
            }
            Approval::Waiting => format!("waiting for review from {}", self.from.join(", ")),
            Approval::ChangesRequested => "changes requested".into(),
            Approval::Approved => "approved".into(),
            Approval::NotNeeded => "no review needed".into(),
        }
    }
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

impl Watch {
    /// Only the user's own pull requests: what a list of them shows.
    pub fn own(mut self) -> Self {
        self.prs.retain(|p| !p.theirs);
        self
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pr_says_its_review_and_its_checks() {
        let pr = |more: serde_json::Value| -> Option<String> {
            let mut v = serde_json::json!({"url": "u", "project": "/r", "state": "pending",
                "detail": "", "read_at": 1});
            v.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            let pr: WatchedPr = serde_json::from_value(v).unwrap();
            pr.progress(|at| format!("{at}s"))
        };
        let says = |more, want: &str| assert_eq!(pr(more).as_deref(), Some(want));
        assert_eq!(pr(serde_json::json!({})), None, "an older daemon");
        says(
            serde_json::json!({"checks": {"done": 5, "total": 8, "started_at": 3},
                "approval": {"state": "approved"}}),
            "approved \u{b7} 5 of 8 checks done, started 3s ago",
        );
        says(
            serde_json::json!({"checks": {"done": 0, "total": 2}, "approval": {"state": "draft"}}),
            "draft \u{b7} 0 of 2 checks done",
        );
        says(
            serde_json::json!({"checks": {"done": 0, "total": 0},
                "approval": {"state": "waiting", "from": ["ann", "acme/web"]}}),
            "waiting for review from ann, acme/web \u{b7} no checks",
        );
        for (state, want) in [
            ("waiting", "waiting for review, nobody asked yet"),
            ("changes_requested", "changes requested"),
            ("not_needed", "no review needed"),
        ] {
            says(serde_json::json!({"approval": {"state": state}}), want);
        }
    }
}
