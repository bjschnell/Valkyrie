//! Refining an item (backlog #732): starting the agent that says it back, in a
//! throwaway checkout on no branch, and closing it once its draft is settled and
//! nobody is using it. It's kept on the item apart from its `sessions`, so the item
//! still reads as not started; meanwhile only the user launches it.

use crate::backlog::{Claim, agent_command, check_model, kept_from};
use crate::context::Peer;
use crate::lock::Locked;
use crate::session::Session;
use crate::worktree::{self, GIT_TIMEOUT};
use crate::{Registry, piece_review};
use anyhow::{Context, Result, bail};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use valkyrie_context::backlog::NoteOrigin;
use valkyrie_context::{project, refine};
use valkyrie_proto::{Item, ItemStatus, Refining, Reply, SessionId, Size, SpawnSpec};

/// Set in a refining agent's session: it has nothing to build, prove or ship, so
/// the hooks that ask for that leave it alone.
pub const REFINER_ENV: &str = "VALK_REFINER";

const EVERY: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(crate) struct Book {
    /// Items whose agent is being started: a second press waits for the first.
    starting: HashSet<u32>,
    /// Messages half written in a browser, by session and device.
    half: HashSet<(SessionId, String)>,
}

pub(crate) type Refines = Mutex<Book>;

struct Starting<'a>(&'a Registry, u32);

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        self.0.refines.locked().starting.remove(&self.1);
    }
}

/// The default branch as it is now, checked out on no branch beside the repository
/// as `<repo>-refine-<n>`. A folder left there with changes is used as it is.
fn check_out(repo: &Path, n: u32) -> Result<PathBuf> {
    let root = valkyrie_proto::canonical(&project::root(repo))?;
    let default = worktree::default_branch(&root)
        .context("the repository has no main branch to read the code from")?;
    // Offline is no reason not to talk: what was fetched last will do.
    let _ = piece_review::git(
        &root,
        &["fetch", "--quiet", "origin", &default],
        GIT_TIMEOUT,
    );
    let remote = format!("refs/remotes/origin/{default}");
    let head = worktree::git_out(&root, &["rev-parse", "--verify", "--quiet", &remote])
        .or_else(|_| worktree::git_out(&root, &["rev-parse", "--verify", &default]))
        .context("the repository has no commits yet")?;
    let mut leaf = root
        .file_name()
        .context("the repository has no name")?
        .to_os_string();
    leaf.push(format!("-refine-{n}"));
    let dir = root.with_file_name(leaf);
    if dir.is_dir() {
        // Only a worktree of this repository, never a folder that happens to be there.
        if project::root(&dir) != project::root(&root) || project::checkout(&dir) != dir {
            bail!("{} is in the way", dir.display());
        }
        if left_in(&dir)?.is_none() {
            let to = ["checkout", "--quiet", "--detach", &head];
            piece_review::git(&dir, &to, GIT_TIMEOUT)?;
        }
    } else {
        let to = dir.to_string_lossy();
        let add = ["worktree", "add", "--quiet", "--detach", &to, &head];
        piece_review::git(&root, &add, GIT_TIMEOUT)?;
    }
    Ok(dir)
}

/// A plugin's own notes on its session, left in every folder an agent runs in: no work
/// of the refining agent's, where git doesn't track it.
const TOOL_STATE: &str = ".omc";

/// What taking `dir` away would lose: changed files, or commits on no branch.
fn left_in(dir: &Path) -> Result<Option<String>> {
    let count = |n: usize, what: &str| match n {
        1 => format!("1 {what}"),
        n => format!("{n} {what}s"),
    };
    let changes = worktree::git_out(dir, &["status", "--porcelain"])?;
    let tools = format!("?? {TOOL_STATE}/");
    let changed = changes.lines().filter(|l| *l != tools).count();
    if changed > 0 {
        return Ok(Some(count(changed, "changed file")));
    }
    let only_here = ["rev-list", "HEAD", "--not", "--branches", "--remotes"];
    let commits = worktree::git_out(dir, &only_here)?;
    Ok((!commits.is_empty()).then(|| count(commits.lines().count(), "commit")))
}

/// Takes a refining agent's checkout away, or says why it's still there.
fn tidy(repo: &Path, dir: &Path) -> Option<String> {
    if !dir.is_dir() {
        return None;
    }
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    let why = match left_in(dir) {
        Ok(Some(left)) => {
            return Some(format!(
                "The refining agent left {left} in {name}, so that folder is still there."
            ));
        }
        Ok(None) => {
            // Untracked, or it would have counted; a tracked one is the repository's.
            let tracked = worktree::git_out(dir, &["ls-files", "--", TOOL_STATE]);
            if tracked.is_ok_and(|t| t.is_empty()) {
                let _ = std::fs::remove_dir_all(dir.join(TOOL_STATE));
            }
            match worktree::remove(repo, dir, None, None) {
                (true, _) => return None,
                (false, why) => why,
            }
        }
        Err(e) => format!("{e:#}"),
    };
    Some(format!(
        "The refining agent's folder {name} couldn't be removed: {why}"
    ))
}

impl Registry {
    /// The session refining `item` now, if it still runs.
    pub(crate) fn refiner(&self, item: &Item) -> Option<Arc<Session>> {
        let r = item.refining.as_ref().filter(|r| r.boot == self.boot)?;
        self.get(r.session).ok().filter(|s| !s.exited())
    }

    /// Whether session `id` refines an item: like a reviewer's, it isn't one of the
    /// sessions `max_running` counts.
    pub(crate) fn is_refiner(&self, id: SessionId) -> bool {
        let items = self.items.borrow();
        let mut refining = items.iter().filter_map(|i| i.refining.as_ref());
        refining.any(|r| r.session == id && r.boot == self.boot)
    }

    /// `ClientMsg::HalfWritten`.
    pub(crate) fn half_written(&self, session: SessionId, from: String, on: bool) {
        if !self.is_refiner(session) || from.len() > 64 {
            return;
        }
        let half = &mut self.refines.locked().half;
        match on {
            true => half.insert((session, from)),
            false => half.remove(&(session, from)),
        };
    }

    /// Starts `agent` refining item `id`, or finds the one that already is. An
    /// agent may ask for it where it may launch the item.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn refine_item(
        self: &Arc<Self>,
        id: u32,
        agent: &str,
        model: Option<String>,
        size: Size,
        mut env: Vec<(String, Option<String>)>,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        if !valkyrie_proto::agent::BRIEFED.contains(&agent) {
            bail!(
                "{} can refine an item, not {agent}",
                valkyrie_proto::agent::briefed_list()
            );
        }
        let caller = self.caller(peer);
        let (item, _starting) = {
            let backlog = self.backlog.locked();
            let item = backlog.get(id)?;
            let n = item.number;
            match item.status {
                ItemStatus::Open => {}
                ItemStatus::Proposed => bail!("#{n} is proposed; accept it first"),
                other => bail!("#{n} is {}; reopen it first", other.as_str()),
            }
            if let Some(s) = self.refiner(&item) {
                return Ok(Reply::Session {
                    info: Box::new(s.info()),
                });
            }
            if caller.agent.is_some() {
                if item.kept() {
                    bail!("{}", kept_from(&item));
                }
                let by = caller.session.as_ref().map(|s| s.id);
                self.claim(&item, None, true, by, Claim::Launch)?;
                self.memory_room(&format!("refine {id}"), &format!("refining #{n}"))?;
            }
            if !self.refines.locked().starting.insert(id) {
                bail!("#{n} is being opened for refining; try again in a moment");
            }
            (item, Starting(self, id))
        };
        let model = match model {
            Some(model) => model.trim().to_owned(),
            None => (item.launch.as_ref())
                .filter(|l| l.agent == agent)
                .map(|l| l.model.clone())
                .unwrap_or_default(),
        };
        check_model(&model)?;
        let Some(repo) = item.project.clone() else {
            bail!(
                "#{} has no folder yet; pick the repository it's for",
                item.number
            );
        };
        let n = item.number;
        let dir = tokio::task::spawn_blocking(move || check_out(&repo, n)).await??;
        let brief = refine::brief(&item, &self.backlog.locked().load());
        let name: String = format!("Refine #{n} {}", item.title)
            .chars()
            .take(40)
            .collect();
        env.push(("VALK_ITEM".into(), Some(id.to_string())));
        env.push((REFINER_ENV.into(), Some("1".into())));
        let spec = SpawnSpec {
            command: agent_command(agent, &model, brief),
            cwd: Some(dir.clone()),
            name: Some(name.trim_end().to_owned()),
            size,
            env,
            ..Default::default()
        };
        let reply = crate::spawn(self, spec)?;
        let Reply::Session { info } = &reply else {
            bail!("no session came of it");
        };
        let by = Refining {
            session: info.id,
            boot: self.boot,
            agent: agent.to_owned(),
            checkout: dir,
            at: crate::context::now_secs(),
            settled: false,
        };
        self.backlog.locked().refining(id, Some(by))?;
        tracing::info!(id, session = info.id, "refining a backlog item");
        self.refresh_items();
        Ok(reply)
    }

    /// Whether nobody would miss `s`: it's between turns, nobody is looking at it,
    /// and no message to it is half written, there or in a browser. An agent whose
    /// input box can't be read is left for the user to close.
    fn unused(&self, s: &Session) -> bool {
        let half = |id| self.refines.locked().half.iter().any(|(s, _)| *s == id);
        s.clients.load(Ordering::Relaxed) == 0 && s.resting() && s.box_empty() && !half(s.id)
    }

    /// Closes the refining agents whose item is settled, and tidies up after the
    /// ones that are gone.
    pub(crate) async fn refine_tick(self: &Arc<Self>) {
        let items = self.items.borrow().clone();
        for item in items.iter() {
            let Some(r) = &item.refining else { continue };
            if self.refines.locked().starting.contains(&item.id) {
                continue;
            }
            match self.refiner(item) {
                Some(s) if (r.settled || item.closed()) && self.unused(&s) => {
                    tracing::info!(id = item.id, session = s.id, "closing a refining agent");
                    let _ = self.kill_session(s.id);
                }
                Some(_) => {}
                None => self.refined(item, r).await,
            }
        }
    }

    /// Forgets `item`'s refining agent, which is gone, and its checkout.
    async fn refined(&self, item: &Item, r: &Refining) {
        self.refines
            .locked()
            .half
            .retain(|(session, _)| *session != r.session);
        let left = self.tidied(item, r).await;
        let kept = {
            let backlog = self.backlog.locked();
            backlog.refining(item.id, None).and_then(|_| match left {
                Some(why) => {
                    let now = crate::context::now_secs();
                    let noted = backlog.note(item.id, "valkyrie", &why, NoteOrigin::Brief, now);
                    noted.map(|_| ())
                }
                None => Ok(()),
            })
        };
        if let Err(e) = kept {
            tracing::warn!(id = item.id, "couldn't end its refining: {e:#}");
        }
        self.let_go(item.id).await;
        self.refresh_items();
    }

    async fn tidied(&self, item: &Item, r: &Refining) -> Option<String> {
        let (repo, dir) = (item.project.clone()?, r.checkout.clone());
        tokio::task::spawn_blocking(move || tidy(&repo, &dir))
            .await
            .ok()?
    }

    /// Stops the agent refining `item`, which is being deleted, and tidies up once
    /// it's gone. A folder with something in it stays.
    pub(crate) fn drop_refiner(self: &Arc<Self>, item: &Item) {
        let Some(r) = item.refining.clone() else {
            return;
        };
        let session = self.refiner(item);
        if let Some(s) = &session {
            let _ = self.kill_session(s.id);
        }
        let (registry, item) = (self.clone(), item.clone());
        tokio::spawn(async move {
            for _ in 0..50 {
                if session.as_ref().is_none_or(|s| s.exited()) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            if let Some(why) = registry.tidied(&item, &r).await {
                tracing::info!(id = item.id, why, "a deleted item's refining folder stays");
            }
        });
    }
}

pub(crate) async fn run(registry: Arc<Registry>) {
    let mut interval = tokio::time::interval(EVERY);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        registry.refine_tick().await;
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::context::{AS_CALLER, Caller};
    use std::process::Command;
    use valkyrie_proto::{Intent, ItemChange, NewItem, SeenPiece};

    const SIZE: Size = Size { cols: 80, rows: 10 };

    struct World {
        dir: PathBuf,
        repo: PathBuf,
        registry: Arc<Registry>,
        item: u32,
    }

    impl Drop for World {
        fn drop(&mut self) {
            for s in self.registry.all() {
                s.kill();
            }
            AS_CALLER.with(|c| *c.borrow_mut() = None);
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn run_git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    /// Who asks, from here on.
    fn as_caller(agent: Option<&'static str>, session: Option<Arc<Session>>) {
        AS_CALLER.with(|c| {
            *c.borrow_mut() = Some(Box::new(move || Caller {
                agent: agent.map(str::to_owned),
                session: session.clone(),
                bridge: false,
                desktop: false,
            }))
        });
    }

    impl World {
        fn new(tag: &str) -> World {
            *crate::backlog::AGENT_STANDIN.locked() = Some(vec!["sleep".into(), "30".into()]);
            let dir = std::env::temp_dir().join(format!("valk-ref-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("shop")).unwrap();
            let dir = valkyrie_proto::canonical(&dir).unwrap();
            let repo = dir.join("shop");
            run_git(&repo, &["init", "-q", "-b", "main"]);
            run_git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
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
            let off = valkyrie_proto::AutoMode::Off;
            crate::extract::set_mode(&registry.host.context_dir, off).unwrap();
            registry.supervisor.locked().context_on = Some(|| true);
            as_caller(None, None);
            let new = NewItem {
                title: "Saved carts".into(),
                cwd: Some(repo.clone()),
                ..Default::default()
            };
            let item = registry.backlog.locked().add(&new, "human", 1).unwrap().id;
            registry.refresh_items();
            World {
                dir,
                repo,
                registry,
                item,
            }
        }

        fn get(&self) -> Item {
            self.registry.backlog.locked().get(self.item).unwrap()
        }

        async fn refine(&self) -> Result<Arc<Session>> {
            let r = &self.registry;
            let reply = r.refine_item(self.item, "claude", None, SIZE, Vec::new(), None);
            let Reply::Session { info } = reply.await? else {
                panic!("no session");
            };
            r.get(info.id)
        }

        /// Its agent's draft, with one proposed piece.
        async fn draft(&self, by: &Arc<Session>) -> SeenPiece {
            as_caller(Some("claude"), Some(by.clone()));
            let r = &self.registry;
            let intent = Box::new(Intent {
                why: "carts get lost".into(),
                ..Default::default()
            });
            let change = ItemChange::Intent {
                intent,
                draft: None,
                pieces: None,
            };
            r.change_item(self.item, change, None).await.unwrap();
            let piece = NewItem {
                title: "Keep a cart".into(),
                parent: Some(self.item),
                cwd: Some(self.repo.clone()),
                ..Default::default()
            };
            let Reply::Item { item, .. } = r.add_item(&piece, None, None).unwrap() else {
                panic!("no item");
            };
            as_caller(None, None);
            SeenPiece::of(&item)
        }

        async fn accept(&self, pieces: Vec<SeenPiece>) -> Result<Reply> {
            let change = ItemChange::AcceptIntent {
                draft: Box::new(self.get().intent_draft.unwrap()),
                pieces: Some(pieces),
            };
            self.registry.change_item(self.item, change, None).await
        }

        /// Discards its draft and the pieces proposed with it.
        async fn discard(&self) -> Result<Reply> {
            let item = self.get();
            let all = self.registry.backlog.locked().load();
            let pieces = item.draft_pieces(&all).into_iter().map(SeenPiece::of);
            let change = ItemChange::DiscardIntent {
                draft: Box::new(item.intent_draft.clone().unwrap()),
                pieces: Some(pieces.collect()),
            };
            self.registry.change_item(self.item, change, None).await
        }

        async fn set(&self, id: u32, status: ItemStatus) {
            let change = ItemChange::Status { status };
            self.registry.change_item(id, change, None).await.unwrap();
        }

        /// Ticks until its refining agent is forgotten.
        async fn forgotten(&self) {
            for _ in 0..100 {
                self.registry.refine_tick().await;
                if self.get().refining.is_none() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("still being refined");
        }

        fn folder(&self) -> PathBuf {
            self.dir.join("shop-refine-1")
        }
    }

    #[tokio::test]
    async fn refining_leaves_the_item_unstarted_and_opens_once() {
        let w = World::new("once");
        let s = w.refine().await.unwrap();
        let item = w.get();
        assert!(item.sessions.is_empty() && item.branch.is_none() && item.checkout.is_none());
        assert_eq!(item.refining.as_ref().unwrap().session, s.id);
        assert_eq!(w.refine().await.unwrap().id, s.id, "the one that's there");
        assert!(w.folder().is_dir());
        assert_eq!(s.info().name, "Refine #1 Saved carts");
        assert!(w.registry.is_refiner(s.id));
        let items = w.registry.items.borrow().clone();
        assert!(
            w.registry.running(&items).is_empty(),
            "takes no one's place"
        );
        s.kill();
        w.forgotten().await;
        assert!(!w.folder().exists(), "nothing was in it");
        assert!(w.get().notes.is_empty());
    }

    #[tokio::test]
    async fn only_the_user_starts_an_item_being_refined() {
        let w = World::new("held");
        let r = &w.registry;
        r.dispatch_tick().await;
        assert_eq!(r.dispatch.locked().pending().len(), 1, "offered before");
        let s = w.refine().await.unwrap();
        r.dispatch_tick().await;
        assert!(r.dispatch.locked().pending().is_empty(), "being refined");
        w.draft(&s).await;
        s.kill();
        w.forgotten().await;
        r.dispatch_tick().await;
        assert!(r.dispatch.locked().pending().is_empty(), "its draft waits");
        let launch = || r.launch_item(w.item, "claude", None, false, SIZE, Vec::new(), None);
        as_caller(Some("claude"), None);
        let err = launch().await.unwrap_err().to_string();
        assert!(err.contains("Draft intent waits"), "{err}");
        as_caller(None, None);
        launch().await.unwrap();
    }

    #[tokio::test]
    async fn an_agent_refines_only_what_it_may_launch_and_accepts_nothing() {
        let w = World::new("agent");
        let r = &w.registry;
        let s = w.refine().await.unwrap();
        let piece = w.draft(&s).await;
        as_caller(Some("claude"), Some(s.clone()));
        let err = w.accept(vec![piece.clone()]).await.unwrap_err().to_string();
        assert!(err.contains("for the user"), "{err}");
        let open = ItemChange::Status {
            status: ItemStatus::Open,
        };
        assert!(r.change_item(piece.id, open, None).await.is_err());
        // Nor is a proposed item refined, whoever asks.
        for agent in [Some("claude"), None] {
            as_caller(agent, None);
            let ask = r.refine_item(piece.id, "claude", None, SIZE, Vec::new(), None);
            let err = ask.await.unwrap_err().to_string();
            assert!(err.contains("accept it first"), "{err}");
        }
        // The user's yes is to the whole of it.
        for status in [ItemStatus::Open, ItemStatus::Dropped] {
            let change = ItemChange::Status { status };
            let err = r.change_item(piece.id, change, None).await.unwrap_err();
            assert!(err.to_string().contains("draft intent"), "{err}");
        }
    }

    #[tokio::test]
    async fn an_item_someone_is_on_isnt_refined_by_an_agent() {
        let w = World::new("on");
        let r = &w.registry;
        r.launch_item(w.item, "claude", None, false, SIZE, Vec::new(), None)
            .await
            .unwrap();
        as_caller(Some("claude"), None);
        let err = w.refine().await.err().unwrap().to_string();
        assert!(err.contains("already being worked on"), "{err}");
        as_caller(None, None);
        w.refine().await.unwrap();
    }

    #[tokio::test]
    async fn a_settled_agent_stays_while_it_may_be_wanted() {
        let w = World::new("stays");
        let s = w.refine().await.unwrap();
        let piece = w.draft(&s).await;
        w.accept(vec![piece.clone()]).await.unwrap();
        let taken = w.registry.backlog.locked().get(piece.id).unwrap();
        assert_eq!(taken.status, ItemStatus::Open);
        assert_eq!(w.get().held(), None, "settled: nothing holds it");
        // Its input box can't be read (`sleep` has none), so nothing says it's empty.
        w.registry.refine_tick().await;
        assert!(!s.exited() && w.get().refining.is_some());
        w.registry.half_written(s.id, "phone".into(), true);
        w.registry.half_written(s.id, "laptop".into(), true);
        w.registry.half_written(s.id, "laptop".into(), false);
        assert!(!w.registry.unused(&s));
        assert_eq!(w.registry.refines.locked().half.len(), 1, "the phone's");
        w.registry.half_written(999, "phone".into(), true);
        assert_eq!(w.registry.refines.locked().half.len(), 1, "no such agent");
        s.kill();
        w.forgotten().await;
        assert!(w.registry.refines.locked().half.is_empty());
    }

    #[tokio::test]
    async fn a_folder_with_work_in_it_stays_and_the_item_says_so() {
        let w = World::new("left");
        let s = w.refine().await.unwrap();
        std::fs::write(w.folder().join("a.txt"), "a").unwrap();
        s.kill();
        w.forgotten().await;
        assert!(w.folder().join("a.txt").exists());
        let notes = w.get().notes;
        assert_eq!(
            notes[0].text,
            "The refining agent left 1 changed file in shop-refine-1, so that folder is still there."
        );
        // Refined again, it reads there and leaves the file alone.
        w.refine().await.unwrap();
        assert!(w.folder().join("a.txt").exists());
    }

    #[test]
    fn commits_on_no_branch_are_work_too() {
        let w = World::new("commits");
        let dir = check_out(&w.repo, 1).unwrap();
        assert_eq!(left_in(&dir).unwrap(), None);
        // What a plugin keeps in every folder isn't: it goes with the folder.
        std::fs::create_dir_all(dir.join(".omc/state")).unwrap();
        std::fs::write(dir.join(".omc/state/hud.json"), "{}").unwrap();
        assert_eq!(left_in(&dir).unwrap(), None);
        assert_eq!(tidy(&w.repo, &dir), None);
        assert!(!dir.exists());
        let dir = check_out(&w.repo, 1).unwrap();
        run_git(&dir, &["commit", "-q", "--allow-empty", "-m", "x"]);
        assert_eq!(left_in(&dir).unwrap().as_deref(), Some("1 commit"));
        assert!(tidy(&w.repo, &dir).unwrap().contains("1 commit"));
        assert!(dir.is_dir());
    }

    /// Item 1 as a feature whose only accepted piece ships while it's refined, with
    /// `draft` and a proposed piece waiting too, or not.
    async fn finished_while_held(tag: &str, draft: bool) -> (World, Arc<Session>, u32) {
        let w = World::new(tag);
        let new = NewItem {
            title: "Built".into(),
            parent: Some(w.item),
            cwd: Some(w.repo.clone()),
            ..Default::default()
        };
        let built = w.registry.backlog.locked().add(&new, "human", 1);
        let built = built.unwrap().id;
        let s = w.refine().await.unwrap();
        if draft {
            w.draft(&s).await;
        }
        w.set(built, ItemStatus::Shipped).await;
        assert_eq!(w.get().status, ItemStatus::Open, "held: it waits");
        (w, s, built)
    }

    #[tokio::test]
    async fn a_feature_finished_while_its_draft_waits_ships_once_thats_discarded() {
        let (w, _s, _) = finished_while_held("due-no", true).await;
        let Reply::Item { item, note } = w.discard().await.unwrap() else {
            panic!("no item");
        };
        assert_eq!(item.status, ItemStatus::Shipped);
        assert!(note.unwrap().starts_with("Shipped: all 2 of its pieces"));
        assert_eq!(w.get().status, ItemStatus::Shipped);
    }

    #[tokio::test]
    async fn a_feature_finished_while_refined_ships_once_the_agent_leaves_no_draft() {
        let (w, s, _) = finished_while_held("due-left", false).await;
        s.kill();
        w.forgotten().await;
        assert_eq!(w.get().status, ItemStatus::Shipped);

        // One that leaves a draft leaves it waiting.
        let (w, s, _) = finished_while_held("due-draft", true).await;
        s.kill();
        w.forgotten().await;
        assert_eq!(w.get().status, ItemStatus::Open);
        w.discard().await.unwrap();
        assert_eq!(w.get().status, ItemStatus::Shipped);
    }

    #[tokio::test]
    async fn a_feature_finished_while_held_stays_open_once_its_intent_is_accepted() {
        // The intent alone, with nothing left open under it.
        let (w, s, _) = finished_while_held("due-yes", false).await;
        as_caller(Some("claude"), Some(s.clone()));
        let intent = Box::new(Intent {
            why: "more to build".into(),
            ..Default::default()
        });
        let change = ItemChange::Intent {
            intent,
            draft: None,
            pieces: None,
        };
        w.registry.change_item(w.item, change, None).await.unwrap();
        as_caller(None, None);
        w.accept(Vec::new()).await.unwrap();
        assert_eq!(w.get().status, ItemStatus::Open);
        // Nor when its agent, done now, is gone.
        s.kill();
        w.forgotten().await;
        assert_eq!(w.get().status, ItemStatus::Open);
    }

    #[tokio::test]
    async fn a_finished_feature_the_user_reopened_stays_open_through_a_discard() {
        let (w, s, _) = finished_while_held("reopened", true).await;
        w.discard().await.unwrap();
        w.set(w.item, ItemStatus::Open).await;
        s.kill();
        w.forgotten().await;
        let s = w.refine().await.unwrap();
        let piece = w.draft(&s).await;
        // Its agent thinks better of the piece, then the user of the rest.
        as_caller(Some("claude"), Some(s.clone()));
        w.set(piece.id, ItemStatus::Dropped).await;
        as_caller(None, None);
        w.discard().await.unwrap();
        assert_eq!(w.get().status, ItemStatus::Open);
        s.kill();
        w.forgotten().await;
        assert_eq!(w.get().status, ItemStatus::Open);
    }

    #[tokio::test]
    async fn deleting_an_item_stops_its_refining_agent() {
        let w = World::new("delete");
        let s = w.refine().await.unwrap();
        w.registry.delete_item(w.item, None).await.unwrap();
        for _ in 0..100 {
            if s.exited() && !w.folder().exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("still there");
    }
}
