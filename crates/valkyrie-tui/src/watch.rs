//! Watch (backlog #378, #381): several sessions' work side by side, a tab of Work
//! (backlog #575), and `F` from the Inbox. `f` on a session watches it or stops; the daemon keeps which sessions
//! you watch (the wire calls it the board), so the web app's Watch tab shows the
//! same ones. Each tile is a session's state, what it says it's doing, and the
//! bottom of its screen, kept live. One tile has the keys: ↩ attaches it, 1-9
//! answer it when it asks, `/` writes a line to it. It's a view, not a layout:
//! tabs and splits stay as they are.

use crate::edit::LineEdit;
use crate::keysheet::Keys;
use crate::theme::{stand_icon, stand_word};
use crate::{App, answerable, fit, next_key, now_ms};
use ratatui::layout::Rect;
use ratatui::style::{self, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};
use std::collections::HashMap;
use valkyrie_proto::{BOARD_MAX, SessionId, SessionInfo};

/// Under this many columns the tiles stack; from it, two go side by side.
const SIDE_BY_SIDE: u16 = 100;

/// Between a line and its Enter: long enough that the two can't arrive as one
/// read, which an agent takes for a paste (the web app waits as long).
const ENTER_GAP: std::time::Duration = std::time::Duration::from_millis(150);

/// Watch's own state: which tile has the keys, and each tile's screen.
#[derive(Debug, Default)]
pub(crate) struct Page {
    /// The tile with the keys, by its place on Watch.
    pub(crate) focus: usize,
    /// A line being written to a tile (`/`): which session, and the text.
    typing: Option<(SessionId, LineEdit)>,
    /// The start of a character split across reads, while typing.
    partial: Vec<u8>,
    /// Inside a bracketed paste, while typing: its line breaks become spaces.
    paste: bool,
    /// Each tile's screen text, as last read.
    screens: HashMap<SessionId, String>,
    /// Where each tile was last drawn, for the mouse.
    hits: std::cell::RefCell<Vec<(Rect, SessionId)>>,
}

/// What a key on Watch asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Do {
    Close,
    Attach(SessionId),
    /// Type this digit into the session: an answer to what it asks.
    Answer(SessionId, u8),
    /// Stop watching it.
    Off(SessionId),
    /// Type this line into it, then Enter.
    Say(SessionId, String),
}

impl Page {
    /// Keys while Watch is open: j/k (or the arrows) move between tiles, ↩
    /// attaches one, 1-9 answer it, `/` writes a line to it, `f` stops watching
    /// it, Esc, `q` or `F` close.
    pub(crate) fn keys(&mut self, mut bytes: &[u8], tiles: &[SessionId]) -> Vec<Do> {
        let mut out = Vec::new();
        while !bytes.is_empty() {
            let key = next_key(bytes);
            let whole = key.len() == bytes.len();
            bytes = &bytes[key.len()..];
            if self.typing.is_some() {
                self.type_key(key, whole, &mut out);
                continue;
            }
            let n = tiles.len();
            self.focus = self.focus.min(n.saturating_sub(1));
            let here = tiles.get(self.focus).copied();
            match key {
                b"j" | b"l" | b"\t" | b"\x1b[B" | b"\x1bOB" | b"\x1b[C" | b"\x1bOC" if n > 0 => {
                    self.focus = (self.focus + 1) % n
                }
                b"k" | b"h" | b"\x1b[Z" | b"\x1b[A" | b"\x1bOA" | b"\x1b[D" | b"\x1bOD"
                    if n > 0 =>
                {
                    self.focus = (self.focus + n - 1) % n
                }
                b"\r" | b"\n" => out.extend(here.map(Do::Attach)),
                [d @ b'1'..=b'9'] => out.extend(here.map(|id| Do::Answer(id, d - b'0'))),
                b"f" => out.extend(here.map(Do::Off)),
                b"/" => self.typing = here.map(|id| (id, LineEdit::default())),
                b"\x1b" if whole => out.push(Do::Close),
                b"q" | b"F" | [0x03] => out.push(Do::Close),
                _ => {}
            }
        }
        out
    }

    /// A key while writing to a tile: ↩ sends the line, Esc drops it, a paste's
    /// line breaks are spaces, the rest edits it.
    fn type_key(&mut self, key: &[u8], whole: bool, out: &mut Vec<Do>) {
        let Some((id, text)) = &mut self.typing else {
            return;
        };
        match key {
            b"\x1b[200~" => self.paste = true,
            b"\x1b[201~" => self.paste = false,
            b"\r" | b"\n" | b"\t" if self.paste => text.insert(" "),
            b"\r" | b"\n" => {
                let line = text.text().trim().to_owned();
                if !line.is_empty() {
                    out.push(Do::Say(*id, line));
                }
                self.typing = None;
            }
            b"\x1b" if whole => self.typing = None,
            [0x03] => self.typing = None,
            [b] if *b >= 0x20 && *b != 0x7f => {
                let typed = crate::backlog::decode(&mut self.partial, key);
                text.insert(&typed);
            }
            _ => {
                text.key(key);
            }
        }
        if self.typing.is_none() {
            self.partial.clear();
            self.paste = false;
        }
    }

    /// The session a line is being written to, if one is.
    #[cfg(test)]
    pub(crate) fn typing_to(&self) -> Option<SessionId> {
        self.typing.as_ref().map(|(id, _)| *id)
    }

    /// Whether its keys are its own: nothing is being written to a tile, so `g`
    /// and `[ ]` are the sections' (backlog #575).
    pub(crate) fn at_list(&self) -> bool {
        self.typing.is_none()
    }

    /// The tile at a point, from the last draw.
    pub(crate) fn tile_at(&self, x: u16, y: u16) -> Option<SessionId> {
        self.hits
            .borrow()
            .iter()
            .find(|(r, _)| r.contains(ratatui::layout::Position::new(x, y)))
            .map(|&(_, id)| id)
    }
}

/// The sessions you watch, in the order you started watching them.
pub(crate) fn on_watch(sessions: &[SessionInfo]) -> Vec<&SessionInfo> {
    let mut on: Vec<&SessionInfo> = sessions.iter().filter(|s| s.board.is_some()).collect();
    on.sort_by_key(|s| (s.board, s.id));
    on
}

/// Where each of `n` tiles goes in `area`, and the rules between them: two
/// columns where there's room, else one; the odd tile out takes a whole row.
fn tile_areas(area: Rect, n: usize) -> (Vec<Rect>, Vec<Rect>) {
    let mut tiles = Vec::new();
    let mut rules = Vec::new();
    if n == 0 || area.width == 0 || area.height == 0 {
        return (tiles, rules);
    }
    let cols = if area.width >= SIDE_BY_SIDE && n > 1 {
        2
    } else {
        1
    };
    let rows = n.div_ceil(cols) as u16;
    // A rule's row between rows, a rule's column between columns.
    let height = area.height.saturating_sub(rows - 1) / rows;
    for row in 0..rows {
        let y = area.y + row * (height + 1);
        // The last row takes what the division left over.
        let h = if row + 1 == rows {
            area.bottom().saturating_sub(y)
        } else {
            height
        };
        if row > 0 {
            rules.push(Rect::new(area.x, y - 1, area.width, 1));
        }
        let first = row as usize * cols;
        let here = (n - first).min(cols) as u16;
        let width = area.width.saturating_sub(here - 1) / here;
        for col in 0..here {
            let x = area.x + col * (width + 1);
            let w = if col + 1 == here {
                area.right().saturating_sub(x)
            } else {
                width
            };
            if col > 0 {
                rules.push(Rect::new(x - 1, y, 1, h));
            }
            tiles.push(Rect::new(x, y, w, h));
        }
    }
    (tiles, rules)
}

impl App {
    /// The ids you watch, in the order you started watching them.
    pub(crate) fn watch_ids(&self) -> Vec<SessionId> {
        on_watch(&self.sessions).iter().map(|s| s.id).collect()
    }

    /// `f`: watches session `id`, or stops.
    pub(crate) async fn toggle_watch(&mut self, id: SessionId) {
        let Some(s) = self.sessions.iter().find(|s| s.id == id) else {
            return;
        };
        let on = s.board.is_none();
        let name = s.name.clone();
        match self.client.board(id, on).await {
            Ok(()) if on => self.say(format!("watching {name} · F shows it")),
            Ok(()) => self.say(format!("stopped watching {name}")),
            Err(e) => self.say(format!("{e:#}")),
        }
        self.refresh().await;
    }

    /// `F`: opens Watch.
    pub(crate) async fn open_watch(&mut self) {
        self.watch = Some(Page::default());
        self.load_watch().await;
    }

    /// Reads each tile's screen; a slow daemon keeps the last one.
    pub(crate) async fn load_watch(&mut self) {
        if self.watch.is_none() {
            return;
        }
        for id in self.watch_ids() {
            let dump = tokio::time::timeout(crate::PREVIEW_WAIT, self.client.dump(id)).await;
            if let (Ok(Ok(text)), Some(page)) = (dump, &mut self.watch) {
                page.screens.insert(id, text);
            }
        }
        if let Some(page) = &mut self.watch {
            let ids = on_watch(&self.sessions);
            page.screens.retain(|id, _| ids.iter().any(|s| s.id == *id));
        }
    }

    /// Keys while Watch is open.
    pub(crate) async fn watch_keys(&mut self, bytes: &[u8]) {
        let tiles = self.watch_ids();
        let Some(page) = &mut self.watch else {
            return;
        };
        for act in page.keys(bytes, &tiles) {
            match act {
                Do::Close => self.watch = None,
                Do::Attach(id) => {
                    self.park();
                    self.attach(id).await;
                    self.unpark_unless_attached();
                    return;
                }
                Do::Answer(id, n) => self.answer_on_watch(id, n),
                Do::Off(id) => self.toggle_watch(id).await,
                Do::Say(id, line) => self.say_to(id, line),
            }
        }
    }

    /// A press on Watch: a tile gets the keys; a press on the one that has
    /// them attaches it.
    pub(crate) async fn watch_mouse(&mut self, x: u16, y: u16) {
        let tiles = self.watch_ids();
        let Some(page) = &mut self.watch else {
            return;
        };
        let Some(id) = page.tile_at(x, y) else {
            return;
        };
        let place = tiles.iter().position(|&t| t == id);
        if place == Some(page.focus) {
            self.watch_keys(b"\r").await;
        } else if let Some(place) = place {
            page.focus = place;
        }
    }

    /// Types `line` into session `id`, then Enter a moment later.
    fn say_to(&mut self, id: SessionId, line: String) {
        let name = self
            .sessions
            .iter()
            .find(|s| s.id == id)
            .map_or_else(|| "it".to_owned(), |s| s.name.clone());
        if let Err(e) = self.client.input(id, line.into_bytes()) {
            return self.status = format!("couldn't write to {name}: {e:#}");
        }
        let client = self.client.clone();
        tokio::spawn(async move {
            tokio::time::sleep(ENTER_GAP).await;
            let _ = client.input(id, b"\r".to_vec());
        });
        self.status = format!("sent to {name}");
    }

    fn answer_on_watch(&mut self, id: SessionId, n: u8) {
        let Some(q) = self.queue.iter().find(|q| q.session == id) else {
            return self.say("1-9 answer a session that asks".into());
        };
        if !answerable(q) {
            return self.say("1-9 answer a session that asks".into());
        }
        let name = q.name.clone();
        match self.client.input(id, vec![b'0' + n]) {
            Ok(()) => self.status = format!("answered {name} with {n}"),
            Err(e) => self.status = format!("couldn't answer: {e:#}"),
        }
    }

    /// Watch over home, under the section strip.
    pub(crate) fn draw_watch(&self, frame: &mut ratatui::Frame, page: &Page) {
        let t = self.settings.theme;
        let rect = crate::section_rect(frame.area());
        frame.render_widget(Clear, rect);
        let tiles = on_watch(&self.sessions);
        let focus = page.focus.min(tiles.len().saturating_sub(1));
        let asks = tiles
            .get(focus)
            .and_then(|s| self.queue.iter().find(|q| q.session == s.id))
            .is_some_and(answerable);

        let title = Line::from(vec![
            " Watch ".fg(t.fg).bold(),
            format!("· {} of {BOARD_MAX} ", tiles.len()).fg(t.muted),
        ]);
        // Writing to a tile, the footer is the line being written.
        let footer = if let Some((id, text)) = &page.typing {
            let name = tiles
                .iter()
                .find(|s| s.id == *id)
                .map_or("it", |s| s.name.as_str());
            let keys = Keys::typing(format!("Write to {}", fit(name, 24)))
                .key("↩", "send")
                .key("esc", "drop it");
            crate::keysheet::say(&keys);
            let label = format!(" to {} ", fit(name, 24));
            let room = (rect.width as usize).saturating_sub(label.chars().count() + 4);
            let mut spans = vec![label.fg(t.accent).bold(), " ".into()];
            spans.extend(text.spans(room, t));
            Line::from(spans)
        } else {
            let keys = match tiles.get(focus) {
                Some(s) => Keys::page(format!("On {}", fit(&s.name, 28)))
                    .key("↩", "attach")
                    .key_if(asks, "1-9", "answer")
                    .key("/", "write to it")
                    .key("f", "stop watching"),
                None => Keys::default(),
            };
            let keys = keys.group("On Watch").key("[ ]", "tabs").moves().sections();
            crate::keysheet::footer(&keys, rect, t).left_aligned()
        };
        let block = crate::section_block(t).title(title).title_bottom(footer);
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        // A row between the title and the tiles.
        let inner = Rect {
            y: inner.y + 1,
            height: inner.height.saturating_sub(1),
            ..inner
        };

        page.hits.borrow_mut().clear();
        if tiles.is_empty() {
            let lines = vec![
                Line::from("Not watching anything.".fg(t.secondary())),
                Line::from(
                    format!(
                        "On Home, f on a session watches it here, beside the others ({BOARD_MAX} at most)."
                    )
                    .fg(t.muted),
                ),
            ];
            frame.render_widget(
                Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: true }),
                inner,
            );
            return;
        }
        let (areas, rules) = tile_areas(inner, tiles.len());
        for rule in rules {
            let glyph = if rule.height == 1 { "─" } else { "│" };
            let text: Vec<Line> = (0..rule.height)
                .map(|_| Line::from(glyph.repeat(rule.width as usize).fg(t.border)))
                .collect();
            frame.render_widget(Paragraph::new(text), rule);
        }
        let spin = (now_ms() / crate::SPIN_EVERY.as_millis() as u64) as usize;
        for (i, (s, area)) in tiles.iter().zip(areas).enumerate() {
            page.hits.borrow_mut().push((area, s.id));
            let screen = page.screens.get(&s.id).map_or("", String::as_str);
            self.draw_tile(frame, area, s, screen, i == focus, spin);
        }
    }

    /// One tile: its name and state on a line, what it's doing on the next, then
    /// the bottom of its screen. The one with the keys has its name on the
    /// selection.
    fn draw_tile(
        &self,
        frame: &mut ratatui::Frame,
        area: Rect,
        s: &SessionInfo,
        screen: &str,
        focused: bool,
        spin: usize,
    ) {
        let t = self.settings.theme;
        let width = area.width.saturating_sub(2) as usize;
        let stand = s.stands();
        let color = t.stand(stand);
        let tab = self
            .sessions
            .iter()
            .position(|x| x.id == s.id)
            .filter(|&i| i < 9)
            .map_or(String::new(), |i| format!("{} ", i + 1));
        let word = format!("  {}", stand_word(stand, s.status.state));
        let room = width.saturating_sub(tab.len() + 2 + word.chars().count());
        let mut name = fit(&s.name, room).fg(t.fg).bold();
        if s.auto_name {
            name = name.italic();
        }
        let mut head = Line::from(vec![
            if focused { "▌" } else { " " }.fg(t.accent).bold(),
            tab.fg(t.muted),
            format!("{} ", stand_icon(stand, spin)).fg(color),
            name,
            word.fg(color),
        ]);
        if focused {
            head = t
                .lift_faint(head)
                .style(style::Style::new().bg(t.selection));
        }
        // Its agent's wrap-up once a turn ended, else what it's doing; then any
        // status it published.
        let said = valkyrie_proto::wrap::shown(s.status.state, s.wrap.as_ref(), s.work.as_ref())
            .or_else(|| s.status.summary.clone())
            .unwrap_or_default();
        let mut doing: Vec<Span> = vec![" ".into()];
        let report = s.report.as_ref().map(|r| format!("  ▸ {r}"));
        let room = width.saturating_sub(report.as_ref().map_or(0, |r| r.chars().count()));
        doing.push(fit(&said, room).fg(t.secondary()));
        if let Some(r) = report {
            doing.push(r.fg(t.secondary()));
        }
        let mut lines = vec![head, Line::from(doing)];
        if let Some(overlap) = &s.overlap {
            lines.push(Line::from(vec![
                " ".into(),
                fit(overlap, width).fg(t.muted),
            ]));
        }
        let top = lines.len() as u16;
        frame.render_widget(
            Paragraph::new(lines),
            Rect {
                height: top.min(area.height),
                ..area
            },
        );

        // The bottom of its screen, in a recessed well, as the Inbox's preview has it.
        let well = Rect {
            y: area.y + top,
            height: area.height.saturating_sub(top),
            ..area
        };
        if well.height == 0 {
            return;
        }
        frame.render_widget(
            Block::new().style(style::Style::new().bg(t.recessed(t.bg))),
            well,
        );
        let text: Vec<&str> = screen.lines().collect();
        let end = text
            .iter()
            .rposition(|l| !l.trim().is_empty())
            .map_or(0, |i| i + 1);
        let start = end.saturating_sub(well.height as usize);
        let shade = if focused { t.secondary() } else { t.muted };
        let body: Vec<Line> = text[start..end]
            .iter()
            .map(|l| Line::from(format!(" {l}").fg(shade)))
            .collect();
        frame.render_widget(Paragraph::new(body), well);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_go_two_a_row_with_room_and_stack_without() {
        let wide = Rect::new(0, 0, 121, 41);
        let (tiles, rules) = tile_areas(wide, 4);
        assert_eq!(
            tiles,
            vec![
                Rect::new(0, 0, 60, 20),
                Rect::new(61, 0, 60, 20),
                Rect::new(0, 21, 60, 20),
                Rect::new(61, 21, 60, 20),
            ]
        );
        assert_eq!(rules.len(), 3);
        // Three: the third takes its whole row.
        let (tiles, _) = tile_areas(wide, 3);
        assert_eq!(tiles[2], Rect::new(0, 21, 121, 20));
        // Narrow: one column, a row each.
        let (tiles, rules) = tile_areas(Rect::new(0, 0, 80, 32), 3);
        assert_eq!(
            tiles,
            vec![
                Rect::new(0, 0, 80, 10),
                Rect::new(0, 11, 80, 10),
                Rect::new(0, 22, 80, 10),
            ]
        );
        assert_eq!(
            rules,
            vec![Rect::new(0, 10, 80, 1), Rect::new(0, 21, 80, 1)]
        );
        assert!(tile_areas(wide, 0).0.is_empty());
    }

    #[test]
    fn keys_move_round_the_tiles_and_act_on_the_one_with_them() {
        let mut page = Page::default();
        let tiles = [4, 7, 9];
        assert!(page.keys(b"j", &tiles).is_empty());
        assert_eq!(page.focus, 1);
        page.keys(b"jj", &tiles);
        assert_eq!(page.focus, 0, "j wraps round");
        page.keys(b"k", &tiles);
        assert_eq!(page.focus, 2);
        assert_eq!(page.keys(b"\r", &tiles), vec![Do::Attach(9)]);
        assert_eq!(page.keys(b"2", &tiles), vec![Do::Answer(9, 2)]);
        assert_eq!(page.keys(b"f", &tiles), vec![Do::Off(9)]);
        assert_eq!(page.keys(b"\x1b", &tiles), vec![Do::Close]);
        assert_eq!(page.keys(b"F", &tiles), vec![Do::Close]);
        // `/` writes a line to the tile with the keys; ↩ sends it, Esc drops it.
        assert!(page.keys(b"/fix it", &tiles).is_empty());
        assert_eq!(page.typing_to(), Some(9));
        assert_eq!(
            page.keys(b"\x7fs\r", &tiles),
            vec![Do::Say(9, "fix is".into())]
        );
        assert_eq!(page.typing_to(), None);
        page.keys(b"/j\x1b", &tiles);
        assert_eq!(page.typing_to(), None, "Esc drops the line");
        assert_eq!(page.focus, 2, "keys typed in the line don't move the focus");
        // A paste is one line; an empty one sends nothing.
        assert_eq!(
            page.keys(b"/\x1b[200~a\nb\x1b[201~\r", &tiles),
            vec![Do::Say(9, "a b".into())]
        );
        assert!(page.keys(b"/  \r", &tiles).is_empty());
        assert_eq!(
            page.keys("/é\r".as_bytes(), &tiles),
            vec![Do::Say(9, "é".into())]
        );
        // Nothing on it: keys that need a tile do nothing.
        let mut empty = Page::default();
        assert!(empty.keys(b"j\rf1/", &[]).is_empty());
        assert_eq!(empty.typing_to(), None);
    }

    #[test]
    fn watch_is_in_the_order_sessions_were_watched() {
        let s = |id: SessionId, board: Option<u64>| -> SessionInfo {
            let mut s: SessionInfo = serde_json::from_value(serde_json::json!({
                "id": id, "name": "s", "command": ["sh"], "cwd": "/",
                "pid": null, "created_unix": 0, "title": null, "clients": 0, "exited": null,
            }))
            .unwrap();
            s.board = board;
            s
        };
        let sessions = [s(1, Some(30)), s(2, None), s(3, Some(10)), s(4, Some(20))];
        let ids: Vec<_> = on_watch(&sessions).iter().map(|s| s.id).collect();
        assert_eq!(ids, vec![3, 4, 1]);
    }
}
