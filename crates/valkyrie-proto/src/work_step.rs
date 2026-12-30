//! The steps an item went through, with proof (backlog #733): each a record in a
//! file of the item's own, added to and never rewritten. The item itself carries
//! where each kind stands (`ItemSteps`), without any output, for lists and Flow.
//! Not the supervisor's steps (`Step`).

use crate::backlog::{Item, ItemKind};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// What was done. One a newer build added reads as `Other`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum StepKind {
    Mockup,
    Reproduce,
    /// The test that shows the bug: its proof is a run that fails.
    FailingTest,
    Build,
    Tests,
    Screenshots,
    #[default]
    #[serde(other)]
    Other,
}

impl StepKind {
    /// In the order work goes through them.
    pub const ALL: [StepKind; 7] = [
        Self::Mockup,
        Self::Reproduce,
        Self::FailingTest,
        Self::Build,
        Self::Tests,
        Self::Screenshots,
        Self::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mockup => "mockup",
            Self::Reproduce => "reproduce",
            Self::FailingTest => "failing-test",
            Self::Build => "build",
            Self::Tests => "tests",
            Self::Screenshots => "screenshots",
            Self::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// As the card and the TUI name it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Mockup => "Mockup",
            Self::Reproduce => "Reproduce",
            Self::FailingTest => "Failing test",
            Self::Build => "Build",
            Self::Tests => "Tests",
            Self::Screenshots => "Screenshots",
            Self::Other => "Other",
        }
    }
}

/// How a step ended, as whoever recorded it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum StepOutcome {
    #[default]
    Done,
    /// Left out, with why in `note`.
    Skipped,
    /// Tried and not possible, with what was tried in `note`.
    Couldnt,
    /// From a newer build.
    #[serde(other)]
    Unknown,
}

/// What shows a step was done.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum StepProof {
    /// A command `valk todo step` ran itself.
    Run {
        command: String,
        /// `None`: a signal ended it.
        exit: Option<i32>,
        /// Its last lines, both streams as they came.
        output: String,
        ms: u64,
    },
    /// An image kept with the item, by its stored name.
    Image {
        name: String,
        label: String,
    },
    /// Words or output someone pasted: reported, never a run.
    Text {
        text: String,
    },
    Link {
        url: String,
    },
    /// From a newer build.
    #[serde(other)]
    Unknown,
}

impl StepProof {
    /// Whether the run started at all: a shell exits 126 for a command it can't
    /// run and 127 for one it can't find.
    fn ran(exit: Option<i32>) -> bool {
        !matches!(exit, Some(126 | 127))
    }
}

/// Where a record or a kind of step stands. Only `Passed` is ever a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    /// valk's own run shows it: tests that passed, or a failing test that failed.
    Passed,
    /// valk's own run shows it isn't so.
    Failed,
    /// The command never ran, or was stopped before it said anything.
    NotRun,
    Skipped,
    Couldnt,
    /// Someone says so, with or without something to look at.
    #[default]
    #[serde(other)]
    Reported,
}

/// The session a step was recorded from. Its name and conversation: a restarted
/// daemon gives the numbers out again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct StepSession {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
}

/// One step, as recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct WorkStep {
    /// Counted from 1 within the item.
    pub id: u32,
    #[serde(default)]
    pub kind: StepKind,
    /// `human`, or the agent that recorded it.
    #[serde(default)]
    pub by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<StepSession>,
    /// Seconds since the epoch.
    #[serde(default)]
    pub at: u64,
    /// The commit checked out as it was done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// There were changes on top of `commit` that weren't committed.
    #[serde(default, skip_serializing_if = "crate::backlog::is_false")]
    pub dirty: bool,
    #[serde(default)]
    pub outcome: StepOutcome,
    /// Why it was skipped, what was tried, or a word on it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proof: Vec<StepProof>,
    /// The checks ("Done when" lines) it shows, by their text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proves: Vec<String>,
}

impl WorkStep {
    pub fn state(&self) -> StepState {
        match self.outcome {
            StepOutcome::Skipped => return StepState::Skipped,
            StepOutcome::Couldnt => return StepState::Couldnt,
            StepOutcome::Unknown => return StepState::Reported,
            StepOutcome::Done => {}
        }
        let Some(exit) = self.run() else {
            return StepState::Reported;
        };
        match (self.kind, exit) {
            _ if !StepProof::ran(exit) => StepState::NotRun,
            (StepKind::Tests | StepKind::Build, Some(0)) => StepState::Passed,
            (StepKind::Tests | StepKind::Build, _) => StepState::Failed,
            (StepKind::FailingTest, Some(0)) => StepState::Failed,
            // A test stopped by a signal says nothing about the bug.
            (StepKind::FailingTest, None) => StepState::NotRun,
            (StepKind::FailingTest, Some(_)) => StepState::Passed,
            _ => StepState::Reported,
        }
    }

    /// The exit of the command valk ran for it, the last if several.
    pub fn run(&self) -> Option<Option<i32>> {
        self.proof.iter().rev().find_map(|p| match p {
            StepProof::Run { exit, .. } => Some(*exit),
            _ => None,
        })
    }

    fn images(&self) -> usize {
        let image = |p: &&StepProof| matches!(p, StepProof::Image { .. });
        self.proof.iter().filter(image).count()
    }

    /// Where it stands in a few words: "passed", "failed, as it should",
    /// "2 images". The web app says the same (web/src/lib/workSteps.ts).
    pub fn says(&self) -> String {
        let exited = |exit: Option<i32>| match exit {
            Some(n) => format!("exited {n}"),
            None => "stopped by a signal".into(),
        };
        match (self.state(), self.run()) {
            (StepState::Passed, _) if self.kind == StepKind::FailingTest => {
                "failed, as it should".into()
            }
            (StepState::Passed, _) => "passed".into(),
            (StepState::Failed, _) if self.kind == StepKind::FailingTest => {
                "passed, so it shows no bug".into()
            }
            (StepState::Failed, exit) => format!("failed, {}", exited(exit.flatten())),
            (StepState::NotRun, Some(Some(n))) => format!("the command never ran (exit {n})"),
            (StepState::NotRun, _) => "stopped before it finished".into(),
            (StepState::Skipped, _) => "skipped".into(),
            (StepState::Couldnt, _) if self.kind == StepKind::Reproduce => {
                "couldn't reproduce".into()
            }
            (StepState::Couldnt, _) => "couldn't".into(),
            (StepState::Reported, Some(exit)) => format!("ran, {}", exited(exit)),
            (StepState::Reported, None) => match self.images() {
                0 => "reported".into(),
                1 => "1 image".into(),
                n => format!("{n} images"),
            },
        }
    }
}

/// The user's answer to a step (a mockup, say): only they write one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct StepApproval {
    /// The `WorkStep.id` it answers.
    pub step: u32,
    /// Else they want changes.
    pub approved: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comment: String,
    /// Seconds since the epoch.
    #[serde(default)]
    pub at: u64,
}

/// Where one kind of step stands, without its proof.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct StepStands {
    pub kind: StepKind,
    pub state: StepState,
    /// The record that says so.
    pub step: u32,
    #[serde(default)]
    pub at: u64,
    #[serde(default)]
    pub by: String,
}

/// What an item carries of its steps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ItemSteps {
    /// How many records its file holds, approvals included: another means read it
    /// again.
    #[serde(default)]
    pub count: u32,
    /// Each kind recorded, in `StepKind::ALL`'s order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stands: Vec<StepStands>,
    /// An agent couldn't reproduce it, and nothing was recorded since (backlog #735):
    /// read it through `Item::unreproduced`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreproduced: Option<crate::bug_steps::Unreproduced>,
    /// The mockup that stands, answered or not (backlog #734).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mockup: Option<crate::mockup::Mockup>,
}

/// The record that speaks for `kind`: the newest, except that one whose command
/// never ran speaks only when nothing else does, and that a failing test shown to
/// fail once keeps saying so when it later passes.
pub fn stands(kind: StepKind, steps: &[WorkStep]) -> Option<&WorkStep> {
    let of = || steps.iter().rev().filter(|s| s.kind == kind);
    let shown = of().find(|s| kind == StepKind::FailingTest && s.state() == StepState::Passed);
    shown
        .or_else(|| of().find(|s| s.state() != StepState::NotRun))
        .or_else(|| of().next())
}

/// `stands` for every kind recorded.
pub fn standing(steps: &[WorkStep]) -> Vec<StepStands> {
    let of = |s: &WorkStep| StepStands {
        kind: s.kind,
        state: s.state(),
        step: s.id,
        at: s.at,
        by: s.by.clone(),
    };
    let kinds = StepKind::ALL.into_iter();
    kinds.filter_map(|k| stands(k, steps).map(of)).collect()
}

/// The steps this kind of work is expected to go through.
pub fn expected(kind: ItemKind) -> &'static [StepKind] {
    match kind {
        ItemKind::Bug => &[StepKind::Reproduce, StepKind::FailingTest, StepKind::Tests],
        ItemKind::Feature | ItemKind::Chore | ItemKind::Debt => &[StepKind::Tests],
        ItemKind::Spike => &[],
    }
}

/// What an item shows of its steps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepsShown {
    /// Nothing: not started, finished without any, or an older daemon's.
    Nothing,
    /// Under way with none: "Steps: none reported".
    NoneReported,
    /// Each kind recorded or expected, `None` where nothing was: "not reported".
    Rows(Vec<(StepKind, Option<StepStands>)>),
}

impl Item {
    /// `pieces`: it has pieces, which carry the steps.
    pub fn steps_shown(&self, pieces: bool) -> StepsShown {
        let Some(steps) = &self.steps else {
            return StepsShown::Nothing;
        };
        let expected = expected(self.kind);
        if steps.stands.is_empty() {
            let started = !self.closed() && (!self.sessions.is_empty() || self.pr.is_some());
            return match started && !pieces && !expected.is_empty() {
                true => StepsShown::NoneReported,
                false => StepsShown::Nothing,
            };
        }
        let of = |k: StepKind| steps.stands.iter().find(|s| s.kind == k);
        // Nothing to fix or test once it can't be reproduced.
        let ended = of(StepKind::Reproduce).is_some_and(|s| s.state == StepState::Couldnt);
        // The failing test shows the bug by itself, as `bug_steps::missing` has it.
        let shown = of(StepKind::FailingTest).is_some_and(|s| s.state == StepState::Passed);
        let due = |k: StepKind| match k {
            StepKind::Reproduce if shown => false,
            // A mockup says it's UI work, so what was built from it is due.
            StepKind::Screenshots if steps.mockup.is_some() => true,
            k => expected.contains(&k),
        };
        let rows = StepKind::ALL.into_iter().filter_map(|k| match of(k) {
            Some(s) => Some((k, Some(s.clone()))),
            None => (due(k) && !ended).then_some((k, None)),
        });
        StepsShown::Rows(rows.collect())
    }
}

/// A step as a client asks to record it; the daemon adds who, where from and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct NewStep {
    pub kind: StepKind,
    #[serde(default)]
    pub outcome: StepOutcome,
    #[serde(default)]
    pub note: String,
    /// Everything but images, which `images` names.
    #[serde(default)]
    pub proof: Vec<StepProof>,
    #[serde(default)]
    pub images: Vec<NewImage>,
    #[serde(default)]
    pub proves: Vec<String>,
    #[serde(default)]
    pub commit: Option<String>,
    #[serde(default)]
    pub dirty: bool,
}

/// An image to copy into the item's folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct NewImage {
    /// On the daemon's machine.
    pub path: PathBuf,
    /// `before`, `after`, `mockup`, or nothing.
    #[serde(default)]
    pub label: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: u32, kind: StepKind, exit: Option<i32>) -> WorkStep {
        WorkStep {
            id,
            kind,
            proof: vec![StepProof::Run {
                command: "t".into(),
                exit,
                output: String::new(),
                ms: 1,
            }],
            ..Default::default()
        }
    }

    fn state(kind: StepKind, exit: Option<i32>) -> StepState {
        run(1, kind, exit).state()
    }

    #[test]
    fn only_valks_own_run_earns_a_tick() {
        use StepKind::{FailingTest, Reproduce, Tests};
        assert_eq!(state(Tests, Some(0)), StepState::Passed);
        assert_eq!(state(Tests, Some(101)), StepState::Failed);
        assert_eq!(state(Tests, None), StepState::Failed);
        assert_eq!(state(FailingTest, Some(101)), StepState::Passed);
        assert_eq!(state(FailingTest, Some(0)), StepState::Failed);
        assert_eq!(state(FailingTest, None), StepState::NotRun);
        for kind in [Tests, FailingTest, Reproduce] {
            for exit in [126, 127] {
                assert_eq!(state(kind, Some(exit)), StepState::NotRun);
            }
        }
        assert_eq!(state(Reproduce, Some(1)), StepState::Reported);
        let pasted = WorkStep {
            kind: Tests,
            proof: vec![StepProof::Text {
                text: "212 passed, exit 0".into(),
            }],
            ..Default::default()
        };
        assert_eq!(pasted.state(), StepState::Reported);
        let bare = WorkStep {
            kind: Tests,
            ..Default::default()
        };
        assert_eq!(bare.state(), StepState::Reported);
    }

    #[test]
    fn the_newest_record_speaks_but_a_failing_test_keeps_its_failure() {
        use StepKind::{FailingTest, Tests};
        let steps = [
            run(1, FailingTest, Some(101)),
            run(2, Tests, Some(0)),
            run(3, Tests, Some(1)),
            run(4, FailingTest, Some(0)),
            run(5, Tests, Some(127)),
        ];
        assert_eq!(stands(FailingTest, &steps).unwrap().id, 1);
        assert_eq!(stands(Tests, &steps).unwrap().id, 3, "127 never ran");
        assert_eq!(stands(Tests, &steps[4..]).unwrap().id, 5);
        let kinds: Vec<_> = standing(&steps).iter().map(|s| s.kind).collect();
        assert_eq!(kinds, [FailingTest, Tests]);
    }

    #[test]
    fn what_a_newer_build_wrote_still_loads() {
        let step: WorkStep = serde_json::from_str(
            r#"{"id":4,"kind":"deploy","outcome":"halfway","proof":[{"is":"video","name":"x"}],"new":1}"#,
        )
        .unwrap();
        assert_eq!(step.kind, StepKind::Other);
        assert_eq!(step.outcome, StepOutcome::Unknown);
        assert_eq!(step.proof, [StepProof::Unknown]);
        assert_eq!(step.state(), StepState::Reported);
        let s: StepState = serde_json::from_str(r#""blessed""#).unwrap();
        assert_eq!(s, StepState::Reported, "never a tick");
        assert_eq!(
            serde_json::to_string(&StepState::Reported).unwrap(),
            r#""reported""#
        );
    }

    #[test]
    fn an_item_says_what_was_expected_and_not_reported() {
        let mut item: Item =
            serde_json::from_str(r#"{"id":1,"title":"t","kind":"bug","created":0,"updated":0}"#)
                .unwrap();
        item.sessions = vec![3];
        assert_eq!(
            item.steps_shown(false),
            StepsShown::Nothing,
            "an older daemon's"
        );
        item.steps = Some(ItemSteps::default());
        assert_eq!(item.steps_shown(false), StepsShown::NoneReported);
        assert_eq!(item.steps_shown(true), StepsShown::Nothing);
        item.sessions.clear();
        assert_eq!(item.steps_shown(false), StepsShown::Nothing, "not started");

        let set = |item: &mut Item, steps: &[WorkStep]| {
            item.steps = Some(ItemSteps {
                count: steps.len() as u32,
                stands: standing(steps),
                unreproduced: None,
                mockup: crate::mockup::standing(steps, &[], &[]),
            });
        };
        let kinds = |item: &Item| -> Vec<StepKind> {
            let StepsShown::Rows(rows) = item.steps_shown(false) else {
                panic!("rows");
            };
            rows.into_iter().map(|(k, _)| k).collect()
        };
        // The failing test shows the bug, so how it was reproduced isn't due (#735).
        set(&mut item, &[run(1, StepKind::FailingTest, Some(101))]);
        assert_eq!(kinds(&item), [StepKind::FailingTest, StepKind::Tests]);
        set(&mut item, &[run(1, StepKind::FailingTest, Some(0))]);
        assert_eq!(kinds(&item)[0], StepKind::Reproduce, "it showed no bug");
        // A mockup has screenshots due (#734).
        let mut mockup = WorkStep {
            id: 1,
            kind: StepKind::Mockup,
            proof: vec![StepProof::Link {
                url: "https://e.com".into(),
            }],
            ..Default::default()
        };
        set(&mut item, std::slice::from_ref(&mockup));
        assert!(kinds(&item).contains(&StepKind::Screenshots));
        mockup.outcome = StepOutcome::Skipped;
        set(&mut item, &[mockup]);
        assert!(
            !kinds(&item).contains(&StepKind::Screenshots),
            "a small fix"
        );
        set(&mut item, &[run(1, StepKind::Tests, Some(0))]);
        let StepsShown::Rows(rows) = item.steps_shown(false) else {
            panic!("rows");
        };
        let rows: Vec<_> = rows.iter().map(|(k, s)| (*k, s.is_some())).collect();
        assert_eq!(
            rows,
            [
                (StepKind::Reproduce, false),
                (StepKind::FailingTest, false),
                (StepKind::Tests, true)
            ]
        );
        let gave_up = WorkStep {
            id: 1,
            kind: StepKind::Reproduce,
            outcome: StepOutcome::Couldnt,
            ..Default::default()
        };
        set(&mut item, &[gave_up]);
        let StepsShown::Rows(rows) = item.steps_shown(false) else {
            panic!("rows");
        };
        assert_eq!(rows.len(), 1, "nothing is expected after it");
    }
}
