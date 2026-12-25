//! A chat's life after its turn (backlog #498): at ~160 chats a month their
//! agents can't all stay running. One that has sat idle for the settings'
//! `idle_minutes` is ended, its row staying in Chat as a past chat; opening it
//! shows its transcript without starting anything, and a reply resumes it on
//! the account it started on, never another. Ending is never a needs-you: only
//! a question or a prompt is, and a chat showing either is never ended.

use crate::Registry;
use crate::session::{Session, now_ms};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;
use valkyrie_proto::{AgentState, ChatReply, ChatSettings, JobEnv, Reply};

/// Variables for a spawn, as `SpawnSpec::env`.
type Env = Vec<(String, Option<String>)>;

/// How often live chats are checked for idling.
pub(crate) const IDLE_EVERY: Duration = Duration::from_secs(60);

/// Whether a chat in `state`, quiet since `quiet_ms`, is due to end at `now`
/// under `idle_minutes` (0: never). Mid-turn, or waiting on a question or a
/// prompt, it never is.
pub(crate) fn due(state: AgentState, quiet_ms: u64, now: u64, idle_minutes: u32) -> bool {
    idle_minutes > 0
        && matches!(state, AgentState::Idle | AgentState::ReviewReady)
        && now.saturating_sub(quiet_ms) >= u64::from(idle_minutes) * 60_000
}

/// Why a chat that started on `started_on` can't come back under `settings`,
/// without reading the env file: a resume that would run it on another
/// account is refused, as a restore is (backlog #452).
pub(crate) fn account_bar(started_on: Option<&JobEnv>, settings: &ChatSettings) -> Option<String> {
    match started_on {
        Some(was) if *was == settings.env => None,
        Some(was) => Some(format!(
            "it ran on account {}, and the chat settings now name {}",
            was.describe(),
            settings.env.describe()
        )),
        None => Some("its log doesn't say which account it ran on".to_owned()),
    }
}

/// `argv` (a resume command) with `text` as the agent's first message, as
/// `chat_command` passes one: last, and as `-i` for Copilot.
pub(crate) fn with_message(mut argv: Vec<String>, agent: &str, text: &str) -> Result<Vec<String>> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(argv);
    }
    ensure!(!text.starts_with('-'), "a message can't start with '-'");
    if agent == "copilot" {
        argv.push("-i".to_owned());
    }
    argv.push(text.to_owned());
    Ok(argv)
}

/// `s`'s reply, if its turn ended and nobody has opened it since.
fn unread_reply(s: &Session) -> Option<ChatReply> {
    let info = s.info();
    (info.status.state == AgentState::ReviewReady && !info.status.seen).then(|| ChatReply {
        key: s.key(),
        name: info.name,
        text: info.status.summary.unwrap_or_default(),
        seq: info.status.seq,
    })
}

impl Registry {
    /// Ends each live chat that has idled past the settings' `idle_minutes`
    /// (backlog #498). Its event log says so, and whether its last reply was
    /// still unread, so its row keeps the mark.
    pub(crate) fn end_idle_chats(&self, now: u64) {
        let idle = self.chats.get().idle_minutes;
        if idle == 0 {
            return;
        }
        let due: Vec<Arc<Session>> = self
            .all()
            .into_iter()
            .filter(|s| s.is_chat() && !s.exited())
            .filter(|s| {
                let status = s.info().status;
                due(status.state, s.quiet_since(), now, idle)
            })
            .collect();
        for s in due {
            let info = s.info();
            let unread = info.status.state == AgentState::ReviewReady && !info.status.seen;
            s.log_idled(unread);
            if let Some(reply) = unread_reply(&s) {
                self.chats.keep_reply(reply);
            }
            tracing::info!(session = info.id, unread, "ended an idle chat");
            if let Err(e) = self.kill_session(info.id) {
                tracing::warn!(session = info.id, "couldn't end an idle chat: {e:#}");
            }
        }
    }

    /// Chats' replies nobody has opened (backlog #530): the live ones, and those
    /// of chats that ended idle since, until they're read or resumed.
    pub(crate) fn chat_replies(&self) -> Vec<ChatReply> {
        let mut out: Vec<ChatReply> = self
            .all()
            .iter()
            .filter(|s| s.is_chat() && !s.exited())
            .filter_map(|s| unread_reply(s))
            .collect();
        for kept in self.chats.kept_replies() {
            if !out.iter().any(|r| r.key == kept.key) {
                out.push(kept);
            }
        }
        out
    }

    /// Ended chat `key` was read or went on: its reply is no news any more.
    pub(crate) fn drop_reply(&self, key: &str) {
        if self.chats.drop_reply(key) {
            self.host.changed.notify_one();
        }
    }

    /// Answers `ClientMsg::PastChat`: an ended chat's transcript, to read
    /// without starting its agent. Opening it clears its unread mark.
    pub(crate) async fn past_chat(&self, key: &str) -> Result<Reply> {
        ensure!(crate::history::valid_key(key), "{key:?} is not a past chat");
        let path = self.host.transcript_dir.join(format!("{key}.events.jsonl"));
        ensure!(path.is_file(), "no past chat {key}");
        self.drop_reply(key);
        tokio::task::spawn_blocking(move || {
            let run = valkyrie_context::digest::read_run(&path, 0, now_ms())?;
            ensure!(run.chat, "that session wasn't a chat");
            if run.unread {
                let mut log = std::fs::OpenOptions::new()
                    .append(true)
                    .open(&path)
                    .with_context(|| format!("open {}", path.display()))?;
                // In one write: its program may still be going, and a line of
                // the session's own would land inside one written in pieces.
                let line = format!("{}\n", json!({"t": now_ms(), "k": "chat_seen"}));
                log.write_all(line.as_bytes())?;
            }
            Ok(Reply::PastChat {
                transcript: run.transcript,
                cwd: run.home,
            })
        })
        .await?
    }

    /// The env a past chat resumes with: its own account's, read again, only
    /// while the settings still name it (backlog #498).
    pub(crate) fn resume_chat_env(
        &self,
        started_on: Option<&JobEnv>,
    ) -> Result<(Env, ChatSettings)> {
        let settings = self.chats.get();
        if let Some(why) = account_bar(started_on, &settings) {
            bail!("can't resume this chat: {why}");
        }
        let env = crate::chats::account_env(&settings)?;
        Ok((env, settings))
    }
}

/// Ends idle chats every `IDLE_EVERY` (in a debug build, `$VALK_CHAT_IDLE_EVERY_MS`).
pub(crate) async fn watch_idle_chats(registry: Arc<Registry>) {
    let every = std::env::var("VALK_CHAT_IDLE_EVERY_MS")
        .ok()
        .filter(|_| cfg!(debug_assertions))
        .and_then(|ms| ms.parse().ok())
        .map_or(IDLE_EVERY, Duration::from_millis);
    let mut interval = tokio::time::interval(every);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        registry.end_idle_chats(now_ms());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn a_chat_ends_only_idle_and_past_its_time() {
        let m = 60_000;
        assert!(due(AgentState::Idle, 0, 15 * m, 15));
        assert!(due(AgentState::ReviewReady, 0, 15 * m, 15));
        assert!(!due(AgentState::ReviewReady, 0, 15 * m - 1, 15));
        assert!(!due(AgentState::Working, 0, 60 * m, 15));
        // A question or a prompt waits on you: never ended under it.
        assert!(!due(AgentState::Blocked, 0, 60 * m, 15));
        assert!(!due(AgentState::Idle, 0, 600 * m, 0), "0 is never");
    }

    #[test]
    fn a_chat_resumes_only_on_its_own_account() {
        let s = ChatSettings {
            env: JobEnv::File(PathBuf::from("/k/private.env")),
            ..ChatSettings::default_in(&std::env::temp_dir())
        };
        assert_eq!(account_bar(Some(&s.env), &s), None);
        let why = account_bar(Some(&JobEnv::Inherit), &s).unwrap();
        assert!(
            why.contains("inherit") && why.contains("private.env"),
            "{why}"
        );
        assert!(account_bar(None, &s).is_some());
    }

    /// An idle chat ends with its unread mark kept and stays out of Needs you;
    /// its row reads idled and unread until it's opened, opening reads its
    /// transcript without starting it, and a reply resumes it on its own
    /// account only (backlog #498).
    #[cfg(unix)]
    #[tokio::test]
    async fn an_idle_chat_ends_and_a_reply_resumes_it_on_its_own_account() {
        use crate::lock::Locked;
        use std::os::unix::fs::PermissionsExt;
        use std::path::Path;
        use valkyrie_proto::{SessionKind, Size, SpawnSpec};
        let dir = std::env::temp_dir().join(format!("valk-chat-life-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = dir.join("state");
        std::fs::create_dir_all(&dir).unwrap();
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &state,
            Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        valkyrie_proto::ensure_private_dir(&state).unwrap();
        std::fs::create_dir_all(state.join("sessions")).unwrap();
        let mut settings = ChatSettings::default_in(&dir);
        settings.idle_minutes = 15;
        registry.chats.set(settings.clone()).unwrap();
        let size = Size { cols: 40, rows: 10 };

        // A live chat whose turn ended on a reply nobody opened.
        let spec = SpawnSpec {
            command: vec!["sleep".into(), "30".into()],
            cwd: Some(dir.clone()),
            size,
            kind: SessionKind::Chat,
            ..Default::default()
        };
        let reply = crate::spawn(&registry, spec).unwrap();
        registry.record_account(&reply, &settings);
        let Reply::Session { info } = reply else {
            panic!("no session");
        };
        let s = registry.get(info.id).unwrap();
        s.hook(
            "claude",
            1,
            json!({"hook_event_name": "UserPromptSubmit", "prompt": "hi"}),
        );
        s.hook("claude", 1, json!({"hook_event_name": "Stop"}));
        let queued = |r: &Registry| r.compute_queue().iter().any(|q| q.session == info.id);
        assert!(!queued(&registry), "an ended turn isn't needs-you");
        // Its reply is told to those who push (backlog #530), ended or not,
        // until it's read.
        let replied =
            |r: &Registry| -> Vec<String> { r.chat_replies().into_iter().map(|c| c.key).collect() };
        assert_eq!(replied(&registry), [s.key()]);
        let now = now_ms();
        registry.end_idle_chats(now + 14 * 60_000);
        assert!(registry.get(info.id).is_ok(), "not idle long enough");
        registry.end_idle_chats(now + 16 * 60_000);
        assert!(registry.get(info.id).is_err(), "ended");
        assert!(!queued(&registry), "ending isn't needs-you either");
        assert_eq!(replied(&registry), [s.key()], "ending isn't reading");
        registry.past_chat(&s.key()).await.unwrap();
        assert!(replied(&registry).is_empty(), "read");
        // Its program may go only now, and its log's last line must not land on
        // the mark that you read it.
        for _ in 0..500 {
            if s.exited() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(s.exited(), "its program went");
        let log = state.join(format!("sessions/{}.events.jsonl", s.key()));
        let run = valkyrie_context::digest::read_run(&log, 0, u64::MAX).unwrap();
        assert!(run.chat && run.idled && !run.unread, "{run:?}");
        assert_eq!(run.account, Some(JobEnv::Inherit));

        // A chat on another account never comes back on this one; one whose
        // log doesn't say is refused too.
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let claude = bin.join("claude");
        std::fs::write(&claude, "#!/bin/sh\nsleep 30\n").unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let transcript = dir.join("conv.jsonl");
        std::fs::write(&transcript, "{}\n").unwrap();
        let write = |id: u64, account: Option<serde_json::Value>| {
            let key = format!("{}-{id}", (now - 60_000) * 1_000_000);
            let mut lines = vec![
                json!({"k": "start", "t": now - 60_000, "off": 0, "agent": "claude",
                    "command": [claude, "--model", "sonnet", "hi"], "cwd": dir, "chat": true}),
                json!({"k": "conversation", "t": now - 59_000, "off": 0, "id": format!("conv-{id}")}),
                json!({"k": "hook", "t": now - 50_000, "off": 0, "agent": "claude", "ignored": false,
                    "payload": {"cwd": dir, "hook_event_name": "UserPromptSubmit", "prompt": "hi",
                        "transcript_path": transcript}}),
            ];
            if let Some(env) = account {
                lines.push(json!({"k": "account", "t": now - 58_000, "off": 0, "env": env}));
            }
            lines.push(json!({"k": "idled", "t": now - 31_000, "off": 0, "unread": true}));
            lines.push(json!({"k": "exit", "t": now - 30_000, "off": 0, "code": 0}));
            let text: String = lines.iter().map(|v| format!("{v}\n")).collect();
            std::fs::write(state.join(format!("sessions/{key}.events.jsonl")), text).unwrap();
            key
        };
        let ours = write(2, Some(json!("inherit")));
        // It moved twice (#497, read back by #505): one session still runs,
        // naming chat 2 as its origin; the other is gone.
        let work = crate::spawn(
            &registry,
            SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                cwd: Some(dir.clone()),
                size,
                origin: Some(valkyrie_proto::Origin {
                    session: 2,
                    kind: valkyrie_proto::OriginKind::Chat,
                    name: String::new(),
                }),
                ..Default::default()
            },
        )
        .unwrap();
        let Reply::Session { info: work } = work else {
            panic!("no session");
        };
        {
            use std::io::Write;
            let mut log = std::fs::OpenOptions::new()
                .append(true)
                .open(state.join(format!("sessions/{ours}.events.jsonl")))
                .unwrap();
            for (id, repo) in [(work.id, "app"), (999, "web")] {
                let line = json!({"k": "moved", "t": now - 40_000, "off": 0, "session": id, "cwd": dir.join(repo)});
                writeln!(log, "{line}").unwrap();
            }
        }
        let moved = |session, repo: &str| valkyrie_proto::Moved {
            session,
            cwd: dir.join(repo),
        };
        let carried = [moved(work.id, "app"), moved(0, "web")];
        let other = write(3, Some(json!({"file": "/k/private.env"})));
        let unsaid = write(4, None);
        let history = || async {
            let Reply::History { sessions } = registry.history().await.unwrap() else {
                panic!("not a history");
            };
            sessions
        };
        let sessions = history().await;
        let row = |k: &str| sessions.iter().find(|p| p.entry.key == k).unwrap().clone();
        assert!(row(&ours).unread && row(&ours).idled && row(&ours).cannot.is_none());
        assert_eq!(row(&ours).entry.detail, "ended after it idled");
        assert_eq!(row(&ours).moved_to, carried);
        assert!(
            row(&other)
                .cannot
                .as_deref()
                .unwrap()
                .contains("private.env")
        );
        assert!(row(&unsaid).cannot.is_some());
        for key in [&other, &unsaid] {
            let e = registry
                .resume(key, size, Vec::new(), "hi", None)
                .await
                .unwrap_err();
            assert!(e.to_string().contains("can't resume this chat"), "{e}");
        }

        // Opening it reads, starts nothing, and clears the mark.
        let live = registry.all().len();
        let Reply::PastChat { transcript: t, cwd } = registry.past_chat(&ours).await.unwrap()
        else {
            panic!("not a past chat");
        };
        assert_eq!((t, cwd), (Some(transcript.clone()), Some(dir.clone())));
        assert_eq!(registry.all().len(), live);
        let sessions = history().await;
        assert!(
            !sessions
                .iter()
                .find(|p| p.entry.key == ours)
                .unwrap()
                .unread
        );
        assert!(registry.past_chat("../x-1").await.is_err());

        // A reply brings it back on its conversation, the reply its first message.
        let (Reply::Session { info }, true) = registry
            .resume(&ours, size, Vec::new(), " and then? ", None)
            .await
            .unwrap()
        else {
            panic!("not resumed");
        };
        assert!(info.kind.is_chat());
        assert_eq!(info.command.last().map(String::as_str), Some("and then?"));
        assert!(
            info.command.contains(&"conv-2".to_owned()),
            "{:?}",
            info.command
        );
        // The resumed chat keeps the marks, and the session still running
        // links back to it under its new id.
        assert_eq!(info.moved_to, carried);
        let chat = registry.get(info.id).unwrap();
        assert_eq!(chat.info().moved_to, carried);
        assert_eq!(
            registry.get(work.id).unwrap().origin().unwrap().session,
            info.id
        );
        let log = state.join(format!("sessions/{}.events.jsonl", chat.key()));
        let again = valkyrie_context::digest::read_run(&log, 0, u64::MAX).unwrap();
        assert_eq!(again.moved, carried, "logged for the next resume");
        for s in registry.sessions.locked().values() {
            s.kill();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reply_goes_last_and_never_as_an_option() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            with_message(v(&["claude", "--resume", "c1"]), "claude", " hi ").unwrap(),
            v(&["claude", "--resume", "c1", "hi"])
        );
        assert_eq!(
            with_message(v(&["copilot", "--resume=c1"]), "copilot", "hi").unwrap(),
            v(&["copilot", "--resume=c1", "-i", "hi"])
        );
        assert_eq!(with_message(v(&["pi"]), "pi", "").unwrap(), v(&["pi"]));
        assert!(with_message(v(&["claude"]), "claude", "-rf").is_err());
    }

    /// pi 1.10 resumes with `pi --session <id> <text>` and takes the text as
    /// its next user turn, checked by a real run (backlog #504).
    #[test]
    fn a_reply_to_a_pi_chat_is_its_resume_commands_last_word() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let started = v(&["pi", "--model", "anthropic/claude-sonnet-5-5", "hello"]);
        let resume = valkyrie_agents::adapter_for(&started)
            .restore(&started, Some("p1"))
            .unwrap();
        assert_eq!(
            with_message(resume, "pi", " what next? ").unwrap(),
            v(&[
                "pi",
                "--session",
                "p1",
                "--model",
                "anthropic/claude-sonnet-5-5",
                "what next?"
            ])
        );
    }
}
