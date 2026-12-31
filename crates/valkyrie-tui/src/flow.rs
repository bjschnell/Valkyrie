//! The backlog's Flow stop (backlog #538): the work in flight as a graph, drawn
//! from `valkyrie_proto::flow`. A feature's orchestrator fans out to a branch for
//! each piece; an item on its own is one branch. Only the mark a branch is at has a
//! color, and it turns only while an agent's turn is running.

use crate::backlog::Lane;
use crate::theme::{Theme, state_icon};
use crate::{age, fit};
use ratatui::style::{Color, Stylize};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;
use valkyrie_proto::flow::{AHEAD_DRAWN, Branch, FlowStage, FlowState, Head, Panel};
use valkyrie_proto::{AgentState, Item};

/// Columns between two marks, wide enough for the longest stage name.
const STEP: usize = 13;
/// The four marks and the lines between them.
const TRACK: usize = 3 * STEP + 1;
/// The orchestrator's column.
const ROOT: usize = 23;
/// From the orchestrator's column to a branch's first mark.
const FORK: usize = 4;

/// The page's rows in the order they're drawn: each feature's root, then its
/// branches. The keys work on them as on any other list's.
pub(crate) fn rows(
    panels: &[Panel],
    all: &[Item],
    lane: impl Fn(&Item) -> Lane,
) -> Vec<(Lane, Item)> {
    panels
        .iter()
        .flat_map(|p| {
            let root = match &p.head {
                Head::Feature { root, .. } => Some(*root),
                _ => None,
            };
            root.into_iter().chain(p.branches.iter().map(|b| b.item))
        })
        .map(|i| {
            let mut item = i.clone();
            item.blocked_by = i.waiting_on(all);
            (lane(i), item)
        })
        .collect()
}

/// The drawn page: its lines, the cursor's line, and the row each line is of.
#[derive(Default)]
pub(crate) struct Drawn {
    pub(crate) lines: Vec<Line<'static>>,
    pub(crate) cursor_line: usize,
    pub(crate) rows: Vec<(usize, usize)>,
    /// Each feature's name, which leads to it in Features: its line, first column,
    /// width and root.
    pub(crate) names: Vec<(usize, u16, u16, u32)>,
}

struct Look<'a> {
    width: usize,
    /// One narrow column: short tracks, and the stage said in words.
    narrow: bool,
    now: u64,
    t: &'a Theme,
}

pub(crate) fn draw(panels: &[Panel], cursor: usize, width: u16, now: u64, t: &Theme) -> Drawn {
    let look = Look {
        width: width as usize,
        narrow: width < 104,
        now,
        t,
    };
    let mut out = Drawn::default();
    let mut row = 0;
    let mut alone = false;
    for p in panels {
        let single = p.head == Head::Single;
        if !out.lines.is_empty() && !alone {
            out.lines.push(Line::default());
        }
        if single && !alone {
            out.lines
                .push(Line::from(" On their own".fg(t.dim()).bold()));
            if !look.narrow {
                out.lines.push(stage_names(1, t));
            }
            alone = true;
        }
        row = panel(p, &mut out, row, cursor, &look);
    }
    out
}

/// Draws `p`, its first row being `row`; returns the row after its last.
fn panel(p: &Panel, out: &mut Drawn, mut row: usize, cursor: usize, look: &Look) -> usize {
    let t = look.t;
    let single = p.head == Head::Single;
    if !single {
        let root = p.root();
        let tally: Vec<Span> = p
            .tally()
            .into_iter()
            .flat_map(|(s, n)| {
                let said = format!("{n} {}", s.tally_word(n));
                [" · ".fg(t.muted), said.fg(color(s, t))]
            })
            .skip(1)
            .collect();
        let head = format!(" #{} ", root.number);
        let said: usize = tally.iter().map(Span::width).sum();
        let room = look.width.saturating_sub(head.width() + said + 3);
        let name = fit(&root.title, room);
        out.names.push((
            out.lines.len(),
            head.width() as u16,
            name.width() as u16,
            root.id,
        ));
        let mut line = vec![
            head.fg(t.muted),
            name.fg(t.fg).bold().underlined(),
            "   ".into(),
        ];
        line.extend(tally);
        if matches!(p.head, Head::Feature { .. }) {
            out.rows.push((out.lines.len(), row));
        }
        out.lines.push(Line::from(line));
    }
    let orchestrator = match &p.head {
        Head::Feature { orchestrator, .. } => Some(orchestrator.as_ref()),
        _ => None,
    };
    let picked = orchestrator.is_some() && row == cursor;
    let left = orchestrator.map(|o| root_lines(o, picked, p.branches.len(), look));
    if picked {
        out.cursor_line = out.lines.len();
    }
    row += usize::from(orchestrator.is_some());
    let led = left.is_some();
    let indent = if led && !look.narrow {
        1 + ROOT + FORK
    } else {
        1
    };
    if !single && !look.narrow {
        out.lines.push(stage_names(indent, t));
    }
    // Narrow, the orchestrator is over its branches; wide, beside them.
    let mut left = left.unwrap_or_default();
    if look.narrow {
        out.lines.append(&mut left);
    }
    let on = orchestrator.is_some_and(|o| o.is_some());
    let line_color = if on { t.dim() } else { t.muted };
    let mut left = left.into_iter();
    let mut beside = |fork: &'static str| -> Vec<Span<'static>> {
        if !led {
            return vec![" ".into()];
        }
        let fork = fork.fg(line_color);
        if look.narrow {
            return vec![" ".into(), fork];
        }
        let mut spans = left.next().map(|l| l.spans).unwrap_or_default();
        let used: usize = spans.iter().map(Span::width).sum();
        spans.push(" ".repeat((1 + ROOT).saturating_sub(used)).into());
        spans.push(fork);
        spans
    };
    let n = p.branches.len();
    for (i, b) in p.branches.iter().enumerate() {
        let (fork, under) = match (i, i + 1 == n) {
            (0, true) => ("─── ", "    "),
            (0, false) if look.narrow => ("├── ", "│   "),
            (0, false) => ("─┬─ ", " │  "),
            (_, true) if look.narrow => ("└── ", "    "),
            (_, true) => (" └─ ", "    "),
            _ if look.narrow => ("├── ", "│   "),
            _ => (" ├─ ", " │  "),
        };
        let fork = if look.narrow && n == 1 {
            "└── "
        } else {
            fork
        };
        let picked = row == cursor;
        if picked {
            // Its second line too stays in view.
            out.cursor_line = out.lines.len() + 1;
        }
        for (spans, fork) in branch(b, picked, led, look).into_iter().zip([fork, under]) {
            out.rows.push((out.lines.len(), row));
            let mut line = beside(fork);
            line.extend(spans);
            out.lines.push(Line::from(line));
        }
        row += 1;
    }
    out.lines.extend(left);
    let mut rest: Vec<String> = p
        .ahead
        .iter()
        .take(AHEAD_DRAWN)
        .map(|a| format!("{}: #{} {}", a.word(), a.item.number, a.item.title))
        .collect();
    let more = [
        (p.ahead.len() > AHEAD_DRAWN)
            .then(|| format!("{} more not started", p.ahead.len() - AHEAD_DRAWN)),
        (p.finished > 0).then(|| format!("{} more finished", p.finished)),
    ];
    let more = more.into_iter().flatten().collect::<Vec<_>>().join(" · ");
    rest.extend(Some(more).filter(|m| !m.is_empty()));
    for said in rest {
        let said = format!("{}{said}", " ".repeat(indent));
        out.lines
            .push(Line::from(fit(&said, look.width).fg(t.muted)));
    }
    row
}

fn stage_names(indent: usize, t: &Theme) -> Line<'static> {
    let names: String = FlowStage::ALL
        .iter()
        .map(|s| format!("{:<STEP$}", s.label()))
        .collect();
    Line::from(format!("{}{}", " ".repeat(indent), names.trim_end()).fg(t.muted))
}

/// The orchestrator's lines: its mark and name, then what it's doing; off, how to
/// start one. Beside `branches` branches it has two lines for each.
fn root_lines(
    o: Option<&Branch>,
    picked: bool,
    branches: usize,
    look: &Look,
) -> Vec<Line<'static>> {
    let t = look.t;
    let (mark, fg, said) = match o {
        Some(o) => (
            mark(o.state, look.now),
            color(o.state, t),
            o.line(|since| age(since, look.now)),
        ),
        None => ("◌", t.muted, "off: L starts one".to_owned()),
    };
    let mut name = Line::from(vec![
        " ".into(),
        format!("{mark} ").fg(fg),
        "feature orchestrator".fg(t.fg).bold(),
    ]);
    if picked {
        name = highlight(name, t);
    }
    let mut lines = vec![name];
    if look.narrow {
        let room = look.width.saturating_sub(3);
        lines.push(Line::from(format!(" │ {}", fit(&said, room)).fg(fg)));
        return lines;
    }
    let most = (branches * 2).saturating_sub(1).clamp(2, 4);
    for l in wrap(&said, ROOT - 2, most) {
        lines.push(Line::from(format!("   {l}").fg(fg)));
    }
    lines
}

/// `text` over at most `most` lines of `width` columns, the last one cut to fit.
fn wrap(text: &str, width: usize, most: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let full = lines.len() == most;
        match lines.last_mut() {
            Some(l) if full || l.width() + 1 + word.width() <= width => {
                l.push(' ');
                l.push_str(word);
            }
            _ => lines.push(word.to_owned()),
        }
    }
    lines.iter().map(|l| fit(l, width)).collect()
}

/// A branch's two lines: its marks and title, then its words.
fn branch(b: &Branch, picked: bool, led: bool, look: &Look) -> [Vec<Span<'static>>; 2] {
    let t = look.t;
    let fg = color(b.state, t);
    let step = if look.narrow { 3 } else { STEP };
    let mut track = Vec::new();
    for s in FlowStage::ALL {
        if s != FlowStage::Design {
            let line = if s <= b.stage { "─" } else { "╌" };
            track.push(line.repeat(step - 1).fg(t.muted));
        }
        track.push(match s.cmp(&b.stage) {
            std::cmp::Ordering::Less => "●".fg(t.muted),
            std::cmp::Ordering::Equal => mark(b.state, look.now).fg(fg).bold(),
            std::cmp::Ordering::Greater => "○".fg(t.muted),
        });
    }
    let track_width = if look.narrow { 3 * step + 1 } else { TRACK };
    let before = match (led, look.narrow) {
        (true, false) => 1 + ROOT + FORK,
        (true, true) => 1 + FORK,
        _ => 1,
    };
    let room = look.width.saturating_sub(before + track_width + 2);
    let yours = if b.item.kept() { "yours " } else { "" };
    let number = format!("  #{} {yours}", b.item.number);
    let title = fit(&b.item.title, (room + 2).saturating_sub(number.width()));
    let title_fg = match b.state {
        FlowState::Done => t.muted,
        _ => t.fg,
    };
    track.push(number.fg(t.muted));
    track.push(title.fg(title_fg));
    let said = b.line(|since| age(since, look.now));
    let under = if look.narrow {
        let said = format!("{}. {said}", b.stage.label());
        fit(&said, look.width.saturating_sub(before)).fg(fg)
    } else {
        let pad = " ".repeat(track_width + 2);
        format!("{pad}{}", fit(&said, room)).fg(fg)
    };
    if picked {
        let track = highlight(Line::from(track), t).spans;
        return [track, highlight(Line::from(under), t).spans];
    }
    [track, vec![under]]
}

fn highlight(line: Line<'static>, t: &Theme) -> Line<'static> {
    let spans = line.spans.into_iter().map(|s| s.bg(t.selection));
    Line::from(spans.collect::<Vec<_>>())
}

pub(crate) fn color(state: FlowState, t: &Theme) -> Color {
    t.state(match state {
        FlowState::Stopped => return t.stopped,
        FlowState::Working | FlowState::Waiting => AgentState::Working,
        FlowState::NeedsYou => AgentState::NeedsInput,
        FlowState::Blocked => AgentState::Blocked,
        FlowState::Review => return t.review(),
        FlowState::Done => AgentState::ReviewReady,
    })
}

pub(crate) fn mark(state: FlowState, now: u64) -> &'static str {
    match state {
        FlowState::Working => {
            let frame = now / crate::SPIN_EVERY.as_millis() as u64;
            state_icon(AgentState::Working, frame as usize)
        }
        FlowState::Waiting => "◷",
        FlowState::NeedsYou => "!",
        FlowState::Blocked => "✗",
        FlowState::Stopped => "‖",
        // Not the filled dot of a stage it has passed.
        FlowState::Review => "◉",
        FlowState::Done => "✓",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use valkyrie_proto::SessionInfo;
    use valkyrie_proto::flow::{Seen, flow};

    fn item(id: u32, more: serde_json::Value) -> Item {
        let mut v = serde_json::json!({
            "id": id, "number": id, "title": format!("item {id}"), "project": "/w/a",
            "boot": 7, "created": 0, "updated": 0,
        });
        v.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        serde_json::from_value(v).unwrap()
    }

    fn session(id: u32, state: AgentState) -> SessionInfo {
        let mut status = valkyrie_proto::AgentStatus::new("claude", 0);
        status.state = state;
        serde_json::from_value(serde_json::json!({
            "id": id, "name": format!("s{id}"), "command": ["claude"], "cwd": "/w/a",
            "created_unix": 1, "clients": 0, "status": status,
        }))
        .unwrap()
    }

    fn drawn(orchestrated: bool, width: u16, cursor: usize) -> (Vec<String>, Drawn) {
        let pr = "https://github.com/o/r/pull/9";
        let items = [
            item(1, serde_json::json!({ "sessions": [9] })),
            item(2, serde_json::json!({ "parent": 1, "sessions": [8] })),
            item(3, serde_json::json!({ "parent": 1, "pr": pr })),
            item(4, serde_json::json!({ "parent": 1 })),
            item(5, serde_json::json!({ "sessions": [7] })),
        ];
        let mut sessions = vec![
            session(8, AgentState::Working),
            session(7, AgentState::Interrupted),
        ];
        if orchestrated {
            sessions.push(session(9, AgentState::Working));
        }
        let flags = HashMap::new();
        let panels = flow(Seen {
            items: &items,
            sessions: &sessions,
            boot: 7,
            flags: &flags,
            prs: &[],
            now_ms: 300_000,
        });
        let ids: Vec<u32> = rows(&panels, &items, |_| Lane::Running)
            .iter()
            .map(|(_, i)| i.id)
            .collect();
        assert_eq!(ids, [1, 2, 3, 5]);
        let d = draw(&panels, cursor, width, 300_000, crate::theme::THEMES[0]);
        let text = d.lines.iter().map(|l| l.to_string()).collect();
        (text, d)
    }

    #[test]
    fn a_feature_fans_out_and_an_item_stands_alone() {
        let (text, d) = drawn(true, 120, 2);
        let all = text.join("\n");
        assert!(text[0].contains("#1 item 1") && text[0].contains("1 running"));
        // The marks sit under their stages' names, the fork before them.
        let col = |line: &str, s: &str| line[..line.find(s).unwrap()].width();
        assert_eq!(col(&text[1], "Design"), 1 + ROOT + FORK, "{all}");
        assert_eq!(col(&text[2], "●"), col(&text[1], "Design"), "{all}");
        assert_eq!(col(&text[2], "○"), col(&text[1], "PR open"), "{all}");
        assert_eq!(col(&text[4], "◷"), col(&text[1], "PR open"), "{all}");
        assert!(text[2].contains("feature orchestrator") && text[2].contains("─┬─"));
        assert!(text[3].contains("Running 5m") && text[4].contains("└─"));
        assert!(all.contains("Waiting: PR #9 open") && all.contains("Next: #4 item 4"));
        assert!(all.contains("On their own") && all.contains("Stopped 5m ago, interrupted"));
        assert_eq!(d.cursor_line, 5, "the second branch's second line");
        assert!(d.rows.contains(&(0, 0)) && d.rows.contains(&(4, 2)));
    }

    #[test]
    fn a_kept_piece_says_its_yours() {
        let more = serde_json::json!({ "parent": 1, "sessions": [8], "mine": true });
        let items = [item(1, serde_json::json!({})), item(2, more)];
        let sessions = [session(8, AgentState::Working)];
        let flags = HashMap::new();
        let panels = flow(Seen {
            items: &items,
            sessions: &sessions,
            boot: 7,
            flags: &flags,
            prs: &[],
            now_ms: 300_000,
        });
        for width in [40, 60, 120] {
            let d = draw(&panels, 1, width, 300_000, crate::theme::THEMES[0]);
            let text: Vec<String> = d.lines.iter().map(|l| l.to_string()).collect();
            assert!(text.iter().any(|l| l.contains("#2 yours")), "{text:#?}");
            assert!(text.iter().all(|l| l.width() <= width as usize));
        }
    }

    #[test]
    fn with_no_orchestrator_it_says_how_to_start_one() {
        let (text, _) = drawn(false, 120, 0);
        let all = text.join("\n");
        assert!(text[2].contains("◌ feature orchestrator"), "{all}");
        assert!(all.contains("off: L starts"), "{all}");
    }

    #[test]
    fn it_never_runs_past_the_width() {
        for width in [40, 60, 103, 104, 120, 200] {
            for on in [true, false] {
                let (text, _) = drawn(on, width, 1);
                for l in &text {
                    assert!(l.width() <= width as usize, "{width}: {l:?}");
                }
            }
        }
        let (text, _) = drawn(true, 60, 1);
        assert!(text.iter().any(|l| l.contains("In progress. Running 5m")));
    }
}
