//! What an agent is asked for as it stops, when its backlog item's steps are missing
//! some (backlog #735): one text, each step once, joined to whatever else keeps the
//! stop. What counts as missing is `valkyrie_proto::bug_steps::missing`'s to say.

use serde_json::Value;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use valkyrie_context::backlog::Backlog;
use valkyrie_context::lifecycle::{self, Turn};
use valkyrie_proto::bug_steps::{Missing, missing};
use valkyrie_proto::{Item, ItemKind, StepKind};

/// On a main-thread `Stop` of a turn that did work and didn't end on a question,
/// `block` with what `item` is missing added, or that alone. Never on the stop right
/// after a block, so an agent asked once goes through.
pub fn join(
    payload: &mut Value,
    block: Option<String>,
    turn: Option<Turn>,
    item: impl FnOnce() -> Option<Item>,
    backlog: &Backlog,
) -> Option<String> {
    let active = payload["stop_hook_active"] == true;
    // The wrap-up nudge's own rule, whether or not this turn wrapped up.
    let due = turn.is_some_and(|t| {
        let turn = Turn {
            wrapped: false,
            ..t
        };
        lifecycle::nudge(turn, active, payload["last_assistant_message"].as_str())
    });
    if payload["hook_event_name"] != "Stop" || !payload["agent_id"].is_null() || !due {
        return block;
    }
    let Some(item) = item() else { return block };
    let cwd = payload["cwd"].as_str().map(std::path::PathBuf::from);
    let Some(asks) = due_for(&item, cwd.as_deref(), backlog) else {
        return block;
    };
    let text = text(&item, &asks);
    match block {
        Some(first) => Some(format!("{first}\n\n{text}")),
        None => {
            let kinds: Vec<&str> = asks.iter().map(|m| m.kind().as_str()).collect();
            payload["valk_continued"] =
                serde_json::json!({"template": "steps", "item": item.id, "missing": kinds});
            Some(text)
        }
    }
}

/// What `item` is missing and nobody was asked for, now counted as asked.
fn due_for(item: &Item, cwd: Option<&Path>, backlog: &Backlog) -> Option<Vec<Missing>> {
    // Read from disk, where the hook's asks are kept too. A daemon that keeps its
    // backlog elsewhere has another item by this number, or none.
    let kept = backlog.get(item.id).ok()?;
    if kept.created != item.created || kept.closed() {
        return None;
    }
    let recorded = backlog.steps(item.id).ok()?;
    let missing = |ui| missing(kept.kind, &recorded.steps, &recorded.answers, ui);
    // The branch is read only where that would add something to ask.
    let ui = missing(true) != missing(false)
        && cwd.is_some_and(|c| crate::ui_work::drew_since(&kept, c, backlog));
    let mut asks = missing(ui);
    let kinds: Vec<StepKind> = asks.iter().map(Missing::kind).collect();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let new = backlog.ask_steps(item.id, &kinds, now).ok()?;
    asks.retain(|m| new.contains(&m.kind()));
    (!asks.is_empty()).then_some(asks)
}

fn text(item: &Item, asks: &[Missing]) -> String {
    let mut out = format!(
        "Valkyrie: #{} {}, and this isn't on record for it yet. Record each, or say why not:",
        item.number,
        match item.kind {
            ItemKind::Bug => "is a bug",
            _ => "changes a screen or layout",
        }
    );
    for ask in asks {
        out += "\n- ";
        out += &match ask {
            Missing::Reproduce => "How you reproduced it: `valk todo step reproduce --text \"<what you did and what you saw>\"`. A failing test valk ran covers this too. If you couldn't, `valk todo step reproduce --couldnt \"<what you tried>\"` ends it there and takes it back to the user.".to_owned(),
            Missing::FailingTest => "The test that fails without the fix: `valk todo step failing-test -- <the command for that one test>`, then the same command once it passes: `valk todo step tests -- <command>`. If a test can't cover it, or the fix is in and can't easily be taken out for one run, say so in a line: `valk todo step failing-test --skip \"<why>\"`.".to_owned(),
            Missing::Tests { again: Some(command) } => format!(
                "The test that failed, passing now. Run the same command, or it isn't matched to the failure: `valk todo step tests -- {command}`. If it can't pass yet, `valk todo step tests --skip \"<why>\"`."
            ),
            Missing::Mockup => format!("What the new screen or layout looks like, for the user to approve: {}", crate::ui_work::MAKE_ONE),
            Missing::Screenshots { before, .. } => format!(
                "{} once it's built: `valk todo step screenshots --image before=<file> --image after=<file>`. A new screen has no before: give the after and say so with `--note`. If there's nothing to show, `valk todo step screenshots --skip \"<why>\"`.",
                if *before { "The screen as it is now" } else { "The screen before and after," }
            ),
            Missing::Tests { again: None } => "Its tests passing: `valk todo step tests -- <command>`.".to_owned(),
        };
    }
    out += "\nYou're asked for each of these once. If the work isn't finished, just stop again.";
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use valkyrie_proto::{NewItem, NewStep, StepOutcome, StepProof};

    const WORKED: Option<Turn> = Some(Turn {
        wrapped: true,
        worked: true,
        asking: false,
    });

    struct At(std::path::PathBuf, Backlog, Item);

    impl Drop for At {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl At {
        fn new(name: &str, kind: ItemKind) -> At {
            let dir = std::env::temp_dir().join(format!("valk-ask-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let b = Backlog::new(dir.join("backlog"));
            let new = NewItem {
                title: "t".into(),
                kind,
                ..Default::default()
            };
            let item = b.add(&new, "human", 1).unwrap();
            At(dir, b, item)
        }

        fn stop(
            &self,
            turn: Option<Turn>,
            block: Option<&str>,
            more: Value,
        ) -> (Option<String>, Value) {
            let mut p = json!({"hook_event_name": "Stop", "last_assistant_message": "Done."});
            for (k, v) in more.as_object().unwrap() {
                p[k] = v.clone();
            }
            let item = || Some(self.2.clone());
            let out = join(&mut p, block.map(str::to_owned), turn, item, &self.1);
            (out, p)
        }

        fn ran(&self, kind: StepKind, command: &str, exit: i32) {
            let step = NewStep {
                kind,
                proof: vec![StepProof::Run {
                    command: command.into(),
                    exit: Some(exit),
                    output: String::new(),
                    ms: 1,
                }],
                ..Default::default()
            };
            let id = self.2.id;
            self.1.record_step(id, &step, "claude", None, 2).unwrap();
        }
    }

    #[test]
    fn a_bug_with_nothing_on_record_is_asked_for_once() {
        let at = At::new("once", ItemKind::Bug);
        let (text, p) = at.stop(WORKED, None, json!({}));
        let text = text.unwrap();
        for said in [
            "step reproduce",
            "--couldnt",
            "step failing-test --",
            "--skip",
        ] {
            assert!(text.contains(said), "{said}: {text}");
        }
        assert_eq!(
            p["valk_continued"],
            json!({"template": "steps", "item": at.2.id,
                "missing": ["reproduce", "failing-test"]})
        );
        let (again, p) = at.stop(WORKED, None, json!({}));
        assert_eq!(again, None);
        assert!(p["valk_continued"].is_null());

        // The failure it then records still gets its own ask, by its command.
        at.ran(StepKind::FailingTest, "cargo test tabs", 101);
        let (text, _) = at.stop(WORKED, None, json!({}));
        assert!(text.unwrap().contains("step tests -- cargo test tabs`"));
        assert_eq!(at.stop(WORKED, None, json!({})).0, None);
    }

    #[test]
    fn a_new_screen_without_its_mockup_or_screenshots_is_asked_for_once() {
        use valkyrie_context::ui_rule::Drew;
        let screen = Drew {
            file: true,
            marks: 1,
        };
        let at = At::new("screen", ItemKind::Feature);
        let id = at.2.id;
        let here = json!({"cwd": at.0});
        assert_eq!(at.stop(WORKED, None, here.clone()).0, None, "no UI");
        at.1.draw(id, screen, 2).unwrap();
        let (text, p) = at.stop(WORKED, None, here.clone());
        let text = text.unwrap();
        for said in ["changes a screen", "step mockup --image", "--image before="] {
            assert!(text.contains(said), "{said}: {text}");
        }
        assert_eq!(
            p["valk_continued"]["missing"],
            json!(["mockup", "screenshots"])
        );
        assert_eq!(at.stop(WORKED, None, here.clone()).0, None);

        // Told as it started, then said to be small: nothing at the stop.
        let at = At::new("small", ItemKind::Feature);
        at.1.draw(id, screen, 2).unwrap();
        assert!(at.1.tell_drawing(id, 2).unwrap().is_some());
        let small = NewStep {
            kind: StepKind::Mockup,
            outcome: StepOutcome::Skipped,
            note: "small fix".into(),
            ..Default::default()
        };
        at.1.record_step(id, &small, "claude", None, 3).unwrap();
        assert_eq!(at.stop(WORKED, None, here).0, None);
    }

    #[test]
    fn a_failure_not_seen_passing_is_asked_for_by_its_command() {
        let at = At::new("again", ItemKind::Bug);
        at.ran(StepKind::FailingTest, "cargo test 'a b'", 101);
        at.ran(StepKind::Tests, "cargo test", 0);
        let (text, _) = at.stop(WORKED, None, json!({}));
        let text = text.unwrap();
        assert!(
            text.contains("`valk todo step tests -- cargo test 'a b'`"),
            "{text}"
        );
        assert!(!text.contains("step reproduce"), "{text}");
        assert_eq!(at.stop(WORKED, None, json!({})).0, None);
    }

    #[test]
    fn a_policys_block_and_the_ask_are_one_text() {
        let at = At::new("joined", ItemKind::Bug);
        let (text, p) = at.stop(WORKED, Some("Push it."), json!({}));
        assert!(
            text.unwrap()
                .starts_with("Push it.\n\nValkyrie: #1 is a bug")
        );
        assert!(p["valk_continued"].is_null(), "still the policy's stop");
        assert_eq!(
            at.stop(WORKED, Some("Push it."), json!({})).0.unwrap(),
            "Push it."
        );
    }

    #[test]
    fn some_stops_are_never_asked_and_dont_use_the_ask_up() {
        let at = At::new("never", ItemKind::Bug);
        let turn = |worked, asking| {
            Some(Turn {
                wrapped: false,
                worked,
                asking,
            })
        };
        for (turn, more) in [
            (None, json!({})),
            (turn(false, false), json!({})),
            (turn(true, true), json!({})),
            (WORKED, json!({"stop_hook_active": true})),
            (
                WORKED,
                json!({"last_assistant_message": "Which one do you want?"}),
            ),
            (WORKED, json!({"agent_id": "sub"})),
            (WORKED, json!({"hook_event_name": "PreToolUse"})),
        ] {
            assert_eq!(at.stop(turn, None, more.clone()).0, None, "{turn:?} {more}");
        }
        assert!(at.stop(WORKED, None, json!({})).0.is_some());

        let chore = At::new("chore", ItemKind::Chore);
        assert_eq!(chore.stop(WORKED, None, json!({})).0, None);
        let ended = At::new("ended", ItemKind::Bug);
        let couldnt = NewStep {
            kind: StepKind::Reproduce,
            outcome: StepOutcome::Couldnt,
            note: "tried".into(),
            ..Default::default()
        };
        ended.1.record_step(1, &couldnt, "claude", None, 2).unwrap();
        assert_eq!(ended.stop(WORKED, None, json!({})).0, None);
        // Another daemon's item by the same number.
        let mut other = At::new("other", ItemKind::Bug);
        other.2.created = 99;
        assert_eq!(other.stop(WORKED, None, json!({})).0, None);
    }
}
