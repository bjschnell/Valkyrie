//! The proof for each "Done when" line of a pull request's item, in the review run
//! (backlog #736): a line each over the diff, and all of it in the diff's place. What
//! each says is `PrProof`'s, as in the web app (web/src/components/CheckProof.tsx).

use crate::picture_view::{Kept, title};
use crate::theme::Theme;
use crate::{age, comments, fit, prs};
use ratatui::layout::Rect;
use ratatui::style::{Color, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use valkyrie_proto::{CheckProof, CheckState, PrProof, StepProof, WorkStep};

fn mark(state: CheckState, t: &Theme) -> (&'static str, Color) {
    match state {
        CheckState::Holds => ("✓", t.done),
        CheckState::Failed => ("✗", t.blocked),
        CheckState::Stale => ("!", t.needs),
        CheckState::Reported => ("·", t.muted),
        CheckState::None => ("○", t.muted),
    }
}

/// How its check, then its proof, are colored.
fn colors(state: CheckState, t: &Theme) -> (Color, Color) {
    match state {
        CheckState::None => (t.muted, t.muted),
        CheckState::Stale => (t.fg, t.needs),
        _ => (t.fg, t.dim()),
    }
}

/// Without what a terminal would act on, on one row.
fn clean(text: &str) -> String {
    valkyrie_context::shown(text, false).replace('\n', " ")
}

/// `whole` says which commit; a narrow list leaves that to the proof view.
fn heading(proof: &PrProof, whole: bool, t: &Theme) -> Vec<Span<'static>> {
    let (n, of) = (proof.holding(), proof.checks.len());
    let says = match (&proof.error, whole) {
        (Some(e), _) => format!(" · couldn't read the proof: {}", clean(e)).fg(t.needs),
        (None, true) => format!(" · {n} of {of} passed on the latest commit").fg(t.muted),
        (None, false) => format!(" · {n} of {of} passed").fg(t.muted),
    };
    vec!["Done when".fg(t.muted).bold(), says]
}

fn failed(checks: &[CheckProof]) -> usize {
    let failed = |c: &&CheckProof| c.state == CheckState::Failed;
    checks.iter().filter(failed).count()
}

/// Said while a change to the item's intent waits (backlog #746), as in the web app.
const CHANGE_WAITS: &str = "A change to its intent waits on you. Merging ships it without that.";

/// The lines over the diff, in at most `room` rows (never fewer than the heading): the
/// ones that don't fit are counted, with how many of them failed.
pub(crate) fn list(proof: &PrProof, width: u16, room: u16, t: &Theme) -> Vec<Line<'static>> {
    let (width, room) = (width as usize, (room as usize).max(1));
    // Over the lines, which give up a row for it; on one row, `p` has it.
    let waits = proof.change_waits && room > 2;
    let room = room - usize::from(waits);
    let opens = |what: &'static str| [" · ".fg(t.muted), "p".fg(t.accent), what.fg(t.muted)];
    let checks = &proof.checks;
    let fits = match room - 1 {
        rows if checks.len() <= rows => checks.len(),
        rows => rows.saturating_sub(1),
    };
    let left = failed(&checks[fits..]);
    let mut tail = Vec::new();
    if room == 1 && left > 0 {
        tail.push(format!(" · {left} failed").fg(t.blocked));
    }
    if proof.error.is_none() {
        tail.extend(opens(" shows the proof"));
    }
    let wide = |spans: &[Span]| spans.iter().map(Span::width).sum::<usize>();
    let mut head = heading(proof, true, t);
    if wide(&head) + wide(&tail) > width {
        head = heading(proof, false, t);
    }
    head.extend(tail);
    let mut out = vec![Line::from(head)];
    if waits {
        out.push(Line::from(
            format!(" {}", fit(CHANGE_WAITS, width.saturating_sub(1))).fg(t.needs),
        ));
    }
    for c in &checks[..fits] {
        let (sign, color) = mark(c.state, t);
        let (check, says) = colors(c.state, t);
        // The short of it: `p` has the commits.
        let short = c.says.split(" (").next().unwrap_or_default();
        let short = short.trim_end_matches(", not run by Valkyrie");
        let words = width.saturating_sub(3);
        let text = clean(&c.check);
        let text = fit(
            &text,
            words
                .saturating_sub(short.chars().count() + 2)
                .max(words / 2),
        );
        let rest = words.saturating_sub(text.chars().count() + 2);
        out.push(Line::from(vec![
            format!(" {sign} ").fg(color),
            text.fg(check),
            format!("  {}", fit(short, rest)).fg(says),
        ]));
    }
    if fits < checks.len() && room > 1 {
        let of_them = match left {
            0 => String::new(),
            n => format!(", {n} of them failed"),
        };
        let more = format!("   and {} more{of_them}", checks.len() - fits);
        let mut row = vec![more.fg(t.muted)];
        row.extend(opens(" shows them"));
        out.push(Line::from(row));
    }
    out
}

/// What to say of a picture this terminal can't draw.
pub(crate) fn elsewhere(url: &str) -> String {
    format!(
        "this terminal can't draw pictures: see it in the web app, on Home under \"merge {}\"",
        prs::number(url)
    )
}

/// All of it, in the diff's place: j/k pick a run or a picture (or scroll to the next
/// one), ↩ opens it.
#[derive(Debug, Default)]
pub(crate) struct View {
    /// The one picked, of `targets`.
    at: usize,
    /// The runs whose output is on show.
    open: BTreeSet<usize>,
    top: Cell<usize>,
    /// Scroll to the picked one, and its output, when next drawn.
    reveal: Cell<bool>,
    /// As last drawn: every row and those that fit, and the rows each target is on.
    rows: Cell<(usize, usize)>,
    on: RefCell<Vec<(usize, usize)>>,
}

/// The steps shown under each check, then under none.
fn shown(proof: &PrProof) -> impl Iterator<Item = &WorkStep> {
    let ids = proof.checks.iter().flat_map(|c| &c.steps);
    ids.chain(&proof.loose).filter_map(|id| proof.step(*id))
}

/// What can be picked, in the order it's drawn.
fn targets(proof: &PrProof) -> Vec<&StepProof> {
    let picks = |p: &&StepProof| matches!(p, StepProof::Run { .. } | StepProof::Image { .. });
    shown(proof)
        .flat_map(|s| s.proof.iter().filter(picks))
        .collect()
}

impl View {
    /// A key of the view's own; the picture to open, if it's that.
    pub(crate) fn key(&mut self, key: &[u8], proof: &PrProof) -> Option<Kept> {
        let page = self.rows.get().1.max(1) as isize;
        match key {
            b"j" | b"\x1b[B" | b"\x1bOB" => self.step(1, targets(proof).len()),
            b"k" | b"\x1b[A" | b"\x1bOA" => self.step(-1, targets(proof).len()),
            b" " | b"\x1b[6~" => self.scroll(page),
            b"b" | b"\x1b[5~" => self.scroll(-page),
            b"g" => {
                self.at = 0;
                self.scroll(isize::MIN / 2);
            }
            b"G" => {
                self.at = targets(proof).len().saturating_sub(1);
                self.scroll(isize::MAX / 2);
            }
            b"\r" | b"\n" => match targets(proof).get(self.at)? {
                StepProof::Image { name, label } => {
                    return Some(Kept {
                        item: proof.item,
                        name: name.clone(),
                        title: title(label),
                    });
                }
                _ => {
                    if !self.open.remove(&self.at) {
                        self.open.insert(self.at);
                    }
                    self.reveal.set(true);
                }
            },
            _ => {}
        }
        None
    }

    /// Picks the next one that way if it's on the screen, else moves a row towards it.
    fn step(&mut self, by: isize, count: usize) {
        let to = self.at.checked_add_signed(by).filter(|n| *n < count);
        match to {
            Some(to) if self.sees(to) => {
                self.at = to;
                self.reveal.set(true);
            }
            _ => self.scroll(by),
        }
    }

    fn sees(&self, n: usize) -> bool {
        let (top, fits) = (self.top.get(), self.rows.get().1);
        match self.on.borrow().get(n) {
            Some((row, _)) => (top..top + fits).contains(row),
            None => true,
        }
    }

    /// Scrolls. If the picked one went out of sight, picks the first one in it, or in
    /// the middle of a long output the run that printed it.
    fn scroll(&mut self, by: isize) {
        let (rows, fits) = self.rows.get();
        let top = self.top.get().saturating_add_signed(by);
        self.top.set(top.min(rows.saturating_sub(fits)));
        self.reveal.set(false);
        if !self.sees(self.at) {
            let (top, on) = (self.top.get(), self.on.borrow());
            let above = || on.iter().rposition(|(row, _)| *row < top);
            if let Some(n) = (0..on.len()).find(|n| self.sees(*n)).or_else(above) {
                self.at = n;
            }
        }
    }

    /// What `↩` does now, for the keys popup.
    pub(crate) fn hint(&self, proof: &PrProof) -> Option<&'static str> {
        Some(match targets(proof).get(self.at)? {
            StepProof::Image { .. } => "open",
            _ if self.open.contains(&self.at) => "close",
            _ => "output",
        })
    }

    pub(crate) fn draw(
        &self,
        frame: &mut ratatui::Frame,
        area: Rect,
        proof: &PrProof,
        now: u64,
        t: &Theme,
    ) {
        frame.render_widget(Clear, area);
        let (rows, on) = self.lines(proof, area.width as usize, now, t);
        let fits = area.height as usize;
        let mut top = self.top.get().min(rows.len().saturating_sub(fits));
        if self.reveal.take()
            && let Some(&(from, to)) = on.get(self.at)
        {
            top = top.max((to + 1).saturating_sub(fits)).min(from);
        }
        self.top.set(top);
        self.rows.set((rows.len(), fits));
        self.on.replace(on);
        let rows: Vec<Line> = rows.into_iter().skip(top).take(fits).collect();
        frame.render_widget(Paragraph::new(rows), area);
    }

    /// Every row, and the first and last row of each target.
    #[allow(clippy::type_complexity)]
    fn lines(
        &self,
        proof: &PrProof,
        width: usize,
        now: u64,
        t: &Theme,
    ) -> (Vec<Line<'static>>, Vec<(usize, usize)>) {
        let mut out = match &proof.error {
            Some(e) => {
                let text = format!("Done when · couldn't read the proof: {}", clean(e));
                let rows = wrap(&text, width, 0).into_iter();
                rows.map(|r| Line::from(r.fg(t.needs))).collect()
            }
            None => vec![Line::from(heading(proof, true, t))],
        };
        if proof.unaccepted {
            out.push(Line::from("You haven't accepted these lines.".fg(t.muted)));
        }
        if proof.change_waits {
            let rows = wrap(CHANGE_WAITS, width, 0).into_iter();
            out.extend(rows.map(|r| Line::from(r.fg(t.needs))));
        }
        out.push(Line::default());
        let mut on = Vec::new();
        for c in &proof.checks {
            let (sign, color) = mark(c.state, t);
            let (check, says) = colors(c.state, t);
            for (i, row) in wrap(&clean(&c.check), width, 3).into_iter().enumerate() {
                let sign = if i == 0 { sign } else { " " };
                let row = row.fg(check);
                let row = match c.state {
                    CheckState::None => row,
                    _ => row.bold(),
                };
                out.push(Line::from(vec![format!(" {sign} ").fg(color), row]));
            }
            let mut steps = c.steps.iter().filter_map(|id| proof.step(*id));
            let first = steps.next();
            let about = first.map(|s| about(s, &c.says, now)).unwrap_or_default();
            told(&mut out, &c.says, says, &about, width, t);
            if let Some(s) = first {
                self.proof(&mut out, &mut on, s, width, t);
            }
            for s in steps {
                self.other(&mut out, &mut on, "also ", s, width, now, t);
            }
        }
        if !proof.loose.is_empty() {
            out.push(Line::default());
            let text = format!("Not tied to a line: {}", proof.loose_says);
            for row in wrap(&text, width, 1) {
                out.push(Line::from(format!(" {row}").fg(t.muted)));
            }
            for s in proof.loose.iter().filter_map(|id| proof.step(*id)) {
                self.other(&mut out, &mut on, "", s, width, now, t);
            }
        }
        (out, on)
    }

    #[allow(clippy::too_many_arguments)]
    fn other(
        &self,
        out: &mut Vec<Line<'static>>,
        on: &mut Vec<(usize, usize)>,
        lead: &str,
        s: &WorkStep,
        width: usize,
        now: u64,
        t: &Theme,
    ) {
        let says = format!("{lead}{}", valkyrie_proto::check_proof::what(s));
        told(out, &says, t.muted, &about(s, "", now), width, t);
        self.proof(out, on, s, width, t);
    }

    /// What shows a step, a row each, the picked one marked.
    fn proof(
        &self,
        out: &mut Vec<Line<'static>>,
        on: &mut Vec<(usize, usize)>,
        s: &WorkStep,
        width: usize,
        t: &Theme,
    ) {
        for p in &s.proof {
            let label = match p {
                StepProof::Run { command, exit, .. } => {
                    let ended = match exit {
                        Some(n) => format!("exited {n}"),
                        None => "stopped by a signal".into(),
                    };
                    format!("$ {}   {ended}", clean(command))
                }
                StepProof::Image { name, label } if label.is_empty() => format!("⎘ {name}"),
                StepProof::Image { name, label } => format!("⎘ {}: {name}", clean(label)),
                StepProof::Text { text } => {
                    output(out, text, 5, width, t.muted);
                    continue;
                }
                StepProof::Link { url } => {
                    output(out, url, 5, width, t.muted);
                    continue;
                }
                StepProof::Unknown => continue,
            };
            let picked = on.len() == self.at;
            let from = out.len();
            for (i, row) in pieces(&label, width.saturating_sub(5))
                .into_iter()
                .enumerate()
            {
                let lead = if picked && i == 0 { "   › " } else { "     " };
                let color = if picked { t.accent } else { t.muted };
                out.push(Line::from(format!("{lead}{row}").fg(color)));
            }
            if let StepProof::Run { output: text, .. } = p
                && self.open.contains(&on.len())
            {
                match text.trim().is_empty() {
                    true => output(out, "it printed nothing", 7, width, t.muted),
                    false => output(out, text, 7, width, t.fg),
                }
            }
            on.push((from, out.len() - 1));
        }
    }
}

/// Who did it, when and where: `said` already names an older commit.
fn about(s: &WorkStep, said: &str, now: u64) -> String {
    let who = if s.by == "human" { "you" } else { &s.by };
    let mut out = format!("{who} · {}", age(s.at * 1000, now));
    if let Some(c) = &s.commit {
        let c: String = c.chars().take(7).collect();
        if !said.contains(&c) {
            out += &format!(" · at {c}");
        }
    }
    if s.dirty && !said.contains("committed") {
        out += " · with uncommitted changes";
    }
    if !s.note.is_empty() {
        out += &format!(" · {}", clean(&s.note));
    }
    out
}

/// How it stands and, on the same row where it fits, who says so.
fn told(
    out: &mut Vec<Line<'static>>,
    says: &str,
    color: Color,
    about: &str,
    width: usize,
    t: &Theme,
) {
    let on_one = says.chars().count() + about.chars().count() + 7 <= width;
    if on_one && !about.is_empty() && !says.is_empty() {
        out.push(Line::from(vec![
            format!("     {says}").fg(color),
            format!("  {about}").fg(t.muted),
        ]));
        return;
    }
    for (text, color) in [(says, color), (about, t.muted)] {
        for row in wrap(text, width, 5) {
            out.push(Line::from(format!("     {row}").fg(color)));
        }
    }
}

/// `text` at spaces, in what `indent` leaves of `width`.
fn wrap(text: &str, width: usize, indent: usize) -> Vec<String> {
    comments::wrap(text, width.saturating_sub(indent).max(1))
}

/// `text` in pieces of at most `width` columns, all of it kept.
fn pieces(text: &str, width: usize) -> Vec<String> {
    crate::diff::wrap(text, width.max(1))
}

/// What a command printed, as it printed it.
fn output(out: &mut Vec<Line<'static>>, text: &str, indent: usize, width: usize, color: Color) {
    let lead = " ".repeat(indent);
    for line in text.trim_end().lines() {
        for row in pieces(&clean(line), width.saturating_sub(indent)) {
            out.push(Line::from(format!("{lead}{row}").fg(color)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review_run::{Do, Run};
    use ratatui::{Terminal, backend::TestBackend};
    use serde_json::{Value, json};
    use valkyrie_proto::PrReview;

    const URL: &str = "https://github.com/o/r/pull/41";
    const HEAD: &str = "9d03fa1cccc";

    fn step(id: u32, kind: &str, proof: Value) -> Value {
        json!({"id": id, "kind": kind, "by": "claude", "at": 1, "commit": HEAD, "proof": proof})
    }

    fn ran(id: u32, exit: i32, output: &str) -> Value {
        let run = json!([{"is": "run", "command": format!("cargo test t{id}"), "exit": exit,
            "output": output, "ms": 1}]);
        step(id, "tests", run)
    }

    fn check(text: &str, state: &str, says: &str, steps: &[u32]) -> Value {
        json!({"check": text, "state": state, "says": says, "steps": steps})
    }

    fn five() -> Value {
        let shots = json!([{"is": "image", "name": "4-1.png", "label": "before"},
            {"is": "image", "name": "4-2.png", "label": ""}]);
        json!({
            "item": 4,
            "checks": [
                check("it saves", "holds", "tests passed", &[1]),
                check("it says what's wrong", "failed", "tests failed, exited 101", &[2]),
                check("esc leaves", "stale",
                    "tests passed, on an older commit (41c9e02, the pull request is at 9d03fa1)", &[]),
                check("Save is on the right", "reported",
                    "2 images, reported, not run by Valkyrie", &[4]),
                check("keyboard alone", "none", "no proof", &[]),
            ],
            "loose": [5], "loose_says": "build passed",
            "steps": [ran(1, 0, "6 passed"), ran(2, 101, "one\u{1b}[31m failed\nassert"),
                step(4, "screenshots", shots),
                step(5, "build", json!([{"is": "run", "command": "cargo build", "exit": 0,
                    "output": "", "ms": 1}]))],
        })
    }

    fn run(proof: Option<Value>) -> Run {
        let files: Vec<Value> = (1..=9)
            .map(|n| {
                json!({"path": format!("src/f{n}.rs"), "from": null, "status": "modified",
                "added": 1, "removed": 0, "binary": false, "patch": "", "cut": false})
            })
            .collect();
        let mut review = json!({
            "url": URL, "title": "Settings can be saved",
            "watched": {"url": URL, "project": "/r", "branch": "feat/41", "state": "green",
                "detail": "checks passed", "read_at": 1, "order": 1},
            "handoff": {"done": "The settings page saves and reloads"},
            "session": 1, "files": files, "omitted": 0
        });
        if let Some(proof) = proof {
            review["proof"] = proof;
        }
        let mut run = Run::new(vec![URL.into(), "https://github.com/o/r/pull/42".into()]).unwrap();
        run.loaded(URL, Ok(serde_json::from_value::<PrReview>(review).unwrap()));
        run
    }

    fn drawn(run: &Run, (w, h): (u16, u16)) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        let t = &crate::theme::DRACULA;
        term.draw(|f| run.draw(f, f.area(), t)).unwrap();
        let cells = &term.backend().buffer().content;
        let row = |r: &[ratatui::buffer::Cell]| r.iter().map(|c| c.symbol()).collect::<String>();
        let bare = |r: String| r.trim_matches([' ', '│']).to_owned();
        cells.chunks(w as usize).map(|r| bare(row(r))).collect()
    }

    fn hints(run: &Run) -> String {
        run.shown_keys().said()
    }

    #[track_caller]
    fn has(rows: &[String], want: &str) -> usize {
        let at = rows.iter().position(|r| r.contains(want));
        at.unwrap_or_else(|| panic!("no {want:?} on:\n{}", rows.join("\n")))
    }

    #[test]
    fn each_line_is_over_the_diff() {
        let run = run(Some(five()));
        let rows = drawn(&run, (100, 30));
        let at = has(&rows, "Done when");
        assert_eq!(
            rows[at..at + 6],
            [
                "Done when · 1 of 5 passed on the latest commit · p shows the proof",
                "✓ it saves  tests passed",
                "✗ it says what's wrong  tests failed, exited 101",
                "! esc leaves  tests passed, on an older commit",
                "· Save is on the right  2 images, reported",
                "○ keyboard alone  no proof",
            ]
        );
        has(&rows, "f9.rs src/");
        assert_eq!(
            hints(&run),
            "m merge · c comment · → skip · o browser · p the proof · ↩ read the file · j k move · esc leave"
        );
    }

    #[test]
    fn a_long_list_is_cut_and_still_says_what_failed() {
        let mut proof = five();
        let mut checks = proof["checks"].as_array().unwrap().clone();
        checks.extend((6..=11).map(|n| check(&format!("line {n}"), "none", "no proof", &[])));
        checks.push(check("the last", "failed", "tests failed, exited 1", &[]));
        proof["checks"] = checks.into();
        let mut run = run(Some(proof));
        let rows = drawn(&run, (100, 24));
        has(&rows, "and 8 more, 1 of them failed · p shows them");
        has(&rows, "f1.rs src/");
        // A comment being written keeps its row, and a small one its heading.
        run.keys(b"cWhy?");
        let rows = drawn(&run, (100, 24));
        has(&rows, "comment › Why?");
        has(&rows, "and 9 more, 1 of them failed");
        for h in 0..14 {
            drawn(&run, (30, h));
        }
        let t = &crate::theme::DRACULA;
        let proof: PrProof = serde_json::from_value(five()).unwrap();
        let one = list(&proof, 90, 0, t);
        assert_eq!(one.len(), 1);
        assert!(one[0].to_string().contains(" · 1 failed"), "{}", one[0]);
    }

    /// Backlog #746: said, with Merge as it was.
    #[test]
    fn a_change_that_waits_is_said_over_the_lines_and_holds_nothing() {
        let mut proof = five();
        proof["change_waits"] = json!(true);
        let mut run = run(Some(proof));
        has(
            &drawn(&run, (110, 40)),
            "A change to its intent waits on you.",
        );
        run.keys(b"p");
        has(&drawn(&run, (110, 40)), "Merging ships it without that.");
        assert_eq!(run.keys(b"m"), Some(Do::Merge(URL.into())));
    }

    #[test]
    fn p_shows_the_proof_and_return_opens_a_runs_output() {
        let mut run = run(Some(five()));
        assert_eq!(run.keys(b"p"), None);
        let rows = drawn(&run, (110, 40));
        assert!(!rows.iter().any(|r| r.contains("f1.rs src/")), "{rows:?}");
        let at = has(&rows, "✓ it saves");
        assert!(
            rows[at + 1].starts_with("tests passed  claude · "),
            "{rows:?}"
        );
        assert!(rows[at + 1].ends_with(" · at 9d03fa1"), "{rows:?}");
        assert_eq!(rows[at + 2], "› $ cargo test t1   exited 0");
        has(
            &rows,
            "older commit (41c9e02, the pull request is at 9d03fa1)",
        );
        has(&rows, "⎘ before: 4-1.png");
        has(&rows, "Not tied to a line: build passed");
        assert_eq!(
            hints(&run),
            "↩ output · m merge · p diff · c comment · → skip · o browser · j k move · esc back to the diff"
        );

        run.keys(b"j\r");
        let rows = drawn(&run, (110, 40));
        let at = has(&rows, "› $ cargo test t2   exited 101");
        assert_eq!(
            rows[at + 1],
            "one [31m failed",
            "it can't color the terminal"
        );
        assert_eq!(rows[at + 2], "assert");
        assert!(hints(&run).starts_with("↩ close"));
        run.keys(b"\r");
        assert!(!drawn(&run, (110, 40)).iter().any(|r| r == "assert"));

        run.keys(b"jj");
        assert!(hints(&run).starts_with("↩ open"));
        let picture = Do::Picture(
            URL.into(),
            Kept {
                item: 4,
                name: "4-2.png".into(),
                title: "picture".into(),
            },
        );
        assert_eq!(run.keys(b"\r"), Some(picture));
        // Merging is the same from here; esc goes back to the diff, then leaves.
        assert_eq!(run.keys(b"m"), Some(Do::Merge(URL.into())));
        assert_eq!(run.keys(b"\x1b"), None);
        has(&drawn(&run, (110, 40)), "f1.rs src/");
        assert_eq!(run.keys(b"\x1b"), Some(Do::Leave));
    }

    #[test]
    fn everything_in_a_long_one_can_be_reached() {
        let long: Vec<String> = (0..50).map(|n| format!("out {n}.")).collect();
        let mut proof = five();
        proof["steps"][1] = ran(2, 101, &long.join("\n"));
        let mut run = run(Some(proof));
        run.keys(b"p");
        let size = (100, 20);
        drawn(&run, size);
        for key in [&b"j"[..], b"\r"] {
            run.keys(key);
            drawn(&run, size);
        }
        let mut seen = String::new();
        for _ in 0..80 {
            seen += &drawn(&run, size).join("\n");
            run.keys(b"j");
        }
        for n in 0..50 {
            assert!(seen.contains(&format!("out {n}.")), "{n}");
        }
        has(&drawn(&run, size), "› $ cargo build   exited 0");
        // Paged into the middle of the output, it's that run that's picked.
        run.keys(b"bb");
        assert!(!drawn(&run, size).iter().any(|r| r.contains('›')));
        assert!(hints(&run).starts_with("↩ close"));
        for (key, picked) in [(&b"g"[..], "› $ cargo test t1"), (b"G", "› ")] {
            run.keys(key);
            has(&drawn(&run, size), picked);
        }
        for _ in 0..90 {
            run.keys(b"k");
            drawn(&run, size);
        }
        has(&drawn(&run, size), "› $ cargo test t1");
    }

    #[test]
    fn a_narrow_one_wraps_and_the_next_pull_request_starts_on_its_diff() {
        let mut run = run(Some(five()));
        let rows = drawn(&run, (60, 60));
        has(&rows, "Done when · 1 of 5 passed · p shows the proof");
        run.keys(b"p");
        let rows = drawn(&run, (40, 60));
        has(&rows, "tests passed, on an older commit");
        has(&rows, "(41c9e02, the pull request is at");
        has(&rows, "9d03fa1)");
        run.keys(b"\x1b[C");
        run.loaded("https://github.com/o/r/pull/42", Err("gone".into()));
        assert!(hints(&run).starts_with("c comment"));
    }

    #[test]
    fn proof_that_couldnt_be_read_says_so() {
        let mut run = run(Some(json!({"item": 4, "error": "gone", "unaccepted": true,
            "checks": [{"check": "it saves"}]})));
        for _ in 0..2 {
            let rows = drawn(&run, (100, 30));
            has(&rows, "Done when · couldn't read the proof: gone");
            has(&rows, "○ it saves");
            run.keys(b"p");
        }
        run.keys(b"p");
        has(&drawn(&run, (100, 30)), "You haven't accepted these lines.");
    }

    /// The header is as tall and says what it did before, and `p` does nothing.
    #[test]
    fn an_item_with_no_done_when_list_looks_as_it_did() {
        let mut run = run(None);
        let before = drawn(&run, (100, 30));
        assert_eq!(
            before[1..5],
            [
                "PR #41  Settings can be saved",
                "● green · checks passed · first to merge",
                "collides with no other open PR",
                "done The settings page saves and reloads",
            ]
        );
        assert!(before[5].starts_with('╰'), "{before:?}");
        assert_eq!(run.keys(b"p"), None);
        assert_eq!(drawn(&run, (100, 30)), before);
        assert_eq!(
            hints(&run),
            "m merge · c comment · → skip · o browser · ↩ read the file · j k move · esc leave"
        );
    }

    #[test]
    fn a_terminal_that_cant_open_pictures_says_where_to_look() {
        assert_eq!(
            elsewhere(URL),
            "this terminal can't draw pictures: see it in the web app, on Home under \"merge PR #41\""
        );
    }
}
