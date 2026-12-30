//! A bug's steps (backlog #735): the test that failed before the fix, paired with
//! the same command run later, and what's still missing when its agent stops. The web
//! app reads the pair the same way (web/src/lib/bugSteps.ts).

use crate::backlog::{Item, ItemKind};
use crate::work_step::{
    StepApproval, StepKind, StepOutcome, StepProof, StepState, WorkStep, stands,
};
use serde::{Deserialize, Serialize};

/// How the test that failed did when the same command was last run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then<'a> {
    /// Not run again.
    NotYet,
    Passed(&'a WorkStep),
    FailedAgain(&'a WorkStep),
    /// It passed on the commit it failed on, with nothing uncommitted either time:
    /// no code changed, so it shows no fix.
    Unchanged(&'a WorkStep),
}

impl<'a> Then<'a> {
    pub fn says(self) -> &'static str {
        match self {
            Self::NotYet => "not seen passing yet",
            Self::Passed(_) => "then passed, same command",
            Self::FailedAgain(_) => "then failed again, same command",
            Self::Unchanged(_) => "then passed with no code changed",
        }
    }

    pub fn step(self) -> Option<&'a WorkStep> {
        match self {
            Self::NotYet => None,
            Self::Passed(s) | Self::FailedAgain(s) | Self::Unchanged(s) => Some(s),
        }
    }

    /// As its mark: only `Passed` is a tick.
    pub fn state(self) -> StepState {
        match self {
            Self::Passed(_) => StepState::Passed,
            Self::FailedAgain(_) => StepState::Failed,
            Self::NotYet | Self::Unchanged(_) => StepState::Reported,
        }
    }
}

/// The command valk ran for `step`, and how it ended.
fn ran(step: &WorkStep) -> Option<(&str, Option<i32>)> {
    step.proof.iter().rev().find_map(|p| match p {
        StepProof::Run { command, exit, .. } => Some((command.as_str(), *exit)),
        _ => None,
    })
}

/// Whether both are one command, spacing aside. One cut short when it was kept could
/// have ended any way, so it's never the same.
fn same(a: &str, b: &str) -> bool {
    !a.ends_with('…') && a.split_whitespace().eq(b.split_whitespace())
}

/// The test shown to fail, and its command.
fn failure(steps: &[WorkStep]) -> Option<(&WorkStep, &str)> {
    let step = stands(StepKind::FailingTest, steps)?;
    let shown = step.state() == StepState::Passed;
    shown.then(|| ran(step)).flatten().map(|(c, _)| (step, c))
}

/// How the test shown to fail did since: the newest later run of its command, as
/// `tests` or `failing-test`. `None` where no test was shown to fail.
pub fn then(steps: &[WorkStep]) -> Option<Then<'_>> {
    let (failed, command) = failure(steps)?;
    let later = steps
        .iter()
        .rev()
        .take_while(|s| s.id != failed.id)
        .filter(|s| matches!(s.kind, StepKind::Tests | StepKind::FailingTest))
        .filter(|s| s.outcome == StepOutcome::Done);
    let again = later.filter_map(|s| match ran(s) {
        // 126 and 127 never ran, and one a signal stopped says nothing.
        Some((_, None | Some(126 | 127))) | None => None,
        Some((c, Some(exit))) => same(command, c).then_some((s, exit)),
    });
    let clean = |s: &WorkStep| s.commit.clone().filter(|_| !s.dirty);
    Some(match again.into_iter().next() {
        None => Then::NotYet,
        Some((s, 0)) if clean(s).is_some() && clean(s) == clean(failed) => Then::Unchanged(s),
        Some((s, 0)) => Then::Passed(s),
        Some((s, _)) => Then::FailedAgain(s),
    })
}

/// A step an agent is asked for as it stops, once each (`step_ask` in `valk`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Missing {
    Reproduce,
    FailingTest,
    /// `again`: the command of the test shown to fail, which hasn't been seen passing.
    Tests {
        again: Option<String>,
    },
    /// UI work nobody made a mockup for (backlog #734).
    Mockup,
    /// Which of the two are there already.
    Screenshots {
        before: bool,
        after: bool,
    },
}

impl Missing {
    pub fn kind(&self) -> StepKind {
        match self {
            Self::Reproduce => StepKind::Reproduce,
            Self::FailingTest => StepKind::FailingTest,
            Self::Tests { .. } => StepKind::Tests,
            Self::Mockup => StepKind::Mockup,
            Self::Screenshots { .. } => StepKind::Screenshots,
        }
    }
}

/// What an item of `kind` with `steps` is missing. The one place that says so: each
/// kind of work adds its own here. `ui`: it was seen drawing a new screen or layout,
/// which any kind of item can.
pub fn missing(
    kind: ItemKind,
    steps: &[WorkStep],
    answers: &[StepApproval],
    ui: bool,
) -> Vec<Missing> {
    let mut out = match kind {
        ItemKind::Bug => bug(steps),
        _ => Vec::new(),
    };
    out.extend(crate::mockup::missing(steps, answers, ui));
    out
}

fn bug(steps: &[WorkStep]) -> Vec<Missing> {
    let state = |k| stands(k, steps).map(WorkStep::state);
    let left_out = |s| matches!(s, Some(StepState::Skipped | StepState::Couldnt));
    if let Some((failed, command)) = failure(steps) {
        // It shows the bug by itself, so how it was reproduced isn't asked for.
        let since = steps.iter().filter(|s| s.id > failed.id);
        let excused = since
            .filter(|s| s.kind == StepKind::Tests)
            .any(|s| left_out(Some(s.state())));
        // One cut short can't be run again as it's written.
        let settled = matches!(then(steps), Some(Then::Passed(_))) || command.ends_with('…');
        let again = Some(command.to_owned());
        return match excused || settled {
            true => Vec::new(),
            false => vec![Missing::Tests { again }],
        };
    }
    if state(StepKind::Reproduce) == Some(StepState::Couldnt) {
        return Vec::new();
    }
    let mut out = Vec::new();
    if matches!(state(StepKind::Reproduce), None | Some(StepState::NotRun)) {
        out.push(Missing::Reproduce);
    }
    if !left_out(state(StepKind::FailingTest)) {
        // The passing run waits until there's a failure to match: each is asked for
        // once, and then it can name the command.
        out.push(Missing::FailingTest);
        return out;
    }
    // Pasted output is an agent's word; a run that failed is on record as failing.
    if matches!(
        state(StepKind::Tests),
        None | Some(StepState::NotRun | StepState::Reported)
    ) {
        out.push(Missing::Tests { again: None });
    }
    out
}

/// A bug an agent couldn't reproduce, back with the user until something follows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Unreproduced {
    /// The `WorkStep.id` that says so.
    pub step: u32,
    /// Seconds since the epoch.
    #[serde(default)]
    pub at: u64,
    /// What was tried, cut short.
    #[serde(default)]
    pub tried: String,
    /// How many sessions were on the item then, and the daemon `boot` they're of: a
    /// launch since is somebody trying again.
    #[serde(default)]
    pub sessions: u32,
    #[serde(default)]
    pub boot: u64,
}

impl Item {
    /// What it says while the user is who it waits on.
    pub fn unreproduced(&self) -> Option<&Unreproduced> {
        let un = self.steps.as_ref()?.unreproduced.as_ref()?;
        // The session that said so may take the item again: that's nobody new.
        let new = self.boot != un.boot || self.sessions.len() as u32 > un.sessions;
        let relaunched = new && self.joined.iter().any(|(_, at)| *at > un.at);
        (!self.closed() && !relaunched).then_some(un)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run of `command` at `commit`, `+` after it for uncommitted changes.
    fn run(id: u32, kind: StepKind, command: &str, exit: i32, commit: &str) -> WorkStep {
        WorkStep {
            id,
            kind,
            commit: Some(commit.trim_end_matches('+').into()),
            dirty: commit.ends_with('+'),
            proof: vec![StepProof::Run {
                command: command.into(),
                exit: Some(exit),
                output: String::new(),
                ms: 1,
            }],
            ..Default::default()
        }
    }

    fn left(id: u32, kind: StepKind, outcome: StepOutcome) -> WorkStep {
        WorkStep {
            id,
            kind,
            outcome,
            ..Default::default()
        }
    }

    use StepKind::{FailingTest, Reproduce, Tests};

    /// The same cases as web/src/lib/bugSteps.test.ts.
    #[test]
    fn a_pass_pairs_with_the_failure_only_by_the_same_command() {
        let failed = run(1, FailingTest, "cargo test tabs", 101, "a");
        for (later, says) in [
            (vec![], "not seen passing yet"),
            (
                vec![run(2, Tests, "cargo  test tabs", 0, "b")],
                "then passed, same command",
            ),
            (
                vec![run(2, FailingTest, "cargo test tabs", 0, "b")],
                "then passed, same command",
            ),
            (
                vec![run(2, Tests, "cargo test", 0, "b")],
                "not seen passing yet",
            ),
            (
                vec![run(2, Tests, "cargo test tabs", 127, "b")],
                "not seen passing yet",
            ),
            (
                vec![
                    run(2, Tests, "cargo test tabs", 0, "b"),
                    run(3, Tests, "cargo test tabs", 1, "c"),
                ],
                "then failed again, same command",
            ),
            (
                vec![run(2, Tests, "cargo test tabs", 0, "a")],
                "then passed with no code changed",
            ),
        ] {
            let steps = [vec![failed.clone()], later].concat();
            assert_eq!(then(&steps).unwrap().says(), says, "{steps:?}");
        }
        // The usual way: test and fix both uncommitted, on one commit.
        for (before, after) in [("a+", "a+"), ("a", "a+"), ("a+", "a")] {
            let steps = [
                run(1, FailingTest, "t", 1, before),
                run(2, Tests, "t", 0, after),
            ];
            let got = then(&steps).unwrap();
            assert!(matches!(got, Then::Passed(_)), "{before} then {after}");
        }
        // Nothing to pair before a failure, or with a command cut short.
        assert_eq!(then(&[run(1, Tests, "t", 0, "a")]), None);
        let cut = [
            run(1, FailingTest, "t…", 1, "a"),
            run(2, Tests, "t…", 0, "b"),
        ];
        assert_eq!(then(&cut), Some(Then::NotYet));
        // A pass from before the failure isn't after it.
        let early = [run(1, Tests, "t", 0, "a"), run(2, FailingTest, "t", 1, "b")];
        assert_eq!(then(&early), Some(Then::NotYet));
    }

    #[test]
    fn a_bug_is_missing_what_nothing_shows() {
        let kinds = |steps: &[WorkStep]| -> Vec<StepKind> {
            let missing = missing(ItemKind::Bug, steps, &[], false);
            missing.iter().map(Missing::kind).collect()
        };
        assert_eq!(kinds(&[]), [Reproduce, FailingTest]);
        assert!(
            missing(ItemKind::Feature, &[], &[], false).is_empty(),
            "bugs only"
        );

        let failed = run(1, FailingTest, "cargo test tabs", 101, "a");
        let again = Some("cargo test tabs".to_owned());
        for later in [
            None,
            Some(run(2, Tests, "cargo test", 0, "b")),
            Some(run(2, Tests, "cargo test tabs", 1, "b")),
            Some(run(2, Tests, "cargo test tabs", 0, "a")),
        ] {
            let steps: Vec<_> = [Some(failed.clone()), later]
                .into_iter()
                .flatten()
                .collect();
            let want = [Missing::Tests {
                again: again.clone(),
            }];
            assert_eq!(
                missing(ItemKind::Bug, &steps, &[], false),
                want,
                "{steps:?}"
            );
        }
        let passed = run(2, Tests, "cargo test tabs", 0, "b");
        assert!(kinds(&[failed.clone(), passed]).is_empty());
        let excused = left(2, Tests, StepOutcome::Skipped);
        assert!(kinds(&[failed, excused]).is_empty());

        // A bug no test can cover, with why.
        let skipped = left(1, FailingTest, StepOutcome::Skipped);
        assert_eq!(kinds(std::slice::from_ref(&skipped)), [Reproduce, Tests]);
        let shown = left(2, Reproduce, StepOutcome::Done);
        let tests = run(3, Tests, "cargo test", 0, "b");
        assert!(kinds(&[skipped, shown.clone(), tests]).is_empty());

        let couldnt = left(1, Reproduce, StepOutcome::Couldnt);
        assert!(kinds(&[couldnt]).is_empty(), "that ends it");

        // An agent's word is no proof.
        let pasted = [
            shown,
            left(3, FailingTest, StepOutcome::Done),
            left(4, Tests, StepOutcome::Done),
        ];
        assert_eq!(kinds(&pasted), [FailingTest]);
        let pasted = [
            left(1, FailingTest, StepOutcome::Skipped),
            pasted[0].clone(),
            pasted[2].clone(),
        ];
        assert_eq!(kinds(&pasted), [Tests]);
    }

    #[test]
    fn a_bug_nobody_could_reproduce_waits_until_someone_tries_again() {
        let mut item: Item = serde_json::from_value(serde_json::json!({
            "id": 1, "title": "t", "kind": "bug", "created": 0, "updated": 0,
            "sessions": [3], "boot": 9, "joined": [[3, 5]],
            "steps": {"count": 1, "unreproduced": {"step": 1, "at": 10, "tried": "x", "sessions": 1, "boot": 9}},
        }))
        .unwrap();
        assert!(item.unreproduced().is_some());
        // The same session taking it again changes nothing.
        item.joined = vec![(3, 20)];
        assert!(item.unreproduced().is_some());
        item.sessions.push(4);
        item.joined.push((4, 21));
        assert!(item.unreproduced().is_none(), "launched again");
        // After a restart: back as it was, then launched afresh.
        (item.sessions, item.joined, item.boot) = (vec![1], vec![(1, 5)], 10);
        assert!(item.unreproduced().is_some());
        item.joined = vec![(1, 30)];
        assert!(item.unreproduced().is_none());
        item.joined.clear();
        item.status = crate::ItemStatus::Dropped;
        assert!(item.unreproduced().is_none(), "closed");
    }
}
