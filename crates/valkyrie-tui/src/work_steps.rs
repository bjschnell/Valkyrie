//! The steps a backlog item went through (#733) in its detail: a line each, with what
//! shows it under it. The web card says the same (web/src/components/WorkSteps.tsx).

use crate::age;
use crate::theme::Theme;
use ratatui::style::{Color, Stylize};
use ratatui::text::Line;
use valkyrie_proto::bug_steps::then;
use valkyrie_proto::{Item, StepApproval, StepKind, StepProof, StepState, StepsShown, WorkStep};

/// An item's steps as read from the daemon, and what they were read for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Loaded {
    pub(crate) key: Key,
    pub(crate) steps: Vec<WorkStep>,
    pub(crate) answers: Vec<StepApproval>,
    pub(crate) moved: Vec<u32>,
}

/// The item, its last change, and how many records it had.
pub(crate) type Key = (u32, u64, u32);

/// `None` where there's nothing recorded to read.
pub(crate) fn key(item: &Item) -> Option<Key> {
    let count = item.steps.as_ref()?.count;
    (count > 0).then_some((item.id, item.updated, count))
}

/// Other records of a step it names, the newest first.
const OTHERS: usize = 2;
/// Lines of pasted words it shows.
const PASTED: usize = 3;

fn mark(state: StepState, t: &Theme) -> (&'static str, Color) {
    match state {
        StepState::Passed => ("✓", t.done),
        StepState::Failed => ("✗", t.blocked),
        StepState::Skipped | StepState::Couldnt => ("–", t.muted),
        StepState::NotRun | StepState::Reported => ("·", t.muted),
    }
}

fn who(by: &str) -> &str {
    if by == "human" { "you" } else { by }
}

/// The block for `item`, a blank line first; empty when it has nothing to say.
/// `pieces`: it has pieces, which carry the steps.
pub(crate) fn lines(
    item: &Item,
    pieces: bool,
    loaded: Option<&Loaded>,
    now: u64,
    t: &Theme,
) -> Vec<Line<'static>> {
    let rows = match item.steps_shown(pieces) {
        StepsShown::Nothing => return Vec::new(),
        StepsShown::NoneReported => {
            return vec![
                Line::default(),
                Line::from(" Steps: none reported".fg(t.muted)),
            ];
        }
        StepsShown::Rows(rows) => rows,
    };
    let loaded = loaded.filter(|l| Some(l.key) == key(item));
    let mut out = vec![Line::default(), Line::from(" Steps".fg(t.muted).bold())];
    for (kind, stands) in rows {
        let label = format!("{:<14}", kind.label());
        let Some(stands) = stands else {
            out.push(Line::from(format!(" ○ {label}not reported").fg(t.muted)));
            continue;
        };
        // A mockup is a tick once you approved it, not when it was recorded (#734).
        let mockup = item.mockup_says(stands.step);
        let (sign, color) = mark(mockup.map_or(stands.state, |(_, state)| state), t);
        let head = [format!(" {sign} ").fg(color), label.fg(t.fg)];
        let by = |by: &str, at: u64| format!("  {} · {}", who(by), age(at * 1000, now));
        let step = loaded.and_then(|l| l.steps.iter().find(|s| s.id == stands.step));
        let (Some(step), Some(loaded)) = (step, loaded) else {
            let mut spans = head.to_vec();
            spans.push(by(&stands.by, stands.at).fg(t.muted));
            out.push(Line::from(spans));
            continue;
        };
        let mut says = mockup.map_or_else(|| step.says(), |(says, _)| says.to_owned());
        if !step.note.is_empty() {
            says += &format!(": {}", step.note.replace('\n', " "));
        }
        let mut about = by(&step.by, step.at);
        if let Some(c) = &step.commit {
            about += &format!(" · at {}", c.chars().take(7).collect::<String>());
        }
        if step.dirty {
            about += " · with uncommitted changes";
        }
        if loaded.moved.contains(&step.id) {
            about += " · the branch has moved since";
        }
        let mut spans = head.to_vec();
        spans.extend([says.fg(t.dim()), about.fg(t.muted)]);
        out.push(Line::from(spans));
        // A waiting mockup's is in its own block, over this one.
        let own = item.mockup_waiting().is_some_and(|m| m.step == step.id);
        if !own {
            out.extend(
                proof(step)
                    .into_iter()
                    .map(|l| Line::from(format!("     {l}").fg(t.muted))),
            );
        }
        if let Some(a) = loaded.answers.iter().rev().find(|a| a.step == step.id) {
            // Its row says how a mockup was answered.
            let word = match a.approved {
                _ if mockup.is_some() => "",
                true => "approved",
                false => "changes wanted",
            };
            let said = [word, &a.comment.replace('\n', " ")];
            let said = said.into_iter().filter(|s| !s.is_empty());
            let said = said.collect::<Vec<_>>().join(": ");
            if !said.is_empty() {
                out.push(Line::from(format!("     you: {said}").fg(t.fg)));
            }
        }
        // The test that failed, and how the same command did since (#735).
        let then = then(&loaded.steps).filter(|_| kind == StepKind::FailingTest);
        if let Some(then) = then {
            let (sign, color) = mark(then.state(), t);
            let mut about = String::new();
            if let Some(s) = then.step() {
                about = by(&s.by, s.at);
                if let Some(c) = &s.commit {
                    about += &format!(" · at {}", c.chars().take(7).collect::<String>());
                }
                if s.dirty {
                    about += " · with uncommitted changes";
                }
            }
            out.push(Line::from(vec![
                format!("     {sign} ").fg(color),
                then.says().fg(t.dim()),
                about.fg(t.muted),
            ]));
        }
        let paired = then.and_then(|p| p.step()).map(|s| s.id);
        // Every other record of it, so a later pass and what failed before both read.
        let others: Vec<&WorkStep> = loaded
            .steps
            .iter()
            .rev()
            .filter(|s| s.kind == kind && s.id != step.id && Some(s.id) != paired)
            .collect();
        for s in others.iter().take(OTHERS) {
            let (sign, color) = mark(s.state(), t);
            out.push(Line::from(vec![
                format!("     {sign} ").fg(color),
                format!("also {}{}", s.says(), by(&s.by, s.at)).fg(t.muted),
            ]));
        }
        if others.len() > OTHERS {
            let more = others.len() - OTHERS;
            out.push(Line::from(format!("       and {more} more").fg(t.muted)));
        }
    }
    out
}

/// What shows it, a line each.
fn proof(step: &WorkStep) -> Vec<String> {
    let mut out = Vec::new();
    let mut images = Vec::new();
    for p in &step.proof {
        match p {
            StepProof::Run { command, exit, .. } => {
                let ended = match exit {
                    Some(n) => format!("exited {n}"),
                    None => "stopped by a signal".into(),
                };
                out.push(format!("$ {}   {ended}", command.replace('\n', " ")));
            }
            StepProof::Image { name, label } if label.is_empty() => {
                images.push(format!("⎘ {name}"));
            }
            StepProof::Image { name, label } => images.push(format!("⎘ {label}: {name}")),
            StepProof::Text { text } => {
                out.extend(text.lines().take(PASTED).map(str::to_owned));
                if text.lines().count() > PASTED {
                    out.push("…".into());
                }
            }
            StepProof::Link { url } => out.push(url.clone()),
            StepProof::Unknown => {}
        }
    }
    if !images.is_empty() {
        out.push(images.join("   "));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use valkyrie_proto::work_step::standing;
    use valkyrie_proto::{ItemSteps, StepOutcome};

    fn ran(id: u32, kind: StepKind, exit: i32) -> WorkStep {
        WorkStep {
            id,
            kind,
            by: "claude".into(),
            at: 60,
            commit: Some("41c9e02aaaa".into()),
            proof: vec![StepProof::Run {
                command: "cargo test tabs".into(),
                exit: Some(exit),
                output: "out".into(),
                ms: 1,
            }],
            ..Default::default()
        }
    }

    fn drawn(steps: Vec<WorkStep>, moved: Vec<u32>, read: bool) -> Vec<String> {
        let mut item = crate::backlog::tests::item(1, 1);
        item.sessions = vec![3];
        item.steps = Some(ItemSteps {
            count: steps.len() as u32,
            stands: standing(&steps),
            unreproduced: None,
            mockup: None,
        });
        let loaded = key(&item).filter(|_| read).map(|key| Loaded {
            key,
            steps,
            answers: vec![StepApproval {
                step: 1,
                approved: true,
                comment: "good".into(),
                at: 0,
            }],
            moved,
        });
        let t = crate::theme::DRACULA;
        lines(&item, false, loaded.as_ref(), 120_000, &t)
            .iter()
            .map(|l| l.to_string())
            .collect()
    }

    #[test]
    fn a_failing_test_and_the_pass_after_it_both_read() {
        let steps = vec![
            ran(1, StepKind::FailingTest, 101),
            ran(2, StepKind::Tests, 101),
            ran(3, StepKind::Tests, 0),
        ];
        assert_eq!(
            drawn(steps.clone(), vec![1], true),
            [
                "",
                " Steps",
                " ✓ Failing test  failed, as it should  claude · 1m · at 41c9e02 · the branch has moved since",
                "     $ cargo test tabs   exited 101",
                "     you: approved: good",
                "     · then passed with no code changed  claude · 1m · at 41c9e02",
                " ✓ Tests         passed  claude · 1m · at 41c9e02",
                "     $ cargo test tabs   exited 0",
                "     ✗ also failed, exited 101  claude · 1m",
            ]
        );
        // Before its proof is read, and if it can't be: where each stands.
        assert_eq!(
            drawn(steps, vec![], false)[2..],
            [
                " ✓ Failing test    claude · 1m",
                " ✓ Tests           claude · 1m"
            ]
        );
    }

    /// Backlog #735: a rerun of the failing test pairs with the failure, and isn't
    /// also listed as one that shows no bug.
    #[test]
    fn a_failing_test_says_how_the_same_command_did_since() {
        let failed = ran(1, StepKind::FailingTest, 101);
        let text = drawn(vec![failed.clone()], vec![], true).join("\n");
        assert!(text.contains("     · not seen passing yet"), "{text}");
        let mut passed = ran(2, StepKind::FailingTest, 0);
        passed.commit = Some("9d03fa1bbbb".into());
        let text = drawn(vec![failed, passed], vec![], true).join("\n");
        assert!(
            text.contains("     ✓ then passed, same command  claude · 1m · at 9d03fa1"),
            "{text}"
        );
        assert!(!text.contains("shows no bug"), "{text}");
    }

    #[test]
    fn a_skip_gives_its_reason_and_images_their_names() {
        let skipped = WorkStep {
            id: 1,
            kind: StepKind::Mockup,
            by: "human".into(),
            outcome: StepOutcome::Skipped,
            note: "only a label".into(),
            ..Default::default()
        };
        let shot = |name: &str, label: &str| StepProof::Image {
            name: name.into(),
            label: label.into(),
        };
        let shots = WorkStep {
            id: 2,
            kind: StepKind::Screenshots,
            by: "codex".into(),
            proof: vec![shot("2-1.png", "before"), shot("2-2.png", "")],
            ..Default::default()
        };
        let text = drawn(vec![skipped, shots], vec![], true).join("\n");
        assert!(
            text.contains(" – Mockup        skipped: only a label  you · 2m"),
            "{text}"
        );
        assert!(
            text.contains(" · Screenshots   2 images  codex · 2m"),
            "{text}"
        );
        assert!(
            text.contains("     ⎘ before: 2-1.png   ⎘ 2-2.png"),
            "{text}"
        );
        assert!(!text.contains('✓'), "{text}");
    }

    #[test]
    fn work_with_none_says_so_and_an_older_daemons_says_nothing() {
        assert_eq!(drawn(vec![], vec![], true), ["", " Steps: none reported"]);
        let mut item = crate::backlog::tests::item(1, 1);
        item.sessions = vec![3];
        assert!(lines(&item, false, None, 0, &crate::theme::DRACULA).is_empty());
    }
}
