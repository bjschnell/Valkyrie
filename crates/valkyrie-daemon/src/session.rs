//! One PTY-hosted program plus its screen model and agent state (DESIGN §13–14).
//!
//! Three threads per session, none of which ever runs on a tokio worker:
//! - reader: PTY output → transcript + screen → broadcast diff (ends at PTY EOF, or
//!   between two reads when an upgrade handoff stops it; ADR-0006)
//! - writer: drains the input queue into the PTY; a program that stops reading stdin
//!   blocks only this thread. A handoff stops it between writes and the unwritten
//!   rest of the queue crosses the exec
//! - waiter: reaps the child and publishes `Exited`, independent of PTY EOF (a
//!   background job can hold the tty open long after the agent exits)
//!
//! Agent state (`Tracker`) lives under the same lock as the screen. Every input to it
//! (hooks, output marks, screen verdicts, bells, attaches, exit) and every state it
//! reaches goes to `<ns>-<id>.events.jsonl` next to the transcript, so a recorded
//! session replays to the same states (DESIGN §14.6).

use crate::lock::Locked;
use crate::pty::{Pty, StopPipe, open_retrying, pty_size};
use crate::{chat, foreground};
use anyhow::{Context, Result};
use portable_pty::{Child, CommandBuilder, native_pty_system};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{Notify, broadcast, watch};
use valkyrie_agents::{Adapter, AgentEvent, Screen, Tracker};
use valkyrie_proto::AgentStatus;
use valkyrie_proto::JobEnv;
use valkyrie_proto::{
    AgentState, ContextProfile, Moved, Origin, PromptSent, Reply, ScrollAnchor, ServerMsg,
    SessionId, SessionInfo, SessionKind, Size, SpawnSpec, Unattended, WorkSide,
};
use valkyrie_term::{Signal, VtScreen, graphics};

/// Server pushes for one session. Lagging receivers resync from a fresh snapshot.
pub type Feed = broadcast::Receiver<Arc<ServerMsg>>;

const FEED_CAPACITY: usize = 1024;
/// How long `kill` waits after SIGHUP before escalating to SIGKILL.
#[cfg(unix)]
const KILL_GRACE: Duration = Duration::from_secs(2);
/// What an agent sets for the programs it runs, about that one run. A daemon
/// started from inside an agent (`valk upgrade --local` from Claude Code's Bash
/// tool) holds them, and no session wants them: with `CLAUDE_CODE_CHILD_SESSION`
/// a new claude takes itself for a child and saves no transcript, so the web chat
/// has nothing to show. The user's own settings (`CLAUDE_CODE_USE_BEDROCK`,
/// `CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS`) aren't markers, so they stay.
const AGENT_RUN_ENV: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_CHILD_NOTES_DIR",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_SSE_PORT",
    "AI_AGENT",
    "CODEX_SANDBOX",
    "CODEX_SANDBOX_NETWORK_DISABLED",
];
/// Screen heuristics run once output has been quiet this long, never per chunk.
const SCAN_QUIET_MS: u64 = 150;
/// ...and glance at least this often while output keeps coming: an animated spinner
/// never goes quiet, and Codex's auto-reviewer only shows under one. Glances only
/// drive `Tracker::glance`.
const SCAN_EVERY_MS: u64 = 500;
/// Per session, the most image data kept for clients that attach later.
const GRAPHICS_LIMIT: usize = 32 << 20;
/// At most one output offset mark per this interval in the event log.
const MARK_EVERY_MS: u64 = 250;

/// How long a paste gets before its Enter, so the agent reads that as a key.
const ENTER_AFTER: Duration = Duration::from_millis(300);
/// How long a prompt's turn gets to begin before Enter is pressed again, and
/// again after each (backlog #588). Short in this crate's own tests.
const ENTER_AGAIN: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 3000 });
/// How long since the last key before the screen is taken to show it.
const ECHOED_MS: u64 = if cfg!(test) { 200 } else { 1500 };
/// How many more times Enter is pressed before the prompt counts as unsent.
const ENTERS: u32 = 3;

/// A prompt typed into an agent (`Session::prompt`), to see how it went.
pub struct Typed {
    /// `State::turns` when it was typed.
    turns: u64,
    sent: watch::Receiver<Option<PromptSent>>,
}

impl Typed {
    /// How it went, once that's known.
    pub async fn sent(mut self) -> PromptSent {
        match self.sent.wait_for(Option::is_some).await {
            Ok(sent) => sent.unwrap_or(PromptSent::Unsent),
            Err(_) => PromptSent::Unsent,
        }
    }
}

/// What every session needs from the daemon.
pub struct Host {
    pub transcript_dir: PathBuf,
    /// The valk binary that agent hooks run (`valk hook <agent>`).
    pub hook_exe: PathBuf,
    /// Exported to sessions so their hooks reach this daemon.
    pub socket: PathBuf,
    /// Poked whenever any session's agent status changes.
    pub changed: Arc<Notify>,
    /// Set to stop every reader for an upgrade handoff; replaced if it fails.
    pub stop: Mutex<Arc<StopPipe>>,
    /// The last cell size in pixels a client reported; new sessions start with it.
    pub cell_px: Mutex<Option<(u16, u16)>>,
    /// The last client to say so has a terminal that draws no images.
    pub no_images: std::sync::atomic::AtomicBool,
    /// The last colors a client reported; new sessions answer color queries with them.
    pub colors: Mutex<Option<valkyrie_proto::TermColors>>,
    /// The decision store, exported so `valk context hook` reads this
    /// daemon's.
    pub context_dir: PathBuf,
    /// Files agents load by path, a directory per agent (pi's extension and skill).
    pub agents_dir: PathBuf,
    /// Where unattended runs file their reports (backlog #450).
    pub reports: Arc<crate::reports::Reports>,
}

/// Input waiting for the PTY. The writer takes from the front; when a handoff stops
/// it mid-buffer, the unwritten rest goes back to the front, and the whole queue
/// crosses the exec in `SavedSession::input`.
#[derive(Default)]
struct InputQueue {
    state: Mutex<InputState>,
    ready: Condvar,
}

#[derive(Default)]
struct InputState {
    bufs: VecDeque<Vec<u8>>,
    /// Stop taking input (handoff); cleared if the handoff fails.
    #[cfg(unix)]
    halt: bool,
    /// The session is gone; the writer ends once the queue is empty.
    closed: bool,
}

impl InputQueue {
    fn push(&self, data: Vec<u8>) {
        let mut state = self.state.locked();
        if !state.closed {
            state.bufs.push_back(data);
            self.ready.notify_one();
        }
    }

    fn set(&self, f: impl FnOnce(&mut InputState)) {
        f(&mut self.state.locked());
        self.ready.notify_all();
    }
}

/// What reaps the program: the handle from spawning it, or (after a handoff, where
/// only the pid crossed the exec) `waitpid` on that pid.
enum Reap {
    Child(Box<dyn Child + Send + Sync>),
    #[cfg(unix)]
    Pid(u32),
}

/// One session as it crosses an upgrade handoff.
#[derive(Debug, Serialize, Deserialize)]
pub struct SavedSession {
    pub id: SessionId,
    name: String,
    command: Vec<String>,
    cwd: PathBuf,
    pub pid: Option<u32>,
    created_unix: u64,
    /// The PTY master, inherited across the exec.
    pub fd: i32,
    transcript: PathBuf,
    events: PathBuf,
    offset: u64,
    size: Size,
    status: AgentStatus,
    exited: Option<Option<i32>>,
    /// Input the old image had not written to the PTY yet.
    #[serde(default)]
    pub input: Vec<u8>,
    #[serde(default)]
    conversation: Option<String>,
    /// A chat's account (backlog #452): its env file's path, never what's in it.
    #[serde(default)]
    account: Option<JobEnv>,
    #[serde(default)]
    chat: Option<PathBuf>,
    /// Its place in the tab order; older images had none (id order).
    #[serde(default)]
    rank: Option<u64>,
    #[serde(default)]
    driven_by: Option<String>,
    #[serde(default)]
    started_by: Option<SessionId>,
    /// Its last prompt was an agent's: the turn it began may end after the
    /// upgrade, and the correction reader mustn't take it for yours (#552).
    #[serde(default)]
    last_prompt_sent: bool,
    /// Its prompts so far: what an orchestrator was told of it is known by them.
    #[serde(default)]
    prompts: u64,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    topic: Option<String>,
    #[serde(default)]
    supervisor: bool,
    /// Its agent's last wrap-up, kept across the upgrade like the rest.
    #[serde(default)]
    wrap: Option<valkyrie_proto::Wrap>,
    /// The first prompt the user typed (backlog #360).
    #[serde(default)]
    goal: Option<String>,
    /// On the board since (backlog #378).
    #[serde(default)]
    board: Option<u64>,
    /// How much steering it gets (backlog #453); its agent has it in its env.
    #[serde(default)]
    profile: ContextProfile,
    /// An unattended run (backlog #450), and how far it got: a report filed
    /// before the upgrade isn't filed again.
    #[serde(default)]
    unattended: Option<Unattended>,
    /// A chat (backlog #452).
    #[serde(default)]
    kind: SessionKind,
    #[serde(default)]
    run: crate::reports::Run,
    /// The chat it was moved out of, and a chat's moves (backlog #497).
    #[serde(default)]
    origin: Option<Origin>,
    #[serde(default)]
    moved_to: Vec<Moved>,
    /// The flag it was given and how it rested before: without them a flag it
    /// still shows couldn't be replaced or taken back (backlog #627).
    #[serde(default)]
    flagged: Option<String>,
    #[serde(default)]
    unflagged: Option<AgentStatus>,
    /// The pull request it's blocked over (backlog #692).
    #[serde(default)]
    blocked_pr: Option<(String, u64)>,
    /// What each pull request was last flagged with (backlog #302).
    #[serde(default)]
    pr_flags: HashMap<String, String>,
    /// What the user typed lately, by prompt number: without it a policy's step
    /// they overrode just before an upgrade reads as handled (backlog #704).
    #[serde(default)]
    said: std::collections::VecDeque<(u64, String)>,
}

/// What brings a session back after the daemon restarts (DESIGN §8.3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RestoreEntry {
    pub name: String,
    pub command: Vec<String>,
    pub cwd: PathBuf,
    #[serde(default)]
    pub conversation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// It was the supervisor session, and comes back as it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supervisor: bool,
    /// It was on the board (backlog #378), and comes back on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board: Option<u64>,
    /// Its profile (backlog #453): it comes back with the one it started
    /// with, whatever its folder's default is by then.
    #[serde(default, skip_serializing_if = "is_full")]
    pub profile: ContextProfile,
    /// An unattended run (backlog #450) comes back unattended: a restart never
    /// turns it into one that waits on the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattended: Option<Unattended>,
    /// A chat (backlog #452) comes back a chat.
    #[serde(default, skip_serializing_if = "SessionKind::is_work")]
    pub kind: SessionKind,
    /// The account a chat started on: its env file's path or inherit, never
    /// what's in the file. A chat whose account isn't the settings' any more
    /// stays down rather than coming back on another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<JobEnv>,
    /// The session it was, so the links between a chat and the sessions
    /// moved out of it (backlog #497) are renumbered with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<SessionId>,
    /// The daemon `boot` that `id` is of, to find the backlog items it was on
    /// (backlog #615). None in a list an older daemon wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot: Option<u64>,
    /// Its prompts so far, counted on from (`Session::prompts`).
    #[serde(default)]
    pub prompts: u64,
    /// The chat it was moved out of (backlog #497).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    /// A chat's moves to a project (backlog #497).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moved_to: Vec<Moved>,
    /// The session whose agent started it (backlog #668), numbered as `boot` had it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<SessionId>,
}

fn is_full(p: &ContextProfile) -> bool {
    *p == ContextProfile::Full
}

/// When the session was created (Unix seconds), as its programs are told.
pub const STARTED_ENV: &str = "VALK_SESSION_STARTED";

pub struct Session {
    pub id: SessionId,
    /// The name given at spawn or by a rename; lists otherwise show the directory.
    name: Mutex<Option<String>>,
    /// Its place in the tab order: a new session goes last.
    rank: AtomicU64,
    command: Vec<String>,
    cwd: PathBuf,
    pid: Option<u32>,
    created_unix: u64,
    pub clients: AtomicU32,
    /// Left out of lists and the restore file (`SpawnSpec::hidden`).
    hidden: bool,
    /// How much steering it gets (backlog #453), settled at its start.
    profile: ContextProfile,
    /// Nobody watches it (backlog #450): it files a report instead of waiting
    /// on the user.
    unattended: Option<Unattended>,
    /// A chat (backlog #452): it waits on the user only with a question.
    kind: SessionKind,
    reports: Arc<crate::reports::Reports>,
    /// The supervisor session: it sees every agent session and may
    /// prompt the idle ones.
    supervisor: AtomicBool,
    /// Its item has been told how it ended (`Registry::note_end`).
    end_noted: AtomicBool,
    /// On the board since, in ms since the epoch; 0: not on it (backlog #378).
    board: AtomicU64,
    /// When a client last typed into it (ms since the epoch; 0: never).
    last_input_ms: AtomicU64,
    adapter: &'static dyn Adapter,
    state: Mutex<State>,
    input: Arc<InputQueue>,
    pty: Pty,
    // For a handoff, which Windows doesn't do.
    #[cfg_attr(windows, allow(dead_code))]
    transcript: PathBuf,
    #[cfg_attr(windows, allow(dead_code))]
    events: PathBuf,
    reader: Mutex<Option<JoinHandle<()>>>,
    writer: Mutex<Option<JoinHandle<()>>>,
    feed: broadcast::Sender<Arc<ServerMsg>>,
    changed: Arc<Notify>,
}

/// The fixed facts about a session, whether spawned or adopted.
struct Meta {
    id: SessionId,
    name: Option<String>,
    rank: u64,
    command: Vec<String>,
    cwd: PathBuf,
    pid: Option<u32>,
    created_unix: u64,
    transcript: PathBuf,
    events: PathBuf,
    hidden: bool,
    profile: ContextProfile,
    unattended: Option<Unattended>,
    kind: SessionKind,
}

/// Everything shared threads mutate. Diffs and `Exited` are broadcast while this lock
/// is held, so a subscriber that snapshots under the same lock never misses or
/// repeats a message.
struct State {
    screen: VtScreen,
    exited: Option<Option<i32>>,
    tracker: Tracker,
    log: File,
    /// Transcript bytes so far; event log lines point into the transcript with it.
    offset: u64,
    last_output_ms: u64,
    last_mark_ms: u64,
    last_scan_ms: u64,
    scan_due: bool,
    /// The agent's own conversation id, from its hooks, to resume it after a restart.
    conversation: Option<String>,
    /// The newest picture its agent showed (backlog #744).
    shown: Option<u32>,
    /// The account a chat started on (backlog #452), as the settings named it.
    account: Option<JobEnv>,
    /// The chat it was moved out of (backlog #497); renumbered on restore.
    origin: Option<Origin>,
    /// A chat's moves to a project (backlog #497), oldest first.
    moved_to: Vec<Moved>,
    /// The agent that started this session or typed into it (ADR-0007 §4): what
    /// runs here may be the agent's doing, so it can only propose decisions.
    driven_by: Option<String>,
    /// The session whose agent started it (backlog #668); renumbered on restore.
    started_by: Option<SessionId>,
    /// The agent whose typing came last (`valk send` from its process), until a
    /// prompt takes it or the user types: that prompt is the agent's, not the
    /// user's (backlog #548).
    sent_by: Option<String>,
    /// How often a client typed here (`typed`), focus reports aside: whether
    /// anyone has since a prompt was typed in.
    keys: u64,
    /// Turns begun on a prompt someone typed, Valkyrie included, and not on the
    /// agent's own messages (a background task's end).
    turns: u64,
    /// Whether an agent typed in the last prompt (not a harness tag or
    /// Valkyrie's own): the correction reader then skips it, since it isn't you
    /// correcting anything (backlog #549, #552).
    last_prompt_sent: bool,
    /// What its agent has been doing, for the agents beside it.
    activity: crate::activity::Activity,
    /// The current turn changed files, committed, pushed or worked a pull
    /// request (backlog #357): one that should end on a wrap-up.
    worked: bool,
    /// An unattended run's progress toward its report (backlog #450).
    run: crate::reports::Run,
    /// The agent's own transcript, for the web app's Chat view (DESIGN §8.7).
    chat: Option<PathBuf>,
    /// When the program exited (ms), if it did while this image ran.
    exited_ms: Option<u64>,
    /// Images still shown, for clients that attach later (DESIGN §8.4).
    graphics: graphics::Log,
    /// The terminal's foreground process group at the last look, and when the
    /// processes in it were last checked for an agent.
    fg_group: Option<i32>,
    fg_checked_ms: u64,
    /// Where the foreground program is now (`cd` moves a shell); `None` until known.
    live_cwd: Option<PathBuf>,
    /// What the agent says it is working on, from its terminal title: the name
    /// lists show when the session has none of its own.
    topic: Option<String>,
    /// The merge guard's confirms that may be on screen.
    guard: crate::guard::Pending,
    /// Stops short of shipping, the replies to them and the blocks policies made.
    pairing: crate::pairing::Pairing,
    /// What the agent ran, for the repository's facts.
    watch: crate::facts::Watch,
    /// The reason the PR poll last showed this session blocked with, so a new
    /// reason replaces its own flag but nothing else's (`flag_blocked`).
    flagged: Option<String>,
    /// How it rested before that flag, or before a stop `ci-fix` gave up on, to go
    /// back to if the reason goes.
    unflagged: Option<AgentStatus>,
    /// The pull request it's blocked over and the transition that blocked it: the
    /// PR poll's flag, or a stop `ci-fix` gave up on (`unblock_pr`).
    blocked_pr: Option<(String, u64)>,
    /// What the PR poll last flagged each pull request with since the session came
    /// to rest, by URL: with several red, each flag replaces the one before, and
    /// without this every poll would raise them all again (backlog #302).
    pr_flags: HashMap<String, String>,
    /// Which live agents in the repository changed the same files as this one
    /// (`overlap`), shown beside its state.
    overlap: Option<String>,
    /// What other live agents changed in its files, as the last overlap poll
    /// placed it in its own lines (backlog #348), for its edits to be checked
    /// against.
    foreign: std::sync::Arc<crate::overlap::Foreign>,
    /// The status published on it with `valk status` (`report`), and when it
    /// expires (ms since the epoch; `u64::MAX`: never).
    report: Option<(String, u64)>,
    /// Its stuck detector and second look (backlog #352).
    ghost: crate::ghost::Ghost,
    /// The failure signatures its agent was told a peer's fix for (backlog
    /// #353): each once.
    told_fixes: std::collections::HashSet<u64>,
    /// Where its agent said its work got to at the end of a turn (`valk wrap`).
    wrap: Option<valkyrie_proto::Wrap>,
    /// What the daemon read of its work (backlog #355), and when the last turn
    /// end's git read came in (ms; 0: none yet).
    facts: valkyrie_context::lifecycle::Facts,
    read_ms: u64,
    /// Where its work is, checked against the wrap-up: what the row shows.
    work: Option<valkyrie_proto::Work>,
    /// The wrap-up last checked (its `at_ms`) and what the check found, so each
    /// finding is logged once.
    checked: Option<(u64, Vec<valkyrie_context::lifecycle::Mark>)>,
    /// Since when (ms) its row has said `all clear · close?` (backlog #362): how
    /// soon after it a close-out came, for the auto-close policy to learn from.
    clear_since: Option<u64>,
    /// The auto-close policy (backlog #404) that will close it once it has read
    /// all clear long enough, as the close watcher last set it: its row says so.
    auto_close: Option<u32>,
    /// Prompts the agent's hooks have reported, the supervisor's own included:
    /// how a policy's step sees the user prompting first.
    prompts: u64,
    /// The last [`SAID_KEPT`] prompts the user typed, quoted, by number: what
    /// they said when they overrode a policy's step (backlog #332). One they
    /// didn't type (a task notification, Valkyrie's own) is counted in
    /// `prompts` but never kept here: it overrides nothing (#367).
    said: std::collections::VecDeque<(u64, String)>,
    /// The first prompt the user typed, quoted: its re-entry card's goal when
    /// it's on no backlog item (backlog #360).
    goal: Option<String>,
    /// The next piece of its chain its merged wrap-up named (backlog #363), until
    /// the user's next prompt.
    chain_named: Option<crate::chain::Named>,
    /// Open pull requests of its other items, by URL, and whether each is green:
    /// left in the user's review while it works on the next piece of its chain
    /// (backlog #366).
    waiting: std::collections::BTreeMap<String, bool>,
}

/// How many recent prompts a session keeps quoted for a step's outcome.
const SAID_KEPT: usize = 16;

/// A session's chain for its close-out (backlog #362): its work as
/// `valkyrie_proto::session_work` reads it from `items`, on daemon `boot`.
#[derive(Default)]
pub struct Chain<'a> {
    pub work: valkyrie_proto::SessionWork<'a>,
    pub items: &'a [valkyrie_proto::Item],
    pub boot: u64,
}

/// What a hook told the daemon to do next.
pub struct Heard {
    /// What it saw run, for the repository's facts.
    pub seen: Option<(PathBuf, valkyrie_context::facts::Seen)>,
    /// A turn end of the session's own agent: the work state to read (the read's
    /// number and where), off the hook path.
    pub read: Option<(u64, PathBuf)>,
    /// A failed tool call whose fix a peer may have found (backlog #353).
    pub failed: Option<crate::peerfix::Failed>,
    /// Stuck, or how the attempt after a second look went (backlog #352).
    pub ghost: Option<crate::ghost::Heard>,
    /// The user said to go on to the next piece a wrap-up named (backlog #363).
    pub chain: Option<crate::chain::Named>,
    /// The user typed into it after it had read all clear for this long (ms), at
    /// least as long as an auto-close waits: they kept it open (backlog #404).
    pub kept_open: Option<u64>,
}

/// A reply to a stop short of shipping, and how far the work got by the next
/// stop: for `habit` to classify.
#[derive(Debug, Clone)]
pub struct Answered {
    /// The block the stop followed, when the policy's work stopped short of
    /// where it sent it: the reply says whether the user overrode it.
    pub block: Option<valkyrie_context::outcome::Kept>,
    /// The state the work stopped in.
    pub before: String,
    pub prompt: String,
    /// The next stop's state, and whether it had a pull request.
    pub after: String,
    pub pr: bool,
}

impl State {
    fn log(&mut self, now: u64, kind: &str, mut fields: Value) {
        fields["t"] = now.into();
        fields["k"] = kind.into();
        fields["off"] = self.offset.into();
        let mut line = fields.to_string();
        line.push('\n');
        if let Err(e) = self.log.write_all(line.as_bytes()) {
            tracing::warn!("event log write failed: {e}");
        }
    }
}

/// The screen's last lines with words on them, for a report of a program
/// that said nothing else (backlog #450).
fn screen_tail(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|l| l.chars().any(char::is_alphanumeric))
        .collect();
    lines[lines.len().saturating_sub(20)..].join("\n")
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

impl Session {
    pub fn spawn(id: SessionId, spec: SpawnSpec, host: &Host) -> Result<Arc<Session>> {
        let size = spec.size.clamped();
        let program = spec.command.first().context("empty command")?.clone();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let adapter = valkyrie_agents::adapter_for(&spec.command);
        let cwd = match spec.cwd {
            Some(dir) => dir,
            None => std::env::current_dir()?,
        };
        // portable-pty would quietly start the program somewhere else.
        anyhow::ensure!(cwd.is_dir(), "no such directory: {}", cwd.display());

        // Opened before spawning so a failure here cannot orphan the child. Ids restart
        // with the daemon, so the nanosecond timestamp keeps transcripts distinct.
        valkyrie_proto::private_dir_all(&host.transcript_dir)?;
        let stem = host.transcript_dir.join(format!("{}-{id}", now.as_nanos()));
        let private = |ext: &str| {
            valkyrie_proto::private_file()
                .create_new(true)
                // Not only this session writes its log: a chat read as its
                // program goes is marked there too (`past_chat`).
                .append(true)
                .open(stem.with_extension(ext))
        };
        let transcript = private("raw")?;
        let log = private("events.jsonl")?;
        let transcript_path = stem.with_extension("raw");
        let events_path = stem.with_extension("events.jsonl");

        let cell = *host.cell_px.locked();
        let pty_system = native_pty_system();
        let pair = open_retrying(|| pty_system.openpty(pty_size(size, cell.unwrap_or((0, 0)))))
            .context("openpty")?;
        let mut argv = spec.command.clone();
        let support = host.agents_dir.join(adapter.name());
        crate::support::write(adapter.name(), &support, &host.hook_exe)?;
        adapter.prepare(&mut argv, &host.hook_exe, &support);
        // The agent carries Valkyrie's hooks in its own arguments; a copy in the
        // user's settings (`valk context-hook --ambient`) stays quiet then.
        let hooked = argv != spec.command;
        let mut cmd = CommandBuilder::new(&program);
        cmd.args(&argv[1..]);
        cmd.cwd(&cwd);
        // Not the daemon's: programs that trust `$PWD` (yazi) would start elsewhere.
        cmd.env("PWD", &cwd);
        for (key, value) in &spec.env {
            match value {
                Some(value) => cmd.env(key, value),
                None => cmd.env_remove(key),
            }
        }
        // After the client's, so neither the daemon's own nor a client's get through.
        for key in AGENT_RUN_ENV {
            cmd.env_remove(key);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("VALK_SESSION", id.to_string());
        // With the id, names this session and no other one that had the id
        // before a restart: what a process that left its tree is known by
        // (backlog #322).
        cmd.env(STARTED_ENV, now.as_secs().to_string());
        cmd.env("VALK_SOCKET", &host.socket);
        // Its checkout, not the directory: a launch in `target/` or `build/` that a
        // clean removes still names the repository.
        let launch = if valkyrie_context::project::in_git(&cwd) {
            valkyrie_context::project::checkout(&cwd)
        } else {
            cwd.clone()
        };
        cmd.env(crate::work::LAUNCH_ENV, &launch);
        cmd.env("VALK_CONTEXT", &host.context_dir);
        if hooked {
            cmd.env("VALK_SESSION_HOOKS", "1");
        }
        // Its own, else its folder's (backlog #453). Set for every program, so an
        // agent started from a shell session gets the shell's.
        let profile = spec.profile.unwrap_or_else(|| {
            valkyrie_context::repos::Config::load(&valkyrie_context::repos::path())
                .profile_for(&cwd)
        });
        cmd.env(valkyrie_proto::PROFILE_ENV, profile.as_str());
        #[cfg(windows)]
        crate::pty::resolve_agent_shim(&mut cmd, adapter.name())?;

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .with_context(|| format!("spawn {program}"))?;
        drop(pair.slave);
        let pty = match Pty::new(pair.master, &*child) {
            Ok(pty) => pty,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };

        let now_ms = now.as_millis() as u64;
        let mut screen = VtScreen::new(size);
        if let Some(cell) = cell {
            screen.set_cell_pixels(cell);
        }
        screen.set_draws(!host.no_images.load(std::sync::atomic::Ordering::Relaxed));
        screen.set_colors(host.colors.locked().clone());
        let mut state = State {
            screen,
            exited: None,
            tracker: Tracker::new(adapter.name(), adapter.hook_gaps(), now_ms),
            log,
            offset: 0,
            last_output_ms: now_ms,
            last_mark_ms: 0,
            last_scan_ms: 0,
            scan_due: false,
            conversation: None,
            account: None,
            origin: spec.origin.clone(),
            moved_to: Vec::new(),
            driven_by: None,
            started_by: None,
            sent_by: None,
            keys: 0,
            turns: 0,
            last_prompt_sent: false,
            activity: Default::default(),
            worked: false,
            run: Default::default(),
            chat: None,
            exited_ms: None,
            graphics: graphics::Log::new(GRAPHICS_LIMIT),
            fg_group: None,
            fg_checked_ms: 0,
            live_cwd: None,
            flagged: None,
            unflagged: None,
            blocked_pr: None,
            pr_flags: HashMap::new(),
            overlap: None,
            foreign: Default::default(),
            report: None,
            shown: None,
            ghost: Default::default(),
            told_fixes: Default::default(),
            wrap: None,
            goal: None,
            facts: Default::default(),
            read_ms: 0,
            work: None,
            checked: None,
            clear_since: None,
            auto_close: None,
            prompts: 0,
            said: Default::default(),
            chain_named: None,
            waiting: Default::default(),
            topic: None,
            guard: Default::default(),
            watch: Default::default(),
            pairing: Default::default(),
        };
        // The repository, and the linked worktree it started in if any, so a
        // resume can add that worktree back to the right repository (#150).
        let (repo, worktree) = if valkyrie_context::project::in_git(&cwd) {
            let repo = valkyrie_context::project::root(&cwd);
            let top = valkyrie_context::project::checkout(&cwd);
            // Spelled as the cwd is (`checkout` resolves links, `/var` to
            // `/private/var` on macOS), so a resume finds the cwd inside it.
            let depth = std::fs::canonicalize(&cwd)
                .ok()
                .and_then(|c| c.strip_prefix(&top).ok().map(|r| r.components().count()));
            let linked = (top != repo).then(|| {
                depth
                    .and_then(|d| cwd.ancestors().nth(d))
                    .map_or(top, Path::to_path_buf)
            });
            (Some(repo), linked)
        } else {
            (None, None)
        };
        state.log(
            now_ms,
            "start",
            // Where and as what it started, so the history can resume it (#150).
            json!({
                "agent": adapter.name(),
                "command": spec.command,
                "size": size,
                "cwd": cwd,
                "name": spec.name,
                "repo": repo,
                "worktree": worktree,
                // A chat (#452), so its history, search and resume know it.
                "chat": spec.kind.is_chat(),
                // An unattended run's job (#529), so the history can say so.
                "job": spec.unattended.as_ref().map(|u| &u.job),
                // Moved out of a chat (#497).
                "origin": spec.origin,
            }),
        );

        let pid = child.process_id();
        let session = Session::new(
            Meta {
                id,
                name: own_name(spec.name, &spec.command),
                // Ids only grow, and ranks are renumbered from 0 on a move.
                rank: id as u64,
                command: spec.command,
                cwd,
                pid,
                created_unix: now.as_secs(),
                transcript: transcript_path,
                events: events_path,
                hidden: spec.hidden,
                profile,
                unattended: spec.unattended,
                kind: spec.kind,
            },
            adapter,
            state,
            pty,
            host,
        );
        session.start_threads(Some(Reap::Child(child)), transcript, host)?;
        Ok(session)
    }

    /// Takes over a session saved by the previous daemon image: the PTY
    /// fd came across the exec, the screen is rebuilt from the transcript, and the
    /// program is still our child, so `waitpid` keeps working.
    #[cfg(unix)]
    pub fn adopt(saved: SavedSession, host: &Host, generation: u32) -> Result<Arc<Session>> {
        // SAFETY: the previous image passed this fd to us and nothing else owns it.
        let fd = unsafe { OwnedFd::from_raw_fd(saved.fd) };
        // It crossed the exec without CLOEXEC; children we spawn must not inherit it.
        // SAFETY: plain fcntl on an fd we own.
        unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
        let adapter = valkyrie_agents::adapter_for(&saved.command);
        // Best effort from here on: losing the screen or a log beats losing the agent.
        let (mut screen, graphics) =
            rebuild_screen(&saved.transcript, &saved.events, saved.offset, saved.size)
                .unwrap_or_else(|e| {
                    tracing::warn!(
                        session = saved.id,
                        "screen not rebuilt, starting blank: {e:#}"
                    );
                    (
                        VtScreen::new(saved.size),
                        graphics::Log::new(GRAPHICS_LIMIT),
                    )
                });
        if let Some(cell) = *host.cell_px.locked() {
            screen.set_cell_pixels(cell);
        }
        screen.set_draws(!host.no_images.load(std::sync::atomic::Ordering::Relaxed));
        screen.set_colors(host.colors.locked().clone());
        let now = now_ms();
        let log = append_private(&saved.events)?;
        let transcript = append_private(&saved.transcript)?;
        let mut state = State {
            screen,
            exited: saved.exited,
            tracker: Tracker::resume(
                saved.status,
                adapter.hook_gaps(),
                saved.exited.is_some(),
                now,
            ),
            log,
            offset: saved.offset,
            last_output_ms: now,
            last_mark_ms: 0,
            last_scan_ms: 0,
            scan_due: false,
            conversation: saved.conversation,
            account: saved.account,
            origin: saved.origin,
            moved_to: saved.moved_to,
            driven_by: saved.driven_by,
            started_by: saved.started_by,
            sent_by: None,
            keys: 0,
            turns: 0,
            last_prompt_sent: saved.last_prompt_sent,
            activity: Default::default(),
            worked: false,
            run: saved.run,
            chat: saved.chat,
            // Exited under the old image: long enough ago to drop from the restore list.
            exited_ms: saved.exited.map(|_| 0),
            graphics,
            fg_group: None,
            fg_checked_ms: 0,
            live_cwd: None,
            flagged: saved.flagged,
            unflagged: saved.unflagged,
            blocked_pr: saved.blocked_pr,
            pr_flags: saved.pr_flags,
            overlap: None,
            foreign: Default::default(),
            report: None,
            shown: None,
            ghost: Default::default(),
            told_fixes: Default::default(),
            wrap: saved.wrap,
            goal: saved.goal,
            facts: Default::default(),
            read_ms: 0,
            work: None,
            checked: None,
            clear_since: None,
            auto_close: None,
            prompts: saved.prompts,
            said: saved.said,
            chain_named: None,
            waiting: Default::default(),
            topic: saved.topic,
            // Not carried over: a confirm up across an upgrade is a narrow window.
            guard: Default::default(),
            watch: Default::default(),
            pairing: Default::default(),
        };
        state.log(now, "resume", json!({"generation": generation}));
        let reap = match (saved.exited, saved.pid) {
            (None, Some(pid)) => Some(Reap::Pid(pid)),
            _ => None,
        };
        let session = Session::new(
            Meta {
                id: saved.id,
                name: own_name(Some(saved.name), &saved.command),
                rank: saved.rank.unwrap_or(saved.id as u64),
                command: saved.command,
                cwd: saved.cwd,
                pid: saved.pid,
                created_unix: saved.created_unix,
                transcript: saved.transcript,
                events: saved.events,
                hidden: saved.hidden,
                profile: saved.profile,
                unattended: saved.unattended,
                kind: saved.kind,
            },
            adapter,
            state,
            Pty(fd),
            host,
        );
        if saved.supervisor {
            session.make_supervisor();
        }
        session.set_board(saved.board);
        if !saved.input.is_empty() {
            session.input.push(saved.input);
        }
        session.start_threads(reap, transcript, host)?;
        Ok(session)
    }

    fn new(
        meta: Meta,
        adapter: &'static dyn Adapter,
        state: State,
        pty: Pty,
        host: &Host,
    ) -> Arc<Session> {
        let (feed, _) = broadcast::channel(FEED_CAPACITY);
        Arc::new(Session {
            id: meta.id,
            name: Mutex::new(meta.name),
            rank: AtomicU64::new(meta.rank),
            command: meta.command,
            cwd: meta.cwd,
            pid: meta.pid,
            created_unix: meta.created_unix,
            clients: AtomicU32::new(0),
            hidden: meta.hidden,
            profile: meta.profile,
            unattended: meta.unattended,
            kind: meta.kind,
            reports: host.reports.clone(),
            supervisor: AtomicBool::new(false),
            // One that ended under an earlier image was noted there.
            end_noted: AtomicBool::new(state.exited.is_some()),
            board: AtomicU64::new(0),
            last_input_ms: AtomicU64::new(0),
            adapter,
            state: Mutex::new(state),
            input: Arc::default(),
            pty,
            transcript: meta.transcript,
            events: meta.events,
            reader: Mutex::new(None),
            writer: Mutex::new(None),
            feed,
            changed: host.changed.clone(),
        })
    }

    fn start_threads(
        self: &Arc<Self>,
        reap: Option<Reap>,
        transcript: File,
        host: &Host,
    ) -> Result<()> {
        if let Some(reap) = reap {
            let waiter = self.clone();
            std::thread::Builder::new()
                .name(format!("pty-x-{}", self.id))
                .spawn(move || waiter.wait_exit(reap))?;
        }
        self.start_io(transcript, host.stop.locked().clone())
    }

    #[cfg(unix)]
    fn start_io(self: &Arc<Self>, transcript: File, stop: Arc<StopPipe>) -> Result<()> {
        // Non-blocking (the reader and writer share one open file description), so
        // a stopped writer is never stuck inside write(); both poll first.
        // SAFETY: plain fcntl on our own fd.
        unsafe {
            let fd = self.pty.fd();
            libc::fcntl(
                fd,
                libc::F_SETFL,
                libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK,
            );
        }
        // The writer holds no Arc<Session>: it ends once the session is dropped
        // (`closed`), which happens after the reader sees EOF.
        let (writer, queue, id, writer_stop) =
            (self.pty.file()?, self.input.clone(), self.id, stop.clone());
        let handle = std::thread::Builder::new()
            .name(format!("pty-w-{id}"))
            .spawn(move || write_loop(id, writer, queue, writer_stop))?;
        *self.writer.locked() = Some(handle);
        let reader = self.pty.file()?;
        let session = self.clone();
        let handle = std::thread::Builder::new()
            .name(format!("pty-r-{id}"))
            .spawn(move || session.pump(reader, transcript, stop))?;
        *self.reader.locked() = Some(handle);
        Ok(())
    }

    /// Plain blocking reads and writes: nothing stops them but the session ending.
    #[cfg(windows)]
    fn start_io(self: &Arc<Self>, transcript: File, _stop: Arc<StopPipe>) -> Result<()> {
        let (writer, queue, id) = (self.pty.writer()?, self.input.clone(), self.id);
        let handle = std::thread::Builder::new()
            .name(format!("pty-w-{id}"))
            .spawn(move || write_loop(id, writer, queue))?;
        *self.writer.locked() = Some(handle);
        let reader = self.pty.reader()?;
        let session = self.clone();
        let handle = std::thread::Builder::new()
            .name(format!("pty-r-{id}"))
            .spawn(move || session.pump(reader, transcript))?;
        *self.reader.locked() = Some(handle);
        Ok(())
    }

    /// Waits until the reader and writer have returned, after `StopPipe::set`. Unread
    /// output stays in the kernel; unwritten input stays in the queue.
    #[cfg(unix)]
    pub fn stop_io(&self) {
        self.input.set(|state| state.halt = true);
        for thread in [&self.reader, &self.writer] {
            if let Some(handle) = thread.locked().take() {
                let _ = handle.join();
            }
        }
    }

    /// Restarts the reader and writer after a handoff that failed to exec.
    #[cfg(unix)]
    pub fn resume_io(self: &Arc<Self>, stop: Arc<StopPipe>) -> Result<()> {
        self.input.set(|state| state.halt = false);
        let transcript = append_private(&self.transcript)?;
        self.start_io(transcript, stop)
    }

    pub fn exited(&self) -> bool {
        self.state.locked().exited.is_some()
    }

    /// How its program ended: `None` while it runs, `Some(None)` without a code.
    pub fn exit_status(&self) -> Option<Option<i32>> {
        self.state.locked().exited
    }

    /// An unattended run that ended ok with nothing to say on a quiet job, so
    /// filed no report (backlog #514).
    pub fn went_quiet(&self) -> bool {
        self.state.locked().run.quiet
    }

    /// The agent's own transcript, once a hook has named it.
    pub fn chat_path(&self) -> Option<PathBuf> {
        self.state.locked().chat.clone()
    }

    /// Kills a scheduled run that ran too long (backlog #451): its report, if
    /// not filed yet, is a failure that says `why`.
    pub fn time_out(self: &Arc<Self>, why: String) {
        self.state.locked().run.killed = Some(why);
        // Not `kill`: nobody closed it, so its exit still counts as a stop.
        self.hang_up();
    }

    /// SIGKILL now, for a killed session that must not outlive a handoff unreaped.
    #[cfg(unix)]
    pub fn force_kill(&self) {
        if let Some(pid) = self.pid {
            self.signal_group(pid, libc::SIGKILL);
        }
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// When it was created (Unix seconds); kept across handoffs.
    pub fn created_unix(&self) -> u64 {
        self.created_unix
    }

    /// Where it was spawned, wherever its foreground program is now.
    pub fn started_in(&self) -> &Path {
        &self.cwd
    }

    /// Everything the next daemon image needs; call with the reader stopped.
    #[cfg(unix)]
    pub fn save(&self) -> SavedSession {
        let state = self.state.locked();
        SavedSession {
            id: self.id,
            name: self.saved_name(),
            rank: Some(self.rank()),
            command: self.command.clone(),
            cwd: self.cwd.clone(),
            pid: self.pid,
            created_unix: self.created_unix,
            fd: self.pty.fd(),
            transcript: self.transcript.clone(),
            events: self.events.clone(),
            offset: state.offset,
            size: state.screen.size(),
            status: state.tracker.status().clone(),
            exited: state.exited,
            conversation: state.conversation.clone(),
            account: state.account.clone(),
            driven_by: state.driven_by.clone(),
            started_by: state.started_by,
            last_prompt_sent: state.last_prompt_sent,
            prompts: state.prompts,
            hidden: self.hidden,
            topic: state.topic.clone(),
            supervisor: self.is_supervisor(),
            chat: state.chat.clone(),
            wrap: state.wrap.clone(),
            goal: state.goal.clone(),
            board: self.board(),
            profile: self.profile,
            unattended: self.unattended.clone(),
            kind: self.kind,
            run: state.run.clone(),
            origin: state.origin.clone(),
            moved_to: state.moved_to.clone(),
            flagged: state.flagged.clone(),
            unflagged: state.unflagged.clone(),
            blocked_pr: state.blocked_pr.clone(),
            pr_flags: state.pr_flags.clone(),
            said: state.said.clone(),
            input: self
                .input
                .state
                .locked()
                .bufs
                .iter()
                .flatten()
                .copied()
                .collect(),
        }
    }

    #[cfg(unix)]
    pub fn pty_fd(&self) -> RawFd {
        self.pty.fd()
    }

    fn watching(&self) -> bool {
        self.clients.load(Ordering::Relaxed) > 0
    }

    #[cfg(unix)]
    fn pump(self: Arc<Self>, mut reader: File, mut transcript: File, stop: Arc<StopPipe>) {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut fds = [
                libc::pollfd {
                    fd: reader.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: stop.read.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: `fds` is a valid array of two pollfds.
            if unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            // Checked first: whatever is readable now belongs to the next image.
            if fds[1].revents != 0 {
                tracing::debug!(session = self.id, "reader stopped for handoff");
                return;
            }
            // POLLHUP/POLLERR show up as EOF or EIO from read.
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(_) => break,
            };
            self.output(&buf[..n], &mut transcript);
        }
        tracing::debug!(session = self.id, "pty closed");
    }

    #[cfg(windows)]
    fn pump(self: Arc<Self>, mut reader: Box<dyn Read + Send>, mut transcript: File) {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            self.output(&buf[..n], &mut transcript);
        }
        tracing::debug!(session = self.id, "pty closed");
    }

    /// Output from the program: to the transcript, the screen, the clients and the
    /// tracker.
    fn output(self: &Arc<Self>, bytes: &[u8], transcript: &mut File) {
        let n = bytes.len();
        if let Err(e) = transcript.write_all(bytes) {
            tracing::warn!(session = self.id, "transcript write failed: {e}");
        }
        let now = now_ms();
        let mut state = self.state.locked();
        let signals = state.screen.feed(bytes);
        if let Some(update) = state.screen.take_diff() {
            let _ = self.feed.send(Arc::new(ServerMsg::Screen {
                session: self.id,
                update,
            }));
        }
        state.offset += n as u64;
        state.last_output_ms = now;
        state.scan_due = true;
        if now.saturating_sub(state.last_mark_ms) >= MARK_EVERY_MS {
            state.last_mark_ms = now;
            state.log(now, "out", json!({}));
        }
        let mut changed = state.tracker.output(now);
        let mut replies = Vec::new();
        for signal in signals {
            match signal {
                Signal::Reply(reply) => replies.push(reply),
                Signal::Bell => {
                    state.log(now, "bell", json!({}));
                    changed |= state.tracker.apply(&AgentEvent::Bell, now, self.watching());
                }
                Signal::Title(Some(title)) => self.take_topic(&mut state, &title, now),
                Signal::Title(None) => {}
                Signal::Graphics(cmd) => {
                    let kept = state.graphics.record(cmd);
                    let _ = self.feed.send(Arc::new(ServerMsg::Graphics {
                        session: self.id,
                        x: kept.x,
                        y: kept.y,
                        data: kept.data.to_string(),
                    }));
                }
                Signal::Clipboard(text) => {
                    state.log(now, "copy", json!({"chars": text.chars().count()}));
                    let _ = self.feed.send(Arc::new(ServerMsg::Clipboard {
                        session: self.id,
                        text,
                    }));
                }
            }
        }
        if changed {
            self.after_change(&mut state, now);
        }
        drop(state);
        for reply in replies {
            self.write_input(reply);
        }
    }

    fn wait_exit(self: Arc<Self>, reap: Reap) {
        let code = match reap {
            Reap::Child(mut child) => child.wait().ok().map(|s| s.exit_code() as i32),
            #[cfg(unix)]
            Reap::Pid(pid) => wait_pid(pid),
        };
        tracing::info!(session = self.id, ?code, "exited");
        // An unattended run's report quotes the screen at its exit: give the
        // reader a moment to take in what the program wrote last, which a
        // short command (`echo done`) may not have been read yet. A background
        // job holding the terminal keeps the reader going, hence the limit.
        // This thread starts before the reader does: a program that exits at
        // once may find none yet.
        if self.unattended.is_some() {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
            while std::time::Instant::now() < until
                && self
                    .reader
                    .locked()
                    .as_ref()
                    .is_none_or(|r| !r.is_finished())
            {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        let now = now_ms();
        let mut state = self.state.locked();
        state.exited = Some(code);
        state.exited_ms = Some(now);
        let _ = self.feed.send(Arc::new(ServerMsg::Exited {
            session: self.id,
            code,
        }));
        state.log(now, "exit", json!({"code": code}));
        if state
            .tracker
            .apply(&AgentEvent::Exited { code }, now, self.watching())
        {
            self.after_change(&mut state, now);
        }
        // Whether or not the tracker moved: the exit ends an unattended run.
        self.settle_run(&mut state, now);
        drop(state);
        #[cfg(windows)]
        {
            self.input.set(|state| state.closed = true);
            self.pty.close();
        }
    }

    /// Records where the agent left its work when a turn ended, for
    /// `valk pings`. Written after the turn end's own line, once git has been read.
    /// A key for this session that no other has, now or after a restart: its
    /// transcript's name (`<created ns>-<id>`), as `valk pings` names sessions.
    /// Names aren't: two sessions in one repository share it.
    pub fn key(&self) -> String {
        self.transcript
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.id.to_string())
    }

    /// Records where read `n` found a stop left the work (`None` outside git).
    /// Returns the reply it completes, when the stop before was short of
    /// shipping and the user answered it.
    pub fn log_work(&self, n: u64, work: Option<Value>) -> Option<Answered> {
        let mut state = self.state.locked();
        // Overtaken by a later turn end, which says where the work is now.
        if !state.pairing.latest(n) {
            return None;
        }
        let found = work.as_ref().map(|w| {
            (
                w["state"].as_str().unwrap_or_default().to_owned(),
                w["pr"].is_string(),
            )
        });
        if let Some(work) = &work {
            read_facts(&mut state.facts, work);
            state.read_ms = now_ms();
        }
        if let Some(work) = work {
            state.log(now_ms(), "work", work);
        }
        if let Some((after, pr)) = &found {
            state.watch.stopped(after, *pr);
        }
        let paired = state.pairing.read(
            n,
            found.as_ref().map(|(a, pr)| (a.as_str(), *pr)),
            &self.cwd,
        )?;
        Some(Answered {
            block: paired.block,
            before: paired.before,
            prompt: paired.prompt,
            after: paired.after,
            pr: paired.pr,
        })
    }

    /// How blocks turned out since the last call, for the daemon to record:
    /// each with whether the user overrode it, and how that was seen.
    pub fn take_outcomes(&self) -> Vec<valkyrie_context::outcome::Outcome> {
        self.state.locked().pairing.outcomes()
    }

    /// A hook event forwarded by `valk hook <agent>`. Every process in the session
    /// inherits `VALK_SESSION`, so only the session's own agent may drive it (a
    /// `codex exec` run by Claude must not); a plain shell session takes any agent.
    pub fn hook(self: &Arc<Self>, agent: &str, sent_us: u64, mut payload: Value) -> Heard {
        let adapter = valkyrie_agents::by_name(agent);
        let ours = adapter.name() != "generic"
            && (self.adapter.name() == "generic" || self.adapter.name() == adapter.name());
        let events = adapter.normalize(&payload);
        let now = now_ms();
        let mut state = self.state.locked();
        let mut read = None;
        let mut failed = None;
        let mut ghost = None;
        let mut chain = None;
        let mut kept_open = None;
        // A prompt an agent typed in is marked as its, for everything below that
        // reads the user's prompts (backlog #548).
        if ours
            && events.contains(&AgentEvent::PromptSubmitted)
            && let Some(by) = state.sent_by.take()
        {
            payload[valkyrie_context::outcome::SENT_BY] = by.into();
        }
        state.log(
            now,
            "hook",
            json!({"agent": agent, "sent_us": sent_us, "payload": payload, "events": events,
                   "ignored": !ours}),
        );
        let seen = if ours {
            state.watch.hook(&payload)
        } else {
            None
        };
        if ours {
            state.activity.note(&payload, now);
            if payload["hook_event_name"] == "PostToolUse" && did_work(&payload) {
                state.worked = true;
            }
            state.guard.hook(&payload);
            read = state.pairing.hook(agent, &payload, &self.cwd);
            // A peer's fix and a second look are steering: a session on a
            // profile short of `Full` gets neither (backlog #453).
            let steered = self.profile == ContextProfile::Full;
            failed = crate::peerfix::failed(&payload)
                .filter(|f| steered && !state.told_fixes.contains(&f.signature));
            let line = state.ghost.line();
            ghost = if steered {
                state.ghost.note(&payload, now, crate::ghost::calls())
            } else {
                Default::default()
            };
            if state.ghost.line() != line {
                self.changed.notify_one();
            }
            // A turn that ends on a question waits on the user (backlog #355); a
            // stop a policy kept going didn't end it.
            if payload["hook_event_name"] == "Stop" && payload["valk_continued"].is_null() {
                state.facts.question = payload["last_assistant_message"]
                    .as_str()
                    .and_then(valkyrie_context::lifecycle::question_line);
            }
        }
        // Only a session start names the conversation, and not mid-turn: Codex hooks
        // are global, so a `codex exec` the agent runs reports its own one-shot id.
        // Mid-turn as of when the hook was sent: one sent first may land late.
        if ours
            && events.contains(&AgentEvent::SessionStarted)
            && !state.tracker.mid_turn(sent_us)
            && let Some(id) = adapter.conversation(&payload)
        {
            // Another conversation in the same agent (`/clear`) is another task.
            if state.conversation.as_ref().is_some_and(|was| *was != id) {
                self.drop_topic(&mut state, now);
            }
            if state.conversation.as_ref() != Some(&id) {
                state.log(now, "conversation", json!({"id": id}));
            }
            state.conversation = Some(id);
        }
        // Its transcript too, by the same rule; a prompt names it as well, for an
        // agent that started before this daemon did.
        if ours
            && (events.contains(&AgentEvent::SessionStarted)
                || events.contains(&AgentEvent::PromptSubmitted))
            && !state.tracker.mid_turn(sent_us)
            && let Some(path) = chat::from_hook(&payload)
            && state.chat.as_ref() != Some(&path)
        {
            state.chat = Some(path);
            self.changed.notify_one();
        }
        if ours && events.contains(&AgentEvent::PromptSubmitted) {
            state.prompts += 1;
            if !payload["prompt"]
                .as_str()
                .is_some_and(valkyrie_context::extract::harness)
            {
                state.turns += 1;
            }
            state.worked = false;
            // Answered or moved on: the question the last turn ended on is done,
            // and the row's checked line is the last turn's.
            state.facts.question = None;
            if state.work.take().is_some() {
                self.changed.notify_one();
            }
            let yours = valkyrie_context::outcome::yours(&payload);
            if yours {
                state.facts.prompt_ms = now;
            }
            // A new turn: the last wrap-up says where things were, not are.
            if let Some(h) = state.wrap.as_mut().filter(|h| !h.was) {
                h.was = true;
                self.changed.notify_one();
            }
            if let Some(prompt) = payload["prompt"]
                .as_str()
                .filter(|p| !valkyrie_context::extract::injected(p))
            {
                state.last_prompt_sent = !yours;
                // A prompt ends all clear; one of yours that comes after an
                // auto-close would have closed it says you wanted it open.
                if let Some(since) = state.clear_since.take() {
                    let after = now.saturating_sub(since);
                    if yours && after >= crate::closeout::auto_close_after_ms() {
                        kept_open = Some(after);
                    }
                }
                // Your reply to a wrap-up that named the next piece: "next" counts.
                if let Some(named) = state.chain_named.take()
                    && yours
                    && valkyrie_context::chain::says_continue(prompt)
                {
                    chain = Some(named);
                }
                let n = state.prompts;
                let quoted = valkyrie_context::reply::quote(prompt);
                if state.goal.is_none() {
                    // Shown on its re-entry card: plain, like a wrap-up's line.
                    let goal = crate::activity::plain(&quoted, WRAP_LINE);
                    state.goal = (!goal.is_empty()).then_some(goal);
                    self.changed.notify_one();
                }
                // What you said, for judging a supervisor step: not an agent's
                // `valk send` (backlog #548).
                if yours {
                    if state.said.len() == SAID_KEPT {
                        state.said.pop_front();
                    }
                    state.said.push_back((n, quoted));
                }
            }
        }
        // An unattended run's report quotes the agent's whole last reply, which
        // every hooked agent's Stop carries; the tracker keeps one line of it.
        if ours
            && self.unattended.is_some()
            && events
                .iter()
                .any(|e| matches!(e, AgentEvent::TurnEnded { .. }))
        {
            state.run.turned = true;
            if let Some(message) = payload["last_assistant_message"].as_str() {
                state.run.last_message = Some(message.to_owned());
            }
        }
        if ours && state.tracker.hook(&events, sent_us, now, self.watching()) {
            // `ci-fix` gave up on its pull request: blocked until that's green or
            // merged, and at rest as an ordinary stop after (backlog #692).
            if let Some(pr) = payload["valk_ci_fix_spent"]["pr"].as_str()
                && state.tracker.status().state == AgentState::Blocked
            {
                let mut stop = payload.clone();
                stop["valk_ci_fix_spent"] = Value::Null;
                let ended = adapter.normalize(&stop).into_iter().find_map(|e| match e {
                    AgentEvent::TurnEnded { summary } => Some(summary),
                    _ => None,
                });
                if let Some(summary) = ended {
                    let blocked = state.tracker.status().clone();
                    state.blocked_pr = Some((pr.to_owned(), blocked.seq));
                    state.unflagged = Some(AgentStatus {
                        state: AgentState::ReviewReady,
                        summary,
                        ..blocked
                    });
                }
            }
            self.after_change(&mut state, now);
        }
        Heard {
            seen,
            read,
            failed,
            ghost,
            chain,
            kept_open,
        }
    }

    /// Periodic: screen heuristics once output is quiet (glances in between), then
    /// the tracker's timers.
    pub fn tick(self: &Arc<Self>, now: u64) {
        let mut state = self.state.locked();
        if state.exited.is_none() {
            let pid = self.pty.foreground().or(self.pid.map(|p| p as i32));
            if let Some(cwd) = pid.and_then(foreground::cwd) {
                state.live_cwd = Some(cwd);
            }
        }
        let mut changed = self.follow_foreground(&mut state, now);
        if let Some(quiet) = scan_kind(
            state.scan_due,
            now,
            state.last_output_ms,
            state.last_scan_ms,
        ) {
            // Only a quiet scan settles it: the screen a burst ends on must get one.
            state.scan_due = !quiet;
            state.last_scan_ms = now;
            let adapter = self.agent(&state);
            if adapter.name() != "generic" {
                let verdict = adapter.scan(&state.screen.unwrapped_text());
                let watching = self.watching();
                if quiet {
                    state.log(now, "scan", json!({"screen": screen_label(&verdict)}));
                    changed |= state.tracker.screen(verdict, now, watching);
                } else {
                    let label = screen_label(&verdict);
                    state.log(now, "scan", json!({"screen": label, "quiet": false}));
                    changed |= state.tracker.glance(verdict, now, watching);
                }
            }
        }
        changed |= state.tracker.tick(now, self.watching());
        if changed {
            self.after_change(&mut state, now);
        }
        // A published status whose time is up goes, and the queue drops it.
        if state.report.as_ref().is_some_and(|r| r.1 <= now) {
            state.report = None;
            self.changed.notify_one();
        }
    }

    /// The session's agent: its own, or in a shell, the one in its foreground.
    fn agent(&self, state: &State) -> &'static dyn Adapter {
        if self.adapter.name() != "generic" {
            return self.adapter;
        }
        valkyrie_agents::by_name(&state.tracker.status().agent)
    }

    /// A shell session takes on the agent its foreground runs (`claude` typed at the
    /// prompt) and drops it when that exits. Returns whether the status changed.
    fn follow_foreground(&self, state: &mut State, now: u64) -> bool {
        if self.adapter.name() != "generic" || state.exited.is_some() {
            return false;
        }
        let group = self.pty.foreground();
        // A wrapper can exec the agent without a new group, so look again now and then.
        if group == state.fg_group
            && now.saturating_sub(state.fg_checked_ms) < FOREGROUND_RECHECK_MS
        {
            return false;
        }
        state.fg_group = group;
        state.fg_checked_ms = now;
        let found = group.and_then(foreground::agent);
        let agent = found.map_or("generic", |(name, _)| name);
        // A `claude` typed at the prompt has no hooks to name its transcript. Looked
        // at each check, since `/clear` starts another.
        if let Some(("claude", pid)) = found
            && let Some(path) = chat::claude(pid)
            && state.chat.as_ref() != Some(&path)
        {
            state.chat = Some(path);
            self.changed.notify_one();
        }
        let status = state.tracker.status();
        if status.agent == agent {
            return false;
        }
        // A fresh tracker for the new agent; a bumped seq, so clients see the change.
        let mut fresh = AgentStatus::new(agent, now);
        fresh.seq = status.seq + 1;
        let adapter = valkyrie_agents::by_name(agent);
        let left = (agent == "generic").then(|| state.tracker.left().clone());
        state.tracker = Tracker::resume(fresh, adapter.hook_gaps(), false, now);
        if let Some(left) = left {
            state.tracker.quit_from(left);
        }
        state.scan_due = true;
        state.log(now, "foreground", json!({"agent": agent}));
        self.drop_topic(state, now);
        true
    }

    /// What lists show: the session's own name, else what its agent is working on,
    /// else its directory. The agent or program running is shown beside it, from
    /// the status and the command.
    fn display_name(&self, state: &State) -> String {
        if let Some(name) = self.name.locked().clone() {
            return name;
        }
        if let Some(topic) = &state.topic {
            return topic.clone();
        }
        match self.live_cwd(state).file_name() {
            Some(dir) => dir.to_string_lossy().into_owned(),
            None => default_name(&self.command),
        }
    }

    /// The agent's first real title becomes the session's topic, and stays: a name
    /// that followed every retitle would move tabs around under the user. Only
    /// Claude's titles say what it works on; a shell's name its last command.
    fn take_topic(&self, state: &mut State, title: &str, now: u64) {
        if state.topic.is_some() || self.agent(state).name() != "claude" {
            return;
        }
        let Some(topic) = topic(title) else { return };
        state.log(now, "topic", json!({"topic": topic}));
        state.topic = Some(topic);
        self.changed.notify_one();
    }

    fn drop_topic(&self, state: &mut State, now: u64) {
        if state.topic.take().is_some() {
            state.log(now, "topic", json!({"topic": null}));
            self.changed.notify_one();
        }
    }

    /// A restored session keeps the topic it had, until its agent retitles it.
    pub fn set_topic(&self, topic: Option<String>) {
        self.state.locked().topic = topic;
    }

    /// Where the session is now: the foreground program's directory, else where it
    /// started.
    fn live_cwd(&self, state: &State) -> PathBuf {
        state.live_cwd.clone().unwrap_or_else(|| self.cwd.clone())
    }

    /// The name saved for an upgrade or a restart: older images expect one always.
    fn saved_name(&self) -> String {
        let name = self.name.locked().clone();
        name.unwrap_or_else(|| default_name(&self.command))
    }

    pub fn rank(&self) -> u64 {
        self.rank.load(Ordering::Relaxed)
    }

    pub fn set_rank(&self, rank: u64) {
        self.rank.store(rank, Ordering::Relaxed);
    }

    /// Exited with nothing to show for it: an interactive shell, however it ended
    /// (`exit` passes on the last command's code), or anything that succeeded. A
    /// failure (an agent that crashed, `valk new -- cargo test`) stays until closed,
    /// `blocked` in the queue.
    pub fn gone(&self) -> bool {
        match self.state.locked().exited {
            None => false,
            Some(code) => code == Some(0) || valkyrie_agents::is_shell(&self.command),
        }
    }

    /// Gone for `grace_ms`: long enough that a reboot, which ends every program at
    /// once, would have taken the daemon down too, so the restore list can drop it.
    pub fn removable(&self, now: u64, grace_ms: u64) -> bool {
        let exited_ms = self.state.locked().exited_ms;
        self.gone() && exited_ms.is_some_and(|at| now.saturating_sub(at) >= grace_ms)
    }

    pub fn hidden(&self) -> bool {
        self.hidden
    }

    pub fn rename(&self, name: Option<String>) {
        let name = own_name(name, &self.command);
        let now = now_ms();
        self.state
            .locked()
            .log(now, "rename", json!({"name": name}));
        *self.name.locked() = name;
        // The queue carries names too.
        self.changed.notify_one();
    }

    /// A client attached: whatever it is showing is now seen.
    pub fn attach(self: &Arc<Self>) {
        let now = now_ms();
        let mut state = self.state.locked();
        let clients = self.clients.fetch_add(1, Ordering::Relaxed) + 1;
        state.log(now, "attach", json!({"clients": clients}));
        if state.tracker.seen() {
            let seq = state.tracker.status().seq;
            state.log(now, "seen", json!({"seq": seq}));
            self.changed.notify_one();
        }
    }

    /// Shows the session as blocked with `summary` if its agent is sitting idle
    /// (`Idle` or `ReviewReady`), for news that arrives after its last stop, such as
    /// its pull request's CI going red (backlog #67). A session at work, waiting on
    /// the human, or blocked on something else keeps what it shows; one still
    /// showing an earlier flag of this kind takes the new reason (#69). Says
    /// the transition it raised, when it changed.
    pub fn flag_blocked(self: &Arc<Self>, summary: &str) -> Option<u64> {
        self.raise_flag(summary, None)
    }

    /// `flag_blocked` over the pull request at `url`: it goes once that has nothing
    /// left to fix (`unblock_pr`).
    pub fn flag_pr(self: &Arc<Self>, url: &str, summary: &str) -> Option<u64> {
        self.raise_flag(summary, Some(url))
    }

    fn raise_flag(self: &Arc<Self>, summary: &str, pr: Option<&str>) -> Option<u64> {
        let now = now_ms();
        let mut state = self.state.locked();
        let status = state.tracker.status().clone();
        let idle = matches!(status.state, AgentState::Idle | AgentState::ReviewReady);
        // Still showing the poll's own flag (nobody has prompted it since), now
        // with another reason: CI went green and main moved, say. Not one it has
        // shown already, which another pull request's flag then replaced.
        let reflag = status.state == AgentState::Blocked
            && status.summary.is_some()
            && status.summary == state.flagged
            && state.flagged.as_deref() != Some(summary)
            && pr.is_none_or(|url| state.pr_flags.get(url).is_none_or(|s| s != summary));
        if state.exited.is_some() || !(idle || reflag) {
            // Raised by an image that didn't say over which pull request.
            if status.state == AgentState::Blocked
                && state.blocked_pr.is_none()
                && state.flagged.as_deref() == Some(summary)
                && status.summary == state.flagged
            {
                state.blocked_pr = pr.map(|url| (url.to_owned(), status.seq));
            }
            return None;
        }
        let failed = AgentEvent::TurnFailed {
            summary: summary.to_owned(),
        };
        state.log(now, "flag", json!({"summary": summary}));
        if !state.tracker.apply(&failed, now, self.watching()) {
            return None;
        }
        state.flagged = Some(summary.to_owned());
        // A new reason on a flag keeps how it rested before the first.
        if idle {
            state.unflagged = Some(status);
            state.pr_flags.clear();
        }
        if let Some(url) = pr {
            state.pr_flags.insert(url.to_owned(), summary.to_owned());
        }
        let seq = state.tracker.status().seq;
        state.blocked_pr = pr.map(|url| (url.to_owned(), seq));
        self.after_change(&mut state, now);
        Some(state.tracker.status().seq)
    }

    /// Takes back the flag raised at `seq`, its reason gone: the session rests as
    /// it did before (backlog #619). Nothing when it has moved on or shows
    /// another flag since. Returns whether it did.
    pub fn unflag(&self, seq: u64) -> bool {
        let now = now_ms();
        let mut state = self.state.locked();
        let status = state.tracker.status();
        let shows = state.exited.is_none()
            && status.seq == seq
            && status.state == AgentState::Blocked
            && status.summary == state.flagged;
        shows && self.rest_again(&mut state, now)
    }

    /// The pull request the session is still blocked over, by the PR poll's flag or
    /// a stop `ci-fix` gave up on.
    pub fn blocked_pr(&self) -> Option<String> {
        blocked_pr(&self.state.locked()).map(str::to_owned)
    }

    /// The pull request at `url` has nothing left to fix: a session still blocked
    /// over it rests as it did before (backlog #692). Returns whether it did.
    pub fn unblock_pr(&self, url: &str) -> bool {
        let now = now_ms();
        let mut state = self.state.locked();
        // Red again later, it's news again.
        state.pr_flags.remove(url);
        blocked_pr(&state) == Some(url) && self.rest_again(&mut state, now)
    }

    /// Back to how the session rested before it was blocked.
    fn rest_again(&self, state: &mut State, now: u64) -> bool {
        let Some(was) = state.unflagged.take() else {
            return false;
        };
        if !state.tracker.unblock(&was, now) {
            return false;
        }
        state.flagged = None;
        state.blocked_pr = None;
        state.pr_flags.clear();
        // Not `after_change`: this is the rest it already reported, not a new one.
        let status = state.tracker.status().clone();
        state.log(now, "state", json!({"status": status}));
        self.changed.notify_one();
        true
    }

    /// The flag the session still shows, with the transition that raised it: the
    /// PR poll's own, and nobody has prompted the session since.
    pub fn flag(&self) -> Option<(u64, String)> {
        let state = self.state.locked();
        let status = state.tracker.status();
        let shows = state.exited.is_none()
            && status.state == AgentState::Blocked
            && status.summary.is_some()
            && status.summary == state.flagged;
        shows.then(|| (status.seq, status.summary.clone().unwrap_or_default()))
    }

    /// How many times a client has typed here.
    pub fn keys(&self) -> u64 {
        self.state.locked().keys
    }

    /// Prompts the agent has reported since the session started, before a restart
    /// of the daemon included.
    pub fn prompts(&self) -> u64 {
        self.state.locked().prompts
    }

    /// Counts a restored session's prompts on from `n`.
    pub fn set_prompts(&self, n: u64) {
        self.state.locked().prompts = n;
    }

    /// Whether an agent typed in the session's last prompt (`valk send`), so
    /// the exchange it ends isn't the user's (backlog #549).
    pub fn last_prompt_sent(&self) -> bool {
        self.state.locked().last_prompt_sent
    }

    /// The first prompt the user typed after prompt `n` (counted as
    /// [`Self::prompts`] counts), quoted, while it's among the last few.
    pub fn typed_after(&self, n: u64) -> Option<String> {
        self.state
            .locked()
            .said
            .iter()
            .find(|(k, _)| *k > n)
            .map(|(_, q)| q.clone())
    }

    /// Whether the agent is sitting between turns: idle, finished, or showing a
    /// flag, not working or waiting on the human.
    pub fn resting(&self) -> bool {
        rests(&self.state.locked())
    }

    /// Types `text` into the agent as a prompt and submits it: pasted whole when
    /// the program takes bracketed paste (else on one line), then Enter after a
    /// moment, so the agent reads the paste as typed text and not as the submit.
    ///
    /// An Enter can still be lost, so if no turn begins it's pressed again, up to
    /// [`ENTERS`] times: only while the agent sits at its input box, and never once
    /// someone has typed there. `Session::went` says how it ended.
    pub fn prompt(self: &Arc<Self>, text: &str) -> Typed {
        self.type_prompt(self.state.locked(), text, false)
    }

    /// `prompt`, only where nothing is written in the input box (backlog #734):
    /// `None` where something is, or its screen can't say. Should someone start
    /// typing before its Enter, that isn't pressed.
    pub fn prompt_if_empty(self: &Arc<Self>, text: &str) -> Option<Typed> {
        let state = self.state.locked();
        self.nothing_written(&state)
            .then(|| self.type_prompt(state, text, true))
    }

    /// Whether the agent rests at an input box seen to be empty.
    pub fn box_empty(&self) -> bool {
        self.nothing_written(&self.state.locked())
    }

    /// Whether something is seen to be written in the input box it rests at.
    pub fn box_written(&self) -> bool {
        let state = self.state.locked();
        let rows = state.screen.snapshot().rows;
        self.at_input_box(&state) && self.agent(&state).box_empty(&rows) == Some(false)
    }

    fn nothing_written(&self, state: &State) -> bool {
        // What was typed just now may not be on the screen yet.
        let typed = now_ms().saturating_sub(self.last_input_ms.load(Ordering::Relaxed));
        let rows = || state.screen.snapshot().rows;
        typed >= ECHOED_MS
            && self.at_input_box(state)
            && self.agent(state).box_empty(&rows()) == Some(true)
    }

    /// `prompt`, for a client: an agent's (`by`), or the user's.
    pub fn prompt_from(self: &Arc<Self>, text: &str, by: Option<&str>) -> Typed {
        let mut state = self.state.locked();
        state.sent_by = by.map(str::to_owned);
        self.last_input_ms.store(now_ms(), Ordering::Relaxed);
        self.type_prompt(state, text, false)
    }

    /// `alone`: no Enter once anything else was typed after it.
    fn type_prompt(
        self: &Arc<Self>,
        state: MutexGuard<'_, State>,
        text: &str,
        alone: bool,
    ) -> Typed {
        let bracketed = state.screen.snapshot().modes.bracketed_paste;
        let paste = if bracketed {
            format!("\x1b[200~{text}\x1b[201~")
        } else {
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        self.write_input(paste.into_bytes());
        let (turns, keys) = (state.turns, state.keys);
        let last = self.last_input_ms.load(Ordering::Relaxed);
        let busy = matches!(
            state.tracker.status().state,
            AgentState::Working | AgentState::Stale
        );
        drop(state);
        let (tx, sent) = watch::channel(None);
        let session = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(ENTER_AFTER);
            // Held over the Enter: a key can't come between look and press.
            let state = session.state.locked();
            if alone
                && (state.keys != keys || session.last_input_ms.load(Ordering::Relaxed) != last)
            {
                drop(state);
                let _ = tx.send(Some(PromptSent::Unsent));
                return;
            }
            session.write_input(b"\r".to_vec());
            drop(state);
            let how = match busy {
                true => PromptSent::Queued,
                false => session.see_it_begin(turns, keys),
            };
            let _ = tx.send(Some(how));
        });
        Typed { turns, sent }
    }

    /// Waits for a prompt's turn to begin, pressing Enter again while it hasn't.
    fn see_it_begin(&self, turns: u64, keys: u64) -> PromptSent {
        for tries in 0..=ENTERS {
            let from = Instant::now();
            while from.elapsed() < ENTER_AGAIN {
                std::thread::sleep(Duration::from_millis(50));
                let state = self.state.locked();
                let status = state.tracker.status();
                // An agent without hooks reports no prompt: its screen says it's busy.
                let busy = !status.hooked && status.state == AgentState::Working;
                if state.turns > turns || busy {
                    return PromptSent::Began;
                }
                if state.exited.is_some() {
                    return PromptSent::Unsent;
                }
            }
            // Under the lock `typed` takes: a key can't come between look and press.
            let mut state = self.state.locked();
            if tries < ENTERS && state.keys == keys && self.at_input_box(&state) {
                state.log(now_ms(), "enter_again", json!({"try": tries + 1}));
                self.write_input(b"\r".to_vec());
            }
        }
        self.state.locked().log(now_ms(), "unsent", json!({}));
        tracing::warn!(session = self.id, "a prompt was typed but no turn began");
        PromptSent::Unsent
    }

    /// Whether the agent rests at its input box, as its screen reads right now: a
    /// dialog no hook told of, or a screen its adapter can't read, is not it.
    fn at_input_box(&self, state: &State) -> bool {
        let screen = || self.agent(state).scan(&state.screen.unwrapped_text());
        rests(state)
            && !state.guard.on_screen(state.tracker.status().state)
            && matches!(screen(), Some(Screen::Idle | Screen::Background))
    }

    /// How a prompt typed here went; `None` while that's still open. One given up
    /// on has begun after all once a later turn does: it was still in the box.
    pub fn went(&self, typed: &Typed) -> Option<PromptSent> {
        if self.state.locked().turns > typed.turns {
            return Some(PromptSent::Began);
        }
        *typed.sent.borrow()
    }

    /// Writes into the event log that a conflict with another live agent is
    /// over (backlog #349).
    pub fn log_untangled(&self, fields: Value) {
        self.state.locked().log(now_ms(), "untangled", fields);
    }

    /// Writes a supervisor step into the session's event log.
    pub fn log_step(&self, fields: Value) {
        self.state.locked().log(now_ms(), "supervisor", fields);
    }

    pub fn detach(&self) {
        let now = now_ms();
        let mut state = self.state.locked();
        let clients = self.clients.fetch_sub(1, Ordering::Relaxed) - 1;
        state.log(now, "detach", json!({"clients": clients}));
    }

    pub fn mark_seen(self: &Arc<Self>, seq: u64) {
        let now = now_ms();
        let mut state = self.state.locked();
        if state.tracker.mark_seen(seq) {
            state.log(now, "seen", json!({"seq": seq}));
            self.changed.notify_one();
        }
    }

    /// Files an unattended run's report once it has ended (backlog #450): its
    /// first turn end, question, error or exit. Once per run.
    fn settle_run(&self, state: &mut State, now: u64) {
        let Some(run) = &self.unattended else {
            return;
        };
        if state.run.reported {
            return;
        }
        if state.tracker.status().state == AgentState::Working {
            state.run.turned = true;
        }
        let State {
            tracker,
            exited,
            run: progress,
            screen,
            ..
        } = &*state;
        let Some(ending) = crate::reports::ending(tracker.status(), *exited, progress, || {
            screen_tail(&screen.text())
        }) else {
            return;
        };
        // An agent's run that never reached its model server says so (#454);
        // a plain command's output is its own.
        let agent = self.adapter.name() != "generic";
        let ending = if agent {
            crate::reports::unreachable(ending, &state.run, &run.job, &self.command)
        } else {
            ending
        };
        state.run.reported = true;
        // A quiet job's run with nothing to say files nothing and pushes
        // nothing; its job's history marks it quiet (#514).
        if run.quiet && crate::reports::says_nothing(&ending, &state.run, agent) {
            state.run.quiet = true;
            state.log(now, "report", json!({"quiet": true}));
            return;
        }
        let report = self.reports.file(
            (self.id, self.created_unix),
            self.cwd.clone(),
            self.adapter.name(),
            run,
            ending,
            now,
        );
        state.log(
            now,
            "report",
            json!({"id": report.id, "ok": report.ok, "why": report.why}),
        );
    }

    fn after_change(self: &Arc<Self>, state: &mut State, now: u64) {
        let status = state.tracker.status().clone();
        state.log(now, "state", json!({"status": status}));
        self.changed.notify_one();
        self.settle_run(state, now);
        if status.state == AgentState::ReviewReady && !status.seen {
            let session = self.clone();
            std::thread::spawn(move || {
                let cwd = session.live_cwd(&session.state.locked());
                let Some(stat) = diff_stat(&cwd) else {
                    return;
                };
                let mut state = session.state.locked();
                if state.tracker.annotate(status.seq, &stat) {
                    let status = state.tracker.status().clone();
                    state.log(now_ms(), "state", json!({"status": status}));
                    session.changed.notify_one();
                }
            });
        }
    }

    /// Subscribe to diffs and get the snapshot they apply on top of, plus the `Exited`
    /// message if the program already ended (its broadcast predates this subscriber).
    pub fn subscribe(&self) -> (Feed, ServerMsg, Option<ServerMsg>, Vec<ServerMsg>) {
        let state = self.state.locked();
        let rx = self.feed.subscribe();
        let snapshot = ServerMsg::Screen {
            session: self.id,
            update: state.screen.snapshot(),
        };
        let exited = state.exited.map(|code| ServerMsg::Exited {
            session: self.id,
            code,
        });
        // The images a new client's terminal has not seen: shared under the lock,
        // copied into messages after it.
        let kept = state.graphics.replay();
        drop(state);
        let graphics = kept
            .into_iter()
            .map(|cmd| ServerMsg::Graphics {
                session: self.id,
                x: cmd.x,
                y: cmd.y,
                data: cmd.data.to_string(),
            })
            .collect();
        (rx, snapshot, exited, graphics)
    }

    /// Never blocks: input is queued for the writer thread.
    pub fn write_input(&self, data: Vec<u8>) {
        self.input.push(data);
    }

    /// Input a client typed (not the terminal's own replies to queries): an
    /// agent's (`by`, as `valk send` from its process), or the user's.
    pub fn typed(&self, data: Vec<u8>, by: Option<&str>) {
        let mut state = self.state.locked();
        if let Some(agent) = by {
            state.sent_by = Some(agent.to_owned());
        } else if !focus_report(&data) {
            state.sent_by = None;
        }
        if !focus_report(&data) {
            state.keys += 1;
        }
        drop(state);
        self.last_input_ms.store(now_ms(), Ordering::Relaxed);
        self.write_input(data);
    }

    pub fn resize(&self, size: Size) {
        let size = size.clamped();
        let mut state = self.state.locked();
        if state.screen.size() == size {
            return;
        }
        state.screen.resize(size);
        state.log(now_ms(), "resize", json!({"size": size}));
        if let Err(e) = self.pty.resize(size, state.screen.cell_pixels()) {
            tracing::warn!(session = self.id, "pty resize failed: {e}");
        }
        if let Some(update) = state.screen.take_diff() {
            let _ = self.feed.send(Arc::new(ServerMsg::Screen {
                session: self.id,
                update,
            }));
        }
    }

    /// Closes the session: ends its program, and logs that it was closed, since the
    /// exit that follows can look like a crash (a program that dies of the hangup
    /// is reported as exit code 1, backlog #777). Returns at once.
    pub fn kill(self: &Arc<Self>) {
        {
            let mut state = self.state.locked();
            if state.exited.is_none() {
                state.log(now_ms(), "close", json!({}));
            }
        }
        self.hang_up();
    }

    /// SIGHUP the program's whole process group (it is a session leader, so this
    /// includes background jobs), then SIGKILL after a grace period. Returns at once.
    #[cfg(unix)]
    fn hang_up(self: &Arc<Self>) {
        let Some(pid) = self.pid else { return };
        if !self.signal_group(pid, libc::SIGHUP) {
            return;
        }
        let session = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(KILL_GRACE);
            session.signal_group(pid, libc::SIGKILL);
        });
    }

    /// Signals only while the leader is unreaped, so a recycled pgid is never hit.
    /// Returns whether a signal was sent.
    #[cfg(unix)]
    fn signal_group(&self, pid: u32, sig: libc::c_int) -> bool {
        let state = self.state.locked();
        if state.exited.is_some() {
            return false;
        }
        // SAFETY: plain syscall; the group exists because its leader is not yet reaped.
        unsafe { libc::killpg(pid as libc::pid_t, sig) == 0 }
    }

    /// Ends the program's job: it and everything it started. Windows has no
    /// hangup to send first.
    #[cfg(windows)]
    fn hang_up(self: &Arc<Self>) {
        if !self.exited() {
            self.pty.kill();
        }
    }

    pub fn text(&self) -> String {
        self.state.locked().screen.text()
    }

    /// The attached client's cell size in pixels: answers for image programs, and the
    /// PTY's pixel size.
    pub fn set_cell_pixels(&self, cell: (u16, u16)) {
        let mut state = self.state.locked();
        if state.screen.cell_pixels() == cell {
            return;
        }
        state.screen.set_cell_pixels(cell);
        let size = state.screen.size();
        if let Err(e) = self.pty.resize(size, cell) {
            tracing::warn!(session = self.id, "pty resize failed: {e}");
        }
    }

    /// Whether programs in this session are told their terminal draws images.
    pub fn set_draws(&self, draws: bool) {
        self.state.locked().screen.set_draws(draws);
    }

    /// The colors programs in this session are told their terminal has.
    pub fn set_colors(&self, colors: Option<valkyrie_proto::TermColors>) {
        self.state.locked().screen.set_colors(colors);
    }

    /// Starts the restore list off with the conversation a restored agent resumes, so
    /// it is kept even if the daemon stops before the agent's first hook.
    pub fn set_conversation(&self, id: Option<String>) {
        let mut state = self.state.locked();
        if let Some(id) = &id {
            state.log(now_ms(), "conversation", json!({"id": id}));
        }
        state.conversation = id;
    }

    /// The account a chat started on (backlog #452): its env file's path or
    /// inherit, what a restore checks against the settings then.
    /// Logged too, so a resume from the history checks the same (backlog #498).
    pub fn set_account(&self, account: JobEnv) {
        let mut state = self.state.locked();
        state.log(now_ms(), "account", json!({ "env": account }));
        state.account = Some(account);
    }

    /// When this session was last in use (backlog #498): its turn's end or
    /// the last key typed into it, whichever is later. Output isn't use: an
    /// agent's screen can redraw while nobody is there.
    pub fn quiet_since(&self) -> u64 {
        let input = self.last_input_ms.load(Ordering::Relaxed);
        let since = self.state.locked().tracker.status().since_ms;
        input.max(since)
    }

    /// Writes into the event log that the chat was ended after idling
    /// (backlog #498), and whether its last reply was still unread.
    pub fn log_idled(&self, unread: bool) {
        self.state
            .locked()
            .log(now_ms(), "idled", json!({ "unread": unread }));
    }

    /// The account a chat started on (backlog #452), if it says.
    pub fn account(&self) -> Option<JobEnv> {
        self.state.locked().account.clone()
    }

    /// The command it started with.
    pub fn command(&self) -> &[String] {
        &self.command
    }

    /// Records a move out of this chat (backlog #497), in its event log too.
    pub fn add_moved(&self, moved: Moved) {
        let mut state = self.state.locked();
        state.log(
            now_ms(),
            "moved",
            json!({"session": moved.session, "cwd": moved.cwd}),
        );
        state.moved_to.push(moved);
        drop(state);
        self.changed.notify_one();
    }

    /// Names its agent's transcript, as a hook would.
    #[cfg(all(test, unix))]
    pub fn set_chat_path(&self, path: PathBuf) {
        self.state.locked().chat = Some(path);
    }

    /// The chat it was moved out of (backlog #497), if it was.
    pub fn origin(&self) -> Option<Origin> {
        self.state.locked().origin.clone()
    }

    /// Points it at the chat it came from, as that chat runs now (backlog
    /// #505: a resume brings the chat back under a new id).
    pub fn set_origin(&self, origin: Origin) {
        self.state.locked().origin = Some(origin);
        self.changed.notify_one();
    }

    /// The links a restore brought back, renumbered (backlog #497).
    pub fn relink(&self, origin: Option<Origin>, moved_to: Vec<Moved>) {
        let mut state = self.state.locked();
        state.origin = origin;
        state.moved_to = moved_to;
    }

    /// The agent's own conversation id, once a hook named it.
    pub fn conversation(&self) -> Option<String> {
        self.state.locked().conversation.clone()
    }

    pub fn activity(&self) -> crate::activity::Activity {
        self.state.locked().activity.clone()
    }

    /// How many tool calls failed since the last retro (see `Activity::failures`).
    pub fn failures(&self) -> u32 {
        self.state.locked().activity.failures()
    }

    pub fn take_failures(&self) -> u32 {
        self.state.locked().activity.take_failures()
    }

    /// See `Activity::arm`.
    pub fn arm_retro(&self) {
        self.state.locked().activity.arm()
    }

    /// See `Activity::adopt`.
    pub fn adopt_into_item(&self, item: u32) {
        self.state.locked().activity.adopt(item)
    }

    /// See `Activity::take_adopted`.
    pub fn take_adopted(&self) -> Option<u32> {
        self.state.locked().activity.take_adopted()
    }

    /// See `Activity::accepted`.
    pub fn filed_accepted(&self, item: u32) {
        self.state.locked().activity.accepted(item)
    }

    /// See `Activity::take_accepted`.
    pub fn take_accepted(&self) -> Vec<u32> {
        self.state.locked().activity.take_accepted()
    }

    /// See `Activity::commented`.
    pub fn doc_commented(&self, doc: u32, comment: u32) {
        self.state.locked().activity.commented(doc, comment)
    }

    /// See `Activity::take_comments`.
    pub fn take_comments(&self) -> Vec<(u32, u32)> {
        self.state.locked().activity.take_comments()
    }

    /// Keeps the next piece its merged wrap-up named, for the user's reply
    /// (backlog #363).
    pub fn name_next(&self, named: crate::chain::Named) {
        self.state.locked().chain_named = Some(named);
    }

    /// The next piece its merged wrap-up named, taken: the user went on to it
    /// from its close-out (backlog #362).
    pub fn take_named(&self) -> Option<crate::chain::Named> {
        self.state.locked().chain_named.take()
    }

    /// See `Activity::merged`.
    pub fn merged_news(&self, line: String) {
        self.state.locked().activity.merged(line)
    }

    /// See `Activity::take_merged`.
    pub fn take_merged(&self) -> Vec<String> {
        self.state.locked().activity.take_merged()
    }

    /// Writes into the event log that the agent was told its PR merged, typed
    /// or saved for its next prompt (backlog #121).
    pub fn log_merged(&self, pr: &str, typed: bool) {
        self.state
            .locked()
            .log(now_ms(), "merged", json!({"pr": pr, "typed": typed}));
    }

    /// Starts a second look, if one may start now: its run number.
    pub fn ghost_start(&self) -> Option<u64> {
        let now = now_ms();
        let mut state = self.state.locked();
        let run = state.ghost.start(now)?;
        state.log(now, "ghost", json!({"run": run, "started": true}));
        self.changed.notify_one();
        Some(run)
    }

    /// A second look came back with `suggestion`, or with nothing.
    pub fn ghost_ready(
        &self,
        run: u64,
        moment: &valkyrie_context::ghost::Moment,
        model: &str,
        suggestion: Option<&str>,
    ) {
        let mut state = self.state.locked();
        state.ghost.ready(run, moment, model, suggestion);
        state.log(
            now_ms(),
            "ghost",
            json!({"run": run, "model": model, "suggestion": suggestion}),
        );
        self.changed.notify_one();
    }

    /// Its agent is to be told a peer's fix for `signature` (backlog #353), and
    /// not again: false when another lookup already told it.
    pub fn fix_told(&self, signature: u64, found: &valkyrie_context::served::Found) -> bool {
        let mut state = self.state.locked();
        if !state.told_fixes.insert(signature) {
            return false;
        }
        let valkyrie_context::served::Found::Transcript { path, line, call } = found;
        let found = json!({"transcript": path, "line": line, "call": call});
        state.log(
            now_ms(),
            "peer_fix",
            json!({"sig": valkyrie_context::retro::sig(signature), "found": found}),
        );
        true
    }

    /// Whether its agent was told a peer's fix for `signature` already.
    pub fn fix_was_told(&self, signature: u64) -> bool {
        self.state.locked().told_fixes.contains(&signature)
    }

    /// Its agent was handed the second look on a prompt.
    pub fn ghost_delivered(&self) {
        let mut state = self.state.locked();
        state.ghost.delivered();
        state.log(now_ms(), "ghost", json!({"delivered": "prompt"}));
    }

    /// The name the user gave it, if they did.
    pub fn own_name(&self) -> Option<String> {
        self.name.locked().clone()
    }

    /// Whether `text` is news to this session's agent (see `Activity::tell`).
    pub fn tell(&self, text: &str) -> bool {
        self.state.locked().activity.tell(text)
    }

    /// Marks this session as an agent's doing; it stays marked.
    pub fn driven_by(&self, agent: &str) {
        let mut state = self.state.locked();
        if state.driven_by.is_none() {
            state.driven_by = Some(agent.to_owned());
        }
    }

    /// Names the session whose agent started this one (backlog #668), as it runs now.
    pub fn set_started_by(&self, by: SessionId) {
        self.state.locked().started_by = Some(by);
        self.changed.notify_one();
    }

    /// Whether the session shows a merge guard confirm (ADR-0015 §1), which only the
    /// user may answer.
    pub fn at_guard_confirm(&self) -> bool {
        let state = self.state.locked();
        state.guard.on_screen(state.tracker.status().state)
    }

    /// Notes typing an agent sent that was dropped, and why.
    pub fn log_refused_input(&self, agent: &str) {
        self.state.locked().log(
            now_ms(),
            "input_refused",
            json!({"agent": agent, "reason": "merge guard confirm"}),
        );
    }

    /// Notes typing the supervisor session sent that was dropped, and why.
    pub fn log_refused_supervisor(&self, why: &str) {
        self.state.locked().log(
            now_ms(),
            "input_refused",
            json!({"agent": "supervisor", "reason": why}),
        );
    }

    /// Notes a prompt the supervisor session typed in.
    pub fn log_supervisor_prompt(&self, text: &str) {
        self.state.locked().log(
            now_ms(),
            "supervisor",
            json!({"trigger": "supervisor-session", "action": "prompt", "text": text}),
        );
    }

    /// Whether an agent started this session or typed into it.
    pub fn driven(&self) -> bool {
        self.state.locked().driven_by.is_some()
    }

    /// The agent behind this session: the one it runs (following the foreground),
    /// else one that started it or typed into it. `None`: a human's.
    pub fn agent_behind(&self) -> Option<String> {
        let state = self.state.locked();
        let running = &state.tracker.status().agent;
        if running != "generic" {
            return Some(running.clone());
        }
        state.driven_by.clone()
    }

    /// Whether an agent runs here itself, by its hooks or in the foreground. What
    /// the daemon types on its own goes only to these: [`Self::agent_behind`] also
    /// counts a shell, an editor or a TUI that an agent opened or typed into,
    /// where a prompt lands as keystrokes (backlog #645).
    pub fn runs_agent(&self) -> bool {
        let state = self.state.locked();
        let status = state.tracker.status();
        status.hooked || status.agent != "generic"
    }

    /// Makes a test's stand-in program one an agent runs in, at rest.
    #[cfg(all(test, unix))]
    pub fn as_agent(self: &Arc<Self>, agent: &str) {
        self.driven_by(agent);
        self.hook(agent, 1, json!({"hook_event_name": "SessionStart"}));
        assert!(self.runs_agent() && self.resting());
    }

    /// Whether this is a bare shell left at its prompt, unused since `quiet_ms`
    /// before `now`: what's left in a tab when its agent was stopped with Ctrl+C,
    /// so closing it loses nothing (backlog #235). A shell running a command has
    /// handed that command the terminal's foreground; one started with `-c`, or
    /// anything that isn't a shell, never counts. Unix only: Windows has no
    /// foreground group to tell a prompt from a running command.
    pub fn idle_shell(&self, now: u64, quiet_ms: u64) -> bool {
        #[cfg(unix)]
        {
            let Some(pid) = self.pid else {
                return false;
            };
            if self.exited() || self.agent_behind().is_some() || !bare_shell(&self.command) {
                return false;
            }
            let input = self.last_input_ms.load(Ordering::Relaxed);
            let output = self.state.locked().last_output_ms;
            if now.saturating_sub(input.max(output)) < quiet_ms {
                return false;
            }
            // Nothing of its own left: no job stopped with Ctrl+Z, none in the
            // background, nothing it `exec`ed into.
            self.pty.foreground() == Some(pid as i32) && !has_children(pid)
        }
        #[cfg(not(unix))]
        {
            let _ = (now, quiet_ms);
            false
        }
    }

    /// The PTY's terminal device (`foreground::dev_key`), the controlling terminal of
    /// whatever runs in it. Windows has no such thing.
    #[cfg(windows)]
    pub fn tty(&self) -> Option<u64> {
        None
    }

    /// The PTY's terminal device (`foreground::dev_key`), the controlling terminal of
    /// whatever runs in it.
    #[cfg(unix)]
    pub fn tty(&self) -> Option<u64> {
        use std::os::unix::fs::MetadataExt;
        let mut name = [0 as libc::c_char; 128];
        #[cfg(target_os = "linux")]
        // SAFETY: the buffer is valid for its length; ptsname_r NUL-terminates.
        let ok = unsafe { libc::ptsname_r(self.pty_fd(), name.as_mut_ptr(), name.len()) } == 0;
        #[cfg(not(target_os = "linux"))]
        // SAFETY: TIOCPTYGNAME writes at most 128 bytes, NUL-terminated.
        let ok =
            unsafe { libc::ioctl(self.pty_fd(), libc::TIOCPTYGNAME as _, name.as_mut_ptr()) } == 0;
        if !ok {
            return None;
        }
        // SAFETY: NUL-terminated above.
        let path = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) };
        let rdev = std::fs::metadata(path.to_str().ok()?).ok()?.rdev() as libc::dev_t;
        Some(crate::foreground::dev_key(
            libc::major(rdev) as u32,
            libc::minor(rdev) as u32,
        ))
    }

    /// This session's line in the restore list (DESIGN §8.3): while it runs, and for
    /// `grace_ms` after it exits. A reboot ends every program at once, and the daemon
    /// may reap some before it dies itself; an exit seen that late must not drop them.
    pub fn restore_entry(&self, now: u64, grace_ms: u64) -> Option<RestoreEntry> {
        if self.hidden {
            return None;
        }
        let state = self.state.locked();
        if state
            .exited_ms
            .is_some_and(|at| now.saturating_sub(at) >= grace_ms)
        {
            return None;
        }
        Some(RestoreEntry {
            name: self.saved_name(),
            command: self.command.clone(),
            // A shell comes back where it was, not where it started.
            cwd: self.live_cwd(&state),
            conversation: state.conversation.clone(),
            topic: state.topic.clone(),
            supervisor: self.is_supervisor(),
            board: self.board(),
            profile: self.profile,
            unattended: self.unattended.clone(),
            kind: self.kind,
            account: state.account.clone(),
            id: Some(self.id),
            boot: None,
            prompts: state.prompts,
            origin: state.origin.clone(),
            moved_to: state.moved_to.clone(),
            started_by: state.started_by,
        })
    }

    pub fn scrollback(&self, anchor: ScrollAnchor) -> Reply {
        let (from_top, history, rows) = self.state.locked().screen.scrollback(anchor);
        Reply::Scrollback {
            from_top,
            history,
            rows,
        }
    }

    /// An unattended run (backlog #450): never in the queue, the moves or the
    /// tray; its end files a report.
    pub fn unattended(&self) -> bool {
        self.unattended.is_some()
    }

    /// A chat (backlog #452): in the queue only with a question, never in the
    /// moves.
    pub fn is_chat(&self) -> bool {
        self.kind.is_chat()
    }

    pub fn info(&self) -> SessionInfo {
        let state = self.state.locked();
        SessionInfo {
            id: self.id,
            name: self.display_name(&state),
            auto_name: self.name.locked().is_none() && state.topic.is_some(),
            command: self.command.clone(),
            cwd: self.live_cwd(&state),
            pid: self.pid,
            created_unix: self.created_unix,
            title: state.screen.title().map(str::to_owned),
            clients: self.clients.load(Ordering::Relaxed),
            exited: state.exited,
            status: state.tracker.status().clone(),
            last_input_ms: self.last_input_ms.load(Ordering::Relaxed),
            chat: state.chat.clone(),
            overlap: state.overlap.clone(),
            report: live_report(&state.report, now_ms()),
            ghost: state.ghost.line(),
            wrap: state.wrap.clone(),
            work: state.work.clone(),
            goal: state.goal.clone(),
            supervisor: self.is_supervisor(),
            board: self.board(),
            profile: self.profile,
            unattended: self.unattended.clone(),
            kind: self.kind,
            origin: state.origin.clone(),
            moved_to: state.moved_to.clone(),
            started_by: state.started_by,
            stand: None,
            shown: state.shown,
            merge_confirm: Some(state.guard.on_screen(state.tracker.status().state)),
        }
    }

    /// Why its work would be left partway if it ended here, or was as it ended
    /// (backlog #698): what Flow calls stopped while it runs, or a turn cut short.
    pub fn partway(&self) -> Option<String> {
        let state = self.state.locked();
        let left = state.tracker.left();
        if left.agent == "generic" && !left.hooked {
            return None;
        }
        match left.state {
            AgentState::Interrupted => Some("interrupted".into()),
            AgentState::Working | AgentState::Stale | AgentState::NeedsInput => {
                Some("closed mid-turn".into())
            }
            AgentState::Paused => Some("closed at a rate limit".into()),
            AgentState::Blocked => Some(left.summary.clone().unwrap_or_else(|| "blocked".into())),
            AgentState::ReviewReady
            | AgentState::Idle
            | AgentState::Exited
            | AgentState::Unknown => {
                let work = state.work.as_ref()?;
                match (work.side?, state.facts.work.as_deref()) {
                    (WorkSide::Stalled, _) => {
                        Some(work.line.trim_start_matches("stalled: ").to_owned())
                    }
                    // The question it ended on is what its row said; with the
                    // session gone, what's left behind is.
                    (WorkSide::AskedYou, Some("uncommitted")) => Some("uncommitted changes".into()),
                    (WorkSide::AskedYou, Some("unpushed")) => Some("commits not pushed".into()),
                    _ => None,
                }
            }
        }
    }

    /// Whether this is the first time its end is noted.
    pub fn note_end(&self) -> bool {
        !self.end_noted.swap(true, Ordering::Relaxed)
    }

    /// Marks it the supervisor session; it stays marked.
    pub fn make_supervisor(&self) {
        self.supervisor.store(true, Ordering::Relaxed);
    }

    /// Whether it's the supervisor session.
    pub fn is_supervisor(&self) -> bool {
        self.supervisor.load(Ordering::Relaxed)
    }

    /// Since when it's been on the board (backlog #378), if it is.
    pub fn board(&self) -> Option<u64> {
        Some(self.board.load(Ordering::Relaxed)).filter(|&at| at > 0)
    }

    /// Puts it on the board as of `at` (ms since the epoch), or takes it off.
    pub fn set_board(&self, at: Option<u64>) {
        self.board.store(at.unwrap_or(0), Ordering::Relaxed);
        self.changed.notify_one();
    }

    /// Publishes a short status on the session (`valk status`), replacing any it
    /// had; `None` or blank text clears it. It lasts `ttl_secs`, 0 for good.
    pub fn report(&self, text: Option<String>, ttl_secs: u64) {
        let now = now_ms();
        let report = text.and_then(|t| clean_report(&t)).map(|text| {
            let expires = match ttl_secs {
                0 => u64::MAX,
                secs => now.saturating_add(secs.saturating_mul(1000)),
            };
            (text, expires)
        });
        let mut state = self.state.locked();
        // A test runner may count up once a second: only a new text is logged.
        let text = report.as_ref().map(|r| &r.0);
        if live_report(&state.report, now).as_ref() != text {
            state.log(now, "report", json!({"text": text, "ttl_secs": ttl_secs}));
        }
        state.report = report;
        drop(state);
        // The queue carries it too.
        self.changed.notify_one();
    }

    /// Its agent showed a picture, the newest of them `id`: open lists ask again.
    pub fn set_shown(&self, id: u32) {
        self.state.locked().shown = Some(id);
        self.changed.notify_one();
    }

    /// Takes its agent's wrap-up (`valk wrap`), cleaned, stamped `now` and logged,
    /// replacing any it had; `None`, or one with nothing in it, takes it down.
    pub fn set_wrap(&self, wrap: Option<valkyrie_proto::Wrap>) {
        let now = now_ms();
        let wrap = wrap.map(|w| clean_wrap(w, now)).filter(|w| !w.is_empty());
        let mut state = self.state.locked();
        state.log(now, "wrap", json!({ "wrap": wrap }));
        state.wrap = wrap;
        drop(state);
        self.changed.notify_one();
    }

    /// What its current turn has done so far, for the Stop hook's wrap-up nudge
    /// (backlog #357): a wrap-up written since the turn's prompt, work done, and
    /// whether it waits on a permission.
    pub fn turn(&self) -> valkyrie_context::lifecycle::Turn {
        let state = self.state.locked();
        valkyrie_context::lifecycle::Turn {
            wrapped: state.wrap.as_ref().is_some_and(|w| !w.was),
            worked: state.worked,
            asking: state.tracker.status().state == valkyrie_proto::AgentState::NeedsInput,
        }
    }

    /// Its close-out as last classified (backlog #362), and since when (ms) it's
    /// been all clear.
    pub fn close_out(&self) -> (Option<valkyrie_proto::CloseOut>, Option<u64>) {
        let state = self.state.locked();
        let close = state.work.as_ref().and_then(|w| w.close.clone());
        (close, state.clear_since)
    }

    /// Writes into the event log what the user did with its close-out (backlog
    /// #362): what, and how long after it read all clear, if it did.
    /// `policy`: the auto-close policy that closed it (backlog #404), for the away
    /// digest to say so.
    pub fn log_close_out(
        &self,
        act: valkyrie_proto::CloseAct,
        clear_since: Option<u64>,
        policy: Option<u32>,
    ) {
        let now = now_ms();
        let mut fields =
            json!({"act": act, "after_clear_ms": clear_since.map(|t| now.saturating_sub(t))});
        if let Some(id) = policy {
            fields["auto"] = true.into();
            fields["policy"] = id.into();
        }
        self.state.locked().log(now, "closeout", fields);
    }

    /// Test only: its last git read found the work clean.
    #[cfg(all(test, unix))]
    pub fn read_clean(&self) {
        self.state.locked().facts.work = Some("clean".into());
    }

    /// Test only: it has read all clear since `ms`.
    #[cfg(all(test, unix))]
    pub fn clear_since_ms(&self, ms: u64) {
        let mut state = self.state.locked();
        if state.clear_since.is_some() {
            state.clear_since = Some(ms);
        }
    }

    /// Sets the auto-close policy that will close it (backlog #404), and says
    /// whether that changed: its row's line then needs classifying again.
    pub fn set_auto_close(&self, policy: Option<u32>) -> bool {
        let mut state = self.state.locked();
        if state.auto_close == policy {
            return false;
        }
        state.auto_close = policy;
        true
    }

    /// The pull request the PR poll read for its branch or item (backlog #355).
    pub fn saw_pr(&self, pr: valkyrie_context::lifecycle::PrSeen) {
        self.state.locked().facts.pr = Some(pr);
    }

    /// Where the reviews of its repository's pull requests are (backlog #571).
    pub fn saw_reviews(&self, reviews: Vec<(u32, valkyrie_proto::PieceReview)>) {
        self.state.locked().facts.reviews = reviews;
    }

    /// Its repository's pull requests whose checks aren't done (backlog #592).
    pub fn saw_unchecked(&self, prs: Vec<u32>) {
        self.state.locked().facts.unchecked = prs;
    }

    /// The pull request of another of its open items, as the PR poll read it: one
    /// it left in review to take the next piece (backlog #366). Open, it's kept,
    /// and the row's own PR is cleared if it was this one; otherwise it goes.
    pub fn saw_waiting_pr(&self, pr: valkyrie_context::lifecycle::PrSeen) {
        use valkyrie_context::lifecycle::PrSeen;
        let mut state = self.state.locked();
        match pr {
            PrSeen::Open { url, green, .. } => {
                if matches!(&state.facts.pr, Some(PrSeen::Open { url: u, .. }) if *u == url) {
                    state.facts.pr = None;
                }
                if state.waiting.insert(url, green) != Some(green) {
                    self.changed.notify_one();
                }
            }
            PrSeen::Merged { url } | PrSeen::Closed { url } => {
                if state.waiting.remove(&url).is_some() {
                    self.changed.notify_one();
                }
            }
            PrSeen::None => {}
        }
    }

    /// The green pull requests it left in the user's review (backlog #366).
    pub fn waiting_prs(&self) -> Vec<String> {
        let state = self.state.locked();
        state
            .waiting
            .iter()
            .filter(|(_, green)| **green)
            .map(|(url, _)| url.clone())
            .collect()
    }

    /// Its pull request's URL, as last read (backlog #359).
    pub fn pr_url(&self) -> Option<String> {
        use valkyrie_context::lifecycle::PrSeen;
        match self.state.locked().facts.pr.as_ref()? {
            PrSeen::Open { url, .. } | PrSeen::Merged { url } | PrSeen::Closed { url } => {
                Some(url.clone())
            }
            PrSeen::None => None,
        }
    }

    /// Classifies its work again (backlog #355) against `item` and `plans`, and
    /// says whether what the row shows changed. A wrap-up checked once its turn
    /// ended and its git read came in logs what the check found, each finding once.
    pub fn reclassify(
        &self,
        item: Option<&valkyrie_proto::Item>,
        plans: &[valkyrie_context::lifecycle::Plan],
        chain: &Chain<'_>,
    ) -> bool {
        use valkyrie_proto::AgentState as S;
        let mut state = self.state.locked();
        let ended = matches!(state.tracker.status().state, S::ReviewReady | S::Idle);
        let wrap = state.wrap.clone().filter(|w| !w.was);
        let mut verdict =
            valkyrie_context::lifecycle::classify(&state.facts, item, plans, wrap.as_ref());
        verdict.work = valkyrie_context::lifecycle::close_out(
            &state.facts,
            &chain.work,
            chain.items,
            chain.boot,
            verdict.work,
        );
        let clear = verdict
            .work
            .as_ref()
            .is_some_and(|w| w.close == Some(valkyrie_proto::CloseOut::Clear));
        state.clear_since = match (clear, state.clear_since) {
            (true, Some(since)) => Some(since),
            (true, None) => Some(now_ms()),
            (false, _) => None,
        };
        // With an auto-close policy on it, the row says it'll close (backlog #404).
        if clear
            && state.auto_close.is_some()
            && let Some(w) = verdict.work.as_mut()
        {
            w.line = w.line.replacen(
                valkyrie_context::lifecycle::CLEAR_LINE,
                "all clear · closes itself soon",
                1,
            );
        }
        if let Some(w) = &wrap
            && ended
            && state.read_ms >= w.at_ms
            && state.checked.as_ref() != Some(&(w.at_ms, verdict.marks.clone()))
        {
            let now = now_ms();
            let marks: Vec<&str> = verdict.marks.iter().map(|m| m.key()).collect();
            state.log(
                now,
                "check",
                json!({"wrap_at": w.at_ms, "marks": marks,
                       "stage": verdict.work.as_ref().and_then(|v| v.stage)}),
            );
            state.checked = Some((w.at_ms, verdict.marks.clone()));
        }
        if state.work == verdict.work {
            return false;
        }
        state.work = verdict.work;
        drop(state);
        self.changed.notify_one();
        true
    }

    /// Sets the note on files this agent shares with another's (`overlap`), and
    /// says whether it changed. Never touches the agent's state.
    pub fn set_overlap(&self, overlap: Option<String>) -> bool {
        let mut state = self.state.locked();
        if state.overlap == overlap {
            return false;
        }
        state.overlap = overlap;
        true
    }

    /// Keeps what the overlap poll found other agents changed in its files.
    pub fn set_foreign(&self, foreign: crate::overlap::Foreign) {
        self.state.locked().foreign = std::sync::Arc::new(foreign);
    }

    /// What the last overlap poll found other agents changed in its files.
    pub(crate) fn foreign(&self) -> std::sync::Arc<crate::overlap::Foreign> {
        self.state.locked().foreign.clone()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.input.set(|state| state.closed = true);
    }
}

/// The longest status `valk status` keeps, in characters: it shares a tab card's
/// line with the state.
pub const REPORT_MAX: usize = 40;

/// A published status as it is shown: on one line, control characters gone,
/// runs of spaces squeezed, at most `REPORT_MAX` characters. `None` if blank.
fn clean_report(text: &str) -> Option<String> {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect();
    let line = words.join(" ");
    if line.is_empty() {
        return None;
    }
    if line.chars().count() <= REPORT_MAX {
        return Some(line);
    }
    let mut cut: String = line.chars().take(REPORT_MAX - 1).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    Some(cut)
}

/// Longest wrap-up line (`done`, `next`) and entry (`left`, `you`), and the most
/// entries kept: a row shows a line of it, the detail a few more.
const WRAP_LINE: usize = 120;
const WRAP_ENTRY: usize = 80;
const WRAP_ENTRIES: usize = 8;

/// A wrap-up as it's kept: one-line text without control characters or bidi
/// overrides (another agent may read it), capped, blanks dropped, and the
/// daemon's own time, not the sender's.
fn clean_wrap(h: valkyrie_proto::Wrap, now: u64) -> valkyrie_proto::Wrap {
    use crate::activity::plain;
    let list = |v: Vec<String>| -> Vec<String> {
        v.iter()
            .map(|e| plain(e, WRAP_ENTRY))
            .filter(|e| !e.is_empty())
            .take(WRAP_ENTRIES)
            .collect()
    };
    valkyrie_proto::Wrap {
        stage: h.stage,
        done: plain(&h.done, WRAP_LINE),
        left: list(h.left),
        you: list(h.you),
        next: plain(&h.next, WRAP_LINE),
        at_ms: now,
        was: false,
    }
}

/// Whether a tool call is work a wrap-up should report (backlog #357): it
/// changed files, or ran a commit, a push or a pull request change.
fn did_work(payload: &Value) -> bool {
    let tool = payload["tool_name"].as_str().unwrap_or("");
    let input = &payload["tool_input"];
    !crate::activity::edited(tool, input).is_empty()
        || (matches!(tool, "Bash" | "PowerShell" | "shell")
            && input["command"]
                .as_str()
                .is_some_and(valkyrie_context::lifecycle::ships))
}

/// Takes a turn end's git read (`work::at`) into `facts`. A read on another
/// branch starts the pull request over; one that couldn't look a PR up
/// (uncommitted, unpushed) keeps what the poll last read.
fn read_facts(facts: &mut valkyrie_context::lifecycle::Facts, work: &Value) {
    use valkyrie_context::lifecycle::PrSeen;
    let state = work["state"].as_str().map(str::to_owned);
    let branch = work["branch"].as_str().map(str::to_owned);
    if branch != facts.branch {
        facts.pr = None;
    }
    let same = |url: &str| matches!(&facts.pr, Some(PrSeen::Open { url: u, .. } | PrSeen::Merged { url: u } | PrSeen::Closed { url: u }) if u == url);
    match (state.as_deref(), work["pr"].as_str()) {
        (Some("no-pr"), _) => facts.pr = Some(PrSeen::None),
        (Some("pr-red"), Some(url)) => {
            facts.pr = Some(PrSeen::Open {
                url: url.to_owned(),
                red: true,
                conflicts: false,
                green: false,
            });
        }
        // Clean with a PR: open and not failing, merged or closed. The poll
        // knows which; until it says, a new one is open.
        (Some("clean"), Some(url)) => {
            let red = matches!(&facts.pr, Some(PrSeen::Open { red: true, .. }));
            if !same(url) || red {
                facts.pr = Some(PrSeen::Open {
                    url: url.to_owned(),
                    red: false,
                    conflicts: false,
                    green: false,
                });
            }
        }
        _ => {}
    }
    facts.work = state;
    facts.branch = branch;
}

/// The status to show at `now`: none once it expired.
fn live_report(report: &Option<(String, u64)>, now: u64) -> Option<String> {
    report
        .as_ref()
        .filter(|(_, expires)| *expires > now)
        .map(|(text, _)| text.clone())
}

/// Whether to scan on this tick: `Some(true)` quiet scan, `Some(false)` glance.
/// Whether `command` starts an interactive shell and nothing else: a known shell,
/// with only flags (`-l`, `-i`), never `-c` or a script.
#[cfg(unix)]
fn bare_shell(command: &[String]) -> bool {
    const SHELLS: [&str; 8] = ["sh", "bash", "zsh", "fish", "dash", "ksh", "nu", "elvish"];
    let Some((program, args)) = command.split_first() else {
        return false;
    };
    let name = Path::new(program)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .trim_start_matches('-');
    SHELLS.contains(&name)
        && args
            .iter()
            .all(|a| a.starts_with('-') && !a.starts_with("-c") && a != "--command")
}

/// Whether `pid` has any child process, by `pgrep -P`; one that can't be
/// asked counts as having some.
#[cfg(unix)]
fn has_children(pid: u32) -> bool {
    std::process::Command::new("pgrep")
        .args(["-P", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_or(true, |s| s.code() != Some(1))
}

fn scan_kind(due: bool, now: u64, last_output_ms: u64, last_scan_ms: u64) -> Option<bool> {
    if !due {
        return None;
    }
    let quiet = now.saturating_sub(last_output_ms) >= SCAN_QUIET_MS;
    (quiet || now.saturating_sub(last_scan_ms) >= SCAN_EVERY_MS).then_some(quiet)
}

/// A window changing hands, as the terminal tells the program: not you typing.
pub(crate) fn focus_report(data: &[u8]) -> bool {
    matches!(data, b"\x1b[I" | b"\x1b[O")
}

/// The pull request a session is still blocked over.
fn blocked_pr(state: &State) -> Option<&str> {
    let status = state.tracker.status();
    let (url, seq) = state.blocked_pr.as_ref()?;
    (state.exited.is_none() && status.state == AgentState::Blocked && status.seq == *seq)
        .then_some(url.as_str())
}

/// Between turns: idle, finished, or showing the PR poll's flag.
fn rests(state: &State) -> bool {
    let status = state.tracker.status();
    state.exited.is_none()
        && (matches!(status.state, AgentState::Idle | AgentState::ReviewReady)
            || (status.state == AgentState::Blocked
                && status.summary.is_some()
                && status.summary == state.flagged))
}

fn screen_label(verdict: &Option<Screen>) -> Value {
    match verdict {
        None => Value::Null,
        Some(Screen::Busy) => "busy".into(),
        Some(Screen::Reviewing) => "reviewing".into(),
        Some(Screen::Background) => "background".into(),
        Some(Screen::Idle) => "idle".into(),
        Some(Screen::Prompt { summary }) => json!({"prompt": summary}),
    }
}

/// `uncommitted: 2 files +10 -3` for a git working tree with changes, else `None`.
fn diff_stat(cwd: &Path) -> Option<String> {
    // An agent's checkout: through `Git`, which runs nothing its config names.
    let out = valkyrie_context::git::Git::at(cwd, std::time::Duration::from_secs(10))
        .run(&["diff", "--shortstat", "HEAD"])
        .ok()?;
    parse_shortstat(&String::from_utf8_lossy(&out))
}

/// ` 2 files changed, 10 insertions(+), 3 deletions(-)` → `uncommitted: 2 files +10 -3`.
fn parse_shortstat(text: &str) -> Option<String> {
    let mut files = None;
    let mut parts = Vec::new();
    for chunk in text.trim().split(", ") {
        let (n, what) = chunk.split_once(' ')?;
        if what.starts_with("file") {
            files = Some(format!("{n} file{}", if n == "1" { "" } else { "s" }));
        } else if what.starts_with("insertion") {
            parts.push(format!("+{n}"));
        } else if what.starts_with("deletion") {
            parts.push(format!("-{n}"));
        }
    }
    let files = files?;
    Some(
        format!("uncommitted: {files} {}", parts.join(" "))
            .trim_end()
            .to_string(),
    )
}

#[cfg(unix)]
fn write_loop(id: SessionId, mut writer: File, queue: Arc<InputQueue>, stop: Arc<StopPipe>) {
    let mut failed = false;
    loop {
        let mut buf = {
            let mut state = queue.state.locked();
            loop {
                if state.halt {
                    return;
                }
                if let Some(buf) = state.bufs.pop_front() {
                    break buf;
                }
                if state.closed {
                    return;
                }
                state = queue
                    .ready
                    .wait(state)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        };
        // After a failure keep draining, so the queue doesn't grow forever.
        let mut written = 0;
        while !failed && written < buf.len() {
            let mut fds = [
                libc::pollfd {
                    fd: writer.as_raw_fd(),
                    events: libc::POLLOUT,
                    revents: 0,
                },
                libc::pollfd {
                    fd: stop.read.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: `fds` is a valid array of two pollfds.
            let rc = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
            if rc < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            if fds[1].revents != 0 {
                // Handoff: the unwritten rest goes back to the front of the queue.
                buf.drain(..written);
                queue.state.locked().bufs.push_front(buf);
                return;
            }
            match writer.write(&buf[written..]) {
                Ok(n) => written += n,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => {
                    tracing::debug!(session = id, "pty write failed, dropping input: {e}");
                    failed = true;
                }
            }
        }
    }
}

/// Drains the input queue into the ConPTY; a program that stops reading blocks
/// only this thread.
#[cfg(windows)]
fn write_loop(id: SessionId, mut writer: Box<dyn Write + Send>, queue: Arc<InputQueue>) {
    let mut failed = false;
    loop {
        let buf = {
            let mut state = queue.state.locked();
            loop {
                if let Some(buf) = state.bufs.pop_front() {
                    break buf;
                }
                if state.closed {
                    return;
                }
                state = queue
                    .ready
                    .wait(state)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        };
        // After a failure keep draining, so the queue doesn't grow forever.
        if !failed && let Err(e) = writer.write_all(&buf).and_then(|()| writer.flush()) {
            tracing::debug!(session = id, "pty write failed, dropping input: {e}");
            failed = true;
        }
    }
}

/// Opens a transcript or event log to append, recreating it (0600) if it was deleted.
#[cfg(unix)]
fn append_private(path: &Path) -> std::io::Result<File> {
    valkyrie_proto::private_file()
        .create(true)
        .append(true)
        .open(path)
}

/// Reaps a program that could not be adopted, so it doesn't stay a zombie.
#[cfg(unix)]
pub fn reap_orphan(pid: u32) {
    std::thread::spawn(move || {
        let code = wait_pid(pid);
        tracing::info!(pid, ?code, "reaped orphan");
    });
}

/// Reaps `pid` with the exit code portable-pty would report (1 when killed by a
/// signal). `None` if it is not our child any more (reaped just before the exec).
#[cfg(unix)]
fn wait_pid(pid: u32) -> Option<i32> {
    let mut status = 0;
    loop {
        // SAFETY: waits on our own child with a valid status pointer.
        let rc = unsafe { libc::waitpid(pid as libc::pid_t, &mut status, 0) };
        if rc == pid as libc::pid_t {
            break;
        }
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return None;
        }
    }
    if libc::WIFEXITED(status) {
        Some(libc::WEXITSTATUS(status))
    } else {
        Some(1)
    }
}

/// The screen as it stood at `upto` bytes into the transcript: replays the bytes with
/// the resizes from the event log at the offsets they happened. Replies to terminal
/// queries are discarded; the program got the real ones long ago.
/// The screen, and the images it shows, rebuilt from the transcript.
#[cfg_attr(windows, allow(dead_code))]
fn rebuild_screen(
    transcript: &Path,
    events: &Path,
    upto: u64,
    size: Size,
) -> Result<(VtScreen, graphics::Log)> {
    let mut start = None;
    let mut resizes = Vec::new();
    for line in BufReader::new(File::open(events)?).lines() {
        let Ok(line) = serde_json::from_str::<Value>(&line?) else {
            continue;
        };
        let at: Option<Size> = serde_json::from_value(line["size"].clone()).ok();
        match (line["k"].as_str(), at) {
            (Some("start"), Some(at)) => start = Some(at),
            (Some("resize"), Some(at)) => resizes.push((line["off"].as_u64().unwrap_or(0), at)),
            _ => {}
        }
    }
    let mut screen = VtScreen::new(start.unwrap_or(size));
    let mut graphics = graphics::Log::new(GRAPHICS_LIMIT);
    let mut raw = BufReader::new(File::open(transcript)?).take(upto);
    let mut resizes = resizes.into_iter().peekable();
    let mut pos = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        while let Some(&(off, at)) = resizes.peek()
            && off <= pos
        {
            screen.resize(at);
            resizes.next();
        }
        let room = resizes
            .peek()
            .map_or(buf.len() as u64, |&(off, _)| off - pos)
            .min(buf.len() as u64) as usize;
        let n = raw.read(&mut buf[..room])?;
        if n == 0 {
            break;
        }
        for signal in screen.feed(&buf[..n]) {
            if let Signal::Graphics(cmd) = signal {
                graphics.record(cmd);
            }
        }
        pos += n as u64;
    }
    if screen.size() != size {
        screen.resize(size);
    }
    let _ = screen.take_diff();
    Ok((screen, graphics))
}

/// How often a shell session's foreground is searched for an agent while its group
/// stays the same (a group change is checked every tick).
const FOREGROUND_RECHECK_MS: u64 = 2000;

/// A name worth keeping: not blank, and not just the program's (what older images
/// saved for an unnamed session).
/// What a Claude Code title says it works on: `✳ Fix the login bug`, with a spinner
/// glyph in front while it works. `Claude Code` alone is its title before the first
/// prompt.
fn topic(title: &str) -> Option<String> {
    let title = title.trim();
    let title = match title.split_once(' ') {
        Some((mark, rest)) if !mark.chars().any(char::is_alphanumeric) => rest.trim(),
        _ => title,
    };
    let real = title.chars().any(char::is_alphanumeric) && title != "Claude Code";
    real.then(|| title.to_string())
}

fn own_name(name: Option<String>, command: &[String]) -> Option<String> {
    let name = name?.trim().to_string();
    (!name.is_empty() && name != default_name(command)).then_some(name)
}

fn default_name(command: &[String]) -> String {
    command
        .first()
        .and_then(|p| Path::new(p).file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "session".into())
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::sync::{Arc, Mutex};

    /// Backlog #548: a prompt an agent typed in (an orchestrator's `valk send`)
    /// isn't the user overriding the policy that kept the session going.
    #[cfg(unix)]
    #[test]
    fn a_prompt_an_agent_sent_is_not_an_override() {
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("valkyrie-sent-{}", std::process::id()));
        let host = super::Host {
            transcript_dir: dir.join("sessions"),
            hook_exe: "valk".into(),
            socket: dir.join("o.sock"),
            changed: Arc::default(),
            stop: Mutex::new(Arc::new(super::StopPipe::new().unwrap())),
            cell_px: Mutex::default(),
            no_images: Default::default(),
            colors: Mutex::default(),
            context_dir: dir.join("context"),
            agents_dir: dir.join("agents"),
            reports: Arc::new(crate::reports::Reports::load(dir.join("reports.json"))),
        };
        let spec = valkyrie_proto::SpawnSpec {
            command: vec!["sh".into(), "-c".into(), "sleep 30".into()],
            cwd: Some(std::env::temp_dir()),
            size: valkyrie_proto::Size { cols: 40, rows: 10 },
            ..Default::default()
        };
        let session = super::Session::spawn(1, spec, &host).unwrap();
        let cwd = std::env::temp_dir().display().to_string();
        let block = json!({"hook_event_name": "Stop", "cwd": cwd,
            "valk_continued": {"policy": 39, "scope": "project", "state": "uncommitted",
                               "until": "pr"}});
        let mut n = 0;
        let mut hook = |payload: serde_json::Value| {
            n += 1;
            session.hook("claude", n, payload);
        };
        let sent = "Orchestrator: #527 and #528 merged, merge main and go on";
        let prompt = json!({"hook_event_name": "UserPromptSubmit", "prompt": sent, "cwd": cwd});

        // An orchestrator agent sends a message mid-turn: text, then Enter.
        hook(block.clone());
        session.typed(sent.as_bytes().to_vec(), Some("claude"));
        session.typed(b"\r".to_vec(), Some("claude"));
        hook(prompt.clone());
        assert!(session.take_outcomes().is_empty(), "not an override");
        assert_eq!(session.typed_after(0), None, "nor what the user said");
        assert!(session.last_prompt_sent(), "an agent's prompt (#549)");

        // Still so in the next daemon image, when an upgrade lands mid-turn (#552).
        let mut saved = session.save();
        // SAFETY: duplicates an fd the session holds; the copy is the adopter's.
        saved.fd = unsafe { libc::dup(saved.fd) };
        // The program stays the first session's to reap.
        saved.pid = None;
        let saved = serde_json::to_string(&saved).unwrap();
        let next = super::Session::adopt(serde_json::from_str(&saved).unwrap(), &host, 1).unwrap();
        assert!(
            next.last_prompt_sent(),
            "an agent's prompt, after an upgrade"
        );
        drop(next);

        // The same words typed by the user still override it.
        session.typed(b"\x1b[I".to_vec(), None);
        session.typed(sent.as_bytes().to_vec(), None);
        hook(block);
        hook(prompt);
        let done = session.take_outcomes();
        assert_eq!(
            done.iter()
                .map(|o| (o.overridden, o.how))
                .collect::<Vec<_>>(),
            [(true, "interrupted")]
        );
        assert_eq!(session.typed_after(0).as_deref(), Some(sent));
        assert!(!session.last_prompt_sent(), "the user's prompt (#549)");
        session.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// A stand-in Claude at rest: it draws an empty input box and keeps every
    /// byte typed into it in the file returned.
    #[cfg(unix)]
    fn composer(dir: &std::path::Path, screen: &str) -> (Arc<super::Session>, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        let (claude, typed) = (dir.join("claude"), dir.join("typed"));
        let script = format!(
            "#!/bin/sh\nstty raw -echo\nprintf '\\033[?2004h{screen}'\nexec cat > '{}'\n",
            typed.display()
        );
        std::fs::write(&claude, script).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let host = super::Host {
            transcript_dir: dir.join("sessions"),
            hook_exe: "valk".into(),
            socket: dir.join("o.sock"),
            changed: Arc::default(),
            stop: Mutex::new(Arc::new(super::StopPipe::new().unwrap())),
            cell_px: Mutex::default(),
            no_images: Default::default(),
            colors: Mutex::default(),
            context_dir: dir.join("context"),
            agents_dir: dir.join("agents"),
            reports: Arc::new(crate::reports::Reports::load(dir.join("reports.json"))),
        };
        let spec = valkyrie_proto::SpawnSpec {
            command: vec![claude.display().to_string()],
            cwd: Some(dir.to_owned()),
            size: valkyrie_proto::Size { cols: 60, rows: 10 },
            ..Default::default()
        };
        let session = super::Session::spawn(1, spec, &host).unwrap();
        let first = screen.split('\\').next().unwrap().trim_end();
        until("its screen", || session.text().contains(first));
        (session, typed)
    }

    #[cfg(unix)]
    fn until(what: &str, done: impl Fn() -> bool) {
        let from = std::time::Instant::now();
        while !done() {
            assert!(from.elapsed().as_secs() < 10, "never saw {what}");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[cfg(unix)]
    fn enters(typed: &std::path::Path) -> usize {
        let bytes = std::fs::read(typed).unwrap_or_default();
        bytes.iter().filter(|b| **b == b'\r').count()
    }

    #[cfg(unix)]
    fn submitted(session: &Arc<super::Session>, prompt: &str) {
        let at = super::now_ms() * 1000;
        let v = serde_json::json!({"hook_event_name": "UserPromptSubmit", "prompt": prompt});
        session.hook("claude", at, v);
    }

    /// Longer than every Enter a prompt may get, in a test.
    #[cfg(unix)]
    const SETTLED: std::time::Duration = std::time::Duration::from_millis(2500);

    /// Backlog #588: the first Enter was lost, so the prompt sat in the input box.
    #[cfg(unix)]
    #[test]
    fn a_prompt_left_in_the_input_box_gets_enter_again() {
        let dir = std::env::temp_dir().join(format!("valkyrie-unsent-{}", std::process::id()));
        let (session, typed) = composer(&dir, "❯ ");
        session.prompt("two\nlines");
        until("a second Enter", || enters(&typed) >= 2);
        // A background task's message isn't the prompt's turn; the prompt is.
        submitted(&session, "<task-notification>done</task-notification>");
        submitted(&session, "two\nlines");
        std::thread::sleep(std::time::Duration::from_millis(100));
        let n = enters(&typed);
        std::thread::sleep(SETTLED);
        assert_eq!(enters(&typed), n, "its turn began: no more");
        let text = String::from_utf8(std::fs::read(&typed).unwrap()).unwrap();
        assert_eq!(text.matches("two").count(), 1, "pasted once: {text:?}");
        session.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Enter would answer a dialog, or send what the user is writing.
    #[cfg(unix)]
    #[tokio::test]
    async fn enter_is_never_pressed_again_into_a_dialog_or_over_typing() {
        use valkyrie_proto::PromptSent;
        let dir = std::env::temp_dir().join(format!("valkyrie-dialog-{}", std::process::id()));
        // A dialog only the screen shows: the session still counts as at rest.
        let (session, typed) = composer(&dir, "Do you want to proceed?\\r\\n❯ 1. Yes");
        assert!(session.resting());
        assert_eq!(session.prompt("go").sent().await, PromptSent::Unsent);
        assert_eq!(enters(&typed), 1, "into a dialog");
        session.kill();

        let (session, typed) = composer(&dir, "❯ ");
        let sent = session.prompt("go");
        until("its Enter", || enters(&typed) == 1);
        session.typed(b"wait".to_vec(), None);
        assert_eq!(sent.sent().await, PromptSent::Unsent);
        assert_eq!(enters(&typed), 1, "over the user's typing");

        // With nobody there it's tried a bounded number of times.
        let sent = session.prompt("again");
        assert_eq!(session.went(&sent), None);
        let how = sent.sent().await;
        assert_eq!(how, PromptSent::Unsent);
        assert_eq!(enters(&typed), 1 + 1 + super::ENTERS as usize);
        session.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Backlog #734: it's never typed onto a message half written, nor sent with one
    /// begun just after.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_prompt_for_an_empty_box_leaves_a_half_written_message_alone() {
        use valkyrie_proto::PromptSent;
        let dir = std::env::temp_dir().join(format!("valkyrie-empty-{}", std::process::id()));
        let line = "────────";
        let boxed = |s: &str| format!("Done\\r\\n{line}\\r\\n{s}\\r\\n{line}\\r\\n");
        for held in ["❯ half a mess", "❯ [Pasted text #1]"] {
            let (session, typed) = composer(&dir, &boxed(held));
            until("its foot", || session.text().matches(line).count() == 2);
            assert!(session.resting());
            assert!(session.prompt_if_empty("approved").is_none(), "{held}");
            assert_eq!(std::fs::read(&typed).unwrap_or_default(), b"", "{held}");
            session.kill();
        }
        // A screen with no box it knows.
        let (session, _) = composer(&dir, "❯ ");
        assert!(session.prompt_if_empty("approved").is_none());
        session.kill();

        let (session, typed) = composer(&dir, &boxed("❯ \\033[2mTry this\\033[0m"));
        until("its foot", || session.text().matches(line).count() == 2);
        let sent = session.prompt_if_empty("approved").expect("it's empty");
        // The user starts before the Enter.
        session.typed(b"wait".to_vec(), None);
        assert!(!session.box_empty(), "just typed in");
        assert_eq!(sent.sent().await, PromptSent::Unsent);
        assert_eq!(enters(&typed), 0, "nothing of theirs was sent");
        session.kill();

        let (session, typed) = composer(&dir, &boxed("❯ "));
        until("its foot", || session.text().matches(line).count() == 2);
        let sent = session.prompt_if_empty("approved").expect("it's empty");
        until("its Enter", || enters(&typed) == 1);
        submitted(&session, "approved");
        assert_eq!(sent.sent().await, PromptSent::Began);
        session.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wrap_is_cleaned_capped_and_stamped_by_the_daemon() {
        use super::{WRAP_ENTRIES, clean_wrap};
        use valkyrie_proto::Wrap;
        let w = clean_wrap(
            Wrap {
                done: "phase 1\n\x1b[31mdone\u{202e}".into(),
                you: vec!["merge PR #381".into(), "  ".into()],
                left: (0..20).map(|n| format!("#{n}")).collect(),
                at_ms: 1,
                was: true,
                ..Wrap::default()
            },
            42,
        );
        assert_eq!(w.done, "phase 1 [31mdone");
        assert_eq!(w.you, vec!["merge PR #381".to_owned()], "blanks dropped");
        assert_eq!(w.left.len(), WRAP_ENTRIES);
        assert_eq!(
            (w.at_ms, w.was),
            (42, false),
            "the daemon's time, a fresh turn end"
        );
        assert!(
            clean_wrap(
                Wrap {
                    done: " \n ".into(),
                    ..Wrap::default()
                },
                1
            )
            .is_empty()
        );
    }

    #[test]
    fn a_published_status_is_one_short_line() {
        use super::{REPORT_MAX, clean_report};
        assert_eq!(clean_report("tests 41/50").as_deref(), Some("tests 41/50"));
        assert_eq!(
            clean_report("  tests\n41/50\x1b[31m  ok\t").as_deref(),
            Some("tests 41/50 [31m ok")
        );
        assert_eq!(clean_report(" \n\t "), None);
        let long = clean_report(&"x".repeat(100)).unwrap();
        assert_eq!(long.chars().count(), REPORT_MAX);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn a_published_status_goes_when_its_time_is_up() {
        use super::live_report;
        let report = Some(("tests 41/50".to_string(), 1_000));
        assert_eq!(live_report(&report, 999).as_deref(), Some("tests 41/50"));
        assert_eq!(live_report(&report, 1_000), None);
        assert_eq!(
            live_report(&Some(("x".into(), u64::MAX)), u64::MAX - 1).as_deref(),
            Some("x")
        );
        assert_eq!(live_report(&None, 0), None);
    }

    #[test]
    fn a_claude_title_gives_its_topic() {
        use super::topic;
        assert_eq!(
            topic("✳ Fix the login bug").as_deref(),
            Some("Fix the login bug")
        );
        assert_eq!(
            topic("◐ Mini terminal overlay").as_deref(),
            Some("Mini terminal overlay")
        );
        assert_eq!(topic("Plain title").as_deref(), Some("Plain title"));
        assert_eq!(topic("✳ Claude Code"), None);
        assert_eq!(topic("Claude Code"), None);
        assert_eq!(topic("✳ "), None);
        assert_eq!(topic(""), None);
    }

    #[test]
    fn a_burst_ending_on_a_glance_still_gets_a_quiet_scan() {
        // Output every 100 ms until 950 ms, then silence; ticks every 250 ms. The
        // glance at 1_000 lands 50 ms after the last chunk.
        let (mut due, mut last_output, mut last_scan) = (false, 0, 0);
        let mut scans = Vec::new();
        for now in (0..3_000u64).step_by(50) {
            if now <= 950 && now % 100 == 50 {
                due = true;
                last_output = now;
            }
            if now % 250 == 0
                && let Some(quiet) = super::scan_kind(due, now, last_output, last_scan)
            {
                due = !quiet;
                last_scan = now;
                scans.push((now, quiet));
            }
        }
        // The tick at 1_250 is 300 ms after the last output (quiet); the glances
        // came before it, every 500 ms while output kept coming.
        assert_eq!(
            scans,
            vec![(500, false), (1_000, false), (1_250, true)],
            "{scans:?}"
        );
    }

    /// Backlog #228: a panic while a session's state was locked poisoned it, and
    /// every later lock of it panicked too, so the daemon dropped each request
    /// and could not save the session for an upgrade.
    #[cfg(unix)]
    #[test]
    fn a_poisoned_session_still_answers_and_saves() {
        use std::sync::{Arc, Mutex};
        let dir = std::env::temp_dir().join(format!("valkyrie-poison-{}", std::process::id()));
        let host = super::Host {
            transcript_dir: dir.join("sessions"),
            hook_exe: "valk".into(),
            socket: dir.join("o.sock"),
            changed: Arc::default(),
            stop: Mutex::new(Arc::new(super::StopPipe::new().unwrap())),
            cell_px: Mutex::default(),
            no_images: Default::default(),
            colors: Mutex::default(),
            context_dir: dir.join("context"),
            agents_dir: dir.join("agents"),
            reports: Arc::new(crate::reports::Reports::load(dir.join("reports.json"))),
        };
        let spec = valkyrie_proto::SpawnSpec {
            command: vec!["sh".into(), "-c".into(), "sleep 30".into()],
            cwd: Some(std::env::temp_dir()),
            name: None,
            size: valkyrie_proto::Size { cols: 40, rows: 10 },
            env: Vec::new(),
            worktree: None,
            hidden: false,
            ..Default::default()
        };
        let session = super::Session::spawn(1, spec, &host).unwrap();
        let held = session.clone();
        let _ = std::thread::spawn(move || {
            let _state = held.state.lock();
            panic!("panicked while holding the session's state");
        })
        .join();
        assert!(session.state.is_poisoned());

        session.rename(Some("still here".into()));
        assert_eq!(session.info().name, "still here");
        let _ = session.text();
        assert_eq!(session.save().id, 1);
        session.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Backlog #355: a turn end's git read is checked against the wrap-up the
    /// agent wrote that turn, the row shows what the check found, and the finding
    /// is logged once for `valk stats`.
    #[cfg(unix)]
    #[test]
    fn a_turn_ends_read_checks_its_wrap_up_and_logs_it_once() {
        use serde_json::json;
        use std::sync::{Arc, Mutex};
        let dir = std::env::temp_dir().join(format!("valkyrie-check-{}", std::process::id()));
        let host = super::Host {
            transcript_dir: dir.join("sessions"),
            hook_exe: "valk".into(),
            socket: dir.join("o.sock"),
            changed: Arc::default(),
            stop: Mutex::new(Arc::new(super::StopPipe::new().unwrap())),
            cell_px: Mutex::default(),
            no_images: Default::default(),
            colors: Mutex::default(),
            context_dir: dir.join("context"),
            agents_dir: dir.join("agents"),
            reports: Arc::new(crate::reports::Reports::load(dir.join("reports.json"))),
        };
        let spec = valkyrie_proto::SpawnSpec {
            command: vec!["sh".into(), "-c".into(), "sleep 30".into()],
            cwd: Some(std::env::temp_dir()),
            name: None,
            size: valkyrie_proto::Size { cols: 40, rows: 10 },
            env: Vec::new(),
            worktree: None,
            hidden: false,
            ..Default::default()
        };
        let session = super::Session::spawn(1, spec, &host).unwrap();
        let cwd = std::env::temp_dir().display().to_string();
        session.hook(
            "claude",
            1,
            json!({"hook_event_name": "UserPromptSubmit", "prompt": "fix it", "cwd": cwd}),
        );
        session.set_wrap(Some(valkyrie_proto::Wrap {
            done: "fixed it".into(),
            ..Default::default()
        }));
        let heard = session.hook(
            "claude",
            2,
            json!({"hook_event_name": "Stop", "cwd": cwd,
                   "last_assistant_message": "Fixed it. Want me to open the PR?"}),
        );
        let (n, _) = heard.read.expect("a turn end reads the work");
        session.log_work(n, Some(json!({"state": "uncommitted", "branch": "fix/x"})));
        assert!(session.reclassify(None, &[], &super::Chain::default()));
        let work = session.info().work.expect("checked");
        assert_eq!(work.line, "all clear · fixed it · ⚠ uncommitted changes");
        // Nothing new: nothing changes, nothing more is logged.
        assert!(!session.reclassify(None, &[], &super::Chain::default()));
        let log = std::fs::read_to_string(&session.events).unwrap();
        let checks: Vec<&str> = log
            .lines()
            .filter(|l| l.contains(r#""k":"check""#))
            .collect();
        assert_eq!(checks.len(), 1, "{checks:?}");
        assert!(
            checks[0].contains(r#""marks":["uncommitted"]"#),
            "{}",
            checks[0]
        );
        // A new prompt takes the checked line down with the wrap-up.
        session.hook(
            "claude",
            3,
            json!({"hook_event_name": "UserPromptSubmit", "prompt": "go on", "cwd": cwd}),
        );
        assert_eq!(session.info().work, None);
        session.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_turn_says_whether_it_did_work_and_wrapped_up_until_the_next_prompt() {
        use serde_json::json;
        use std::sync::{Arc, Mutex};
        let dir = std::env::temp_dir().join(format!("valkyrie-turn-{}", std::process::id()));
        let host = super::Host {
            transcript_dir: dir.join("sessions"),
            hook_exe: "valk".into(),
            socket: dir.join("o.sock"),
            changed: Arc::default(),
            stop: Mutex::new(Arc::new(super::StopPipe::new().unwrap())),
            cell_px: Mutex::default(),
            no_images: Default::default(),
            colors: Mutex::default(),
            context_dir: dir.join("context"),
            agents_dir: dir.join("agents"),
            reports: Arc::new(crate::reports::Reports::load(dir.join("reports.json"))),
        };
        let spec = valkyrie_proto::SpawnSpec {
            command: vec!["sh".into(), "-c".into(), "sleep 30".into()],
            cwd: Some(std::env::temp_dir()),
            name: None,
            size: valkyrie_proto::Size { cols: 40, rows: 10 },
            env: Vec::new(),
            worktree: None,
            hidden: false,
            ..Default::default()
        };
        let session = super::Session::spawn(1, spec, &host).unwrap();
        let tool = |name: &str, input: serde_json::Value| json!({"hook_event_name": "PostToolUse", "tool_name": name, "tool_input": input});
        let prompt = json!({"hook_event_name": "UserPromptSubmit", "prompt": "fix it"});
        session.hook("claude", 1, prompt.clone());
        // Reading and testing aren't work to report.
        session.hook("claude", 2, tool("Read", json!({"file_path": "/r/a.rs"})));
        session.hook("claude", 3, tool("Bash", json!({"command": "cargo test"})));
        assert!(!session.turn().worked);
        session.hook(
            "claude",
            4,
            tool("Bash", json!({"command": "git commit -m x"})),
        );
        assert!(session.turn().worked);
        assert!(!session.turn().wrapped);
        session.set_wrap(Some(valkyrie_proto::Wrap {
            done: "fixed it".into(),
            ..Default::default()
        }));
        assert!(session.turn().wrapped);
        // A new turn: nothing done yet, and the wrap-up is the last turn's.
        session.hook("claude", 5, prompt);
        assert_eq!(session.turn(), valkyrie_context::lifecycle::Turn::default());
        session.hook("claude", 6, tool("Edit", json!({"file_path": "/r/a.rs"})));
        assert!(session.turn().worked);
        // Its goal stays the first prompt typed (backlog #360).
        session.hook(
            "claude",
            7,
            json!({"hook_event_name": "UserPromptSubmit", "prompt": "now the docs"}),
        );
        assert_eq!(session.info().goal.as_deref(), Some("fix it"));
        session.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_turn_ends_read_becomes_the_facts() {
        use super::read_facts;
        use serde_json::json;
        use valkyrie_context::lifecycle::{Facts, PrSeen};
        let url = "https://github.com/o/r/pull/4";
        let mut f = Facts::default();
        read_facts(&mut f, &json!({"state": "no-pr", "branch": "b"}));
        assert_eq!(f.pr, Some(PrSeen::None));
        read_facts(
            &mut f,
            &json!({"state": "pr-red", "branch": "b", "pr": url}),
        );
        assert!(matches!(f.pr, Some(PrSeen::Open { red: true, .. })));
        // Clean on the same PR: no longer red.
        read_facts(&mut f, &json!({"state": "clean", "branch": "b", "pr": url}));
        assert!(matches!(f.pr, Some(PrSeen::Open { red: false, .. })));
        // The poll said merged; a clean read of the same PR keeps that.
        f.pr = Some(PrSeen::Merged { url: url.into() });
        read_facts(&mut f, &json!({"state": "clean", "branch": "b", "pr": url}));
        assert_eq!(f.pr, Some(PrSeen::Merged { url: url.into() }));
        // Uncommitted couldn't look: keeps it. Another branch starts over.
        read_facts(&mut f, &json!({"state": "uncommitted", "branch": "b"}));
        assert!(f.pr.is_some());
        read_facts(&mut f, &json!({"state": "uncommitted", "branch": "c"}));
        assert_eq!(f.pr, None);
        assert_eq!(f.work.as_deref(), Some("uncommitted"));
    }

    #[test]
    fn rebuilt_screen_matches_the_live_one_across_resizes() {
        use valkyrie_proto::Size;
        let dir = std::env::temp_dir().join(format!("valkyrie-rebuild-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (raw, events) = (dir.join("t.raw"), dir.join("t.events.jsonl"));
        let start = Size { cols: 20, rows: 5 };
        let wide = Size { cols: 40, rows: 8 };
        let first = b"\x1b[2J\x1b[Hline one is long enough to wrap\r\nsecond\x1b[6n";
        // Row 8 only exists after the resize: replaying it at the old size would
        // clamp it to row 5 (reflow alone would hide a missed resize).
        let second = b"\r\nafter resize \x1b[1mbold\x1b[0m\x1b[8;1Hbottom";
        let mut live = valkyrie_term::VtScreen::new(start);
        live.feed(first);
        live.resize(wide);
        live.feed(second);
        std::fs::write(&raw, [&first[..], &second[..], b"not yet"].concat()).unwrap();
        let log = [
            serde_json::json!({"k": "start", "off": 0, "size": start}),
            serde_json::json!({"k": "out", "off": 10}),
            serde_json::json!({"k": "resize", "off": first.len(), "size": wide}),
        ];
        let log: String = log.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&events, log + "garbage\n").unwrap();

        let upto = (first.len() + second.len()) as u64;
        let (rebuilt, _) = super::rebuild_screen(&raw, &events, upto, wide).unwrap();
        assert_eq!(rebuilt.text(), live.text());
        assert_eq!(rebuilt.snapshot(), live.snapshot());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shortstat() {
        let p = super::parse_shortstat;
        assert_eq!(
            p(" 2 files changed, 10 insertions(+), 3 deletions(-)\n").as_deref(),
            Some("uncommitted: 2 files +10 -3")
        );
        assert_eq!(
            p(" 1 file changed, 1 deletion(-)").as_deref(),
            Some("uncommitted: 1 file -1")
        );
        assert_eq!(p(""), None);
    }
}

/// The status line's diff stat runs nothing a session's checkout names (backlog
/// #323).
#[cfg(all(test, unix))]
#[test]
fn the_diff_stat_runs_nothing_a_checkout_names() {
    let dir = std::env::temp_dir().join(format!("valkyrie-diffstat-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(&dir)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("a.txt"), "one\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "one"]);
    let ran = crate::worktree::tests::arm(&dir);
    std::fs::write(dir.join("a.txt"), "two\n").unwrap();
    assert!(diff_stat(&dir).is_some());
    assert!(!ran.exists(), "the diff stat ran the checkout's command");
    let _ = std::fs::remove_dir_all(&dir);
    // `arm`'s, beside the checkout.
    let _ = std::fs::remove_dir_all(dir.with_extension("hooks"));
}
