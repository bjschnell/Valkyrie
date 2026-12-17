//! GitHub Copilot CLI (`copilot`, backlog #138). Its user hooks live in
//! `~/.copilot/hooks/*.json` (or `$COPILOT_HOME/hooks/`), every file merged;
//! Valkyrie owns `valkyrie.json` there whole, written by `valk setup copilot`.
//! Hooks load when the CLI starts.
//!
//! The file uses PascalCase event keys (`SessionStart`, `Stop`, …), which make
//! Copilot send Claude-style snake_case payloads carrying `hook_event_name` and
//! `session_id`. Checked against a live Copilot CLI 1.0.128 (backlog #442): the
//! fixtures under `tests/fixtures/copilot_*.txt` are its screens.
//!
//! What the recording showed:
//! - `SessionStart` fires with the first prompt, not at launch, with source `new`.
//! - Tools are named as Claude Code names them (`Read`, `Edit`, `Bash`, …).
//! - A notification carries `sessionId` (camelCase) beside `notification_type`.
//! - `Stop` has no reply text; [`final_answer`] reads it from the transcript.
//! - An interrupt (ctrl+c) fires no hook at all, so the screen catches it
//!   ([`Adapter::hook_gaps`]): its idle composer is matched.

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

/// Events the context hook answers (ADR-0007): decisions at session start, what
/// other sessions are doing with each prompt, and the decisions scoped to a file
/// before a tool reads or edits it (ADR-0014 §2). Copilot reads a top-level
/// `additionalContext` from all three (checked live, backlog #442/#444).
pub const CONTEXT_EVENTS: &[&str] = &["SessionStart", "UserPromptSubmit", "PreToolUse"];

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

    /// `session_id`, or `sessionId` on a notification.
    fn conversation(&self, payload: &Value) -> Option<String> {
        payload["session_id"]
            .as_str()
            .or_else(|| payload["sessionId"].as_str())
            .map(str::to_owned)
    }
}

/// A shell call that exited non-zero, as Claude's `PostToolUseFailure` would
/// word it ("Exit code N" and the output). Copilot reports such a call as a
/// `PostToolUse` with `result_type: success`, the exit code only in the text's
/// last line, `<shellId: 0 completed with exit code 101>` (backlog #461).
pub fn failure(payload: &Value) -> Option<String> {
    if payload["hook_event_name"] != "PostToolUse"
        || !matches!(payload["tool_name"].as_str(), Some("Bash" | "PowerShell"))
    {
        return None;
    }
    let text = payload["tool_result"]["text_result_for_llm"].as_str()?;
    let (output, tail) = text
        .trim_end()
        .rsplit_once('\n')
        .unwrap_or(("", text.trim_end()));
    let code = tail
        .trim()
        .strip_prefix("<shellId: ")?
        .split_once(" completed with exit code ")?
        .1
        .strip_suffix('>')?
        .parse::<i64>()
        .ok()?;
    (code != 0).then(|| format!("Exit code {code}\n{}", output.trim_end()))
}

/// Copilot's config directory: `$COPILOT_HOME` when absolute, else `~/.copilot`.
pub fn home() -> std::path::PathBuf {
    std::env::var_os("COPILOT_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| valkyrie_proto::home_dir().join(".copilot"))
}

/// Where Copilot keeps conversation `id`'s transcript,
/// `<home>/session-state/<id>/events.jsonl` (backlog #469). Its hooks name it
/// only on `Stop`; the Chat view wants it from the first prompt. `None` for an
/// id that isn't a plain uuid-like name.
pub fn transcript_in(home: &std::path::Path, id: &str) -> Option<std::path::PathBuf> {
    let plain = !id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    plain.then(|| home.join("session-state").join(id).join("events.jsonl"))
}

/// How much of the end of a transcript is read for the last reply.
const TRANSCRIPT_TAIL: u64 = 512 * 1024;

/// The turn's last reply, from Copilot's `events.jsonl` (the `Stop` payload's
/// `transcript_path`): the newest `assistant.message` with text since the turn's
/// prompt, preferring its `final_answer`. Copilot runs the `Stop` hook before that
/// last message reaches the file, so it waits up to [`FINAL_WAIT`] for one.
pub fn final_answer(transcript: &std::path::Path) -> Option<String> {
    let deadline = std::time::Instant::now() + FINAL_WAIT;
    loop {
        let (reply, last) = read_reply(transcript);
        if reply.is_some() || std::time::Instant::now() >= deadline {
            return reply.or(last);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// How long [`final_answer`] waits for the turn's final answer to be written.
const FINAL_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// The turn's `final_answer`, and else its newest text.
fn read_reply(transcript: &std::path::Path) -> (Option<String>, Option<String>) {
    use std::io::{Read, Seek, SeekFrom};
    let read = || -> Option<String> {
        let mut file = std::fs::File::open(transcript).ok()?;
        let len = file.metadata().ok()?.len();
        let start = len.saturating_sub(TRANSCRIPT_TAIL);
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut tail = Vec::new();
        file.take(TRANSCRIPT_TAIL).read_to_end(&mut tail).ok()?;
        let tail = String::from_utf8_lossy(&tail).into_owned();
        // The first line may be cut: past it, unless the read started at the top.
        Some(match start {
            0 => tail,
            _ => tail
                .split_once('\n')
                .map_or("", |(_, rest)| rest)
                .to_owned(),
        })
    };
    let Some(whole) = read() else {
        return (None, None);
    };
    let mut last = None;
    for line in whole.lines().rev() {
        if !line.contains("\"assistant.") && !line.contains("\"user.message\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match v["type"].as_str() {
            // Back past this turn's prompt: what came before is another turn.
            Some("user.message") => break,
            Some("assistant.message") => {
                let text = v["data"]["content"].as_str().map(str::trim).unwrap_or("");
                if text.is_empty() {
                    continue;
                }
                if v["data"]["phase"] == "final_answer" {
                    return (Some(text.to_owned()), None);
                }
                last.get_or_insert_with(|| text.to_owned());
            }
            _ => {}
        }
    }
    (None, last)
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
        // `ci-fix` gave up on a red pull request (ADR-0013 §3): the user's now.
        "Stop" if !p["valk_ci_fix_spent"].is_null() => E::TurnFailed {
            summary: crate::claude::ci_fix_spent(&p["valk_ci_fix_spent"]),
        },
        // `valk hook copilot` adds the reply from the transcript (`final_answer`).
        "Stop" => E::TurnEnded {
            summary: p["last_assistant_message"]
                .as_str()
                .and_then(crate::summary::pick_summary_line),
        },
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
        // `recoverable` and `error` (an object with `message`, or a string): from
        // the docs; no error came up while recording.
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

/// Verified against Copilot CLI 1.0.128 recordings: the folder trust prompt
/// (asked again on every `--resume`), the approval dialog, busy, and the composer.
fn scan(screen: &str) -> Option<Screen> {
    let lines: Vec<&str> = screen.lines().map(str::trim).collect();
    let flat = crate::flatten(screen);
    let has = |needle: &str| flat.contains(needle);
    if has("Confirm folder trust") || has("Do you trust the files in this folder?") {
        return Some(Screen::Prompt {
            summary: "Copilot asks whether to trust this folder".into(),
        });
    }
    if has("tell Copilot what to do differently") {
        // "Do you want to update …?", "Do you want to run this command?"
        let summary = lines
            .iter()
            .map(|l| l.trim_matches(|c: char| c == '│' || c.is_whitespace()))
            .find(|l| l.starts_with("Do you want to") && l.ends_with('?'))
            .map_or_else(
                || "Copilot asks to run a tool".into(),
                crate::summary::truncate,
            );
        return Some(Screen::Prompt { summary });
    }
    // The status line under the composer: "○ Working · 755 B ctrl+c interrupt".
    if lines
        .iter()
        .any(|l| l.contains("Working ·") && l.contains("ctrl+c interrupt"))
    {
        return Some(Screen::Busy);
    }
    // The composer's bottom edge, which a dialog hides.
    lines
        .iter()
        .any(|l| l.starts_with("╹▀▀▀"))
        .then_some(Screen::Idle)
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
            n(
                json!({"hook_event_name": "Stop", "last_assistant_message": "Fixed `calc.py` by using addition."})
            ),
            Some(E::TurnEnded {
                summary: Some("Fixed calc.py by using addition.".into())
            })
        );
        assert_eq!(
            n(json!({"hook_event_name": "Stop", "valk_continued": {"template": "wrap"}})),
            None
        );
        assert_eq!(
            n(
                json!({"hook_event_name": "Stop", "valk_ci_fix_spent": {"pr": "https://github.com/o/r/pull/7", "blocks": 2}})
            ),
            Some(E::TurnFailed {
                summary: "CI still red on PR #7 after 2 fixes".into()
            })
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

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!(
            "{}/tests/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    /// Screens recorded from Copilot CLI 1.0.128 (backlog #442).
    #[test]
    fn scans_recorded_copilot_screens() {
        let trust = Some(Screen::Prompt {
            summary: "Copilot asks whether to trust this folder".into(),
        });
        assert_eq!(scan(&fixture("copilot_trust.txt")), trust);
        assert_eq!(
            scan(&fixture("copilot_approval.txt")),
            Some(Screen::Prompt {
                summary: "Do you want to update /run/user/1000/v442/repo/calc.py?".into()
            })
        );
        assert_eq!(
            scan(&fixture("copilot_approval_bash.txt")),
            Some(Screen::Prompt {
                summary: "Do you want to run this command?".into()
            })
        );
        assert_eq!(scan(&fixture("copilot_busy.txt")), Some(Screen::Busy));
        assert_eq!(scan(&fixture("copilot_idle.txt")), Some(Screen::Idle));
        // After ctrl+c ("Operation cancelled by user"), and a resumed session.
        assert_eq!(
            scan(&fixture("copilot_interrupted.txt")),
            Some(Screen::Idle)
        );
        assert_eq!(scan(&fixture("copilot_resumed.txt")), Some(Screen::Idle));
        assert_eq!(scan("> fix the login bug"), None);
        assert!(Copilot.hook_gaps());
    }

    #[test]
    fn the_final_answer_comes_from_the_transcript() {
        let dir = std::env::temp_dir().join(format!("valk-copilot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("events.jsonl");
        let line = |v: Value| v.to_string() + "\n";
        let older = [
            line(json!({"type": "user.message", "data": {"content": "first"}})),
            line(json!({"type": "assistant.message", "data": {"content": "Old reply.", "phase": "final_answer"}})),
            line(json!({"type": "user.message", "data": {"content": "fix it"}})),
        ]
        .concat();
        let turn = [
            line(json!({"type": "assistant.turn_start", "data": {"turnId": "0"}})),
            line(json!({"type": "assistant.message", "data": {"content": "Tracing it first.", "phase": "commentary"}})),
            line(json!({"type": "assistant.message", "data": {"content": "", "toolRequests": [{"name": "view"}]}})),
            line(json!({"type": "assistant.message", "data": {"content": "Fixed `calc.py`.", "phase": "final_answer"}})),
            line(json!({"type": "assistant.turn_end", "data": {"turnId": "3"}})),
        ]
        .concat();
        std::fs::write(&path, older.clone() + &turn).unwrap();
        assert_eq!(final_answer(&path), Some("Fixed `calc.py`.".into()));
        // No final answer (an interrupted turn): the newest commentary of this turn.
        std::fs::write(
            &path,
            older.clone() + &turn.replace("final_answer", "commentary"),
        )
        .unwrap();
        assert_eq!(final_answer(&path), Some("Fixed `calc.py`.".into()));
        // Nothing said this turn: not the turn before's reply.
        std::fs::write(&path, older).unwrap();
        assert_eq!(final_answer(&path), None);
        assert_eq!(final_answer(&dir.join("missing.jsonl")), None);
        std::fs::remove_dir_all(&dir).unwrap();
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
    fn a_conversations_transcript_is_under_session_state() {
        let home = std::path::Path::new("/h/.copilot");
        assert_eq!(
            transcript_in(home, "dd1bcb88-c63d-4886-ba69-2cae0a33edb0"),
            Some(home.join("session-state/dd1bcb88-c63d-4886-ba69-2cae0a33edb0/events.jsonl"))
        );
        assert_eq!(transcript_in(home, "../../etc"), None);
        assert_eq!(transcript_in(home, ""), None);
    }

    /// As recorded from Copilot CLI 1.0.128 (backlog #461).
    #[test]
    fn a_shell_call_that_exits_non_zero_is_a_failure() {
        let post = |text: &str| {
            json!({"hook_event_name": "PostToolUse", "tool_name": "Bash",
                   "tool_result": {"result_type": "success", "text_result_for_llm": text}})
        };
        assert_eq!(
            failure(&post(
                "error: could not find `Cargo.toml` in `/r`\n<shellId: 0 completed with exit code 101>"
            )),
            Some("Exit code 101\nerror: could not find `Cargo.toml` in `/r`".into())
        );
        assert_eq!(
            failure(&post("ok\n<shellId: 3 completed with exit code 0>")),
            None
        );
        assert_eq!(failure(&post("no footer")), None);
        let mut read = post("x\n<shellId: 0 completed with exit code 1>");
        read["tool_name"] = "Read".into();
        assert_eq!(failure(&read), None);
    }

    #[test]
    fn conversation_is_the_session_id() {
        assert_eq!(
            Copilot.conversation(&json!({"session_id": "0b5f-uuid"})),
            Some("0b5f-uuid".into())
        );
        // A notification names it in camelCase.
        assert_eq!(
            Copilot.conversation(
                &json!({"sessionId": "0b5f-uuid", "notification_type": "permission_prompt"})
            ),
            Some("0b5f-uuid".into())
        );
    }
}
