//! pi (earendil-works/pi-mono, backlog #389). pi has no hooks of its own; it has
//! TypeScript/JavaScript extensions with lifecycle events. Valkyrie's extension
//! ([`extension`]) is loaded per session with `-e`, and pipes each event to `valk
//! hook pi` in the shape Claude Code's hooks use, plus two of pi's own:
//! `UiPromptStart` and `UiPromptEnd`, around an extension's dialog.
//!
//! pi asks no permissions: it runs every tool. What waits on the user is a turn
//! that ends on a question (read from `Stop` as for Claude) or an extension's
//! dialog.
//!
//! Context is pulled, not pushed (backlog #389, doc "Unhobbling the harness"):
//! the `valkyrie` skill ([`SKILL_DIR`]) says how to reach decisions, the backlog
//! and docs through the `valk` CLI, and the first prompt carries only the rules
//! that hold everywhere.

use crate::summary::pick_summary_line;
use crate::{Adapter, AgentEvent, Screen};
use serde_json::Value;
use std::path::Path;

pub struct Pi;

/// The extension's file, in the support directory the daemon writes for pi.
pub const EXTENSION: &str = "valk-pi.js";
/// The skill's directory there, holding `SKILL.md`.
pub const SKILL_DIR: &str = "valkyrie";

impl Adapter for Pi {
    fn name(&self) -> &'static str {
        "pi"
    }

    fn prepare(&self, command: &mut Vec<String>, _hook_exe: &Path, support: &Path) {
        let path = |p: &str| support.join(p).to_string_lossy().into_owned();
        command.splice(
            1..1,
            [
                "-e".to_owned(),
                path(EXTENSION),
                "--skill".to_owned(),
                path(SKILL_DIR),
            ],
        );
    }

    fn normalize(&self, p: &Value) -> Vec<AgentEvent> {
        normalize(p).into_iter().collect()
    }

    fn scan(&self, screen: &str) -> Option<Screen> {
        scan(screen)
    }

    fn restore(&self, command: &[String], conversation: Option<&str>) -> Option<Vec<String>> {
        crate::restore::pi(command, conversation)
    }
}

/// The plan's windows as a pi session on a Claude plan hears them (backlog
/// #446): the `anthropic-ratelimit-unified-<window>-utilization` (0 to 1) and
/// `-reset` (seconds since the epoch) headers of a model response, which the
/// extension forwards. Named as Claude Code's status line names them, so they
/// read as the same plan's. `None` without either window: an API key, or a
/// provider that isn't Anthropic.
pub fn plan_quota(headers: &Value) -> Option<Vec<valkyrie_proto::QuotaLimit>> {
    let header = |name: &str| {
        let v = &headers[format!("anthropic-ratelimit-unified-{name}")];
        v.as_str()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .or_else(|| v.as_f64())
    };
    let limits: Vec<_> = [("5h", "five_hour"), ("7d", "seven_day")]
        .into_iter()
        .filter_map(|(window, name)| {
            let used = header(&format!("{window}-utilization"))?;
            Some(valkyrie_proto::QuotaLimit {
                name: name.to_owned(),
                used: (used * 100.0).round().clamp(0.0, 100.0) as u8,
                resets_at: header(&format!("{window}-reset"))
                    .filter(|at| *at > 0.0)
                    .map(|at| at as u64),
            })
        })
        .collect();
    (!limits.is_empty()).then_some(limits)
}

/// The extension's source, running `hook_exe` for its hooks.
pub fn extension(hook_exe: &Path) -> String {
    let exe = serde_json::to_string(&hook_exe.to_string_lossy()).expect("a string serializes");
    include_str!("pi_extension.js").replace("__VALK_EXE__", &exe)
}

fn normalize(p: &Value) -> Option<AgentEvent> {
    use AgentEvent as E;
    // A call a codemode script made, inside the call that ran the script.
    if p.get("agent_id").is_some_and(|v| !v.is_null())
        && !matches!(
            p["hook_event_name"].as_str(),
            Some("PreToolUse" | "PostToolUse" | "PostToolUseFailure")
        )
    {
        return None;
    }
    Some(match p["hook_event_name"].as_str()? {
        "SessionStart" => match p["source"].as_str() {
            Some("startup" | "resume" | "new" | "fork") => E::SessionStarted,
            _ => return None,
        },
        "SessionEnd" => E::SessionEnded,
        "UserPromptSubmit" => E::PromptSubmitted,
        "PreToolUse" => E::ToolStarted,
        "PostToolUse" | "PostToolUseFailure" => E::ToolFinished,
        "UiPromptStart" => E::InputAsked {
            summary: match p["title"].as_str().map(str::trim) {
                Some(t) if !t.is_empty() => crate::summary::truncate(t),
                _ => "pi is waiting on a dialog".into(),
            },
        },
        // Answered mid-turn: back to work. One answered at rest leaves pi at rest.
        "UiPromptEnd" if p["idle"] == true => E::Interrupted,
        "UiPromptEnd" => E::ToolFinished,
        "Stop" if p["aborted"] == true => E::Interrupted,
        // A policy or the wrap-up nudge kept the run going (backlog #429).
        "Stop" if !p["valk_continued"].is_null() => return None,
        // `ci-fix` gave up on a red pull request (ADR-0013 §3): the user's now.
        "Stop" if !p["valk_ci_fix_spent"].is_null() => E::TurnFailed {
            summary: crate::claude::ci_fix_spent(&p["valk_ci_fix_spent"]),
        },
        "Stop" if p["error"].is_string() => E::TurnFailed {
            summary: crate::summary::truncate(p["error"].as_str().unwrap_or_default()),
        },
        "Stop" => E::TurnEnded {
            summary: p["last_assistant_message"]
                .as_str()
                .and_then(pick_summary_line),
        },
        _ => return None,
    })
}

/// A fallback for when the extension didn't load (an old pi, `--no-extensions`
/// after ours): pi's spinner line above the editor, `⠴ Working ───`, as pi 1.10
/// draws it. Hooks cover the rest.
fn scan(screen: &str) -> Option<Screen> {
    let busy = screen.lines().any(|l| {
        let mut words = l.trim_start_matches(['─', ' ']).split_whitespace();
        matches!(
            (words.next(), words.next()),
            (Some(spinner), Some("Working" | "Working..."))
                if spinner.chars().all(|c| ('\u{2800}'..='\u{28ff}').contains(&c))
        )
    });
    busy.then_some(Screen::Busy)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As a pi call on a Claude plan got them (2026-12-17).
    #[test]
    fn a_claude_plan_s_headers_are_its_windows() {
        let headers = json!({
            "anthropic-ratelimit-unified-5h-reset": "1797496800",
            "anthropic-ratelimit-unified-5h-status": "allowed",
            "anthropic-ratelimit-unified-5h-utilization": "0.52",
            "anthropic-ratelimit-unified-7d-reset": "1797778800",
            "anthropic-ratelimit-unified-7d-utilization": "0.65",
            "anthropic-ratelimit-unified-grace-5h-utilization": "0.99",
            "anthropic-ratelimit-unified-overage-utilization": "1",
        });
        let limit = |name: &str, used, resets_at| valkyrie_proto::QuotaLimit {
            name: name.into(),
            used,
            resets_at: Some(resets_at),
        };
        assert_eq!(
            plan_quota(&headers),
            Some(vec![
                limit("five_hour", 52, 1797496800),
                limit("seven_day", 65, 1797778800)
            ])
        );
        // Past 1 is still the whole window; no reset, none said.
        let over = json!({"anthropic-ratelimit-unified-5h-utilization": "1.3"});
        assert_eq!(
            plan_quota(&over),
            Some(vec![valkyrie_proto::QuotaLimit {
                name: "five_hour".into(),
                used: 100,
                resets_at: None
            }])
        );
        // An API key, or another provider: nothing.
        assert_eq!(
            plan_quota(&json!({"x-ratelimit-remaining-requests": "99"})),
            None
        );
        assert_eq!(plan_quota(&json!(null)), None);
    }
    use crate::AgentEvent as E;
    use serde_json::json;

    #[test]
    fn maps_the_extension_events() {
        let n = |v: Value| normalize(&v);
        assert_eq!(
            n(json!({"hook_event_name": "SessionStart", "source": "startup", "session_id": "s"})),
            Some(E::SessionStarted)
        );
        assert_eq!(
            n(json!({"hook_event_name": "SessionStart", "source": "reload"})),
            None
        );
        assert_eq!(
            n(json!({"hook_event_name": "UserPromptSubmit", "prompt": "hi"})),
            Some(E::PromptSubmitted)
        );
        assert_eq!(
            n(json!({"hook_event_name": "PreToolUse", "tool_name": "Bash"})),
            Some(E::ToolStarted)
        );
        assert_eq!(
            n(json!({"hook_event_name": "PostToolUseFailure", "tool_name": "Bash"})),
            Some(E::ToolFinished)
        );
        assert_eq!(
            n(
                json!({"hook_event_name": "UiPromptStart", "kind": "confirm", "title": "Delete it?"})
            ),
            Some(E::InputAsked {
                summary: "Delete it?".into()
            })
        );
        assert_eq!(
            n(json!({"hook_event_name": "UiPromptStart", "kind": "custom", "title": ""})),
            Some(E::InputAsked {
                summary: "pi is waiting on a dialog".into()
            })
        );
        assert_eq!(
            n(json!({"hook_event_name": "UiPromptEnd", "idle": false})),
            Some(E::ToolFinished)
        );
        assert_eq!(
            n(json!({"hook_event_name": "UiPromptEnd", "idle": true})),
            Some(E::Interrupted)
        );
        assert_eq!(
            n(
                json!({"hook_event_name": "Stop", "aborted": false, "last_assistant_message": "All tests pass."})
            ),
            Some(E::TurnEnded {
                summary: Some("All tests pass.".into())
            })
        );
        assert_eq!(
            n(json!({"hook_event_name": "Stop", "aborted": true})),
            Some(E::Interrupted)
        );
        assert_eq!(
            n(json!({"hook_event_name": "Stop", "aborted": false, "error": "429 rate limited"})),
            Some(E::TurnFailed {
                summary: "429 rate limited".into()
            })
        );
        // A policy kept the run going: not a turn end (backlog #429).
        assert_eq!(
            n(
                json!({"hook_event_name": "Stop", "aborted": false, "valk_continued": {"template": "ship"}})
            ),
            None
        );
        assert_eq!(
            n(
                json!({"hook_event_name": "Stop", "aborted": false, "valk_ci_fix_spent": {"pr": "https://github.com/o/r/pull/7", "blocks": 3}})
            ),
            Some(E::TurnFailed {
                summary: "CI still red on PR #7 after 3 fixes".into()
            })
        );
        assert_eq!(
            n(json!({"hook_event_name": "SessionEnd"})),
            Some(E::SessionEnded)
        );
        // A codemode script's own calls are tools; nothing else comes from one.
        assert_eq!(
            n(json!({"hook_event_name": "PreToolUse", "agent_id": "call-1"})),
            Some(E::ToolStarted)
        );
        assert_eq!(
            n(json!({"hook_event_name": "Stop", "agent_id": "call-1"})),
            None
        );
    }

    #[test]
    fn prepare_loads_the_extension_and_skill_before_the_options() {
        let mut cmd = vec!["pi".to_string(), "--model".into(), "sonnet".into()];
        let support = Path::new("/s/pi");
        Pi.prepare(&mut cmd, Path::new("/bin/valk"), support);
        // Joined as the platform joins paths: `\` on Windows.
        let at = |p: &str| support.join(p).to_string_lossy().into_owned();
        assert_eq!(
            cmd,
            [
                "pi".to_owned(),
                "-e".into(),
                at("valk-pi.js"),
                "--skill".into(),
                at("valkyrie"),
                "--model".into(),
                "sonnet".into()
            ]
        );
    }

    #[test]
    fn the_extension_runs_the_quoted_hook_binary() {
        let src = extension(Path::new(r#"/opt/it's "x"/valk"#));
        assert!(src.contains(r#"const VALK = "/opt/it's \"x\"/valk";"#));
        assert!(!src.contains("__VALK_EXE__"));
    }

    /// The extension under node, with a stand-in `valk` that answers a failed
    /// call with a second look (backlog #432): the hook hears the call's id and
    /// error, and pi is handed the look to read before its next model call.
    /// Skipped without node.
    #[cfg(unix)]
    #[test]
    fn the_extension_hands_pi_a_second_look() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;
        if Command::new("node").arg("--version").output().is_err() {
            eprintln!("no node; skipped");
            return;
        }
        let dir = std::env::temp_dir().join(format!("valk-pi-look-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("calls");
        let valk = dir.join("valk");
        std::fs::write(
            &valk,
            format!(
                "#!/bin/sh\np=$(cat)\necho \"$p\" >> '{}'\ncase \"$p\" in *PostToolUseFailure*) echo '{{\"hookSpecificOutput\":{{\"hookEventName\":\"PostToolUseFailure\",\"additionalContext\":\"Try --locked.\"}}}}';; esac\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&valk, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("ext.mjs"), extension(&valk)).unwrap();
        std::fs::write(dir.join("drive.mjs"), LOOK_DRIVER).unwrap();
        let out = Command::new("node")
            .arg(dir.join("drive.mjs"))
            .env("VALK_SESSION", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let sent: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            sent,
            json!([[{"customType": "valkyrie", "content": "Try --locked.", "display": true},
                {"deliverAs": "steer"}]])
        );
        let calls: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let failed = calls
            .iter()
            .find(|c| c["hook_event_name"] == "PostToolUseFailure")
            .expect("the failure");
        assert_eq!(failed["tool_use_id"], "t1");
        assert_eq!(failed["error"], "error: no lockfile");
        assert_eq!(failed["tool_input"]["command"], "cargo build");
        assert_eq!(failed["transcript_path"], "/s/1.jsonl");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    const LOOK_DRIVER: &str = r#"
import { pathToFileURL } from "node:url";
const { default: ext } = await import(pathToFileURL(new URL("./ext.mjs", import.meta.url).pathname));
const on = {};
const sent = [];
ext({ on: (name, f) => (on[name] = f), sendMessage: (m, o) => sent.push([m, o]) });
const ctx = {
  cwd: "/nowhere",
  sessionManager: { getSessionId: () => "s1", getSessionFile: () => "/s/1.jsonl" },
};
await on.tool_call({ toolCallId: "t1", toolName: "bash", input: { command: "cargo build" } }, ctx);
on.tool_execution_end({ toolCallId: "t1", toolName: "bash", isError: true,
  result: { content: [{ type: "text", text: "error: no lockfile" }] } }, ctx);
await new Promise((r) => setTimeout(r, 500));
process.stdout.write(JSON.stringify(sent));
"#;

    /// The extension under node, with a stand-in `valk` whose context hook
    /// answers each event (backlog #460): pi's first prompt gets the start and
    /// that prompt's decisions, in that order, the next prompt only its own,
    /// and opening a file hands pi that file's before its next model call.
    /// Skipped without node.
    #[cfg(unix)]
    #[test]
    fn the_extension_hands_pi_what_claude_gets() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;
        if Command::new("node").arg("--version").output().is_err() {
            eprintln!("no node; skipped");
            return;
        }
        let dir = std::env::temp_dir().join(format!("valk-pi-push-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("calls");
        let valk = dir.join("valk");
        let say = |text: &str| {
            format!(r#"echo '{{"hookSpecificOutput":{{"additionalContext":"{text}"}}}}'"#)
        };
        std::fs::write(
            &valk,
            format!(
                "#!/bin/sh
p=$(cat)
echo \"$1 $p\" >> '{}'
[ \"$1\" = context-hook ] || exit 0
case \"$p\" in
  *SessionStart*) {};;
  *UserPromptSubmit*) {};;
  *PreToolUse*) {};;
esac\n",
                log.display(),
                say("The start."),
                say("For this prompt."),
                say("For the file."),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&valk, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("ext.mjs"), extension(&valk)).unwrap();
        std::fs::write(dir.join("drive.mjs"), PUSH_DRIVER).unwrap();
        let out = Command::new("node")
            .arg(dir.join("drive.mjs"))
            .env("VALK_SESSION", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let got: Value = serde_json::from_slice(&out.stdout).unwrap();
        let message = |text: &str| json!({"message": {"customType": "valkyrie", "content": text, "display": false}});
        assert_eq!(got["first"], message("The start.\n\nFor this prompt."));
        assert_eq!(got["second"], message("For this prompt."));
        assert_eq!(
            got["sent"],
            json!([[{"customType": "valkyrie", "content": "For the file.", "display": false},
                {"deliverAs": "steer"}]])
        );
        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(
            calls.contains(r#""tool_name":"Read","tool_input":{"file_path":"src/money.rs"}"#),
            "{calls}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    const PUSH_DRIVER: &str = r#"
import { pathToFileURL } from "node:url";
const { default: ext } = await import(pathToFileURL(new URL("./ext.mjs", import.meta.url).pathname));
const on = {};
const sent = [];
ext({ on: (name, f) => (on[name] = f), sendMessage: (m, o) => sent.push([m, o]) });
const ctx = {
  cwd: "/nowhere",
  sessionManager: { getSessionId: () => "s1", getSessionFile: () => "/s/1.jsonl" },
};
const first = await on.before_agent_start({ messageType: "user", prompt: "Fix split()" }, ctx);
const second = await on.before_agent_start({ messageType: "user", prompt: "And the report" }, ctx);
await on.tool_call({ toolCallId: "t1", toolName: "read", input: { path: "src/money.rs" } }, ctx);
await on.tool_call({ toolCallId: "t2", toolName: "bash", input: { command: "ls" } }, ctx);
await new Promise((r) => setTimeout(r, 500));
process.stdout.write(JSON.stringify({ first, second, sent }));
"#;

    /// The extension under node (backlog #446): a model response's Claude-plan
    /// headers go to `valk hook pi` as a `Quota`, only those, and the same
    /// reading again within the minute doesn't. A response without them sends
    /// nothing. Skipped without node.
    #[cfg(unix)]
    #[test]
    fn the_extension_forwards_a_claude_plan_s_headers() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;
        if Command::new("node").arg("--version").output().is_err() {
            eprintln!("no node; skipped");
            return;
        }
        let dir = std::env::temp_dir().join(format!("valk-pi-quota-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("calls");
        let valk = dir.join("valk");
        std::fs::write(
            &valk,
            format!(
                "#!/bin/sh\ncat >> '{}'\necho >> '{}'\n",
                log.display(),
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&valk, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("ext.mjs"), extension(&valk)).unwrap();
        std::fs::write(dir.join("drive.mjs"), QUOTA_DRIVER).unwrap();
        let out = Command::new("node")
            .arg(dir.join("drive.mjs"))
            .env("VALK_SESSION", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let sent: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let headers: Vec<&Value> = sent
            .iter()
            .filter(|p| p["hook_event_name"] == "Quota")
            .map(|p| &p["headers"])
            .collect();
        assert_eq!(
            headers,
            [
                &json!({"anthropic-ratelimit-unified-5h-utilization": "0.52",
                        "anthropic-ratelimit-unified-7d-reset": "1797778800"}),
                &json!({"anthropic-ratelimit-unified-5h-utilization": "0.53",
                        "anthropic-ratelimit-unified-7d-reset": "1797778800"}),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    const QUOTA_DRIVER: &str = r#"
import { pathToFileURL } from "node:url";
const { default: ext } = await import(pathToFileURL(new URL("./ext.mjs", import.meta.url).pathname));
const on = {};
ext({ on: (name, f) => (on[name] = f), sendMessage: () => {} });
const ctx = { cwd: "/nowhere", sessionManager: { getSessionId: () => "s1", getSessionFile: () => "/s/1.jsonl" } };
const plan = (used) => ({ status: 200, headers: {
  "Anthropic-Ratelimit-Unified-5h-Utilization": used,
  "anthropic-ratelimit-unified-7d-reset": "1797778800",
  "anthropic-ratelimit-unified-5h-status": "allowed",
  "request-id": "req_1" } });
on.after_provider_response(plan("0.52"), ctx);
on.after_provider_response(plan("0.52"), ctx);
on.after_provider_response({ status: 200, headers: { "x-ratelimit-remaining-requests": "9" } }, ctx);
on.after_provider_response(plan("0.53"), ctx);
await new Promise((r) => setTimeout(r, 800));
"#;

    /// The extension under node, with a stand-in `valk` that blocks the first
    /// stop of a run (backlog #429): pi is asked to continue with the reason,
    /// the next stop says `stop_hook_active`, and the settle after it sends
    /// nothing more. An abort is told at the settle. Skipped without node.
    #[cfg(unix)]
    #[test]
    fn the_extension_keeps_a_run_going_when_a_stop_is_blocked() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;
        if Command::new("node").arg("--version").output().is_err() {
            eprintln!("no node; skipped");
            return;
        }
        let dir = std::env::temp_dir().join(format!("valk-pi-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("calls");
        let valk = dir.join("valk");
        std::fs::write(
            &valk,
            format!(
                "#!/bin/sh\np=$(cat)\necho \"$* $p\" >> '{}'\ncase \"$p\" in *'\"stop_hook_active\":false'*) echo '{{\"decision\":\"block\",\"reason\":\"Ship it first.\"}}';; esac\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&valk, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("ext.mjs"), extension(&valk)).unwrap();
        std::fs::write(dir.join("drive.mjs"), DRIVER).unwrap();
        let out = Command::new("node")
            .arg(dir.join("drive.mjs"))
            .env("VALK_SESSION", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let results: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(results["first"]["continue"], true);
        assert_eq!(
            results["first"]["entries"][0],
            json!({"type": "custom_message", "customType": "valkyrie",
                "content": "Ship it first.", "display": true})
        );
        assert_eq!(results["second"], Value::Null);
        let calls = std::fs::read_to_string(&log).unwrap();
        let stops: Vec<Value> = calls
            .lines()
            .map(|l| serde_json::from_str(l.trim_start_matches("hook pi ")).unwrap())
            .collect();
        let shape: Vec<_> = stops
            .iter()
            .map(|s| (s["aborted"].clone(), s["stop_hook_active"].clone()))
            .collect();
        // Blocked, let through, nothing at that settle; then an aborted run.
        assert_eq!(
            shape,
            [
                (json!(false), json!(false)),
                (json!(false), json!(true)),
                (json!(true), Value::Null),
            ]
        );
        assert_eq!(stops[0]["last_assistant_message"], "Done.");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    const DRIVER: &str = r#"
import { pathToFileURL } from "node:url";
const { default: ext } = await import(pathToFileURL(new URL("./ext.mjs", import.meta.url).pathname));
const on = {};
ext({ on: (name, f) => (on[name] = f) });
const ctx = {
  cwd: "/nowhere",
  isIdle: () => true,
  sessionManager: {
    getSessionId: () => "s1",
    getBranch: () => [{ type: "message", message: { role: "assistant", stopReason: "stop", content: [{ type: "text", text: "Done." }] } }],
  },
};
const settle = () => new Promise((r) => setTimeout(r, 300));
const first = await on.agent_before_settle({ entries: [] }, ctx);
const second = await on.agent_before_settle({ entries: [] }, ctx);
on.agent_settled({ aborted: false }, ctx);
await settle();
on.agent_settled({ aborted: true }, ctx);
await settle();
process.stdout.write(JSON.stringify({ first: first ?? null, second: second ?? null }));
"#;

    #[test]
    fn scans_the_working_line_only() {
        assert_eq!(scan("── ⠴ Working ─────────────"), Some(Screen::Busy));
        assert_eq!(scan("⠋ Working..."), Some(Screen::Busy));
        assert_eq!(scan(" Working on it\n───────\n"), None);
    }
}
