//! An item's mockup (backlog #734): where the newest one stands with the user, and
//! what UI work is still missing when its agent stops. The web app reads the waiting
//! ones the same way (web/src/lib/mockup.ts).

use crate::backlog::Item;
use crate::bug_steps::Missing;
use crate::work_step::{StepApproval, StepKind, StepOutcome, StepProof, StepState, WorkStep};
use serde::{Deserialize, Serialize};

/// Whether the user answered a mockup, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum MockupState {
    Waiting,
    Approved,
    Changes,
    /// From a newer build: nothing to ask of anyone.
    #[default]
    #[serde(other)]
    Unknown,
}

/// The newest mockup on an item, as the item carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Mockup {
    /// The `WorkStep.id` an answer names: refused once there's a newer one.
    pub step: u32,
    /// Seconds since the epoch.
    #[serde(default)]
    pub at: u64,
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub state: MockupState,
    /// What the user said with their answer.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comment: String,
    /// They answered, and no agent was told yet.
    #[serde(default, skip_serializing_if = "crate::backlog::is_false")]
    pub unheard: bool,
}

/// Whether `step` is a mockup with something to look at.
pub fn viewable(step: &WorkStep) -> bool {
    let shows = |p: &StepProof| {
        matches!(
            p,
            StepProof::Image { .. } | StepProof::Link { .. } | StepProof::Text { .. }
        )
    };
    step.kind == StepKind::Mockup
        && step.outcome == StepOutcome::Done
        && step.proof.iter().any(shows)
}

/// The mockup that stands on an item: its newest, unless it was left out since.
/// `heard`: the steps whose answer an agent was told.
pub fn standing(steps: &[WorkStep], answers: &[StepApproval], heard: &[u32]) -> Option<Mockup> {
    let mut mockups = steps.iter().rev().filter(|s| s.kind == StepKind::Mockup);
    let step = mockups.find(|s| viewable(s) || s.outcome != StepOutcome::Done)?;
    if !viewable(step) {
        return None;
    }
    let answer = answers.iter().rev().find(|a| a.step == step.id);
    Some(Mockup {
        step: step.id,
        at: step.at,
        by: step.by.clone(),
        state: match answer {
            None => MockupState::Waiting,
            Some(a) if a.approved => MockupState::Approved,
            Some(_) => MockupState::Changes,
        },
        comment: answer.map(|a| a.comment.clone()).unwrap_or_default(),
        unheard: answer.is_some() && !heard.contains(&step.id),
    })
}

/// What one answer covers, the newest first: every mockup since the last answer, so
/// one an agent recorded in several goes isn't approved unseen.
pub fn waiting<'a>(steps: &'a [WorkStep], answers: &[StepApproval]) -> Vec<&'a WorkStep> {
    let mut new = steps.iter().rev().filter(|s| viewable(s)).peekable();
    let answered = |s: &WorkStep| answers.iter().any(|a| a.step == s.id);
    if new.peek().is_none_or(|s| answered(s)) {
        return Vec::new();
    }
    new.take_while(|s| !answered(s)).collect()
}

/// What UI work is missing as its agent stops. `ui`: the item's edits were seen to
/// draw a new screen or layout, which no kind of item says by itself.
pub(crate) fn missing(steps: &[WorkStep], answers: &[StepApproval], ui: bool) -> Vec<Missing> {
    let last = steps.iter().rev().find(|s| s.kind == StepKind::Mockup);
    // A small fix, said in a line: nothing more is asked of it.
    if last.is_some_and(|s| s.outcome != StepOutcome::Done) {
        return Vec::new();
    }
    let state = standing(steps, answers, &[]).map(|m| m.state);
    let mut out = Vec::new();
    match state {
        None if !ui => return out,
        None => out.push(Missing::Mockup),
        Some(MockupState::Approved) => {}
        // The screens wait on the user, so there's nothing to show yet.
        Some(_) => return out,
    }
    let shots = || steps.iter().filter(|s| s.kind == StepKind::Screenshots);
    if shots().any(|s| matches!(s.state(), StepState::Skipped | StepState::Couldnt)) {
        return out;
    }
    let labelled = |s: &WorkStep, word: &str| {
        s.proof.iter().any(
            |p| matches!(p, StepProof::Image { label, .. } if label.to_lowercase().starts_with(word)),
        )
    };
    let before = shots().any(|s| labelled(s, "before"));
    let after = shots().any(|s| labelled(s, "after"));
    // A new screen has no before: its note says so.
    let new = shots().any(|s| labelled(s, "after") && !s.note.is_empty());
    if !after || !(before || new) {
        out.push(Missing::Screenshots { before, after });
    }
    out
}

/// How a mockup's row in Needs you begins. A draft intent's (#731) is an approval on
/// an item too, and a client tells the two apart by it.
pub const ROW: &str = "approve mockup";

impl crate::Move {
    /// Whether it asks for a mockup to be looked at.
    pub fn is_mockup(&self) -> bool {
        self.kind == crate::MoveKind::Approve && self.text.starts_with(ROW)
    }
}

impl Item {
    /// Its mockup while the user is who it waits on.
    pub fn mockup_waiting(&self) -> Option<&Mockup> {
        let m = self.steps.as_ref()?.mockup.as_ref()?;
        (!self.closed() && m.state == MockupState::Waiting).then_some(m)
    }

    /// Where its mockup stands, in words; `None` where `step` isn't it.
    pub fn mockup_says(&self, step: u32) -> Option<(&'static str, StepState)> {
        let m = self.steps.as_ref()?.mockup.as_ref()?;
        (m.step == step).then_some(match m.state {
            MockupState::Waiting if self.closed() => ("not answered", StepState::Reported),
            MockupState::Waiting => ("waiting on you", StepState::Reported),
            MockupState::Approved => ("approved by you", StepState::Passed),
            MockupState::Changes => ("changes wanted", StepState::Reported),
            MockupState::Unknown => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ItemKind;

    fn step(id: u32, kind: StepKind, labels: &[&str]) -> WorkStep {
        let image = |l: &&str| StepProof::Image {
            name: format!("{id}.png"),
            label: (*l).into(),
        };
        WorkStep {
            id,
            kind,
            proof: labels.iter().map(image).collect(),
            ..Default::default()
        }
    }

    fn mock(id: u32) -> WorkStep {
        step(id, StepKind::Mockup, &["desktop"])
    }

    fn skip(id: u32, kind: StepKind) -> WorkStep {
        WorkStep {
            outcome: StepOutcome::Skipped,
            note: "small fix: a label".into(),
            ..step(id, kind, &[])
        }
    }

    fn answer(step: u32, approved: bool) -> StepApproval {
        StepApproval {
            step,
            approved,
            ..Default::default()
        }
    }

    /// The same cases as web/src/lib/mockup.test.ts.
    #[test]
    fn one_answer_covers_every_mockup_since_the_last() {
        let ids = |steps: &[WorkStep], answers: &[StepApproval]| -> Vec<u32> {
            waiting(steps, answers).iter().map(|s| s.id).collect()
        };
        let all = [mock(1), step(2, StepKind::Tests, &[]), mock(3)];
        assert_eq!(ids(&all, &[]), [3, 1]);
        assert_eq!(ids(&all, &[answer(1, false)]), [3]);
        assert!(ids(&all, &[answer(3, true)]).is_empty());
        assert!(ids(&[step(1, StepKind::Mockup, &[])], &[]).is_empty());
        let mut link = step(4, StepKind::Mockup, &[]);
        link.proof.push(StepProof::Link {
            url: "https://e.com".into(),
        });
        assert_eq!(ids(&[link], &[]), [4], "a link alone is enough");
    }

    #[test]
    fn a_newer_mockup_waits_whatever_was_said_of_the_last() {
        let state = |s: &[WorkStep], a: &[StepApproval]| standing(s, a, &[]).map(|m| m.state);
        assert_eq!(state(&[mock(1)], &[]), Some(MockupState::Waiting));
        let yes = [answer(1, true)];
        assert_eq!(state(&[mock(1)], &yes), Some(MockupState::Approved));
        assert_eq!(state(&[mock(1), mock(3)], &yes), Some(MockupState::Waiting));
        assert_eq!(state(&[mock(1), skip(2, StepKind::Mockup)], &[]), None);
        let changed_mind = [answer(1, false), answer(1, true)];
        assert_eq!(
            state(&[mock(1)], &changed_mind),
            Some(MockupState::Approved)
        );
        assert!(standing(&[mock(1)], &yes, &[]).unwrap().unheard);
        assert!(!standing(&[mock(1)], &yes, &[1]).unwrap().unheard);
    }

    #[test]
    fn ui_work_is_missing_its_mockup_then_its_screenshots() {
        use StepKind::{Mockup, Screenshots};
        let kinds = |steps: &[WorkStep], answers: &[StepApproval], ui: bool| -> Vec<StepKind> {
            let missing = crate::bug_steps::missing(ItemKind::Feature, steps, answers, ui);
            missing.iter().map(Missing::kind).collect()
        };
        assert!(kinds(&[], &[], false).is_empty(), "no UI, nothing asked");
        assert_eq!(kinds(&[], &[], true), [Mockup, Screenshots]);
        assert!(kinds(&[skip(1, Mockup)], &[], true).is_empty(), "small fix");
        assert!(kinds(&[mock(1)], &[], true).is_empty(), "it waits on you");
        assert!(kinds(&[mock(1)], &[answer(1, false)], true).is_empty());
        let yes = [answer(1, true)];
        assert_eq!(kinds(&[mock(1)], &yes, false), [Screenshots]);
        let shot = |labels: &[&str]| [mock(1), step(2, Screenshots, labels)];
        assert_eq!(kinds(&shot(&["after"]), &yes, true), [Screenshots]);
        assert!(kinds(&shot(&["Before", "after, phone"]), &yes, true).is_empty());
        let mut new = shot(&["after"]);
        new[1].note = "a new screen, so no before".into();
        assert!(kinds(&new, &yes, true).is_empty());
        assert!(kinds(&[mock(1), skip(2, Screenshots)], &yes, true).is_empty());
    }
}
