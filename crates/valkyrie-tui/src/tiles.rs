//! Flow as tiles (backlog #483), from `valkyrie_proto::tiles`: what needs the user is
//! two lines, tinted and with words, and the rest one short cell each, so with many
//! agents the few to act on are the ones you see. A finished one is all green.

use crate::backlog::Lane;
use crate::flow::{color, mark};
use crate::theme::Theme;
use crate::{age, fit};
use ratatui::style::{Color, Stylize};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;
use valkyrie_proto::flow::{FlowStage, FlowState};
use valkyrie_proto::tiles::{Tile, TileGroup, Under, tile_tally};
use valkyrie_proto::{Item, SessionId};

/// A small tile's columns: its mark, `#1234` and its stages, then a gap.
const CELL: usize = 15;
/// The least a large one takes.
const LARGE: usize = 36;

/// The tiles as the page's rows, in the order they're drawn. A tile's item names only
/// the session on that tile, so what a key opens is what's under the cursor; an agent
/// on no item is a `Lane::Agent` row.
pub(crate) fn rows(
    groups: &[TileGroup],
    all: &[Item],
    lane: impl Fn(&Item) -> Lane,
) -> Vec<(Lane, Item)> {
    let tiles = groups.iter().flat_map(|g| &g.tiles);
    tiles
        .filter_map(|t| match t.item {
            Some(i) => {
                let mut item = i.clone();
                item.blocked_by = i.waiting_on(all);
                if let Some(s) = t.session {
                    item.sessions = vec![s.id];
                }
                Some((lane(i), item))
            }
            None => Some((Lane::Agent, stand_in(t)?)),
        })
        .collect()
}

/// An item that stands for an agent on none: only its name, folder and session count.
/// No real item is number 0.
pub(crate) fn stand_in(t: &Tile) -> Option<Item> {
    let s = t.session?;
    serde_json::from_value(serde_json::json!({
        "id": 0, "number": 0, "title": s.name, "project": s.cwd, "sessions": [s.id],
        "created": 0, "updated": 0,
    }))
    .ok()
}

/// What tells one row from another however they move: its item and the agent on it.
pub(crate) fn name_of((_, item): &(Lane, Item)) -> (u32, Option<SessionId>) {
    (item.id, item.sessions.last().copied())
}

/// Where a tile was drawn: its line, first column, width, and row.
pub(crate) type Place = (usize, u16, u16, usize);

#[derive(Default)]
pub(crate) struct Drawn {
    pub(crate) lines: Vec<Line<'static>>,
    pub(crate) cursor_line: usize,
    pub(crate) places: Vec<Place>,
    /// Each feature's name, as `flow::Drawn` has them.
    pub(crate) names: Vec<(usize, u16, u16, u32)>,
}

pub(crate) fn draw(groups: &[TileGroup], cursor: usize, width: u16, now: u64, t: &Theme) -> Drawn {
    let width = width as usize;
    let mut out = Drawn::default();
    let mut row = 0;
    for g in groups {
        if !out.lines.is_empty() {
            out.lines.push(Line::default());
        }
        let head = heading(g, width, t);
        if let Under::Item(root) = g.under {
            let [number, name] = [0, 1].map(|i| head.spans[i].width() as u16);
            out.names.push((out.lines.len(), number, name, root.id));
        }
        out.lines.push(head);
        // The loud ones come first (`tiles`), so the rows go on in order.
        let (large, small) = g
            .tiles
            .split_at(g.tiles.iter().filter(|x| x.loud()).count());
        let across = ((width - 1) / LARGE).max(1);
        let each = (width - 1) / across;
        for some in large.chunks(across) {
            let mut lines = [vec![" ".into()], vec![" ".into()]];
            for (i, tile) in some.iter().enumerate() {
                let at = out.lines.len();
                let x = (1 + i * each) as u16;
                if row == cursor {
                    out.cursor_line = at + 1;
                }
                for (n, (line, spans)) in lines
                    .iter_mut()
                    .zip(large_tile(tile, row == cursor, each - 1, now, t))
                    .enumerate()
                {
                    line.extend(spans);
                    line.push(" ".into());
                    out.places.push((at + n, x, (each - 1) as u16, row));
                }
                row += 1;
            }
            out.lines.extend(lines.map(Line::from));
        }
        let mut line: Vec<Span> = vec![" ".into()];
        let (mut x, mut gap) = (1, 0);
        for tile in small {
            let spans = small_tile(tile, row == cursor, width - 1, now, t);
            let wide: usize = spans.iter().map(Span::width).sum();
            // Whole cells, so they stay in columns.
            let takes = (wide + 1).div_ceil(CELL) * CELL;
            if x > 1 && x + wide > width {
                out.lines.push(Line::from(std::mem::take(&mut line)));
                line.push(" ".into());
                (x, gap) = (1, 0);
            }
            if row == cursor {
                out.cursor_line = out.lines.len();
            }
            out.places
                .push((out.lines.len(), x as u16, wide as u16, row));
            line.push(" ".repeat(gap).into());
            line.extend(spans);
            gap = takes - wide;
            x += takes;
            row += 1;
        }
        if x > 1 {
            out.lines.push(Line::from(line));
        }
    }
    out
}

/// The selected tile in words, on a line of its own: a small one shows only a number.
pub(crate) fn said(tile: &Tile, now: u64, width: u16, t: &Theme) -> Line<'static> {
    let stage = tile.stage.map(|s| format!("{}. ", s.label()));
    let line = tile.line(|since| age(since, now));
    let line = format!("  {}{line}", stage.unwrap_or_default());
    let width = width as usize;
    let title = fit(
        &format!(" {}", title(tile)),
        width.saturating_sub(line.width()).max(width / 2).min(width),
    );
    let room = width.saturating_sub(title.width());
    Line::from(vec![
        title.fg(t.fg).bold(),
        fit(&line, room).fg(color(tile.state, t)),
    ])
}

fn heading(g: &TileGroup, width: usize, t: &Theme) -> Line<'static> {
    let mut tally: Vec<Span> = tile_tally(&g.tiles)
        .into_iter()
        .flat_map(|(s, n)| {
            let said = format!("{n} {}", s.tally_word(n));
            [" · ".fg(t.muted), said.fg(color(s, t))]
        })
        .skip(1)
        .collect();
    let (number, title) = match g.under {
        Under::Item(i) => (format!(" #{} ", i.number), i.title.as_str()),
        Under::Alone => (" ".into(), "On their own"),
        Under::NoItem => (" ".into(), "No backlog item"),
    };
    // Too narrow for both, the counts go: the tiles say the same.
    let mut takes: usize = tally.iter().map(Span::width).sum();
    if number.width() + 12 + takes > width {
        tally.clear();
        takes = 0;
    }
    let title = fit(title, width.saturating_sub(number.width() + takes + 2));
    let gap = width.saturating_sub(number.width() + title.width() + takes);
    let name = match g.under {
        Under::Item(_) => title.fg(t.fg).bold().underlined(),
        _ => title.fg(t.fg).bold(),
    };
    let mut line = vec![number.fg(t.muted), name, " ".repeat(gap).into()];
    line.extend(tally);
    Line::from(line)
}

fn title(tile: &Tile) -> String {
    match (tile.item, tile.session) {
        (Some(i), _) if tile.lead => format!("#{} feature orchestrator", i.number),
        (Some(i), _) if i.kept() => format!("#{} yours {}", i.number, i.title),
        (Some(i), _) => format!("#{} {}", i.number, i.title),
        (None, s) => s.map(|s| s.name.clone()).unwrap_or_default(),
    }
}

/// `text` cut or filled to exactly `width` columns.
fn fill(text: &str, width: usize) -> String {
    let text = fit(text, width);
    let short = width.saturating_sub(text.width());
    text + &" ".repeat(short)
}

fn large_tile(
    tile: &Tile,
    picked: bool,
    width: usize,
    now: u64,
    t: &Theme,
) -> [Vec<Span<'static>>; 2] {
    let fg = color(tile.state, t);
    let bg = if picked { t.selection } else { t.tint(fg) };
    let room = width.saturating_sub(3);
    let line = tile.line(|since| age(since, now));
    let on = |spans: Vec<Span<'static>>| spans.into_iter().map(|s| s.bg(bg)).collect();
    [
        on(vec![
            "▌".fg(fg),
            format!("{} ", mark(tile.state, now)).fg(fg).bold(),
            fill(&title(tile), room).fg(t.fg).bold(),
        ]),
        on(vec!["▌  ".fg(fg), fill(&line, room).fg(fg)]),
    ]
}

fn small_tile(tile: &Tile, picked: bool, most: usize, now: u64, t: &Theme) -> Vec<Span<'static>> {
    let fg = color(tile.state, t);
    let done = tile.state == FlowState::Done;
    let quiet = |c: Color| if done { fg } else { c };
    let name = match tile.item {
        Some(_) if tile.lead => "orchestrator".into(),
        Some(i) => format!("#{:<4}", i.number),
        // Two cells, less its mark and the gap.
        None => fit(&title(tile), (2 * CELL - 3).min(most.saturating_sub(2))),
    };
    let mut spans = vec![
        format!("{} ", mark(tile.state, now)).fg(fg).bold(),
        name.fg(quiet(t.secondary())),
    ];
    if let Some(at) = tile.stage {
        let come = FlowStage::ALL.iter().filter(|s| **s <= at).count();
        spans.push(format!(" {}", "━".repeat(come)).fg(quiet(t.dim())));
        spans.push("─".repeat(FlowStage::ALL.len() - come).fg(t.muted));
    }
    if picked {
        spans = spans.into_iter().map(|s| s.bg(t.selection)).collect();
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backlog::{Do, Filter, Page};
    use valkyrie_proto::{AgentState, SessionInfo};

    fn item(id: u32, more: serde_json::Value) -> Item {
        let mut v = serde_json::json!({
            "id": id, "number": id, "title": format!("item {id}"), "project": "/w/a",
            "boot": 7, "created": 0, "updated": 0,
        });
        let more = more.as_object().unwrap().clone();
        v.as_object_mut().unwrap().extend(more);
        serde_json::from_value(v).unwrap()
    }

    fn session(id: SessionId, state: AgentState) -> SessionInfo {
        let mut status = valkyrie_proto::AgentStatus::new("claude", 0);
        status.state = state;
        serde_json::from_value(serde_json::json!({
            "id": id, "name": format!("s{id}"), "command": ["claude"], "cwd": "/w/a",
            "created_unix": 1, "clients": 0, "status": status,
        }))
        .unwrap()
    }

    /// A feature with one piece that asks, seven running and one finished; an agent on
    /// no item.
    fn world() -> (Vec<Item>, Vec<SessionInfo>) {
        let mut items = vec![item(1, serde_json::json!({}))];
        let mut live = vec![session(30, AgentState::Working)];
        for id in 2..10 {
            let more = serde_json::json!({ "parent": 1, "sessions": [id + 10] });
            items.push(item(id, more));
            let state = match id {
                5 => AgentState::NeedsInput,
                _ => AgentState::Working,
            };
            live.push(session(id + 10, state));
        }
        items.push(item(
            10,
            serde_json::json!({ "parent": 1, "status": "shipped" }),
        ));
        (items, live)
    }

    fn page() -> Page {
        let mut p = Page::default();
        (p.filter, p.tiles) = (Filter::Flow, true);
        p
    }

    #[test]
    fn what_needs_you_is_large_and_the_rest_a_cell_each() {
        let (items, live) = world();
        let p = page();
        let groups = p.tile_groups(&items, &live, 7);
        let theme = crate::theme::THEMES[0];
        let d = draw(&groups, 0, 80, 300_000, theme);
        let text: Vec<String> = d.lines.iter().map(|l| l.to_string()).collect();
        let all = text.join("\n");
        assert!(text[0].contains("#1 item 1"), "{all}");
        assert!(
            text[0].ends_with("1 needs you · 7 running · 1 done"),
            "{all}"
        );
        assert!(text[1].starts_with(" ▌! #5 item 5"), "{all}");
        assert!(text[2].starts_with(" ▌  You: answer its question"), "{all}");
        // Five small ones across, in columns, each with how far it is.
        assert_eq!(text[3].matches('#').count(), 5, "{all}");
        assert!(text[3].contains("#2    ━━──"), "{all}");
        assert!(text[4].contains("✓ #10   ━━━━"), "{all}");
        assert!(text[6].contains("No backlog item"), "{all}");
        assert!(text[7].contains("s30") && !text[7].contains('━'), "{all}");
        // The finished one is all one color.
        let done = d.lines[4].spans.iter().skip_while(|s| s.content != "✓ ");
        assert!(done.take(3).all(|s| s.style.fg == Some(theme.done)));
        assert_eq!(d.places.len(), 2 + 9, "two lines for the large one");
    }

    #[test]
    fn it_never_runs_past_the_width_and_draws_every_row() {
        let (mut items, live) = world();
        items[4].title = "a title far too long for the tile it is drawn on, at any width".into();
        let p = page();
        let groups = p.tile_groups(&items, &live, 7);
        let n = rows(&groups, &items, |_| Lane::Running).len();
        for width in [30, 40, 60, 80, 140, 200] {
            for cursor in 0..n {
                let d = draw(&groups, cursor, width, 300_000, crate::theme::THEMES[0]);
                for l in &d.lines {
                    assert!(l.width() <= width as usize, "{width}: {l}");
                }
                let shown: std::collections::HashSet<usize> =
                    d.places.iter().map(|p| p.3).collect();
                assert_eq!(shown.len(), n, "{width}");
                assert!(d.cursor_line < d.lines.len());
            }
            for tile in groups.iter().flat_map(|g| &g.tiles) {
                let line = said(tile, 300_000, width, crate::theme::THEMES[0]);
                assert!(line.width() <= width as usize, "{width}: {line}");
            }
        }
    }

    #[test]
    fn the_cursor_stays_on_its_tile_as_others_come_first() {
        let (items, mut live) = world();
        let mut p = page();
        let r = p.flow_rows(&items, &live, 7);
        p.follow_tile(&r);
        p.keys(b"jj", &r, &live, 7);
        assert_eq!(name_of(&r[p.cursor]), (3, Some(13)));
        // Another starts to need you, and goes before it.
        live[6].status.state = AgentState::NeedsInput;
        let r = p.flow_rows(&items, &live, 7);
        p.follow_tile(&r);
        assert_eq!((p.cursor, name_of(&r[p.cursor])), (3, (3, Some(13))));
        assert_eq!(p.keys(b"\r", &r, &live, 7), [Do::Attach(13)]);
    }

    #[test]
    fn a_tile_opens_its_own_agent_and_one_on_no_item_takes_no_items_keys() {
        // Two on one item, which one of them only took.
        let mut one = item(1, serde_json::json!({ "sessions": [8, 9] }));
        one.taken = vec![8, 9];
        let items = [one];
        let live = [8, 9, 5].map(|id| session(id, AgentState::Working));
        let mut p = page();
        let r = p.flow_rows(&items, &live, 7);
        assert_eq!(r.len(), 3);
        let mut opened = Vec::new();
        for at in 0..3 {
            p.cursor = at;
            opened.extend(p.keys(b"\r", &r, &live, 7));
        }
        assert_eq!(opened, [Do::Attach(9), Do::Attach(8), Do::Attach(5)]);
        assert_eq!(r[2].0, Lane::Agent);
        assert_eq!(p.keys(b"sdxxKLN", &r, &live, 7), []);
        assert!(p.typing.is_none());
    }

    #[test]
    fn t_goes_between_rows_and_tiles_and_a_search_narrows_them() {
        let (items, live) = world();
        let mut p = page();
        let r = p.flow_rows(&items, &live, 7);
        assert_eq!(p.keys(b"t", &r, &live, 7), [Do::Tiles(false)]);
        assert!(!p.tiles);
        // Off Flow it does nothing.
        p.filter = Filter::All;
        assert_eq!(p.keys(b"t", &r, &live, 7), []);
        let mut p = page();
        p.search.query = "s30".into();
        let r = p.flow_rows(&items, &live, 7);
        assert_eq!(r.iter().map(name_of).collect::<Vec<_>>(), [(0, Some(30))]);
    }
}
