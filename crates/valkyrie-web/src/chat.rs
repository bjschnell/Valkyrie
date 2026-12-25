//! The Chat view (DESIGN §8.7): a session's agent conversation as messages and tool
//! cards, read from the agent's own transcript (Claude's `~/.claude/projects/…/<id>.jsonl`,
//! Codex's `~/.codex/sessions/…/rollout-….jsonl`, pi's
//! `~/.pi/agent/sessions/--<dir>--/<time>_<id>.jsonl`, Copilot's
//! `~/.copilot/session-state/<id>/events.jsonl`). The daemon says where the file is.
//! None of them is a stable interface, so all are read defensively: a line
//! that doesn't parse, or that isn't understood, is skipped.
//!
//! Ported from Alice's mappers.

use anyhow::Result;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc;
use valkyrie_proto::SessionId;
use valkyrie_proto::client::Client;

/// One line on a collapsed card.
const MAX_SUMMARY: usize = 120;
/// A command, diff or file written, as the card shows it opened.
const MAX_DETAIL: usize = 8_000;
/// A tool's output.
const MAX_RESULT: usize = 4_000;
/// Something said or typed.
const MAX_TEXT: usize = 32_000;
/// How far back opening a chat reads. Transcripts reach tens of MB.
const INITIAL_BYTES: u64 = 6 * 1024 * 1024;
/// Items sent when a chat opens; older ones aren't loaded.
const INITIAL_ITEMS: usize = 400;
/// Read per poll, so a burst doesn't stall the connection.
const READ_CHUNK: usize = 2 * 1024 * 1024;
/// A line longer than this is skipped (a pasted image, say).
const MAX_LINE: usize = 16 * 1024 * 1024;
/// How often the transcript is read for new lines.
const POLL: Duration = Duration::from_millis(600);
/// How often the daemon is asked where the transcript is (`/clear` moves it).
const RELOOK_EVERY: u32 = 5;

/// One entry in the Chat view.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "ChatItem"))]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum Item {
    /// What you typed.
    User {
        id: String,
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        at: Option<String>,
    },
    /// What the agent said.
    Say {
        id: String,
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        at: Option<String>,
    },
    /// One tool call. Sent again, under the same id, when its result comes in.
    Tool {
        id: String,
        tool: String,
        summary: String,
        status: Status,
        detail: Detail,
    },
    /// A turn's end or a break in the conversation: "Worked for 2m 4s", "Interrupted".
    Mark {
        id: String,
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        at: Option<String>,
    },
}

impl Item {
    pub fn id(&self) -> &str {
        match self {
            Item::User { id, .. }
            | Item::Say { id, .. }
            | Item::Tool { id, .. }
            | Item::Mark { id, .. } => id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "ToolStatus"))]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Running,
    Ok,
    Error,
    /// Refused: by you at a prompt, or by auto mode. The agent carried on without it.
    Denied,
}

/// What opening a card shows.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "ToolDetail"))]
pub struct Detail {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub diff: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub result: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
    Pi,
    Copilot,
}

impl Agent {
    /// Codex names its transcripts `rollout-<time>-<id>.jsonl`; pi's start with a
    /// `{"type":"session","version":…}` header (backlog #430); Copilot's are
    /// `events.jsonl`, starting with a `session.start` from `copilot-agent`
    /// (backlog #469).
    pub fn of(path: &Path) -> Agent {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with("rollout-") {
            return Agent::Codex;
        }
        let head = first_line(path);
        if head["type"] == "session" && head["version"].is_number() {
            Agent::Pi
        } else if head["type"] == "session.start" && head["data"]["producer"] == "copilot-agent" {
            Agent::Copilot
        } else {
            Agent::Claude
        }
    }
}

/// The first line of the file at `path`, parsed; `Null` if it isn't JSON.
fn first_line(path: &Path) -> Value {
    const HEAD: u64 = 64 * 1024;
    let mut head = Vec::new();
    if File::open(path)
        .and_then(|f| f.take(HEAD).read_to_end(&mut head))
        .is_err()
    {
        return Value::Null;
    }
    let first = head.split(|&b| b == b'\n').next().unwrap_or_default();
    serde_json::from_slice::<Value>(first).unwrap_or(Value::Null)
}

/// What Claude Code writes as a user turn when Esc stops it.
const CLAUDE_INTERRUPT: &str = "[Request interrupted by user";

/// Turns transcript lines into items. Keeps each tool call, to update it when its
/// result arrives.
pub struct Mapper {
    agent: Agent,
    /// The session's directory; paths inside it read relative to it.
    repo: String,
    tools: HashMap<String, Item>,
    /// A Copilot `apply_patch` call's cards, one per file, by the call's id.
    patches: HashMap<String, Vec<String>>,
    marks: u64,
}

impl Mapper {
    pub fn new(agent: Agent, repo: &str) -> Self {
        Self {
            agent,
            repo: repo.trim_end_matches('/').to_owned(),
            tools: HashMap::new(),
            patches: HashMap::new(),
            marks: 0,
        }
    }

    pub fn line(&mut self, line: &[u8]) -> Vec<Item> {
        let Ok(event) = serde_json::from_slice::<Value>(line) else {
            return Vec::new();
        };
        if !event.is_object() {
            return Vec::new();
        }
        match self.agent {
            Agent::Claude => self.claude(&event),
            Agent::Codex => self.codex(&event),
            Agent::Pi => self.pi(&event),
            Agent::Copilot => self.copilot(&event),
        }
    }

    fn mark(&mut self, text: String, at: Option<String>) -> Item {
        self.marks += 1;
        Item::Mark {
            id: format!("m{}", self.marks),
            text,
            at,
        }
    }

    fn tool(&mut self, id: String, name: &str, args: &Value) -> Item {
        let (summary, detail) = summarise(name, args, &self.repo);
        let item = Item::Tool {
            id: id.clone(),
            tool: name.to_owned(),
            summary,
            status: Status::Running,
            detail,
        };
        self.tools.insert(id, item.clone());
        item
    }

    /// The call `id` finished; its card, updated, if it was seen.
    fn finish(&mut self, id: &str, status: Status, output: &str) -> Option<Item> {
        let mut item = self.tools.remove(id)?;
        if let Item::Tool {
            status: s, detail, ..
        } = &mut item
        {
            *s = status;
            let output = output.trim_end();
            if !output.is_empty() {
                detail.result = Some(clip(output, MAX_RESULT));
            }
        }
        Some(item)
    }

    // -- Claude Code -------------------------------------------------------------
    //
    // One content block per line, `assistant` and `user` lines as in stream-json.
    // A typed prompt is a `user` line with string content; tool results are `user`
    // lines too. Slash commands, reminders and relayed messages are `user` lines
    // starting with `<`, or marked `isMeta`, or with a non-human `origin`.

    fn claude(&mut self, event: &Value) -> Vec<Item> {
        if event["isSidechain"] == true {
            return Vec::new();
        }
        let at = event["timestamp"].as_str().map(str::to_owned);
        let uuid = event["uuid"].as_str().unwrap_or("");
        match event["type"].as_str() {
            Some("assistant") => {
                let mut out = Vec::new();
                for (i, block) in content(event).iter().enumerate() {
                    match block["type"].as_str() {
                        Some("text") => {
                            let text = block["text"].as_str().unwrap_or("").trim();
                            if !text.is_empty() {
                                out.push(Item::Say {
                                    id: format!("{uuid}:{i}"),
                                    text: clip(text, MAX_TEXT),
                                    at: at.clone(),
                                });
                            }
                        }
                        Some("tool_use") => {
                            let id = block["id"].as_str().unwrap_or(uuid).to_owned();
                            let name = block["name"].as_str().unwrap_or("tool");
                            out.push(self.tool(id, name, &block["input"]));
                        }
                        _ => {}
                    }
                }
                out
            }
            Some("user") => {
                if event["isMeta"] == true || event["isCompactSummary"] == true || !human(event) {
                    return Vec::new();
                }
                let mut out = Vec::new();
                let mut typed = Vec::new();
                let mut images = 0usize;
                for block in content(event) {
                    match block["type"].as_str() {
                        Some("tool_result") => {
                            let text = result_text(&block["content"]);
                            let status = if block["is_error"] != true {
                                Status::Ok
                            } else if denied(&text) {
                                Status::Denied
                            } else {
                                Status::Error
                            };
                            let id = block["tool_use_id"].as_str().unwrap_or("");
                            out.extend(self.finish(id, status, &text));
                        }
                        Some("text") => {
                            let (text, pasted) = unpaste(block["text"].as_str().unwrap_or(""));
                            let text = text.trim();
                            if text.starts_with(CLAUDE_INTERRUPT) {
                                out.push(self.mark("Interrupted".into(), at.clone()));
                            } else if (pasted && !text.is_empty()) || typed_by_you(text) {
                                typed.push(text.to_owned());
                            }
                        }
                        Some("image") => images += 1,
                        _ => {}
                    }
                }
                // Claude's prompt already says `[Image #1]` for each image it attached.
                let marked = typed.iter().map(|t| t.matches("[Image #").count()).sum();
                typed.extend(std::iter::repeat_n(
                    "[image]".to_owned(),
                    images.saturating_sub(marked),
                ));
                if !typed.is_empty() {
                    out.push(Item::User {
                        id: uuid.to_owned(),
                        text: clip(&typed.join("\n"), MAX_TEXT),
                        at,
                    });
                }
                out
            }
            // A message typed while it worked, queued for its next step: written
            // only as this, never as a `user` line.
            Some("attachment") => {
                let att = &event["attachment"];
                let (text, pasted) = unpaste(att["prompt"].as_str().unwrap_or(""));
                let text = text.trim();
                if att["type"] != "queued_command"
                    || att["commandMode"] != "prompt"
                    || !human(event)
                    || !((pasted && !text.is_empty()) || typed_by_you(text))
                {
                    return Vec::new();
                }
                vec![Item::User {
                    id: uuid.to_owned(),
                    text: clip(text, MAX_TEXT),
                    at,
                }]
            }
            Some("system") => match event["subtype"].as_str() {
                Some("turn_duration") => match event["durationMs"].as_u64() {
                    Some(ms) => vec![self.mark(format!("Worked for {}", duration(ms)), at)],
                    None => Vec::new(),
                },
                Some("compact_boundary") => vec![self.mark("Conversation compacted".into(), at)],
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    // -- Codex -------------------------------------------------------------------
    //
    // Every line is `{type, payload}`. `response_item` lines are the raw model
    // conversation and are skipped; the same activity is in `event_msg` lines, one
    // `item_completed` per thing that happened, which is a card's level. Items come
    // finished, so a Codex card never shows as running.

    fn codex(&mut self, event: &Value) -> Vec<Item> {
        if event["type"] != "event_msg" {
            return Vec::new();
        }
        let at = event["timestamp"].as_str().map(str::to_owned);
        let payload = &event["payload"];
        match payload["type"].as_str() {
            Some("task_complete") => match payload["duration_ms"].as_u64() {
                Some(ms) => vec![self.mark(format!("Worked for {}", duration(ms)), at)],
                None => Vec::new(),
            },
            Some("turn_aborted") => {
                let text = if payload["reason"] == "interrupted" {
                    "Interrupted"
                } else {
                    "Stopped"
                };
                vec![self.mark(text.into(), at)]
            }
            Some("item_completed") => self.codex_item(&payload["item"], at),
            _ => Vec::new(),
        }
    }

    fn codex_item(&mut self, item: &Value, at: Option<String>) -> Vec<Item> {
        let id = item["id"].as_str().unwrap_or("").to_owned();
        let texts = |item: &Value| {
            item["content"]
                .as_array()
                .map(|parts| {
                    parts
                        .iter()
                        .filter_map(|p| p["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default()
        };
        let finished = |status: &Value| match status.as_str() {
            Some("failed") => Status::Error,
            Some("declined") => Status::Denied,
            _ => Status::Ok,
        };
        match item["type"].as_str().unwrap_or("") {
            "UserMessage" => {
                let text = texts(item);
                let text = text.trim();
                if !typed_by_you(text) {
                    return Vec::new();
                }
                vec![Item::User {
                    id,
                    text: clip(text, MAX_TEXT),
                    at,
                }]
            }
            "AgentMessage" => {
                let text = texts(item);
                let text = text.trim();
                if text.is_empty() {
                    return Vec::new();
                }
                vec![Item::Say {
                    id,
                    text: clip(text, MAX_TEXT),
                    at,
                }]
            }
            "CommandExecution" => {
                let command = codex_command(&item["command"]);
                self.tool(id.clone(), "Bash", &json!({ "command": command }));
                let code = item["exit_code"].as_i64();
                let mut status = finished(&item["status"]);
                let mut output = item["aggregated_output"]
                    .as_str()
                    .or(item["formatted_output"].as_str())
                    .unwrap_or("")
                    .to_owned();
                if let Some(code) = code.filter(|&c| c != 0) {
                    output = format!("exit {code}\n{output}");
                    if status == Status::Ok {
                        status = Status::Error;
                    }
                }
                self.finish(&id, status, &output).into_iter().collect()
            }
            "FileChange" => {
                let status = finished(&item["status"]);
                let Some(changes) = item["changes"].as_object() else {
                    return Vec::new();
                };
                let mut out = Vec::new();
                for (n, (path, change)) in changes.iter().enumerate() {
                    let card = format!("{id}-{n}");
                    let file = rel(path, &self.repo);
                    match change["type"].as_str() {
                        Some("update") => {
                            let diff = change["unified_diff"].as_str().unwrap_or("");
                            let (added, removed) = count_diff(diff);
                            self.tools.insert(
                                card.clone(),
                                Item::Tool {
                                    id: card.clone(),
                                    tool: "Edit".into(),
                                    summary: one_line(&format!("{file} (+{added}/-{removed})")),
                                    status: Status::Running,
                                    detail: Detail {
                                        file: Some(file),
                                        diff: Some(clip(diff, MAX_DETAIL)),
                                        ..Detail::default()
                                    },
                                },
                            );
                        }
                        Some("delete") => {
                            self.tools.insert(
                                card.clone(),
                                Item::Tool {
                                    id: card.clone(),
                                    tool: "Delete".into(),
                                    summary: one_line(&file),
                                    status: Status::Running,
                                    detail: Detail {
                                        file: Some(file),
                                        ..Detail::default()
                                    },
                                },
                            );
                        }
                        _ => {
                            let args = json!({"file_path": path, "content": change["content"]});
                            self.tool(card.clone(), "Write", &args);
                        }
                    }
                    out.extend(self.finish(&card, status, ""));
                }
                out
            }
            "ImageView" => {
                let path = item["path"].as_str().unwrap_or("");
                let path = path.strip_prefix("file://").unwrap_or(path);
                self.tool(id.clone(), "View", &json!({ "file_path": path }));
                self.finish(&id, Status::Ok, "").into_iter().collect()
            }
            "Extension" if item["kind"] == "web.search" => {
                self.tool(id.clone(), "WebSearch", &json!({ "query": item["query"] }));
                self.finish(&id, Status::Ok, "").into_iter().collect()
            }
            "McpToolCall" => {
                let server = item["server"].as_str().unwrap_or("mcp");
                let tool = item["tool"].as_str().unwrap_or("tool");
                let summary = item["arguments"]["title"]
                    .as_str()
                    .map(|t| json!({ "title": t }))
                    .unwrap_or_else(|| item["arguments"].clone());
                self.tool(id.clone(), &format!("{server}.{tool}"), &summary);
                let status = if item["result"]["isError"] == true {
                    Status::Error
                } else {
                    finished(&item["status"])
                };
                let output = result_text(&item["result"]["content"]);
                self.finish(&id, status, &output).into_iter().collect()
            }
            "ContextCompaction" => vec![self.mark("Conversation compacted".into(), at)],
            // Its reasoning is a scratchpad, not something it said.
            "Reasoning" | "" => Vec::new(),
            other => {
                let other = other.to_owned();
                self.tool(id.clone(), &other, item);
                self.finish(&id, finished(&item["status"]), "")
                    .into_iter()
                    .collect()
            }
        }
    }
}

impl Mapper {
    // -- pi ------------------------------------------------------------------------
    //
    // A tree of entries (pi 1.10's session-format.md): a `session` header, then
    // `message` entries holding pi's messages (`user`; `assistant` with text and
    // `toolCall` blocks; `toolResult`; `bashExecution` for a `!` command), and
    // others for compaction, model changes and extensions' state. A branch left
    // with `/tree` stays in the file, read in the order it was written. pi keeps
    // no turn's duration, so its turns end without a mark.

    fn pi(&mut self, event: &Value) -> Vec<Item> {
        let at = event["timestamp"].as_str().map(str::to_owned);
        let entry = event["id"].as_str().unwrap_or("").to_owned();
        match event["type"].as_str() {
            Some("message") => {}
            Some("compaction") => return vec![self.mark("Conversation compacted".into(), at)],
            _ => return Vec::new(),
        }
        let message = &event["message"];
        match message["role"].as_str() {
            Some("user") => {
                let mut typed = Vec::new();
                let mut images = 0usize;
                for block in content(event) {
                    match block["type"].as_str() {
                        Some("text") => {
                            let (text, pasted) = unpaste(block["text"].as_str().unwrap_or(""));
                            let text = text.trim();
                            if (pasted && !text.is_empty()) || typed_by_you(text) {
                                typed.push(text.to_owned());
                            }
                        }
                        Some("image") => images += 1,
                        _ => {}
                    }
                }
                typed.extend(std::iter::repeat_n("[image]".to_owned(), images));
                if typed.is_empty() {
                    return Vec::new();
                }
                vec![Item::User {
                    id: entry,
                    text: clip(&typed.join("\n"), MAX_TEXT),
                    at,
                }]
            }
            Some("assistant") => {
                let mut out = Vec::new();
                for (i, block) in content(event).iter().enumerate() {
                    match block["type"].as_str() {
                        Some("text") => {
                            let text = block["text"].as_str().unwrap_or("").trim();
                            if !text.is_empty() {
                                out.push(Item::Say {
                                    id: format!("{entry}:{i}"),
                                    text: clip(text, MAX_TEXT),
                                    at: at.clone(),
                                });
                            }
                        }
                        Some("toolCall") => {
                            let id = block["id"].as_str().unwrap_or(&entry).to_owned();
                            let (name, args) = pi_tool(
                                block["name"].as_str().unwrap_or("tool"),
                                &block["arguments"],
                            );
                            out.push(self.tool(id, &name, &args));
                        }
                        _ => {}
                    }
                }
                match message["stopReason"].as_str() {
                    Some("aborted") => out.push(self.mark("Interrupted".into(), at)),
                    Some("error") => {
                        let why = one_line(message["errorMessage"].as_str().unwrap_or("error"));
                        out.push(self.mark(format!("Stopped: {why}"), at));
                    }
                    _ => {}
                }
                out
            }
            Some("toolResult") => {
                let status = match message["isError"] == true {
                    true => Status::Error,
                    false => Status::Ok,
                };
                let id = message["toolCallId"].as_str().unwrap_or("");
                let output = result_text(&message["content"]);
                self.finish(id, status, &output).into_iter().collect()
            }
            // A command you ran with `!`: a card of its own, finished.
            Some("bashExecution") => {
                self.tool(
                    entry.clone(),
                    "Bash",
                    &json!({ "command": message["command"] }),
                );
                let mut output = message["output"].as_str().unwrap_or("").to_owned();
                let mut status = Status::Ok;
                if message["cancelled"] == true {
                    status = Status::Error;
                } else if let Some(code) = message["exitCode"].as_i64().filter(|&c| c != 0) {
                    output = format!("exit {code}\n{output}");
                    status = Status::Error;
                }
                self.finish(&entry, status, &output).into_iter().collect()
            }
            _ => Vec::new(),
        }
    }
}

impl Mapper {
    // -- Copilot -------------------------------------------------------------------
    //
    // One event per line, `{type, data, id, timestamp}` (Copilot CLI 1.0.128):
    // `user.message` with what you typed in `content` (hooks' context goes in
    // `transformedContent`, not shown), `assistant.message` with `content` and
    // `toolRequests`, `tool.execution_complete` with each call's result, and
    // `abort` when you stop it. Its tools have their own names (`bash`, `view`,
    // `apply_patch` with a patch for its argument); a shell call that exits
    // non-zero still says `success`. Its turns end without a mark.

    fn copilot(&mut self, event: &Value) -> Vec<Item> {
        let at = event["timestamp"].as_str().map(str::to_owned);
        let entry = event["id"].as_str().unwrap_or("").to_owned();
        let data = &event["data"];
        match event["type"].as_str() {
            Some("user.message") => {
                let (text, pasted) = unpaste(data["content"].as_str().unwrap_or(""));
                let mut typed: Vec<String> = Vec::new();
                let text = text.trim();
                if (pasted && !text.is_empty()) || typed_by_you(text) {
                    typed.push(text.to_owned());
                }
                let images = data["attachments"]
                    .as_array()
                    .map_or(0, |a| a.iter().filter(|a| a["type"] == "image").count());
                typed.extend(std::iter::repeat_n("[image]".to_owned(), images));
                if typed.is_empty() {
                    return Vec::new();
                }
                vec![Item::User {
                    id: entry,
                    text: clip(&typed.join("\n"), MAX_TEXT),
                    at,
                }]
            }
            Some("assistant.message") => {
                let id = data["messageId"].as_str().unwrap_or(&entry).to_owned();
                let mut out = Vec::new();
                let text = data["content"].as_str().unwrap_or("").trim();
                if !text.is_empty() {
                    out.push(Item::Say {
                        id: id.clone(),
                        text: clip(text, MAX_TEXT),
                        at,
                    });
                }
                for (i, call) in data["toolRequests"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    let call_id = call["toolCallId"]
                        .as_str()
                        .map_or_else(|| format!("{id}:{i}"), str::to_owned);
                    let name = call["name"].as_str().unwrap_or("tool");
                    let args = &call["arguments"];
                    match (name, args.as_str()) {
                        ("apply_patch", Some(patch)) => out.extend(self.patch(&call_id, patch)),
                        _ => {
                            let (name, args) = copilot_tool(name, args);
                            out.push(self.tool(call_id, &name, &args));
                        }
                    }
                }
                out
            }
            Some("tool.execution_complete") => {
                let id = data["toolCallId"].as_str().unwrap_or("");
                let (status, output) = match data["success"] == true {
                    false => {
                        let status = match data["error"]["code"].as_str() {
                            Some("denied") => Status::Denied,
                            _ => Status::Error,
                        };
                        let why = data["error"]["message"].as_str().unwrap_or("");
                        (status, why.to_owned())
                    }
                    true => {
                        let output = result_text(&data["result"]["content"]);
                        let output = shell_footer(&output).to_owned();
                        match data["shellExecution"]["exitCode"].as_i64() {
                            Some(code) if code != 0 => {
                                (Status::Error, format!("exit {code}\n{output}"))
                            }
                            _ => (Status::Ok, output),
                        }
                    }
                };
                if let Some(cards) = self.patches.remove(id) {
                    return cards
                        .iter()
                        .filter_map(|card| self.finish(card, status, ""))
                        .collect();
                }
                self.finish(id, status, &output).into_iter().collect()
            }
            Some("abort") => vec![self.mark("Interrupted".into(), at)],
            _ => Vec::new(),
        }
    }

    /// An `apply_patch` call's cards, one per file it touches, running.
    fn patch(&mut self, call: &str, patch: &str) -> Vec<Item> {
        let mut out = Vec::new();
        let mut cards = Vec::new();
        for (n, (op, path, body)) in patch_files(patch).into_iter().enumerate() {
            let card = format!("{call}-{n}");
            let file = rel(path, &self.repo);
            let item = match op {
                "Add" => {
                    let content: Vec<&str> = body
                        .lines()
                        .map(|l| l.strip_prefix('+').unwrap_or(l))
                        .collect();
                    let args = json!({"file_path": path, "content": content.join("\n")});
                    self.tool(card.clone(), "Write", &args)
                }
                "Delete" => {
                    let item = Item::Tool {
                        id: card.clone(),
                        tool: "Delete".into(),
                        summary: one_line(&file),
                        status: Status::Running,
                        detail: Detail {
                            file: Some(file),
                            ..Detail::default()
                        },
                    };
                    self.tools.insert(card.clone(), item.clone());
                    item
                }
                _ => {
                    let diff = format!("--- a/{file}\n+++ b/{file}\n{}", body.trim_end());
                    let (added, removed) = count_diff(&diff);
                    let item = Item::Tool {
                        id: card.clone(),
                        tool: "Edit".into(),
                        summary: one_line(&format!("{file} (+{added}/-{removed})")),
                        status: Status::Running,
                        detail: Detail {
                            file: Some(file),
                            diff: Some(clip(&diff, MAX_DETAIL)),
                            ..Detail::default()
                        },
                    };
                    self.tools.insert(card.clone(), item.clone());
                    item
                }
            };
            out.push(item);
            cards.push(card);
        }
        if !cards.is_empty() {
            self.patches.insert(call.to_owned(), cards);
        }
        out
    }
}

/// A patch's files: `*** Update File: <path>`, `*** Add File:` or `*** Delete
/// File:`, each with the lines under it, as Copilot's (and Codex's)
/// `apply_patch` writes them.
fn patch_files(patch: &str) -> Vec<(&'static str, &str, String)> {
    let mut files: Vec<(&'static str, &str, String)> = Vec::new();
    for line in patch.lines() {
        let header = [
            ("Update", "*** Update File: "),
            ("Add", "*** Add File: "),
            ("Delete", "*** Delete File: "),
        ]
        .into_iter()
        .find_map(|(op, prefix)| line.strip_prefix(prefix).map(|path| (op, path.trim())));
        if let Some((op, path)) = header {
            files.push((op, path, String::new()));
        } else if line.starts_with("*** ") {
            // `*** Begin Patch`, `*** End Patch`, `*** Move to:`, `*** End of File`.
        } else if let Some((_, _, body)) = files.last_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    files
}

/// A Copilot shell call's output without the `<shellId: N completed with exit
/// code C>` line it ends with.
fn shell_footer(output: &str) -> &str {
    let output = output.trim_end();
    match output.rsplit_once('\n') {
        Some((rest, last)) if last.starts_with("<shellId: ") => rest,
        None if output.starts_with("<shellId: ") => "",
        _ => output,
    }
}

/// A Copilot tool call under the name and arguments Claude's would have, so it
/// gets the same card. `edit` and `create` are the tools Copilot's other models
/// use (not seen in a recording yet).
fn copilot_tool(name: &str, args: &Value) -> (String, Value) {
    let path = &args["path"];
    match name {
        "bash" | "powershell" => ("Bash".into(), json!({ "command": args["command"] })),
        "view" => ("Read".into(), json!({ "file_path": path })),
        "glob" => (
            "Glob".into(),
            json!({ "pattern": args["pattern"], "path": args["paths"] }),
        ),
        "rg" | "grep" => (
            "Grep".into(),
            json!({ "pattern": args["pattern"], "path": args["paths"] }),
        ),
        "edit" => (
            "Edit".into(),
            json!({ "file_path": path, "old_string": args["old_str"], "new_string": args["new_str"] }),
        ),
        "create" => (
            "Write".into(),
            json!({ "file_path": path, "content": args["file_text"] }),
        ),
        _ => (name.to_owned(), args.clone()),
    }
}

/// A pi tool call under the name and arguments Claude's would have, so it gets
/// the same card: `edit`'s `edits[].oldText` reads as `old_string`, `path` as
/// `file_path`.
fn pi_tool(name: &str, args: &Value) -> (String, Value) {
    let path = &args["path"];
    match name {
        "bash" => ("Bash".into(), json!({ "command": args["command"] })),
        "read" => ("Read".into(), json!({ "file_path": path })),
        "write" => (
            "Write".into(),
            json!({ "file_path": path, "content": args["content"] }),
        ),
        "edit" => {
            let pair =
                |e: &Value| json!({ "old_string": e["oldText"], "new_string": e["newText"] });
            let mut edits: Vec<Value> = args["edits"]
                .as_array()
                .map(|e| e.iter().map(pair).collect())
                .unwrap_or_default();
            // An older pi's single replacement.
            if edits.is_empty() && args["oldText"].is_string() {
                edits.push(pair(args));
            }
            match edits.as_slice() {
                [one] => {
                    let mut one = one.clone();
                    one["file_path"] = path.clone();
                    ("Edit".into(), one)
                }
                _ => (
                    "MultiEdit".into(),
                    json!({ "file_path": path, "edits": edits }),
                ),
            }
        }
        "grep" => (
            "Grep".into(),
            json!({ "pattern": args["pattern"], "path": path }),
        ),
        "find" => (
            "Glob".into(),
            json!({ "pattern": args["pattern"], "path": path }),
        ),
        _ => (name.to_owned(), args.clone()),
    }
}

/// `["/usr/bin/bash", "-lc", "<the command>"]` reads as the command.
fn codex_command(command: &Value) -> String {
    match command {
        Value::String(s) => s.clone(),
        Value::Array(argv) => {
            let argv: Vec<&str> = argv.iter().filter_map(Value::as_str).collect();
            match argv.as_slice() {
                [.., flag, command] if *flag == "-lc" || *flag == "-c" => (*command).to_owned(),
                _ => argv.join(" "),
            }
        }
        _ => String::new(),
    }
}

fn content(event: &Value) -> Vec<Value> {
    match &event["message"]["content"] {
        Value::String(text) => vec![json!({"type": "text", "text": text})],
        Value::Array(blocks) => blocks.iter().filter(|b| b.is_object()).cloned().collect(),
        _ => Vec::new(),
    }
}

/// Lines with a non-human `origin` are another agent's hand-back.
fn human(event: &Value) -> bool {
    match event["origin"]["kind"].as_str() {
        None => true,
        Some(kind) => kind == "human",
    }
}

/// Tagged lines (`<command-name>`, `<task-notification>`, reminders) and relayed
/// messages aren't something you typed.
fn typed_by_you(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('<')
        && !text.starts_with("Another Claude session sent a message")
}

/// Claude Code writes a pasted prompt as `<pasted_content id="ab12">…</pasted_content id="ab12">`,
/// and the daemon sends every reply from the web app as a paste. The text as you
/// sent it, and whether any of it was pasted (then it's yours, whatever it starts with).
fn unpaste(text: &str) -> (String, bool) {
    const OPEN: &str = "<pasted_content id=\"";
    let mut out = String::new();
    let mut rest = text;
    let mut pasted = false;
    while let Some(start) = rest.find(OPEN) {
        let after = &rest[start + OPEN.len()..];
        let Some(quote) = after.find("\">") else {
            break;
        };
        let body = &after[quote + 2..];
        let close = format!("</pasted_content id=\"{}\">", &after[..quote]);
        let Some(end) = body.find(&close) else {
            break;
        };
        out.push_str(&rest[..start]);
        out.push_str(body[..end].trim_matches('\n'));
        rest = &body[end + close.len()..];
        pasted = true;
    }
    out.push_str(rest);
    (out, pasted)
}

/// A refused call's result: rejected at the prompt, or by auto mode's checks.
fn denied(text: &str) -> bool {
    let first = text.lines().next().unwrap_or("");
    first.starts_with("Permission for this")
        || first.contains("doesn't want to proceed")
        || first.contains("was rejected")
}

fn result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .map(|p| match p["type"].as_str() {
                Some("text") => p["text"].as_str().unwrap_or("").to_owned(),
                Some(kind) => format!("[{kind}]"),
                None => String::new(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// One line on a collapsed card, and what opening it shows. Per tool, because the
/// useful line differs: for an edit it's the file and how much changed, for a
/// command the command. Else the first string argument, which is right often enough.
fn summarise(name: &str, args: &Value, repo: &str) -> (String, Detail) {
    let s = |key: &str| args[key].as_str().unwrap_or("");
    let file = |key: &str| rel(s(key), repo);
    match name {
        "Edit" | "MultiEdit" => {
            let file = file("file_path");
            let edits = match name {
                "MultiEdit" => args["edits"].as_array().cloned().unwrap_or_default(),
                _ => vec![args.clone()],
            };
            let (mut chunks, mut added, mut removed) = (Vec::new(), 0, 0);
            for edit in &edits {
                let old = edit["old_string"].as_str().unwrap_or("");
                let new = edit["new_string"].as_str().unwrap_or("");
                let diff = unified(old, new, &file);
                let (a, r) = count_diff(&diff);
                chunks.push(diff);
                added += a;
                removed += r;
            }
            (
                one_line(&format!("{file} (+{added}/-{removed})")),
                Detail {
                    diff: Some(clip(&chunks.join("\n"), MAX_DETAIL)),
                    file: Some(file),
                    ..Detail::default()
                },
            )
        }
        "Write" => {
            let file = file("file_path");
            let content = s("content");
            (
                one_line(&format!("{file} (+{} lines)", content.lines().count())),
                Detail {
                    content: Some(clip(content, MAX_DETAIL)),
                    file: Some(file),
                    ..Detail::default()
                },
            )
        }
        "NotebookEdit" => {
            let file = file("notebook_path");
            (
                one_line(&file),
                Detail {
                    content: Some(clip(s("new_source"), MAX_DETAIL)),
                    file: Some(file),
                    ..Detail::default()
                },
            )
        }
        "Bash" => (
            one_line(s("command")),
            Detail {
                command: Some(clip(s("command"), MAX_DETAIL)),
                ..Detail::default()
            },
        ),
        "Read" | "View" => (one_line(&file("file_path")), Detail::default()),
        "Grep" | "Glob" => {
            let pattern = s("pattern");
            let line = match file("path") {
                place if place.is_empty() => pattern.to_owned(),
                place => format!("{pattern} in {place}"),
            };
            (one_line(&line), Detail::default())
        }
        "Task" | "Agent" => {
            let what = Some(s("description"))
                .filter(|d| !d.is_empty())
                .unwrap_or(s("prompt"));
            (one_line(what), Detail::default())
        }
        "TodoWrite" => {
            let n = args["todos"].as_array().map_or(0, Vec::len);
            (format!("{n} todos"), Detail::default())
        }
        // The card's line names the questions; opening it shows each in full with
        // its options, since a clipped question can't be answered.
        "AskUserQuestion" => {
            let questions = args["questions"].as_array().cloned().unwrap_or_default();
            let name = |q: &Value| {
                let header = q["header"].as_str().unwrap_or("").trim();
                match header {
                    "" => q["question"].as_str().unwrap_or("").to_owned(),
                    h => h.to_owned(),
                }
            };
            let line = questions.iter().map(name).collect::<Vec<_>>().join(" · ");
            let full = questions
                .iter()
                .map(|q| {
                    let mut block = Vec::new();
                    let header = q["header"].as_str().unwrap_or("").trim();
                    let any = q["multiSelect"].as_bool() == Some(true);
                    match (header, any) {
                        ("", false) => {}
                        ("", true) => block.push("(pick any)".to_owned()),
                        (h, false) => block.push(h.to_owned()),
                        (h, true) => block.push(format!("{h} (pick any)")),
                    }
                    block.push(q["question"].as_str().unwrap_or("").trim().to_owned());
                    let options = q["options"].as_array().cloned().unwrap_or_default();
                    for (n, option) in options.iter().enumerate() {
                        let label = option["label"].as_str().unwrap_or("").trim();
                        let line = match option["description"].as_str().map(str::trim) {
                            Some(d) if !d.is_empty() => format!("  {}. {label}: {d}", n + 1),
                            _ => format!("  {}. {label}", n + 1),
                        };
                        block.push(line);
                    }
                    block.join("\n")
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            (
                one_line(&line),
                Detail {
                    content: Some(clip(&full, MAX_DETAIL)).filter(|c| !c.is_empty()),
                    ..Detail::default()
                },
            )
        }
        _ => {
            let first = args
                .as_object()
                .and_then(|map| {
                    map.iter()
                        .filter(|(k, _)| !matches!(k.as_str(), "id" | "type" | "status"))
                        .find_map(|(_, v)| v.as_str().filter(|v| !v.trim().is_empty()))
                })
                .unwrap_or("");
            (one_line(first), Detail::default())
        }
    }
}

/// An edit as a unified diff, two lines of context.
fn unified(old: &str, new: &str, name: &str) -> String {
    similar::TextDiff::from_lines(old, new)
        .unified_diff()
        .context_radius(2)
        .header(&format!("a/{name}"), &format!("b/{name}"))
        .to_string()
        .trim_end()
        .to_owned()
}

fn count_diff(diff: &str) -> (usize, usize) {
    diff.lines().fold((0, 0), |(a, r), line| {
        if line.starts_with('+') && !line.starts_with("+++") {
            (a + 1, r)
        } else if line.starts_with('-') && !line.starts_with("---") {
            (a, r + 1)
        } else {
            (a, r)
        }
    })
}

/// A path as it reads in the repo.
fn rel(path: &str, repo: &str) -> String {
    match path.strip_prefix(repo).and_then(|p| p.strip_prefix('/')) {
        Some(inside) if !repo.is_empty() => inside.to_owned(),
        _ => path.to_owned(),
    }
}

fn clip(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

fn one_line(text: &str) -> String {
    clip(
        &text.split_whitespace().collect::<Vec<_>>().join(" "),
        MAX_SUMMARY,
    )
}

fn duration(ms: u64) -> String {
    let s = (ms + 500) / 1000;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, s % 3600 / 60),
    }
}

/// Items as a list shows them: each at its first place, in its latest version.
pub fn collapse(items: Vec<Item>) -> Vec<Item> {
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<Item> = Vec::new();
    for item in items {
        match at.get(item.id()) {
            Some(&i) => out[i] = item,
            None => {
                at.insert(item.id().to_owned(), out.len());
                out.push(item);
            }
        }
    }
    out
}

/// A transcript read as it grows.
pub struct Tail {
    file: File,
    /// Where reading began: past 0, the start of the conversation wasn't read.
    start: u64,
    offset: u64,
    partial: Vec<u8>,
    /// In the middle of a line too long to keep: skip to its end.
    skipping: bool,
    mapper: Mapper,
}

impl Tail {
    /// Opens `path`, starting at most `INITIAL_BYTES` from its end.
    pub fn open(path: &Path, repo: &str) -> Result<Tail> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        let offset = len.saturating_sub(INITIAL_BYTES);
        Ok(Tail {
            file,
            start: offset,
            offset,
            partial: Vec::new(),
            // Mid-file: the first line is cut, so it's dropped.
            skipping: offset > 0,
            mapper: Mapper::new(Agent::of(path), repo),
        })
    }

    /// Whether the file at `path` isn't the one being read any more: cut shorter
    /// than what was read of it, or another file under the same name. One that's
    /// gone hasn't been replaced.
    fn replaced(&self, path: &Path) -> bool {
        let Ok(now) = std::fs::metadata(path) else {
            return false;
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let id = |m: &std::fs::Metadata| (m.dev(), m.ino());
            if self.file.metadata().is_ok_and(|open| id(&open) != id(&now)) {
                return true;
            }
        }
        now.len() < self.offset
    }

    /// Whatever was written since the last read, up to `READ_CHUNK`.
    pub fn read(&mut self) -> Result<Vec<Item>> {
        self.file.seek(SeekFrom::Start(self.offset))?;
        let mut buf = Vec::new();
        (&mut self.file)
            .take(READ_CHUNK as u64)
            .read_to_end(&mut buf)?;
        self.offset += buf.len() as u64;
        let mut items = Vec::new();
        let mut rest = buf.as_slice();
        while let Some(end) = rest.iter().position(|&b| b == b'\n') {
            let (line, after) = rest.split_at(end);
            rest = &after[1..];
            if std::mem::take(&mut self.skipping) {
                self.partial.clear();
                continue;
            }
            if self.partial.is_empty() {
                items.extend(self.mapper.line(line));
            } else {
                self.partial.extend_from_slice(line);
                let whole = std::mem::take(&mut self.partial);
                items.extend(self.mapper.line(&whole));
            }
        }
        if !self.skipping {
            self.partial.extend_from_slice(rest);
            if self.partial.len() > MAX_LINE {
                self.partial.clear();
                self.skipping = true;
            }
        }
        Ok(items)
    }

    /// Reads until caught up: what opening a chat shows.
    pub fn read_all(&mut self) -> Result<Vec<Item>> {
        let mut items = Vec::new();
        loop {
            let before = self.offset;
            items.extend(self.read()?);
            if self.offset == before {
                return Ok(items);
            }
        }
    }
}

/// What a relook does with where the daemon says the transcript is.
#[derive(Debug, PartialEq)]
enum Look {
    /// Open this transcript and send it as the chat.
    Open(PathBuf),
    /// Tell the browser there's no conversation to show yet.
    Missing,
    /// Keep what it has.
    Stay,
}

/// A reset replaces the chat; otherwise items are added, or replace the item
/// with their id (a tool call that finished). Sent as `WebMsg::Chat`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ChatUpdate {
    pub session: SessionId,
    /// An ended chat's key (backlog #498), when this is one: `session` is 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub past: Option<String>,
    pub items: Vec<Item>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub reset: bool,
    /// Older items exist that weren't loaded.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub more: bool,
    /// No transcript known for this session.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub missing: bool,
    /// The session is gone.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub gone: bool,
}

impl ChatUpdate {
    fn added(session: SessionId, items: Vec<Item>) -> ChatUpdate {
        ChatUpdate {
            session,
            past: None,
            items,
            reset: false,
            more: false,
            missing: false,
            gone: false,
        }
    }

    fn reset(session: SessionId, items: Vec<Item>) -> ChatUpdate {
        ChatUpdate {
            reset: true,
            ..ChatUpdate::added(session, items)
        }
    }
}

/// A transcript named but not on disk counts as none: Claude Code names it in its
/// hooks before it writes it, and opening it would fail on every relook, leaving
/// the browser with nothing to show. It's opened once it's there.
fn look(chat: Option<PathBuf>, current: Option<&PathBuf>, told_missing: bool) -> Look {
    match chat.filter(|path| path.is_file()) {
        Some(path) if current != Some(&path) => Look::Open(path),
        None if current.is_none() && !told_missing => Look::Missing,
        _ => Look::Stay,
    }
}

/// Follows one session's chat for a browser, sending its updates to
/// `tx` until it closes. A reset message replaces what the browser has; others add
/// to it, replacing items with the same id.
pub async fn follow(socket: PathBuf, session: SessionId, tx: mpsc::Sender<ChatUpdate>) {
    while !tx.is_closed() {
        match follow_once(&socket, session, &tx).await {
            Ok(()) => return,
            Err(e) => tracing::debug!(session, "chat: {e:#}"),
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

/// Sends an ended chat's transcript once (backlog #498): its agent isn't
/// running, so nothing more comes. Asking the daemon for it clears its unread
/// mark.
pub async fn follow_past(socket: PathBuf, key: String, tx: mpsc::Sender<ChatUpdate>) {
    let update = match past_once(&socket, &key).await {
        Ok(update) => update,
        Err(e) => {
            tracing::debug!(key, "past chat: {e:#}");
            ChatUpdate {
                missing: true,
                ..ChatUpdate::reset(0, Vec::new())
            }
        }
    };
    let _ = tx
        .send(ChatUpdate {
            past: Some(key),
            ..update
        })
        .await;
}

async fn past_once(socket: &Path, key: &str) -> Result<ChatUpdate> {
    let (client, _pushes) = Client::connect(socket).await?;
    let (transcript, cwd) = client.past_chat(key).await?;
    let Some(path) = transcript.filter(|p| p.is_file()) else {
        return Ok(ChatUpdate {
            missing: true,
            ..ChatUpdate::reset(0, Vec::new())
        });
    };
    let repo = cwd.unwrap_or_default().to_string_lossy().into_owned();
    let (t, items) = tokio::task::spawn_blocking(move || {
        let mut t = Tail::open(&path, &repo)?;
        let items = t.read_all()?;
        anyhow::Ok((t, items))
    })
    .await??;
    let mut items = collapse(items);
    let older = items.len().saturating_sub(INITIAL_ITEMS);
    items.drain(..older);
    Ok(ChatUpdate {
        more: older > 0 || t.start > 0,
        ..ChatUpdate::reset(0, items)
    })
}

async fn follow_once(
    socket: &Path,
    session: SessionId,
    tx: &mpsc::Sender<ChatUpdate>,
) -> Result<()> {
    let (client, _pushes) = Client::connect(socket).await?;
    let mut tail: Option<(PathBuf, Tail)> = None;
    let mut told_missing = false;
    let mut tick = tokio::time::interval(POLL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    for n in 0u32.. {
        tick.tick().await;
        if n % RELOOK_EVERY == 0 {
            let info = client.list().await?.into_iter().find(|s| s.id == session);
            let Some(info) = info else {
                tx.send(ChatUpdate {
                    gone: true,
                    ..ChatUpdate::reset(session, Vec::new())
                })
                .await?;
                return Ok(());
            };
            // Written over, it's opened again: reading on would find nothing.
            let current = tail
                .as_ref()
                .filter(|(path, t)| !t.replaced(path))
                .map(|(path, _)| path);
            match look(info.chat, current, told_missing) {
                Look::Open(path) => {
                    let repo = info.cwd.to_string_lossy().into_owned();
                    let opened = path.clone();
                    let (t, items) = tokio::task::spawn_blocking(move || {
                        let mut t = Tail::open(&opened, &repo)?;
                        let items = t.read_all()?;
                        anyhow::Ok((t, items))
                    })
                    .await??;
                    let mut items = collapse(items);
                    let older = items.len().saturating_sub(INITIAL_ITEMS);
                    items.drain(..older);
                    tx.send(ChatUpdate {
                        more: older > 0 || t.start > 0,
                        ..ChatUpdate::reset(session, items)
                    })
                    .await?;
                    tail = Some((path, t));
                    continue;
                }
                Look::Missing => {
                    told_missing = true;
                    tx.send(ChatUpdate {
                        missing: true,
                        ..ChatUpdate::reset(session, Vec::new())
                    })
                    .await?;
                }
                Look::Stay => {}
            }
        }
        if let Some((path, t)) = tail.take() {
            let (t, items) = tokio::task::spawn_blocking(move || {
                let mut t = t;
                let items = t.read();
                (t, items)
            })
            .await?;
            let items = items?;
            if !items.is_empty() {
                tx.send(ChatUpdate::added(session, collapse(items))).await?;
            }
            tail = Some((path, t));
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod follow_tests;
#[cfg(test)]
mod item_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_transcript_not_yet_written_is_missing_until_it_is() {
        // Claude Code names its transcript in every hook, before (or without)
        // writing it. Opening it then failed, and the follower retried silently,
        // so the browser sat on "Opening…" for good (#242).
        let dir = std::env::temp_dir().join(format!("valk-chat-look-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("abc.jsonl");
        let _ = std::fs::remove_file(&path);

        assert_eq!(look(Some(path.clone()), None, false), Look::Missing);
        assert_eq!(look(Some(path.clone()), None, true), Look::Stay);

        std::fs::write(&path, "").unwrap();
        assert_eq!(
            look(Some(path.clone()), None, true),
            Look::Open(path.clone())
        );
        assert_eq!(look(Some(path.clone()), Some(&path), false), Look::Stay);
        assert_eq!(look(None, None, false), Look::Missing);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Lines as Copilot CLI 1.0.128 wrote them (trimmed), backlog #469.
    #[test]
    fn a_copilot_turn() {
        let ev = |t: &str, id: &str, data: Value| {
            json!({"type": t, "id": id, "data": data,
            "timestamp": "2026-12-17T06:37:56.183Z", "parentId": null})
        };
        let items = feed(
            Agent::Copilot,
            &[
                ev(
                    "session.start",
                    "e0",
                    json!({"producer": "copilot-agent", "sessionId": "s"}),
                ),
                ev(
                    "user.message",
                    "e1",
                    json!({"content": "fix add", "transformedContent":
                    "<current_datetime>…</current_datetime>\n\nfix add\n\nValkyrie: decisions…"}),
                ),
                ev(
                    "assistant.message",
                    "e2",
                    json!({"messageId": "m1", "content": "",
                    "toolRequests": [{"toolCallId": "c1", "name": "view",
                        "arguments": {"path": "/w/app/calc.py"}}]}),
                ),
                ev(
                    "tool.execution_complete",
                    "e3",
                    json!({"toolCallId": "c1", "success": true,
                    "result": {"content": "1. def add(a, b):"}}),
                ),
                ev(
                    "assistant.message",
                    "e4",
                    json!({"messageId": "m2", "content": "",
                    "toolRequests": [{"toolCallId": "c2", "name": "apply_patch", "arguments":
                        "*** Begin Patch\n*** Update File: /w/app/calc.py\n@@\n def add(a, b):\n-    return a - b\n+    return a + b\n*** End Patch\n"}]}),
                ),
                ev(
                    "tool.execution_complete",
                    "e5",
                    json!({"toolCallId": "c2", "success": true,
                    "result": {"content": "Modified 1 file(s)"}}),
                ),
                ev(
                    "assistant.message",
                    "e6",
                    json!({"messageId": "m3", "content": "",
                    "toolRequests": [{"toolCallId": "c3", "name": "bash",
                        "arguments": {"command": "cargo build", "mode": "sync"}}]}),
                ),
                ev(
                    "tool.execution_complete",
                    "e7",
                    json!({"toolCallId": "c3", "success": true,
                    "shellExecution": {"exitCode": 101}, "result": {"content":
                        "error: could not find `Cargo.toml`\n<shellId: 0 completed with exit code 101>"}}),
                ),
                ev(
                    "assistant.message",
                    "e8",
                    json!({"messageId": "m4", "content": "",
                    "toolRequests": [{"toolCallId": "c4", "name": "bash",
                        "arguments": {"command": "gh pr merge 1"}}]}),
                ),
                ev(
                    "tool.execution_complete",
                    "e9",
                    json!({"toolCallId": "c4", "success": false,
                    "error": {"message": "Denied by preToolUse hook: merging is the user's", "code": "denied"}}),
                ),
                ev(
                    "assistant.message",
                    "e10",
                    json!({"messageId": "m5", "phase": "final_answer",
                    "content": "Fixed `add`."}),
                ),
                ev("abort", "e11", json!({"reason": "user_initiated"})),
            ],
        );
        assert_eq!(
            kinds(&items),
            [
                "user fix add",
                "Read calc.py Ok",
                "Edit calc.py (+1/-1) Ok",
                "Bash cargo build Error",
                "Bash gh pr merge 1 Denied",
                "say Fixed `add`.",
                "mark Interrupted",
            ]
        );
        let Item::Tool { detail, .. } = &items[3] else {
            panic!("{:?}", items[3]);
        };
        assert_eq!(
            detail.result.as_deref(),
            Some("exit 101\nerror: could not find `Cargo.toml`")
        );
        let Item::Tool { detail, .. } = &items[2] else {
            panic!("{:?}", items[2]);
        };
        assert!(
            detail
                .diff
                .as_deref()
                .unwrap()
                .contains("+    return a + b")
        );
    }

    #[test]
    fn a_copilot_patch_gets_a_card_per_file() {
        let patch = "*** Begin Patch\n*** Add File: /w/app/new.txt\n+hello\n*** Delete File: /w/app/old.txt\n*** End Patch\n";
        let mut m = Mapper::new(Agent::Copilot, "/w/app");
        let started = m.patch("c9", patch);
        assert_eq!(
            kinds(&started),
            ["Write new.txt (+1 lines) Running", "Delete old.txt Running"]
        );
        let done = m.line(
            json!({"type": "tool.execution_complete", "id": "e",
                   "data": {"toolCallId": "c9", "success": true, "result": {"content": "ok"}}})
            .to_string()
            .as_bytes(),
        );
        assert_eq!(
            kinds(&done),
            ["Write new.txt (+1 lines) Ok", "Delete old.txt Ok"]
        );
    }

    #[test]
    fn a_copilot_transcript_is_told_by_its_first_line() {
        let dir = std::env::temp_dir().join(format!("valk-chat-cp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("events.jsonl");
        std::fs::write(
            &path,
            "{\"type\":\"session.start\",\"data\":{\"producer\":\"copilot-agent\"}}\n",
        )
        .unwrap();
        assert_eq!(Agent::of(&path), Agent::Copilot);
        std::fs::write(&path, "{\"type\":\"user\"}\n").unwrap();
        assert_eq!(Agent::of(&path), Agent::Claude);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    pub(super) fn feed(agent: Agent, lines: &[Value]) -> Vec<Item> {
        let mut m = Mapper::new(agent, "/w/app");
        collapse(
            lines
                .iter()
                .flat_map(|l| m.line(l.to_string().as_bytes()))
                .collect(),
        )
    }

    pub(super) fn kinds(items: &[Item]) -> Vec<String> {
        items
            .iter()
            .map(|i| match i {
                Item::User { text, .. } => format!("user {text}"),
                Item::Say { text, .. } => format!("say {text}"),
                Item::Tool {
                    tool,
                    summary,
                    status,
                    ..
                } => format!("{tool} {summary} {status:?}"),
                Item::Mark { text, .. } => format!("mark {text}"),
            })
            .collect()
    }

    #[test]
    fn a_claude_turn() {
        let items = feed(
            Agent::Claude,
            &[
                json!({"type":"user","uuid":"u1","message":{"content":"fix the test"}}),
                json!({"type":"user","uuid":"u0","isMeta":true,"message":{"content":"caveat"}}),
                json!({"type":"user","uuid":"u2","message":{"content":"<command-name>/model</command-name>"}}),
                json!({"type":"assistant","uuid":"a1","message":{"content":[{"type":"thinking","thinking":"hm"}]}}),
                json!({"type":"assistant","uuid":"a2","message":{"content":[{"type":"text","text":"Looking."}]}}),
                json!({"type":"assistant","uuid":"a3","message":{"content":[{"type":"tool_use","id":"t1","name":"Edit",
                    "input":{"file_path":"/w/app/src/x.rs","old_string":"a\nb\n","new_string":"a\nc\n"}}]}}),
                json!({"type":"assistant","uuid":"a4","message":{"content":[{"type":"tool_use","id":"t2","name":"Bash",
                    "input":{"command":"cargo  test\n -q"}}]}}),
                json!({"type":"user","uuid":"r1","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}),
                json!({"type":"user","uuid":"r2","message":{"content":[{"type":"tool_result","tool_use_id":"t2","is_error":true,
                    "content":"Permission for this command was denied by the auto mode classifier."}]}}),
                json!({"type":"assistant","uuid":"a5","isSidechain":true,"message":{"content":[{"type":"text","text":"sub"}]}}),
                json!({"type":"attachment","uuid":"q1","attachment":{"type":"queued_command","commandMode":"prompt","prompt":"also docs"}}),
                json!({"type":"system","subtype":"turn_duration","durationMs":125_400}),
                json!({"type":"user","uuid":"u3","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}),
            ],
        );
        assert_eq!(
            kinds(&items),
            [
                "user fix the test",
                "say Looking.",
                "Edit src/x.rs (+1/-1) Ok",
                "Bash cargo test -q Denied",
                "user also docs",
                "mark Worked for 2m 5s",
                "mark Interrupted",
            ]
        );
        let Item::Tool { detail, .. } = &items[2] else {
            panic!()
        };
        assert_eq!(detail.file.as_deref(), Some("src/x.rs"));
        assert!(detail.diff.as_deref().unwrap().contains("-b\n+c"));
        assert_eq!(detail.result.as_deref(), Some("ok"));
    }

    #[test]
    fn a_claude_question_shows_in_full() {
        let long = "I filed backlog #74 while fixing #68: a session's current item is whichever \
                    one it touched last, so a handoff note on an old, still-open item makes that \
                    item current again. Do you want it fixed here on its own branch and PR?";
        let items = feed(
            Agent::Claude,
            &[
                json!({"type":"assistant","uuid":"a","message":{"content":[{"type":"tool_use","id":"q",
                "name":"AskUserQuestion","input":{"questions":[
                    {"question":long,"header":"Backlog #74","multiSelect":false,"options":[
                        {"label":"Fix it here (Recommended)","description":"Take #74 on its own branch."},
                        {"label":"Leave for the board","description":"Leave #74 proposed."}]},
                    {"question":"Which checks?","header":"Checks","multiSelect":true,"options":[
                        {"label":"Clippy"},{"label":"Tests","description":"cargo test"}]}]}}]}}),
            ],
        );
        let Item::Tool {
            summary, detail, ..
        } = &items[0]
        else {
            panic!()
        };
        assert_eq!(summary, "Backlog #74 · Checks");
        let content = detail.content.as_deref().unwrap();
        assert_eq!(
            content,
            format!(
                "Backlog #74\n{long}\n  1. Fix it here (Recommended): Take #74 on its own branch.\n  \
                 2. Leave for the board: Leave #74 proposed.\n\n\
                 Checks (pick any)\nWhich checks?\n  1. Clippy\n  2. Tests: cargo test"
            )
        );
    }

    #[test]
    fn a_pasted_prompt_shows_as_what_you_sent() {
        // The daemon sends a reply from the web app as a bracketed paste, and
        // Claude Code writes a pasted prompt wrapped in `<pasted_content>` tags.
        // The leading `<` read as a system tag, so the reply never reached the
        // chat, though the terminal showed it and the agent answered it (#325).
        let paste = |id: &str, body: &str| {
            format!("<pasted_content id=\"{id}\">\n{body}\n\n</pasted_content id=\"{id}\">")
        };
        let items = feed(
            Agent::Claude,
            &[
                json!({"type":"user","uuid":"u1","origin":{"kind":"human"},"message":{"content":
                    format!("\n\n{}\n", paste("1e30", "okay yeah lets follow through\n\nwith your plan."))}}),
                json!({"type":"user","uuid":"u2","message":{"content":
                    format!("new error \n\n{}\n", paste("485e", "> cargo test\nfailed"))}}),
                json!({"type":"user","uuid":"u3","message":{"content":[{"type":"text","text":
                    paste("9b96", "<div> is wrong here")}]}}),
                json!({"type":"attachment","uuid":"q1","attachment":{"type":"queued_command",
                    "commandMode":"prompt","prompt":paste("c06b", "also the docs")}}),
            ],
        );
        assert_eq!(
            kinds(&items),
            [
                "user okay yeah lets follow through\n\nwith your plan.",
                "user new error \n\n> cargo test\nfailed",
                "user <div> is wrong here",
                "user also the docs",
            ]
        );
    }

    #[test]
    fn a_claude_image_shows_once() {
        let image = json!({"type":"image","source":{"type":"base64","data":"…"}});
        let items = feed(
            Agent::Claude,
            &[
                json!({"type":"user","uuid":"u1","message":{"content":[
                    {"type":"text","text":"[Image #1] [Image #2] look"}, image, image]}}),
                json!({"type":"user","uuid":"u2","isMeta":true,"message":{"content":[
                    {"type":"text","text":"[Image: source: /p/1.png]"}]}}),
                json!({"type":"user","uuid":"u3","message":{"content":[image]}}),
            ],
        );
        assert_eq!(
            kinds(&items),
            ["user [Image #1] [Image #2] look", "user [image]"]
        );
    }

    #[test]
    fn a_running_claude_tool_is_updated_in_place() {
        let mut m = Mapper::new(Agent::Claude, "");
        let first = m.line(
            json!({"type":"assistant","uuid":"a","message":{"content":[{"type":"tool_use","id":"t","name":"Read",
                "input":{"file_path":"/etc/hosts"}}]}})
            .to_string()
            .as_bytes(),
        );
        assert!(matches!(
            &first[..],
            [Item::Tool {
                status: Status::Running,
                ..
            }]
        ));
        let done = m.line(
            json!({"type":"user","uuid":"r","message":{"content":[{"type":"tool_result","tool_use_id":"t",
                "content":[{"type":"text","text":"127.0.0.1"}]}]}})
            .to_string()
            .as_bytes(),
        );
        assert_eq!(done[0].id(), "t");
        assert!(matches!(
            &done[..],
            [Item::Tool {
                status: Status::Ok,
                ..
            }]
        ));
        // A result for a call not seen (read from mid-file) is dropped.
        let orphan = m.line(
            json!({"type":"user","uuid":"r2","message":{"content":[{"type":"tool_result","tool_use_id":"zz","content":"x"}]}})
                .to_string()
                .as_bytes(),
        );
        assert!(orphan.is_empty());
    }

    #[test]
    fn a_codex_turn() {
        let ev = |item: Value| json!({"type":"event_msg","payload":{"type":"item_completed","item":item}});
        let items = feed(
            Agent::Codex,
            &[
                json!({"type":"response_item","payload":{"type":"message"}}),
                ev(
                    json!({"type":"UserMessage","id":"u","content":[{"type":"text","text":"touch a"}]}),
                ),
                ev(json!({"type":"Reasoning","id":"r"})),
                ev(
                    json!({"type":"AgentMessage","id":"m","content":[{"type":"Text","text":"On it."}]}),
                ),
                ev(
                    json!({"type":"CommandExecution","id":"c1","command":["/usr/bin/bash","-lc","touch a"],
                    "status":"completed","exit_code":0,"aggregated_output":""}),
                ),
                ev(
                    json!({"type":"CommandExecution","id":"c2","command":["/usr/bin/bash","-lc","false"],
                    "status":"completed","exit_code":1,"aggregated_output":"boom"}),
                ),
                ev(
                    json!({"type":"FileChange","id":"f","status":"completed","changes":{
                    "/w/app/a.txt":{"type":"update","unified_diff":"--- a\n+++ b\n@@\n-x\n+y\n+z"},
                    "/w/app/b.txt":{"type":"add","content":"1\n2\n"}}}),
                ),
                ev(
                    json!({"type":"Extension","kind":"web.search","id":"s","query":"rust  similar"}),
                ),
                ev(
                    json!({"type":"McpToolCall","id":"p","server":"node_repl","tool":"js",
                    "arguments":{"title":"Open the browser"},"status":"failed",
                    "result":{"content":[{"type":"text","text":"No browser"}],"isError":true}}),
                ),
                ev(json!({"type":"ImageView","id":"i","path":"file:///w/app/shot.png"})),
                json!({"type":"event_msg","payload":{"type":"task_complete","duration_ms":4000}}),
                json!({"type":"event_msg","payload":{"type":"turn_aborted","reason":"interrupted"}}),
            ],
        );
        assert_eq!(
            kinds(&items),
            [
                "user touch a",
                "say On it.",
                "Bash touch a Ok",
                "Bash false Error",
                "Edit a.txt (+2/-1) Ok",
                "Write b.txt (+2 lines) Ok",
                "WebSearch rust similar Ok",
                "node_repl.js Open the browser Error",
                "View shot.png Ok",
                "mark Worked for 4s",
                "mark Interrupted",
            ]
        );
        let Item::Tool { detail, .. } = &items[3] else {
            panic!()
        };
        assert_eq!(detail.result.as_deref(), Some("exit 1\nboom"));
    }

    /// A pi session file (backlog #430): its tool calls under Claude's cards,
    /// a `!` command, an abort and an error, and nothing from extensions.
    #[test]
    fn a_pi_turn() {
        let msg = |id: &str, m: Value| json!({"type":"message","id":id,"parentId":null,"timestamp":"2026-12-16T10:00:00.000Z","message":m});
        let items = feed(
            Agent::Pi,
            &[
                json!({"type":"session","version":3,"id":"s","cwd":"/w/app"}),
                msg("a0", json!({"role":"system","content":"You are pi."})),
                json!({"type":"custom_message","id":"c0","customType":"valkyrie","content":"rules","display":false}),
                msg("u1", json!({"role":"user","content":"fix the test"})),
                msg(
                    "a1",
                    json!({"role":"assistant","stopReason":"toolUse","content":[
                    {"type":"thinking","thinking":"hmm"},
                    {"type":"text","text":"Looking."},
                    {"type":"toolCall","id":"t1","name":"read","arguments":{"path":"/w/app/src/a.rs"}},
                    {"type":"toolCall","id":"t2","name":"edit","arguments":{"path":"src/a.rs",
                        "edits":[{"oldText":"x\n","newText":"y\nz\n"}]}},
                    {"type":"toolCall","id":"t3","name":"bash","arguments":{"command":"cargo test"}}]}),
                ),
                msg(
                    "r1",
                    json!({"role":"toolResult","toolCallId":"t1","toolName":"read","isError":false,"content":[{"type":"text","text":"x"}]}),
                ),
                msg(
                    "r2",
                    json!({"role":"toolResult","toolCallId":"t2","toolName":"edit","isError":false,"content":[]}),
                ),
                msg(
                    "r3",
                    json!({"role":"toolResult","toolCallId":"t3","toolName":"bash","isError":true,"content":[{"type":"text","text":"1 failed"}]}),
                ),
                msg(
                    "b1",
                    json!({"role":"bashExecution","command":"git status","output":"dirty","exitCode":1,"cancelled":false}),
                ),
                msg(
                    "a2",
                    json!({"role":"assistant","stopReason":"aborted","content":[{"type":"text","text":"Half"}]}),
                ),
                json!({"type":"compaction","id":"k1","summary":"…","firstKeptEntryId":"u1"}),
                msg(
                    "a3",
                    json!({"role":"assistant","stopReason":"error","errorMessage":"429 rate limited","content":[]}),
                ),
            ],
        );
        assert_eq!(
            kinds(&items),
            [
                "user fix the test",
                "say Looking.",
                "Read src/a.rs Ok",
                "Edit src/a.rs (+2/-1) Ok",
                "Bash cargo test Error",
                "Bash git status Error",
                "say Half",
                "mark Interrupted",
                "mark Conversation compacted",
                "mark Stopped: 429 rate limited",
            ]
        );
        let Item::Tool { detail, .. } = &items[5] else {
            panic!()
        };
        assert_eq!(detail.result.as_deref(), Some("exit 1\ndirty"));
    }

    /// pi's file is told by its header, whatever it's named.
    #[test]
    fn a_pi_session_file_is_known_by_its_header() {
        let dir = std::env::temp_dir().join(format!("valk-chat-pi-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pi = dir.join("2026-12-16T10-00-00-000Z_0b1c.jsonl");
        std::fs::write(
            &pi,
            "{\"type\":\"session\",\"version\":3,\"id\":\"0b1c\"}\n",
        )
        .unwrap();
        let claude = dir.join("0b1c.jsonl");
        std::fs::write(&claude, "{\"type\":\"user\",\"message\":{}}\n").unwrap();
        assert_eq!(Agent::of(&pi), Agent::Pi);
        assert_eq!(Agent::of(&claude), Agent::Claude);
        assert_eq!(Agent::of(&dir.join("rollout-1-x.jsonl")), Agent::Codex);
        assert_eq!(Agent::of(&dir.join("gone.jsonl")), Agent::Claude);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tail_reads_whole_lines_as_they_arrive() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("valk-tail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("c.jsonl");
        let line = |uuid: &str, text: &str| {
            json!({"type":"user","uuid":uuid,"message":{"content":text}}).to_string()
        };
        std::fs::write(&path, format!("{}\nnot json\n", line("1", "one"))).unwrap();
        let mut tail = Tail::open(&path, "").unwrap();
        assert_eq!(kinds(&tail.read_all().unwrap()), ["user one"]);
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        let two = line("2", "two");
        let (a, b) = two.split_at(10);
        write!(f, "{a}").unwrap();
        assert!(tail.read().unwrap().is_empty(), "half a line waits");
        writeln!(f, "{b}").unwrap();
        assert_eq!(kinds(&tail.read().unwrap()), ["user two"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn items_serialize_for_the_app() {
        let item = Item::Tool {
            id: "t".into(),
            tool: "Bash".into(),
            summary: "ls".into(),
            status: Status::Denied,
            detail: Detail {
                command: Some("ls".into()),
                ..Detail::default()
            },
        };
        assert_eq!(
            serde_json::to_value(&item).unwrap(),
            json!({"k":"tool","id":"t","tool":"Bash","summary":"ls","status":"denied",
                   "detail":{"command":"ls"}})
        );
    }
}
