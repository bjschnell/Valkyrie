//! What an agent shows the user in its session (backlog #744): who may, and which
//! conversation's. The copies are `valkyrie_context::pictures`'.

use crate::Registry;
use crate::context::{Peer, now_secs};
use crate::lock::Locked;
use anyhow::{Context, Result, bail};
use std::io::Read;
use std::sync::Mutex;
use valkyrie_context::pictures::{MAX_BYTES, Pictures};
use valkyrie_proto::{NewPicture, Reply, SessionId};

/// One list is read, added to and written at a time.
static SHOWING: Mutex<()> = Mutex::new(());

impl Registry {
    /// Session `id`'s pictures, for the user or that session's own process. Kept by
    /// its agent's conversation, which a restart brings back; its number isn't.
    fn pictures_of(&self, id: SessionId, peer: Option<Peer>, adds: bool) -> Result<Pictures> {
        let session = self.get(id)?;
        let caller = self.caller(peer);
        if let Some(agent) = &caller.agent
            && caller.session.as_ref().map(|s| s.info().id) != Some(id)
        {
            bail!("{agent} can use only its own session's pictures");
        }
        // It names a file on this machine, which a paired device has no say in.
        if adds && caller.bridge {
            bail!("pictures are shown from this machine, not from the web app");
        }
        let key = match session.conversation() {
            Some(conversation) => conversation,
            None => format!("{}-{id}", self.boot),
        };
        Ok(Pictures::at(&self.state_dir.join("pictures"), &key))
    }

    pub(crate) async fn show_pictures(
        &self,
        id: SessionId,
        show: Vec<NewPicture>,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        let of = self.pictures_of(id, peer, true)?;
        let pictures = tokio::task::spawn_blocking(move || {
            let _one = SHOWING.locked();
            of.show(&show, now_secs())
        })
        .await??;
        if let Some(newest) = pictures.first() {
            self.get(id)?.set_shown(newest.id);
        }
        Ok(Reply::Pictures { pictures })
    }

    pub(crate) async fn pictures(&self, id: SessionId, peer: Option<Peer>) -> Result<Reply> {
        let of = self.pictures_of(id, peer, false)?;
        let pictures = tokio::task::spawn_blocking(move || of.list()).await??;
        Ok(Reply::Pictures { pictures })
    }

    pub(crate) async fn picture_file(
        &self,
        id: SessionId,
        picture: u32,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        let of = self.pictures_of(id, peer, false)?;
        let path = tokio::task::spawn_blocking(move || of.file(picture)).await??;
        Ok(Reply::Text {
            text: path.display().to_string(),
        })
    }
}

/// The picture whose path a request was answered with, itself (backlog #771).
pub(crate) async fn read(path: Result<Reply>) -> Result<Reply> {
    use base64::Engine;
    let Reply::Text { text: path } = path? else {
        bail!("no path to read");
    };
    let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        let file = std::fs::File::open(path).context("the picture is gone")?;
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        // More wouldn't fit a frame, and nothing that big was kept.
        if bytes.len() as u64 > MAX_BYTES {
            bail!("it's over {} MB", MAX_BYTES >> 20);
        }
        Ok(bytes)
    })
    .await??;
    Ok(Reply::Bytes {
        data: base64::engine::general_purpose::STANDARD.encode(bytes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{AS_CALLER, Caller};
    use crate::session::Session;
    use std::sync::Arc;
    use valkyrie_proto::SpawnSpec;

    fn as_caller(agent: Option<&str>, session: Option<Arc<Session>>, bridge: bool) {
        let agent = agent.map(str::to_string);
        AS_CALLER.with(|c| {
            *c.borrow_mut() = Some(Box::new(move || Caller {
                agent: agent.clone(),
                session: session.clone(),
                bridge,
                desktop: false,
            }))
        });
    }

    fn count(reply: Result<Reply>) -> usize {
        match reply.unwrap() {
            Reply::Pictures { pictures } => pictures.len(),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn a_session_shows_only_in_itself_and_its_conversation_keeps_them() {
        let dir = std::env::temp_dir().join(format!("valkyrie-pictures-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            std::path::Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        let session = || {
            let spec = SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                cwd: Some(dir.clone()),
                ..Default::default()
            };
            let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
                panic!("no session");
            };
            registry.get(info.id).unwrap()
        };
        let (one, two) = (session(), session());
        let (a, b) = (one.info().id, two.info().id);
        one.set_conversation(Some("conv".into()));
        let page = dir.join("flow.html");
        std::fs::write(&page, "<p>hi").unwrap();
        let show = vec![NewPicture {
            what: page.display().to_string(),
            label: String::new(),
        }];

        as_caller(Some("claude"), Some(one.clone()), false);
        assert_eq!(
            count(registry.show_pictures(a, show.clone(), None).await),
            1
        );
        assert_eq!(one.info().shown, Some(1));
        assert!(registry.show_pictures(b, show.clone(), None).await.is_err());
        as_caller(Some("claude"), Some(two.clone()), false);
        assert!(registry.pictures(a, None).await.is_err());
        assert!(registry.picture_file(a, 1, None).await.is_err());

        // A paired device looks, and names no file here.
        as_caller(None, None, true);
        assert_eq!(count(registry.pictures(a, None).await), 1);
        assert!(registry.picture_file(a, 1, None).await.is_ok());
        assert!(registry.show_pictures(a, show, None).await.is_err());
        assert_eq!(count(registry.pictures(b, None).await), 0);

        // Resumed under another number, they're there; the old number's aren't.
        two.set_conversation(Some("conv".into()));
        one.set_conversation(Some("cleared".into()));
        assert_eq!(count(registry.pictures(b, None).await), 1);
        assert_eq!(count(registry.pictures(a, None).await), 0);
        one.kill();
        two.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
