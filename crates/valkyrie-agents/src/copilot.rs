//! GitHub Copilot CLI (`copilot`, backlog #138). Its user hooks live in
//! `~/.copilot/hooks/*.json` (or `$COPILOT_HOME/hooks/`), every file merged;
//! Valkyrie owns `valkyrie.json` there whole, written by `valk setup copilot`.
//! Hooks load when the CLI starts.
//!
//! The file uses PascalCase event keys (`SessionStart`, `Stop`, …), which make
//! Copilot (1.0.6 and later) send Claude-style snake_case payloads carrying
//! `hook_event_name` and `session_id`. Everything here is from GitHub's docs
//! (doc 27, read 2026-12-16 against Copilot CLI 1.0.127) and has not been checked
//! against a live binary: field names marked "guessed" below are the snake_case
//! form of what the docs name in camelCase.
//!
//! Copilot fires no event when the user interrupts a turn, so the screen has to
//! catch that ([`Adapter::hook_gaps`]); until its idle screen is recorded,
//! nothing on screen reads as idle, and an interrupted turn stays "working".

use crate::{Adapter, AgentEvent, Screen};
use serde_json::{Value, json};

pub struct Copilot;

/// The events Valkyrie observes, as PascalCase keys. `ErrorOccurred` is the
/// PascalCase form of the docs' `errorOccurred`: guessed.
pub const EVENTS: &[&str] = &[
    "SessionStart",
    "SessionEnd",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "Stop",
    "Notification",
    "ErrorOccurred",
];

/// Events the context hook answers (ADR-0007). Copilot is documented to honour
/// `additionalContext` on session start. On `UserPromptSubmit` the docs disagree
/// (the reference says it's dropped, changelog 1.0.111 says it reaches the
/// model): wired as for Codex, untested.
pub const CONTEXT_EVENTS: &[&str] = &["SessionStart", "UserPromptSubmit"];

/// Seconds Copilot gives each hook. A timeout fails open.
const HOOK_TIMEOUT: u64 = 5;

/// The file Valkyrie owns in Copilot's hooks folder.
pub const HOOKS_FILE: &str = "valkyrie.json";

impl Adapter for Copilot {
    fn name(&self) -> &'static str {
        "copilot"
    }

    fn normalize(&self, p: &Value) -> Vec<AgentEvent> {
        normalize(p).into_iter().collect()
    }

    fn scan(&self, screen: &str) -> Option<Screen> {
        scan(screen)
    }

    fn hook_gaps(&self) -> bool {
        true
    }

    fn restore(&self, command: &[String], conversation: Option<&str>) -> Option<Vec<String>> {
        crate::restore::copilot(command, conversation)
    }
}

fn normalize(p: &Value) -> Option<AgentEvent> {
    use AgentEvent as E;
    let event = p["hook_event_name"].as_str()?;
    // A subagent's events, other than its tool calls (`agent_id`: guessed, as
    // Claude names it).
    if p.get("agent_id").is_some_and(|v| !v.is_null())
        && !matches!(event, "PreToolUse" | "PostToolUse" | "PostToolUseFailure")
    {
        return None;
    }
    Some(match event {
        "SessionStart" => match p["source"].as_str() {
            Some("startup" | "resume" | "new") => E::SessionStarted,
            _ => return None,
        },
        "SessionEnd" => E::SessionEnded,
        "UserPromptSubmit" => E::PromptSubmitted,
        "PreToolUse" => E::ToolStarted,
        "PostToolUse" | "PostToolUseFailure" => E::ToolFinished,
        // Valkyrie's hook blocked this stop and the turn goes on, as for Codex.
        // `valk hook copilot` doesn't block stops yet, so this is for later.
        "Stop" if !p["valk_continued"].is_null() => return None,
        // The payload carries no message text, so no summary.
        "Stop" => E::TurnEnded { summary: None },
        // `notification_type` and `message`: guessed.
        "Notification" => match p["notification_type"].as_str()? {
            "permission_prompt" => E::PermissionAsked {
                summary: message(p).unwrap_or_else(|| "Copilot asks for permission".into()),
            },
            "elicitation_dialog" => {
                let summary = message(p).unwrap_or_else(|| "Copilot asks a question".into());
                E::QuestionAsked {
                    summary,
                    questions: Vec::new(),
                }
            }
            _ => return None,
        },
        // `recoverable` and `error` (an object with `message`, or a string): guessed.
        "ErrorOccurred" if p["recoverable"] == false => E::TurnFailed {
            summary: crate::summary::truncate(
                p["error"]["message"]
                    .as_str()
                    .or_else(|| p["error"].as_str())
                    .unwrap_or("Copilot stopped on an error"),
            ),
        },
        _ => return None,
    })
}

fn message(p: &Value) -> Option<String> {
    p["message"]
        .as_str()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(crate::summary::truncate)
}

/// From the docs' wording, unverified: the folder trust prompt and the tool
/// approval dialog. Kept loose, since the exact text isn't recorded. The busy
/// and idle screens aren't documented, so neither is matched.
fn scan(screen: &str) -> Option<Screen> {
    let flat = crate::flatten(screen);
    let has = |needle: &str| flat.contains(needle);
    if has("trust the files in this location") || has("remember this folder") {
        return Some(Screen::Prompt {
            summary: "Copilot asks whether to trust this folder".into(),
        });
    }
    if has("for the rest of the running session") || has("tell Copilot what to do differently") {
        return Some(Screen::Prompt {
            summary: "Copilot asks to run a tool".into(),
        });
    }
    None
}

/// The whole of `valkyrie.json`: `command` (which observes every event) on each
/// of [`EVENTS`], and `context` (which adds context) on [`CONTEXT_EVENTS`]. The
/// file is Valkyrie's alone, so installing writes the same text every time.
pub fn hooks_file(command: &str, context: &str) -> Value {
    let entry =
        |command: &str| json!({"type": "command", "bash": command, "timeoutSec": HOOK_TIMEOUT});
    let mut hooks = serde_json::Map::new();
    for event in EVENTS {
        let mut list = vec![entry(command)];
        if CONTEXT_EVENTS.contains(event) {
            list.push(entry(context));
        }
        hooks.insert((*event).to_owned(), Value::Array(list));
    }
    json!({"version": 1, "hooks": hooks})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AgentEvent as E;

    /// Payloads built from the field lists in doc 27, in their snake_case form.
    #[test]
    fn maps_the_documented_events() {
        let n = |v: Value| normalize(&v);
        for source in ["startup", "resume", "new"] {
            assert_eq!(
                n(
                    json!({"hook_event_name": "SessionStart", "source": source, "session_id": "s1", "cwd": "/r"})
                ),
                Some(E::SessionStarted)
            );
        }
        assert_eq!(
            n(json!({"hook_event_name": "SessionStart", "source": "other"})),
            None
        );
        assert_eq!(
            n(json!({"hook_event_name": "SessionEnd", "reason": "user_exit"})),
            Some(E::SessionEnded)
        );
        assert_eq!(
            n(json!({"hook_event_name": "UserPromptSubmit", "prompt": "fix it"})),
            Some(E::PromptSubmitted)
        );
        assert_eq!(
            n(
                json!({"hook_event_name": "PreToolUse", "tool_name": "bash", "tool_input": {"command": "ls"}})
            ),
            Some(E::ToolStarted)
        );
        for event in ["PostToolUse", "PostToolUseFailure"] {
            assert_eq!(
                n(json!({"hook_event_name": event, "tool_name": "bash"})),
                Some(E::ToolFinished)
            );
        }
        assert_eq!(
            n(
                json!({"hook_event_name": "Stop", "transcript_path": "/t", "stop_hook_active": false})
            ),
            Some(E::TurnEnded { summary: None })
        );
        assert_eq!(
            n(json!({"hook_event_name": "Stop", "valk_continued": {"template": "wrap"}})),
            None
        );
        assert_eq!(
            n(
                json!({"hook_event_name": "Notification", "notification_type": "permission_prompt",
                       "message": "Copilot needs permission to run bash"})
            ),
            Some(E::PermissionAsked {
                summary: "Copilot needs permission to run bash".into()
            })
        );
        assert_eq!(
            n(json!({"hook_event_name": "Notification", "notification_type": "permission_prompt"})),
            Some(E::PermissionAsked {
                summary: "Copilot asks for permission".into()
            })
        );
        assert_eq!(
            n(
                json!({"hook_event_name": "Notification", "notification_type": "elicitation_dialog",
                       "message": "Which branch?"})
            ),
            Some(E::QuestionAsked {
                summary: "Which branch?".into(),
                questions: Vec::new()
            })
        );
        assert_eq!(
            n(json!({"hook_event_name": "Notification", "notification_type": "agent_idle"})),
            None
        );
        assert_eq!(
            n(
                json!({"hook_event_name": "ErrorOccurred", "recoverable": false,
                       "error": {"message": "model unavailable"}, "error_context": "model_call"})
            ),
            Some(E::TurnFailed {
                summary: "model unavailable".into()
            })
        );
        assert_eq!(
            n(json!({"hook_event_name": "ErrorOccurred", "recoverable": false, "error": "boom"})),
            Some(E::TurnFailed {
                summary: "boom".into()
            })
        );
        assert_eq!(
            n(
                json!({"hook_event_name": "ErrorOccurred", "recoverable": true, "error": {"message": "retrying"}})
            ),
            None
        );
        // A subagent's tool calls count; nothing else from it does.
        assert_eq!(
            n(json!({"hook_event_name": "PreToolUse", "agent_id": "sub-1"})),
            Some(E::ToolStarted)
        );
        assert_eq!(
            n(json!({"hook_event_name": "Stop", "agent_id": "sub-1"})),
            None
        );
        assert_eq!(n(json!({"prompt": "no event name"})), None);
    }

    #[test]
    fn scans_the_documented_prompts_only() {
        let trust = "Do you trust the files in this folder?\n\
                     You should only proceed if you trust the files in this location.\n\
                     1. Yes\n 2. Yes, and remember this folder for future sessions\n 3. No (Esc)";
        assert_eq!(
            scan(trust),
            Some(Screen::Prompt {
                summary: "Copilot asks whether to trust this folder".into()
            })
        );
        let approval = "Run this command?\n 1. Yes\n 2. Yes, and approve `git` for the rest of\n   the running session\n 3. No, and tell Copilot what to do differently (Esc)";
        assert_eq!(
            scan(approval),
            Some(Screen::Prompt {
                summary: "Copilot asks to run a tool".into()
            })
        );
        assert_eq!(scan("> fix the login bug"), None);
        assert!(Copilot.hook_gaps());
    }

    #[test]
    fn the_hooks_file_is_whole_and_stable() {
        let cmd = "'/bin/valk' hook copilot 2>/dev/null || true";
        let ctx = "'/bin/valk' context-hook copilot 2>/dev/null || true";
        let doc = hooks_file(cmd, ctx);
        assert_eq!(doc, hooks_file(cmd, ctx));
        assert_eq!(doc["version"], 1);
        let hooks = doc["hooks"].as_object().unwrap();
        assert_eq!(hooks.len(), EVENTS.len());
        for event in EVENTS {
            let list = hooks[*event].as_array().unwrap();
            assert_eq!(list[0]["type"], "command");
            assert_eq!(list[0]["bash"], cmd);
            assert_eq!(list[0]["timeoutSec"], HOOK_TIMEOUT);
            let context = CONTEXT_EVENTS.contains(event);
            assert_eq!(list.len(), if context { 2 } else { 1 }, "{event}");
            if context {
                assert_eq!(list[1]["bash"], ctx);
            }
        }
    }

    #[test]
    fn conversation_is_the_session_id() {
        assert_eq!(
            Copilot.conversation(&json!({"session_id": "0b5f-uuid"})),
            Some("0b5f-uuid".into())
        );
    }
}
