//! The supervisor page (backlog #180): `s` on the home screen. What the
//! supervisor waits on you for, each with its keys, and what it did: the steps
//! you answered and the ones policies took without asking. Opened on purpose
//! and closed again, never a pane that stays up.

use crate::keysheet::Keys;
use crate::search::{Search, Searched};
use crate::theme::Theme;
use crate::{fit, next_key};
use ratatui::style::{self, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Clear, Paragraph};
use std::path::PathBuf;
use valkyrie_proto::PrState;
use valkyrie_proto::supervisor::Watch;
use valkyrie_proto::{
    Decision, DecisionKind, DecisionStatus, LaunchOffer, QueueItem, SessionId, Step, StepAction,
    SupervisorEntry,
};

/// Something the supervisor waits on you for.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Wait {
    /// A flagged session's pull request, and the step offered on it.
    Flag {
        session: SessionId,
        name: String,
        reason: String,
        seq: u64,
        step: Step,
    },
    /// A ready item it offers to start.
    Launch(LaunchOffer),
    /// A step policy it learned from your answers, to accept or reject.
    Policy(Decision),
}

/// Everything waiting on you, in the order the page lists it: flags first, since
/// a red or conflicting PR is the most urgent, then ready items and policies.
pub(crate) fn waiting(
    queue: &[QueueItem],
    launches: &[LaunchOffer],
    proposals: &[Decision],
) -> Vec<Wait> {
    let flags = queue.iter().filter_map(|q| {
        let flag = q.flag.as_ref()?;
        Some(Wait::Flag {
            session: q.session,
            name: q.name.clone(),
            reason: flag.reason.clone(),
            seq: flag.seq,
            step: flag.step.clone()?,
        })
    });
    let launches = launches.iter().cloned().map(Wait::Launch);
    let policies = proposals
        .iter()
        .filter(|d| d.kind == DecisionKind::Policy && d.status == DecisionStatus::Proposed)
        .cloned()
        .map(Wait::Policy);
    flags.chain(launches).chain(policies).collect()
}

/// What a key on the page asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Do {
    Close,
    TakeStep {
        session: SessionId,
        seq: u64,
        action: StepAction,
    },
    AnswerLaunch {
        project: PathBuf,
        id: u64,
        launch: bool,
    },
    /// Accept or reject a proposed policy.
    Review {
        project: PathBuf,
        id: u32,
        seen: u64,
        accept: bool,
    },
    Say(String),
    /// Open the orchestrator, starting it if none runs.
    OpenSession,
}

/// The open page: the log as the daemon last said it, and which waiting row the
/// cursor is on.
#[derive(Debug, Default)]
pub(crate) struct Page {
    log: Option<(Vec<SupervisorEntry>, bool)>,
    failed: Option<String>,
    /// The pull requests it watches, as the poll last read them (backlog #181).
    watch: Option<Result<Watch, String>>,
    cursor: usize,
    /// Item id to the number its repository calls it, for the watched PRs' lines.
    pub(crate) numbers: std::collections::HashMap<u32, u32>,
    /// `/`: what waits, and what it did, that says every word typed.
    pub(crate) search: Search,
}

impl Page {
    /// What waits on you, as far as `/` leaves it.
    fn shown<'a>(&self, waits: &'a [Wait]) -> Vec<&'a Wait> {
        waits
            .iter()
            .filter(|w| {
                let (tag, what, _) = describe(w);
                self.search.matches(&format!("{tag} {what}"))
            })
            .collect()
    }

    pub(crate) fn watched(&mut self, got: Result<Watch, String>) {
        let got = got.map(Watch::own);
        self.watch = Some(got);
    }

    pub(crate) fn loaded(&mut self, got: Result<(Vec<SupervisorEntry>, bool), String>) {
        match got {
            Ok(log) => {
                self.log = Some(log);
                self.failed = None;
            }
            Err(e) => self.failed = Some(e),
        }
    }

    /// Keys while the page is open: ↑/↓ (j/k) pick what waits; `a` (or ↩) takes
    /// what's offered, `o` the other step, `d` leaves or rejects it; `c` opens the orchestrator, starting it if none
    /// runs; Esc or `q` closes. The list stays live (`App::reload_page`).
    pub(crate) fn keys(&mut self, mut bytes: &[u8], waits: &[Wait]) -> Vec<Do> {
        let mut out = Vec::new();
        while !bytes.is_empty() {
            let key = next_key(bytes);
            let whole = key.len() == bytes.len();
            bytes = &bytes[key.len()..];
            match self.search.key(key, whole) {
                Searched::No => {}
                Searched::Kept => continue,
                Searched::Changed => {
                    self.cursor = 0;
                    continue;
                }
            }
            let shown = self.shown(waits);
            let n = shown.len();
            self.cursor = self.cursor.min(n.saturating_sub(1));
            let here = shown.get(self.cursor).copied();
            match key {
                b"k" | b"\x1b[A" | b"\x1bOA" => self.cursor = self.cursor.saturating_sub(1),
                b"j" | b"\x1b[B" | b"\x1bOB" => {
                    self.cursor = (self.cursor + 1).min(n.saturating_sub(1))
                }
                b"a" | b"\r" | b"\n" => out.extend(here.map(|w| take(w, true))),
                b"d" => out.extend(here.map(|w| take(w, false))),
                b"o" => match here {
                    Some(Wait::Flag {
                        session,
                        seq,
                        step: Step { alt: Some(alt), .. },
                        ..
                    }) => out.push(Do::TakeStep {
                        session: *session,
                        seq: *seq,
                        action: *alt,
                    }),
                    Some(_) => out.push(Do::Say("no other step offered there".into())),
                    None => {}
                },
                b"c" => out.push(Do::OpenSession),
                b"\x1b" if whole => out.push(Do::Close),
                b"q" | [0x03] => out.push(Do::Close),
                _ => {}
            }
        }
        out
    }

    pub(crate) fn draw(&self, frame: &mut ratatui::Frame, waits: &[Wait], now_ms: u64, t: &Theme) {
        let area = frame.area();
        let rect = crate::section_rect(area);
        frame.render_widget(Clear, rect);
        let inner = rect.width.saturating_sub(4) as usize;
        let waits = self.shown(waits);
        let cursor = self.cursor.min(waits.len().saturating_sub(1));

        let mut lines: Vec<Line> = vec![match self.search.shown() {
            true => self.search.line(t),
            false => Line::default(),
        }];
        lines.push(Line::from(vec![
            " Waiting on you ".fg(t.dim()).bold(),
            format!("· {}", waits.len()).fg(t.muted),
        ]));
        if waits.is_empty() {
            lines.push(
                "   Nothing: no flag, ready item or policy waits."
                    .fg(t.muted)
                    .into(),
            );
        }
        let mut at_cursor = 0;
        for (i, w) in waits.iter().copied().enumerate() {
            let here = i == cursor;
            if here {
                at_cursor = lines.len();
            }
            let (tag, what, keys) = describe(w);
            let mark = if here { "▌".fg(t.accent) } else { " ".into() };
            let room = inner.saturating_sub(8 + keys.chars().count() + 6);
            let mut line = Line::from(vec![
                mark,
                // One width for every tag, so the titles line up.
                format!(" {tag:^6} ").fg(t.accent).bold(),
                " ".into(),
                fit(&what, room).fg(t.fg),
                format!("  {keys}").fg(t.accent),
            ]);
            if here {
                line = line.style(style::Style::new().bg(t.selection));
            }
            lines.push(line);
        }
        lines.push(Line::default());
        lines.extend(watch_lines(
            self.watch.as_ref(),
            &self.numbers,
            inner,
            now_ms / 1000,
            t,
        ));
        lines.push(Line::default());
        let on = self.log.as_ref().is_none_or(|(_, on)| *on);
        lines.push(Line::from(vec![
            " What it did ".fg(t.dim()).bold(),
            if on {
                "· last 90 days".fg(t.muted)
            } else {
                "· the supervisor is off: `valk supervise on`".fg(t.dim())
            },
        ]));
        match (&self.log, &self.failed) {
            (_, Some(e)) => lines.push(
                format!(
                    "   Couldn't load it: {} · trying again",
                    fit(e, inner.saturating_sub(36))
                )
                .fg(t.blocked)
                .into(),
            ),
            (None, None) => lines.push("   Loading…".fg(t.muted).into()),
            (Some((entries, _)), None) if entries.is_empty() => {
                lines.push("   Nothing yet.".fg(t.muted).into())
            }
            (Some((entries, _)), None) => {
                for e in entries.iter().filter(|e| {
                    self.search
                        .matches(&format!("{} {}", e.said, e.project.display()))
                }) {
                    let when = crate::age(e.at * 1000, now_ms);
                    let repo = e
                        .project
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let head = format!("   {when:>4}  ");
                    let room = inner.saturating_sub(head.len() + repo.len() + 3);
                    let color = if e.policy.is_some() { t.accent } else { t.fg };
                    lines.push(Line::from(vec![
                        head.fg(t.muted),
                        fit(&e.said, room).fg(color),
                        format!("  {repo}").fg(t.muted),
                    ]));
                }
            }
        }
        // Keep the waiting row under the cursor in view; the log scrolls under it.
        let room = crate::section_room(rect, t);
        let skip = (at_cursor + 1).saturating_sub(room);
        let lines: Vec<Line> = lines.into_iter().skip(skip).collect();

        let keys = if self.search.typing {
            self.search.shown_keys()
        } else {
            Keys::page("On what it offers")
                .key("a", "take")
                .key("o", "other step")
                .key("d", "leave")
                .group("On Supervisor")
                .key("c", "orchestrator")
                .key("/", "search")
                .moves()
                .key("esc", "close")
                .key(",", "settings")
        };
        let block = crate::section_block(t)
            .title(" Supervisor ".fg(t.fg).bold())
            .title_bottom(crate::keysheet::footer(&keys, rect, t).left_aligned());
        frame.render_widget(Paragraph::new(lines).block(block), rect);
    }
}

/// The "Pull requests" section: each open PR the poll read, in the order to merge
/// them, its state and why, whom it collides with, and when the poll reads them
/// next.
fn watch_lines(
    watch: Option<&Result<Watch, String>>,
    numbers: &std::collections::HashMap<u32, u32>,
    inner: usize,
    now: u64,
    t: &Theme,
) -> Vec<Line<'static>> {
    let ago = |at: u64| crate::age(at * 1000, now * 1000);
    let mut lines = Vec::new();
    let (head, note) = match watch {
        // They're read all the same, for the lists of them (backlog #800).
        Some(Ok(w)) if !w.on => (" Pull requests ", "· off: it takes no steps".to_owned()),
        Some(Ok(w)) => (
            " Pull requests ",
            match (w.polled_at, w.next_at) {
                (Some(at), Some(next)) if next > now => format!(
                    "· {} PRs, read {} ago, next in {}",
                    w.prs.len(),
                    ago(at),
                    crate::age(now * 1000, next * 1000)
                ),
                (Some(at), _) => format!("· {} PRs, read {} ago", w.prs.len(), ago(at)),
                (None, _) => "· the poll hasn't run yet".to_owned(),
            },
        ),
        _ => (" Pull requests ", String::new()),
    };
    lines.push(Line::from(vec![head.fg(t.dim()).bold(), note.fg(t.muted)]));
    match watch {
        None => lines.push("   Loading…".fg(t.muted).into()),
        Some(Err(e)) => lines.push(
            format!(
                "   Couldn't load it: {} · trying again",
                fit(e, inner.saturating_sub(36))
            )
            .fg(t.blocked)
            .into(),
        ),
        Some(Ok(w)) if w.prs.is_empty() && w.on => {
            lines.push("   No open pull request of yours.".fg(t.muted).into())
        }
        Some(Ok(w)) => {
            for pr in &w.prs {
                let color = match pr.state {
                    // State colors, as Backlog's Pull requests tab has them
                    // (rule 4): red and conflicting are stuck, not asks.
                    PrState::Red | PrState::Conflicting => t.blocked,
                    PrState::Green => t.done,
                    PrState::Pending => t.working,
                    PrState::Unknown => t.muted,
                };
                let whose = match (pr.item, &pr.branch) {
                    (Some(i), _) => format!("#{}", numbers.get(&i).copied().unwrap_or(i)),
                    (None, Some(b)) => b.clone(),
                    (None, None) => String::new(),
                };
                // Its place in the order to merge its repository's PRs (backlog #215).
                let place = pr.order.map_or("   ".to_owned(), |n| format!("{n:>2}."));
                let state = format!(" {:<11} ", pr.state.label());
                let room = inner.saturating_sub(state.len() + whose.len() + 11);
                lines.push(Line::from(vec![
                    "   ".into(),
                    place.fg(t.muted),
                    state.fg(color).bold(),
                    fit(&pr.detail, room).fg(t.fg),
                    format!("  {whose}").fg(t.muted),
                ]));
                let progress = pr.progress(|at| crate::age(at * 1000, now * 1000));
                for more in progress.iter().chain(&pr.merge_note) {
                    lines.push(Line::from(vec![
                        " ".repeat(19).into(),
                        fit(more, inner.saturating_sub(21)).fg(t.muted),
                    ]));
                }
            }
        }
    }
    lines
}

/// What `a` (`yes`) or `d` does on `w`.
fn take(w: &Wait, yes: bool) -> Do {
    match w {
        Wait::Flag {
            session, seq, step, ..
        } => Do::TakeStep {
            session: *session,
            seq: *seq,
            action: if yes { step.action } else { StepAction::Leave },
        },
        Wait::Launch(o) => Do::AnswerLaunch {
            project: o.project.clone(),
            id: o.id,
            launch: yes,
        },
        Wait::Policy(d) => Do::Review {
            project: d.project.clone(),
            id: d.id,
            seen: d.updated,
            accept: yes,
        },
    }
}

/// A waiting row's tag, one line on it, and its keys.
fn describe(w: &Wait) -> (&'static str, String, String) {
    match w {
        Wait::Flag {
            name, reason, step, ..
        } => {
            let does = match step.held {
                Some(_) => format!("{} anyway", step.action.label()),
                None => step.action.label().to_owned(),
            };
            (
                "PR",
                match &step.held {
                    Some(h) => format!("{name}: {reason} · {}", crate::held_line(h)),
                    None => format!("{name}: {reason}"),
                },
                match step.alt {
                    Some(alt) => format!("a {does} · o {} · d leave", alt.label()),
                    None => format!("a {does} · d leave"),
                },
            )
        }
        // Held for the quota (backlog #306): that's why it hasn't started.
        Wait::Launch(o) => match &o.held {
            Some(h) => (
                "held",
                // Until when first: the keys leave little room for the rest.
                match crate::held_until(h) {
                    Some(at) => format!("#{} {} (until {at}: {})", o.number, o.title, h.why),
                    None => format!("#{} {} ({})", o.number, o.title, h.why),
                },
                "a start anyway · d leave".into(),
            ),
            None => (
                "ready",
                format!("#{} {} ({})", o.number, o.title, o.why),
                "a start · d leave".into(),
            ),
        },
        Wait::Policy(d) => (
            "policy",
            format!("#{} {}", d.id, d.title),
            "a accept · d reject".into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch() -> LaunchOffer {
        serde_json::from_value(serde_json::json!({
            "id": 5, "project": "/r/app", "item": 45, "title": "fix it",
            "why": "its blockers shipped", "agent": "claude", "made": 0
        }))
        .unwrap()
    }

    fn policy(status: DecisionStatus, kind: DecisionKind) -> Decision {
        let mut d: Decision = serde_json::from_value(serde_json::json!({
            "id": 12, "project": "/r/app", "title": "merge-base on conflicting",
            "body": "", "kind": "policy", "status": "proposed", "created": 0, "updated": 3
        }))
        .unwrap();
        d.status = status;
        d.kind = kind;
        d
    }

    #[test]
    fn waiting_lists_ready_items_and_only_proposed_policies() {
        let waits = waiting(
            &[],
            &[launch()],
            &[
                policy(DecisionStatus::Proposed, DecisionKind::Policy),
                policy(DecisionStatus::Active, DecisionKind::Policy),
                policy(DecisionStatus::Proposed, DecisionKind::Gotcha),
            ],
        );
        assert_eq!(waits.len(), 2);
        assert!(matches!(waits[0], Wait::Launch(_)));
        assert!(matches!(&waits[1], Wait::Policy(d) if d.id == 12));
    }

    #[test]
    fn what_the_quota_holds_says_so_and_starts_anyway() {
        let held = valkyrie_proto::QuotaHeld {
            why: "the week's quota is at 100%".into(),
            resets_at: None,
        };
        let mut offer = launch();
        offer.held = Some(held.clone());
        assert_eq!(
            describe(&Wait::Launch(offer)),
            (
                "held",
                "#0 fix it (the week's quota is at 100%)".into(),
                "a start anyway · d leave".into()
            )
        );
        let (_, what, keys) = describe(&Wait::Flag {
            session: 4,
            name: "app".into(),
            reason: "CI red".into(),
            seq: 7,
            step: Step {
                action: StepAction::CiFix,
                why: "looks real".into(),
                alt: Some(StepAction::Rerun),
                held: Some(held),
            },
        });
        assert_eq!(what, "app: CI red · held: the week's quota is at 100%");
        assert_eq!(
            keys,
            "a ask its agent to fix CI anyway · o rerun failed jobs · d leave"
        );
    }

    #[test]
    fn c_opens_the_orchestrator_even_with_nothing_waiting() {
        let mut page = Page::default();
        assert_eq!(page.keys(b"c", &[]), vec![Do::OpenSession]);
    }

    #[test]
    fn keys_take_leave_and_open_what_waits() {
        let flag = Wait::Flag {
            session: 4,
            name: "app".into(),
            reason: "PR #98 conflicts with main".into(),
            seq: 7,
            step: Step {
                action: StepAction::MergeBase,
                why: "conflicting".into(),
                alt: None,
                held: None,
            },
        };
        let waits = [
            flag,
            Wait::Launch(launch()),
            Wait::Policy(policy(DecisionStatus::Proposed, DecisionKind::Policy)),
        ];
        let mut page = Page::default();
        assert_eq!(
            page.keys(b"a", &waits),
            [Do::TakeStep {
                session: 4,
                seq: 7,
                action: StepAction::MergeBase
            }]
        );
        assert!(matches!(&page.keys(b"o", &waits)[..], [Do::Say(_)]));
        assert_eq!(
            page.keys(b"d", &waits),
            [Do::TakeStep {
                session: 4,
                seq: 7,
                action: StepAction::Leave
            }]
        );
        assert_eq!(
            page.keys(b"jd", &waits),
            [Do::AnswerLaunch {
                project: "/r/app".into(),
                id: 5,
                launch: false
            }]
        );
        assert_eq!(
            page.keys(b"ja", &waits),
            [Do::Review {
                project: "/r/app".into(),
                id: 12,
                seen: 3,
                accept: true
            }]
        );
        // Past the end stays on the last; Esc closes.
        assert!(page.keys(b"jjj", &waits).is_empty());
        assert_eq!(page.keys(b"\x1b", &waits), [Do::Close]);
    }

    #[test]
    fn a_watched_pr_says_its_items_repository_number() {
        let pr: valkyrie_proto::WatchedPr = serde_json::from_value(serde_json::json!({
            "url": "u", "project": "/r/app", "item": 231, "state": "red",
            "detail": "CI red on PR #101: lint", "read_at": 880
        }))
        .unwrap();
        let watch = Ok(Watch {
            prs: vec![pr],
            polled_at: Some(880),
            next_at: None,
            on: true,
        });
        let numbers = std::collections::HashMap::from([(231, 7)]);
        let text = watch_lines(Some(&watch), &numbers, 80, 1_000, &crate::theme::VALKYRIE)
            .iter()
            .map(|l| l.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("#7"), "{text}");
        assert!(!text.contains("#231"), "{text}");
        // Red is stuck's color, not an ask's (rule 4).
        let t = &crate::theme::VALKYRIE;
        let lines = watch_lines(Some(&watch), &numbers, 80, 1_000, t);
        let state = lines
            .iter()
            .flat_map(|l| &l.spans)
            .find(|s| s.content.contains("red"))
            .expect("the red PR's state");
        assert_eq!(state.style.fg, Some(t.blocked));
    }

    #[test]
    fn watching_says_each_pr_and_when_it_reads_them_next() {
        let text = |w: Option<&Result<Watch, String>>| {
            watch_lines(w, &Default::default(), 80, 1_000, &crate::theme::VALKYRIE)
                .iter()
                .map(|l| l.to_string())
                .collect::<Vec<_>>()
        };
        let pr: valkyrie_proto::WatchedPr = serde_json::from_value(serde_json::json!({
            "url": "u", "project": "/r/app", "item": 12, "state": "red",
            "detail": "CI red on PR #101: lint", "read_at": 880
        }))
        .unwrap();
        let ordered: valkyrie_proto::WatchedPr = serde_json::from_value(serde_json::json!({
            "url": "v", "project": "/r/app", "item": 13, "state": "green",
            "detail": "checks passed, merges cleanly", "read_at": 880, "order": 1,
            "merge_note": "merge before #101: conflicts on src/a.rs"
        }))
        .unwrap();
        let both = Ok(Watch {
            prs: vec![ordered, pr.clone()],
            polled_at: Some(880),
            next_at: Some(1_180),
            on: true,
        });
        let lines = text(Some(&both));
        assert!(lines[1].contains(" 1. green"), "{lines:?}");
        assert!(lines[2].contains("merge before #101: conflicts on src/a.rs"));
        assert!(lines[3].contains("red") && !lines[3].contains("1."));
        let w = Ok(Watch {
            prs: vec![pr],
            polled_at: Some(880),
            next_at: Some(1_180),
            on: true,
        });
        let lines = text(Some(&w));
        assert!(
            lines[0].contains("1 PRs, read 2m ago, next in 3m"),
            "{lines:?}"
        );
        assert!(lines[1].contains("red") && lines[1].contains("lint") && lines[1].contains("#12"));
        let off = Ok(Watch::default());
        assert!(text(Some(&off))[0].contains("off"));
        assert!(text(None)[1].contains("Loading"));
    }
}
