//! Agent notes (ADR-0017): short, unreviewed texts a tier below decisions, in the
//! same store. Never injected anywhere; an agent reads one only when it asks.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Where a note stands. Only a live one is ever served.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum NoteStatus {
    #[default]
    Live,
    /// A correction replaced it (`replaced_by`). Kept only so the chain reads.
    Replaced,
    /// A decision accepted from it now carries what it said (ADR-0017 §7).
    Promoted,
}

impl NoteStatus {
    pub const ALL: [NoteStatus; 3] = [Self::Live, Self::Replaced, Self::Promoted];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Replaced => "replaced",
            Self::Promoted => "promoted",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// One note, as stored in `<state dir>/context/<project>/notes/NNNN.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Note {
    pub id: u32,
    /// The repository it belongs to. Not stored in the file: the directory says.
    pub project: PathBuf,
    pub text: String,
    pub status: NoteStatus,
    pub created: u64,
    /// `agent`, `user` or `valkyrie`.
    pub by: String,
    /// The Valkyrie session it was written in, or `none`.
    pub session: String,
    #[serde(default)]
    pub conversation: Option<String>,
    /// The checkout's `HEAD` when it was written, read by the daemon itself.
    #[serde(default)]
    pub commit: Option<String>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    /// The files its text names, found when it was written.
    #[serde(default)]
    pub anchors: Vec<String>,
    /// The failure signature it came from, for a note the retro wrote.
    #[serde(default)]
    pub sig: Option<String>,
    #[serde(default)]
    pub replaces: Option<u32>,
    #[serde(default)]
    pub replaced_by: Option<u32>,
    /// Why it may be out of date (ADR-0017 §6). Worked out when it's read, never
    /// stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale: Option<String>,
}

/// A note to write, as a client asks for it. Where it came from is the daemon's to
/// work out, never the client's (ADR-0017 rule 1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct NewNote {
    pub cwd: PathBuf,
    pub text: String,
    /// The note this one corrects: it becomes `replaced` in the same write.
    #[serde(default)]
    pub replaces: Option<u32>,
    /// Write it even though it matches a deleted note. Only a human may.
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub force: bool,
}

/// What `valk notes rm` leaves behind in `notes/deleted.jsonl`, so nothing writes the
/// same note again (ADR-0017 rule 4). The text itself is gone: only hashes of its
/// words are kept, enough to recognise it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Tombstone {
    pub id: u32,
    #[serde(default)]
    pub sig: Option<String>,
    /// Hashes of the words that carry its meaning, sorted.
    pub words: Vec<String>,
    /// `agent` or `user`.
    pub by: String,
    pub session: String,
    pub at: u64,
}

/// A project's notes, every status, with its tombstones.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct NotesListing {
    pub notes: Vec<Note>,
    pub deleted: Vec<Tombstone>,
}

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
