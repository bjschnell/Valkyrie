//! Jobs agents proposed (backlog #522), in Needs you: a row each, and the
//! preview beside it showing the whole spec, or for a change only what it
//! changes, before → after. What hands the run more than it gets by default (a
//! bypassed permission, allowed tools, an env file, a program to run) is marked
//! ⚠. An env file shows as its path; nothing here reads it. `a` approves, `d`
//! rejects, ↩ opens it in the Jobs dialog to change before approving.

use crate::theme::Theme;
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use valkyrie_proto::JobProposal;
use valkyrie_proto::job::{spec, spec_diff};

/// The row's name and text: `job proposed`, then `mail · claude in api`.
pub(crate) fn row_text(p: &JobProposal) -> (String, String) {
    let name = if p.was.is_some() {
        "job change"
    } else {
        "job proposed"
    };
    let from = match &p.session_name {
        Some(s) => format!("{} in {s}", p.by),
        None => p.by.clone(),
    };
    (name.to_owned(), format!("{} · {from}", p.job.name))
}

/// The preview's title: what it is, and whose.
pub(crate) fn title(p: &JobProposal) -> String {
    let what = if p.was.is_some() {
        format!("Change to {}", p.job.name)
    } else {
        format!("New job {}", p.job.name)
    };
    let from = match &p.session_name {
        Some(s) => format!("{} in {s}", p.by),
        None => p.by.clone(),
    };
    format!("{what} · from {from}")
}

/// The spec, a line a field; for a change, each changed field before → after.
pub(crate) fn lines(p: &JobProposal, t: &Theme) -> Vec<Line<'static>> {
    let mark = |flag: bool| -> Span<'static> {
        if flag {
            "⚠ ".fg(t.needs)
        } else {
            "  ".into()
        }
    };
    let label = |l: &str| format!("{l:<11}").fg(t.muted);
    let mut out: Vec<Line> = match &p.was {
        Some(was) => {
            let changed = spec_diff(was, &p.job);
            let mut out: Vec<Line> = changed
                .into_iter()
                .map(|(l, before, after, flag)| {
                    let shown = |v: String| if v.is_empty() { "-".to_owned() } else { v };
                    Line::from(vec![
                        mark(flag),
                        label(l),
                        shown(before).fg(t.muted).crossed_out(),
                        " → ".fg(t.muted),
                        shown(after).fg(t.fg),
                    ])
                })
                .collect();
            // The rest, unchanged, for the whole picture.
            let same: Vec<_> = spec(&p.job)
                .into_iter()
                .filter(|f| spec(was).contains(f))
                .collect();
            if !same.is_empty() {
                out.push(Line::default());
                out.push("Unchanged".fg(t.muted).into());
                out.extend(same.into_iter().map(|f| {
                    Line::from(vec![
                        mark(f.flag),
                        label(f.label),
                        f.value.fg(t.secondary()),
                    ])
                }));
            }
            out
        }
        None => spec(&p.job)
            .into_iter()
            .map(|f| Line::from(vec![mark(f.flag), label(f.label), f.value.fg(t.fg)]))
            .collect(),
    };
    out.push(Line::default());
    out.push(
        "It runs only once you approve it. An env file is named here, never read."
            .fg(t.muted)
            .into(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use valkyrie_proto::{Job, JobEnv, JobRun, PushPolicy};

    fn job(script: &str) -> Job {
        Job {
            name: "backup".into(),
            cron: "@daily".into(),
            folder: "/h".into(),
            profile: None,
            push: PushPolicy::OnFailure,
            timeout_secs: None,
            paused: false,
            quiet: false,
            reports: None,
            run: JobRun::Command {
                argv: vec!["sh".into(), "-c".into(), script.into()],
                env: JobEnv::File("/h/.config/valk/b2.env".into()),
            },
        }
    }

    fn text(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn a_new_job_shows_every_field_and_a_change_what_it_changes() {
        let t = crate::theme::DRACULA;
        let mut p = JobProposal {
            id: 1,
            job: job("restic backup"),
            was: None,
            by: "claude".into(),
            session: None,
            session_name: Some("assistant".into()),
            made_ms: 0,
        };
        assert_eq!(
            row_text(&p),
            ("job proposed".into(), "backup · claude in assistant".into())
        );
        let shown = text(&lines(&p, &t));
        assert!(
            shown.contains(&"⚠ command    sh -c 'restic backup'".to_owned()),
            "{shown:?}"
        );
        assert!(shown.contains(&"⚠ env        /h/.config/valk/b2.env".to_owned()));
        assert!(shown.contains(&"  cron       @daily".to_owned()));

        p.was = Some(Box::new(job("restic backup")));
        p.job = job("restic backup --verbose");
        let shown = text(&lines(&p, &t));
        assert_eq!(
            shown[0],
            "⚠ command    sh -c 'restic backup' → sh -c 'restic backup --verbose'"
        );
        assert_eq!(shown[2], "Unchanged");
        assert!(!shown[3..].iter().any(|l| l.contains("command")));
    }
}
