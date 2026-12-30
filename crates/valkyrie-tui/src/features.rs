//! The backlog's Features stop (backlog #408, #484): every feature as a tree under
//! its heading, which is its root's row, with a cell of progress for each item. Its
//! finished items, and the finished features, fold into a row of their own.

use crate::backlog::{Lane, live};
use crate::flow::Drawn;
use crate::theme::Theme;
use crate::{age, fit};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use std::collections::HashMap;
use unicode_width::UnicodeWidthStr;
use valkyrie_proto::flow::FlowState;
use valkyrie_proto::{Feature, Item, ItemStatus, Priority, SessionId, SessionInfo, TreeRow};

/// The fold of the finished features, beside each feature's own, kept by its root.
pub(crate) const FINISHED: u32 = 0;
/// Finished features it lists, the newest first.
const FINISHED_SHOWN: usize = 10;
/// How deep a tree steps in: a longer chain goes on at this depth.
const DEEPEST: usize = 6;
/// The column saying where an item stands, wide enough for `merge after #99`.
const STATE: usize = 15;

/// The page's rows in the order they're drawn: each unfinished feature's root, its
/// fold and its tree, then the fold of the finished ones and their roots. A feature
/// stays when any of its items is `kept` (`/`). `open` says which folds are; None
/// while searching, when nothing hides and there's no fold. A fold's row is
/// `Lane::Fold` with the feature's root (for `FINISHED`, the newest one's).
pub(crate) fn rows(
    all: &[Item],
    kept: impl Fn(&Item) -> bool,
    open: Option<&dyn Fn(u32) -> bool>,
    lane: impl Fn(&Item) -> Lane,
) -> Vec<(Lane, Item)> {
    let mut out = Vec::new();
    let mut push = |i: &Item| {
        let lane = lane(i);
        let mut item = i.clone();
        item.blocked_by = match lane {
            Lane::Done => Vec::new(),
            _ => i.waiting_on(all),
        };
        out.push((lane, item));
    };
    let mut feats = valkyrie_proto::features(all);
    feats.retain(|f| f.nodes.iter().any(|(_, i)| kept(i)));
    let (finished, unfinished): (Vec<_>, Vec<_>) = feats.into_iter().partition(Feature::finished);
    let mut folds = Vec::new();
    for f in &unfinished {
        push(f.root);
        if open.is_some() && !f.folded().is_empty() {
            folds.push((f.root.id, f.root.clone()));
        }
        for r in f.tree(open.is_none_or(|o| o(f.root.id)), DEEPEST) {
            push(r.item);
        }
    }
    if open.is_none_or(|o| o(FINISHED)) {
        for f in finished.iter().take(FINISHED_SHOWN) {
            push(f.root);
        }
    }
    // Each fold right under its heading, the finished features' over their roots.
    for (root, item) in folds {
        let at = out.iter().position(|(_, i)| i.id == root).unwrap_or(0);
        out.insert(at + 1, (Lane::Fold, item));
    }
    if let (Some(_), Some(f)) = (open, finished.first()) {
        let at = out
            .iter()
            .position(|(l, i)| *l != Lane::Fold && i.id == f.root.id)
            .unwrap_or(out.len());
        out.insert(at, (Lane::Fold, f.root.clone()));
    }
    out
}

/// Which fold a `Lane::Fold` row is: its feature's, or the finished ones'.
pub(crate) fn fold_of(root: u32, all: &[Item]) -> u32 {
    match valkyrie_proto::feature_of(all, root) {
        Some(f) if !f.finished() => root,
        _ => FINISHED,
    }
}

/// What drawing asks of everything around the items.
pub(crate) struct Seen<'a> {
    pub(crate) all: &'a [Item],
    pub(crate) sessions: &'a [SessionInfo],
    pub(crate) boot: u64,
    /// The supervisor's flags, by session.
    pub(crate) flags: &'a HashMap<SessionId, String>,
    pub(crate) now: u64,
    pub(crate) t: &'a Theme,
}

/// Where an item stands: its mark, its words and their color.
struct Stands {
    mark: &'static str,
    word: String,
    color: Color,
    /// Its state on Flow, once it's under way.
    state: Option<FlowState>,
}

fn stands(item: &Item, lane: Lane, next: bool, seen: &Seen) -> Stands {
    let t = seen.t;
    let says = |mark, word: &str, color| Stands {
        mark,
        word: word.to_owned(),
        color,
        state: None,
    };
    if next {
        return says("▸", "next up", t.fg);
    }
    let around = crate::backlog::seen(seen.all, seen.sessions, seen.boot, seen.flags);
    let at = crate::backlog::stands(item, &around);
    let mut out = match (&at, lane) {
        (Some(at), _) => {
            let word = crate::backlog::state_word(item, lane, seen.all, Some(at));
            let color = crate::backlog::state_color(item, lane, Some(at), t);
            let mark = match at.state {
                // Its pull request is open: there to look at, too.
                FlowState::Waiting if valkyrie_proto::flow::pr_waits(item, at.state) => {
                    FlowState::Review
                }
                state => state,
            };
            says(crate::flow::mark(mark, seen.now), &word, color)
        }
        (None, Lane::Done | Lane::Fold) => says("✓", item.status.as_str(), t.muted),
        _ => says("○", "ready", t.muted),
    };
    out.state = at.map(|a| a.state);
    // One nobody accepted says so whatever its lane (#435).
    if item.status == ItemStatus::Proposed {
        out.word = Lane::Proposed.title().into();
        out.color = Lane::Proposed.color(t);
        return out;
    }
    let after = |ids: Vec<u32>, head: &str| {
        let name = |id: &u32| seen.all.iter().find(|i| i.id == *id).map(|i| i.number);
        let first = ids.first().and_then(name)?;
        let more = match ids.len() - 1 {
            0 => String::new(),
            n => format!(" +{n}"),
        };
        Some(format!("{head} #{first}{more}"))
    };
    let merges = valkyrie_proto::merge_after(item, seen.all);
    if let Some(word) = after(merges.iter().map(|i| i.id).collect(), "merge after") {
        out.word = word;
    } else if lane == Lane::Backlog
        && let Some(word) = after(item.waiting_on(seen.all), "after")
    {
        out.mark = "◌";
        out.word = word;
    }
    out
}

/// Draws `rows` (from `rows`), `cursor` picked.
pub(crate) fn draw(rows: &[(Lane, Item)], cursor: usize, width: u16, seen: &Seen) -> Drawn {
    let t = seen.t;
    let width = width as usize;
    let mut out = Drawn::default();
    let feats = valkyrie_proto::features(seen.all);
    let feature = |id: u32| feats.iter().find(|f| f.contains(id));
    // The open feature's rows still to come, by item.
    let mut tree: HashMap<u32, TreeRow> = HashMap::new();
    let mut next = None;
    for (i, (lane, item)) in rows.iter().enumerate() {
        let Some(f) = feature(item.id) else { continue };
        let finished = f.finished();
        let row = tree.remove(&item.id);
        // Whether a fold is open: the rows after it say.
        let opened = |hides: bool| {
            rows.get(i + 1)
                .is_some_and(|(l, _)| hides && *l != Lane::Fold)
        };
        let line = if *lane == Lane::Fold && finished {
            blank(&mut out);
            let n = feats.iter().filter(|f| f.finished()).count();
            let s = if n == 1 { "" } else { "s" };
            let mark = if opened(true) { "▾" } else { "▸" };
            Line::from(format!(" {mark} {n} finished feature{s}").fg(t.muted))
        } else if *lane == Lane::Fold {
            let folded = f.folded();
            // `tree` holds what this feature draws, the folded ones only when open.
            let open = folded.iter().any(|i| tree.contains_key(&i.id));
            let mark = if open { "▾" } else { "▸" };
            let branch = if tree.is_empty() { "└ " } else { "├ " };
            Line::from(vec![
                format!(" {branch}").fg(t.dim()),
                format!("{mark} {} finished", folded.len()).fg(t.muted),
            ])
        } else if let Some(row) = row {
            let s = stands(item, *lane, next == Some(item.id), seen);
            tree_line(item, &branches(&row), s, next == Some(item.id), width, seen)
        } else if finished {
            // With no fold over them (`/`), the first still stands off what's above.
            if i > 0 && feature(rows[i - 1].1.id).is_some_and(|f| !f.finished()) {
                blank(&mut out);
            }
            let s = Stands {
                word: format!("{} of {}", f.progress().0, f.progress().1),
                ..stands(item, *lane, false, seen)
            };
            tree_line(item, "", s, false, width, seen)
        } else {
            blank(&mut out);
            next = f.next(seen.all).map(|i| i.id);
            // Which of its rows are listed says whether its fold is open.
            let listed = |id: u32| {
                rows[i..]
                    .iter()
                    .any(|(l, r)| *l != Lane::Fold && r.id == id)
            };
            let open = f.folded().first().is_some_and(|i| listed(i.id));
            tree = f
                .tree(open, DEEPEST)
                .into_iter()
                .map(|r| (r.item.id, r))
                .collect();
            heading(f, item, *lane, next, width, seen)
        };
        out.rows.push((out.lines.len(), i));
        out.lines.push(if i == cursor {
            out.cursor_line = out.lines.len();
            picked(line, width, t)
        } else {
            line
        });
    }
    out
}

fn blank(out: &mut Drawn) {
    if !out.lines.is_empty() {
        out.lines.push(Line::default());
    }
}

fn picked(mut line: Line<'static>, width: usize, t: &Theme) -> Line<'static> {
    let pad = width.saturating_sub(line.width());
    line.spans.push(" ".repeat(pad).into());
    t.lift_faint(line).style(Style::new().bg(t.selection))
}

/// The lines from what a row hangs under: `│ ├ `.
fn branches(row: &TreeRow) -> String {
    let rails = row.rails.iter().map(|on| if *on { "│ " } else { "  " });
    rails
        .chain([if row.last { "└ " } else { "├ " }])
        .collect::<String>()
}

/// A feature's heading, its root's row: its title and number, a cell for each of its
/// items by where they stand, and how many are done.
fn heading(
    f: &Feature,
    root: &Item,
    lane: Lane,
    next: Option<u32>,
    width: usize,
    seen: &Seen,
) -> Line<'static> {
    let t = seen.t;
    let (done, of) = f.progress();
    // Finished first, then by whose move it is, as the web draws them.
    let mut cells: Vec<(u8, Color)> = f
        .pieces()
        .iter()
        .map(|(_, i)| {
            let lane = crate::backlog::lane(i, seen.all, seen.sessions, seen.boot);
            let s = stands(i, lane, false, seen);
            match s.state {
                _ if lane == Lane::Done => (0, t.done),
                Some(FlowState::NeedsYou) => (1, t.needs),
                Some(FlowState::Blocked) => (2, t.blocked),
                Some(FlowState::Stopped) => (3, t.stopped),
                Some(FlowState::Working) => (4, t.working),
                Some(FlowState::Waiting)
                    if !valkyrie_proto::flow::pr_waits(i, FlowState::Waiting) =>
                {
                    (4, t.working)
                }
                Some(FlowState::Done) => (5, t.done),
                Some(_) => (5, t.review()),
                None => (6, t.dim()),
            }
        })
        .collect();
    cells.sort_by_key(|(rank, _)| *rank);
    // More items than cells: each stands for its share of them.
    let n = of.min(if width < 70 { 16 } else { 24 });
    let meter = (0..n).map(|i| {
        let (rank, color) = cells[i * of / n];
        // Shape too, not color alone: solid is done, thin hasn't started.
        match rank {
            0 => "━",
            6 => "─",
            _ => "╍",
        }
        .fg(color)
    });
    let number = format!(" #{}  ", root.number);
    let score = format!("  {done}/{of}");
    let s = stands(root, lane, next == Some(root.id), seen);
    let mark = match lane {
        Lane::Backlog if next != Some(root.id) => String::new(),
        _ => format!("{} ", s.mark),
    };
    let room = width.saturating_sub(1 + mark.width() + number.width() + n + score.width() + 1);
    let mut spans: Vec<Span> = vec![
        " ".into(),
        mark.fg(s.color).bold(),
        fit(&root.title, room).fg(t.fg).bold(),
        number.fg(t.muted),
    ];
    spans.extend(meter);
    spans.push(score.fg(t.secondary()));
    Line::from(spans)
}

/// An item in a tree: its mark and title, then where it stands and its number, and
/// with room its priority, age and the session on it.
fn tree_line(
    item: &Item,
    branches: &str,
    s: Stands,
    next: bool,
    width: usize,
    seen: &Seen,
) -> Line<'static> {
    let t = seen.t;
    let mut right: Vec<Span> =
        vec![format!("{:<w$}", fit(&s.word, STATE), w = STATE + 1).fg(s.color)];
    if width >= 90 {
        let who = live(item, seen.sessions, seen.boot).map_or("", |s| s.name.as_str());
        right.push(format!("{:<16}", fit(who, 15)).fg(t.muted));
    }
    right.push(format!("{:<5}", format!("#{}", item.number)).fg(t.muted));
    if width >= 60 {
        // Only what stands out: the rest are p2 and below.
        let urgent = matches!(item.priority, Priority::P0 | Priority::P1) && !item.closed();
        let said = if urgent { item.priority.as_str() } else { "" };
        right.push(format!("{said:<3}").fg(t.fg));
    }
    if width >= 70 {
        right.push(format!("{:>4} ", age(item.updated * 1000, seen.now)).fg(t.muted));
    }
    let used: usize = right.iter().map(Span::width).sum();
    let left = 1 + branches.width() + 2;
    let room = width.saturating_sub(left + used + 1);
    let yours = if item.kept() { " yours" } else { "" };
    let title = fit(&item.title, room.saturating_sub(yours.len()));
    let gap = " ".repeat(room.saturating_sub(title.width() + yours.len()) + 1);
    let title = match (item.closed(), next) {
        (true, _) => title.fg(t.muted),
        (_, true) => title.fg(t.fg).bold(),
        _ => title.fg(t.fg),
    };
    let mut spans = vec![
        format!(" {branches}").fg(t.dim()),
        format!("{} ", s.mark).fg(s.color).bold(),
        title,
        yours.fg(t.muted),
        gap.into(),
    ];
    spans.extend(right);
    Line::from(spans)
}

/// The detail beside a fold: what it hides.
pub(crate) fn fold_lines(root: u32, all: &[Item], t: &Theme) -> Vec<Line<'static>> {
    let feats = valkyrie_proto::features(all);
    let said = |i: &Item, word: String| {
        Line::from(vec![
            " ✓ ".fg(t.muted),
            format!("#{} ", i.number).fg(t.muted),
            i.title.clone().fg(t.fg),
            format!(" {word}").fg(t.muted),
        ])
    };
    let lines: Vec<Line> = match fold_of(root, all) {
        FINISHED => feats
            .iter()
            .filter(|f| f.finished())
            .take(FINISHED_SHOWN)
            .map(|f| said(f.root, format!("{} items", f.nodes.len())))
            .collect(),
        root => feats
            .iter()
            .find(|f| f.root.id == root)
            .map(Feature::folded)
            .unwrap_or_default()
            .into_iter()
            .map(|i| said(i, i.status.as_str().into()))
            .collect(),
    };
    let mut out = vec![Line::from(" finished".fg(t.accent).bold())];
    out.extend(lines);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ItemStatus::*;

    fn item(id: u32, after: &[u32], status: ItemStatus) -> Item {
        let v = serde_json::json!({
            "id": id, "number": id, "title": format!("item {id}"), "body": "",
            "kind": "feature", "status": status, "by": "human", "project": "/r",
            "blocked_by": after, "boot": 7, "created": 0, "updated": id,
        });
        serde_json::from_value(v).unwrap()
    }

    /// 1 with 2 (shipped, 3 open under it), 4 and 5 finished; 8 with 9, finished.
    fn items() -> Vec<Item> {
        vec![
            item(1, &[], Shipped),
            item(2, &[1], Shipped),
            item(3, &[2], Open),
            item(4, &[1], Shipped),
            item(5, &[4], Dropped),
            item(6, &[1], Open),
            item(7, &[], Open), // alone: not a feature
            item(8, &[], Shipped),
            item(9, &[8], Shipped),
        ]
    }

    fn listed(all: &[Item], open: &[u32]) -> Vec<(Lane, Item)> {
        rows(
            all,
            |_| true,
            Some(&|f| open.contains(&f)),
            |i| crate::backlog::lane(i, &[], &[], 7),
        )
    }

    fn ids(rows: &[(Lane, Item)]) -> Vec<(bool, u32)> {
        rows.iter().map(|(l, i)| (*l == Lane::Fold, i.id)).collect()
    }

    fn drawn(all: &[Item], rows: &[(Lane, Item)], width: u16) -> Vec<String> {
        let seen = Seen {
            all,
            sessions: &[],
            boot: 7,
            flags: &HashMap::new(),
            now: 0,
            t: &crate::theme::DRACULA,
        };
        let out = draw(rows, 0, width, &seen);
        assert_eq!(out.rows.len(), rows.len(), "a line for each row");
        assert!(out.lines.iter().all(|l| l.width() <= width as usize));
        out.lines.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn finished_items_and_features_fold_and_open() {
        let all = items();
        assert_eq!(
            ids(&listed(&all, &[])),
            [
                (false, 1),
                (true, 1),
                (false, 2),
                (false, 3),
                (false, 6),
                (true, 8)
            ]
        );
        assert_eq!(
            ids(&listed(&all, &[1])),
            [
                (false, 1),
                (true, 1),
                (false, 2),
                (false, 3),
                (false, 4),
                (false, 5),
                (false, 6),
                (true, 8)
            ]
        );
        assert_eq!(
            ids(&listed(&all, &[FINISHED]))[5..],
            [(true, 8), (false, 8)]
        );
        assert_eq!(fold_of(1, &all), 1);
        assert_eq!(fold_of(8, &all), FINISHED);
    }

    #[test]
    fn a_search_keeps_whole_features_and_hides_nothing() {
        let all = items();
        let lane = |i: &Item| crate::backlog::lane(i, &[], &[], 7);
        let found = rows(&all, |i| i.id == 5, None, lane);
        assert_eq!(ids(&found), [1, 2, 3, 4, 5, 6].map(|i| (false, i)));
        assert_eq!(ids(&rows(&all, |i| i.id == 9, None, lane)), [(false, 8)]);
    }

    #[test]
    fn a_feature_is_drawn_as_a_tree_under_its_progress() {
        let all = items();
        let lines = drawn(&all, &listed(&all, &[]), 60);
        assert!(lines[0].contains("item 1 #1  ━━━━──  4/6"), "{lines:#?}");
        assert_eq!(lines[1].trim_end(), " ├ ▸ 2 finished");
        assert!(lines[2].starts_with(" ├ ✓ item 2 "), "{lines:#?}");
        assert!(lines[3].starts_with(" │ └ ▸ item 3 "), "{lines:#?}");
        assert!(lines[3].contains("next up"), "{lines:#?}");
        assert!(lines[4].starts_with(" └ ○ item 6 "), "{lines:#?}");
        assert_eq!(lines[6].trim_end(), " ▸ 1 finished feature");
        let open = drawn(&all, &listed(&all, &[1, FINISHED]), 60);
        assert_eq!(open[1].trim_end(), " ├ ▾ 2 finished");
        assert!(open.iter().any(|l| l.contains("▾ 1 finished feature")));
        // However wide: nothing runs over, and the number stays.
        for width in [30, 56, 72, 99] {
            let lines = drawn(&all, &listed(&all, &[1]), width);
            assert!(lines[3].contains("#3"), "{width}: {lines:#?}");
        }
    }

    #[test]
    fn a_row_says_what_it_waits_for_and_what_merges_first() {
        let mut all = items();
        all[2].pr = Some("https://github.com/o/r/pull/76".into());
        let mut waits = item(10, &[3], Open);
        all.push(waits.clone());
        waits.id = 11;
        waits.number = 11;
        waits.pr = Some("https://github.com/o/r/pull/77".into());
        all.push(waits);
        let lines = drawn(&all, &listed(&all, &[]), 72).join("\n");
        assert!(lines.contains("PR #76 open"), "{lines}");
        assert!(
            lines.contains("◌ item 10") && lines.contains("after #3 "),
            "{lines}"
        );
        assert!(lines.contains("merge after #3"), "{lines}");
        // A piece the user keeps, at any width.
        let waits = all.iter_mut().find(|i| i.id == 10).unwrap();
        (waits.parent, waits.mine) = (Some(1), true);
        for width in [56, 72, 99] {
            let lines = drawn(&all, &listed(&all, &[]), width).join("\n");
            assert!(lines.contains("item 10 yours"), "{width}: {lines}");
        }
    }
}
