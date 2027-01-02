//! Wire protocol shared by the daemon and every client (ADR-0003).
//!
//! Frames are a 4-byte big-endian length followed by a JSON body. Requests carry a
//! `req` id that the matching `Ok`/`Err` reply echoes; server pushes (`Screen`,
//! `Exited`) carry none.

pub mod agent;
pub mod ask;
pub mod backlog;
pub mod bug_steps;
pub mod catchup;
pub mod chat;
pub mod check_proof;
pub mod client;
pub mod codec;
pub mod context;
pub mod diff;
pub mod digest;
pub mod disk;
pub mod docs;
pub mod doctor;
pub mod flow;
pub mod intent;
pub mod intent_change;
pub mod ipc;
pub mod job;
pub mod labels;
pub mod layout;
pub mod meant;
pub mod memory;
pub mod mockup;
pub mod nest;
pub mod pastes;
pub mod picture;
pub mod place;
pub mod push;
pub mod quota;
pub mod refine;
pub mod remote;
pub mod report;
pub mod repos;
pub mod schedule;
pub mod screen;
pub mod search;
pub mod supervisor;
pub mod themes;
pub mod tiles;
#[cfg(test)]
mod ts;
pub mod wiki;
pub mod work_step;
pub mod wrap;

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub use agent::{
    AgentState, AgentStatus, AskKind, Conflict, ConflictSide, Flag, QueueItem, Stand, Step,
    StepAction,
};
pub use ask::{AnswerOf, Ask, AskOf, AskShown};
pub use backlog::{
    Feature, TreeRow, chain_after, feature_of, features, held_up, holding_up, merge_after,
    needs_order, start_first, tree_parent,
};
pub use backlog::{
    Item, ItemChange, ItemFacts, ItemKind, ItemLaunch, ItemNote, ItemStatus, KeptItem, LaunchOffer,
    NewItem, Priority, SessionWork, ShippedItem, WorkRole, order, session_work, ship_warnings,
    shipped_checkout,
};
pub use bug_steps::Unreproduced;
pub use chat::{
    CHAT_AGENTS, ChatMoveTo, ChatReply, ChatSettings, Moved, Origin, OriginKind, SessionKind,
    chat_command,
};
pub use check_proof::{CheckProof, CheckState, PrProof};
pub use context::{
    AutoMode, CardGroup, Decision, DecisionCard, DecisionKind, DecisionStatus, Freshness,
    NewDecision, Override, PolicyOverrides, Provenance, Restatement, ReviewAction, ServedTo,
};
pub use digest::{
    Digest, DigestEntry, DigestGroup, Door, Lane, Move, MoveKind, Outcome, PastSession,
};
pub use disk::LowDisk;
pub use docs::{
    CommentState, DeletedDoc, Doc, DocComment, DocKind, DocVersion, DocsListing, FileMention,
    NewDoc, SessionFile,
};
pub use doctor::Finding;
pub use intent::Intent;
pub use intent_change::{IntentAnswer, IntentEdit, IntentPart};
pub use job::{
    Job, JobAction, JobEnv, JobProposal, JobRun, JobRunRecord, JobView, RunUsage, SpecField,
    Trigger,
};
pub use labels::{Label, LabelTombstone, Lesson};
pub use layout::{Axis, Pane, Side};
pub use meant::{Meant, MeantAnswer};
pub use memory::{HeldStart, LowMemory};
pub use mockup::{Mockup, MockupState};
pub use picture::{NewPicture, Picture, PictureKind};
pub use place::{PlaceAt, Placed, place};
pub use push::PushRefusals;
pub use quota::{PlanQuota, Quota, QuotaHeld, QuotaLimit};
pub use refine::{Held, Refining, SeenPiece};
pub use report::{Place, PushPolicy, RunReport, Unattended};
pub use repos::{
    ContextProfile, FolderProfile, KnownRepo, PROFILE_ENV, RepoEdit, RepoList, ScanFolder,
};
pub use screen::{Color, Cursor, CursorShape, Modes, Row, ScreenUpdate, Span, Style};
pub use search::{SearchField, SearchHit, SearchResults};
pub use supervisor::{
    Approval, PieceReview, PrApproval, PrChecks, PrReview, PrState, SupervisorEntry, WatchedPr,
};
pub use wiki::{WikiListing, WikiPage};
pub use work_step::{
    ItemSteps, NewImage, NewStep, StepApproval, StepKind, StepOutcome, StepProof, StepSession,
    StepStands, StepState, StepsShown, WorkStep,
};
pub use wrap::{CloseAct, CloseOut, Reentry, Stage, Work, WorkSide, Wrap};

/// Bumped only on a breaking change; clients check it with `Hello`, and the two
/// sides talk whenever it matches, even across builds.
///
/// Since 63, additions don't bump it: a new request, push, reply, `#[serde(default)]`
/// field or enum value. Each side reads frames with `codec::read_message`, so
/// what it doesn't know fails just that request (the daemon answers "run `valk
/// upgrade`") or is skipped (a push), and the connection carries on. A new value
/// in an enum the daemon sends inside other messages fails the whole message for
/// an older client, unless that enum has a `#[serde(other)]` variant, as
/// `AgentState` and `AskKind` do. Give one to an enum that grows often.
///
/// Breaking, and bumped: removing or renaming a message, field or value, a field
/// without a default, or changing what one means. See docs/contributing.md.
pub const PROTOCOL: u32 = 63;

/// What the desktop app asks the daemon to vouch for (`Vouch`), word for word:
/// the one thing the daemon vouches for a process with no terminal for, once
/// someone has pressed Pair in the app's window (ADR-0020 §5).
pub const VOUCH_DESKTOP_PAIRING: &str = "pairing the desktop app";

/// Which ping sound a `Notify` makes, as the queue's own pings do: `request` for
/// something that needs you, `done` for something that finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum NoticeSound {
    Request,
    Done,
}

/// How a prompt typed into an agent went (`Prompt`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum PromptSent {
    /// A turn began on it.
    Began,
    /// The agent was mid-turn: it takes the prompt up in its own time.
    Queued,
    /// No turn began: it may still be in the input box.
    Unsent,
}

pub type ReqId = u64;
pub type SessionId = u32;

/// What a program is told its terminal looks like: default text and background,
/// and the 16 ANSI colors (black to bright white), each as RGB.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct TermColors {
    pub fg: [u8; 3],
    pub bg: [u8; 3],
    pub ansi: Vec<[u8; 3]>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl Size {
    /// Smallest size the daemon will apply to a PTY and screen.
    pub fn clamped(self) -> Size {
        Size {
            cols: self.cols.max(2),
            rows: self.rows.max(1),
        }
    }
}

/// What to start. New fields take `#[serde(default)]`, and code that builds
/// one ends with `..Default::default()`, so adding one touches no caller.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SpawnSpec {
    pub command: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub name: Option<String>,
    pub size: Size,
    /// The spawning client's login environment (`login_env`); `None` unsets a
    /// variable the daemon inherited from whichever login started it.
    #[serde(default)]
    pub env: Vec<(String, Option<String>)>,
    /// Start in a new git worktree of `cwd`'s repository on this branch (DESIGN
    /// §4.3); empty names the branch after the session. The daemon makes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    /// A session only its spawner knows: left out of lists, the queue and the
    /// restore file, and killed when the connection that spawned it closes. The
    /// TUI's mini terminal is one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// How much steering it gets (backlog #453); `None`: its folder's default,
    /// else `Full`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<ContextProfile>,
    /// Nobody watches it (backlog #450): its end, or a question it asks, files
    /// a report instead of waiting on the user, and it never counts toward the
    /// queue or the tray. Kept across restore.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattended: Option<Unattended>,
    /// A chat (backlog #452): it never waits on the user but for a question,
    /// and stays out of the Inbox's Sessions list. Kept across restore.
    #[serde(default, skip_serializing_if = "SessionKind::is_work")]
    pub kind: SessionKind,
    /// The chat it was moved out of (backlog #497). Kept across restore.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
}

/// Variables tied to one login rather than the user: the daemon outlives the login
/// that started it, so each spawn takes them from the client asking (as tmux's
/// `update-environment` does). Otherwise a later SSH login's agents would get a dead
/// `SSH_AUTH_SOCK` (git push fails) or a deleted `XDG_RUNTIME_DIR`.
pub const LOGIN_ENV: &[&str] = &[
    "SSH_AUTH_SOCK",
    "SSH_CONNECTION",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    // WSL's interop socket, for Windows programs (`powershell.exe`, `clip.exe`).
    "WSL_INTEROP",
];

pub fn login_env() -> Vec<(String, Option<String>)> {
    LOGIN_ENV
        .iter()
        .map(|k| (k.to_string(), std::env::var(k).ok()))
        .collect()
}

/// A linked worktree as `PruneWorktrees` judged it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Worktree {
    pub path: PathBuf,
    /// `None`: a detached `HEAD`.
    pub branch: Option<String>,
    /// Merged, clean, and nothing runs in it or is on it: it may go.
    pub prunable: bool,
    pub removed: bool,
    /// Why it stays, or what taking it away did.
    pub why: String,
    /// Ignored files and folders in it (`target/`, `.env`), which taking it away
    /// deletes too.
    #[serde(default)]
    pub ignored: Vec<String>,
}

/// A client that stays connected, as its `Hello` names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ClientBuild {
    /// `tui` or `web`.
    pub kind: String,
    pub pid: u32,
    /// The protocol it speaks.
    pub protocol: u32,
    /// Its binary, from `binary_id`; `None` where that's unknown (Windows).
    #[serde(default)]
    pub binary: Option<(u64, u64)>,
}

impl ClientBuild {
    /// This process, as a client of the given kind.
    pub fn this(kind: &str) -> ClientBuild {
        ClientBuild {
            kind: kind.into(),
            pid: std::process::id(),
            protocol: PROTOCOL,
            binary: binary_id(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ConnectedClient {
    pub client: ClientBuild,
    /// It speaks the daemon's protocol and runs the daemon's binary (as far as
    /// either side knows its binary).
    pub current: bool,
}

/// This process's executable as (device, inode): two processes with the same one
/// run the same build. Kept from the first call, so call it at startup: on macOS
/// an upgrade renames a new binary over the path later. Linux asks for the running
/// file itself. `None` on Windows.
pub fn binary_id() -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        static ID: std::sync::OnceLock<Option<(u64, u64)>> = std::sync::OnceLock::new();
        *ID.get_or_init(|| {
            let exe = if cfg!(target_os = "linux") {
                PathBuf::from("/proc/self/exe")
            } else {
                std::env::current_exe().ok()?
            };
            let meta = std::fs::metadata(exe).ok()?;
            Some((meta.dev(), meta.ino()))
        })
    }
    #[cfg(windows)]
    None
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SessionInfo {
    pub id: SessionId,
    pub name: String,
    /// `name` is what the agent says it works on, not one the user gave it: clients
    /// show it set apart.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_name: bool,
    pub command: Vec<String>,
    pub cwd: PathBuf,
    pub pid: Option<u32>,
    pub created_unix: u64,
    pub title: Option<String>,
    pub clients: u32,
    /// `None` while running; `Some(code)` once the child exited (`code` may be unknown).
    pub exited: Option<Option<i32>>,
    #[serde(default)]
    pub status: AgentStatus,
    /// When a client last typed into it (ms since the epoch; 0: never). The web
    /// app's server reads it to tell someone at a keyboard from someone away.
    #[serde(default)]
    pub last_input_ms: u64,
    /// The agent's own transcript (Claude's or Codex's JSONL log), when known: the
    /// web app's Chat view reads it (DESIGN §8.7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<PathBuf>,
    /// One line when another live agent's work in the same repository would
    /// conflict with this one's, e.g. "⇄ untangling src/foo.rs lines 40–72 with
    /// #3 api (#3 owns it)" until the two merge cleanly (backlog #347, #349), or
    /// "overlaps session api on src/foo.rs" when only the files are known
    /// (protocol 31). Shown beside the state, which it never
    /// changes; clients mark a line not starting with ⇄ as a warning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlap: Option<String>,
    /// A short status the agent or a script published on it with `valk status`,
    /// e.g. "tests 41/50" (backlog #117, protocol 39). Gone once its time is up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    /// A second look (backlog #352): while a cheap model reads this stuck
    /// agent's moment, "second look…"; then "second look: <its suggestion>",
    /// until the next attempt shows whether it helped. Beside the state, which
    /// it never changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ghost: Option<String>,
    /// Where its agent said its work got to at the end of its last turn (`valk
    /// wrap`, backlog #354, protocol 62). Kept until the next one; `was` once a
    /// turn began after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrap: Option<Wrap>,
    /// Where its work is, checked against the wrap-up (backlog #355): what the
    /// row shows once its turn ended. Additive: older clients ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<Work>,
    /// The first prompt the user typed into it, quoted (backlog #360): what its
    /// re-entry card calls the goal when it isn't on a backlog item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    /// The supervisor session (protocol 45): there's at most one
    /// running, and clients mark its tab.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supervisor: bool,
    /// Watched: on the board, which clients show as Watch, several sessions'
    /// work side by side (backlog #378, #381). Since when, in ms since the epoch,
    /// which orders it. Every client watches the same sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board: Option<u64>,
    /// How much steering it gets, once settled at its start (backlog #453):
    /// left out when it's `Full`.
    #[serde(default, skip_serializing_if = "is_full")]
    pub profile: ContextProfile,
    /// An unattended run's job and push policy (backlog #450).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattended: Option<Unattended>,
    /// A chat (backlog #452); left out for work.
    #[serde(default, skip_serializing_if = "SessionKind::is_work")]
    pub kind: SessionKind,
    /// The chat it was moved out of (backlog #497).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    /// A chat's moves to a project (backlog #497), oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moved_to: Vec<Moved>,
    /// The session whose agent started it (backlog #668), which Home lists it
    /// under (`nest`). None for one the user or the daemon started; it may name
    /// one that has gone since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<SessionId>,
    /// Whose move it is (backlog #757), for its dot: only in the session list, and
    /// left out for a chat. Read it with `stands`. Additive: older clients ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stand: Option<Stand>,
    /// The newest picture shown in it since the daemon started (backlog #744): a
    /// client with the list open asks again when it moves. Additive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<u32>,
    /// It's at the merge guard's confirm (ADR-0015 §1), whose yes merges (backlog
    /// #762). `None`: its daemon is too old to say. Additive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_confirm: Option<bool>,
}

impl SessionInfo {
    /// Whose move it is, for its dot and word.
    pub fn stands(&self) -> Stand {
        match self.exited {
            Some(_) => Stand::Exited,
            None => (self.stand.filter(|s| *s != Stand::Unknown))
                .unwrap_or_else(|| Stand::of(self.status.state)),
        }
    }

    /// Whether its name is lit: it waits on the user, or it's in the queue
    /// (`queued`) and nobody else has it.
    pub fn lit(&self, queued: bool) -> bool {
        match self.stands() {
            Stand::NeedsYou => true,
            Stand::Waiting | Stand::Working | Stand::Paused => queued && self.stand.is_none(),
            _ => queued,
        }
    }
}

fn is_full(p: &ContextProfile) -> bool {
    *p == ContextProfile::Full
}

/// How many sessions the board (Watch) holds at once.
pub const BOARD_MAX: usize = 4;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMsg {
    /// Version check. A daemon older than protocol 2 doesn't know it and hangs up.
    Hello {
        req: ReqId,
        /// Sent by the clients that stay connected (the TUI, `valk web`), so the
        /// daemon can tell `valk upgrade` which ones run an older build.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client: Option<ClientBuild>,
    },
    /// The connected clients that said who they are in their `Hello`. Replies
    /// `Clients`. A daemon from before it hangs up.
    Clients {
        req: ReqId,
    },
    Spawn {
        req: ReqId,
        spec: SpawnSpec,
    },
    List {
        req: ReqId,
    },
    Kill {
        req: ReqId,
        session: SessionId,
    },
    /// Subscribe this connection to a session's screen. Replaces any previous attachment.
    /// With a size the session takes it (the TUI); without, the screen is watched at
    /// whatever size it has (a phone must not shrink the desktop's session).
    Attach {
        req: ReqId,
        session: SessionId,
        size: Option<Size>,
    },
    /// Subscribe this connection to every pane of a tab (DESIGN §8.9), each taking
    /// its size: the connection then watches exactly these. Panes it already watched
    /// carry on without a new snapshot.
    AttachPanes {
        req: ReqId,
        panes: Vec<(SessionId, Size)>,
    },
    Detach {
        req: ReqId,
    },
    /// Start `spec` as a new pane on `side` of `session`, in the same tab. Replies
    /// `Session`.
    Split {
        req: ReqId,
        session: SessionId,
        side: Side,
        spec: SpawnSpec,
    },
    /// Move the divider between the panes of `a` and `b` (the split where they part):
    /// `a`'s side gets `ratio` thousandths of the room.
    Ratio {
        req: ReqId,
        a: SessionId,
        b: SessionId,
        ratio: u16,
    },
    /// Plain-text dump of the visible screen.
    Dump {
        req: ReqId,
        session: SessionId,
    },
    /// One screenful of a session's scrollback (history above the screen, then the
    /// screen), for scrolling back while attached.
    Scrollback {
        req: ReqId,
        session: SessionId,
        anchor: ScrollAnchor,
    },
    Input {
        session: SessionId,
        data: Vec<u8>,
    },
    /// You're at this TUI: a key or the mouse on its own screens, which no `Input`
    /// carries. Counts as being at the keyboard, for the away digest and phone
    /// pushes (protocol 61, backlog #361). No reply.
    Here,
    /// When you were last at the keyboard (protocol 61). Replies `Presence`.
    Presence {
        req: ReqId,
    },
    Resize {
        session: SessionId,
        size: Size,
    },
    /// The client terminal's cell size in pixels, for programs that size images by
    /// it. Without `session`, the default for sessions spawned from now on. No reply.
    CellPixels {
        session: Option<SessionId>,
        width: u16,
        height: u16,
    },
    /// Whether the client's terminal draws Kitty graphics (backlog #771), so a program
    /// that asks one of these sessions gets silence, as that terminal would give, and
    /// not a yes nothing comes of. For every session, by the client that said it last.
    /// No reply.
    TermImages {
        draws: bool,
    },
    /// The colors the client draws a session with, so a program that asks the
    /// terminal for its background or palette (OSC 4/10/11) gets the answer a real
    /// terminal would give. With `session`, that session only; without, the default
    /// for sessions spawned from now on. `colors: None` puts the stock dark palette
    /// back. No reply.
    TermColors {
        session: Option<SessionId>,
        colors: Option<TermColors>,
    },
    /// An agent hook event, forwarded by `valk hook <agent>`. No reply:
    /// the hook never waits on the daemon.
    Hook {
        session: SessionId,
        agent: String,
        /// When the hook process sent it (µs since the epoch); orders racing hooks.
        sent_us: u64,
        payload: serde_json::Value,
    },
    /// The plan's quota, as `valk statusline` read it from Claude Code (protocol
    /// 30). No reply; pushed on to queue watchers as `Quota`.
    Quota {
        quota: Quota,
    },
    /// Subscribe this connection to `Queue` pushes, starting with the current queue.
    WatchQueue {
        req: ReqId,
    },
    /// Subscribe this connection to `Notice` pushes (protocol 29). `shows` is for
    /// clients that put them in front of someone (a TUI): a `Notify` counts those,
    /// so a sender knows whether to deliver it itself. A relay, like the web
    /// server's push, leaves it off and gets the notices without being counted.
    WatchNotices {
        req: ReqId,
        #[serde(default)]
        shows: bool,
    },
    /// Raise a toast and a ping on every client watching notices (`valk notify`,
    /// protocol 29). `sound` is `request` or `done`, else the toast is silent.
    /// Anyone may send one, agents included. Replies `Notified`.
    Notify {
        req: ReqId,
        text: String,
        #[serde(default)]
        sound: Option<NoticeSound>,
    },
    /// Mark a report read (backlog #450): it leaves the inbox for history, and
    /// its session's current state counts as seen. Replies `Done`; an unknown
    /// id is an error.
    MarkReportRead {
        req: ReqId,
        id: u64,
    },
    /// Scheduled jobs (backlog #451): list, add, change, remove, pause, run now
    /// or retry, and run history. Replies `Jobs` or `JobRuns`.
    Jobs {
        req: ReqId,
        action: JobAction,
    },
    /// Where chats run and on what (backlog #452); `set` changes it first,
    /// which is the user's only, as it can name an account. Replies
    /// `ChatSettings`.
    ChatSettings {
        req: ReqId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        set: Option<ChatSettings>,
    },
    /// Start a chat (backlog #452) in the home folder on the default agent,
    /// opening on `text` (empty: none), on `model` if given, else the
    /// settings'. Replies `Session`.
    StartChat {
        req: ReqId,
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        size: Size,
        /// The client's login environment, as `SpawnSpec::env`.
        #[serde(default)]
        env: Vec<(String, Option<String>)>,
    },
    /// The summary a move of chat `session` to a project would take (backlog
    /// #497), written by the chat's own agent and model on the account it
    /// started on, never another; when that can't be done, its last reply,
    /// and why. The user's only. Replies `MoveDraft`.
    DraftMove {
        req: ReqId,
        session: SessionId,
    },
    /// Moves chat `session` to a project (backlog #497): starts `agent` in
    /// `cwd` on a brief holding `summary` (and, with `transcript`, a file of
    /// the whole chat), with the chat as its origin. The chat keeps running.
    /// `profile` `None`: the folder's own. The user's only. Replies `Session`.
    MoveChat {
        req: ReqId,
        session: SessionId,
        cwd: PathBuf,
        agent: String,
        #[serde(default)]
        model: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<ContextProfile>,
        summary: String,
        #[serde(default)]
        transcript: bool,
        size: Size,
        /// The client's login environment, as `SpawnSpec::env`.
        #[serde(default)]
        env: Vec<(String, Option<String>)>,
    },
    /// Mark a session's current state seen (DESIGN §14.4). Ignored if the session has
    /// moved past `seq` since the client looked.
    MarkSeen {
        req: ReqId,
        session: SessionId,
        seq: u64,
    },
    /// Move a session's tab to place `to` among the tabs (the order every client
    /// shows). Its panes move with it.
    Move {
        req: ReqId,
        session: SessionId,
        to: usize,
    },
    /// Publish a short status on a session's tab and home row, e.g. "tests 41/50"
    /// (`valk status`, protocol 39), replacing any it had. `None` clears it. It
    /// lasts `ttl_secs` (0: until replaced or cleared). Replies `Done`.
    Report {
        req: ReqId,
        session: SessionId,
        text: Option<String>,
        ttl_secs: u64,
    },
    /// Where a session's work got to, from its agent at the end of a turn (`valk
    /// wrap`, protocol 62); `None` takes it down. The daemon cleans it and stamps
    /// the time. Replies `Done`.
    Wrap {
        req: ReqId,
        session: SessionId,
        wrap: Option<Wrap>,
    },
    /// Put a session on the board, which clients show as Watch (`on`), or take
    /// it off (backlog #378). The board holds `BOARD_MAX`; one more is refused. Replies `Done`.
    Board {
        req: ReqId,
        session: SessionId,
        on: bool,
    },
    /// Give a session its own name; `None` goes back to the default, its directory.
    Rename {
        req: ReqId,
        session: SessionId,
        name: Option<String>,
    },
    /// Re-exec the daemon as `exe`, keeping every session. Only a refusal
    /// is answered; on success the connection simply closes and the next `Hello`
    /// reports a higher `generation`.
    Upgrade {
        req: ReqId,
        exe: PathBuf,
    },
    /// Record a project decision. Replies `Decision`. From a session
    /// running an agent it is only ever proposed.
    Decide {
        req: ReqId,
        decision: NewDecision,
    },
    /// Accept, reject, retire or reword a decision. Replies `Decision`.
    Review {
        req: ReqId,
        project: PathBuf,
        id: u32,
        action: ReviewAction,
        /// The decision's `updated` as the reviewer saw it: refused if it changed
        /// since, so what's accepted is what was read.
        #[serde(default)]
        seen: Option<u64>,
    },
    /// The decisions of the project holding `cwd`, or of every project. Replies
    /// `Decisions`.
    Decisions {
        req: ReqId,
        cwd: Option<PathBuf>,
    },
    /// Which sessions' corrections are read for decisions; `None` only asks.
    /// Setting it is for the user only. Replies `Text` with the mode.
    Auto {
        req: ReqId,
        mode: Option<AutoMode>,
    },
    /// What a session's agent should hear about the other agents in its repository
    /// (DESIGN §6.5), asked by its context hook on each prompt. Replies `Text`,
    /// empty when there's nothing it hasn't been told.
    Siblings {
        req: ReqId,
        session: SessionId,
    },
    /// What a session's agent should hear before it edits `file` (an absolute
    /// path): the regions other live agents changed there that the edit meets,
    /// each version once (backlog #348). `lines` are the edited lines,
    /// `start..=end` from 1, as the file stands; `None` for anywhere in it, as a
    /// whole-file write. Asked by its `PreToolUse` hook and answered from the
    /// daemon's last overlap poll. Replies `Text`, empty when there's nothing new.
    EditCheck {
        req: ReqId,
        session: SessionId,
        file: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lines: Option<Vec<(u32, u32)>>,
    },
    /// Asks whether the connecting process is a human's (ADR-0007 §4), before doing
    /// something only the user may, like pairing a phone. Replies `Done`, or an
    /// error naming `what`.
    Vouch {
        req: ReqId,
        what: String,
    },
    /// Writes down a backlog item (DESIGN §8.12). Replies `Item`.
    AddItem {
        req: ReqId,
        item: NewItem,
        /// Also take it for the caller's session, with its branch and pull request
        /// (protocol 18): an agent tracking work it does that nobody planned. From
        /// inside a valk session only.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        take: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pr: Option<String>,
    },
    /// Every backlog item. Replies `Items`.
    Items {
        req: ReqId,
    },
    /// Rewords, moves, ships, drops or reopens an item. Replies `Item`.
    ChangeItem {
        req: ReqId,
        id: u32,
        change: ItemChange,
    },
    /// Deletes an item for good, the user only: refused while an agent runs on it,
    /// or while its worktree has work in it. Replies `Item`, the one deleted.
    DeleteItem {
        req: ReqId,
        id: u32,
    },
    /// Leaves a note on an item. An agent's on an item its session wasn't
    /// launched for is kept out of the item's brief. Replies `Item`.
    NoteItem {
        req: ReqId,
        id: u32,
        text: String,
    },
    /// What the item's checkout holds now. Replies `ItemFacts`.
    ItemFacts {
        req: ReqId,
        id: u32,
    },
    /// Records a step on an item, with its proof (backlog #733). Anyone may; who
    /// did is kept with it. Replies `Item`.
    RecordStep {
        req: ReqId,
        id: u32,
        step: Box<NewStep>,
    },
    /// Every step recorded on an item. Replies `ItemSteps`.
    ItemSteps {
        req: ReqId,
        id: u32,
    },
    /// The user's answer to a step: approved, or changes wanted. Theirs only.
    /// Replies `Item`.
    AnswerStep {
        req: ReqId,
        id: u32,
        step: u32,
        approved: bool,
        #[serde(default)]
        comment: String,
    },
    /// Asks the user to accept something, from the agent's own session (backlog
    /// #745). An item already accepted is asked about for its draft intent. Replies
    /// `Text`.
    AskUser {
        req: ReqId,
        of: AskOf,
    },
    /// What an ask would have accepted, to read before answering. The user only.
    /// Replies `Ask`.
    ReadAsk {
        req: ReqId,
        of: AskOf,
    },
    /// The user's answer to an ask: accepted, or not yet. Theirs only. `mark` is the
    /// one that was on screen (`Ask::mark`): if it changed since, nothing is accepted
    /// and the new one comes back. Replies `AskAnswered`.
    AnswerAsk {
        req: ReqId,
        of: AskOf,
        mark: String,
        accept: bool,
        #[serde(default)]
        comment: String,
    },
    /// Whether the agent has the answer just given (backlog #762), once that's known:
    /// it can take a few seconds. Replies `Told`.
    AnswerTold {
        req: ReqId,
        of: AnswerOf,
    },
    /// Where an image a step on an item kept is, by its stored name, on the
    /// daemon's machine. Replies `Text`, the path.
    StepImage {
        req: ReqId,
        id: u32,
        name: String,
    },
    /// That image itself, for a client on another machine (backlog #771). Replies
    /// `Bytes`.
    ReadStepImage {
        req: ReqId,
        id: u32,
        name: String,
    },
    /// Starts or leaves the repository's ready item the supervisor offers
    /// (protocol 27): the user only, and only the offer
    /// waiting (`id`). `launch` starts it as the board's Launch would; false leaves
    /// it, and the next ready item is offered instead. Replies `Session` when
    /// started, `Text` when left.
    AnswerLaunch {
        req: ReqId,
        project: PathBuf,
        id: u64,
        launch: bool,
    },
    /// What the supervisor did over the last 90 days, newest first (backlog
    /// #180, protocol 43): steps you answered and steps policies took.
    /// Read-only. Replies `SupervisorLog`.
    SupervisorLog {
        req: ReqId,
    },
    /// The pull requests the supervisor's poll watches, as it last read them, and
    /// when it reads them next (backlog #181, protocol 44). Read-only. Replies
    /// `SupervisorWatch`.
    SupervisorWatch {
        req: ReqId,
        /// Read them from GitHub first, unless that was done seconds ago: the view
        /// that shows them opened or came back into focus (backlog #800). An older
        /// daemon answers with its last read.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        fresh: bool,
    },
    /// The agents held back for want of memory (backlog #593), as
    /// `ServerMsg::Memory` pushes them. Replies `Memory`.
    Memory {
        req: ReqId,
    },
    /// Whether the supervisor runs (protocol 26): off, it offers no
    /// steps and takes none on its own, though the PR poll still flags sessions.
    /// `None` only asks; setting it is for the user only. Replies `Text`, `on` or
    /// `off`.
    Supervise {
        req: ReqId,
        on: Option<bool>,
    },
    /// Whether the daemon keeps `valk web` running on this machine, bound to
    /// localhost (backlog #316, protocol 55): `web_server` in `settings.toml`, on
    /// by default. `None` only asks; setting it is for the user only. Replies
    /// `Text`, `on` or `off`.
    WebServer {
        req: ReqId,
        on: Option<bool>,
    },
    /// Whether Context is on: `context` in `settings.toml` on the
    /// daemon's machine, which its policies and hooks read (backlog #317,
    /// protocol 58). `None` only asks; setting it is for the user only, and the
    /// daemon then adds or removes its machine's Claude Code hook. Replies
    /// `Text`, `on` or `off`.
    Context {
        req: ReqId,
        on: Option<bool>,
    },
    /// The daemon's web server page (backlog #321, protocol 56): `web_server`,
    /// `web_listen` and `web_url` in `settings.toml`, each set when `Some`, then
    /// what the server is doing. An empty `url` goes back to the default (the
    /// tailnet name). Setting any of them is for the user only. Replies
    /// `WebServerState`.
    WebServerConfig {
        req: ReqId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<bool>,
        /// An address like `127.0.0.1:8790` or `0.0.0.0:8790`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        listen: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        /// `host_listen`: the host listener for the user's other
        /// machines, on this machine's tailnet addresses only. Off by default.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_listen: Option<bool>,
        /// `host_port`: the host listener's port, 7879 unless set.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_port: Option<u16>,
    },
    /// The daemon's own `valk web` says where its host listener
    /// bound, so the web server page names only addresses that listen (backlog
    /// #489). Sent again each time it looks at the tailnet. Taken only from the
    /// server the daemon runs. Replies `Done`.
    WebHostBound {
        req: ReqId,
        /// The addresses it listens on, as `ip:port`; empty when none.
        #[serde(default)]
        addrs: Vec<String>,
        /// Why it doesn't listen, when it doesn't.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// The user's other machines: `hosts` in `settings.toml`, the
    /// list `valk web`'s `/hosts/{name}/ws` proxy and the connections screens
    /// read. Names only, never tokens. `None` only asks; setting it is for the
    /// user only, and each entry must be a tailnet machine name with an optional
    /// `:port`. Replies `Hosts`.
    Hosts {
        req: ReqId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        set: Option<Vec<String>>,
    },
    /// Which of `hosts` new chats start on (backlog #530): `chat_host` in
    /// `settings.toml`, by machine name. `None` only asks; an empty name is this
    /// machine. Setting it is for the user only. Replies `Hosts`.
    ChatHost {
        req: ReqId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        set: Option<String>,
    },
    /// Whether the daemon updates itself (backlog #377, #473): `follow_main` in
    /// `settings.toml`, off by default, shown as "Automatically update". On, a
    /// stable or edge install downloads its channel's new release, and a source
    /// install pulls and builds main, then hands the daemon to the new binary
    /// once no agent is mid-turn. `None` only asks; setting it is for the user
    /// only, and turning it on is refused where it can't (Windows, or not the
    /// daemon serving this machine). Replies `FollowMain`.
    FollowMain {
        req: ReqId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<bool>,
    },
    /// Whether a second agent reviews each piece's green pull request (backlog
    /// #571): `piece_reviews` in `settings.toml`, off by default since each review
    /// costs quota (#634). `None` only asks; setting it is for the user only. Replies `Text`, "on" or "off".
    PieceReviews {
        req: ReqId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<bool>,
    },
    /// A reviewer's answer on the pull request it was started for (backlog #571):
    /// what it checked, or what it found. Taken from its own session only.
    ReviewVerdict {
        req: ReqId,
        pass: bool,
        text: String,
    },
    /// Starts the supervisor session (backlog #236, protocol 45):
    /// one Claude session that reads every other agent session and prompts the
    /// idle ones. With one already running, replies with it instead of starting
    /// another. The user only, and not while `valk supervise off`. `size` and
    /// `env` are as in `SpawnSpec`; an empty `cwd` is the daemon's default.
    /// Replies `Session`.
    SupervisorSession {
        req: ReqId,
        cwd: PathBuf,
        size: Size,
        #[serde(default)]
        env: Vec<(String, Option<String>)>,
    },
    /// Takes a step on a flagged session (protocol 25): the user
    /// only, and only while the session still shows the flag raised at `seq`.
    /// `action` is the one offered, its `alt`, or `leave`, which drops the offer
    /// and keeps the flag. Replies `StepTaken`.
    TakeStep {
        req: ReqId,
        session: SessionId,
        seq: u64,
        action: StepAction,
    },
    /// From an agent's session: it can't work around lines another live agent
    /// owns (backlog #350), with one line on why. Its conflicts go to the user's
    /// queue once it stops. Replies `Text`, what it was told.
    Untangle {
        req: ReqId,
        session: SessionId,
        why: String,
    },
    /// Claims an accepted item for the caller's session, as a launch would link it,
    /// so its lane follows that session; and records its branch, pull request and
    /// checkout, when given. From inside a valk session only, agent or user. Refused while
    /// another live session is on the item, unless the user `steal`s it (protocol
    /// 17), which hands it to their session. Replies `Item`.
    TakeItem {
        req: ReqId,
        id: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pr: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        steal: bool,
        /// The linked worktree the work is in, on the item's branch, when the
        /// session made it itself (backlog #411): recorded as the item's
        /// checkout, so shipping takes it away as it does a launch's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checkout: Option<PathBuf>,
    },
    /// Writes an item down for a live agent session started outside the backlog
    /// and links that session to it, as a launch would, so its lane follows the
    /// session (protocol 19). The user only (ADR-0007): an agent can't adopt
    /// itself or another. The title defaults to the session's own name, else what
    /// it was last asked; the repository is the one its folder is in, the branch
    /// the one checked out there unless that's the default. The checkout stays as
    /// it is and isn't recorded, so shipping never takes it away. Replies `Item`.
    AdoptSession {
        req: ReqId,
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default)]
        kind: ItemKind,
    },
    /// The item the caller's session is on, by launch, take or adoption: the
    /// newest, when several (protocol 19). Replies `Item`.
    MyItem {
        req: ReqId,
    },
    /// What the daemon saw of the caller's session's current turn, for the Stop
    /// hook's wrap-up nudge (backlog #357). Replies `Turn`.
    MyTurn {
        req: ReqId,
    },
    /// Acts on a session's close-out (backlog #362): closes it and takes its
    /// shipped items' clean worktrees away, types the next piece of its chain
    /// into it, or returns its item to the backlog (the user only). Replies
    /// `Text`, saying what happened.
    CloseOut {
        req: ReqId,
        session: SessionId,
        act: CloseAct,
    },
    /// A merge-ready pull request the PR poll watches, for a review run (backlog
    /// #365): its diff, its session's wrap-up, CI state and collisions. Replies
    /// `PrReview`.
    ReviewPr {
        req: ReqId,
        url: String,
    },
    /// Merges a pull request the PR poll watches with `gh pr merge --merge`, as
    /// the user (backlog #365): the user only, never an agent (ADR-0015). Its
    /// repository's PRs are read again before the reply, so the next one's
    /// collisions are fresh. Replies `Text`.
    MergePr {
        req: ReqId,
        url: String,
    },
    /// `Input` for a script (`valk send`), which has to know whether it was typed:
    /// replies `Done`, or why the daemon refused it (backlog #616).
    Type {
        req: ReqId,
        session: SessionId,
        data: Vec<u8>,
    },
    /// Types `text` into the agent in `session` as a prompt and submits it, and
    /// replies `Prompted` once a turn begins or none has after a few more Enters.
    Prompt {
        req: ReqId,
        session: SessionId,
        text: String,
    },
    /// The user's comment on a pull request in a review run, to its session as
    /// its next prompt; an ended session is resumed with it (backlog #365).
    /// Not a GitHub comment. Replies `Text`.
    CommentPr {
        req: ReqId,
        url: String,
        text: String,
    },
    /// Ships every open item whose branch is merged into the default branch, as
    /// last fetched (the daemon doesn't fetch): the user only. With `dry_run`,
    /// anyone may ask what would ship; `only` ships just those items, each checked
    /// again, so what's shipped is what the user was shown. Replies `Shipped`.
    ShipMerged {
        req: ReqId,
        #[serde(default)]
        dry_run: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        only: Option<Vec<u32>>,
    },
    /// Starts an agent on an item, in its own worktree unless `worktree` is false
    /// (a later launch goes back to the first one's). Replies `Session`.
    LaunchItem {
        req: ReqId,
        id: u32,
        /// `claude` or `codex`.
        agent: String,
        #[serde(default = "yes")]
        worktree: bool,
        size: Size,
        #[serde(default)]
        env: Vec<(String, Option<String>)>,
        /// The model to run (protocol 20): `None` keeps the one the item's last
        /// launch of `agent` ran, `""` is the agent's own default.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// Starts an agent that says item `id` back as a draft intent (backlog #732), in
    /// a throwaway checkout on no branch, or finds the one already on it. `model` as
    /// `LaunchItem` has it. Replies `Session`.
    RefineItem {
        req: ReqId,
        id: u32,
        agent: String,
        size: Size,
        #[serde(default)]
        env: Vec<(String, Option<String>)>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// Whether a message to `session` is half written on the device `from`, which
    /// only it can see: a refining agent isn't closed on one. No reply.
    HalfWritten {
        session: SessionId,
        from: String,
        on: bool,
    },
    /// Deletes the cargo `target/` of every linked worktree of the repositories
    /// the daemon knows of that nothing built in for an hour, whatever its work
    /// (protocol 53): what the Inbox's low-disk row offers. Never one cargo
    /// builds in or a program runs from. Replies `Text`, saying what it freed.
    FreeDisk {
        req: ReqId,
    },
    /// Checks the install's health now (backlog #373), and with `fix` first puts
    /// right what's safe to, which is the user's only. Replies `Doctor`.
    Doctor {
        req: ReqId,
        #[serde(default)]
        fix: bool,
    },
    /// Takes the findings shown off Home until there's another: the user's only.
    HideFindings {
        req: ReqId,
    },
    /// Judges each linked worktree of `cwd`'s repository for removal (DESIGN §4.3),
    /// and with `remove` takes away those that pass: the user only. Replies
    /// `Worktrees`.
    PruneWorktrees {
        req: ReqId,
        cwd: PathBuf,
        /// Count `origin`'s default branch as merged into; false when the client
        /// couldn't fetch it, so only the main checkout's `HEAD` counts.
        remote: bool,
        remove: bool,
    },
    /// Writes a doc into the docs folder (protocol 32). Replies `Doc`,
    /// with its text and hash.
    WriteDoc {
        req: ReqId,
        doc: NewDoc,
    },
    /// A plan the caller's agent wrote to its own plans folder (`~/.claude/plans`),
    /// kept as a plan doc of its session (ADR-0021 item 11): made on the first
    /// write, updated on later ones. Replies `Text`: what the agent has to hear,
    /// empty when nothing.
    SavePlan {
        req: ReqId,
        /// The draft's path, which tells one draft from another. Never opened.
        path: String,
        cwd: PathBuf,
        /// The conversation the hook ran for: another than the session's (a
        /// `claude -p` its agent ran) isn't the session's plan.
        #[serde(default)]
        conversation: Option<String>,
        body: String,
        /// Sent as a turn ends, not after a write: only what the agent must act on
        /// is worth keeping it going for.
        #[serde(default)]
        stop: bool,
    },
    /// A doc by its `valk-id` or its path under the docs folder, giving one that has
    /// no id an id. Replies `Doc`, with its text and hash.
    ReadDoc {
        req: ReqId,
        which: String,
    },
    /// Replaces a doc's body, if `base` is still the hash of what's on disk; the
    /// version replaced is kept. Replies `Doc`.
    EditDoc {
        req: ReqId,
        id: u32,
        base: String,
        body: String,
    },
    /// Every doc, newest first, without their text. Replies `Docs`; with
    /// `count_only`, with no docs, just the unread count (the Inbox's poll),
    /// which the daemon may answer from a count up to 30 s old. With `session`
    /// (protocol 54, backlog #311), only the docs that session wrote, for its
    /// side pane; listing them marks nothing read.
    Docs {
        req: ReqId,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        count_only: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<SessionId>,
    },
    /// A session's markdown and text files (protocol 57): those
    /// its branch and working tree changed, each checked. With `check`, paths
    /// mentioned in its chat or pane; the reply's `passing` names the ones that
    /// pass the same checks. Only the user or that session's own process asks.
    /// Replies `SessionFiles`.
    SessionFiles {
        req: ReqId,
        session: SessionId,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        check: Vec<String>,
    },
    /// One of a session's files by its path in the repository, checked, cleaned
    /// like a doc's body (protocol 57). Replies `SessionFileText`.
    ReadSessionFile {
        req: ReqId,
        session: SessionId,
        path: String,
    },
    /// Shows pictures, HTML pages or links in a session (`valk show`, backlog
    /// #744): copied from the paths given. Only the user at this machine or that
    /// session's own process. Replies `Pictures`.
    ShowPictures {
        req: ReqId,
        session: SessionId,
        show: Vec<NewPicture>,
    },
    /// What was shown in a session, newest first. Replies `Pictures`.
    Pictures {
        req: ReqId,
        session: SessionId,
    },
    /// Where the daemon's copy of a picture or page is, on its machine. Replies
    /// `Text`, the path.
    PictureFile {
        req: ReqId,
        session: SessionId,
        id: u32,
    },
    /// The picture itself, for a client on another machine, which `PictureFile`'s
    /// path is no use to (backlog #771). Replies `Bytes`.
    ReadPicture {
        req: ReqId,
        session: SessionId,
        id: u32,
    },
    /// The web app's read (protocol 33): a doc by the `key` a list
    /// gave it, never by path, and never writing to the file (a doc with no id
    /// stays without one). Replies `Doc`.
    OpenDoc {
        req: ReqId,
        key: String,
    },
    /// The user opened the Docs list the `Docs` reply stamped `at`: what agents
    /// wrote until then is read. Replies `Done`.
    DocsSeen {
        req: ReqId,
        at: u64,
    },
    /// The comments on the doc with this `key` (protocol 34).
    /// Replies `DocComments`.
    DocComments {
        req: ReqId,
        key: String,
    },
    /// The user comments on a doc, on the block `quote` reads, or the whole doc
    /// with none; the session that wrote it hears it at its next prompt. Only a
    /// human comments. Replies `DocComments`.
    CommentDoc {
        req: ReqId,
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quote: Option<String>,
        text: String,
    },
    /// The user closes comment `comment` on a doc. Replies `DocComments`.
    ResolveComment {
        req: ReqId,
        key: String,
        comment: u32,
    },
    /// The user's save from the web app's editor (protocol 35): the
    /// doc with this key gets `body`, if `base` is still the hash of what's on
    /// disk; the version replaced is kept. One of the user's own docs gets a
    /// `valk-id` here. Replies `DocSaved`, refused (`conflict`) with what's on
    /// disk now if anyone saved in between.
    SaveDoc {
        req: ReqId,
        key: String,
        base: String,
        body: String,
    },
    /// A doc's past versions, newest first; with `version`, that
    /// one's text too. Replies `DocHistory`.
    DocHistory {
        req: ReqId,
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
    },
    /// The user puts a past version back, under the same rule as a save; the
    /// version it replaces is kept, so a restore can be undone. Replies `DocSaved`.
    RestoreDoc {
        req: ReqId,
        key: String,
        base: String,
        version: String,
    },
    /// The user deletes a doc, if `base` is still what's on disk. A copy is kept
    /// so it can be put back (`UndeleteDoc`). Replies `DocDeleted`, or
    /// `DocSaved` with `conflict` if it changed.
    DeleteDoc {
        req: ReqId,
        key: String,
        base: String,
    },
    /// Puts a doc the user deleted back where it was. Replies `Doc`.
    UndeleteDoc {
        req: ReqId,
        token: String,
    },
    /// Docs the user deleted that can still be put back, newest first
    /// (protocol 36). Replies `DeletedDocs`.
    DeletedDocs {
        req: ReqId,
    },
    /// Where docs go; with `root`, sets it first (the user only; `""` goes back
    /// to the default). Replies `Text` with the folder.
    DocsRoot {
        req: ReqId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        root: Option<PathBuf>,
    },
    /// What every agent did since `since_ms`, or since you were last gone
    /// (backlog #105, protocol 37). Read-only. Replies `Digest`.
    Digest {
        req: ReqId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since_ms: Option<u64>,
        #[serde(default)]
        by: DigestGroup,
    },
    /// Sessions whose history holds every word of `query` (backlog #106,
    /// protocol 40): your prompts, the agent's closing replies, files it wrote,
    /// what it was about. Read-only. Replies `Search`.
    Search {
        req: ReqId,
        query: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since_ms: Option<u64>,
        /// Only sessions in this repository (its folder name).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    /// Removes the retro's lesson from a past-session moment and leaves a
    /// tombstone, so the retro doesn't write it again. `moment` is
    /// the ref a search hit prints ([`Label::moment_ref`]), or any prefix of the
    /// conversation and call id that names one label. Anyone may. Replies
    /// `LabelForgotten`.
    ForgetLabel {
        req: ReqId,
        cwd: PathBuf,
        moment: String,
    },
    /// The retro's lessons in the project holding `cwd`, or in every project,
    /// newest first, each one's staleness worked out (#425). Replies `Lessons`.
    Lessons {
        req: ReqId,
        cwd: Option<PathBuf>,
    },
    /// The wiki of the repository holding `cwd`, each page's staleness worked
    /// out, without bodies (backlog #210, protocol 47). Replies `Wiki`.
    Wiki {
        req: ReqId,
        cwd: PathBuf,
    },
    /// One wiki page in full. Replies `WikiPage`.
    WikiPage {
        req: ReqId,
        cwd: PathBuf,
        page: String,
    },
    /// Starts `agent` in the root of the repository holding `cwd`, briefed to
    /// write its wiki; with `stale`, to rewrite only the stale pages (refused
    /// when none is). Replies `Session`.
    WikiExplore {
        req: ReqId,
        cwd: PathBuf,
        #[serde(default)]
        stale: bool,
        agent: String,
        size: Size,
        /// As `SpawnSpec::env`.
        #[serde(default)]
        env: Vec<(String, Option<String>)>,
    },
    /// Starts `agent` as the tutor, which teaches Valkyrie one lesson at a time
    /// (backlog #226, protocol 48), in your home directory. One still running is
    /// answered with itself. Replies `Session`.
    Tutor {
        req: ReqId,
        agent: String,
        size: Size,
        /// As `SpawnSpec::env`.
        #[serde(default)]
        env: Vec<(String, Option<String>)>,
    },
    /// The sessions decision `id` of `project` reached in the last 90 days, the
    /// latest first (backlog #256, protocol 50). Read-only. Replies `ServedTo`.
    ServedTo {
        req: ReqId,
        project: PathBuf,
        id: u32,
    },
    /// Every active policy and habit that kept going lately, with how often it
    /// was overridden and what the user said instead (backlog #309, protocol 59).
    /// Read-only. Replies `Overrides`.
    Overrides {
        req: ReqId,
    },
    /// The review queue (backlog #550): a card per active decision of the
    /// project holding `cwd`, or of every project, with its evidence, what
    /// needs a look first. Read-only. Replies `DecisionCards`.
    DecisionCards {
        req: ReqId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<PathBuf>,
    },
    /// The repositories pickers offer (backlog #240, protocol 49). Replies `Repos`.
    Repos {
        req: ReqId,
    },
    /// Changes which repositories pickers offer. Replies `Repos`, as it is now.
    RepoEdit {
        req: ReqId,
        edit: RepoEdit,
    },
    /// Agent sessions of the last weeks that have ended, newest first, to
    /// resume one (backlog #150, protocol 42). Read-only. Replies `History`.
    History {
        req: ReqId,
    },
    /// Starts a past agent session again on its own conversation, in its own
    /// directory, re-adding its worktree if that was removed (backlog #150). `key`
    /// is a `PastSession`'s. One still running is answered with itself. Replies
    /// `Session`.
    Resume {
        req: ReqId,
        key: String,
        size: Size,
        /// As `SpawnSpec::env`.
        #[serde(default)]
        env: Vec<(String, Option<String>)>,
        /// A reply to an ended chat (backlog #498): the agent comes back on it
        /// as its first message. Empty: none.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
    },
    /// An ended chat to read (backlog #498): where its agent kept the
    /// conversation, so the Chat view shows it without starting the agent.
    /// Opening it clears its unread mark. Replies `PastChat`.
    PastChat {
        req: ReqId,
        key: String,
    },
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMsg {
    Ok {
        req: ReqId,
        reply: Reply,
    },
    Err {
        req: ReqId,
        message: String,
    },
    Screen {
        session: SessionId,
        update: ScreenUpdate,
    },
    Exited {
        session: SessionId,
        code: Option<i32>,
    },
    /// A toast someone raised on purpose with `Notify` (protocol 29).
    Notice {
        text: String,
        sound: Option<NoticeSound>,
        /// The daemon's own word that a disk started running low, which `Disk`
        /// says too (backlog #542): a client that pushes from `Disk` skips it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        disk: bool,
    },
    /// The whole ranked queue, pushed whenever it changes.
    Queue {
        items: Vec<QueueItem>,
        /// What the running sessions' work leaves on the user, deduplicated, most
        /// urgent first (backlog #359): the Inbox's moves.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        moves: Vec<Move>,
        /// Chats' replies nobody has opened (backlog #530), for a push while the
        /// user is away. They wait on nobody: not in Needs you, nor on the badge.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        replies: Vec<ChatReply>,
    },
    /// Every project's decisions waiting on review, oldest first; pushed to queue
    /// watchers after the first `Queue` and whenever they change.
    Proposals {
        items: Vec<Decision>,
    },
    /// Every backlog item; pushed to queue watchers after the first `Queue` and
    /// whenever one changes (DESIGN §8.12).
    Items {
        items: Vec<Item>,
        /// Ready items the supervisor offers to start, one per repository at most
        /// (protocol 27).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        launches: Vec<LaunchOffer>,
    },
    /// The latest quota reading, if any; pushed to queue watchers after the first
    /// `Queue` and whenever it changes (protocol 30).
    Quota {
        quota: Option<Quota>,
        /// Other agents' plans, each its latest reading (backlog #468); older
        /// clients ignore it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        plans: Vec<PlanQuota>,
    },
    /// The disks running low on space, none when all have room; pushed to queue
    /// watchers after the first `Queue` and whenever it changes (protocol 53).
    Disk {
        low: Vec<LowDisk>,
    },
    /// What's wrong with the install that the user hasn't hidden (backlog #373),
    /// none when all is well; pushed to queue watchers after the first `Queue`
    /// and whenever it changes. Older clients ignore it.
    Doctor {
        findings: Vec<Finding>,
    },
    /// The agents held back while the machine is low on memory (backlog #593),
    /// `None` when none are; pushed to queue watchers after the first `Queue` and
    /// whenever it changes. Older clients ignore it.
    Memory {
        low: Option<LowMemory>,
    },
    /// Every kept report of an unattended run, newest first (backlog #450);
    /// pushed to queue watchers after the first `Queue` and whenever one is
    /// filed or read. Older clients ignore it.
    Reports {
        items: Vec<RunReport>,
    },
    /// The scheduled jobs (backlog #477), as `JobAction::List` replies them;
    /// pushed to queue watchers after the first `Queue` and whenever one is
    /// added, changed, paused, removed, or a run starts or ends. Older clients
    /// ignore it.
    Jobs {
        jobs: Vec<JobView>,
        /// Jobs agents drafted, waiting on the user (backlog #522), oldest first.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        proposals: Vec<JobProposal>,
    },
    /// The attached session's program copied `text` (OSC 52); the client puts it on
    /// its own clipboard.
    Clipboard {
        session: SessionId,
        text: String,
    },
    /// A Kitty graphics command from the attached session's program (DESIGN §8.4),
    /// to write to the client's terminal with the cursor at (`x`, `y`) of the session
    /// screen. Sent live, and replayed after the snapshot on attach.
    Graphics {
        session: SessionId,
        x: u16,
        y: u16,
        data: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Reply {
    Done,
    Prompted {
        sent: PromptSent,
    },
    /// What `ClientMsg::Memory` asked for.
    Memory {
        #[serde(default)]
        low: Option<LowMemory>,
    },
    Hello {
        protocol: u32,
        /// How many upgrade handoffs this daemon's sessions have been through.
        #[serde(default)]
        generation: u32,
        /// Identifies this daemon across handoffs: a restarted daemon (whose session
        /// ids start over) has a different one.
        #[serde(default)]
        boot: u64,
        /// Started with `valk daemon --dev`: a throwaway daemon for development,
        /// whose web server lets any browser in with the fixed `dev-token`.
        #[serde(default)]
        dev: bool,
        /// The binary the daemon runs as: a client following an upgrade restarts as
        /// this one, so it ends up on the daemon's build whichever valk it started
        /// from. `None` from a daemon before it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exe: Option<PathBuf>,
        /// The daemon's binary as `binary_id` gives it: a client with the same one
        /// is its build. With `PROTOCOL` moving only on breaking changes, a match
        /// there no longer means the same build. `None` from a daemon before it, or
        /// where that's unknown (Windows).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        binary: Option<(u64, u64)>,
        /// The daemon's release, `CARGO_PKG_VERSION`: what a
        /// connections screen shows for a host. `None` from a daemon before it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
    },
    Clients {
        clients: Vec<ConnectedClient>,
    },
    /// Your last keystroke into a session or a TUI's own screens, in ms since the
    /// epoch; 0 when none is recorded (protocol 61).
    Presence {
        last_ms: u64,
    },
    Session {
        info: Box<SessionInfo>,
    },
    Sessions {
        sessions: Vec<SessionInfo>,
        /// The tabs with more than one pane; every other session is a tab of its own.
        #[serde(default)]
        layouts: Vec<Pane>,
    },
    /// `hosts` in `settings.toml`, as `ClientMsg::Hosts` reads it.
    Hosts {
        hosts: Vec<String>,
        /// The machine new chats start on (backlog #530), one of `hosts` by
        /// name; none is this one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chat_host: Option<String>,
    },
    Text {
        text: String,
    },
    /// A file's bytes, in base64.
    Bytes {
        data: String,
    },
    /// What `ClientMsg::Doctor` found, hidden findings too, and what its `fix`
    /// did, a line each.
    Doctor {
        findings: Vec<Finding>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        fixed: Vec<String>,
    },
    /// `ReviewPr`'s answer (backlog #365).
    PrReview {
        review: Box<supervisor::PrReview>,
    },
    /// How many connections a `Notify` reached (protocol 29); none means nobody is
    /// watching, so the sender should deliver it itself.
    Notified {
        watchers: u32,
    },
    Decision {
        decision: Box<Decision>,
    },
    Decisions {
        decisions: Vec<Decision>,
    },
    Doc {
        doc: Box<Doc>,
    },
    /// A save or restore from the web app: the doc as written, or, with
    /// `conflict`, as it is on disk now, unchanged by this request.
    DocSaved {
        doc: Box<Doc>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        conflict: bool,
    },
    DocHistory {
        versions: Vec<DocVersion>,
        /// The asked-for version's whole text.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// A doc was deleted; `token` puts it back with `UndeleteDoc`.
    DocDeleted {
        token: String,
    },
    DeletedDocs {
        docs: Vec<DeletedDoc>,
    },
    DocComments {
        comments: Vec<DocComment>,
        /// On a new comment: the running session it will be told to at its next
        /// prompt; none when the session that wrote the doc is gone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<String>,
    },
    Docs {
        docs: Vec<Doc>,
        /// The docs folder.
        root: PathBuf,
        /// How many an agent wrote or edited since the list was last opened.
        #[serde(default)]
        unread: u32,
        /// When it was listed, in seconds, for `DocsSeen`.
        #[serde(default)]
        at: u64,
    },
    SessionFiles {
        files: Vec<SessionFile>,
        #[serde(default)]
        passing: Vec<FileMention>,
    },
    Pictures {
        pictures: Vec<Picture>,
    },
    SessionFileText {
        file: SessionFile,
        text: String,
    },
    Item {
        item: Box<Item>,
        /// What else happened, for the person who asked (a worktree taken away, or
        /// why it was kept).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// What `MyTurn` asked for: whether the agent wrapped up since the turn's
    /// prompt, whether the turn did work worth a wrap-up (changed files,
    /// committed, pushed, worked a pull request), and whether it waits on a
    /// permission.
    Turn {
        wrapped: bool,
        worked: bool,
        asking: bool,
    },
    Items {
        items: Vec<Item>,
        /// Ready items the supervisor offers to start (protocol 27).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        launches: Vec<LaunchOffer>,
    },
    /// What `SupervisorLog` asked for, and whether the supervisor is on.
    SupervisorLog {
        entries: Vec<SupervisorEntry>,
        on: bool,
    },
    /// What `WebServerConfig` asked for.
    WebServerState {
        state: WebServerState,
    },
    /// What `FollowMain` asked for.
    FollowMain {
        state: FollowMainState,
    },
    /// What `SupervisorWatch` asked for: open PRs, red and conflicting first.
    SupervisorWatch {
        prs: Vec<WatchedPr>,
        /// When the poll last finished, seconds since the epoch; `None` before
        /// its first pass.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        polled_at: Option<u64>,
        /// When it reads them next, seconds since the epoch.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_at: Option<u64>,
        on: bool,
    },
    /// What a step did, in a line: "typed merge-base into session 4".
    StepTaken {
        said: String,
    },
    /// `None`: no checkout of its own to look at (not launched, shipped, or
    /// started in the repository itself).
    ItemFacts {
        facts: Option<ItemFacts>,
    },
    /// An item's steps and the user's answers to them, oldest first.
    ItemSteps {
        steps: Vec<WorkStep>,
        #[serde(default)]
        answers: Vec<StepApproval>,
        /// Those done on a commit the item's branch isn't at any more.
        #[serde(default)]
        moved: Vec<u32>,
    },
    /// An ask and what it's about.
    Ask {
        shown: Box<AskShown>,
    },
    /// What came of an answer to an ask.
    AskAnswered {
        /// How its agent hears of it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        /// It had changed since it was read, so nothing was answered: as it is now.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        changed: Option<Box<AskShown>>,
    },
    /// Whether an agent has the user's answer.
    Told {
        heard: bool,
        /// Where it hasn't: why, and when it will.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// What `ShipMerged` shipped (or, as a dry run, would ship), and each open item
    /// with a branch it kept, with why.
    Shipped {
        shipped: Vec<ShippedItem>,
        kept: Vec<KeptItem>,
    },
    Worktrees {
        /// What merged was judged against, e.g. `origin/main` and `main at <repo>`;
        /// empty when nothing is.
        against: Vec<String>,
        worktrees: Vec<Worktree>,
    },
    Digest {
        digest: Box<Digest>,
    },
    History {
        sessions: Vec<PastSession>,
    },
    Search {
        results: Box<SearchResults>,
    },
    LabelForgotten {
        tombstone: LabelTombstone,
    },
    Lessons {
        lessons: Vec<Lesson>,
    },
    Wiki {
        listing: WikiListing,
    },
    Repos {
        list: RepoList,
    },
    ServedTo {
        sessions: Vec<ServedTo>,
    },
    Overrides {
        policies: Vec<PolicyOverrides>,
    },
    DecisionCards {
        cards: Vec<DecisionCard>,
    },
    WikiPage {
        page: Box<WikiPage>,
    },
    /// The scheduled jobs (backlog #451).
    Jobs {
        jobs: Vec<JobView>,
        /// Jobs agents drafted, waiting on the user (backlog #522), oldest first.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        proposals: Vec<JobProposal>,
    },
    /// A job drafted for the user to approve (backlog #522).
    JobProposed {
        proposal: Box<JobProposal>,
    },
    /// Where chats run and on what (backlog #452).
    ChatSettings {
        settings: ChatSettings,
    },
    /// An ended chat's transcript (backlog #498); `None`: its agent never
    /// said where it keeps it.
    PastChat {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transcript: Option<PathBuf>,
        /// Where it ran, to show paths in it as the live view does.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<PathBuf>,
    },
    /// What a move would take along (backlog #497): `summary`, the chat's
    /// own agent's, or its last reply with `fallback` saying why.
    MoveDraft {
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<String>,
    },
    /// Runs of scheduled jobs, newest first (backlog #451).
    JobRuns {
        runs: Vec<JobRunRecord>,
    },
    Scrollback {
        /// The first row's line, counting from the oldest line in history.
        from_top: u32,
        /// Lines of history above the screen; `from_top == history` is the live screen.
        history: u32,
        /// One screenful, `y` from 0.
        rows: Vec<Row>,
    },
}

/// The daemon's web server (backlog #321): its settings, and what it's doing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct WebServerState {
    /// `web_server`: the daemon keeps one running.
    pub on: bool,
    /// `web_listen`, or the default `127.0.0.1:8790`.
    pub listen: String,
    /// `web_url`, when one is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// What phones open without `web_url`: the tailnet name when Tailscale runs
    /// here, else the listen address.
    pub default_url: String,
    pub run: WebRun,
    /// The host listener. Off from a daemon before it.
    #[serde(default)]
    pub host: HostListenState,
    /// Devices whose push service keeps refusing their pushes (backlog #622).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub push_refused: Vec<PushRefusals>,
}

/// The host listener for the user's other machines: `host_listen`
/// and `host_port`, and where it listens or why it doesn't.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct HostListenState {
    /// `host_listen` in `settings.toml`, off by default.
    pub on: bool,
    /// `host_port`, 7879 unless set.
    pub port: u16,
    /// The tailnet addresses it binds, as `ip:port`; empty when it doesn't.
    #[serde(default)]
    pub addrs: Vec<String>,
    /// Why it isn't listening while on: Tailscale missing or logged out, the
    /// web server off, a development daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// `host_port`'s default.
pub const HOST_PORT: u16 = 7879;

/// Whether the daemon updates itself (backlog #377, #473), and how it's going.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct FollowMainState {
    /// `follow_main` in `settings.toml`.
    pub on: bool,
    /// How this install updates: `stable` (downloads the latest release), `edge`
    /// (downloads the edge release) or `source` (pulls and builds its checkout).
    /// None where it can't (Windows, or not the daemon serving this machine).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<String>,
    /// One line on what it last did or waits for: "on main abc1234", "building
    /// abc1234", "checkout is on feat/x, not main".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// What the daemon's web server is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum WebRun {
    /// `web_server` is off.
    Off,
    /// About to start, or restarting on a new address.
    #[default]
    Starting,
    /// Serving on `listen`.
    Running,
    /// An old `valk setup web` service runs the web app, and the daemon couldn't
    /// remove it.
    Service,
    /// Something else holds the address: another program on the port.
    Taken,
    /// This daemon doesn't keep one (`--dev`, or a socket of its own).
    Unmanaged,
}

/// Where a `Scrollback` page starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ScrollAnchor {
    /// This many lines above the live screen.
    Up(u32),
    /// At this line from the oldest one in history; stays put while output arrives.
    FromTop(u32),
}

/// Default daemon socket: `<state dir>/run/<hostname>.sock`. Not `$XDG_RUNTIME_DIR`:
/// logind deletes that when the user's last login ends, and SSH logins may not set
/// it, so a later `ssh host; valk` would start a second, empty daemon while the
/// first one keeps the sessions (herdr keeps its socket under `~/.config` too). The
/// hostname keeps machines sharing an NFS home from evicting each other's daemon.
pub fn default_socket_path() -> PathBuf {
    state_dir().join("run").join(format!("{}.sock", hostname()))
}

/// The daemon this process talks to: `chosen` (`--socket` or `VALK_SOCKET`), else
/// the default. An elevated (Run as administrator) process on Windows gets a daemon
/// of its own next to the default one: sessions run with the daemon's token, so an
/// admin terminal sharing the user's daemon would start unelevated sessions, and a
/// user's terminal sharing an admin daemon would start elevated ones.
pub fn daemon_socket(chosen: Option<PathBuf>) -> PathBuf {
    // The daemon already serving this machine, though the hostname changed since
    // it started: following it beats starting a second, empty one beside it.
    #[cfg(unix)]
    if chosen.is_none()
        && let Some(live) = claimed_socket(&state_dir())
    {
        return live;
    }
    let user_default = default_socket_path();
    let elevated = elevated();
    #[cfg(windows)]
    if elevated && chosen.is_none() && always_elevated(&user_default) {
        return user_default;
    }
    pick_socket(chosen, elevated, user_default)
}

/// `<state dir>/run/<machine>.daemon`: the file a daemon holds locked for as long as
/// it serves `state_dir` on this machine, with its socket path inside. One per
/// machine, so machines sharing an NFS home each run their own daemon; named by
/// the machine id rather than the hostname, which can change while a daemon runs
/// (a boot that renames the machine started a second daemon on the same backlog).
#[cfg(unix)]
pub fn claim_path(state_dir: &Path) -> PathBuf {
    state_dir
        .join("run")
        .join(format!("{}.daemon", machine_key()))
}

/// The socket of the daemon holding this machine's claim on `state_dir`, while one
/// holds it (`claim_path`).
#[cfg(unix)]
pub fn claimed_socket(state_dir: &Path) -> Option<PathBuf> {
    use std::io::Read;
    let mut file = std::fs::File::open(claim_path(state_dir)).ok()?;
    match file.try_lock_shared() {
        // Nobody holds it: a daemon that's gone. Closing the file lets go of ours.
        Ok(()) => None,
        Err(std::fs::TryLockError::WouldBlock) => {
            let mut socket = String::new();
            file.read_to_string(&mut socket).ok()?;
            let socket = socket.trim_end();
            (!socket.is_empty()).then(|| PathBuf::from(socket))
        }
        Err(std::fs::TryLockError::Error(_)) => None,
    }
}

/// What names this machine for `claim_path`: the systemd/D-Bus machine id, which
/// stays put across renames, else the hostname.
#[cfg(unix)]
fn machine_key() -> String {
    for file in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
        if let Ok(id) = std::fs::read_to_string(file) {
            let id = id.trim();
            if !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric()) {
                return id.to_string();
            }
        }
    }
    hostname()
}

fn pick_socket(chosen: Option<PathBuf>, elevated: bool, user_default: PathBuf) -> PathBuf {
    let admin = admin_socket(&user_default);
    match chosen {
        // The user's daemon handed down in VALK_SOCKET (Windows `sudo` keeps the
        // environment): not this process's.
        Some(socket) if elevated && socket == user_default => admin,
        // The admin daemon handed to an unelevated process (a scheduled task set up
        // from an admin terminal): it would start an unelevated daemon there, which
        // admin terminals would then use.
        Some(socket) if !elevated && socket == admin => user_default,
        Some(socket) => socket,
        None if elevated => admin,
        None => user_default,
    }
}

/// A user whose every terminal is elevated (UAC off, or the built-in
/// Administrator) already runs an elevated daemon on the default socket, with
/// their tabs to restore: keep it rather than start an empty admin one beside it.
/// The connection check refuses a daemon that isn't elevated, so the user's
/// ordinary daemon never qualifies.
#[cfg(windows)]
fn always_elevated(user_default: &Path) -> bool {
    let short = std::time::Duration::from_millis(200);
    !ipc::serves(&admin_socket(user_default), short) && ipc::serves(user_default, short)
}

/// `<host>.sock` → `<host>-admin.sock`, beside it.
fn admin_socket(user_default: &Path) -> PathBuf {
    let stem = user_default
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    user_default.with_file_name(format!("{stem}-admin.sock"))
}

/// Whether this process runs with an elevated (administrator) token. Never on unix,
/// where `sudo` changes the user and so the state directory along with it.
pub fn elevated() -> bool {
    #[cfg(windows)]
    return ipc::token_elevated();
    #[cfg(unix)]
    false
}

/// Where older daemons listened, to point upgraders at a stray one: the pre-rename
/// `<state dir>/../overseer`, and the `$XDG_RUNTIME_DIR` and `/tmp` sockets used
/// before 2026-10-07. None on Windows, which came later.
pub fn legacy_socket_paths() -> Vec<PathBuf> {
    #[cfg(windows)]
    return Vec::new();
    #[cfg(unix)]
    {
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let mut paths = vec![
            state_dir()
                .with_file_name("overseer")
                .join("run")
                .join(format!("{}.sock", hostname())),
        ];
        paths.extend(
            std::env::var_os("XDG_RUNTIME_DIR")
                .map(|dir| PathBuf::from(dir).join("overseer/overseer.sock")),
        );
        paths.push(PathBuf::from(format!("/tmp/overseer-{uid}/overseer.sock")));
        paths
    }
}

/// Longest path a unix socket address holds (`sun_path` with its NUL: 108 bytes on
/// Linux, 104 on macOS and the BSDs). Windows names its pipe after a hash of the
/// path, so any length does.
#[cfg(target_os = "linux")]
pub const MAX_SOCKET_PATH: usize = 107;
#[cfg(all(unix, not(target_os = "linux")))]
pub const MAX_SOCKET_PATH: usize = 103;

/// This machine's name, safe as a file name.
pub fn hostname() -> String {
    #[cfg(unix)]
    let raw = {
        let mut buf = [0u8; 256];
        // SAFETY: the buffer is valid for its length; gethostname NUL-terminates or
        // truncates within it.
        let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0;
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        String::from_utf8_lossy(&buf[..if ok { end } else { 0 }]).into_owned()
    };
    #[cfg(windows)]
    let raw = std::env::var("COMPUTERNAME").unwrap_or_default();
    let name: String = raw
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' | '_' => c,
            _ => '_',
        })
        .take(64)
        .collect();
    match name.as_str() {
        "" | "." | ".." => "localhost".into(),
        _ => name,
    }
}

/// Keeps a child process off the screen on Windows. The daemon has no console, so a
/// console program it runs (`git`, `taskkill`) would get a window of its own that
/// flashes up for as long as it runs. Does nothing elsewhere.
pub trait NoWindow {
    fn no_window(&mut self) -> &mut Self;
}

impl NoWindow for std::process::Command {
    fn no_window(&mut self) -> &mut Self {
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(
            self,
            windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
        );
        self
    }
}

impl NoWindow for tokio::process::Command {
    fn no_window(&mut self) -> &mut Self {
        #[cfg(windows)]
        self.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        self
    }
}

/// Creates the socket's directory if needed and refuses to use it unless it is a real
/// directory (not a symlink) owned by us with no group/other access. Whoever controls
/// that directory controls which daemon our keystrokes go to.
#[cfg(unix)]
pub fn ensure_private_dir(dir: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    if let Some(parent) = dir.parent() {
        private_dir_all(parent)?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    let meta = std::fs::symlink_metadata(dir)?;
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        anyhow::bail!(
            "refusing to use {}: must be a directory owned by uid {uid} with mode 0700",
            dir.display()
        );
    }
    Ok(())
}

/// On Windows the directory sits in the user's own profile, which only they can
/// open, and the daemon's pipe checks who serves it (`ipc`): this only refuses a
/// symlink or junction.
#[cfg(windows)]
pub fn ensure_private_dir(dir: &Path) -> anyhow::Result<()> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    std::fs::create_dir_all(dir)?;
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        anyhow::bail!(
            "refusing to use {}: must be a plain directory",
            dir.display()
        );
    }
    Ok(())
}

/// Options to create a file only its owner can read (0600); on Windows the user's
/// profile already keeps others out.
pub fn private_file() -> std::fs::OpenOptions {
    #[cfg_attr(windows, allow(unused_mut))]
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

/// `create_dir_all`, making any new directory private (0700).
pub fn private_dir_all(dir: &Path) -> std::io::Result<()> {
    #[cfg_attr(windows, allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// `private_dir_all`, and on unix also takes group/other access off `dir` when it
/// already exists as a real directory we own: a state folder an older build made
/// 0755, which `ensure_private_dir` would refuse. Someone else's directory, or a
/// symlink, is left as it is.
pub fn tighten_private_dir(dir: &Path) -> std::io::Result<()> {
    private_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let meta = std::fs::symlink_metadata(dir)?;
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        if meta.is_dir() && meta.uid() == uid && meta.mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

/// `$XDG_STATE_HOME/valkyrie`, falling back to `~/.local/state/valkyrie`; on
/// Windows `%LOCALAPPDATA%\Valkyrie`.
pub fn state_dir() -> PathBuf {
    if let Some(dir) = absolute_var("XDG_STATE_HOME") {
        return dir.join("valkyrie");
    }
    #[cfg(windows)]
    if let Some(dir) = absolute_var("LOCALAPPDATA") {
        return dir.join("Valkyrie");
    }
    home_dir().join(".local/state/valkyrie")
}

/// Whether the on-by-default setting `key` of `settings.toml` is on: only `false`
/// or `off` turns it off, and `$env`, when set, wins over the file. Read each
/// time, so a change in the file counts at once.
pub fn setting_on(env: &str, key: &str) -> bool {
    let off = |v: &str| matches!(v.trim().trim_matches('"'), "false" | "off");
    if let Ok(v) = std::env::var(env) {
        return !off(&v);
    }
    !setting(key).is_some_and(|v| off(&v))
}

/// The value of `key` in `settings.toml`, its quotes taken off: the last line
/// that sets it wins, as when the TUI reads the file.
pub fn setting(key: &str) -> Option<String> {
    let text = std::fs::read_to_string(config_dir().join("settings.toml")).ok()?;
    setting_in(&text, key)
}

fn setting_in(text: &str, key: &str) -> Option<String> {
    text.lines()
        .filter_map(|l| l.split('#').next()?.split_once('='))
        .rfind(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim().trim_matches('"').trim_matches('\'').to_owned())
}

/// Sets `key` to `value` in `settings.toml`, leaving every other line as it is:
/// the line that set it is rewritten in place, else one is added. Whole or not
/// at all, as the TUI saves it.
pub fn set_setting(key: &str, value: &str) -> std::io::Result<()> {
    set_settings(&[(key, value)])
}

/// `set_setting` for several keys in one write, so a reader never sees half.
pub fn set_settings(pairs: &[(&str, &str)]) -> std::io::Result<()> {
    let Some((first, _)) = pairs.first() else {
        return Ok(());
    };
    let dir = config_dir();
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("settings.toml");
    let mut text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    for (key, value) in pairs {
        text = set_in(&text, key, value);
    }
    let new = dir.join(format!(".settings.toml.{first}.new"));
    std::fs::write(&new, text)?;
    std::fs::rename(&new, &path)
}

/// The `settings.toml` key that lists the user's other machines.
pub const HOSTS_KEY: &str = "hosts";

/// The `settings.toml` key naming the machine new chats start on (backlog #530).
pub const CHAT_HOST_KEY: &str = "chat_host";

/// The machine name in a `hosts` entry, its port left off.
pub fn host_name(entry: &str) -> &str {
    entry.rsplit_once(':').map_or(entry, |(name, _)| name)
}

/// The chat host `chat_host` names, while `hosts` still lists it.
pub fn chat_host_in(hosts: &[String], chat_host: Option<&str>) -> Option<String> {
    let name = chat_host?.trim();
    hosts
        .iter()
        .map(|h| host_name(h))
        .find(|h| h.eq_ignore_ascii_case(name))
        .map(str::to_owned)
}

/// The entries of `hosts` as `settings.toml` holds it, a TOML array
/// (`["box", "laptop:7900"]`) or one comma-separated string, each trimmed of
/// quotes and lowercased. Empty entries are dropped; nothing else is checked.
pub fn split_hosts(value: &str) -> Vec<String> {
    let value = value.trim().trim_start_matches('[').trim_end_matches(']');
    value
        .split(',')
        .map(|e| {
            e.trim()
                .trim_matches('"')
                .trim_matches('\'')
                .trim()
                .to_ascii_lowercase()
        })
        .filter(|e| !e.is_empty())
        .collect()
}

/// Whether `entry` is a host as `hosts` takes one: a tailnet machine name (a
/// DNS label), with an optional `:port`.
pub fn valid_host_entry(entry: &str) -> bool {
    let (name, port) = match entry.rsplit_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (entry, None),
    };
    let name_ok = !name.is_empty()
        && name.len() <= 63
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    name_ok && port.is_none_or(|p| p.parse::<u16>().is_ok_and(|p| p != 0))
}

/// What a connections screen learns of one of `hosts` without a token of its
/// own: the TUI's, which opens a host over `valk --remote`. Not on
/// the wire: `valk` fills it in from the tailnet for the TUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostProbe {
    /// The entry as `hosts` holds it: a name, maybe with `:port`.
    pub entry: String,
    pub answer: HostAnswer,
    /// Whether the home web server relays this host's pushes (a watch link,
    /// ADR-0026 §5).
    pub pushes: bool,
}

/// What the far host's listener said to `GET /api/hello`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostAnswer {
    /// Its release and the protocol it speaks.
    Hello { version: String, protocol: u32 },
    /// It answered, but from a release before `/api/hello`.
    Older,
    /// Not reached, and why, in a line.
    Unreachable(String),
}

/// News of one of `hosts`, followed read-only over the watch link home holds
/// for it. Not on the wire: `valk` follows the hosts for the
/// TUI, which never sees the link's token.
#[derive(Debug, Clone, PartialEq)]
pub struct HostNews {
    /// The entry as `hosts` holds it: a name, maybe with `:port`.
    pub entry: String,
    pub said: HostSaid,
}

/// What following a host came to.
#[derive(Debug, Clone, PartialEq)]
pub enum HostSaid {
    /// The link is up; its pushes follow, each kind's current state first.
    Linked,
    /// What its daemon pushes to a queue watcher: `Queue`, `Proposals`,
    /// `Items`, `Reports`, `Jobs` and the rest.
    Push(Box<ServerMsg>),
    /// Home holds no watch link for it: its pushes were never turned on.
    NotLinked,
    /// It no longer takes the link: revoked there.
    Refused,
    /// It speaks this other protocol, so it isn't followed.
    Outdated(u32),
    /// Not reached, or gone, and why, in a line. It's tried again.
    Away(String),
}

/// `hosts` written back as the TOML array `settings.toml` keeps.
pub fn format_hosts(hosts: &[String]) -> String {
    let quoted: Vec<String> = hosts.iter().map(|h| format!("\"{h}\"")).collect();
    format!("[{}]", quoted.join(", "))
}

/// Where the daemon's web server listens unless `web_listen` names another
/// address.
pub const WEB_LISTEN: std::net::SocketAddr =
    std::net::SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 8790);

/// `web_listen` as an address, when it is one with a port.
pub fn parse_web_listen(value: &str) -> Option<std::net::SocketAddr> {
    value
        .trim()
        .parse::<std::net::SocketAddr>()
        .ok()
        .filter(|a| a.port() != 0)
}

fn set_in(text: &str, key: &str, value: &str) -> String {
    let sets = |l: &str| {
        l.split('#')
            .next()
            .and_then(|l| l.split_once('='))
            .is_some_and(|(k, _)| k.trim() == key)
    };
    let mut out = String::new();
    let mut done = false;
    for line in text.lines() {
        if sets(line) {
            if !done {
                out.push_str(&format!("{key} = {value}\n"));
                done = true;
            }
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !done {
        out.push_str(&format!("{key} = {value}\n"));
    }
    out
}

/// `$XDG_CONFIG_HOME/valkyrie`, falling back to `~/.config/valkyrie`; on Windows
/// `%APPDATA%\Valkyrie`.
pub fn config_dir() -> PathBuf {
    if let Some(dir) = absolute_var("XDG_CONFIG_HOME") {
        return dir.join("valkyrie");
    }
    #[cfg(windows)]
    if let Some(dir) = absolute_var("APPDATA") {
        return dir.join("Valkyrie");
    }
    home_dir().join(".config/valkyrie")
}

/// The user's home: `$HOME`, else (on Windows) `%USERPROFILE%`, else the password
/// database's.
pub fn home_dir() -> PathBuf {
    let found = absolute_var("HOME");
    #[cfg(windows)]
    let found = found.or_else(|| absolute_var("USERPROFILE"));
    #[cfg(unix)]
    let found = found.or_else(passwd_home);
    found.unwrap_or_else(|| PathBuf::from("/"))
}

/// Relative values are invalid per the XDG spec, and would make the socket path
/// depend on the working directory.
fn absolute_var(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// The shell a new shell session runs: `$SHELL`, else on Windows PowerShell 7 if
/// it's installed, else Windows PowerShell; elsewhere `/bin/sh`.
pub fn default_shell() -> String {
    if let Ok(shell) = std::env::var("SHELL")
        && !shell.is_empty()
    {
        return shell;
    }
    #[cfg(windows)]
    {
        let pwsh = std::env::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path).any(|dir| dir.join("pwsh.exe").is_file())
        });
        if pwsh { "pwsh.exe" } else { "powershell.exe" }.into()
    }
    #[cfg(unix)]
    "/bin/sh".into()
}

/// `std::fs::canonicalize`, without the `\\?\` prefix Windows puts on the result
/// where the plain path means the same: many programs can't start in a `\\?\` path.
pub fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    let path = std::fs::canonicalize(path)?;
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return Ok(PathBuf::from(format!(r"\\{rest}")));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\")
            && rest.as_bytes().get(1) == Some(&b':')
            && rest.len() < 260
        {
            return Ok(PathBuf::from(rest));
        }
    }
    Ok(path)
}

/// `git fetch --prune origin` in `dir`, quietly, with the credentials of whoever
/// runs it: the CLI and the TUI, never the daemon. Says why not when `origin`'s
/// branches couldn't be brought up to date, for the caller to tell the user.
/// With `detach` (the TUI, which owns the terminal) nothing may ask for a
/// password: git runs in a session of its own, where ssh has no `/dev/tty` to
/// prompt on. The CLI leaves it the terminal, so ssh can ask there.
pub fn fetch_origin(dir: &Path, detach: bool) -> Result<(), String> {
    // Windows has no `/dev/tty` for ssh to prompt on behind the TUI's back.
    #[cfg(not(unix))]
    let _ = detach;
    let git = |args: &[&str]| {
        let mut git = std::process::Command::new("git");
        git.no_window()
            .args(args)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null());
        #[cfg(unix)]
        if detach {
            use std::os::unix::process::CommandExt;
            // SAFETY: setsid is async-signal-safe.
            unsafe {
                git.pre_exec(|| {
                    if libc::setsid() == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        git.output()
    };
    match git(&["rev-parse", "--git-dir"]) {
        Ok(out) if out.status.success() => {}
        _ => return Err(format!("{} is not a git repository", dir.display())),
    }
    match git(&["remote", "get-url", "origin"]) {
        Ok(out) if out.status.success() => {}
        _ => return Err(format!("{} has no remote origin", dir.display())),
    }
    // A remote's URL can name a command to run (`ext::`); never for a fetch made
    // on the user's behalf.
    let fetch = [
        "-c",
        "protocol.ext.allow=never",
        "fetch",
        "--prune",
        "--quiet",
        "origin",
    ];
    match git(&fetch) {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr);
            let err = err.lines().next().unwrap_or("").trim().to_owned();
            Err(format!("couldn't fetch origin ({err})"))
        }
        Err(e) => Err(format!("couldn't run git ({e})")),
    }
}

/// The home directory from the password database, for when `$HOME` is unset.
#[cfg(unix)]
fn passwd_home() -> Option<PathBuf> {
    use std::ffi::CStr;
    use std::os::unix::ffi::OsStrExt;
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut out = std::ptr::null_mut();
    // SAFETY: all pointers are valid for the call; `out` is null on failure.
    let rc = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut pwd,
            buf.as_mut_ptr(),
            buf.len(),
            &mut out,
        )
    };
    if rc != 0 || out.is_null() || pwd.pw_dir.is_null() {
        return None;
    }
    // SAFETY: pw_dir points into `buf`, NUL-terminated by getpwuid_r.
    let dir = unsafe { CStr::from_ptr(pwd.pw_dir) };
    let dir = PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes()));
    dir.is_absolute().then_some(dir)
}

#[cfg(test)]
mod tests {
    /// ADR-0026 §3: `hosts` reads as an array or a comma list, and writes back
    /// as the array `parse_hosts` and `split_hosts` both take.
    #[test]
    fn hosts_split_check_and_format() {
        assert_eq!(
            super::split_hosts(r#"["Box", "laptop:7900"]"#),
            ["box", "laptop:7900"]
        );
        assert_eq!(super::split_hosts("box, laptop"), ["box", "laptop"]);
        assert!(super::split_hosts("[]").is_empty());
        assert!(super::valid_host_entry("laptop:7900"));
        assert!(!super::valid_host_entry("box:0"));
        assert!(!super::valid_host_entry("a.b"));
        assert!(!super::valid_host_entry(""));
        let hosts = vec!["box".to_string(), "laptop:7900".to_string()];
        assert_eq!(super::split_hosts(&super::format_hosts(&hosts)), hosts);
    }

    #[test]
    fn setting_one_key_leaves_the_rest_of_the_file_alone() {
        let text = "theme = \"nord\"  # mine\nweb_server = on\n# web_server = off\nweb_server = on\nmax_running = 3\n";
        let set = super::set_in(text, "web_server", "off");
        assert_eq!(
            set,
            "theme = \"nord\"  # mine\nweb_server = off\n# web_server = off\nmax_running = 3\n"
        );
        assert_eq!(
            super::setting_in(&set, "web_server").as_deref(),
            Some("off")
        );
        assert_eq!(super::setting_in(&set, "theme").as_deref(), Some("nord"));
        assert_eq!(super::set_in("", "web_server", "on"), "web_server = on\n");
        assert_eq!(super::setting_in("", "web_server"), None);
    }

    #[test]
    fn an_elevated_valk_gets_a_daemon_of_its_own() {
        let user = PathBuf::from("/state/run/host.sock");
        let admin = super::pick_socket(None, true, user.clone());
        assert_ne!(
            admin, user,
            "an admin terminal must not share the user's daemon"
        );
        assert_eq!(admin.parent(), user.parent());
        // VALK_SOCKET carried into an elevated process (Windows `sudo` keeps the
        // environment) still points at the user's daemon: go to the admin one.
        assert_eq!(
            super::pick_socket(Some(user.clone()), true, user.clone()),
            admin
        );
        // Any other socket is the caller's call.
        let other = PathBuf::from("/tmp/x.sock");
        assert_eq!(
            super::pick_socket(Some(other.clone()), true, user.clone()),
            other
        );
        // The admin socket handed to an unelevated process (a scheduled task set up
        // from an admin terminal): it would start an unelevated daemon there.
        assert_eq!(
            super::pick_socket(Some(admin.clone()), false, user.clone()),
            user
        );
        // Not elevated: as before.
        assert_eq!(super::pick_socket(None, false, user.clone()), user);
        assert_eq!(
            super::pick_socket(Some(user.clone()), false, user.clone()),
            user
        );
    }

    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[cfg(unix)]
    #[test]
    fn private_dir_is_created_0700_and_loose_or_symlinked_dirs_are_refused() {
        let base = std::env::temp_dir().join(format!("valkyrie-dir-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let fresh = base.join("fresh");
        ensure_private_dir(&fresh).unwrap();
        let mode = std::fs::metadata(&fresh).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);

        let loose = base.join("loose");
        std::fs::create_dir(&loose).unwrap();
        std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(ensure_private_dir(&loose).is_err());

        let link = base.join("link");
        std::os::unix::fs::symlink(&fresh, &link).unwrap();
        assert!(ensure_private_dir(&link).is_err());

        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_failed_fetch_names_the_folder() {
        let base = std::env::temp_dir().join(format!("valkyrie-fetch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(args)
                .current_dir(&base)
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        };
        let err = fetch_origin(&base, false).unwrap_err();
        assert_eq!(err, format!("{} is not a git repository", base.display()));
        git(&["init", "--quiet"]);
        let err = fetch_origin(&base, false).unwrap_err();
        assert_eq!(err, format!("{} has no remote origin", base.display()));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn clamped_size_is_never_zero() {
        assert_eq!(
            Size { cols: 0, rows: 0 }.clamped(),
            Size { cols: 2, rows: 1 }
        );
    }

    #[test]
    fn a_take_from_before_steal_is_no_steal() {
        let old: ClientMsg = serde_json::from_str(r#"{"t":"take_item","req":1,"id":3}"#).unwrap();
        let ClientMsg::TakeItem { steal, .. } = &old else {
            panic!("{old:?}");
        };
        assert!(!steal);
        // And one that doesn't steal reads as it did before.
        assert!(!serde_json::to_string(&old).unwrap().contains("steal"));
    }
}
