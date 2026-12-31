//! The away digest (backlog #105): what every agent did in a window, one line a
//! session, read from the sessions' event logs. Read-only: it reports, it never
//! acts. Since backlog #358 it's built from the agents' own wrap-ups, checked
//! against the facts (#355): what's on you first, then a line per piece of work
//! by where it is, each with what it opens.

use crate::{SessionId, Work};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// How the digest is grouped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DigestGroup {
    #[default]
    Repo,
    Day,
}

impl DigestGroup {
    pub fn parse_str(s: &str) -> Option<Self> {
        match s {
            "repo" => Some(Self::Repo),
            "day" => Some(Self::Day),
            _ => None,
        }
    }
}

/// Where a session's work ended up. Declared most urgent first: lists sort by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Waiting on you: a question, a permission, a supervisor flag, red CI, or
    /// work left short of shipping not long ago.
    Stuck,
    /// Ended, or idle for hours, with work not shipped.
    Abandoned,
    /// A pull request is open.
    Waiting,
    /// Still at work.
    Working,
    /// Its pull request merged, or its backlog item shipped.
    Shipped,
    /// Finished with nothing left to ship.
    Done,
}

impl Outcome {
    pub const ALL: [Outcome; 6] = [
        Self::Stuck,
        Self::Abandoned,
        Self::Waiting,
        Self::Working,
        Self::Shipped,
        Self::Done,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Stuck => "stuck",
            Self::Abandoned => "abandoned",
            Self::Waiting => "waiting on PR/CI",
            Self::Working => "working",
            Self::Shipped => "shipped",
            Self::Done => "done",
        }
    }
}

/// One agent session in the window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct DigestEntry {
    /// Its event log's name (`<created ns>-<id>`): stable across daemon restarts.
    pub key: String,
    /// The live session, while it runs in this daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// The repository's folder name, or the directory's outside git.
    pub repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// `claude`, `codex`, ...
    pub agent: String,
    /// What it was about, one line: its backlog item, topic, name or first prompt.
    pub what: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<String>,
    pub outcome: Outcome,
    /// Why that outcome, one line ("PR #12 merged", "CI red on PR #9: lint").
    pub detail: String,
    /// The agent's own last line, when it said one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Prompts it was given in the window.
    pub prompts: u32,
    /// First and last activity in the window (ms since the epoch).
    pub first_ms: u64,
    pub last_ms: u64,
    /// When it ended, if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<u64>,
    /// Where its work is, checked against the facts (backlog #355): its agent's
    /// wrap-up with the marks, or the facts' own line without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<Work>,
    /// Which of the digest's groups it's under (backlog #358).
    #[serde(default)]
    pub lane: Lane,
    /// It was a chat (backlog #452).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chat: bool,
    /// The job it was an unattended run of, as its report names it (backlog
    /// #529). Runs logged before that don't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
}

impl DigestEntry {
    /// Its line: the checked wrap-up's, else why its outcome.
    pub fn line(&self) -> &str {
        self.work
            .as_ref()
            .map(|w| w.line.as_str())
            .filter(|l| !l.is_empty())
            .unwrap_or(&self.detail)
    }

    /// What its line opens: the session while it runs, else a resume of it.
    pub fn door(&self) -> Door {
        match self.session {
            Some(id) => Door::Session { id },
            None => Door::Resume {
                key: self.key.clone(),
            },
        }
    }
}

/// The digest's groups under "your moves", in order (doc 14 §4).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Default,
)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Lane {
    /// Being worked on, or stopped short of a pull request.
    InFlight,
    /// A pull request open, CI running or red.
    WaitingOnCi,
    #[default]
    Finished,
}

impl Lane {
    pub const ALL: [Lane; 3] = [Self::InFlight, Self::WaitingOnCi, Self::Finished];

    pub fn label(self) -> &'static str {
        match self {
            Self::InFlight => "in flight",
            Self::WaitingOnCi => "waiting on CI",
            Self::Finished => "finished",
        }
    }
}

/// What a line of the digest opens (backlog #358): one tap or Enter acts on it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "to", rename_all = "snake_case")]
pub enum Door {
    /// A running session, with its reply box focused.
    Session { id: SessionId },
    /// A session that ended: resuming starts it again on its conversation.
    Resume { key: String },
    /// A pull request, in the browser.
    Pr { url: String },
    /// A doc, by its `valk-id`.
    Doc { id: u32 },
    /// A backlog item, by its id.
    Item { id: u32 },
}

/// What kind of move is on you (doc 14 §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum MoveKind {
    /// A question it asked, or a prompt waiting on you.
    Answer,
    /// A plan written, waiting on your approval.
    Approve,
    /// Red CI the supervisor's ci-fix gave up on.
    FixCi,
    /// A green pull request.
    Merge,
    /// Merged, the item not shipped.
    Ship,
    /// An item an agent filed and took, not accepted yet.
    Accept,
    /// Anything else its agent said only you can do.
    Other,
}

/// One thing only you can do, from every session that said it (backlog #358).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Move {
    pub kind: MoveKind,
    /// The action, a verb and its object: "merge PR #381".
    pub text: String,
    /// What the work is about: the first session's `what`.
    pub what: String,
    pub door: Door,
    /// Nothing waits on it, so it's listed last and counted nowhere (backlog #747).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    /// The entries (`key`) it came from, the most recent first.
    pub from: Vec<String>,
    /// The running sessions it waits on you in, the most recent first (backlog #760):
    /// Alt-n goes to them. Only in the queue's push. Additive.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<SessionId>,
    /// Where the facts say otherwise: "⚠ says merge-ready, CI red".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<String>,
    /// Its most recent session's last activity (ms).
    pub last_ms: u64,
    /// When it began to wait (ms), if that's before `last_ms`: another session had
    /// said it already (backlog #758).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<u64>,
    /// How many unfinished items wait behind it (`held_up`).
    #[serde(default, skip_serializing_if = "crate::backlog::is_zero")]
    pub holds: u32,
    /// Something to accept (backlog #745): it's read and answered there, never from
    /// the row alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<Box<crate::Ask>>,
}

impl Move {
    /// How many of `moves` count as waiting on you.
    pub fn count(moves: &[Move]) -> usize {
        moves.iter().filter(|m| !m.quiet).count()
    }

    /// How long it has waited: since when (ms).
    pub fn since(&self) -> u64 {
        self.since_ms.unwrap_or(self.last_ms)
    }

    /// Takes in the times of another that says the same: waiting since the earlier,
    /// last touched at the later.
    pub fn joined_by(&mut self, since: u64, last_ms: u64) {
        let since = self.since().min(since);
        self.last_ms = self.last_ms.max(last_ms);
        self.since_ms = (since < self.last_ms).then_some(since);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Digest {
    /// The window (ms since the epoch).
    pub since_ms: u64,
    pub until_ms: u64,
    /// `since_ms` is when you were last gone, not a time you gave.
    pub away: bool,
    pub by: DigestGroup,
    /// Most urgent first, then most recent.
    pub entries: Vec<DigestEntry>,
    /// What only you can do (backlog #358), as `needs_order` has it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moves: Vec<Move>,
    /// The same, as markdown to paste: a standup, a message.
    pub markdown: String,
}

/// An agent session that has ended, as the history lists it (backlog #150).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PastSession {
    /// What the digest says of it; `entry.key` is what `Resume` takes.
    #[serde(flatten)]
    pub entry: DigestEntry,
    /// When it started (ms since the epoch).
    pub started_ms: u64,
    /// Why it can't be resumed; `None`: it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cannot: Option<String>,
    /// Its directory is gone: resuming adds its worktree back on this branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regrow: Option<String>,
    /// A chat that ended on a reply nobody has opened since (backlog #498).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unread: bool,
    /// A chat Valkyrie ended after it idled (backlog #498): a reply resumes it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub idled: bool,
    /// A chat's moves out (backlog #505), oldest first, renumbered to the
    /// sessions running them; `session: 0` where that session is gone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moved_to: Vec<crate::Moved>,
}
