//! Close-out (backlog #362, doc 15 G3): what the user does with a session whose
//! row offers one. The classifier (`valkyrie_context::lifecycle::close_out`)
//! decides what's offered. This closes the session and takes its shipped items'
//! clean worktrees away, as `valk todo ship` does, types the next piece of its
//! chain into it, or puts its own item back in the backlog.
//!
//! Backlog #404: a close soon after a session read all clear is recorded as a
//! supervisor step (`close` on `clear`), and three in three sessions propose an
//! auto-close policy. Accepted, the close watcher closes a session that has read
//! all clear for [`AUTO_CLOSE_AFTER`] the same way, and logs it for the away
//! digest.

use crate::Registry;
use crate::context::Peer;
use crate::lock::Locked;
use crate::session::Session;
use anyhow::{Result, bail};
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use valkyrie_context::policy::{self, Trigger};
use valkyrie_context::steps;
use valkyrie_proto::{
    AgentState, CloseAct, CloseOut, ItemChange, ItemStatus, Reply, SessionId, StepAction,
};

/// How long a session reads all clear before an auto-close policy closes it
/// (backlog #404).
pub(crate) const AUTO_CLOSE_AFTER: Duration = Duration::from_secs(10 * 60);

/// [`AUTO_CLOSE_AFTER`], or in a debug build `$VALK_AUTO_CLOSE_MS`, for trying
/// it out.
pub(crate) fn auto_close_after_ms() -> u64 {
    std::env::var("VALK_AUTO_CLOSE_MS")
        .ok()
        .filter(|_| cfg!(debug_assertions))
        .and_then(|ms| ms.parse().ok())
        .unwrap_or(AUTO_CLOSE_AFTER.as_millis() as u64)
}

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
                session.log_close_out(act, clear_since, None);
                let after = clear_since.map(|t| crate::session::now_ms().saturating_sub(t));
                if close == Some(CloseOut::Clear)
                    && let Some(after) = after.filter(|a| *a <= steps::CLOSE_WITHIN_MS)
                {
                    self.record_close(&session, StepAction::Close, after, None);
                }
                self.close_tidy(id).await?
            }
            CloseAct::Continue => {
                let Some(CloseOut::Left { next: Some(n), .. }) = close else {
                    bail!("nothing in its chain is ready to go on to");
                };
                if !session.runs_agent() {
                    bail!("no agent runs in session {id}");
                }
                let items = self.backlog.locked().load();
                let root = session.info().cwd;
                let Some(next) = items
                    .iter()
                    .find(|i| i.number == n && i.status == ItemStatus::Open)
                else {
                    bail!("#{n} isn't open any more");
                };
                session.log_close_out(act, clear_since, None);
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
                session.log_close_out(act, clear_since, None);
                match reply {
                    Reply::Item { item, .. } => format!("#{} is back in the backlog", item.number),
                    _ => "back in the backlog".into(),
                }
            }
        };
        Ok(Reply::Text { text })
    }

    /// Records the user's close of an all-clear session, or an auto-close by
    /// `policy`, in the project's `supervisor.jsonl` (`taken`: `close`, or `leave`
    /// when the user kept it open). The user's may make a policy worth proposing.
    pub(crate) fn record_close(
        &self,
        session: &Session,
        taken: StepAction,
        after_ms: u64,
        policy: Option<u32>,
    ) {
        let info = session.info();
        let root = valkyrie_context::project::root(&info.cwd);
        let now = crate::session::now_ms() / 1000;
        let record = steps::Record {
            at: now,
            // A close ends the session, so this names one session once.
            session: format!(
                "{} (session {}), {} after all clear",
                info.name,
                info.id,
                minutes(after_ms)
            ),
            trigger: Trigger::Clear,
            offered: StepAction::Close,
            taken,
            pr: String::new(),
            policy,
            features: None,
            via: steps::Via::Item,
        };
        if let Err(e) = self.context.locked().record_step(&root, &record, now) {
            tracing::warn!("couldn't record a close: {e:#}");
        }
        if policy.is_none() && taken == StepAction::Close {
            self.learn(&root, &session.key(), now);
        }
    }

    /// The user typed into `session` after it had read all clear for `after_ms`,
    /// as long as an auto-close waits: an answer against the policy (backlog
    /// #404), which starts its count over.
    pub(crate) fn kept_open(&self, session: &Session, after_ms: u64) {
        tracing::info!(
            session = session.info().id,
            after_ms,
            "user kept an all-clear session open"
        );
        self.record_close(session, StepAction::Leave, after_ms, None);
    }

    /// The close watcher (backlog #404): marks each live agent session that
    /// reads all clear in a project with an active auto-close policy, so its row
    /// says it'll close, and closes the ones that have read all clear for
    /// [`auto_close_after_ms`]. Stopped by the Context setting and by `valk
    /// supervise off`.
    pub(crate) async fn watch_closes(self: &Arc<Self>) {
        let running = {
            let sup = self.supervisor.locked();
            sup.context_on.unwrap_or(crate::supervise::context_on)() && sup.on()
        };
        let now = crate::session::now_ms();
        let wait = auto_close_after_ms();
        let mut policies: HashMap<PathBuf, Option<u32>> = HashMap::new();
        let mut due = Vec::new();
        for s in self.listed() {
            if s.exited() || s.agent_behind().is_none() {
                continue;
            }
            // Never under an agent mid-turn, whoever started the turn.
            let state = s.info().status.state;
            if !matches!(state, AgentState::Idle | AgentState::ReviewReady) {
                if s.set_auto_close(None) {
                    self.reclassify(&s);
                }
                continue;
            }
            let (close, since) = s.close_out();
            let policy = match since.filter(|_| running && close == Some(CloseOut::Clear)) {
                Some(_) => {
                    let root = valkyrie_context::project::root(&s.info().cwd);
                    *policies
                        .entry(root.clone())
                        .or_insert_with(|| self.auto_close_policy(&root))
                }
                None => None,
            };
            if s.set_auto_close(policy) {
                self.reclassify(&s);
            }
            if let (Some(id), Some(since)) = (policy, since)
                && now.saturating_sub(since) >= wait
            {
                due.push((s, id, since));
            }
        }
        if running {
            self.close_driven(now, wait).await;
        }
        for (s, policy, since) in due {
            if let Err(e) = self.auto_close(&s, policy, since).await {
                tracing::warn!(session = s.info().id, "couldn't auto-close: {e:#}");
            }
        }
    }

    fn auto_close_policy(&self, root: &Path) -> Option<u32> {
        let decisions = self.context.locked().load(root);
        policy::step_policy(&decisions, StepAction::Close, Trigger::Clear)
    }

    /// Closes `session` by its auto-close `policy`, as closing it from its row
    /// does, and logs it: a `supervisor` step and an auto `closeout` in its event
    /// log (the away digest's line), the step in `supervisor.jsonl`, and the
    /// outcome, handled, in `policy.jsonl`.
    async fn auto_close(
        self: &Arc<Self>,
        session: &Arc<Session>,
        policy: u32,
        since: u64,
    ) -> Result<()> {
        let info = session.info();
        let after = crate::session::now_ms().saturating_sub(since);
        session.log_step(json!({
            "trigger": Trigger::Clear.as_str(),
            "reason": format!("all clear for {}", minutes(after)),
            "action": StepAction::Close.as_str(),
            "offered": StepAction::Close.as_str(),
            "auto": true,
            "policy": policy,
        }));
        session.log_close_out(CloseAct::Close, Some(since), Some(policy));
        self.record_close(session, StepAction::Close, after, Some(policy));
        let said = self.close_tidy(info.id).await?;
        tracing::info!(
            session = info.id,
            policy,
            said,
            "auto-closed an all-clear session"
        );
        let root = valkyrie_context::project::root(&info.cwd);
        let now = crate::session::now_ms() / 1000;
        let record = valkyrie_context::outcome::Record {
            at: now,
            session: session.key(),
            policy,
            scope: "project".into(),
            project: root.display().to_string(),
            // Nobody's left to override a closed session.
            overridden: false,
            how: "closed".into(),
            via: Some(steps::Via::Item.as_str().to_owned()),
            said: None,
            name: Some(info.name),
        };
        if let Err(e) = self.context.locked().record_outcome(&root, &record, now) {
            tracing::warn!("couldn't record a policy's outcome: {e:#}");
        }
        Ok(())
    }

    /// Closes session `id`, then takes away the worktree of each item of its that
    /// shipped, once nothing runs there and it's clean (`take_checkout`). Says
    /// what happened.
    pub(crate) async fn close_tidy(self: &Arc<Self>, id: SessionId) -> Result<String> {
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

/// `3m` for a span in ms, rounded down; under a minute is `0m`.
fn minutes(ms: u64) -> String {
    format!("{}m", ms / 60_000)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::Path;
    use valkyrie_proto::{NewItem, Size, SpawnSpec};

    /// An item shipped while its session still ran in its worktree keeps the
    /// worktree; closing the session from its close-out takes it away, as `valk
    /// todo ship` would have.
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
            ..Default::default()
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

    /// An item shipped from its session before its branch merged (backlog #792):
    /// closing the session keeps the worktree, and says why.
    #[tokio::test]
    async fn closing_keeps_a_shipped_items_unmerged_work() {
        let dir = std::env::temp_dir().join(format!("valkyrie-closekeep-{}", std::process::id()));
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
        git(&at, &["commit", "-q", "--allow-empty", "-m", "not merged"]);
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
            ..Default::default()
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
        assert!(text.contains("not merged"), "{text}");
        assert!(at.exists(), "{text}");
        let card = registry.backlog.locked().get(item.id).unwrap();
        assert!(card.checkout.is_some(), "the card still says where it is");
        assert!(registry.get(info.id).is_err(), "the session is gone");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Three sessions the user closed soon after they read all clear propose an
    /// auto-close policy. Accepted, a session that reads all clear says it'll
    /// close, and once it has for ten minutes the watcher closes it and takes its
    /// shipped item's worktree away, as the user's close does.
    #[tokio::test]
    async fn three_quick_closes_learn_an_auto_close_that_closes_the_next() {
        use valkyrie_proto::{DecisionKind, DecisionStatus, ReviewAction};
        let dir = std::env::temp_dir().join(format!("valkyrie-autoclose-{}", std::process::id()));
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
        crate::extract::set_mode(&registry.host.context_dir, valkyrie_proto::AutoMode::Off)
            .unwrap();
        registry.supervisor.locked().context_on = Some(|| true);
        // A session on a shipped item in its own worktree, all clear.
        let all_clear = |n: u32| {
            let branch = format!("fix/{n}-a");
            let leaf = format!("../app-{n}");
            git(&main, &["worktree", "add", "-q", "-b", &branch, &leaf]);
            let at = dir.join(format!("app-{n}"));
            let spec = SpawnSpec {
                command: vec!["sh".into(), "-c".into(), "exec sleep 30".into()],
                cwd: Some(at.clone()),
                name: Some(format!("s{n}")),
                size: Size { cols: 40, rows: 10 },
                env: Vec::new(),
                worktree: None,
                hidden: false,
                ..Default::default()
            };
            let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
                panic!("no session");
            };
            let b = registry.backlog.locked();
            let new = NewItem {
                title: format!("item {n}"),
                cwd: Some(main.clone()),
                ..Default::default()
            };
            let id = b.add(&new, "human", 1).unwrap().id;
            let open = ItemChange::Status {
                status: ItemStatus::Open,
            };
            b.change(id, &open, 1).unwrap();
            b.launched(
                id,
                info.id,
                registry.boot,
                &[],
                Some((branch, at.clone())),
                1,
            )
            .unwrap();
            let shipped = ItemChange::Status {
                status: ItemStatus::Shipped,
            };
            b.change(id, &shipped, 2).unwrap();
            drop(b);
            let s = registry.get(info.id).unwrap();
            s.driven_by("claude");
            s.read_clean();
            registry.reclassify(&s);
            assert_eq!(s.close_out().0, Some(CloseOut::Clear), "session {n}");
            (s, at)
        };
        let root = valkyrie_context::project::root(&main);
        let close_policies = || {
            registry
                .context
                .locked()
                .load(&root)
                .into_iter()
                .filter(|d| d.kind == DecisionKind::Policy && d.body.starts_with("template: close"))
                .collect::<Vec<_>>()
        };
        for n in 1..=3 {
            assert!(
                close_policies().is_empty(),
                "proposed after {} closes",
                n - 1
            );
            let (s, at) = all_clear(n);
            registry
                .close_out(s.info().id, CloseAct::Close, None)
                .await
                .unwrap();
            assert!(!at.exists());
        }
        let proposed = close_policies();
        assert_eq!(proposed.len(), 1);
        assert_eq!(proposed[0].status, DecisionStatus::Proposed);
        assert!(
            proposed[0].body.contains("> s3 (session"),
            "{}",
            proposed[0].body
        );

        // Proposed isn't accepted: the next all-clear session stays as it was.
        let (s, at) = all_clear(4);
        registry.watch_closes().await;
        assert!(!s.info().work.unwrap().line.contains("closes itself"));
        let now = crate::session::now_ms();
        registry
            .context
            .locked()
            .review(
                &root,
                proposed[0].id,
                &ReviewAction::Accept,
                None,
                None,
                now / 1000,
            )
            .unwrap();
        registry.watch_closes().await;
        let line = s.info().work.unwrap().line;
        assert!(line.starts_with("all clear · closes itself soon"), "{line}");
        assert!(
            registry.get(s.info().id).is_ok(),
            "closed before its ten minutes"
        );
        assert!(at.exists());

        s.clear_since_ms(now - AUTO_CLOSE_AFTER.as_millis() as u64 - 1000);
        registry.watch_closes().await;
        assert!(registry.get(s.info().id).is_err(), "not auto-closed");
        assert!(!at.exists(), "its shipped item's worktree stayed");
        let steps = registry.context.locked().steps(&root, now / 1000);
        let by_policy: Vec<_> = steps.iter().filter(|r| r.policy.is_some()).collect();
        assert_eq!(by_policy.len(), 1);
        assert_eq!(by_policy[0].taken, StepAction::Close);
        assert_eq!(by_policy[0].trigger, Trigger::Clear);

        // A prompt typed past the ten minutes keeps it open, and counts against.
        let (s, at) = all_clear(5);
        s.clear_since_ms(now - AUTO_CLOSE_AFTER.as_millis() as u64 - 1000);
        let heard = s.hook(
            "claude",
            1,
            serde_json::json!({"hook_event_name": "UserPromptSubmit", "prompt": "one more thing"}),
        );
        assert!(
            heard
                .kept_open
                .is_some_and(|ms| ms >= AUTO_CLOSE_AFTER.as_millis() as u64)
        );
        assert_eq!(s.close_out().1, None, "the prompt ended all clear");
        registry.kept_open(&s, heard.kept_open.unwrap());
        registry.watch_closes().await;
        assert!(
            registry.get(s.info().id).is_ok(),
            "closed under the user's prompt"
        );
        assert!(at.exists());
        let steps = registry.context.locked().steps(&root, now / 1000);
        assert_eq!(steps.last().map(|r| r.taken), Some(StepAction::Leave));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
