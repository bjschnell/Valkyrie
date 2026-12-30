//! Telling an agent what the user said of its mockup (backlog #734). The answer is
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
use std::time::Duration;
use valkyrie_context::mockups;
use valkyrie_proto::{Item, PromptSent};

const EVERY: Duration = Duration::from_secs(if cfg!(test) { 3600 } else { 2 });

/// An answer typed into a session, by the item it's about.
pub(crate) struct Typing {
    /// What was typed: a second answer reads otherwise, and is typed in turn.
    text: String,
    /// `None` once its turn didn't begin: not typed a second time, it's left for
    /// the next prompt.
    typed: Option<Typed>,
}

pub(crate) type Book = Mutex<HashMap<u32, Typing>>;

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
        let agent = |s: &Arc<Session>| !s.exited() && s.agent_behind().is_some() && s.runs_agent();
        let live = self.listed();
        let live = || live.iter().filter(|s| agent(s));
        if conversation.is_some()
            && let Some(s) = live().find(|s| s.conversation() == conversation)
        {
            return Some(s.clone());
        }
        let on = self.item_sessions(item);
        live()
            .filter(|s| on.contains(&s.info().id))
            .max_by_key(|s| s.info().id)
            .cloned()
    }

    /// How the agent will hear the answer just given, for the user.
    pub(crate) fn mockup_note(&self, item: &Item) -> Option<String> {
        mockups::told(item)?;
        let Some(session) = self.mockup_session(item) else {
            return Some("No agent is on it now: the next one starts with your answer.".into());
        };
        let agent = session.agent_behind().unwrap_or_else(|| "The agent".into());
        Some(if session.box_empty() {
            format!("{agent} is being told.")
        } else if session.resting() {
            format!("{agent} hears it with the next message you send it.")
        } else {
            format!("{agent} hears it when it next stops.")
        })
    }

    /// The answers `session`'s agent is told with the prompt it was just sent.
    pub(crate) fn mockup_answers(&self, session: &Session) -> Vec<String> {
        let items: Vec<Item> = {
            let items = self.items.borrow();
            let unheard = items.iter().filter(|i| mockups::told(i).is_some());
            unheard.cloned().collect()
        };
        let mut said = Vec::new();
        for item in items {
            let Some(text) = mockups::told(&item) else {
                continue;
            };
            let to = self.mockup_session(&item).map(|s| s.info().id);
            // One typed in is the prompt itself.
            let typed = {
                let book = self.mockups.locked();
                book.get(&item.id)
                    .is_some_and(|t| t.typed.is_some() && t.text == text)
            };
            if to != Some(session.info().id) || typed {
                continue;
            }
            said.push(text);
            self.mockup_heard(&item);
        }
        said
    }

    /// Notes that an agent has `item`'s answer, a launch's brief included.
    pub(crate) fn mockup_heard(&self, item: &Item) {
        self.mockups.locked().remove(&item.id);
        let Some(step) = step_of(item).filter(|_| mockups::told(item).is_some()) else {
            return;
        };
        let noted = self
            .backlog
            .locked()
            .answer_heard(item.id, step, now_secs());
        match noted {
            Ok(_) => self.refresh_items(),
            Err(e) => tracing::warn!(id = item.id, "couldn't note a mockup's answer: {e:#}"),
        }
    }

    /// Types each answer nobody heard into its agent, where that's safe.
    pub(crate) fn tell_mockups(&self) {
        let items: Vec<Item> = {
            let items = self.items.borrow();
            let unheard = items.iter().filter(|i| mockups::told(i).is_some());
            unheard.cloned().collect()
        };
        for item in items {
            let Some(text) = mockups::told(&item) else {
                continue;
            };
            let Some(session) = self.mockup_session(&item) else {
                continue;
            };
            let mut book = self.mockups.locked();
            if let Some(t) = book.get_mut(&item.id).filter(|t| t.text == text) {
                match t.typed.as_ref().map(|typed| session.went(typed)) {
                    Some(Some(PromptSent::Began)) => {
                        drop(book);
                        self.mockup_heard(&item);
                    }
                    Some(Some(_)) => t.typed = None,
                    Some(None) | None => {}
                }
                continue;
            }
            if let Some(typed) = session.prompt_if_empty(&text) {
                let typed = Some(typed);
                book.insert(item.id, Typing { text, typed });
                tracing::info!(id = item.id, "typed a mockup's answer in");
            }
        }
    }
}

pub(crate) async fn run(registry: Arc<Registry>) {
    let mut interval = tokio::time::interval(EVERY);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        registry.tell_mockups();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::{Path, PathBuf};
    use valkyrie_proto::{NewItem, NewStep, Reply, Size, SpawnSpec, StepKind, StepProof};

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
        assert!(w.1.mockup_answers(&s).is_empty());
        w.1.tell_mockups();
        assert!(!w.unheard(id));
        let before = read(&typed);
        w.1.tell_mockups();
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
            w.1.tell_mockups();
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
        assert!(w.1.mockup_answers(&s).is_empty(), "once");
    }

    #[tokio::test]
    async fn an_answer_with_no_agent_on_it_waits_for_the_next() {
        let (w, id) = World::new("gone");
        let note = w.answer(id, 1, true, "ship it");
        assert!(note.starts_with("No agent is on it"), "{note}");
        w.1.tell_mockups();
        assert!(w.unheard(id));
        let item = w.1.backlog.locked().get(id).unwrap();
        w.1.mockup_heard(&item);
        assert!(!w.unheard(id), "a launch's brief said it");
    }
}
