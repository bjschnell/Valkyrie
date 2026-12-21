//! Chats (backlog #452): where they run and on what, and starting one. The
//! settings are the user's only, since they can name an account; the account's
//! env file is read at each start and never kept, logged or written to the
//! restore file.

use crate::jobs::read_env_file;
use crate::lock::Locked;
use crate::{Registry, context::Peer};
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use valkyrie_proto::{
    CHAT_AGENTS, ChatSettings, JobEnv, Reply, SessionKind, Size, SpawnSpec, chat_command,
};

pub struct Chats {
    settings: Mutex<ChatSettings>,
    path: PathBuf,
}

impl Chats {
    pub fn load(path: PathBuf) -> Self {
        let settings = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Self {
            settings: Mutex::new(settings),
            path,
        }
    }

    pub(crate) fn get(&self) -> ChatSettings {
        self.settings.locked().clone()
    }

    fn set(&self, settings: ChatSettings) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            valkyrie_proto::ensure_private_dir(dir)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        let mut f = valkyrie_proto::private_file()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&tmp)?;
        std::io::Write::write_all(&mut f, serde_json::to_string(&settings)?.as_bytes())?;
        std::fs::rename(&tmp, &self.path)?;
        *self.settings.locked() = settings;
        Ok(())
    }
}

/// Refuses settings a chat couldn't start on.
fn check(s: &ChatSettings) -> Result<()> {
    ensure!(
        s.folder.is_absolute(),
        "the chat folder must be an absolute path: {}",
        s.folder.display()
    );
    ensure!(
        CHAT_AGENTS.contains(&s.agent.as_str()),
        "{:?} can't run a chat: use one of {}",
        s.agent,
        CHAT_AGENTS.join(", ")
    );
    ensure!(
        !s.model.trim().starts_with('-'),
        "a model name can't start with '-'"
    );
    if let JobEnv::File(path) = &s.env {
        read_env_file(path)?;
    }
    Ok(())
}

/// The account's variables: none for the agent's own login. An env file
/// others can read is refused, not passed over for the agent's own login: a
/// chat meant for one account never runs on another.
pub(crate) fn account_env(s: &ChatSettings) -> Result<Vec<(String, Option<String>)>> {
    match &s.env {
        JobEnv::Inherit => Ok(Vec::new()),
        JobEnv::File(path) => read_env_file(path).context(
            "the chat account's env file can't be used; fix it, or set the account to inherit",
        ),
    }
}

impl Registry {
    /// Answers `ClientMsg::ChatSettings`.
    pub(crate) fn chat_settings(
        &self,
        set: Option<ChatSettings>,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        if let Some(mut settings) = set {
            // It names the account chats run as: the user's, as a job is (#479).
            self.caller(peer).vouch("changing the chat settings")?;
            settings.model = settings.model.trim().to_owned();
            check(&settings)?;
            self.chats.set(settings)?;
        }
        Ok(Reply::ChatSettings {
            settings: self.chats.get(),
        })
    }

    /// Answers `ClientMsg::StartChat`.
    pub(crate) fn start_chat(
        &self,
        text: &str,
        model: Option<&str>,
        size: Size,
        mut env: Vec<(String, Option<String>)>,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        let caller = self.caller(peer);
        if caller.session.as_ref().is_some_and(|s| s.unattended()) {
            bail!("starting a chat is for the user, not an unattended run");
        }
        let settings = self.chats.get();
        let model = model.map(str::trim).unwrap_or(&settings.model);
        let command = chat_command(&settings.agent, model, text).map_err(anyhow::Error::msg)?;
        make_folder(&settings.folder)?;
        // The account's variables go last, over the client's.
        env.extend(account_env(&settings)?);
        let spec = SpawnSpec {
            command,
            cwd: Some(settings.folder.clone()),
            size,
            env,
            kind: SessionKind::Chat,
            // A chat gets the short start, whatever the folder says.
            profile: Some(valkyrie_proto::ContextProfile::Lean),
            ..Default::default()
        };
        crate::spawn(self, spec)
    }
}

fn make_folder(folder: &Path) -> Result<()> {
    std::fs::create_dir_all(folder)
        .with_context(|| format!("making the chat folder {}", folder.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder of the test's own; removed when it ends.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("valk-chats-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn settings_are_kept_privately_and_read_back() {
        let dir = Scratch::new("settings");
        let path = dir.path().join("state").join("chat.json");
        let chats = Chats::load(path.clone());
        assert_eq!(chats.get().agent, "claude");
        assert_eq!(chats.get().model, "sonnet");
        let mut s = chats.get();
        s.folder = dir.path().join("home");
        s.model = "haiku".into();
        chats.set(s.clone()).unwrap();
        assert_eq!(Chats::load(path.clone()).get(), s);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0);
        }
    }

    #[test]
    fn settings_a_chat_cant_start_on_are_refused() {
        let ok = ChatSettings::default_in(Path::new("/home/u"));
        assert!(check(&ok).is_ok());
        let relative = ChatSettings {
            folder: "assistant".into(),
            ..ok.clone()
        };
        assert!(check(&relative).is_err());
        let shell = ChatSettings {
            agent: "bash".into(),
            ..ok.clone()
        };
        assert!(check(&shell).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn an_env_file_others_can_read_is_refused_never_swapped_for_the_login() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Scratch::new("env");
        let file = dir.path().join("api.env");
        std::fs::write(&file, "ANTHROPIC_API_KEY=sk-test\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        let s = ChatSettings {
            env: JobEnv::File(file.clone()),
            ..ChatSettings::default_in(dir.path())
        };
        assert!(check(&s).is_err());
        let e = account_env(&s).unwrap_err();
        // The refusal names the file, never its contents.
        assert!(!format!("{e:#}").contains("sk-test"));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            account_env(&s).unwrap(),
            [("ANTHROPIC_API_KEY".to_owned(), Some("sk-test".to_owned()))]
        );
    }

    /// A chat is in Needs you only while it asks; its ended turn and its work
    /// never are (backlog #452), and an agent can't change the settings.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_chat_waits_on_you_only_with_a_question() {
        use crate::context::{AS_CALLER, Caller};
        use serde_json::json;
        let dir = Scratch::new("queue");
        let (registry, _) = crate::new_registry(
            dir.path().join("v.sock"),
            &dir.path().join("state"),
            Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        let spec = SpawnSpec {
            command: vec!["sleep".into(), "30".into()],
            cwd: Some(dir.path().to_owned()),
            size: Size { cols: 40, rows: 10 },
            kind: SessionKind::Chat,
            ..Default::default()
        };
        let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
            panic!("no session");
        };
        assert!(info.kind.is_chat());
        let s = registry.get(info.id).unwrap();
        let queued = |r: &Registry| r.compute_queue().iter().any(|q| q.session == info.id);
        s.hook(
            "claude",
            1,
            json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash", "tool_input": {"command": "ls"}}),
        );
        assert!(queued(&registry), "a prompt waits on you");
        s.hook("claude", 1, json!({"hook_event_name": "Stop"}));
        assert!(!queued(&registry), "an ended turn is a reply, not a wait");

        AS_CALLER.with(|c| {
            *c.borrow_mut() = Some(Box::new(|| Caller {
                agent: Some("claude".into()),
                session: None,
                bridge: false,
                desktop: false,
            }))
        });
        let mut set = registry.chats.get();
        set.model = "haiku".into();
        let refused = registry.chat_settings(Some(set), None).unwrap_err();
        assert!(refused.to_string().contains("for the user"), "{refused}");
        AS_CALLER.with(|c| *c.borrow_mut() = None);
        s.kill();
    }
}
