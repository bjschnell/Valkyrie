//! An agent asking the user to accept an item, a draft intent or a plan (backlog
//! #745). The ask is a move in Needs you that names its session, so it's shown in
//! both and ends in both. Reading and answering one are the user's (ADR-0007), and an
//! answer counts only for the text that was on screen.

use crate::Registry;
use crate::context::{Peer, now_secs};
use crate::lock::Locked;
use crate::mockups::About;
use crate::session::Session;
use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use valkyrie_context::asks::{self, Around, Asker, Asks, Kept, Outcome, PlanSeen};
use valkyrie_context::lifecycle::approves;
use valkyrie_context::moves::Running;
use valkyrie_proto::{Ask, AskOf, AskShown, DocKind, Item, ItemChange, Move, Reply, SeenPiece};

/// The comment an accepted plan gets: one `approves` reads as a yes.
const ACCEPTED: &str = "lgtm";

pub(crate) fn load(path: PathBuf) -> Asks {
    let shown = path.display().to_string();
    let (asks, why) = Asks::load(path);
    if let Some(e) = why {
        tracing::warn!(path = shown, "couldn't read the asks: {e:#}");
    }
    asks
}

/// Ends the hold `Asks::begin` put on an ask, however its answer went.
struct Answering<'a>(&'a Registry, AskOf);

impl Drop for Answering<'_> {
    fn drop(&mut self) {
        self.0.asks.locked().end(self.1);
    }
}

fn asker(session: &Session, by: String, boot: u64) -> Asker {
    Asker {
        by,
        boot,
        session: session.info().id,
        conversation: session.conversation(),
    }
}

impl Registry {
    fn plan_seen(&self, id: u32) -> Option<PlanSeen> {
        let doc = self.docs.locked().open(&id.to_string()).ok()?;
        Some(PlanSeen {
            title: doc.title,
            mark: doc.hash?,
        })
    }

    fn ask_mark(&self, of: AskOf, items: &[Item]) -> Option<String> {
        match of {
            AskOf::Plan { id } => self.plan_seen(id).map(|p| p.mark),
            _ => asks::waiting_mark(of, items),
        }
    }

    /// The live session that asked: by its number, or by its agent's conversation
    /// where that was resumed in another.
    pub(crate) fn asking_session(&self, kept: &Kept) -> Option<Arc<Session>> {
        let a = &kept.asker;
        let live = || self.listed().into_iter().filter(|s| !s.exited());
        let own = |s: &Arc<Session>| a.boot == self.boot && s.info().id == a.session;
        live().find(own).or_else(|| {
            let conversation = a.conversation.as_ref()?;
            live().find(|s| s.conversation().as_ref() == Some(conversation))
        })
    }

    /// `ClientMsg::AskUser`: only from an agent, in a session.
    pub(crate) fn ask_user(&self, of: AskOf, peer: Option<Peer>) -> Result<Reply> {
        let caller = self.caller(peer);
        let (Some(by), Some(session)) = (caller.agent, caller.session) else {
            bail!("asking is for an agent in a valk session: you can accept it yourself");
        };
        let items = self.backlog.locked().load();
        let of = match of {
            AskOf::Item { id } | AskOf::Intent { id } => asks::on_item(id, &items)?,
            AskOf::Plan { id } => {
                let doc = self.docs.locked().open(&id.to_string())?;
                if doc.kind != DocKind::Plan {
                    bail!(
                        "doc {id} is a {}: only a plan is accepted",
                        doc.kind.as_str()
                    );
                }
                of
            }
        };
        let mark = self
            .ask_mark(of, &items)
            .context("it doesn't wait to be accepted")?;
        let asker = asker(&session, by, self.boot);
        (self.asks.locked()).ask(of, asker, &mark, true, now_secs())?;
        tracing::info!(?of, session = session.id, "asked the user to accept");
        self.host.changed.notify_one();
        Ok(Reply::Text {
            text: "The user sees it in this session and in Needs you. You'll be told their answer: don't start on it before that, and don't ask them in chat as well.".into(),
        })
    }

    /// Why `item`, still proposed, can't be taken or started by the caller. An agent's
    /// try is the ask: the user sees the item in its session (ADR-0015's way).
    pub(crate) fn ask_instead(&self, item: &Item, peer: Option<Peer>) -> String {
        let n = item.number;
        let plain = format!("#{n} is proposed; accept it first");
        let caller = self.caller(peer);
        let (Some(by), Some(session)) = (caller.agent, caller.session) else {
            return plain;
        };
        let items = self.backlog.locked().load();
        let Ok(of) = asks::on_item(item.id, &items) else {
            return plain;
        };
        let Some(mark) = self.ask_mark(of, &items) else {
            return plain;
        };
        let asker = asker(&session, by, self.boot);
        let asked = (self.asks.locked()).ask(of, asker, &mark, false, now_secs());
        match asked {
            Ok(true) => {
                tracing::info!(?of, session = session.id, "a refusal became an ask");
                self.host.changed.notify_one();
                format!(
                    "#{n} isn't accepted yet, so the user is being asked to, in this session and in Needs you. You'll be told their answer: try again then, not before"
                )
            }
            Ok(false) => format!(
                "#{n} isn't accepted: the user said not yet. Leave it until they bring it up, or ask again with `valk todo ask {n}` once something about it changed"
            ),
            Err(e) => format!("{plain} ({e:#})"),
        }
    }

    /// Whether the session that filed `item` is told of its accept as the answer to
    /// its ask, and so not as its filer too.
    pub(crate) fn filer_asked(&self, item: &Item) -> bool {
        let asks = self.asks.locked();
        let kept = asks.get(AskOf::Item { id: item.id });
        kept.is_some_and(|k| {
            k.answer.as_ref().is_none_or(|a| !a.heard)
                && item.filed_by == Some((k.asker.boot, k.asker.session))
        })
    }

    /// Puts the asks on the rows of Needs you.
    pub(crate) fn add_asks(&self, moves: &mut Vec<Move>, items: &[Item], running: &[Running]) {
        let kept = self.asks.locked().all().to_vec();
        let around = Around {
            items,
            running,
            boot: self.boot,
            kept: &kept,
            session: &|k| self.asking_session(k).map(|s| s.info().id),
            plan: &|id| self.plan_seen(id),
        };
        asks::add(moves, &around);
    }

    /// Ends the asks about what no longer waits, by whatever way it was settled.
    pub(crate) fn settle_asks(&self, items: &[Item]) {
        let kept = self.asks.locked().all().to_vec();
        if kept.is_empty() {
            return;
        }
        let ended: HashMap<AskOf, Outcome> = kept
            .iter()
            .filter_map(|k| Some((k.of, self.ask_ended(k, items)?)))
            .collect();
        let settled = (self.asks.locked()).settle(now_secs(), |k| ended.get(&k.of).copied());
        match settled {
            Ok(true) => self.host.changed.notify_one(),
            Ok(false) => {}
            Err(e) => tracing::warn!("couldn't save the asks: {e:#}"),
        }
    }

    fn ask_ended(&self, kept: &Kept, items: &[Item]) -> Option<Outcome> {
        let AskOf::Plan { id } = kept.of else {
            return asks::ended(kept.of, items);
        };
        let mut docs = self.docs.locked();
        // Only gone when it's known to be: a folder that can't be read now may be back.
        if docs.open(&id.to_string()).is_err() {
            return docs.list().is_ok().then_some(Outcome::Gone);
        }
        let comments = docs.comments().list(id);
        let yes = |c: &valkyrie_proto::DocComment| c.at >= kept.at && approves(&c.text);
        comments.iter().any(yes).then_some(Outcome::Accepted)
    }

    fn shown(&self, of: AskOf) -> Result<AskShown> {
        let settled = "it doesn't wait to be accepted any more";
        // As its row has it: who asks, and where.
        let moves = self.compute_moves();
        let row = moves.into_iter().filter_map(|m| m.ask);
        let mut ask = row.into_iter().find(|a| a.of == of).map(|a| *a);
        let items = self.backlog.locked().load();
        let mut shown = AskShown {
            ask: Ask {
                of,
                session: None,
                by: String::new(),
                at: now_secs(),
                mark: String::new(),
            },
            item: None,
            pieces: Vec::new(),
            doc: None,
        };
        // The mark is of the very text that goes with it.
        let mark = match of {
            AskOf::Plan { id } => {
                // A plan always can be read; it waits only while something asks.
                if ask.is_none() {
                    bail!(settled);
                }
                let doc = self.docs.locked().open(&id.to_string())?;
                let mark = doc.hash.clone();
                shown.doc = Some(Box::new(doc));
                mark
            }
            AskOf::Item { id } | AskOf::Intent { id } => {
                let mark = asks::waiting_mark(of, &items);
                let item = items.iter().find(|i| i.id == id).context(settled)?;
                if matches!(of, AskOf::Intent { .. }) {
                    shown.pieces = item.draft_pieces(&items).into_iter().cloned().collect();
                }
                shown.item = Some(Box::new(item.clone()));
                mark
            }
        };
        if let Some(ask) = ask.take() {
            shown.ask = ask;
        }
        shown.ask.mark = mark.context(settled)?;
        Ok(shown)
    }

    /// `ClientMsg::ReadAsk`.
    pub(crate) fn read_ask(&self, of: AskOf, peer: Option<Peer>) -> Result<Reply> {
        self.vouch(peer, "reading what waits to be accepted")?;
        Ok(Reply::Ask {
            shown: Box::new(self.shown(of)?),
        })
    }

    /// `ClientMsg::AnswerAsk`.
    pub(crate) async fn answer_ask(
        self: &Arc<Self>,
        of: AskOf,
        mark: &str,
        accept: bool,
        comment: &str,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        self.vouch(peer, "accepting what an agent asks for")?;
        let shown = self.shown(of)?;
        let changed = |shown: AskShown| Reply::AskAnswered {
            note: None,
            changed: Some(Box::new(shown)),
        };
        if shown.ask.mark != mark {
            return Ok(changed(shown));
        }
        let to = shown.ask.session.and_then(|id| self.get(id).ok());
        let asker = to.as_ref().map(|s| {
            let by = s.agent_behind().unwrap_or_else(|| shown.ask.by.clone());
            asker(s, by, self.boot)
        });
        // An answer to a change of what's agreed is told as #746 tells it.
        let change = matches!(of, AskOf::Intent { .. })
            && (shown.item.as_ref()).is_some_and(|i| i.intent_change().is_some());
        self.asks.locked().begin(of);
        let answering = Answering(self, of);
        if accept && let Err(e) = self.accept(&shown, peer).await {
            drop(answering);
            // It changed between the look above and the accept: show that.
            return match self.shown(of) {
                Ok(now) if now.ask.mark != mark => Ok(changed(now)),
                _ => Err(e),
            };
        }
        let outcome = match accept {
            true => Outcome::Accepted,
            false => Outcome::NotYet,
        };
        let tell = !(accept && change);
        (self.asks.locked()).answer(of, asker, outcome, mark, comment, tell, now_secs())?;
        drop(answering);
        tracing::info!(?of, accept, "an ask was answered");
        self.host.changed.notify_one();
        let note = self.ask_note(of);
        self.tell_answers();
        Ok(Reply::AskAnswered {
            note,
            changed: None,
        })
    }

    /// Accepts just what `shown` holds: each way checks that again as it writes.
    async fn accept(self: &Arc<Self>, shown: &AskShown, peer: Option<Peer>) -> Result<()> {
        let (id, change) = match shown.ask.of {
            AskOf::Plan { id } => {
                let seen = Some(shown.ask.mark.as_str());
                self.add_comment(&id.to_string(), None, ACCEPTED, seen)?;
                self.reclassify_all();
                return Ok(());
            }
            AskOf::Item { id } => {
                let mark = shown.ask.mark.clone();
                (id, ItemChange::Accept { mark })
            }
            AskOf::Intent { id } => {
                let item = shown.item.as_ref().context("no item")?;
                let draft = item.intent_draft.clone().context("no draft intent")?;
                let pieces = shown.pieces.iter().map(SeenPiece::of).collect();
                let change = ItemChange::AcceptIntent {
                    draft: Box::new(draft),
                    pieces: Some(pieces),
                };
                (id, change)
            }
        };
        self.change_item(id, change, peer).await.map(|_| ())
    }

    /// The answers to asks nobody heard yet, each with who to tell and what.
    pub(crate) fn asks_unheard(&self) -> Vec<(AskOf, Option<Arc<Session>>, String)> {
        let kept: Vec<Kept> = (self.asks.locked().all().iter())
            .filter(|k| k.unheard().is_some())
            .cloned()
            .collect();
        if kept.is_empty() {
            return Vec::new();
        }
        let items = Arc::clone(&self.items.borrow());
        kept.iter()
            .filter_map(|k| {
                let plan = match k.of {
                    AskOf::Plan { id } => self.plan_seen(id),
                    _ => None,
                };
                let text = asks::told(k, &items, plan.as_ref())?;
                Some((k.of, self.asking_session(k), text))
            })
            .collect()
    }

    fn ask_note(&self, of: AskOf) -> Option<String> {
        let due = self.asks_unheard().into_iter().find(|d| d.0 == of)?;
        Some(self.told_when(due.1.as_deref()))
    }

    pub(crate) fn ask_heard(&self, of: AskOf) {
        self.mockups.locked().remove(&(About::Ask(of), 0));
        if let Err(e) = self.asks.locked().heard(of) {
            tracing::warn!(?of, "couldn't note an answer: {e:#}");
        }
    }

    #[cfg(all(test, unix))]
    pub(crate) fn asks_on(&self, session: valkyrie_proto::SessionId) -> Vec<Ask> {
        let asks = self.compute_moves().into_iter().filter_map(|m| m.ask);
        asks.map(|a| *a)
            .filter(|a| a.session == Some(session))
            .collect()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::context::{AS_CALLER, Caller};
    use std::path::{Path, PathBuf};
    use valkyrie_proto::{Intent, ItemStatus, NewDoc, NewItem, Size, SpawnSpec};

    struct World(PathBuf, Arc<Registry>);

    impl Drop for World {
        fn drop(&mut self) {
            AS_CALLER.with(|c| *c.borrow_mut() = None);
            for s in self.1.all() {
                s.kill();
            }
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn as_caller(agent: Option<&str>, session: Option<&Arc<Session>>) {
        let (agent, session) = (agent.map(str::to_owned), session.cloned());
        AS_CALLER.with(|c| {
            *c.borrow_mut() = Some(Box::new(move || Caller {
                agent: agent.clone(),
                session: session.clone(),
                bridge: false,
                desktop: false,
            }))
        });
    }

    impl World {
        fn new(tag: &str) -> World {
            let dir = std::env::temp_dir().join(format!("valk-ask-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let registry = Self::open(&dir);
            World(dir, registry)
        }

        fn open(dir: &Path) -> Arc<Registry> {
            let exe = Path::new("/bin/true");
            let (state, sock) = (dir.join("state"), dir.join("v.sock"));
            crate::new_registry(sock, &state, exe, 1, 0, 7, false)
                .unwrap()
                .0
        }

        fn session(&self, conversation: &str) -> Arc<Session> {
            let spec = SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                cwd: Some(self.0.clone()),
                size: Size { cols: 40, rows: 10 },
                ..Default::default()
            };
            let Reply::Session { info } = crate::spawn(&self.1, spec).unwrap() else {
                panic!("no session");
            };
            let s = self.1.get(info.id).unwrap();
            s.driven_by("claude");
            s.set_conversation(Some(conversation.into()));
            s
        }

        fn item(&self, title: &str) -> Item {
            let new = NewItem {
                title: title.into(),
                cwd: Some(self.0.clone()),
                ..Default::default()
            };
            match self.1.add_item(&new, None, None).unwrap() {
                Reply::Item { item, .. } => *item,
                other => panic!("{other:?}"),
            }
        }

        fn get(&self, id: u32) -> Item {
            self.1.backlog.locked().get(id).unwrap()
        }

        /// The one ask shown in `s`, as the user reads it.
        fn read(&self, s: &Arc<Session>) -> AskShown {
            let asks = self.1.asks_on(s.info().id);
            assert_eq!(asks.len(), 1, "{asks:?}");
            as_caller(None, None);
            match self.1.read_ask(asks[0].of, None).unwrap() {
                Reply::Ask { shown } => *shown,
                other => panic!("{other:?}"),
            }
        }

        async fn answer(
            &self,
            ask: &Ask,
            accept: bool,
            comment: &str,
        ) -> Result<Option<Box<AskShown>>> {
            let r = self.1.answer_ask(ask.of, &ask.mark, accept, comment, None);
            match r.await? {
                Reply::AskAnswered { changed, .. } => Ok(changed),
                other => panic!("{other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn a_refused_take_or_launch_shows_the_item_and_the_users_yes_lets_it_through() {
        let w = World::new("take");
        let (s, other) = (w.session("a"), w.session("b"));
        as_caller(Some("claude"), Some(&other));
        let id = w.item("sort orders").id;
        // One only filed is no ask.
        assert!(w.1.asks_on(other.info().id).is_empty());
        as_caller(Some("claude"), Some(&s));
        let take = || w.1.take_item(id, None, None, None, false, None);
        let why = take().await.unwrap_err().to_string();
        assert!(why.contains("the user is being asked"), "{why}");
        let shown = w.read(&s);
        assert_eq!(shown.item.as_ref().unwrap().title, "sort orders");

        // It survives a restart of the daemon.
        let again = World::open(&w.0);
        assert_eq!(again.compute_moves().len(), 1);

        // No agent answers it, the one that filed it and one with no session included.
        for who in [Some(&s), Some(&other), None] {
            as_caller(Some("claude"), who);
            for accept in [true, false] {
                let no = w.answer(&shown.ask, accept, "").await.unwrap_err();
                assert!(no.to_string().contains("is for the user"), "{no}");
            }
            assert!(w.1.read_ask(shown.ask.of, None).is_err());
        }
        assert_eq!(w.get(id).status, ItemStatus::Proposed);

        as_caller(None, None);
        assert!(w.answer(&shown.ask, true, "").await.unwrap().is_none());
        assert_eq!(w.get(id).status, ItemStatus::Open);
        assert!(w.1.compute_moves().iter().all(|m| m.ask.is_none()));
        let told = w.1.answers_for(&s);
        assert!(
            told.len() == 1 && told[0].contains("accepted #1"),
            "{told:?}"
        );
        assert!(w.1.answers_for(&s).is_empty(), "once");
        as_caller(Some("claude"), Some(&s));
        take().await.unwrap();
    }

    /// Backlog #789: a wrap-up's row opens the item it names, in the session's own
    /// repository, and the session's item only when it names none.
    #[tokio::test]
    async fn a_wrap_ups_accept_opens_the_item_it_names() {
        let w = World::new("named");
        as_caller(None, None);
        // The same number in another repository, filed first.
        let far = w.0.join("far");
        for repo in [&w.0, &far] {
            std::fs::create_dir_all(repo.join(".git")).unwrap();
            std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        }
        let elsewhere = NewItem {
            title: "elsewhere".into(),
            cwd: Some(far),
            ..Default::default()
        };
        for _ in 0..2 {
            w.1.add_item(&elsewhere, None, None).unwrap();
        }
        let s = w.session("a");
        as_caller(Some("claude"), Some(&s));
        let (own, named) = (w.item("its own"), w.item("the named one"));
        assert_eq!((own.number, named.number), (1, 2));
        as_caller(None, None);
        let accept = ItemChange::Status {
            status: ItemStatus::Open,
        };
        w.1.change_item(own.id, accept.clone(), None).await.unwrap();
        as_caller(Some("claude"), Some(&s));
        w.1.take_item(own.id, None, None, None, false, None)
            .await
            .unwrap();
        let rows = |you: &str| {
            s.set_wrap(Some(valkyrie_proto::Wrap {
                done: "x".into(),
                you: vec![you.into()],
                ..Default::default()
            }));
            w.1.reclassify(&s);
            w.1.compute_moves()
        };
        let row = |you: &str| {
            let moves = rows(you);
            assert_eq!(moves.len(), 1, "{moves:?}");
            (moves[0].door.clone(), moves[0].what.clone())
        };
        let opens = |i: &Item| (valkyrie_proto::Door::Item { id: i.id }, i.title.clone());
        assert_eq!(row("accept #2"), opens(&named));
        assert_eq!(row("ship #2"), opens(&named));
        assert_eq!(row("accept the mockup"), opens(&own));
        assert_eq!(row("ship it"), opens(&own));
        // Backlog #798: accepted already, or since the wrap-up.
        assert_eq!(rows("accept it"), []);
        assert_eq!(row("accept #2"), opens(&named));
        as_caller(None, None);
        w.1.change_item(named.id, accept, None).await.unwrap();
        assert_eq!(w.1.compute_moves(), []);
    }

    #[tokio::test]
    async fn what_changed_since_it_was_read_is_shown_again_and_not_accepted() {
        let w = World::new("changed");
        let s = w.session("a");
        as_caller(Some("claude"), Some(&s));
        let id = w.item("small").id;
        w.1.ask_user(AskOf::Item { id }, None).unwrap();
        let read = w.read(&s);
        as_caller(Some("claude"), Some(&s));
        let edit = ItemChange::Edit {
            title: Some("huge".into()),
            body: None,
            kind: None,
            cwd: None,
            priority: None,
            blocked_by: None,
            parent: None,
        };
        w.1.change_item(id, edit, None).await.unwrap();
        as_caller(None, None);
        let now = w.answer(&read.ask, true, "").await.unwrap().unwrap();
        assert_eq!(now.item.as_ref().unwrap().title, "huge");
        assert_eq!(w.get(id).status, ItemStatus::Proposed);
        // The write itself checks too, for a change between the look and the accept.
        let stale = ItemChange::Accept {
            mark: read.ask.mark.clone(),
        };
        assert!(w.1.change_item(id, stale, None).await.is_err());
        assert!(w.answer(&now.ask, true, "").await.unwrap().is_none());
        assert_eq!(w.get(id).status, ItemStatus::Open);
    }

    #[tokio::test]
    async fn not_yet_clears_the_ask_tells_the_agent_and_changes_nothing() {
        let w = World::new("notyet");
        let s = w.session("a");
        as_caller(None, None);
        let id = w.item("alerts").id;
        as_caller(Some("claude"), Some(&s));
        let draft = |why: &str| ItemChange::Intent {
            intent: Box::new(Intent {
                why: why.into(),
                ..Default::default()
            }),
            draft: None,
            pieces: None,
        };
        w.1.change_item(id, draft("one"), None).await.unwrap();
        // A draft waits in its session without being asked about.
        let read = w.read(&s);
        assert_eq!(read.ask.of, AskOf::Intent { id });
        w.answer(&read.ask, false, "smaller").await.unwrap();
        assert!(w.1.compute_moves().is_empty());
        assert!(w.get(id).intent_draft.is_some(), "nothing is discarded");
        let told = w.1.answers_for(&s);
        assert!(told[0].contains("not yet") && told[0].contains("“smaller”"));

        // Drafted again, it's back; accepted on its card, it's gone here too.
        as_caller(Some("claude"), Some(&s));
        w.1.change_item(id, draft("two"), None).await.unwrap();
        w.1.ask_user(AskOf::Item { id }, None).unwrap();
        let read = w.read(&s);
        let on_card = ItemChange::AcceptIntent {
            draft: Box::new(read.item.unwrap().intent_draft.unwrap()),
            pieces: None,
        };
        w.1.change_item(id, on_card, None).await.unwrap();
        assert!(w.1.compute_moves().is_empty());
        assert!(w.answer(&read.ask, true, "").await.is_err(), "settled");
    }

    #[tokio::test]
    async fn an_answer_is_typed_to_the_agent_that_waits_for_it() {
        use std::os::unix::fs::PermissionsExt;
        let w = World::new("typed");
        let (program, typed) = (w.0.join("claude"), w.0.join("typed"));
        let line = "────────";
        let script = format!(
            "#!/bin/sh\nstty raw -echo\nprintf '\\033[?2004h{line}\\r\\n❯ \\r\\n{line}\\r\\n'\nexec cat > '{}'\n",
            typed.display()
        );
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let spec = SpawnSpec {
            command: vec![program.display().to_string()],
            cwd: Some(w.0.clone()),
            size: Size { cols: 60, rows: 10 },
            ..Default::default()
        };
        let Reply::Session { info } = crate::spawn(&w.1, spec).unwrap() else {
            panic!("no session");
        };
        let s = w.1.get(info.id).unwrap();
        let until = |done: &dyn Fn() -> bool| {
            for _ in 0..500 {
                if done() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("never came");
        };
        until(&|| s.text().matches(line).count() == 2);
        let start = serde_json::json!({"hook_event_name": "SessionStart"});
        s.hook("claude", 1, start);
        as_caller(Some("claude"), Some(&s));
        let id = w.item("sort orders").id;
        w.1.ask_user(AskOf::Item { id }, None).unwrap();
        let read = w.read(&s);
        w.answer(&read.ask, false, "after lunch").await.unwrap();
        let read = || std::fs::read_to_string(&typed).unwrap_or_default();
        until(&|| read().ends_with('\r'));
        assert!(read().contains("said not yet to #1") && read().contains("“after lunch”"));
    }

    #[tokio::test]
    async fn a_plan_is_accepted_only_as_it_was_read() {
        let w = World::new("plan");
        let s = w.session("a");
        as_caller(Some("claude"), Some(&s));
        let new = |kind| NewDoc {
            cwd: w.0.clone(),
            title: "The plan".into(),
            kind,
            global: true,
            body: "# Plan\n\nOne step.\n".into(),
        };
        let write = |kind| match w.1.write_doc(new(kind), None).unwrap() {
            Reply::Doc { doc } | Reply::DocSaved { doc, .. } => doc.id,
            other => panic!("{other:?}"),
        };
        let note = write(DocKind::Note);
        assert!(w.1.ask_user(AskOf::Plan { id: note }, None).is_err());
        let id = write(DocKind::Plan);
        w.1.ask_user(AskOf::Plan { id }, None).unwrap();
        let read = w.read(&s);
        let doc = read.doc.unwrap();
        assert!(doc.text.unwrap().contains("One step."));
        as_caller(Some("claude"), Some(&s));
        let base = doc.hash.unwrap();
        w.1.edit_doc(id, &base, "# Plan\n\nTen steps.\n", None)
            .unwrap();
        as_caller(None, None);
        let now = w.answer(&read.ask, true, "").await.unwrap().unwrap();
        assert!(now.doc.unwrap().text.unwrap().contains("Ten steps."));
        assert!(w.1.plans_of(&s).iter().all(|p| !p.approved));
        assert!(w.answer(&now.ask, true, "").await.unwrap().is_none());
        assert!(w.1.plans_of(&s).iter().all(|p| p.approved));
        assert!(w.1.asks_on(s.info().id).is_empty());
        assert!(w.1.answers_for(&s)[0].contains("accepted the plan “The plan”"));
        assert!(w.1.comments_for(&s).is_empty(), "not told twice");
    }
}
