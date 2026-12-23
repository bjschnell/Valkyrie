//! Chats (backlog #452): sessions started from the Chat section with no folder
//! or agent to pick. Each runs in the configured home folder (`~/assistant`
//! unless set) on the default agent and model, with that folder's steering
//! (Lean once the user sets it). A chat whose turn ended never waits on the
//! user: only a question or a permission prompt does. Chats stay out of the
//! Inbox's Sessions list and have a section of their own.

use crate::JobEnv;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// What a session is for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    /// Work in a folder: what every session was before chats.
    #[default]
    Work,
    /// A chat (backlog #452).
    Chat,
    /// A kind from a newer build: treated as work.
    #[serde(other)]
    Unknown,
}

impl SessionKind {
    pub fn is_work(&self) -> bool {
        !matches!(self, SessionKind::Chat)
    }

    pub fn is_chat(&self) -> bool {
        matches!(self, SessionKind::Chat)
    }
}

/// Where a session came from (backlog #497): the chat it was moved out of.
/// Kept across restore; both ends draw the link only while each names the
/// other, so an id a restart gave to another session never links.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Origin {
    pub session: crate::SessionId,
    #[serde(default)]
    pub kind: OriginKind,
    /// The chat's name when it moved, so the link reads after the chat ends.
    #[serde(default)]
    pub name: String,
}

/// What a session came from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum OriginKind {
    /// Moved out of a chat (backlog #497).
    #[default]
    Chat,
    /// A kind from a newer build.
    #[serde(other)]
    Unknown,
}

/// A move out of a chat (backlog #497), as the chat keeps it: the session it
/// started and where.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Moved {
    pub session: crate::SessionId,
    /// The folder it started in.
    pub cwd: PathBuf,
}

/// A chat's reply nobody has opened yet (backlog #530).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ChatReply {
    /// The chat's history key, which outlives its session: a chat ends once it
    /// idles, often before a push about it is tapped.
    pub key: String,
    pub name: String,
    /// Its last line, as its row says it.
    #[serde(default)]
    pub text: String,
    /// Which turn: each is news once.
    #[cfg_attr(test, ts(type = "number"))]
    pub seq: u64,
}

/// Where and as what a chat moves (backlog #497), for a client to send.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatMoveTo {
    pub cwd: PathBuf,
    pub agent: String,
    /// Empty: the agent's default.
    pub model: String,
    /// `None`: the folder's own.
    pub profile: Option<crate::ContextProfile>,
    pub summary: String,
    pub transcript: bool,
    pub size: crate::Size,
}

/// Where chats run and on what. Only the user sets it: it can name an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ChatSettings {
    /// The home folder chats run in; made when the first chat starts.
    pub folder: PathBuf,
    /// `claude`, `codex`, `pi` or `copilot`.
    pub agent: String,
    /// The agent's own model name; empty: the agent's default.
    #[serde(default)]
    pub model: String,
    /// The account chats run as: the agent's own login unless an env file
    /// (readable by its owner only, as for jobs) is named.
    #[serde(default)]
    pub env: JobEnv,
    /// A chat whose agent has sat idle this long is ended, to be resumed
    /// when it's replied to (backlog #498); 0: never.
    #[serde(default = "default_idle_minutes")]
    pub idle_minutes: u32,
}

/// Claude's prompt cache lasts five minutes, so a chat resumed after longer
/// costs about what one kept running would; fifteen covers a back-and-forth.
pub const DEFAULT_IDLE_MINUTES: u32 = 15;

fn default_idle_minutes() -> u32 {
    DEFAULT_IDLE_MINUTES
}

/// The agents a chat can run on.
pub const CHAT_AGENTS: [&str; 4] = ["claude", "codex", "pi", "copilot"];

impl ChatSettings {
    /// `~/assistant`, Claude Code on Sonnet, on its own login.
    pub fn default_in(home: &std::path::Path) -> Self {
        Self {
            folder: home.join("assistant"),
            agent: "claude".to_owned(),
            model: "sonnet".to_owned(),
            env: JobEnv::Inherit,
            idle_minutes: DEFAULT_IDLE_MINUTES,
        }
    }
}

impl Default for ChatSettings {
    fn default() -> Self {
        Self::default_in(&crate::home_dir())
    }
}

/// The agent's command line for a chat that opens on `text` (empty: none).
/// `model` overrides the settings' for this chat.
pub fn chat_command(agent: &str, model: &str, text: &str) -> Result<Vec<String>, String> {
    if !CHAT_AGENTS.contains(&agent) {
        return Err(format!(
            "{agent:?} can't run a chat: use one of {}",
            CHAT_AGENTS.join(", ")
        ));
    }
    let text = text.trim();
    // It goes last, where a leading dash would read as an option.
    if text.starts_with('-') {
        return Err("a first message can't start with '-'".to_owned());
    }
    let mut argv = vec![agent.to_owned()];
    let model = model.trim();
    if !model.is_empty() {
        // Codex spells it -m, and takes --model too; one spelling for all.
        argv.extend(["--model".to_owned(), model.to_owned()]);
    }
    if !text.is_empty() {
        // Copilot takes a first message only as `-i`.
        if agent == "copilot" {
            argv.push("-i".to_owned());
        }
        argv.push(text.to_owned());
    }
    Ok(argv)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_opens_on_its_model_and_first_message() {
        assert_eq!(
            chat_command("claude", "sonnet", " hi there ").unwrap(),
            ["claude", "--model", "sonnet", "hi there"]
        );
        assert_eq!(chat_command("pi", "", "").unwrap(), ["pi"]);
        assert_eq!(
            chat_command("copilot", "gpt-5", "hi").unwrap(),
            ["copilot", "--model", "gpt-5", "-i", "hi"]
        );
    }

    #[test]
    fn a_chat_refuses_an_unknown_agent_and_a_leading_dash() {
        assert!(chat_command("bash", "", "hi").is_err());
        assert!(chat_command("claude", "sonnet", "-rf").is_err());
    }

    /// The origin (backlog #497) is an addition (#96): an old spec reads
    /// without one, a spec without one writes none, and a newer kind reads.
    #[test]
    fn an_origin_is_optional_on_the_wire() {
        let old: crate::SpawnSpec = serde_json::from_str(
            r#"{"command":["claude"],"cwd":null,"name":null,"size":{"cols":80,"rows":24}}"#,
        )
        .unwrap();
        assert_eq!(old.origin, None);
        assert!(!serde_json::to_string(&old).unwrap().contains("origin"));
        let spec = crate::SpawnSpec {
            origin: Some(Origin {
                session: 7,
                kind: OriginKind::Chat,
                name: "trip".into(),
            }),
            ..Default::default()
        };
        let back: crate::SpawnSpec =
            serde_json::from_str(&serde_json::to_string(&spec).unwrap()).unwrap();
        assert_eq!(back, spec);
        let newer: Origin = serde_json::from_str(r#"{"session":3,"kind":"board"}"#).unwrap();
        assert_eq!((newer.kind, newer.name.as_str()), (OriginKind::Unknown, ""));
    }

    #[test]
    fn an_old_build_reads_a_new_kind_as_work() {
        let k: SessionKind = serde_json::from_str("\"board\"").unwrap();
        assert!(k.is_work());
    }
}
