//! Moving a chat to a project (backlog #497): a handoff into a repo's folder,
//! the chat's summary written by the chat's own agent, model and account, and
//! the link drawn on both ends. The chat keeps running.
//!
//! A chat may run on a private account (decision #101), so its summary never
//! goes through another: when the chat's own agent can't write one, the move
//! takes its last reply and says why.

use crate::context::Peer;
use crate::jobs::read_env_file;
use crate::session::Session;
use crate::{Registry, spawn};
use anyhow::{Context, Result, bail, ensure};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use valkyrie_context::{extract, handoff, model};
use valkyrie_proto::{
    CHAT_AGENTS, ContextProfile, JobEnv, Moved, Origin, OriginKind, Reply, SessionId, Size,
    SpawnSpec,
};

/// How long the chat's agent gets to write the summary.
const SUMMARY_TIMEOUT: Duration = Duration::from_secs(120);
/// How much of a transcript the summary reads, from its end: the prompt keeps
/// only the newest messages anyway.
const SUMMARY_BYTES: u64 = 4 * 1024 * 1024;
/// The most of a transcript a move takes along as a file.
const TRANSCRIPT_BYTES: u64 = 64 * 1024 * 1024;
/// What a move refuses for: the user's only, as a chat may be on a private
/// account.
const VOUCH: &str = "moving a chat to a project";

/// Where and as what a chat moves (`ClientMsg::MoveChat`).
pub(crate) struct MoveTo {
    pub cwd: PathBuf,
    pub agent: String,
    pub model: String,
    pub profile: Option<ContextProfile>,
    pub summary: String,
    pub transcript: bool,
    pub size: Size,
    pub env: Vec<(String, Option<String>)>,
}

impl Registry {
    /// Answers `ClientMsg::DraftMove`. Blocks while the chat's agent writes.
    pub(crate) fn draft_move(&self, session: SessionId, peer: Option<Peer>) -> Result<Reply> {
        self.caller(peer).vouch(VOUCH)?;
        let chat = self.chat_session(session)?;
        let messages = messages(&chat, SUMMARY_BYTES)?;
        ensure!(!messages.is_empty(), "the chat has nothing said in it yet");
        let dir = self.moves_dir()?;
        Ok(match summarize(&chat, &messages, &dir) {
            Ok(summary) => Reply::MoveDraft {
                summary,
                fallback: None,
            },
            Err(e) => {
                tracing::info!(session, "move summary not written: {e:#}");
                Reply::MoveDraft {
                    summary: handoff::last_reply(&messages).unwrap_or_default(),
                    fallback: Some(format!("{e:#}")),
                }
            }
        })
    }

    /// Answers `ClientMsg::MoveChat`: starts the project session and marks the
    /// chat with it.
    pub(crate) fn move_chat(
        &self,
        session: SessionId,
        to: MoveTo,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        self.caller(peer).vouch(VOUCH)?;
        let chat = self.chat_session(session)?;
        ensure!(
            to.cwd.is_absolute() && to.cwd.is_dir(),
            "no folder {}",
            to.cwd.display()
        );
        ensure!(
            valkyrie_proto::agent::BRIEFED.contains(&to.agent.as_str()),
            "{:?} can't be started on a brief: use {}",
            to.agent,
            valkyrie_proto::agent::briefed_list()
        );
        let model = to.model.trim();
        ensure!(!model.starts_with('-'), "a model name can't start with '-'");
        let summary = to.summary.trim();
        ensure!(!summary.is_empty(), "the summary is empty");

        let name = chat.info().name;
        let dir = self.moves_dir()?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis();
        let transcript = if to.transcript {
            let messages = messages(&chat, TRANSCRIPT_BYTES)?;
            let path = dir.join(format!("{stamp}-chat-{session}.md"));
            write_private(&path, &handoff::chat_transcript(&name, &messages))?;
            Some(path)
        } else {
            None
        };
        // In a private file, not on the command line, where every local user
        // could read it (ps) and the session lists would show it.
        let brief = dir.join(format!("{stamp}-chat-{session}-brief.md"));
        write_private(
            &brief,
            &handoff::chat_brief(&name, summary, transcript.as_deref()),
        )?;
        let first = handoff::chat_first_message(&name, &brief);
        let spec = SpawnSpec {
            command: valkyrie_proto::agent::brief_command(&to.agent, model, first),
            cwd: Some(to.cwd.clone()),
            size: to.size,
            // The client's login, never the chat's account: the project
            // session runs on the repo's agent as any other does.
            env: to.env,
            profile: to.profile,
            origin: Some(Origin {
                session,
                kind: OriginKind::Chat,
                name,
            }),
            ..Default::default()
        };
        let reply = spawn(self, spec)?;
        if let Reply::Session { info } = &reply {
            chat.add_moved(Moved {
                session: info.id,
                cwd: to.cwd,
            });
            self.host.changed.notify_one();
        }
        Ok(reply)
    }

    /// Session `id`, if it's a chat.
    fn chat_session(&self, id: SessionId) -> Result<std::sync::Arc<Session>> {
        let s = self.get(id)?;
        ensure!(s.is_chat(), "session {id} isn't a chat");
        Ok(s)
    }

    /// Where moves keep their briefs and transcripts: the state folder's,
    /// readable by its owner only.
    fn moves_dir(&self) -> Result<PathBuf> {
        let dir = self.state_dir.join("moves");
        valkyrie_proto::ensure_private_dir(&self.state_dir)?;
        valkyrie_proto::ensure_private_dir(&dir)?;
        Ok(dir)
    }
}

/// The chat's messages, from the last `limit` bytes of its transcript.
fn messages(chat: &Session, limit: u64) -> Result<Vec<extract::Message>> {
    let path = chat
        .chat_path()
        .context("the chat's transcript isn't known yet; send it a message first")?;
    Ok(extract::chat_messages(&read_tail(&path, limit)?))
}

/// The last `limit` bytes of `path`; a first line cut short doesn't parse and
/// is skipped.
fn read_tail(path: &Path, limit: u64) -> Result<String> {
    let mut f = std::fs::File::open(path).with_context(|| format!("read {}", path.display()))?;
    let len = f.metadata()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(limit)))?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The summary, by the chat's own agent and model on the account it started on:
/// the one `set_account` recorded (backlog #498 logs it as `{"k":"account"}`
/// too), read again from its env file, never the settings' current one.
fn summarize(chat: &Session, messages: &[extract::Message], dir: &Path) -> Result<String> {
    let (agent, model) = agent_and_model(chat.command())?;
    let env = match chat.account() {
        Some(JobEnv::Inherit) => Vec::new(),
        Some(JobEnv::File(path)) => {
            read_env_file(&path).context("the chat's account env file can't be read now")?
        }
        None => bail!("the chat doesn't say which account it started on"),
    };
    let command = model::agent_command(&agent, model.as_deref(), handoff::CHAT_SUMMARY_SYSTEM)
        .with_context(|| format!("{agent} can't write a summary"))?;
    let prompt = handoff::summary_prompt(messages);
    let text = if agent == "copilot" {
        model::ask_copilot_with(&command, &prompt, SUMMARY_TIMEOUT, &env)
    } else {
        model::ask_with(&command, &prompt, dir, SUMMARY_TIMEOUT, &env)
    }
    .with_context(|| format!("{agent} didn't write the summary"))?;
    let text = text.trim();
    ensure!(!text.is_empty(), "{agent} wrote an empty summary");
    Ok(text.to_owned())
}

/// A chat's agent and the model it runs on, from its command line: `None` is
/// the agent's default.
fn agent_and_model(command: &[String]) -> Result<(String, Option<String>)> {
    let agent = command
        .first()
        .and_then(|p| Path::new(p).file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_owned();
    ensure!(
        CHAT_AGENTS.contains(&agent.as_str()),
        "the chat runs {agent:?}, which can't write a summary"
    );
    let model = command
        .windows(2)
        .find(|w| w[0] == "--model" || w[0] == "-m")
        .map(|w| w[1].clone())
        .or_else(|| {
            command
                .iter()
                .find_map(|a| a.strip_prefix("--model=").map(str::to_owned))
        });
    Ok((agent, model))
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    let mut file = valkyrie_proto::private_file()
        .write(true)
        .create_new(true)
        .open(path)
        .with_context(|| format!("create {}", path.display()))?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::context::{AS_CALLER, Caller};
    use std::os::unix::fs::PermissionsExt;
    use valkyrie_proto::SessionKind;

    fn as_caller(agent: Option<&'static str>) {
        AS_CALLER.with(|c| {
            *c.borrow_mut() = Some(Box::new(move || Caller {
                agent: agent.map(str::to_owned),
                session: None,
                bridge: false,
                desktop: false,
            }))
        });
    }

    struct Scratch(PathBuf);
    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("valk-move-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn registry(dir: &Path) -> std::sync::Arc<Registry> {
        crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap()
        .0
    }

    /// A `PATH` whose `claude` is a stand-in that waits, never the real one.
    fn fake_path(dir: &Path) -> (String, Option<String>) {
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let fake = bin.join("claude");
        std::fs::write(&fake, "#!/bin/sh\nsleep 30\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        ("PATH".into(), Some(path))
    }

    /// A chat on `command`, its transcript a short Claude conversation.
    fn chat(registry: &Registry, dir: &Path, command: &[&str]) -> std::sync::Arc<Session> {
        let spec = SpawnSpec {
            command: command.iter().map(|s| s.to_string()).collect(),
            env: vec![fake_path(dir)],
            cwd: Some(dir.to_owned()),
            name: Some("trip plans".into()),
            size: Size { cols: 40, rows: 10 },
            kind: SessionKind::Chat,
            ..Default::default()
        };
        let Reply::Session { info } = spawn(registry, spec).unwrap() else {
            panic!("no session");
        };
        let s = registry.get(info.id).unwrap();
        let jsonl = dir.join("chat.jsonl");
        let line = |kind: &str, text: &str| {
            serde_json::json!({"type": kind, "message": {"content": [{"type": "text", "text": text}]}})
                .to_string()
        };
        std::fs::write(
            &jsonl,
            [
                line("user", "help me plan a CLI for trips"),
                line(
                    "assistant",
                    "Let's use clap, token ghp_abcdefghijklmnopqrstuvwxyz123",
                ),
            ]
            .join("\n"),
        )
        .unwrap();
        s.set_chat_path(jsonl);
        s
    }

    /// When the chat's own agent can't write the summary, a move takes its
    /// last reply and says why; it never asks another model.
    #[test]
    fn a_chat_its_agent_cant_summarize_takes_its_last_reply() {
        let dir = Scratch::new("fallback");
        let registry = registry(&dir.0);
        let s = chat(&registry, &dir.0, &["bash"]);
        // The user's only: a chat may be on a private account.
        as_caller(Some("claude"));
        assert!(registry.draft_move(s.id, None).is_err());
        as_caller(None);
        let Reply::MoveDraft { summary, fallback } = registry.draft_move(s.id, None).unwrap()
        else {
            panic!("no draft");
        };
        assert_eq!(summary, "Let's use clap, token [redacted]");
        assert!(fallback.unwrap().contains("\"bash\""));

        // A claude chat with no account on record isn't summarized on
        // whichever login the daemon has.
        let s = chat(&registry, &dir.0, &["claude", "--model", "sonnet"]);
        let Reply::MoveDraft { fallback, .. } = registry.draft_move(s.id, None).unwrap() else {
            panic!("no draft");
        };
        assert!(fallback.unwrap().contains("account"));
        s.kill();
    }

    /// A move starts the repo's agent in the repo on a private brief, with
    /// the chat as its origin, and marks the chat; the chat keeps running.
    #[test]
    fn a_move_starts_the_project_session_and_links_both_ends() {
        let dir = Scratch::new("move");
        let registry = registry(&dir.0);
        as_caller(None);
        let s = chat(&registry, &dir.0, &["bash"]);
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let path = fake_path(&dir.0).1.unwrap();
        let to = MoveTo {
            cwd: repo.clone(),
            agent: "claude".into(),
            model: String::new(),
            profile: None,
            summary: "- wants a trips CLI\n- clap".into(),
            transcript: true,
            size: Size { cols: 40, rows: 10 },
            env: vec![("PATH".into(), Some(path))],
        };
        let Reply::Session { info } = registry.move_chat(s.id, to, None).unwrap() else {
            panic!("no session");
        };
        let origin = info.origin.clone().unwrap();
        assert_eq!((origin.session, origin.name.as_str()), (s.id, "trip plans"));
        assert_eq!(info.cwd, repo);
        assert_eq!(
            s.info().moved_to,
            [Moved {
                session: info.id,
                cwd: repo.clone()
            }]
        );
        assert!(!s.exited(), "the chat keeps running");

        let first = info.command.last().unwrap();
        assert!(
            first.starts_with("Moved from chat 'trip plans': read the brief in "),
            "{first}"
        );
        let brief_path = PathBuf::from(
            first
                .trim_start_matches("Moved from chat 'trip plans': read the brief in ")
                .trim_end_matches(" and carry on from there."),
        );
        let brief = std::fs::read_to_string(&brief_path).unwrap();
        assert!(
            brief.contains("## Summary\n- wants a trips CLI\n- clap"),
            "{brief}"
        );
        let mode = std::fs::metadata(&brief_path).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
        let transcript = brief
            .lines()
            .find_map(|l| l.strip_prefix("In ").and_then(|l| l.split(": read").next()))
            .unwrap();
        let whole = std::fs::read_to_string(transcript).unwrap();
        assert!(
            whole.contains("**You:** help me plan a CLI for trips"),
            "{whole}"
        );
        assert!(
            whole.contains("[redacted]") && !whole.contains("ghp_"),
            "{whole}"
        );

        // Only a chat moves, and only to a folder that's there.
        let to = |cwd: PathBuf| MoveTo {
            cwd,
            agent: "claude".into(),
            model: String::new(),
            profile: None,
            summary: "x".into(),
            transcript: false,
            size: Size { cols: 40, rows: 10 },
            env: Vec::new(),
        };
        assert!(registry.move_chat(info.id, to(repo.clone()), None).is_err());
        assert!(
            registry
                .move_chat(s.id, to(dir.0.join("gone")), None)
                .is_err()
        );
        registry.get(info.id).unwrap().kill();
        s.kill();
    }

    /// After a restart, the links point at the ids both ends came back as; a
    /// move whose session didn't come back keeps its repo as session 0 (#505).
    #[test]
    fn a_restore_renumbers_the_links() {
        let dir = Scratch::new("relink");
        let registry = registry(&dir.0);
        let chat = chat(&registry, &dir.0, &["bash"]);
        let work = chat_free(&registry, &dir.0);
        let origin = Origin {
            session: 40,
            kind: OriginKind::Chat,
            name: "trip plans".into(),
        };
        let moved = |session| Moved {
            session,
            cwd: dir.0.clone(),
        };
        let was =
            std::collections::HashMap::from([((Some(3), 40), chat.id), ((Some(3), 41), work.id)]);
        crate::restore::relink(
            &registry,
            &was,
            vec![
                (chat.id, Some(3), None, vec![moved(41), moved(42)]),
                (work.id, Some(3), Some(origin), Vec::new()),
            ],
        );
        assert_eq!(chat.info().moved_to, [moved(work.id), moved(0)]);
        assert_eq!(work.info().origin.unwrap().session, chat.id);
        chat.kill();
        work.kill();
    }

    /// Starts `n` programs no restart brings back, so the numbers after them
    /// shift at the next one.
    fn passing(registry: &Registry, n: usize) {
        for _ in 0..n {
            let spec = SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                size: Size { cols: 40, rows: 10 },
                ..Default::default()
            };
            spawn(registry, spec).unwrap();
        }
    }

    /// The next daemon on `registry`'s state, after a restart that isn't an
    /// upgrade: another boot, and session ids from 1 again.
    fn restarted(registry: &Registry, dir: &Path) -> std::sync::Arc<Registry> {
        crate::restore::save_now(registry).unwrap();
        for s in registry.all() {
            s.kill();
        }
        let next = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            Path::new("/bin/true"),
            1,
            0,
            registry.boot + 1,
            false,
        )
        .unwrap()
        .0;
        crate::restore::restore(&next, &next.restore_file);
        next
    }

    /// A stand-in agent of its own in `dir/<name>`, which a restart resumes while
    /// its program is there.
    fn agent(dir: &Path, name: &str) -> PathBuf {
        let home = dir.join(name);
        std::fs::create_dir_all(&home).unwrap();
        let program = home.join("claude");
        std::fs::write(&program, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    /// A chat a restart brings back.
    fn lasting_chat(registry: &Registry, dir: &Path) -> std::sync::Arc<Session> {
        let program = agent(dir, "chat");
        let s = chat(registry, dir, &[program.to_str().unwrap()]);
        s.set_conversation(Some("chat".into()));
        s.set_account(registry.chats.get().env.clone());
        s
    }

    /// A session called `name`, moved out of `chat`, on its own [`agent`].
    fn move_out(registry: &Registry, dir: &Path, chat: &Session, name: &str) -> SessionId {
        let spec = SpawnSpec {
            command: vec![agent(dir, name).to_str().unwrap().into()],
            cwd: Some(dir.join(name)),
            name: Some(name.into()),
            size: Size { cols: 40, rows: 10 },
            origin: Some(Origin {
                session: chat.id,
                kind: OriginKind::Chat,
                name: "trip plans".into(),
            }),
            ..Default::default()
        };
        let Reply::Session { info } = spawn(registry, spec).unwrap() else {
            panic!("no session");
        };
        let s = registry.get(info.id).unwrap();
        s.set_conversation(Some(name.into()));
        chat.add_moved(Moved {
            session: info.id,
            cwd: dir.join(name),
        });
        info.id
    }

    fn named(registry: &Registry, name: &str) -> std::sync::Arc<Session> {
        let all = registry.all();
        let found = all.iter().find(|s| s.info().name == name);
        found.unwrap_or_else(|| panic!("no {name}")).clone()
    }

    /// A moved session that misses a restart and comes back at the next has its
    /// origin numbered two boots ago: it isn't linked to whichever session had
    /// that number since (backlog #629).
    #[tokio::test]
    async fn a_session_back_after_two_restarts_isnt_linked_to_another() {
        let dir = Scratch::new("relink-origin");
        let first = registry(&dir.0);
        passing(&first, 2);
        let was = lasting_chat(&first, &dir.0).id;
        move_out(&first, &dir.0, &first.get(was).unwrap(), "early");

        let program = dir.0.join("early/claude");
        std::fs::remove_file(&program).unwrap();
        let second = restarted(&first, &dir.0);
        let late = move_out(&second, &dir.0, &named(&second, "trip plans"), "late");
        assert_eq!(late, was, "the move didn't get the chat's old number");

        agent(&dir.0, "early");
        let third = restarted(&second, &dir.0);
        let (chat, late) = (named(&third, "trip plans"), named(&third, "late"));
        let origin = named(&third, "early").origin().unwrap();
        assert_eq!((origin.session, origin.name.as_str()), (0, "trip plans"));
        assert_eq!(late.origin().unwrap().session, chat.id);
        assert_eq!(chat.info().moved_to.last().unwrap().session, late.id);
        for s in third.all() {
            s.kill();
        }
    }

    /// A chat's move that doesn't come back is gone, though a session that had
    /// its number a boot earlier comes back then (backlog #629).
    #[tokio::test]
    async fn a_move_that_is_gone_isnt_another_with_its_number() {
        let dir = Scratch::new("relink-moved");
        let first = registry(&dir.0);
        passing(&first, 1);
        let chat = lasting_chat(&first, &dir.0);
        let early = move_out(&first, &dir.0, &chat, "early");

        std::fs::remove_file(dir.0.join("early/claude")).unwrap();
        let second = restarted(&first, &dir.0);
        let late = move_out(&second, &dir.0, &named(&second, "trip plans"), "late");
        assert_eq!(late, early, "the moves didn't share a number");

        agent(&dir.0, "early");
        std::fs::remove_file(dir.0.join("late/claude")).unwrap();
        let third = restarted(&second, &dir.0);
        named(&third, "early");
        let moved = named(&third, "trip plans").info().moved_to;
        let sessions: Vec<_> = moved.iter().map(|m| m.session).collect();
        assert_eq!(sessions, [0, 0], "{moved:?}");
        for s in third.all() {
            s.kill();
        }
    }

    fn chat_free(registry: &Registry, dir: &Path) -> std::sync::Arc<Session> {
        let spec = SpawnSpec {
            command: vec!["bash".into()],
            cwd: Some(dir.to_owned()),
            size: Size { cols: 40, rows: 10 },
            ..Default::default()
        };
        let Reply::Session { info } = spawn(registry, spec).unwrap() else {
            panic!("no session");
        };
        registry.get(info.id).unwrap()
    }

    #[test]
    fn the_model_comes_from_the_chat_command() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            agent_and_model(&v(&["claude", "--model", "sonnet", "hi"])).unwrap(),
            ("claude".into(), Some("sonnet".into()))
        );
        assert_eq!(
            agent_and_model(&v(&["/usr/bin/pi"])).unwrap(),
            ("pi".into(), None)
        );
        assert_eq!(
            agent_and_model(&v(&["codex", "--model=gpt-5"])).unwrap(),
            ("codex".into(), Some("gpt-5".into()))
        );
        assert!(agent_and_model(&v(&["bash"])).is_err());
    }
}
