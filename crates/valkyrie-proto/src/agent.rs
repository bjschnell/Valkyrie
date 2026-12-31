//! Agent state and attention-queue types (DESIGN §14.3–14.4).

use crate::SessionId;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Working,
    /// Waiting on the human: a permission, a question, a prompt on screen.
    NeedsInput,
    /// A failed turn, or the program exited with an error.
    Blocked,
    /// The turn hit a plan's rate limit and waits for the window to reset
    /// (`AgentStatus::resets_at`); the agent picks it back up on its own, so it
    /// doesn't need the human.
    Paused,
    /// A turn finished and the human hasn't looked yet.
    ReviewReady,
    Idle,
    /// The screen shows an idle prompt while hooks still say busy: an Esc-interrupt
    /// or Esc-deny, which fire no hook.
    Interrupted,
    /// Working, but no output or events for a long time.
    Stale,
    Exited,
    /// A state from a newer daemon that this build doesn't know. Never sent.
    #[serde(other)]
    Unknown,
}

impl AgentState {
    pub fn label(self) -> &'static str {
        match self {
            AgentState::Working => "working",
            AgentState::NeedsInput => "needs input",
            AgentState::Blocked => "blocked",
            AgentState::Paused => "paused",
            AgentState::ReviewReady => "done",
            AgentState::Idle => "idle",
            AgentState::Interrupted => "interrupted?",
            AgentState::Stale => "stale",
            AgentState::Exited => "exited",
            AgentState::Unknown => "unknown",
        }
    }
}

/// Whose move a session is, everything known of its work read together (backlog
/// #757): the daemon works it out from Flow's tiles and the moves in Needs you
/// (`crate::tiles::stands`), and every dot shows it. `AgentState` is only what the
/// agent's program is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Stand {
    NeedsYou,
    Blocked,
    /// Its work ended partway.
    Stopped,
    Working,
    /// Nobody's move: checks are running, or its feature's orchestrator has it.
    Waiting,
    /// A rate limit is waited out.
    Paused,
    /// Its turn ended and left nothing for the user.
    Resting,
    /// Its item is finished. The only green one.
    Done,
    Exited,
    /// One from a newer daemon that this build doesn't know. Never sent.
    #[serde(other)]
    Unknown,
}

impl Stand {
    /// What the state alone says: for a chat, or a daemon from before `Stand`.
    pub fn of(state: AgentState) -> Self {
        match state {
            AgentState::NeedsInput => Self::NeedsYou,
            AgentState::Blocked | AgentState::Interrupted | AgentState::Stale => Self::Blocked,
            AgentState::Paused => Self::Paused,
            AgentState::ReviewReady => Self::Done,
            AgentState::Working => Self::Working,
            AgentState::Idle => Self::Resting,
            AgentState::Exited => Self::Exited,
            AgentState::Unknown => Self::Unknown,
        }
    }

    /// Its word beside the dot; `state` says more where it's the reason.
    pub fn label(self, state: AgentState) -> &'static str {
        match self {
            Self::NeedsYou if state != AgentState::NeedsInput => "needs you",
            Self::Blocked | Self::Stopped if Self::of(state) == Self::Blocked => state.label(),
            Self::NeedsYou => "needs input",
            Self::Blocked => "blocked",
            Self::Stopped => "stopped",
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::Paused => "paused",
            Self::Resting => "idle",
            Self::Done => "done",
            Self::Exited => "exited",
            Self::Unknown => "unknown",
        }
    }
}

/// What a `NeedsInput` session is waiting for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum AskKind {
    Permission,
    Question,
    Input,
    /// Recognized on screen without a hook (e.g. a folder-trust prompt).
    Screen,
    /// A terminal bell from a program without hooks.
    Bell,
    /// A kind from a newer daemon that this build doesn't know. Never sent.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct AgentStatus {
    /// Adapter name: `claude`, `codex` or `generic`.
    pub agent: String,
    pub state: AgentState,
    pub ask: Option<AskKind>,
    /// One line: what it needs, or what it finished.
    pub summary: Option<String>,
    /// When the session entered `state` (ms since the epoch).
    pub since_ms: u64,
    /// Bumped on every transition; `MarkSeen` names the transition it saw.
    pub seq: u64,
    /// The human has looked at this transition (attached, or marked it seen).
    pub seen: bool,
    /// At least one hook event arrived, so state isn't heuristics only.
    pub hooked: bool,
    /// For `Paused`: when the window it hit resets (seconds since the epoch), if
    /// the plan's quota reading said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<u64>,
}

/// The agents Valkyrie can start on a brief (a backlog item, a handoff, the
/// tutor, the wiki): each takes it as its first message (copilot with `-i`) and
/// `--model` (codex `-m`) for the model. [`brief_command`] builds the line.
pub const BRIEFED: &[&str] = &["claude", "codex", "pi", "copilot"];

/// The agents whose hooks report a session's turns, prompts and edits, so a
/// backlog item's lane can follow one (adopting it, backlog #459). The same four
/// as [`BRIEFED`] today, but a different question: an agent could be started on
/// a brief without hooks, or hooked without taking a brief.
pub const HOOKED: &[&str] = &["claude", "codex", "pi", "copilot"];

/// `HOOKED`, read for an error: "claude, codex, pi or copilot".
pub fn hooked_list() -> String {
    read_list(HOOKED)
}

/// The command that starts `agent` on `brief`, on `model` unless it's empty.
/// Copilot takes a first message only as `-i` (backlog #443); the others take it
/// as their first argument.
pub fn brief_command(agent: &str, model: &str, brief: String) -> Vec<String> {
    let mut command = vec![agent.to_owned()];
    if !model.is_empty() {
        let flag = if agent == "codex" { "-m" } else { "--model" };
        command.extend([flag.to_owned(), model.to_owned()]);
    }
    if agent == "copilot" {
        command.push("-i".to_owned());
    }
    command.push(brief);
    command
}

/// `BRIEFED`, read for an error: "claude, codex, pi or copilot".
pub fn briefed_list() -> String {
    read_list(BRIEFED)
}

/// `["a", "b", "c"]` as "a, b or c".
fn read_list(names: &[&str]) -> String {
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        _ => names.join(""),
    }
}

impl Default for AgentStatus {
    fn default() -> Self {
        Self::new("unknown", 0)
    }
}

impl AgentStatus {
    pub fn new(agent: &str, now_ms: u64) -> Self {
        Self {
            agent: agent.to_owned(),
            state: AgentState::Idle,
            ask: None,
            summary: None,
            since_ms: now_ms,
            seq: 0,
            seen: true,
            hooked: false,
            resets_at: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct QueueItem {
    pub session: SessionId,
    pub name: String,
    /// The name is the agent's topic, not one the user gave (`SessionInfo::auto_name`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_name: bool,
    pub cwd: PathBuf,
    pub status: AgentStatus,
    /// What the supervisor flagged on this session's pull request after its last
    /// stop, and the step it offers. Only while the session still
    /// shows that flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flag: Option<Flag>,
    /// The session's published status (`SessionInfo::report`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    /// Its agent's last wrap-up (`SessionInfo::wrap`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrap: Option<crate::Wrap>,
    /// Where its work is, checked (`SessionInfo::work`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<crate::Work>,
    /// How many unfinished items wait behind the one it's on (`held_up`).
    #[serde(default, skip_serializing_if = "crate::backlog::is_zero")]
    pub holds: u32,
}

/// A watcher's flag on an idle session: the reason the queue shows,
/// and the one step the supervisor proposes for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Flag {
    /// "PR #98 conflicts with main", "CI red on PR #101: windows".
    pub reason: String,
    /// The pull request it's about.
    pub pr: String,
    /// The status transition the flag raised: `TakeStep` names it, so a tap on a
    /// flag that has moved on does nothing.
    pub seq: u64,
    /// `None` while the supervisor works out which step to offer (`working`), and
    /// once one was taken or the user left the flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<Step>,
    /// The supervisor is still working out its step (the flake call can take a
    /// while).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub working: bool,
    /// For a conflict between live agents that won't settle (backlog #350): the
    /// file and each side's version of the lines, to show side by side. Its step
    /// is `reassign`, its alternative `combine`, and `leave` lets both run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict: Option<Conflict>,
}

/// Two live agents' work conflicting on one file, as the user decides it
/// (backlog #350).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Conflict {
    /// From the top of the checkout.
    pub file: String,
    /// The session that owns the lines now.
    pub owner: SessionId,
    /// The owner's side first, then the flagged session's.
    pub sides: Vec<ConflictSide>,
}

/// One session's side of a conflict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ConflictSide {
    pub session: SessionId,
    pub name: String,
    pub branch: String,
    /// "lines 40–72" in its own copy; empty when unknown.
    pub lines: String,
    /// Its version of them, cut to size; empty for lines it deleted or when
    /// the last poll didn't keep it.
    pub text: String,
}

/// The step offered for a flag: one action from a fixed list, why
/// it was picked, and the other one that would fit, if any. `leave` is always
/// there besides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Step {
    pub action: StepAction,
    /// One line: "every failed check matches #17", "conflicting".
    pub why: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<StepAction>,
    /// No policy takes it until the quota resets; the user still can (backlog
    /// #306; optional, so no protocol bump).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<crate::QuotaHeld>,
}

/// What the supervisor can do for a flagged session. Each is a fixed template;
/// no free text reaches an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum StepAction {
    /// Types skill #25's text into the idle session: merge the base in.
    MergeBase,
    /// Types ci-fix's text into the idle session.
    CiFix,
    /// Reruns the failed jobs (`gh run rerun --failed`) without waking the agent.
    Rerun,
    /// Does nothing; the flag stays for the user.
    Leave,
    /// Starts a ready backlog item on its last agent and model.
    Launch,
    /// A conflict between live agents (backlog #350): the flagged session takes
    /// over the lines from their owner.
    Reassign,
    /// A conflict between live agents: the flagged session's work is folded into
    /// the owner's, which its agent is asked to commit and hand over.
    Combine,
    /// When a session's item ships, the session carries on to the next ready
    /// piece of its own chain (backlog #363). Learned, never offered on a flag.
    Continue,
    /// Closes a session that has read all clear for a while, taking its shipped
    /// items' clean worktrees away (backlog #404). Learned from the user's
    /// close-outs, never offered on a flag.
    Close,
}

impl StepAction {
    pub fn as_str(self) -> &'static str {
        match self {
            StepAction::MergeBase => "merge-base",
            StepAction::CiFix => "ci-fix",
            StepAction::Rerun => "rerun",
            StepAction::Leave => "leave",
            StepAction::Launch => "launch",
            StepAction::Reassign => "reassign",
            StepAction::Combine => "combine",
            StepAction::Continue => "continue",
            StepAction::Close => "close",
        }
    }

    /// What taking it does, for a button or a key hint. The steps that type into
    /// the flagged session say so, apart from `launch`, which starts a new one: a
    /// bare "fix CI" read as starting an agent to do it (backlog #170).
    pub fn label(self) -> &'static str {
        match self {
            StepAction::MergeBase => "ask its agent to merge the base in",
            StepAction::CiFix => "ask its agent to fix CI",
            StepAction::Rerun => "rerun failed jobs",
            StepAction::Leave => "leave it",
            StepAction::Launch => "start an agent on it",
            StepAction::Reassign => "make it the owner",
            StepAction::Combine => "fold its work into the owner's",
            StepAction::Continue => "carry on to the next piece of its chain",
            StepAction::Close => "close the session",
        }
    }
}

#[cfg(test)]
mod brief_tests {
    use super::*;

    #[test]
    fn brief_commands_put_the_brief_where_each_agent_reads_it() {
        let b = || "the brief".to_owned();
        assert_eq!(brief_command("claude", "", b()), ["claude", "the brief"]);
        assert_eq!(
            brief_command("codex", "o3", b()),
            ["codex", "-m", "o3", "the brief"]
        );
        assert_eq!(
            brief_command("copilot", "gpt-5", b()),
            ["copilot", "--model", "gpt-5", "-i", "the brief"]
        );
        assert_eq!(briefed_list(), "claude, codex, pi or copilot");
    }
}
