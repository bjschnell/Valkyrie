//! Mockups between an agent and the user (backlog #734): the row in Needs you, what
//! an answer has to match, what the agent is told of it, and whether an item was seen
//! drawing a new screen or layout, kept in its own folder beside what was asked.

use crate::backlog::Backlog;
use crate::moves::Running;
use crate::ui_rule::Drew;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use valkyrie_proto::mockup::viewable;
use valkyrie_proto::{Door, Item, MockupState, Move, MoveKind, StepKind, WorkStep};

/// The rows for `items`: one an item, whatever it has waiting, and one its agent
/// tracks itself too, since the work is under way.
pub fn waiting(items: &[Item]) -> Vec<Move> {
    let row = |i: &Item| {
        let m = i.mockup_waiting()?;
        Some(Move {
            kind: MoveKind::Approve,
            text: format!("{} for #{}", valkyrie_proto::mockup::ROW, i.number),
            what: i.title.clone(),
            door: Door::Item { id: i.id },
            quiet: false,
            from: Vec::new(),
            sessions: Vec::new(),
            marks: Vec::new(),
            last_ms: m.at * 1000,
            since_ms: None,
            holds: 0,
            ask: None,
        })
    };
    items.iter().filter_map(row).collect()
}

/// Adds them to `moves`. What an item's own session says of its mockup joins the row
/// instead of being another.
pub fn add(moves: &mut Vec<Move>, items: &[Item], running: &[Running]) {
    for mut row in waiting(items) {
        let on = |key: &String| {
            running.iter().any(|r| {
                let item = r.item.as_ref().map(|i| i.id);
                r.key == *key && matches!(row.door, Door::Item { id } if item == Some(id))
            })
        };
        let (its, rest): (Vec<Move>, Vec<Move>) =
            std::mem::take(moves).into_iter().partition(|m| {
                m.text.to_lowercase().contains("mockup")
                    && !m.from.is_empty()
                    && m.from.iter().all(on)
            });
        *moves = rest;
        for m in its {
            row.joined_by(m.since(), m.last_ms);
            row.from.extend(m.from);
        }
        row.from.dedup();
        moves.push(row);
    }
}

/// Refuses an answer to a mockup that isn't the newest, or that says nothing.
pub(crate) fn answerable(
    step: &WorkStep,
    steps: &[WorkStep],
    approved: bool,
    comment: &str,
) -> Result<()> {
    if step.kind != StepKind::Mockup {
        return Ok(());
    }
    let newest = steps.iter().rev().find(|s| viewable(s));
    if newest.is_some_and(|s| s.id > step.id) {
        bail!("there's a newer mockup than the one you answered: look at that one");
    }
    if !approved && comment.is_empty() {
        bail!("say what should change");
    }
    Ok(())
}

/// What the item's agent is told of the user's answer, while nobody told it.
pub fn told(item: &Item) -> Option<String> {
    let m = item.steps.as_ref()?.mockup.as_ref()?;
    if !m.unheard || item.closed() {
        return None;
    }
    let n = item.number;
    let said = match m.comment.is_empty() {
        true => String::new(),
        false => format!(" They said: “{}”", m.comment),
    };
    match m.state {
        MockupState::Approved => Some(format!(
            "Valkyrie: the user approved the mockup for #{n}.{said} Build the screen as it shows, then record how it was and how it is: `valk todo step screenshots --image before=<file> --image after=<file>`."
        )),
        MockupState::Changes => Some(format!(
            "Valkyrie: the user wants changes to the mockup for #{n}.{said} Change it and record it again with `valk todo step mockup`, every picture in the one record, before you build the screen."
        )),
        _ => None,
    }
}

/// What a launch on `item` says of its mockup; empty for one without.
pub(crate) fn brief(item: &Item) -> String {
    let Some(m) = item.steps.as_ref().and_then(|s| s.mockup.as_ref()) else {
        return String::new();
    };
    let says = match m.state {
        MockupState::Waiting => {
            "Its mockup waits on me. Don't build that screen or layout until I've approved it; build what goes under it meanwhile."
        }
        MockupState::Approved => "I approved its mockup, so build the screen as that shows.",
        MockupState::Changes => {
            "I want changes to its mockup: make them and record it again with `valk todo step mockup` before you build the screen."
        }
        MockupState::Unknown => return String::new(),
    };
    let said = match m.comment.is_empty() {
        true => String::new(),
        false => format!(" What I said: “{}”", m.comment),
    };
    format!(
        "\n{says}{said} `valk todo show {}` says where its pictures are.\n",
        item.number
    )
}

/// `ui.json`: what the item's edits drew so far.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Drawn {
    #[serde(default)]
    marks: u32,
    /// When it counted as a new screen or layout, in seconds since the epoch.
    #[serde(default)]
    seen: Option<u64>,
}

/// What an agent about to draw is told, once each on an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tell {
    /// A new screen or layout with no mockup.
    MakeOne,
    /// Its mockup still waits on the user.
    Waits,
}

impl Backlog {
    fn drawn(&self, id: u32) -> Drawn {
        let read = std::fs::read(self.steps_dir(id).join("ui.json"));
        let read = read.ok().and_then(|b| serde_json::from_slice(&b).ok());
        read.unwrap_or_default()
    }

    /// Whether item `id` was seen drawing a new screen or layout.
    pub fn draws_ui(&self, id: u32) -> bool {
        self.drawn(id).seen.is_some()
    }

    /// Counts what an edit on item `id` draws, and says whether that makes, or it was
    /// already, a new screen or layout.
    pub fn draw(&self, id: u32, drew: Drew, now: u64) -> Result<bool> {
        self.get(id)?;
        let mut drawn = self.drawn(id);
        if drawn.seen.is_some() || drew.nothing() {
            return Ok(drawn.seen.is_some());
        }
        drawn.seen = drew.enough(drawn.marks).then_some(now);
        drawn.marks = drawn.marks.saturating_add(drew.marks);
        let dir = self.steps_dir(id);
        valkyrie_proto::ensure_private_dir(&dir)?;
        crate::write_atomic(
            &dir.join("ui.json"),
            &format!("{}\n", serde_json::to_string(&drawn)?),
        )
        .context("keep what it drew")?;
        Ok(drawn.seen.is_some())
    }

    /// What to tell an agent drawing a new screen or layout on item `id`, now counted
    /// as told; `None` when it was, or there's nothing to say: a small fix, or a
    /// mockup the user answered.
    pub fn tell_drawing(&self, id: u32, now: u64) -> Result<Option<Tell>> {
        let recorded = self.steps(id)?;
        let mut mockups = recorded.steps.iter().rev();
        let last = mockups.find(|s| s.kind == StepKind::Mockup);
        let (tell, key) = match last {
            Some(s) if viewable(s) => {
                if recorded.answers.iter().any(|a| a.step == s.id) {
                    return Ok(None);
                }
                (Tell::Waits, "mockup-waits")
            }
            Some(s) if s.outcome != valkyrie_proto::StepOutcome::Done => return Ok(None),
            _ => (Tell::MakeOne, StepKind::Mockup.as_str()),
        };
        Ok((!self.ask_once(id, &[key], now)?.is_empty()).then_some(tell))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use valkyrie_proto::{NewItem, NewStep, StepOutcome, StepProof};

    struct At(std::path::PathBuf, Backlog, u32);

    impl Drop for At {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn at(name: &str) -> At {
        let dir = std::env::temp_dir().join(format!("valk-mockups-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let b = Backlog::new(dir.join("backlog"));
        let new = NewItem {
            title: "Alerts page".into(),
            ..Default::default()
        };
        let id = b.add(&new, "human", 1).unwrap().id;
        At(dir, b, id)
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

    fn small() -> NewStep {
        NewStep {
            kind: StepKind::Mockup,
            outcome: StepOutcome::Skipped,
            note: "small fix: a label".into(),
            ..Default::default()
        }
    }

    const SOME: Drew = Drew {
        file: false,
        marks: 20,
    };

    #[test]
    fn an_answer_is_for_the_newest_mockup_and_a_newer_one_waits_again() {
        let At(_, b, id) = &at("answer");
        let id = *id;
        b.record_step(id, &mockup(), "claude", None, 2).unwrap();
        assert_eq!(waiting(&b.load())[0].text, "approve mockup for #1");
        let empty = NewStep {
            proof: Vec::new(),
            ..mockup()
        };
        assert!(b.record_step(id, &empty, "claude", None, 2).is_err());

        // Replaced while the user looked at the first.
        b.record_step(id, &mockup(), "claude", None, 3).unwrap();
        let why = b.answer_step(id, 1, true, "", 4).unwrap_err().to_string();
        assert!(why.contains("newer mockup"), "{why}");
        assert_eq!(waiting(&b.load()).len(), 1, "one row, still there");
        assert!(b.answer_step(id, 2, false, " ", 4).is_err(), "say what");
        let item = b.answer_step(id, 2, true, "", 4).unwrap();
        assert!(waiting(&[item]).is_empty());

        let item = b.record_step(id, &mockup(), "claude", None, 5).unwrap();
        assert_eq!(waiting(&[item]).len(), 1);
        let kept = b.steps(id).unwrap().answers;
        assert_eq!((kept.len(), kept[0].step, kept[0].approved), (1, 2, true));
    }

    #[test]
    fn an_answer_is_told_until_heard_and_goes_into_the_brief() {
        let At(_, b, id) = &at("told");
        let id = *id;
        let item = b.record_step(id, &mockup(), "claude", None, 2).unwrap();
        assert_eq!(told(&item), None);
        assert!(brief(&item).contains("waits on me"));
        let item = b.answer_step(id, 1, false, "bigger rows", 3).unwrap();
        let text = told(&item).unwrap();
        assert!(text.contains("wants changes") && text.contains("“bigger rows”"));
        assert!(brief(&item).contains("“bigger rows”"));
        let item = b.answer_heard(id, 1, 4).unwrap();
        assert_eq!(told(&item), None);
        assert!(brief(&item).contains("“bigger rows”"), "a brief still says");
        // They changed their mind.
        let item = b.answer_step(id, 1, true, "", 5).unwrap();
        assert!(told(&item).unwrap().contains("approved the mockup"));
        // Nothing of this on an item with no mockup.
        let mut plain = item.clone();
        plain.steps.as_mut().unwrap().mockup = None;
        assert_eq!(brief(&plain), "");
    }

    #[test]
    fn an_agent_drawing_is_told_once_and_a_small_fix_never() {
        let At(_, b, id) = &at("draw");
        let id = *id;
        assert!(!b.draw(id, SOME, 1).unwrap());
        assert!(!b.draws_ui(id));
        assert!(b.draw(id, SOME, 2).unwrap(), "they add up");
        assert!(b.draw(id, Drew::default(), 3).unwrap(), "and stay so");
        assert_eq!(b.tell_drawing(id, 3).unwrap(), Some(Tell::MakeOne));
        assert_eq!(b.tell_drawing(id, 4).unwrap(), None);
        // The stop doesn't ask for it again.
        assert!(b.ask_steps(id, &[StepKind::Mockup], 5).unwrap().is_empty());

        b.record_step(id, &mockup(), "claude", None, 6).unwrap();
        assert_eq!(b.tell_drawing(id, 6).unwrap(), Some(Tell::Waits));
        assert_eq!(b.tell_drawing(id, 7).unwrap(), None);

        let At(_, b, id) = &at("small");
        b.record_step(*id, &small(), "claude", None, 1).unwrap();
        assert_eq!(b.tell_drawing(*id, 2).unwrap(), None);
        let At(_, b, id) = &at("approved");
        b.record_step(*id, &mockup(), "claude", None, 1).unwrap();
        b.answer_step(*id, 1, true, "", 2).unwrap();
        assert_eq!(b.tell_drawing(*id, 3).unwrap(), None);
    }

    #[test]
    fn what_its_session_says_of_the_mockup_is_the_same_row() {
        let At(_, b, id) = &at("row");
        let item = b.record_step(*id, &mockup(), "claude", None, 2).unwrap();
        let on = Running {
            id: 7,
            key: "7-1".into(),
            busy: true,
            item: Some(item.clone()),
            ..Default::default()
        };
        let says = |text: &str, from: &str| Move {
            since_ms: None,
            holds: 0,
            ask: None,
            kind: MoveKind::Other,
            text: text.into(),
            what: String::new(),
            door: Door::Session { id: 7 },
            quiet: false,
            from: vec![from.into()],
            sessions: Vec::new(),
            marks: Vec::new(),
            last_ms: 9000,
        };
        let mut moves = vec![
            says("approve the mockup", "7-1"),
            says("approve the mockup", "8-1"),
            says("merge PR #12", "7-1"),
        ];
        add(&mut moves, &[item], &[on]);
        assert_eq!(moves.len(), 3);
        let row = moves.last().unwrap();
        assert_eq!(row.text, "approve mockup for #1");
        assert!(row.is_mockup() && !moves[0].is_mockup());
        assert_eq!(
            (&row.from[..], row.last_ms),
            (&["7-1".to_owned()][..], 9000)
        );
    }
}
