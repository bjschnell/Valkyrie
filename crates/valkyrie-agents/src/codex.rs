//! Codex. Hooks live in `~/.codex/hooks.json`, written once by `valk setup codex`
//! and trusted once with `/hooks` (ADR-0005). Same event names as Claude Code minus
//! `Notification`, plus `Interrupt`.

use crate::summary::{describe_tool, pick_summary_line};
use crate::{Adapter, AgentEvent, Screen};
use serde_json::{Value, json};

pub struct Codex;

pub const EVENTS: &[&str] = &[
    "SessionStart",
    "SessionEnd",
    "UserPromptSubmit",
    "PreToolUse",
    "PermissionRequest",
    "PostToolUse",
    "Stop",
    "Interrupt",
];
const HOOK_TIMEOUT: u64 = 5;

impl Adapter for Codex {
    fn restore(&self, command: &[String], conversation: Option<&str>) -> Option<Vec<String>> {
        crate::restore::codex(command, conversation)
    }
    fn name(&self) -> &'static str {
        "codex"
    }

    fn normalize(&self, p: &Value) -> Vec<AgentEvent> {
        normalize(p).into_iter().collect()
    }

    fn scan(&self, screen: &str) -> Option<Screen> {
        scan(screen)
    }
}

fn normalize(p: &Value) -> Option<AgentEvent> {
    use AgentEvent as E;
    if p.get("agent_id").is_some_and(|v| !v.is_null())
        && !matches!(
            p["hook_event_name"].as_str(),
            Some("PreToolUse" | "PermissionRequest" | "PostToolUse" | "PostToolUseFailure")
        )
    {
        return None;
    }
    Some(match p["hook_event_name"].as_str()? {
        "SessionStart" => match p["source"].as_str() {
            Some("startup" | "resume" | "clear") => E::SessionStarted,
            _ => return None,
        },
        "SessionEnd" => E::SessionEnded,
        "UserPromptSubmit" => E::PromptSubmitted,
        "PreToolUse" => E::ToolStarted,
        "PermissionRequest" => E::PermissionAsked {
            summary: describe_tool(p),
        },
        // The second is Valkyrie's: Codex sends no failure event, so `valk hook
        // codex` renames a PostToolUse whose call failed (see [`failure`]).
        "PostToolUse" | "PostToolUseFailure" => E::ToolFinished,
        // Valkyrie's hook blocked this stop (the wrap-up nudge, backlog #357):
        // Codex goes on in the same turn.
        "Stop" if !p["valk_continued"].is_null() => return None,
        "Stop" => E::TurnEnded {
            summary: p["last_assistant_message"]
                .as_str()
                .and_then(pick_summary_line),
        },
        "Interrupt" => E::Interrupted,
        _ => return None,
    })
}

/// Verified against Codex 0.159 recordings: trust prompt, approval dialog, the
/// auto-reviewer spinner, busy, and the composer.
fn scan(screen: &str) -> Option<Screen> {
    let lines: Vec<&str> = screen.lines().map(str::trim).collect();
    let flat = crate::flatten(screen);
    let has = |needle: &str| flat.contains(needle);
    if has("Trust this folder?") || has("Do you trust the contents of this directory") {
        return Some(Screen::Prompt {
            summary: "Codex asks whether to trust this folder".into(),
        });
    }
    if let Some(q) = lines
        .iter()
        .find(|l| l.starts_with("Would you like to") && l.ends_with('?'))
    {
        return Some(Screen::Prompt {
            summary: crate::summary::truncate(q),
        });
    }
    if has("Reviewing approval request") {
        return Some(Screen::Reviewing);
    }
    if lines
        .iter()
        .any(|l| l.to_lowercase().contains("esc to interrupt"))
    {
        return Some(Screen::Busy);
    }
    let composer = lines.iter().any(|l| match l.strip_prefix('›') {
        Some(rest) => {
            let rest = rest.trim_start();
            !rest.starts_with(|c: char| c.is_ascii_digit())
        }
        None => false,
    });
    composer.then_some(Screen::Idle)
}

/// How much of the rollout's end [`failure`] reads: the call it looks for has
/// just finished, so it's among the last lines.
const ROLLOUT_TAIL: u64 = 512 * 1024;

/// Whether the tool call `tool_use_id` failed, from the session's rollout
/// (`transcript_path`), and if so its error, in Claude's `PostToolUseFailure`
/// form: `Exit code N` then the output. Codex's PostToolUse carries only the
/// output, but its rollout has already recorded the call's `item_completed`, with
/// `status` and `exit_code`, by the time the hook runs (codex-cli 0.177, backlog
/// #395). `None` when it worked or isn't found, as when its line is longer than
/// what's read.
pub fn failure(rollout: &std::path::Path, tool_use_id: &str) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(rollout).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(ROLLOUT_TAIL);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut tail = Vec::new();
    file.take(ROLLOUT_TAIL).read_to_end(&mut tail).ok()?;
    let tail = String::from_utf8_lossy(&tail);
    let needle = format!(r#""id":"{tool_use_id}""#);
    // The first line may be cut: past it, unless the read started at the top.
    let whole = match start {
        0 => &tail[..],
        _ => tail.split_once('\n').map_or("", |(_, rest)| rest),
    };
    let item = whole
        .lines()
        .rev()
        .filter(|l| l.contains(&needle))
        .find_map(|l| {
            let v: Value = serde_json::from_str(l).ok()?;
            let item = &v["payload"]["item"];
            (v["payload"]["type"] == "item_completed" && item["id"] == tool_use_id)
                .then(|| item.clone())
        })?;
    failed(&item)
}

/// A completed item's error, if it failed.
fn failed(item: &Value) -> Option<String> {
    let code = item["exit_code"].as_i64();
    if item["status"] != "failed" && code.is_none_or(|c| c == 0) {
        return None;
    }
    let output = ["aggregated_output", "error", "output"]
        .iter()
        .find_map(|k| item[k].as_str())
        .unwrap_or_default();
    Some(match code {
        Some(code) => format!("Exit code {code}\n{output}"),
        None => output.to_owned(),
    })
}

/// `hooks.json` with our entry for every event added, replacing any older copy of
/// it (matched by `command`). Everything else in the file is kept.
/// Events the context hook answers (ADR-0007): decisions at session start, what
/// other sessions are doing with each prompt. Codex reads `additionalContext` from
/// both, as Claude Code does.
pub const CONTEXT_EVENTS: &[&str] = &["SessionStart", "UserPromptSubmit"];

/// Adds `command` (which observes every event) and `context` (which adds context
/// on `CONTEXT_EVENTS`), replacing any earlier install of either.
pub fn install_hooks(mut doc: Value, command: &str, context: &str) -> Value {
    doc = remove_hooks(doc, &[command, context]);
    if !doc.is_object() {
        doc = json!({});
    }
    if !doc["hooks"].is_object() {
        doc["hooks"] = json!({});
    }
    let entry = |command: &str| json!({ "hooks": [{ "type": "command", "command": command, "timeout": HOOK_TIMEOUT }] });
    for event in EVENTS {
        let groups = &mut doc["hooks"][*event];
        if !groups.is_array() {
            *groups = json!([]);
        }
        let groups = groups.as_array_mut().unwrap();
        groups.push(entry(command));
        if CONTEXT_EVENTS.contains(event) {
            groups.push(entry(context));
        }
    }
    doc
}

/// `hooks.json` without any hook running `command`, or the hook of a build from before
/// the rename to Valkyrie (binary `overseer`); emptied groups and events go too.
pub fn remove_hooks(doc: Value, commands: &[&str]) -> Value {
    remove_where(doc, |c| commands.contains(&c) || is_pre_rename(c))
}

/// `doc` without the hooks whose command `gone` accepts; emptied groups and events
/// go too. Everything else is kept.
pub(crate) fn remove_where(mut doc: Value, gone: impl Fn(&str) -> bool) -> Value {
    let Some(hooks) = doc.get_mut("hooks").and_then(Value::as_object_mut) else {
        return doc;
    };
    for groups in hooks.values_mut() {
        let Some(list) = groups.as_array_mut() else {
            continue;
        };
        list.retain_mut(|group| {
            let Some(inner) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                return true;
            };
            let before = inner.len();
            inner.retain(|h| !h["command"].as_str().is_some_and(&gone));
            !(before > 0 && inner.is_empty())
        });
    }
    hooks.retain(|_, groups| groups.as_array().is_none_or(|g| !g.is_empty()));
    doc
}

/// Valkyrie's own entries from another install: the pre-rename `overseer`, or a
/// `valk` that has moved since. Replaced, so a moved binary doesn't leave hooks
/// running twice.
fn is_pre_rename(command: &str) -> bool {
    command.ends_with("/overseer' hook codex 2>/dev/null || true")
        || command.ends_with("/valk' hook codex 2>/dev/null || true")
        || command.ends_with("/valk' context-hook codex 2>/dev/null || true")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AgentEvent as E;

    fn completed(id: &str, status: &str, code: Option<i64>, output: &str) -> String {
        json!({"type": "event_msg", "payload": {"type": "item_completed", "item": {
            "type": "CommandExecution", "id": id, "status": status,
            "aggregated_output": output, "exit_code": code}}})
        .to_string()
    }

    #[test]
    fn a_failed_call_is_read_from_the_end_of_the_rollout() {
        let dir = std::env::temp_dir().join(format!("valk-codex-fail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rollout = dir.join("rollout.jsonl");
        let filler = format!(r#"{{"type":"response_item","pad":"{}"}}"#, "x".repeat(4000));
        let mut lines: Vec<String> = (0..200).map(|_| filler.clone()).collect();
        lines.push(completed("exec-old", "failed", Some(1), "too far back"));
        lines.extend((0..200).map(|_| filler.clone()));
        lines.push(completed("exec-1", "failed", Some(2), "ls: cannot access"));
        // Its id quoted in a later message isn't the item.
        lines.push(r#"{"type":"response_item","text":"\"id\":\"exec-1\""}"#.into());
        lines.push(completed("exec-2", "completed", Some(0), "fine"));
        lines.push(completed("mcp-3", "failed", None, "server gone"));
        std::fs::write(&rollout, lines.join("\n") + "\n").unwrap();
        assert_eq!(
            failure(&rollout, "exec-1").as_deref(),
            Some("Exit code 2\nls: cannot access")
        );
        assert_eq!(failure(&rollout, "exec-2"), None);
        assert_eq!(failure(&rollout, "mcp-3").as_deref(), Some("server gone"));
        // Past the tail it reads, or not there at all: no signal.
        assert_eq!(failure(&rollout, "exec-old"), None);
        assert_eq!(failure(&rollout, "exec-9"), None);
        assert_eq!(failure(&dir.join("missing.jsonl"), "exec-1"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn maps_events_including_interrupt() {
        let n = |v: Value| normalize(&v);
        assert_eq!(
            n(json!({"hook_event_name": "Interrupt", "turn_id": "t"})),
            Some(E::Interrupted)
        );
        assert_eq!(
            n(
                json!({"hook_event_name": "PermissionRequest", "tool_name": "shell",
                     "tool_input": {"description": "run cargo test"}})
            ),
            Some(E::PermissionAsked {
                summary: "Permission: shell run cargo test".into()
            })
        );
        assert_eq!(
            n(json!({"hook_event_name": "Stop", "last_assistant_message": "All tests pass."})),
            Some(E::TurnEnded {
                summary: Some("All tests pass.".into())
            })
        );
        assert_eq!(
            n(json!({"hook_event_name": "SubagentStop", "agent_id": "x"})),
            None
        );
        assert_eq!(
            n(json!({"hook_event_name": "Stop", "valk_continued": {"template": "wrap"}})),
            None
        );
    }

    #[test]
    fn scans_the_recorded_trust_prompt() {
        let text = std::fs::read_to_string(format!(
            "{}/tests/fixtures/codex_trust.txt",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        assert_eq!(
            scan(&text),
            Some(Screen::Prompt {
                summary: "Codex asks whether to trust this folder".into()
            })
        );
        assert_eq!(
            scan("• Working (3s • esc to interrupt)"),
            Some(Screen::Busy)
        );
    }

    #[test]
    fn scans_recorded_codex_screens() {
        let fixture = |name: &str| {
            std::fs::read_to_string(format!(
                "{}/tests/fixtures/{name}",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap()
        };
        assert_eq!(
            scan(&fixture("codex_approval.txt")),
            Some(Screen::Prompt {
                summary: "Would you like to run the following command?".into()
            })
        );
        // The auto-reviewer's spinner also says "esc to interrupt".
        assert_eq!(
            scan(&fixture("codex_reviewing.txt")),
            Some(Screen::Reviewing)
        );
        assert_eq!(scan(&fixture("codex_busy.txt")), Some(Screen::Busy));
        assert_eq!(scan(&fixture("codex_idle.txt")), Some(Screen::Idle));
    }

    #[test]
    fn install_is_idempotent_and_keeps_foreign_hooks() {
        let cmd = "'/bin/valk' hook codex";
        let ctx = "'/bin/valk' context-hook codex";
        let foreign = json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "notify"}]}]},
                             "other": 1});
        let once = install_hooks(foreign.clone(), cmd, ctx);
        let twice = install_hooks(once.clone(), cmd, ctx);
        assert_eq!(once, twice);
        assert_eq!(once["other"], 1);
        assert_eq!(once["hooks"]["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(once["hooks"]["Interrupt"][0]["hooks"][0]["command"], cmd);
        assert_eq!(once["hooks"]["Interrupt"].as_array().unwrap().len(), 1);
        for event in CONTEXT_EVENTS {
            assert_eq!(once["hooks"][event][1]["hooks"][0]["command"], ctx);
        }
        assert_eq!(remove_hooks(once.clone(), &[cmd, ctx]), foreign);

        // A pre-rename install is replaced, not left running beside ours.
        let pre = "'/r/target/release/overseer' hook codex 2>/dev/null || true";
        let upgraded = install_hooks(install_hooks(foreign.clone(), pre, ctx), cmd, ctx);
        assert_eq!(upgraded, once);
        // A valk that moved: its old entries go.
        let moved = install_hooks(
            foreign.clone(),
            "'/old/valk' hook codex 2>/dev/null || true",
            "'/old/valk' context-hook codex 2>/dev/null || true",
        );
        let new_cmd = "'/new/valk' hook codex 2>/dev/null || true";
        let new_ctx = "'/new/valk' context-hook codex 2>/dev/null || true";
        assert_eq!(
            install_hooks(moved, new_cmd, new_ctx),
            install_hooks(foreign.clone(), new_cmd, new_ctx)
        );
        assert_eq!(
            install_hooks(Value::Null, cmd, ctx)["hooks"]
                .as_object()
                .unwrap()
                .len(),
            EVENTS.len()
        );
    }
}
