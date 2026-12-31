//! The proof for each check ("Done when" line) of a pull request's item, as the
//! review run shows it and a reviewer is told it (backlog #736). It informs and
//! never holds a merge. The one place that judges it: the TUI, the web app and
//! the brief all show what `PrProof::of` says.

use crate::intent::same_check;
use crate::work_step::{StepKind, StepProof, StepState, WorkStep, stands};
use crate::{Item, ItemStatus};
use serde::{Deserialize, Serialize};

/// Where a check stands against the pull request's head. Only `Holds` is a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    /// valk's own run passed on the head, with nothing uncommitted.
    Holds,
    /// valk's newest run of a kind for it failed.
    Failed,
    /// It passed, but not on what the pull request has now.
    Stale,
    /// Something names it, and none of it is a passing or failing run.
    Reported,
    /// Nothing names it. A state from a newer build reads as this, never a tick.
    #[default]
    #[serde(other)]
    None,
}

/// One check and what there is to show for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct CheckProof {
    pub check: String,
    #[serde(default)]
    pub state: CheckState,
    /// The same in a few words, all of them Valkyrie's own.
    #[serde(default)]
    pub says: String,
    /// The `WorkStep.id`s that name it: the one `says` is about, then the newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<u32>,
}

/// The checks of the item a pull request is for, with their proof.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PrProof {
    /// The item's id, which its images are asked for by.
    pub item: u32,
    /// The user hasn't accepted the item, so the checks are an agent's words.
    #[serde(default, skip_serializing_if = "crate::backlog::is_false")]
    pub unaccepted: bool,
    /// A change to its intent waits on the user (backlog #746): merging ships the
    /// item without it. Said, and holds nothing.
    #[serde(default, skip_serializing_if = "crate::backlog::is_false")]
    pub change_waits: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<CheckProof>,
    /// The steps with something to show that name none of the checks, newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loose: Vec<u32>,
    /// The newest of each kind of those in a few words, Valkyrie's own.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub loose_says: String,
    /// Every step named above.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<WorkStep>,
    /// Why the steps couldn't be read; `checks` then say nothing of proof.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl PrProof {
    /// The proof for `item`'s checks in `steps` (oldest first), for a pull request
    /// at `head`. `None` when the item has no checks.
    pub fn of(
        item: &Item,
        steps: Result<Vec<WorkStep>, String>,
        head: Option<&str>,
    ) -> Option<Self> {
        let checks = item.checks();
        if checks.is_empty() {
            return None;
        }
        let mut out = Self {
            item: item.id,
            unaccepted: item.unaccepted || item.status == ItemStatus::Proposed,
            change_waits: item.status == ItemStatus::Open && item.intent_change().is_some(),
            ..Self::default()
        };
        let steps = match steps {
            Ok(steps) => steps,
            Err(e) => {
                out.error = Some(e);
                out.checks = checks
                    .into_iter()
                    .map(|check| CheckProof {
                        check,
                        ..CheckProof::default()
                    })
                    .collect();
                return Some(out);
            }
        };
        let head = head.filter(|h| !h.is_empty());
        out.checks = checks
            .into_iter()
            .map(|check| judge(check, &steps, head))
            .collect();
        let named = |id: u32| out.checks.iter().any(|c| c.steps.contains(&id));
        out.loose = steps
            .iter()
            .rev()
            .filter(|s| !named(s.id) && (!s.proof.is_empty() || s.state() == StepState::Failed))
            .map(|s| s.id)
            .collect();
        let mut kinds: Vec<StepKind> = Vec::new();
        let mut newest: Vec<String> = Vec::new();
        for s in steps.iter().rev().filter(|s| out.loose.contains(&s.id)) {
            if !kinds.contains(&s.kind) {
                kinds.push(s.kind);
                newest.push(what(s));
            }
        }
        out.loose_says = newest.join(" · ");
        let shown = |id: u32| named(id) || out.loose.contains(&id);
        let shown: Vec<WorkStep> = steps.iter().filter(|s| shown(s.id)).cloned().collect();
        out.steps = shown;
        Some(out)
    }

    pub fn step(&self, id: u32) -> Option<&WorkStep> {
        self.steps.iter().find(|s| s.id == id)
    }

    /// How many of the checks hold.
    pub fn holding(&self) -> usize {
        let holds = |c: &&CheckProof| c.state == CheckState::Holds;
        self.checks.iter().filter(holds).count()
    }
}

/// The command valk ran for `s`.
fn command(s: &WorkStep) -> Option<&str> {
    s.proof.iter().rev().find_map(|p| match p {
        StepProof::Run { command, .. } => Some(command.as_str()),
        _ => None,
    })
}

fn judge(check: String, steps: &[WorkStep], head: Option<&str>) -> CheckProof {
    let names = |s: &WorkStep| s.proves.iter().any(|p| same_check(p, &check));
    let mut mine: Vec<WorkStep> = Vec::new();
    for s in steps {
        // The run that showed it, failing when made again: it counts though it
        // names no line, or an old pass would keep the tick.
        let again = s.proves.is_empty()
            && matches!(s.kind, StepKind::Tests | StepKind::Build)
            && s.state() == StepState::Failed
            && mine
                .iter()
                .any(|m| m.kind == s.kind && command(m) == command(s));
        if names(s) || again {
            mine.push(s.clone());
        }
    }
    let Some((state, says, by)) = verdict(&mine, head) else {
        return CheckProof {
            check,
            state: CheckState::None,
            says: "no proof".into(),
            steps: Vec::new(),
        };
    };
    let rest = mine.iter().rev().map(|s| s.id).filter(|id| *id != by);
    CheckProof {
        check,
        state,
        says,
        steps: std::iter::once(by).chain(rest).collect(),
    }
}

/// What `s` is and how it went: "tests passed", "2 images".
pub fn what(s: &WorkStep) -> String {
    let image = |p: &StepProof| matches!(p, StepProof::Image { .. });
    match s.state() == StepState::Reported && s.run().is_none() && s.proof.iter().any(image) {
        // "2 images" says it.
        true => s.says(),
        false => format!("{} {}", s.kind.label().to_lowercase(), s.says()),
    }
}

/// What `mine`, the steps that name a check, say of it, and the one that says so.
fn verdict(mine: &[WorkStep], head: Option<&str>) -> Option<(CheckState, String, u32)> {
    // Only a run of the tests or the build says whether it works now. A failing
    // test is meant to fail, so it counts neither way.
    let ran = |kind: StepKind| {
        let mut of = mine.iter().rev().filter(move |s| s.kind == kind);
        of.find(|s| matches!(s.state(), StepState::Passed | StepState::Failed))
    };
    let runs: Vec<&WorkStep> = [StepKind::Tests, StepKind::Build]
        .into_iter()
        .filter_map(ran)
        .collect();
    if let Some(s) = runs.iter().find(|s| s.state() == StepState::Failed) {
        let says = match older(s, head) {
            Some(at) => format!("{}, {at}", what(s)),
            None => what(s),
        };
        return Some((CheckState::Failed, says, s.id));
    }
    if let Some(s) = runs.iter().find(|s| caveat(s, head).is_none()) {
        return Some((CheckState::Holds, what(s), s.id));
    }
    if let Some(s) = runs.first() {
        let why = caveat(s, head).unwrap_or_default();
        return Some((CheckState::Stale, format!("{}, {why}", what(s)), s.id));
    }
    let other = mine.iter().rev().find(|s| s.kind != StepKind::FailingTest);
    let Some(s) = other else {
        let s = stands(StepKind::FailingTest, mine)?;
        let says = match s.state() {
            StepState::Passed => "a test failed before the fix, no passing run since".into(),
            _ => what(s),
        };
        return Some((CheckState::Reported, says, s.id));
    };
    let mut says = what(s);
    if s.state() == StepState::Reported && s.run().is_none() {
        if says.ends_with(" reported") {
            says.push_str(", not run by Valkyrie");
        } else {
            says.push_str(", reported, not run by Valkyrie");
        }
    }
    if let Some(at) = older(s, head) {
        says.push_str(&format!(", {at}"));
    }
    Some((CheckState::Reported, says, s.id))
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// That `s` was done on a commit other than the head, when both are known.
fn older(s: &WorkStep, head: Option<&str>) -> Option<String> {
    let (commit, head) = (s.commit.as_deref()?, head?);
    (!head.starts_with(commit)).then(|| {
        format!(
            "on an older commit ({}, the pull request is at {})",
            short(commit),
            short(head)
        )
    })
}

/// Why a run that passed doesn't show the head works; `None` when it does.
fn caveat(s: &WorkStep, head: Option<&str>) -> Option<String> {
    if s.commit.is_none() {
        return Some("on a commit it didn't record".into());
    }
    if head.is_none() {
        return Some("but the pull request's commit couldn't be read".into());
    }
    older(s, head).or_else(|| {
        s.dirty
            .then(|| "with changes that weren't committed".into())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StepOutcome;

    const HEAD: &str = "9d03fa1c0000000000000000000000000000000a";
    const OLD: &str = "41c9e02b0000000000000000000000000000000b";

    fn item(body: &str) -> Item {
        serde_json::from_value(serde_json::json!({
            "id": 4, "title": "t", "body": body, "created": 1, "updated": 1,
        }))
        .unwrap()
    }

    fn ran(id: u32, kind: StepKind, exit: i32, commit: &str) -> WorkStep {
        WorkStep {
            id,
            kind,
            by: "claude".into(),
            commit: Some(commit.into()),
            proof: vec![StepProof::Run {
                command: "cargo test".into(),
                exit: Some(exit),
                output: String::new(),
                ms: 1,
            }],
            proves: vec!["It  Saves".into()],
            ..Default::default()
        }
    }

    fn proof(steps: Vec<WorkStep>) -> PrProof {
        PrProof::of(&item("Done when:\n- it saves"), Ok(steps), Some(HEAD)).unwrap()
    }

    fn one(steps: Vec<WorkStep>) -> (CheckState, String) {
        let c = proof(steps).checks.remove(0);
        (c.state, c.says)
    }

    #[test]
    fn an_item_with_no_checks_has_nothing_to_show() {
        let steps = vec![ran(1, StepKind::Tests, 0, HEAD)];
        assert_eq!(
            PrProof::of(&item("just words"), Ok(steps), Some(HEAD)),
            None
        );
        assert_eq!(PrProof::of(&item(""), Err("gone".into()), None), None);
    }

    #[test]
    fn only_a_clean_pass_on_the_head_holds() {
        use StepKind::Tests;
        let pass = ran(1, Tests, 0, HEAD);
        assert_eq!(
            one(vec![pass.clone()]),
            (CheckState::Holds, "tests passed".into())
        );
        // A short commit is the same commit.
        assert_eq!(one(vec![ran(1, Tests, 0, &HEAD[..7])]).0, CheckState::Holds);
        assert_eq!(
            one(vec![ran(1, Tests, 0, OLD)]),
            (
                CheckState::Stale,
                "tests passed, on an older commit (41c9e02, the pull request is at 9d03fa1)".into()
            )
        );
        let dirty = WorkStep {
            dirty: true,
            ..pass.clone()
        };
        assert_eq!(one(vec![dirty]).0, CheckState::Stale);
        let nowhere = WorkStep {
            commit: None,
            ..pass.clone()
        };
        assert_eq!(one(vec![nowhere]).0, CheckState::Stale);
        for head in [None, Some("")] {
            let p = PrProof::of(&item("Done when: it saves"), Ok(vec![pass.clone()]), head);
            assert_eq!(p.unwrap().checks[0].state, CheckState::Stale, "{head:?}");
        }
    }

    #[test]
    fn a_failure_after_a_pass_reads_failed_and_a_pass_after_it_holds() {
        use StepKind::{Build, Tests};
        let pass = ran(1, Tests, 0, HEAD);
        assert_eq!(
            one(vec![pass.clone(), ran(2, Tests, 101, HEAD)]),
            (CheckState::Failed, "tests failed, exited 101".into())
        );
        let later = one(vec![pass.clone(), ran(2, Tests, 101, OLD)]);
        assert_eq!(later.0, CheckState::Failed);
        assert!(later.1.contains("older commit"), "{}", later.1);
        assert_eq!(
            one(vec![ran(1, Tests, 101, HEAD), ran(2, Tests, 0, HEAD)]).0,
            CheckState::Holds
        );
        // A build that passes doesn't hide tests that fail.
        assert_eq!(
            one(vec![ran(1, Tests, 1, HEAD), ran(2, Build, 0, HEAD)]).0,
            CheckState::Failed
        );
        // A command that never ran says nothing, before or after.
        assert_eq!(
            one(vec![pass, ran(2, Tests, 127, HEAD)]).0,
            CheckState::Holds
        );
    }

    #[test]
    fn the_same_run_failing_later_takes_the_tick_though_it_names_no_line() {
        let pass = ran(1, StepKind::Tests, 0, HEAD);
        let mut again = ran(2, StepKind::Tests, 1, HEAD);
        again.proves.clear();
        let p = proof(vec![pass.clone(), again.clone()]);
        assert_eq!(p.checks[0].state, CheckState::Failed);
        assert_eq!(
            (&p.checks[0].steps[..], &p.loose[..]),
            (&[2, 1][..], &[][..])
        );
        // Another command's failure isn't about this line, and is shown apart.
        again.proof = vec![StepProof::Run {
            command: "npm test".into(),
            exit: Some(1),
            output: String::new(),
            ms: 1,
        }];
        let p = proof(vec![pass, again]);
        assert_eq!(
            (p.checks[0].state, &p.loose[..]),
            (CheckState::Holds, &[2][..])
        );
    }

    #[test]
    fn a_failing_test_counts_neither_way() {
        use StepKind::{FailingTest, Tests};
        let red = ran(1, FailingTest, 101, OLD);
        assert_eq!(
            one(vec![red.clone()]),
            (
                CheckState::Reported,
                "a test failed before the fix, no passing run since".into()
            )
        );
        // The pair, in either order.
        let green = ran(2, Tests, 0, HEAD);
        assert_eq!(one(vec![red.clone(), green.clone()]).0, CheckState::Holds);
        let late = WorkStep { id: 3, ..red };
        assert_eq!(one(vec![green, late]).0, CheckState::Holds);
        // One that passed shows no bug, and isn't a failed run either.
        let wrong = one(vec![ran(1, FailingTest, 0, HEAD)]);
        assert_eq!(wrong.0, CheckState::Reported);
        assert!(wrong.1.contains("shows no bug"), "{}", wrong.1);
    }

    #[test]
    fn what_someone_says_is_never_a_run() {
        let said = |proof: Vec<StepProof>, outcome| WorkStep {
            proof,
            outcome,
            ..ran(1, StepKind::Screenshots, 0, HEAD)
        };
        let shot = StepProof::Image {
            name: "1-1.png".into(),
            label: "after".into(),
        };
        assert_eq!(
            one(vec![said(vec![shot.clone()], StepOutcome::Done)]),
            (
                CheckState::Reported,
                "1 image, reported, not run by Valkyrie".into()
            )
        );
        let pasted = WorkStep {
            kind: StepKind::Tests,
            ..said(
                vec![StepProof::Text {
                    text: "212 passed".into(),
                }],
                StepOutcome::Done,
            )
        };
        assert_eq!(
            one(vec![pasted]),
            (
                CheckState::Reported,
                "tests reported, not run by Valkyrie".into()
            )
        );
        let skipped = said(vec![], StepOutcome::Skipped);
        assert_eq!(
            one(vec![skipped]),
            (CheckState::Reported, "screenshots skipped".into())
        );
        let old = WorkStep {
            commit: Some(OLD.into()),
            ..said(vec![shot], StepOutcome::Done)
        };
        assert!(one(vec![old]).1.contains("older commit"));
    }

    #[test]
    fn a_line_nothing_names_has_none_and_what_names_no_line_is_kept() {
        let mut other = ran(1, StepKind::Tests, 0, HEAD);
        other.proves = vec!["it saves twice".into()];
        let p = proof(vec![other]);
        assert_eq!(
            p.checks,
            [CheckProof {
                check: "it saves".into(),
                state: CheckState::None,
                says: "no proof".into(),
                steps: vec![],
            }]
        );
        assert_eq!((&p.loose[..], p.steps.len(), p.holding()), (&[1][..], 1, 0));
        assert_eq!(p.loose_says, "tests passed");
    }

    /// Backlog #746: what's proven is what the user wants now.
    #[test]
    fn a_change_accepted_keeps_the_proof_of_the_checks_it_left() {
        let mut it = item("Done when:\n- it saves\n- it prints");
        let agreed = it.agreed().unwrap();
        let edits = [
            crate::IntentEdit::add("it exports"),
            crate::IntentEdit::reword(&agreed, "it prints", "it prints on A4").unwrap(),
        ];
        it.intent_draft = agreed.changed(None, &edits).unwrap();
        let mut pass = ran(1, StepKind::Tests, 0, HEAD);
        pass.proves = vec!["it saves".into(), "it prints".into()];
        let states = |it: &Item| {
            let p = PrProof::of(it, Ok(vec![pass.clone()]), Some(HEAD)).unwrap();
            let checks = p.checks.into_iter().map(|c| (c.check, c.state));
            (p.change_waits, checks.collect::<Vec<_>>())
        };
        let (holds, none) = (CheckState::Holds, CheckState::None);
        let line = |s: &str, state| (s.to_owned(), state);
        assert_eq!(
            states(&it),
            (
                true,
                vec![line("it saves", holds), line("it prints", holds)]
            ),
            "the agreed one stands meanwhile"
        );
        it.intent = it.intent_draft.take();
        assert_eq!(
            states(&it),
            (
                false,
                vec![
                    line("it saves", holds),
                    line("it prints on A4", none),
                    line("it exports", none)
                ]
            )
        );
    }

    #[test]
    fn steps_that_cant_be_read_say_so_and_claim_nothing() {
        let p = PrProof::of(&item("Done when: it saves"), Err("gone".into()), Some(HEAD)).unwrap();
        assert_eq!(p.error.as_deref(), Some("gone"));
        assert_eq!(
            (p.checks[0].state, p.checks[0].says.as_str()),
            (CheckState::None, "")
        );
    }

    #[test]
    fn a_state_from_a_newer_build_is_no_tick() {
        let c: CheckProof = serde_json::from_str(r#"{"check":"x","state":"blessed"}"#).unwrap();
        assert_eq!(c.state, CheckState::None);
    }
}
