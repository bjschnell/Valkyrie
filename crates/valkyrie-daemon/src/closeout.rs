//! Close-out (backlog #362, doc 15 G3): what the user does with a session whose
//! row offers one. The classifier (`valkyrie_context::lifecycle::close_out`)
//! decides what's offered. This closes the session and takes its shipped items'
//! clean worktrees away, as `valk todo ship` does, types the next piece of its
//! chain into it, or puts its own item back in the backlog.

use crate::Registry;
use crate::context::Peer;
use crate::lock::Locked;
use anyhow::{Result, bail};
use std::sync::Arc;
use std::time::Duration;
use valkyrie_proto::{CloseAct, CloseOut, ItemChange, ItemStatus, Reply, SessionId};

/// Longest a close waits for the session's program to exit before taking its
/// worktree away; one that lingers past it keeps the worktree.
const EXIT_WAIT: Duration = Duration::from_secs(5);

impl Registry {
    pub(crate) async fn close_out(
        self: &Arc<Self>,
        id: SessionId,
        act: CloseAct,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        let session = self.get(id)?;
        let (close, clear_since) = session.close_out();
        let text = match act {
            CloseAct::Close => {
                session.log_close_out(act, clear_since);
                self.close_tidy(id).await?
            }
            CloseAct::Continue => {
                let Some(CloseOut::Left { next: Some(n), .. }) = close else {
                    bail!("nothing in its chain is ready to go on to");
                };
                let items = self.backlog.locked().load();
                let root = session.info().cwd;
                let Some(next) = items
                    .iter()
                    .find(|i| i.number == n && i.status == ItemStatus::Open)
                else {
                    bail!("#{n} isn't open any more");
                };
                session.log_close_out(act, clear_since);
                // The same answer as typing "next" after a wrap-up named it.
                if let Some(named) = session.take_named() {
                    self.user_continued(&session, named);
                }
                session.prompt(&format!(
                    "Go on to #{n} “{}”: take it with `valk todo take {n} --branch <branch>` \
                     on a new branch off the up-to-date base in this worktree ({}), and pass \
                     `-i {n}` to `valk todo note`.",
                    next.title,
                    root.display()
                ));
                format!("told it to go on to #{n}")
            }
            CloseAct::Return => {
                let Some(CloseOut::Left {
                    back: Some(item), ..
                }) = close
                else {
                    bail!("its item can't go back to the backlog now");
                };
                // The user only: `change_item` asks, and stops the session.
                let reply = self.change_item(item, ItemChange::Return, peer).await?;
                session.log_close_out(act, clear_since);
                match reply {
                    Reply::Item { item, .. } => format!("#{} is back in the backlog", item.number),
                    _ => "back in the backlog".into(),
                }
            }
        };
        Ok(Reply::Text { text })
    }

    /// Closes session `id`, then takes away the worktree of each item of its that
    /// shipped, once nothing runs there and it's clean (`take_checkout`). Says
    /// what happened.
    async fn close_tidy(self: &Arc<Self>, id: SessionId) -> Result<String> {
        let session = self.get(id)?;
        let items: Vec<_> = self
            .backlog
            .locked()
            .load()
            .into_iter()
            .filter(|i| i.boot == self.boot && i.sessions.contains(&id))
            .filter(|i| i.status == ItemStatus::Shipped && i.checkout.is_some())
            .collect();
        self.kill_session(id)?;
        let waited = tokio::time::Instant::now();
        while !session.exited() && waited.elapsed() < EXIT_WAIT {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let mut said = vec!["closed".to_owned()];
        for item in items {
            let (removed, note) = self.take_checkout(&item, true).await?;
            if removed {
                self.backlog
                    .locked()
                    .cleared(item.id, crate::session::now_ms() / 1000)?;
            }
            if !note.is_empty() {
                said.push(note);
            }
        }
        self.refresh_items();
        Ok(said.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use valkyrie_proto::{NewItem, Size, SpawnSpec};

    /// An item shipped while its session still ran in its worktree keeps the
    /// worktree; closing the session from its close-out takes it away, as `valk
    /// todo ship` would have.
    #[cfg(unix)]
    #[tokio::test]
    async fn closing_takes_the_shipped_items_clean_worktree_away() {
        let dir = std::env::temp_dir().join(format!("valkyrie-closeout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app")).unwrap();
        let dir = valkyrie_proto::canonical(&dir).unwrap();
        let git = |at: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(at)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
        };
        let main = dir.join("app");
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["commit", "-q", "--allow-empty", "-m", "init"]);
        git(
            &main,
            &["worktree", "add", "-q", "-b", "fix/1-a", "../app-1"],
        );
        let at = dir.join("app-1");
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        let spec = SpawnSpec {
            command: vec!["sh".into(), "-c".into(), "exec sleep 30".into()],
            cwd: Some(at.clone()),
            name: None,
            size: Size { cols: 40, rows: 10 },
            env: Vec::new(),
            worktree: None,
            hidden: false,
        };
        let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
            panic!("no session");
        };
        let item = {
            let b = registry.backlog.locked();
            let new = NewItem {
                title: "item 1".into(),
                cwd: Some(main.clone()),
                ..Default::default()
            };
            let id = b.add(&new, "human", 1).unwrap().id;
            let open = ItemChange::Status {
                status: ItemStatus::Open,
            };
            b.change(id, &open, 1).unwrap();
            let checkout = Some(("fix/1-a".to_owned(), at.clone()));
            b.launched(id, info.id, registry.boot, &[], checkout, 1)
                .unwrap()
        };
        // Shipped while the session ran in it: the worktree stayed (#238).
        let shipped = ItemChange::Status {
            status: ItemStatus::Shipped,
        };
        registry
            .backlog
            .locked()
            .change(item.id, &shipped, 2)
            .unwrap();
        assert!(at.exists());

        let Reply::Text { text } = registry
            .close_out(info.id, CloseAct::Close, None)
            .await
            .unwrap()
        else {
            panic!("no text");
        };
        assert!(text.starts_with("closed"), "{text}");
        assert!(!at.exists(), "{text}");
        let card = registry.backlog.locked().get(item.id).unwrap();
        assert_eq!(card.checkout, None);
        assert!(registry.get(info.id).is_err(), "the session is gone");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
