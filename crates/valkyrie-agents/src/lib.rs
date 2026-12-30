//! Agent adapters, per-session state tracking and queue ranking (DESIGN §14,
//! ADR-0005). Pure logic: no I/O, no clocks; the daemon feeds it events and time.

mod claude;
pub mod codex;
pub mod copilot;
pub mod pi;
mod restore;
pub mod summary;
mod tracker;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use valkyrie_proto::{AgentState, AgentStatus, AskKind, QueueItem, Row};

pub use claude::{
    PLUGIN_DIR as CLAUDE_PLUGIN_DIR, ambient_commands, install_ambient, quota_window,
    rate_limit_window, remove_ambient, statusline_quota,
};
pub use tracker::{DENY_AFTER_MS, INTERRUPT_AFTER_MS, STALE_AFTER_MS, Tracker};

/// What adapters normalize hook payloads (and PTY signals) into.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "e", rename_all = "snake_case")]
pub enum AgentEvent {
    SessionStarted,
    SessionEnded,
    PromptSubmitted,
    ToolStarted,
    ToolFinished,
    PermissionAsked {
        summary: String,
    },
    QuestionAsked {
        summary: String,
        /// Every question of the call, in order, whitespace collapsed: the dialog
        /// shows them one at a time with no hook between.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        questions: Vec<String>,
    },
    InputAsked {
        summary: String,
    },
    /// A permission notification; trails `PermissionAsked` in Claude Code.
    PermissionNotified {
        summary: String,
    },
    TurnEnded {
        summary: Option<String>,
    },
    TurnFailed {
        summary: String,
    },
    /// The turn hit a plan's rate limit that resets on its own (not spent credits).
    /// `window` says which, as the agent words it ("5-hour limit"); `resets_at`
    /// (seconds since the epoch) is the daemon's, from the quota reading.
    RateLimited {
        window: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resets_at: Option<u64>,
    },
    Interrupted,
    Bell,
    Exited {
        code: Option<i32>,
    },
}

/// What the visible screen says, when an adapter recognizes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    /// A prompt waiting on the human (trust prompt, permission dialog).
    Prompt {
        summary: String,
    },
    Busy,
    /// An automatic reviewer is deciding a permission request (Codex
    /// `approvals_reviewer = "auto_review"`); no human is needed unless it hands the
    /// request over with a dialog.
    Reviewing,
    /// The turn is over, but work it started (background shells or agents) is still
    /// running and the agent will pick it back up.
    Background,
    /// The agent's input prompt, ready for the next message.
    Idle,
}

pub trait Adapter: Send + Sync {
    fn name(&self) -> &'static str;
    /// Rewrites the command line before spawn, e.g. to register hooks. `hook_exe` is
    /// the valk binary the hooks should run; `support`, the directory holding the
    /// files the daemon wrote for this agent (pi's extension and skill).
    fn prepare(&self, _command: &mut Vec<String>, _hook_exe: &Path, _support: &Path) {}
    fn normalize(&self, payload: &Value) -> Vec<AgentEvent>;
    fn scan(&self, _screen: &str) -> Option<Screen> {
        None
    }
    /// Whether nothing is written in the agent's input box, from the screen's rows:
    /// `None` where that can't be told.
    fn box_empty(&self, _rows: &[Row]) -> Option<bool> {
        None
    }
    /// Whether some transitions fire no hook, so the screen must check for them.
    fn hook_gaps(&self) -> bool {
        false
    }
    /// The command that brings this session back after the daemon restarted, given
    /// the agent's conversation id (from its hooks). `None`: not restored.
    fn restore(&self, command: &[String], _conversation: Option<&str>) -> Option<Vec<String>> {
        restore::shell(command)
    }
    /// The agent's own conversation id in a hook payload.
    fn conversation(&self, payload: &Value) -> Option<String> {
        payload["session_id"].as_str().map(str::to_owned)
    }
}

pub struct Generic;

impl Adapter for Generic {
    fn name(&self) -> &'static str {
        "generic"
    }
    fn normalize(&self, _: &Value) -> Vec<AgentEvent> {
        Vec::new()
    }
}

/// The screen as one line with whitespace collapsed, so phrases match however the
/// agent wrapped them to the terminal width.
pub(crate) fn flatten(screen: &str) -> String {
    screen.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The adapter for a command line, by program name.
pub fn adapter_for(command: &[String]) -> &'static dyn Adapter {
    by_name(command.first().and_then(|p| program_name(p)).unwrap_or(""))
}

/// A program's name as typed: its file name, less the `.exe`, `.cmd`, `.bat` or
/// `.com` Windows adds (`C:\…\claude.exe` is `claude`).
pub fn program_name(path: &str) -> Option<&str> {
    let name = Path::new(path).file_name()?.to_str()?;
    let windows = [".exe", ".cmd", ".bat", ".com"];
    Some(
        windows
            .iter()
            .find_map(|ext| {
                let cut = name.len().checked_sub(ext.len())?;
                (name.is_char_boundary(cut) && name[cut..].eq_ignore_ascii_case(ext))
                    .then(|| &name[..cut])
            })
            .unwrap_or(name),
    )
}

/// An interactive shell (`fish`, `bash --norc`), not a command one runs (`sh -c …`).
pub fn is_shell(command: &[String]) -> bool {
    restore::shell(command).is_some()
}

/// The adapter a hook names (`valk hook <agent>`).
pub fn by_name(name: &str) -> &'static dyn Adapter {
    match name {
        "claude" => &claude::Claude,
        "codex" => &codex::Codex,
        "copilot" => &copilot::Copilot,
        "pi" => &pi::Pi,
        _ => &Generic,
    }
}

/// Whether a status belongs in the queue (DESIGN §14.4). Waiting on an answer stays
/// queued until answered; a block or a stopped turn leaves once seen. A turn that
/// just ended isn't queued for itself (backlog #359): what it leaves on you is a
/// move (`valkyrie_context::moves::live`), and with none, nothing waits on you.
pub fn queued(s: &AgentStatus) -> bool {
    match s.state {
        AgentState::NeedsInput => !(s.seen && s.ask == Some(AskKind::Bell)),
        AgentState::Blocked | AgentState::Interrupted | AgentState::Stale => !s.seen,
        // Waiting out a rate limit: the agent carries on by itself, so it shows on
        // its row, not as something that needs you.
        AgentState::ReviewReady
        | AgentState::Paused
        | AgentState::Working
        | AgentState::Idle
        | AgentState::Exited
        | AgentState::Unknown => false,
    }
}

fn rank(state: AgentState) -> u8 {
    match state {
        AgentState::NeedsInput => 0,
        AgentState::Blocked => 1,
        AgentState::ReviewReady => 2,
        AgentState::Interrupted | AgentState::Stale => 3,
        AgentState::Paused
        | AgentState::Working
        | AgentState::Idle
        | AgentState::Exited
        | AgentState::Unknown => 4,
    }
}

/// Ranked: needs input > blocked > done > interrupted/stale; oldest first, then by id.
pub fn sort_queue(items: &mut [QueueItem]) {
    items.sort_by_key(|i| (rank(i.status.state), i.status.since_ms, i.session));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(session: u32, state: AgentState, since_ms: u64) -> QueueItem {
        let mut status = AgentStatus::new("claude", since_ms);
        status.state = state;
        status.seen = false;
        QueueItem {
            session,
            name: String::new(),
            auto_name: false,
            cwd: "/".into(),
            status,
            flag: None,
            report: None,
            wrap: None,
            work: None,
        }
    }

    #[test]
    fn ranks_by_state_then_age_then_id() {
        let mut items = vec![
            item(1, AgentState::ReviewReady, 5),
            item(2, AgentState::NeedsInput, 9),
            item(3, AgentState::Stale, 1),
            item(4, AgentState::NeedsInput, 3),
            item(5, AgentState::Blocked, 7),
            item(6, AgentState::Interrupted, 1),
        ];
        sort_queue(&mut items);
        let order: Vec<u32> = items.iter().map(|i| i.session).collect();
        assert_eq!(order, [4, 2, 5, 1, 3, 6]);
    }

    #[test]
    fn seen_clears_everything_except_an_open_question() {
        let mut s = AgentStatus::new("claude", 0);
        s.seen = true;
        s.state = AgentState::ReviewReady;
        assert!(!queued(&s));
        s.state = AgentState::NeedsInput;
        s.ask = Some(AskKind::Permission);
        assert!(queued(&s));
        s.ask = Some(AskKind::Bell);
        assert!(!queued(&s));
        s.seen = false;
        assert!(queued(&s));
        s.state = AgentState::Working;
        assert!(!queued(&s));
    }

    #[test]
    fn a_finished_turn_is_never_queued_for_itself() {
        let mut s = AgentStatus::new("claude", 0);
        s.state = AgentState::ReviewReady;
        for seen in [false, true] {
            s.seen = seen;
            assert!(!queued(&s));
        }
    }

    #[test]
    fn a_paused_session_is_never_queued() {
        let mut s = AgentStatus::new("claude", 0);
        s.state = AgentState::Paused;
        for seen in [false, true] {
            s.seen = seen;
            assert!(!queued(&s));
        }
    }

    #[test]
    fn picks_adapters_by_program_name() {
        let cmd = |s: &str| vec![s.to_string()];
        assert_eq!(
            adapter_for(&cmd("/home/u/.local/bin/claude")).name(),
            "claude"
        );
        assert_eq!(adapter_for(&cmd("codex")).name(), "codex");
        assert_eq!(adapter_for(&cmd("/usr/bin/pi")).name(), "pi");
        assert_eq!(adapter_for(&cmd("copilot.cmd")).name(), "copilot");
        assert_eq!(adapter_for(&cmd("bash")).name(), "generic");
        assert_eq!(adapter_for(&[]).name(), "generic");
    }
}
