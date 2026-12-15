//! Find a session (backlog #420): every session in one list over the screen, to
//! type in and pick from, for when there are more than the tab strip has room
//! for. Rows are the Inbox's, in tab order. A dialog (rule 8): what's behind it
//! dims and the footer is its keys.

use ratatui::layout::Rect;
use ratatui::style::{self, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use valkyrie_proto::{SessionId, SessionInfo};

use crate::edit::LineEdit;
use crate::keys::{Action, Keymap};
use crate::theme::Theme;

/// The widest the dialog gets.
pub(crate) const MAX_WIDTH: u16 = 110;

pub(crate) struct Switcher {
    pub(crate) query: LineEdit,
    /// The selected row among the ones that match.
    pub(crate) cursor: usize,
    /// Where it was drawn last, for a click.
    pub(crate) rows_at: std::cell::Cell<Rect>,
    /// The first row shown, when the matches don't all fit.
    pub(crate) top: std::cell::Cell<usize>,
}

/// What a key in the dialog came to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Stay,
    Close,
    Attach(SessionId),
}

impl Switcher {
    /// Opened on `at`, the attached session's row, if there is one.
    pub(crate) fn new(at: usize) -> Self {
        Switcher {
            query: LineEdit::new(""),
            cursor: at,
            rows_at: std::cell::Cell::new(Rect::default()),
            top: std::cell::Cell::new(0),
        }
    }

    /// One key; `shown` is the sessions that match, in order. Letters type; the
    /// arrows, ^N ^P and the next and previous tab keys (Alt-j, Alt-k) move;
    /// Enter attaches; Esc, ^C or the key that opened it close it.
    pub(crate) fn key(&mut self, key: &[u8], shown: &[SessionId], keys: &Keymap) -> Outcome {
        let is = |action| keys.get(action).is_some_and(|k| k.bytes() == key);
        let n = shown.len();
        let mut step = |by: isize| {
            if n > 0 {
                self.cursor =
                    (self.cursor.min(n - 1) as isize + by).rem_euclid(n as isize) as usize;
            }
        };
        match key {
            b"\x1b" | [0x03] => return Outcome::Close,
            _ if is(Action::Sessions) => return Outcome::Close,
            b"\r" | b"\n" => {
                return match shown.get(self.cursor.min(n.saturating_sub(1))) {
                    Some(&id) => Outcome::Attach(id),
                    None => Outcome::Close,
                };
            }
            b"\x1b[B" | b"\x1bOB" | [0x0e] | b"\t" => step(1),
            b"\x1b[A" | b"\x1bOA" | [0x10] | b"\x1b[Z" => step(-1),
            _ if is(Action::NextTab) => step(1),
            _ if is(Action::PrevTab) => step(-1),
            _ if self.query.key(key) => self.cursor = 0,
            _ => {
                // Printable text types; other control keys and Alt chords do nothing.
                if let Ok(text) = std::str::from_utf8(key)
                    && !text.chars().any(char::is_control)
                {
                    self.query.insert(text);
                    self.cursor = 0;
                }
            }
        }
        Outcome::Stay
    }

    /// The dialog over `area`, its rows from `row` (a session's line `width`
    /// wide), with its keys on `footer`.
    pub(crate) fn draw(
        &self,
        frame: &mut ratatui::Frame,
        area: Rect,
        footer: Rect,
        rows: Vec<Line<'static>>,
        total: usize,
        t: &Theme,
    ) {
        let width = area.width.saturating_sub(4).min(MAX_WIDTH);
        // The query, a rule, the rows, and the border; at least one row.
        let room = area.height.saturating_sub(6).max(1) as usize;
        let height = (rows.len().clamp(1, room) + 4) as u16;
        let rect = Rect::new(
            area.x + area.width.saturating_sub(width) / 2,
            area.y + (area.height.saturating_sub(height) / 3).min(2),
            width,
            height.min(area.height),
        );
        frame.render_widget(Clear, rect);
        let block = crate::panel(
            Line::from(vec![
                " find a session ".fg(t.fg).bold(),
                format!("{} of {total} ", rows.len()).fg(t.dim()),
            ]),
            t,
            true,
        );
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        let mut query = vec!["› ".fg(t.accent).bold()];
        query.extend(self.query.spans(inner.width.saturating_sub(2) as usize, t));
        let mut lines = vec![
            Line::from(query),
            Line::from("─".repeat(inner.width as usize).fg(t.border)),
        ];
        let body = (inner.height as usize).saturating_sub(2);
        let cursor = self.cursor.min(rows.len().saturating_sub(1));
        // Scrolled just enough to keep the cursor in view.
        let mut top = self.top.get().min(cursor);
        if cursor >= top + body {
            top = cursor + 1 - body;
        }
        self.top.set(top);
        if rows.is_empty() {
            lines.push(Line::from(" no session matches".fg(t.dim())));
        }
        for (i, line) in rows.into_iter().enumerate().skip(top).take(body) {
            lines.push(if i == cursor {
                line.style(style::Style::new().bg(t.selection))
            } else {
                line
            });
        }
        self.rows_at.set(Rect {
            y: inner.y + 2,
            height: body as u16,
            ..inner
        });
        frame.render_widget(Paragraph::new(lines), inner);
        // The footer is the dialog's.
        let mut spans: Vec<Span> = Vec::new();
        for (key, what) in [("↩", "attach"), ("↑↓", "move"), ("esc", "back")] {
            spans.push(" ".into());
            spans.push(format!(" {key} ").fg(t.accent).bold());
            spans.push(format!("{what} ").fg(t.dim()));
        }
        frame.render_widget(Clear, footer);
        frame.render_widget(Paragraph::new(Line::from(spans)), footer);
    }

    /// The row a click at `(x, y)` lands on, among the ones that match.
    pub(crate) fn row_at(&self, x: u16, y: u16) -> Option<usize> {
        let rows = self.rows_at.get();
        rows.contains(ratatui::layout::Position::new(x, y))
            .then(|| self.top.get() + (y - rows.y) as usize)
    }
}

/// The first key in `bytes`: an escape sequence, Alt and a character (Esc with
/// more after it), a lone Esc, or one character, however many bytes it takes.
pub(crate) fn next_key(bytes: &[u8]) -> &[u8] {
    match bytes {
        [0x1b, b'[' | b'O', ..] => crate::next_key(bytes),
        [0x1b, c, ..] if *c != 0x1b => &bytes[..2],
        [b, ..] if *b >= 0xc0 => {
            let len = match b {
                0xf0.. => 4,
                0xe0.. => 3,
                _ => 2,
            };
            &bytes[..len.min(bytes.len())]
        }
        [] => bytes,
        _ => &bytes[..1],
    }
}

/// Whether every word of `query` is in the session's name, repo, folder, title,
/// line or status, ignoring case.
pub(crate) fn matches(s: &SessionInfo, query: &str) -> bool {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return true;
    }
    let mut hay = vec![s.name.clone(), s.cwd.display().to_string()];
    hay.extend(s.title.clone());
    hay.extend(s.status.summary.clone());
    hay.extend(s.report.clone());
    hay.push(s.status.agent.clone());
    let hay = hay.join("\n").to_lowercase();
    words.iter().all(|w| hay.contains(w.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: SessionId, name: &str, cwd: &str) -> SessionInfo {
        SessionInfo {
            id,
            name: name.into(),
            cwd: cwd.into(),
            ..crate::tests::info(id)
        }
    }

    #[test]
    fn every_word_matches_somewhere_ignoring_case() {
        let mut s = session(1, "fix-login", "/r/api");
        s.report = Some("tests 41/50".into());
        assert!(matches(&s, ""));
        assert!(matches(&s, "LOGIN api"));
        assert!(matches(&s, "41/50"));
        assert!(!matches(&s, "login web"));
    }

    #[test]
    fn keys_split_whole() {
        assert_eq!(next_key(b"\x1b/x"), b"\x1b/");
        assert_eq!(next_key(b"\x1b[Bx"), b"\x1b[B");
        assert_eq!(next_key("éx".as_bytes()), "é".as_bytes());
        assert_eq!(next_key(b"\x1b"), b"\x1b");
        assert_eq!(next_key(b"ab"), b"a");
    }

    #[test]
    fn keys_type_move_attach_and_close() {
        let keys = Keymap::default();
        let shown = [4, 7, 9];
        let mut sw = Switcher::new(0);
        assert_eq!(sw.key(b"\x1b[B", &shown, &keys), Outcome::Stay);
        assert_eq!(sw.key(b"\x1bj", &shown, &keys), Outcome::Stay);
        assert_eq!(sw.cursor, 2);
        // Down from the last goes round to the first.
        sw.key(b"\x1b[B", &shown, &keys);
        assert_eq!(sw.cursor, 0);
        sw.key(b"\x1bk", &shown, &keys);
        assert_eq!(sw.key(b"\r", &shown, &keys), Outcome::Attach(9));
        // Typing filters from the top; Backspace edits.
        sw.key(b"a", &shown, &keys);
        sw.key("é".as_bytes(), &shown, &keys);
        sw.key(&[0x7f], &shown, &keys);
        assert_eq!((sw.query.text(), sw.cursor), ("a", 0));
        assert_eq!(sw.key(b"\r", &[], &keys), Outcome::Close);
        assert_eq!(sw.key(b"\x1b/", &shown, &keys), Outcome::Close);
        assert_eq!(sw.key(b"\x1b", &shown, &keys), Outcome::Close);
    }
}
