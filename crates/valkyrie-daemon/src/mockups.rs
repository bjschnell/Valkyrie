//! Telling an agent what the user said of its mockup (backlog #734), or of a change it
//! proposed to its item's intent (#746). The answer is
//! kept on the item until an agent has heard it, so it outlives a restart and a
//! session that's gone. It's typed in only while the agent rests at an input box
//! that's seen to be empty: a message half written there would be sent with it.
//! Otherwise it waits for the agent's next prompt, or the item's next launch.

use crate::Registry;
use crate::context::now_secs;
use crate::lock::Locked;
use crate::session::{Session, Typed};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use valkyrie_context::{intent, mockups};
use valkyrie_proto::{AnswerOf, AskOf, Item, PromptSent, Reply};

const EVERY: Duration = Duration::from_secs(if cfg!(test) { 3600 } else { 2 });

/// How often `answer_told` looks.
const LOOK: Duration = Duration::from_millis(100);
/// How long an answer may wait to be typed: longer than an echo takes to show.
const TYPES: Duration = Duration::from_millis(if cfg!(test) { 600 } else { 2500 });
/// How long its turn may take to begin, every Enter pressed again included.
const TAKES_UP: Duration = Duration::from_secs(if cfg!(test) { 5 } else { 16 });

const NOBODY: &str = "No agent is on it now: the next one starts with your answer.";

/// What an answer is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum About {
    Mockup,
    Intent,
    /// What it asked the user to accept (#745); its `u32` is an id of that kind.
    Ask(AskOf),
}

impl About {
    /// What the agent is told of the user's answer on `item`, while nobody told it.
    fn told(self, item: &Item) -> Option<String> {
        match self {
            Self::Mockup => mockups::told(item),
            Self::Intent => intent::told(item),
            Self::Ask(_) => None,
        }
    }
}

/// An answer typed into a session, by the item it's about.
pub(crate) struct Typing {
    /// What was typed: a second answer reads otherwise, and is typed in turn.
    text: String,
    /// `None` once its turn didn't begin: not typed a second time, it's left for
    /// the next prompt.
    typed: Option<Typed>,
}

pub(crate) type Book = Mutex<HashMap<(About, u32), Typing>>;

/// An answer nobody heard yet: what it's about, who to tell, and what.
struct Due {
    about: About,
    /// The item it's on; `None` for an ask, which `About` names.
    item: Option<Item>,
    to: Option<Arc<Session>>,
    text: String,
}

impl Due {
    fn key(&self) -> (About, u32) {
        (self.about, self.item.as_ref().map_or(0, |i| i.id))
    }

    /// Whether it's the answer `of` names. A change to an intent is asked about as an
    /// ask, and told as `About::Intent`.
    fn answers(&self, of: AnswerOf) -> bool {
        let on = |id: u32| self.item.as_ref().is_some_and(|i| i.id == id);
        match (of, self.about) {
            (AnswerOf::Mockup { id }, About::Mockup) => on(id),
            (AnswerOf::Ask { of }, About::Ask(ask)) => ask == of,
            (
                AnswerOf::Ask {
                    of: AskOf::Intent { id },
                },
                About::Intent,
            ) => on(id),
            _ => false,
        }
    }
}

fn step_of(item: &Item) -> Option<u32> {
    Some(item.steps.as_ref()?.mockup.as_ref()?.step)
}

impl Registry {
    /// The live agent to tell of `item`'s mockup: the one that recorded it, wherever
    /// it is now, else the last to join the item.
    fn mockup_session(&self, item: &Item) -> Option<Arc<Session>> {
        let step = step_of(item)?;
        let steps = self.backlog.locked().steps(item.id).ok()?.steps;
        let by = steps.into_iter().find(|s| s.id == step)?.session;
        let conversation = by.and_then(|s| s.conversation);
        let live = self.live_agents();
        if conversation.is_some()
            && let Some(s) = live.iter().find(|s| s.conversation() == conversation)
        {
            return Some(s.clone());
        }
        self.on_item(item, live)
    }

    fn live_agents(&self) -> Vec<Arc<Session>> {
        let agent = |s: &Arc<Session>| !s.exited() && s.agent_behind().is_some() && s.runs_agent();
        self.listed().into_iter().filter(agent).collect()
    }

    /// The last of `live` to join `item`.
    fn on_item(&self, item: &Item, live: Vec<Arc<Session>>) -> Option<Arc<Session>> {
        let on = self.item_sessions(item);
        live.into_iter()
            .filter(|s| on.contains(&s.info().id))
            .max_by_key(|s| s.info().id)
    }

    /// The live agent to tell `about` on `item`. A change to its intent is answered to
    /// the one that proposed it, else the last to join the item.
    fn answer_session(&self, about: About, item: &Item) -> Option<Arc<Session>> {
        if about == About::Mockup {
            return self.mockup_session(item);
        }
        let by = item.intent_answer.as_ref()?;
        let live = self.live_agents();
        let own = |s: &&Arc<Session>| by.boot == self.boot && s.info().id == by.session;
        match live.iter().find(own) {
            Some(s) => Some(s.clone()),
            None => self.on_item(item, live),
        }
    }

    /// The answers nobody heard yet.
    fn unheard(&self) -> Vec<Due> {
        let items = Arc::clone(&self.items.borrow());
        let of = |i: &Item| {
            let said = |about: About| {
                Some(Due {
                    text: about.told(i)?,
                    to: self.answer_session(about, i),
                    item: Some(i.clone()),
                    about,
                })
            };
            [About::Mockup, About::Intent]
                .into_iter()
                .filter_map(said)
                .collect::<Vec<_>>()
        };
        let mut due: Vec<Due> = items.iter().flat_map(of).collect();
        let asks = self.asks_unheard().into_iter();
        due.extend(asks.map(|(of, to, text)| Due {
            about: About::Ask(of),
            item: None,
            to,
            text,
        }));
        due
    }

    fn heard(&self, due: &Due) {
        match (due.about, &due.item) {
            (About::Ask(of), _) => self.ask_heard(of),
            (about, Some(item)) => self.answer_heard(about, item),
            (_, None) => {}
        }
    }

    /// How the agent will hear the answer just given, for the user.
    pub(crate) fn answer_note(&self, about: About, item: &Item) -> Option<String> {
        about.told(item)?;
        Some(match self.answer_session(about, item) {
            Some(session) => self.told_when(Some(&session)),
            None => NOBODY.into(),
        })
    }

    /// When `session`'s agent hears an answer.
    pub(crate) fn told_when(&self, session: Option<&Session>) -> String {
        let Some(session) = session else {
            return "Its session has ended: it hears if it's resumed.".into();
        };
        let agent = session.agent_behind().unwrap_or_else(|| "The agent".into());
        if session.box_empty() {
            format!("{agent} is being told.")
        } else if session.resting() {
            format!("{agent} hears it with the next message you send it.")
        } else {
            format!("{agent} hears it when it next stops.")
        }
    }

    /// `ClientMsg::AnswerTold`: waits until the agent took the answer up, or it's plain
    /// that it won't by itself. What's typed may never arrive, so only a turn that
    /// began on it counts.
    pub(crate) async fn answer_told(&self, of: AnswerOf) -> Reply {
        let from = Instant::now();
        loop {
            self.tell_answers();
            let due = self.unheard().into_iter().find(|d| d.answers(of));
            let Some(due) = due else {
                return Reply::Told {
                    heard: true,
                    note: None,
                };
            };
            if let Some(why) = self.not_told(&due, from.elapsed()) {
                return Reply::Told {
                    heard: false,
                    note: Some(why),
                };
            }
            tokio::time::sleep(LOOK).await;
        }
    }

    /// Why `due`'s agent won't hear it now; `None` while it still may.
    fn not_told(&self, due: &Due, waited: Duration) -> Option<String> {
        let Some(session) = due.to.as_deref() else {
            return Some(match due.item {
                Some(_) => NOBODY.into(),
                None => self.told_when(None),
            });
        };
        let typed = {
            let book = self.mockups.locked();
            let typing = book.get(&due.key()).filter(|t| t.text == due.text);
            typing.map(|t| t.typed.is_some())
        };
        let agent = session.agent_behind().unwrap_or_else(|| "The agent".into());
        match typed {
            Some(true) if waited < TAKES_UP => None,
            Some(_) => Some(format!(
                "{agent} didn't take it up: look in its message box."
            )),
            None if waited < TYPES => None,
            None if session.box_written() => Some(format!(
                "Something is written in {agent}'s message box: it hears this with the next message you send it."
            )),
            None if session.box_empty() => Some(format!("{agent} wasn't told yet.")),
            None => Some(self.told_when(Some(session))),
        }
    }

    /// The answers `session`'s agent is told with the prompt it was just sent.
    pub(crate) fn answers_for(&self, session: &Session) -> Vec<String> {
        let mut said = Vec::new();
        for due in self.unheard() {
            let to = due.to.as_ref().map(|s| s.info().id);
            // One typed in is the prompt itself.
            let typed = {
                let book = self.mockups.locked();
                book.get(&due.key())
                    .is_some_and(|t| t.typed.is_some() && t.text == due.text)
            };
            if to != Some(session.info().id) || typed {
                continue;
            }
            self.heard(&due);
            said.push(due.text);
        }
        said
    }

    /// Notes that an agent has `item`'s answer, a launch's brief included.
    pub(crate) fn answer_heard(&self, about: About, item: &Item) {
        self.mockups.locked().remove(&(about, item.id));
        if about.told(item).is_none() {
            return;
        }
        let backlog = self.backlog.locked();
        let noted = match (about, step_of(item)) {
            (About::Intent, _) => backlog.change_heard(item.id),
            (About::Mockup, Some(step)) => backlog.answer_heard(item.id, step, now_secs()),
            (About::Mockup, None) | (About::Ask(_), _) => return,
        };
        drop(backlog);
        match noted {
            Ok(_) => self.refresh_items(),
            Err(e) => tracing::warn!(id = item.id, "couldn't note an answer: {e:#}"),
        }
    }

    /// Types each answer nobody heard into its agent, where that's safe.
    pub(crate) fn tell_answers(&self) {
        for due in self.unheard() {
            // An ask's session may be one its agent left for a shell.
            let agent = |s: &&Arc<Session>| s.agent_behind().is_some() && s.runs_agent();
            let Some(session) = due.to.as_ref().filter(agent) else {
                continue;
            };
            let (key, text) = (due.key(), due.text.clone());
            let mut book = self.mockups.locked();
            if let Some(t) = book.get_mut(&key).filter(|t| t.text == text) {
                match t.typed.as_ref().map(|typed| session.went(typed)) {
                    Some(Some(PromptSent::Began)) => {
                        drop(book);
                        self.heard(&due);
                    }
                    Some(Some(_)) => t.typed = None,
                    Some(None) | None => {}
                }
                continue;
            }
            if let Some(typed) = session.prompt_if_empty(&text) {
                let typed = Some(typed);
                book.insert(key, Typing { text, typed });
                tracing::info!(id = key.1, about = ?key.0, "typed an answer in");
            }
        }
    }
}

pub(crate) async fn run(registry: Arc<Registry>) {
    let mut interval = tokio::time::interval(EVERY);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        registry.tell_answers();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::{Path, PathBuf};
    use valkyrie_proto::{NewItem, NewStep, Size, SpawnSpec, StepKind, StepProof};

    struct World(PathBuf, Arc<Registry>);

    impl Drop for World {
        fn drop(&mut self) {
            for s in self.1.all() {
                s.kill();
            }
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl World {
        /// A daemon with an item whose mockup waits.
        fn new(tag: &str) -> (World, u32) {
            let dir = std::env::temp_dir().join(format!("valk-mock-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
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
            let new = NewItem {
                title: "Alerts page".into(),
                ..Default::default()
            };
            let id = {
                let b = registry.backlog.locked();
                let id = b.add(&new, "human", 1).unwrap().id;
                b.record_step(id, &mockup(), "claude", None, 2).unwrap();
                id
            };
            registry.refresh_items();
            (World(dir, registry), id)
        }

        /// A stand-in Claude at rest on item `id`, `written` in its input box; and the
        /// file it keeps what's typed into it in.
        fn claude(&self, id: u32, written: &str) -> (Arc<Session>, PathBuf) {
            use std::os::unix::fs::PermissionsExt;
            let (program, typed) = (self.0.join("claude"), self.0.join("typed"));
            let line = "────────";
            let script = format!(
                "#!/bin/sh\nstty raw -echo\nprintf '\\033[?2004h{line}\\r\\n❯ {written}\\r\\n{line}\\r\\n'\nexec cat > '{}'\n",
                typed.display()
            );
            std::fs::write(&program, script).unwrap();
            let runs = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(&program, runs).unwrap();
            let spec = SpawnSpec {
                command: vec![program.display().to_string()],
                cwd: Some(self.0.clone()),
                size: Size { cols: 60, rows: 10 },
                ..Default::default()
            };
            let Reply::Session { info } = crate::spawn(&self.1, spec).unwrap() else {
                panic!("no session");
            };
            let b = self.1.backlog.locked();
            b.launched(id, info.id, self.1.boot, &[], None, 1).unwrap();
            drop(b);
            self.1.refresh_items();
            let s = self.1.get(info.id).unwrap();
            until(|| s.text().matches(line).count() == 2);
            s.hook("claude", 1, json!({"hook_event_name": "SessionStart"}));
            (s, typed)
        }

        fn answer(&self, id: u32, step: u32, approved: bool, comment: &str) -> String {
            let reply = self.1.answered(id, step, approved, comment);
            let Reply::Item { note, .. } = reply.unwrap() else {
                panic!("no item");
            };
            note.unwrap_or_default()
        }

        fn unheard(&self, id: u32) -> bool {
            let item = self.1.backlog.locked().get(id).unwrap();
            item.steps.unwrap().mockup.unwrap().unheard
        }
    }

    fn mockup() -> NewStep {
        NewStep {
            kind: StepKind::Mockup,
            proof: vec![StepProof::Link {
                url: "https://example.com/m".into(),
            }],
            ..Default::default()
        }
    }

    fn until(done: impl Fn() -> bool) {
        let from = std::time::Instant::now();
        while !done() {
            assert!(from.elapsed().as_secs() < 10, "never happened");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn read(typed: &Path) -> String {
        String::from_utf8_lossy(&std::fs::read(typed).unwrap_or_default()).into_owned()
    }

    fn submits(s: &Arc<Session>, prompt: &str) {
        let at = crate::session::now_ms() * 1000;
        let v = json!({"hook_event_name": "UserPromptSubmit", "prompt": prompt});
        s.hook("claude", at, v);
    }

    /// What the user is told of whether the answer to `id`'s mockup arrived.
    async fn told(w: &World, id: u32) -> (bool, String) {
        match w.1.answer_told(AnswerOf::Mockup { id }).await {
            Reply::Told { heard, note } => (heard, note.unwrap_or_default()),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn an_answer_counts_as_heard_once_its_turn_begins() {
        let (w, id) = World::new("heard");
        let (s, typed) = w.claude(id, "");
        std::thread::sleep(Duration::from_millis(300));
        w.answer(id, 1, true, "");
        let begin = async {
            let from = Instant::now();
            while !read(&typed).ends_with('\r') {
                assert!(from.elapsed().as_secs() < 10, "never typed");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert!(w.unheard(id), "typed is not heard");
            submits(&s, "Valkyrie: the user approved the mockup");
        };
        let (got, ()) = tokio::join!(told(&w, id), begin);
        assert_eq!(got, (true, String::new()));
        assert!(!w.unheard(id));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_answer_that_never_arrives_says_so() {
        // Typed, and no turn begins on it (gotcha #137).
        let (w, id) = World::new("heard-lost");
        let (_s, _) = w.claude(id, "");
        std::thread::sleep(Duration::from_millis(300));
        w.answer(id, 1, true, "");
        let (heard, why) = told(&w, id).await;
        assert!(!heard && why.contains("didn't take it up"), "{why}");
        // Never typed: a message is half written there.
        let (w, id) = World::new("heard-half");
        let (_s, typed) = w.claude(id, "half a mess");
        w.answer(id, 1, true, "");
        let (heard, why) = told(&w, id).await;
        assert!(!heard && why.contains("Something is written"), "{why}");
        assert_eq!(read(&typed), "");
        // Nobody to tell.
        let (w, id) = World::new("heard-gone");
        w.answer(id, 1, true, "");
        assert_eq!(told(&w, id).await, (false, NOBODY.into()));
    }

    #[tokio::test]
    async fn a_session_says_when_its_prompt_is_a_merge_confirm() {
        let (w, id) = World::new("confirm");
        let (s, _) = w.claude(id, "");
        let at = crate::session::now_ms() * 1000;
        let ask = |event: &str, guard: serde_json::Value| {
            json!({"hook_event_name": event, "tool_name": "Bash", "tool_use_id": "a",
                "tool_input": {"command": "gh pr merge 18"}, "valk_merge_guard": guard})
        };
        assert_eq!(s.info().merge_confirm, Some(false));
        let guard = json!({"kind": "merge", "decision": "ask"});
        s.hook("claude", at, ask("PreToolUse", guard));
        s.hook("claude", at + 1, ask("PermissionRequest", json!(null)));
        assert_eq!(s.info().merge_confirm, Some(true));
    }

    #[tokio::test]
    async fn a_resting_agent_with_an_empty_box_is_told_and_only_once() {
        let (w, id) = World::new("told");
        let (s, typed) = w.claude(id, "");
        let note = w.answer(id, 1, false, "bigger rows");
        assert_eq!(note, "claude is being told.");
        until(|| read(&typed).ends_with('\r'));
        assert!(read(&typed).contains("“bigger rows”"));
        assert!(w.unheard(id), "not before its turn begins");
        // The prompt it was typed as doesn't say it a second time.
        submits(&s, "Valkyrie: the user wants changes");
        assert!(w.1.answers_for(&s).is_empty());
        w.1.tell_answers();
        assert!(!w.unheard(id));
        let before = read(&typed);
        w.1.tell_answers();
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(read(&typed), before);
    }

    #[tokio::test]
    async fn an_answer_waits_for_the_next_prompt_behind_a_half_written_message() {
        let (w, id) = World::new("half");
        let (s, typed) = w.claude(id, "half a mess");
        let note = w.answer(id, 1, true, "");
        assert!(note.contains("next message you send it"), "{note}");
        for _ in 0..3 {
            w.1.tell_answers();
        }
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(read(&typed), "", "nothing was typed over it");
        assert!(w.unheard(id));
        submits(&s, "half a message, whole");
        let Reply::Text { text } = w.1.siblings(s.info().id).unwrap() else {
            panic!("no text");
        };
        assert!(text.contains("approved the mockup for #1"), "{text}");
        assert!(!w.unheard(id));
        assert!(w.1.answers_for(&s).is_empty(), "once");
    }

    #[tokio::test]
    async fn an_answer_with_no_agent_on_it_waits_for_the_next() {
        let (w, id) = World::new("gone");
        let note = w.answer(id, 1, true, "ship it");
        assert!(note.starts_with("No agent is on it"), "{note}");
        w.1.tell_answers();
        assert!(w.unheard(id));
        let item = w.1.backlog.locked().get(id).unwrap();
        w.1.answer_heard(About::Mockup, &item);
        assert!(!w.unheard(id), "a launch's brief said it");
    }

    /// A change to the intent of item `id`, proposed by the agent in `s` and answered.
    fn change(w: &World, id: u32, s: &Session, accept: bool) {
        use valkyrie_proto::{Intent, IntentEdit, ItemChange};
        let b = w.1.backlog.locked();
        let agreed = ItemChange::Intent {
            intent: Box::new(Intent {
                done_when: vec!["it saves".into()],
                ..Default::default()
            }),
            draft: None,
            pieces: None,
        };
        b.change(id, &agreed, 3).unwrap();
        let edits = [IntentEdit::add("it exports")];
        let by = Some(s.info().id);
        let item = b
            .draft_change(id, &edits, "claude", by, w.1.boot, 4)
            .unwrap();
        let draft = Box::new(item.intent_draft.unwrap());
        let pieces = None;
        let answer = match accept {
            true => ItemChange::AcceptIntent { draft, pieces },
            false => ItemChange::DiscardIntent { draft, pieces },
        };
        b.change(id, &answer, 5).unwrap();
        drop(b);
        w.1.refresh_items();
    }

    /// Backlog #746: the agent builds to what's agreed now, and isn't told twice.
    #[tokio::test]
    async fn the_agent_that_proposed_a_change_hears_your_answer_once() {
        for (accept, says) in [(true, "- it exports"), (false, "turned down")] {
            let (w, id) = World::new(if accept { "yes" } else { "no" });
            let (s, typed) = w.claude(id, "");
            change(&w, id, &s, accept);
            w.1.tell_answers();
            until(|| read(&typed).ends_with('\r'));
            assert!(read(&typed).contains(says), "{}", read(&typed));
            submits(&s, "Valkyrie: the user");
            assert!(w.1.answers_for(&s).is_empty(), "it was the prompt itself");
            w.1.tell_answers();
            let item = w.1.backlog.locked().get(id).unwrap();
            assert_eq!(item.intent_answer, None);
        }
    }

    #[tokio::test]
    async fn an_answer_to_a_change_never_types_over_a_half_written_message() {
        let (w, id) = World::new("chalf");
        let (s, typed) = w.claude(id, "half a mess");
        change(&w, id, &s, true);
        w.1.tell_answers();
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(read(&typed), "");
        submits(&s, "half a message, whole");
        let said = w.1.answers_for(&s);
        assert!(
            said.len() == 1 && said[0].contains("- it exports"),
            "{said:?}"
        );
        assert!(w.1.answers_for(&s).is_empty(), "once");
    }
}
