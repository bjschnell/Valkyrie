//! The keys of the screen you're on, in a popup (backlog #763). No screen lists its
//! keys in its footer: it says what they are here as it draws (`footer`, `on_border`),
//! which leaves a faint `? keys` in their place, and `?` shows them all. A dialog or a
//! line being typed keeps its ↩ and esc in view. While you type, `?` is text, so the
//! pointer names the actions key (`^\`), which opens the popup there.
//!
//! Screens draw on one thread, the last drawn on top, so what the top one said last is
//! what the popup lists. `RowHits` records where rows landed the same way.

use crate::theme::Theme;
use ratatui::layout::Rect;
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};
use std::cell::RefCell;

/// What `?` does on the screen, and so what its footer shows.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A screen: only the pointer.
    #[default]
    Page,
    /// A dialog: its ↩ and esc, then the pointer if it has more.
    Dialog,
    /// Text is being typed, `?` too: as a dialog, the pointer naming the actions key.
    Typing,
}

/// A screen's keys, in groups: the selection's first, its main key on top.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Keys {
    kind: Kind,
    groups: Vec<(String, Vec<(String, String)>)>,
}

impl Keys {
    /// A screen's, starting with the group `on` ("On #12, ready").
    pub(crate) fn page(on: impl Into<String>) -> Self {
        Keys::default().group(on)
    }

    pub(crate) fn dialog(on: impl Into<String>) -> Self {
        Keys {
            kind: Kind::Dialog,
            ..Keys::page(on)
        }
    }

    pub(crate) fn typing(on: impl Into<String>) -> Self {
        Keys {
            kind: Kind::Typing,
            ..Keys::page(on)
        }
    }

    /// The keys after this are for `on`. A group left empty isn't shown.
    pub(crate) fn group(mut self, on: impl Into<String>) -> Self {
        self.groups.push((on.into(), Vec::new()));
        self
    }

    /// One more key. The first with a name keeps it: what a state adds goes before
    /// what's always there.
    pub(crate) fn key(mut self, key: impl Into<String>, does: impl Into<String>) -> Self {
        let (key, does) = (key.into(), does.into());
        let said = |(_, rows): &(String, Vec<(String, String)>)| rows.iter().any(|r| r.0 == key);
        if !self.groups.iter().any(said)
            && let Some((_, rows)) = self.groups.last_mut()
        {
            rows.push((key, does));
        }
        self
    }

    pub(crate) fn key_if(self, when: bool, key: &str, does: impl Into<String>) -> Self {
        if when { self.key(key, does) } else { self }
    }

    pub(crate) fn keys<K: Into<String>, D: Into<String>>(
        self,
        keys: impl IntoIterator<Item = (K, D)>,
    ) -> Self {
        keys.into_iter().fold(self, |all, (k, d)| all.key(k, d))
    }

    /// What every list has.
    pub(crate) fn moves(self) -> Self {
        self.key("j k", "move")
    }

    /// What every section has, after its own.
    pub(crate) fn sections(self) -> Self {
        self.key("g", "then a letter: go to a section")
            .key(",", "settings")
    }

    pub(crate) fn is_typing(&self) -> bool {
        self.kind == Kind::Typing
    }

    /// Every key and what it does, as one line, for tests.
    #[cfg(test)]
    pub(crate) fn said(&self) -> String {
        let all: Vec<String> = self.rows().map(|(k, d)| format!("{k} {d}")).collect();
        all.join(" · ")
    }

    fn rows(&self) -> impl Iterator<Item = &(String, String)> {
        self.groups.iter().flat_map(|(_, rows)| rows)
    }

    /// What the footer keeps in view: a dialog's ↩ and esc.
    fn kept(&self) -> Vec<&(String, String)> {
        match self.kind {
            Kind::Page => Vec::new(),
            _ => self
                .rows()
                .filter(|(k, _)| k == "↩" || k == "esc")
                .collect(),
        }
    }

    /// `? keys`, or the actions key's while you type. None where the footer already
    /// has every key, or where typing has no key to open the popup.
    fn pointer(&self, actions: Option<&str>) -> Option<String> {
        if self.kind != Kind::Page && self.kept().len() == self.rows().count() {
            return None;
        }
        match self.kind {
            Kind::Typing => actions.map(|k| format!("{k} keys")),
            _ => Some("? keys".into()),
        }
    }
}

/// What the last draw said, for the popup and for clicks.
#[derive(Debug, Default, Clone)]
pub(crate) struct Shown {
    /// The actions key's name, if it has one.
    actions: Option<String>,
    pub(crate) keys: Keys,
    pointer: Option<Rect>,
    /// Pointers under a dialog drawn over them: it has the keys now.
    covered: Vec<Rect>,
    /// The popup's box, and where each of its keys that can be clicked is.
    popup: Rect,
    rows: Vec<(Rect, Vec<u8>)>,
    /// How far the popup, or a session's actions, can scroll; 0 when all of it fits.
    pub(crate) over: u16,
}

impl Shown {
    pub(crate) fn pointer_at(&self, x: u16, y: u16) -> bool {
        self.pointer.is_some_and(|r| r.contains((x, y).into()))
    }

    /// The key a press on the popup stands for.
    pub(crate) fn row_at(&self, x: u16, y: u16) -> Option<Vec<u8>> {
        let hit = self.rows.iter().find(|(r, _)| r.contains((x, y).into()))?;
        Some(hit.1.clone())
    }

    pub(crate) fn in_popup(&self, x: u16, y: u16) -> bool {
        self.popup.contains((x, y).into())
    }
}

thread_local! {
    static SHOWN: RefCell<Shown> = RefCell::default();
}

/// A draw starts: nothing said yet. `actions` is the actions key's name.
pub(crate) fn begin(actions: Option<String>) {
    SHOWN.with_borrow_mut(|s| {
        *s = Shown {
            actions,
            ..Shown::default()
        };
    });
}

/// Every screen is drawn: takes away the pointers a dialog covers, and says what the
/// one on top has.
pub(crate) fn finish(frame: &mut ratatui::Frame) -> Shown {
    let shown = SHOWN.with_borrow_mut(std::mem::take);
    let area = frame.area();
    for r in &shown.covered {
        for at in r.intersection(area).positions() {
            frame.buffer_mut()[at].set_symbol(" ");
        }
    }
    shown
}

/// Records `keys` as the top screen's, its pointer ending at `right` on row `y`.
fn record(keys: &Keys, right: u16, y: u16) -> Option<String> {
    SHOWN.with_borrow_mut(|s| {
        let pointer = keys.pointer(s.actions.as_deref());
        let old = s.pointer.take();
        s.pointer = pointer.as_ref().map(|p| {
            let w = p.chars().count() as u16;
            Rect::new(right.saturating_sub(w), y, w, 1)
        });
        // A page drawn over another covers its footer; a dialog leaves it on show.
        s.covered.retain(|r| Some(*r) != s.pointer);
        s.covered
            .extend(old.filter(|r| Some(*r) != s.pointer && r.y != y));
        s.keys = keys.clone();
        pointer
    })
}

/// Says what the top screen's keys are when its last row is something else.
pub(crate) fn say(keys: &Keys) {
    SHOWN.with_borrow_mut(|s| {
        s.pointer = None;
        s.keys = keys.clone();
    });
}

/// What the last screen drawn in a test said its keys are.
#[cfg(test)]
pub(crate) fn said() -> String {
    SHOWN.with_borrow(|s| s.keys.said())
}

fn kept_spans(keys: &Keys, room: usize, t: &Theme) -> Vec<Span<'static>> {
    let mut used = 0;
    keys.kept()
        .into_iter()
        .map(|(k, d)| {
            [
                format!(" {k} ").fg(t.accent).bold(),
                format!("{d} ").fg(t.muted),
            ]
        })
        .take_while(|pair| {
            used += pair.iter().map(Span::width).sum::<usize>();
            used <= room
        })
        .flatten()
        .collect()
}

/// The footer on the last row of `rect`, which `keys`' screen fills.
pub(crate) fn footer(keys: &Keys, rect: Rect, t: &Theme) -> Line<'static> {
    let pointer = record(
        keys,
        rect.right().saturating_sub(1),
        rect.bottom().saturating_sub(1),
    );
    let width = rect.width as usize;
    let taken = pointer.as_ref().map_or(0, |p| p.chars().count() + 1);
    let mut spans = kept_spans(keys, width.saturating_sub(taken + 1), t);
    if let Some(p) = pointer {
        let used: usize = spans.iter().map(Span::width).sum();
        spans.push(" ".repeat(width.saturating_sub(used + taken)).into());
        spans.push(format!("{p} ").fg(t.muted));
    }
    Line::from(spans)
}

/// `block`, a dialog drawn at `rect`, with its ↩ and esc on its bottom border and the
/// pointer at the right end.
pub(crate) fn on_border(
    block: Block<'static>,
    keys: &Keys,
    rect: Rect,
    t: &Theme,
) -> Block<'static> {
    // `? keys ╯`: a column before the corner.
    let right = rect.right().saturating_sub(2);
    let pointer = record(keys, right, rect.bottom().saturating_sub(1));
    let taken = pointer.as_ref().map_or(0, |p| p.chars().count() + 2);
    let room = (rect.width as usize).saturating_sub(2 + taken);
    let block = block.title_bottom(Line::from(kept_spans(keys, room, t)).left_aligned());
    match pointer {
        Some(p) => block.title_bottom(Line::from(format!(" {p} ").fg(t.muted)).right_aligned()),
        None => block,
    }
}

/// What a click on the key named `name` types; `None` for one that stands for several.
fn typed(name: &str) -> Option<Vec<u8>> {
    Some(match name {
        "↩" => b"\r".to_vec(),
        "alt ↩" => b"\x1b\r".to_vec(),
        "esc" => b"\x1b".to_vec(),
        "tab" => b"\t".to_vec(),
        "shift-tab" => b"\x1b[Z".to_vec(),
        "space" => b" ".to_vec(),
        "⌫" => vec![0x7f],
        "→" => b"\x1b[C".to_vec(),
        _ => match name.as_bytes() {
            [c] if c.is_ascii_graphic() => vec![*c],
            [b'^', c] if c.is_ascii_lowercase() => vec![c & 0x1f],
            _ => return None,
        },
    })
}

/// How many rows `key` scrolls the popup, or a session's actions; 0 for any other key.
pub(crate) fn scroll_step(key: &[u8]) -> i16 {
    match key {
        b"j" | b"\x1b[B" | b"\x1bOB" => 1,
        b"k" | b"\x1b[A" | b"\x1bOA" => -1,
        b"\x1b[6~" => 10,
        b"\x1b[5~" => -10,
        _ => 0,
    }
}

/// The popup: bottom right over `body`, which dims, `top` rows scrolled off. `shown`
/// is what the screen under it said, and learns where the popup's keys landed.
pub(crate) fn draw(frame: &mut ratatui::Frame, body: Rect, shown: &mut Shown, top: u16, t: &Theme) {
    let typing = shown.keys.is_typing();
    let actions = shown.actions.clone().unwrap_or_else(|| "esc".into());
    let ends: Vec<(&str, &str)> = match typing {
        true => vec![(&actions, "close")],
        false => vec![("esc", "close"), ("?", "every key")],
    };
    // A dialog's esc is in view on its border, and here esc closes the popup.
    let hide_esc = shown.keys.kind == Kind::Dialog;
    let groups: Vec<_> = shown
        .keys
        .groups
        .iter()
        .map(|(on, rows)| {
            let rows: Vec<_> = rows
                .iter()
                .filter(|(k, _)| !(hide_esc && k == "esc"))
                .cloned()
                .collect();
            (on.clone(), rows)
        })
        .collect();
    (shown.popup, shown.rows, shown.over) = panel(frame, body, &groups, &ends, top, t);
}

/// The box itself, which a session's actions share: `groups` of keys under what
/// they're for, the first in bold, and `ends` on the border. Its place, where its
/// keys are, and how many rows didn't fit.
pub(crate) fn panel(
    frame: &mut ratatui::Frame,
    body: Rect,
    groups: &[(String, Vec<(String, String)>)],
    ends: &[(&str, &str)],
    top: u16,
    t: &Theme,
) -> (Rect, Vec<(Rect, Vec<u8>)>, u16) {
    crate::dim(frame, body, t);
    let name = |k: &str| k.chars().count();
    let rows = || groups.iter().flat_map(|(_, rows)| rows);
    let col = rows().map(|(k, _)| name(k) + 2).max().unwrap_or(0).max(8);
    let mut lines: Vec<(Line<'static>, Option<Vec<u8>>)> = Vec::new();
    let mut main = true;
    for (on, rows) in groups.iter().filter(|(_, rows)| !rows.is_empty()) {
        lines.push((Line::from(on.clone().fg(t.dim())), None));
        for (key, does) in rows {
            let does = does.clone();
            let line = Line::from(vec![
                format!(" {key}{}", " ".repeat(col - name(key)))
                    .fg(t.accent)
                    .bold(),
                match std::mem::take(&mut main) {
                    true => does.fg(t.fg).bold(),
                    false => does.fg(t.secondary()),
                },
            ]);
            lines.push((line, typed(key)));
        }
    }
    let fits = body.height.saturating_sub(2);
    let over = (lines.len() as u16).saturating_sub(fits);
    let top = top.min(over);
    let mut bottom: Vec<Span> = Vec::new();
    let more = (over > 0).then_some(("↑↓", "more"));
    for (k, d) in ends.iter().copied().chain(more) {
        bottom.push(format!(" {k} ").fg(t.accent).bold());
        bottom.push(format!("{d} ").fg(t.dim()));
    }
    let bottom = Line::from(bottom);
    // As wide as its longest line, with the border and the padding.
    let longest = lines.iter().map(|(l, _)| l.width()).max().unwrap_or(0);
    let width = (longest.max(bottom.width()) as u16 + 5).min(body.width);
    let height = (lines.len() as u16 + 2).min(body.height);
    let rect = Rect::new(
        body.right().saturating_sub(width + 1),
        body.bottom().saturating_sub(height),
        width,
        height,
    )
    .intersection(body);
    let block = crate::panel(Line::from(" Keys ".fg(t.fg).bold()), t, true).title_bottom(bottom);
    let inner = block.inner(rect);
    let mut hits = Vec::new();
    let mut shown = Vec::new();
    for (i, (line, bytes)) in lines
        .into_iter()
        .skip(top.into())
        .take(inner.height.into())
        .enumerate()
    {
        let at = Rect::new(inner.x, inner.y + i as u16, inner.width, 1);
        hits.extend(bytes.map(|b| (at, b)));
        shown.push(line);
    }
    frame.render_widget(Clear, rect);
    frame.render_widget(Paragraph::new(shown).block(block), rect);
    (rect, hits, over)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::DRACULA;

    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn at(width: u16) -> Rect {
        Rect::new(0, 3, width, 1)
    }

    #[test]
    fn a_screens_footer_is_only_where_the_keys_are() {
        begin(Some("^\\".into()));
        let keys = Keys::page("On #1").key("↩", "launch").key("esc", "back");
        let line = text(&footer(&keys, at(40), &DRACULA));
        assert_eq!(line, format!("{:>39} ", "? keys"));
    }

    #[test]
    fn a_dialog_keeps_enter_and_esc_and_typing_points_at_the_actions_key() {
        begin(Some("alt q".into()));
        let few = Keys::typing("Note").key("↩", "note").key("esc", "cancel");
        assert_eq!(
            text(&footer(&few, at(60), &DRACULA)),
            " ↩ note  esc cancel "
        );
        let more = few.clone().key("tab", "kind");
        let line = text(&footer(&more, at(60), &DRACULA));
        assert!(line.starts_with(" ↩ note  esc cancel ") && !line.contains("kind"));
        assert!(line.ends_with(" alt q keys "), "{line}");
        // With no key for the actions there's none to name.
        begin(None);
        assert!(!text(&footer(&more, at(60), &DRACULA)).contains("keys"));
    }

    #[test]
    fn a_narrow_footer_drops_words_before_the_pointer() {
        begin(Some("^\\".into()));
        let keys = Keys::dialog("x")
            .key("↩", "a rather long thing it does")
            .key("d", "drop")
            .key("esc", "back");
        let line = text(&footer(&keys, at(24), &DRACULA));
        assert!(
            line.ends_with("? keys ") && line.chars().count() <= 24,
            "{line}"
        );
    }

    #[test]
    fn the_first_with_a_name_keeps_it() {
        let keys = Keys::page("On #1")
            .key("a", "accept intent")
            .key("a", "accept");
        assert_eq!(keys.said(), "a accept intent");
    }

    #[test]
    fn a_click_types_the_key_it_names() {
        for (name, bytes) in [("x", &b"x"[..]), ("↩", b"\r"), ("^f", &[6]), ("[ ]", b"")] {
            assert_eq!(typed(name).unwrap_or_default(), bytes, "{name}");
        }
    }
}
