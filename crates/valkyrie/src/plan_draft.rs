//! Plans Claude writes to its own plans folder (`~/.claude/plans`), handed to the
//! daemon to keep as docs of the session (backlog #714, ADR-0021 item 11). The hook
//! reads the file, so the daemon opens nothing outside the docs folder for it.

use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;
use valkyrie_context::docs::MAX_BODY;
use valkyrie_proto::{ClientMsg, Reply, ServerMsg};

/// Longest the hook waits for the daemon to save one: it only runs for a plan.
const SAVE_TIMEOUT: Duration = Duration::from_secs(1);
/// Most drafts sent as a turn ends.
const MAX_DRAFTS: usize = 5;

/// Sends the plan this event wrote, or, as a turn ends, the ones in the
/// conversation's own drafts folder: a shell command writes one with no path to
/// go by, and the daemon ignores what it has. Returns what the agent has to hear.
pub fn save(payload: &Value, socket: &Path) -> Option<String> {
    let said: Vec<String> = drafts(payload, &crate::hook::claude_home().join("plans"))
        .into_iter()
        .filter_map(|(path, body)| send(payload, socket, &path, body))
        .collect();
    (!said.is_empty()).then(|| said.join("\n\n"))
}

/// The drafts to send for `payload`, with their text. Not a subagent's: its files
/// are notes for the main agent.
fn drafts(payload: &Value, plans: &Path) -> Vec<(PathBuf, String)> {
    if !payload["agent_id"].is_null() {
        return Vec::new();
    }
    let paths = match payload["hook_event_name"].as_str() {
        Some("PostToolUse")
            if matches!(
                payload["tool_name"].as_str(),
                Some("Write" | "Edit" | "MultiEdit")
            ) =>
        {
            let path = payload["tool_input"]["file_path"].as_str();
            path.map(PathBuf::from).into_iter().collect()
        }
        Some("Stop") => conversation_drafts(payload, plans),
        _ => Vec::new(),
    };
    paths
        .into_iter()
        .filter_map(|p| read(&p, plans))
        .take(MAX_DRAFTS)
        .collect()
}

/// The markdown in `<plans>/<conversation>-drafts/`.
fn conversation_drafts(payload: &Value, plans: &Path) -> Vec<PathBuf> {
    let Some(id) = payload["session_id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
    else {
        return Vec::new();
    };
    let Ok(dir) = std::fs::read_dir(plans.join(format!("{id}-drafts"))) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = dir.flatten().map(|e| e.path()).collect();
    paths.sort();
    paths
}

/// A markdown file really under `plans`, no symlink, of a doc's size at most: its
/// one true path, so the same draft is always the same, and its text.
fn read(path: &Path, plans: &Path) -> Option<(PathBuf, String)> {
    if path.extension().is_none_or(|e| e != "md") {
        return None;
    }
    let real = valkyrie_proto::canonical(path).ok()?;
    if !real.starts_with(valkyrie_proto::canonical(plans).ok()?)
        || !std::fs::symlink_metadata(path).ok()?.is_file()
    {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(&real)
        .ok()?
        .take(MAX_BODY as u64 + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= MAX_BODY && !text.trim().is_empty()).then_some((real, text))
}

fn send(payload: &Value, socket: &Path, path: &Path, body: String) -> Option<String> {
    let frame = valkyrie_proto::codec::encode(&ClientMsg::SavePlan {
        req: 1,
        path: path.display().to_string(),
        cwd: PathBuf::from(payload["cwd"].as_str()?),
        conversation: payload["session_id"].as_str().map(str::to_owned),
        body,
        stop: payload["hook_event_name"] == "Stop",
    })
    .ok()?;
    let reply = valkyrie_proto::ipc::exchange(socket, &frame, true, SAVE_TIMEOUT).ok()?;
    match serde_json::from_slice(&reply).ok()? {
        ServerMsg::Ok {
            reply: Reply::Text { text },
            ..
        } => Some(text).filter(|t| !t.is_empty()),
        _ => None,
    }
}

/// `look`, the answer to a finished tool call, with `plan` in its context too.
pub fn add(look: Option<Value>, plan: Option<String>, event: &str) -> Option<Value> {
    let Some(plan) = plan else { return look };
    let text = match look
        .as_ref()
        .and_then(|l| l["hookSpecificOutput"]["additionalContext"].as_str())
    {
        Some(look) => format!("{plan}\n\n{look}"),
        None => plan,
    };
    Some(serde_json::json!({
        "hookSpecificOutput": {"hookEventName": event, "additionalContext": text}
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn wrote(path: &Path) -> Value {
        json!({"hook_event_name": "PostToolUse", "tool_name": "Write", "session_id": "c-1",
               "cwd": "/r", "tool_input": {"file_path": path}})
    }

    #[test]
    fn only_markdown_really_under_the_plans_folder_is_sent() {
        let dir = std::env::temp_dir().join(format!("valk-plan-draft-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let plans = dir.join("plans");
        let own = plans.join("c-1-drafts");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(plans.join("c-2-drafts")).unwrap();
        let file = |path: PathBuf, text: &str| {
            std::fs::write(&path, text).unwrap();
            path
        };
        let plan = file(own.join("plan-for-review.md"), "# Plan\n");
        let top = file(plans.join("calm-otter.md"), "# Native\n");
        let sent = |p: &Value| -> Vec<String> {
            let found = drafts(p, &plans);
            found.into_iter().map(|(_, body)| body).collect()
        };
        assert_eq!(sent(&wrote(&plan)), ["# Plan\n"]);
        assert_eq!(sent(&wrote(&top)), ["# Native\n"]);

        let secret = file(dir.join("secret.md"), "no\n");
        for not in [
            secret.clone(),
            plans.join("../secret.md"),
            file(own.join("notes.txt"), "no\n"),
            file(own.join("empty.md"), " \n"),
            file(own.join("big.md"), &"x".repeat(MAX_BODY + 1)),
            plans.join("gone.md"),
        ] {
            assert!(sent(&wrote(&not)).is_empty(), "{}", not.display());
        }
        #[cfg(unix)]
        {
            let link = own.join("link.md");
            std::os::unix::fs::symlink(&secret, &link).unwrap();
            assert!(sent(&wrote(&link)).is_empty());
        }

        let mut p = wrote(&plan);
        p["agent_id"] = "sub".into();
        assert!(sent(&p).is_empty(), "a subagent's");
        p = wrote(&plan);
        p["tool_name"] = "Read".into();
        assert!(sent(&p).is_empty(), "a read");

        // As a turn ends: this conversation's own folder, nothing else.
        file(plans.join("c-2-drafts/plan.md"), "# Other\n");
        let stop = |id: &str| json!({"hook_event_name": "Stop", "session_id": id, "cwd": "/r"});
        assert_eq!(sent(&stop("c-1")), ["# Plan\n"]);
        assert!(sent(&stop("../plans/c-2")).is_empty());
        assert!(sent(&stop("c-9")).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_a_plan_says_joins_a_second_look() {
        assert_eq!(add(None, None, "PostToolUse"), None);
        let only = add(None, Some("Doc 1.".into()), "PostToolUse").unwrap();
        assert_eq!(only["hookSpecificOutput"]["additionalContext"], "Doc 1.");
        let both = add(Some(only), Some("Doc 2.".into()), "PostToolUse").unwrap();
        let out = &both["hookSpecificOutput"];
        assert_eq!(out["additionalContext"], "Doc 2.\n\nDoc 1.");
        assert_eq!(out["hookEventName"], "PostToolUse");
    }
}
