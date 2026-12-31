//! A session's diff, read beside it (backlog #314): `^\ C` on a session. Its
//! repo's changes since the last commit, untracked files included, as the web
//! app's Review page shows them: a list of files with their counts, `↩` reads
//! one's hunks with line numbers, esc comes back, then closes. It reloads as the
//! other pages do, so an agent's edits show up while you watch.

use std::cell::Cell;

use crate::next_key;
use crate::theme::Theme;
use ratatui::layout::{Position, Rect};
use ratatui::style::{self, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use unicode_width::UnicodeWidthChar;
use valkyrie_context::review::{Change, FileDiff, Review};

/// The diff page beside a session.
#[derive(Debug, Default)]
pub(crate) struct Page {
    review: Option<Review>,
    failed: Option<String>,
    cursor: usize,
    /// The file being read, by path, so a reload keeps it.
    reading: Option<String>,
    /// The first row on show of the file being read.
    top: Cell<usize>,
    /// Rows of the file as last drawn, and how many fit, for scrolling.
    rows: Cell<(usize, usize)>,
    /// Where the list's first file row was drawn, and the first file on it.
    list_at: Cell<(Rect, usize)>,
}

impl Page {
    /// What git said, or why it couldn't. A reload that failed keeps the diff it
    /// had; a file being read that's gone (committed, say) goes back to the list.
    pub(crate) fn loaded(&mut self, got: Result<Review, String>) {
        match got {
            Ok(review) => {
                let picked = self.picked().map(|f| f.path.clone());
                if let Some(p) = picked
                    && let Some(at) = review.files.iter().position(|f| f.path == p)
                {
                    self.cursor = at;
                }
                self.cursor = self.cursor.min(review.files.len().saturating_sub(1));
                if let Some(p) = &self.reading
                    && !review.files.iter().any(|f| &f.path == p)
                {
                    self.reading = None;
                    self.top.set(0);
                }
                self.review = Some(review);
                self.failed = None;
            }
            Err(e) => self.failed = Some(e),
        }
    }

    /// A file is open, not the list.
    pub(crate) fn reading(&self) -> bool {
        self.reading.is_some()
    }

    /// The keys for moving about in it, which a review run lists under its own.
    pub(crate) fn shown_rows(&self) -> Vec<(&'static str, &'static str)> {
        match self.reading() {
            true => vec![
                ("j k", "scroll"),
                ("space", "a page on"),
                ("b", "a page back"),
            ],
            false => vec![("↩", "read the file"), ("j k", "move")],
        }
    }

    fn shown_keys(&self) -> crate::keysheet::Keys {
        let (on, back) = match self.reading() {
            true => ("On this file", "back to the files"),
            false => ("On Changes", "close"),
        };
        crate::keysheet::Keys::page(on)
            .keys(self.shown_rows())
            .key("esc", back)
    }

    pub(crate) fn listed(&self) -> bool {
        self.review.is_some()
    }

    fn files(&self) -> &[FileDiff] {
        self.review
            .as_ref()
            .map(|r| r.files.as_slice())
            .unwrap_or_default()
    }

    fn picked(&self) -> Option<&FileDiff> {
        self.files().get(self.cursor)
    }

    fn read(&self) -> Option<&FileDiff> {
        let p = self.reading.as_ref()?;
        self.files().iter().find(|f| &f.path == p)
    }

    /// Keys while it has the keyboard; true when they close it.
    pub(crate) fn keys(&mut self, mut bytes: &[u8]) -> bool {
        while !bytes.is_empty() {
            let key = next_key(bytes);
            let whole = key.len() == bytes.len();
            bytes = &bytes[key.len()..];
            let closed = match self.reading.is_some() {
                true => self.reader_key(key, whole),
                false => self.list_key(key, whole),
            };
            if closed {
                return true;
            }
        }
        false
    }

    /// ↑/↓ (j/k) pick a file, ↩ reads it; esc or `q` closes.
    fn list_key(&mut self, key: &[u8], whole: bool) -> bool {
        let n = self.files().len();
        match key {
            b"k" | b"\x1b[A" | b"\x1bOA" => self.cursor = self.cursor.saturating_sub(1),
            b"j" | b"\x1b[B" | b"\x1bOB" => {
                self.cursor = (self.cursor + 1).min(n.saturating_sub(1))
            }
            b"g" => self.cursor = 0,
            b"G" => self.cursor = n.saturating_sub(1),
            b"\r" | b"\n" => self.open_picked(),
            b"\x1b" if whole => return true,
            b"q" | [0x03] => return true,
            _ => {}
        }
        false
    }

    /// j/k scroll a row, space and `b` a page, g/G to either end; esc or `q`
    /// goes back to the list.
    fn reader_key(&mut self, key: &[u8], whole: bool) -> bool {
        let page = self.rows.get().1.max(1) as isize;
        match key {
            b"j" | b"\x1b[B" | b"\x1bOB" => self.scroll(1),
            b"k" | b"\x1b[A" | b"\x1bOA" => self.scroll(-1),
            b" " | b"\x1b[6~" => self.scroll(page),
            b"b" | b"\x1b[5~" => self.scroll(-page),
            b"g" => self.top.set(0),
            b"G" => self.scroll(isize::MAX / 2),
            b"\x1b" if whole => self.back(),
            b"q" | [0x03] => self.back(),
            _ => {}
        }
        false
    }

    fn open_picked(&mut self) {
        if let Some(f) = self.picked() {
            self.reading = Some(f.path.clone());
            self.top.set(0);
        }
    }

    fn back(&mut self) {
        self.reading = None;
        self.top.set(0);
    }

    fn scroll(&self, by: isize) {
        let (rows, room) = self.rows.get();
        let last = rows.saturating_sub(room) as isize;
        let top = (self.top.get() as isize)
            .saturating_add(by)
            .clamp(0, last.max(0));
        self.top.set(top as usize);
    }

    /// The mouse wheel: the file being read scrolls; the list moves its pick.
    pub(crate) fn wheel(&mut self, down: bool, rows: i32) {
        let by = if down { rows } else { -rows } as isize;
        match self.reading.is_some() {
            true => self.scroll(by),
            false => {
                let n = self.files().len() as isize;
                let at = (self.cursor as isize + by).clamp(0, (n - 1).max(0));
                self.cursor = at as usize;
            }
        }
    }

    /// A click at (`x`, `y`): on a file in the list, it reads it.
    pub(crate) fn click(&mut self, x: u16, y: u16) {
        if self.reading.is_some() {
            return;
        }
        let (area, first) = self.list_at.get();
        if !area.contains(Position::new(x, y)) {
            return;
        }
        let at = first + usize::from(y - area.y);
        if at < self.files().len() {
            self.cursor = at;
            self.open_picked();
        }
    }

    pub(crate) fn draw_in(&self, frame: &mut ratatui::Frame, rect: Rect, t: &Theme) {
        frame.render_widget(Clear, rect);
        match self.read() {
            Some(f) => self.draw_file(frame, rect, f, t),
            None => self.draw_list(frame, rect, t),
        }
    }

    fn draw_list(&self, frame: &mut ratatui::Frame, rect: Rect, t: &Theme) {
        let inner = rect.width.saturating_sub(2) as usize;
        let mut top = vec![Line::default()];
        match (&self.review, &self.failed) {
            (None, Some(e)) => {
                let why = match e.contains("not a git") {
                    true => "This session's folder isn't a git repository.".to_owned(),
                    false => format!("Couldn't read the diff: {e} · trying again"),
                };
                top.push(fit(&why, inner).fg(t.needs).into());
            }
            (None, None) => top.push("Reading the diff…".fg(t.muted).into()),
            (Some(r), _) => {
                let (added, removed) = totals(&r.files);
                let mut about = Vec::new();
                if let Some(b) = &r.branch {
                    about.push(fit(&shown(b), inner / 2).fg(t.fg));
                    about.push(" · ".fg(t.muted));
                }
                about.push(plural(r.files.len(), "file").fg(t.fg));
                about.push(format!(" +{added}").fg(t.done));
                about.push(format!(" −{removed}").fg(t.blocked));
                top.push(Line::from(about));
                if r.files.is_empty() {
                    top.push(Line::default());
                    top.push("No changes since the last commit.".fg(t.muted).into());
                }
            }
        }
        top.push(Line::default());
        let footer = crate::keysheet::footer(&self.shown_keys(), rect, t);
        let block = page_block(footer, t);
        let body = block.inner(rect);
        let room = (body.height as usize).saturating_sub(top.len() + 1);
        let files = self.files();
        let skip = (self.cursor + 1).saturating_sub(room);
        let mut lines = top;
        let first_row = body.y + lines.len() as u16;
        for (i, f) in files.iter().enumerate().skip(skip).take(room) {
            lines.push(file_row(f, i == self.cursor, inner, t));
        }
        let omitted = self.review.as_ref().map_or(0, |r| r.omitted);
        if omitted > 0 {
            let more = format!(
                "{} not shown: too big for one look",
                plural(omitted, "more file")
            );
            lines.push(fit(&more, inner).fg(t.muted).into());
        }
        self.list_at.set((
            Rect::new(
                rect.x + 1,
                first_row,
                rect.width.saturating_sub(2),
                room.min(files.len().saturating_sub(skip)) as u16,
            ),
            skip,
        ));
        frame.render_widget(Paragraph::new(lines).block(block), rect);
    }

    fn draw_file(&self, frame: &mut ratatui::Frame, rect: Rect, f: &FileDiff, t: &Theme) {
        let inner = rect.width.saturating_sub(2) as usize;
        let mut head = vec![
            Line::default(),
            Line::from(vec![
                badge(f.status).fg(t.muted),
                " ".into(),
                fit(&shown(&f.path), inner.saturating_sub(16))
                    .fg(t.fg)
                    .bold(),
                format!(" +{}", f.added).fg(t.done),
                format!(" −{}", f.removed).fg(t.blocked),
            ]),
        ];
        if let Some(from) = &f.from {
            head.push(
                fit(&format!("from {}", shown(from)), inner)
                    .fg(t.muted)
                    .into(),
            );
        }
        head.push(Line::default());
        let body = body_lines(f, inner, t);
        let footer = crate::keysheet::footer(&self.shown_keys(), rect, t);
        let block = page_block(footer, t);
        let room = (block.inner(rect).height as usize).saturating_sub(head.len());
        self.rows.set((body.len(), room));
        // A reload or a narrower column may leave it past the end.
        self.scroll(0);
        let mut lines = head;
        lines.extend(body.into_iter().skip(self.top.get()).take(room));
        frame.render_widget(Paragraph::new(lines).block(block), rect);
    }
}

/// One file in the list: its change as a letter, its name and folder, its counts.
fn file_row(f: &FileDiff, here: bool, width: usize, t: &Theme) -> Line<'static> {
    let path = shown(&f.path);
    let (dir, name) = match path.rfind('/') {
        Some(at) => (path[..=at].to_owned(), path[at + 1..].to_owned()),
        None => (String::new(), path.clone()),
    };
    let counts = format!(" +{} −{}", f.added, f.removed);
    let room = width.saturating_sub(4 + counts.chars().count());
    let name = fit(&name, room);
    let dir = fit(&dir, room.saturating_sub(name.chars().count() + 1));
    let used = 4
        + name.chars().count()
        + if dir.is_empty() {
            0
        } else {
            dir.chars().count() + 1
        };
    let mut spans = vec![
        if here { "▌".fg(t.accent) } else { " ".into() },
        badge(f.status).fg(t.muted),
        "  ".into(),
        name.fg(t.fg),
    ];
    if !dir.is_empty() {
        spans.push(format!(" {dir}").fg(t.muted));
    }
    spans.push(
        " ".repeat(width.saturating_sub(used + counts.chars().count()))
            .into(),
    );
    spans.push(format!(" +{}", f.added).fg(t.done));
    spans.push(format!(" −{}", f.removed).fg(t.blocked));
    let line = Line::from(spans);
    match here {
        true => line.style(style::Style::new().bg(t.selection)),
        false => line,
    }
}

/// The change as the web app's badge says it.
fn badge(c: Change) -> &'static str {
    match c {
        Change::Modified => "M",
        Change::Added => "A",
        Change::Deleted => "D",
        Change::Renamed => "R",
        Change::Untracked => "U",
    }
}

/// What a row of a patch is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Hunk,
    Add,
    Del,
    Ctx,
    Note,
}

/// A patch's rows, each with the line number it has: the new one, or the old
/// one for a removed line. As `web/src/lib/diff.ts` reads them.
fn rows(patch: &str) -> Vec<(Kind, Option<usize>, String)> {
    let mut out = Vec::new();
    let (mut old, mut new) = (0usize, 0usize);
    for line in patch.split('\n') {
        if let Some((o, n, rest)) = hunk(line) {
            old = o;
            new = n;
            let about = rest.trim();
            let text = match about.is_empty() {
                true => format!("line {}", if new > 0 { new } else { old }),
                false => about.to_owned(),
            };
            out.push((Kind::Hunk, None, text));
        } else if let Some(text) = line.strip_prefix('+') {
            out.push((Kind::Add, Some(new), text.to_owned()));
            new += 1;
        } else if let Some(text) = line.strip_prefix('-') {
            out.push((Kind::Del, Some(old), text.to_owned()));
            old += 1;
        } else if let Some(text) = line.strip_prefix('\\') {
            out.push((Kind::Note, None, text.trim().to_owned()));
        } else if !out.is_empty() {
            let text = line.get(1..).unwrap_or_default().to_owned();
            out.push((Kind::Ctx, Some(new), text));
            old += 1;
            new += 1;
        }
    }
    out
}

/// `@@ -a,b +c,d @@ rest` as (a, c, rest).
fn hunk(line: &str) -> Option<(usize, usize, &str)> {
    let rest = line.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(" +")?;
    let (new, rest) = rest.split_once(" @@")?;
    let start = |s: &str| s.split(',').next()?.parse().ok();
    Some((start(old)?, start(new)?, rest))
}

/// The file's rows as lines `width` wide, long ones wrapped under their number.
fn body_lines(f: &FileDiff, width: usize, t: &Theme) -> Vec<Line<'static>> {
    let note = |s: &str| vec![Line::from(s.to_owned().fg(t.muted))];
    if f.binary {
        return note("Binary file.");
    }
    let rows = rows(&f.patch);
    if rows.is_empty() {
        return note(match f.status {
            Change::Renamed => "Renamed, unchanged.",
            _ => "No text changes.",
        });
    }
    const GUTTER: usize = 6;
    let text_room = width.saturating_sub(GUTTER + 2).max(8);
    let mut out = Vec::new();
    for (kind, n, text) in rows {
        let text = shown(&text.replace('\t', "    "));
        let (mark, color) = match kind {
            Kind::Add => ("+", t.done),
            Kind::Del => ("−", t.blocked),
            Kind::Ctx => (" ", t.fg),
            Kind::Hunk | Kind::Note => (" ", t.muted),
        };
        if kind == Kind::Hunk {
            out.push(Line::default());
            out.push(Line::from(fit(&format!("@@ {text}"), width).fg(t.dim())));
            continue;
        }
        for (i, part) in wrap(&text, text_room).into_iter().enumerate() {
            let number = match (i, n) {
                (0, Some(n)) => format!("{n:>5} "),
                _ => " ".repeat(GUTTER),
            };
            out.push(Line::from(vec![
                number.fg(t.muted),
                if i == 0 { mark.fg(color) } else { " ".into() },
                " ".into(),
                Span::from(part).fg(color),
            ]));
        }
    }
    if f.cut {
        out.push(Line::default());
        out.push("Cut here: the rest is too long to show.".fg(t.muted).into());
    }
    out
}

/// `text` in pieces at most `width` columns wide; an empty line is one piece.
pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w > width && used > 0 {
            out.push(String::new());
            used = 0;
        }
        out.last_mut().expect("one piece at least").push(c);
        used += w;
    }
    out
}

fn totals(files: &[FileDiff]) -> (usize, usize) {
    files
        .iter()
        .fold((0, 0), |(a, r), f| (a + f.added, r + f.removed))
}

/// What a repository holds, as it's safe to draw: no control characters, so
/// a file can't write escape sequences to your terminal.
fn shown(text: &str) -> String {
    valkyrie_context::shown(text, false)
}

/// The column's frame: its title on the first row, its keys on the last.
fn page_block(footer: Line<'static>, t: &Theme) -> ratatui::widgets::Block<'static> {
    crate::section_block(t)
        .title(" Changes ".fg(t.fg).bold())
        .title_bottom(footer.left_aligned())
}

fn plural(n: usize, what: &str) -> String {
    match n {
        1 => format!("1 {what}"),
        _ => format!("{n} {what}s"),
    }
}

fn fit(text: &str, max: usize) -> String {
    crate::fit(text, max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn file(path: &str, status: Change, patch: &str) -> FileDiff {
        FileDiff {
            path: path.into(),
            from: None,
            status,
            added: patch.lines().filter(|l| l.starts_with('+')).count(),
            removed: patch.lines().filter(|l| l.starts_with('-')).count(),
            binary: false,
            patch: patch.into(),
            cut: false,
        }
    }

    fn review(files: Vec<FileDiff>) -> Review {
        Review {
            root: "/r".into(),
            branch: Some("feat/x".into()),
            files,
            omitted: 0,
        }
    }

    fn screen(page: &Page, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        let t = crate::theme::DRACULA;
        term.draw(|f| page.draw_in(f, f.area(), &t)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    const PATCH: &str = "@@ -1,3 +1,3 @@ fn a()\n fn a() {\n-    1\n+    2\n }";

    #[test]
    fn numbers_rows_as_the_web_app_does() {
        let got = rows(PATCH);
        let kinds: Vec<(Kind, Option<usize>)> = got.iter().map(|(k, n, _)| (*k, *n)).collect();
        assert_eq!(
            kinds,
            [
                (Kind::Hunk, None),
                (Kind::Ctx, Some(1)),
                (Kind::Del, Some(2)),
                (Kind::Add, Some(2)),
                (Kind::Ctx, Some(3)),
            ]
        );
        assert_eq!(got[0].2, "fn a()");
        assert_eq!(rows("@@ -0,0 +1 @@\n+x")[0].2, "line 1");
    }

    #[test]
    fn lists_then_reads_then_goes_back_then_closes() {
        let mut page = Page::default();
        page.loaded(Ok(review(vec![
            file("src/a.rs", Change::Modified, PATCH),
            file("new.md", Change::Untracked, "@@ -0,0 +1,1 @@\n+hello"),
        ])));
        let s = screen(&page, 60, 14);
        assert!(s.contains("feat/x · 2 files +2 −1"), "{s}");
        assert!(s.contains("M  a.rs src/"), "{s}");
        assert!(s.contains("U  new.md"), "{s}");
        assert!(!page.keys(b"j\r"));
        let s = screen(&page, 60, 14);
        assert!(s.contains("U new.md +1 −0"), "{s}");
        assert!(s.contains("    1 + hello"), "{s}");
        assert!(!page.keys(b"\x1b"), "esc goes back to the list first");
        assert!(page.reading.is_none());
        assert!(page.keys(b"\x1b"), "then closes");
    }

    #[test]
    fn a_reload_keeps_the_file_or_goes_back_when_its_gone() {
        let mut page = Page::default();
        let a = || file("a.rs", Change::Modified, PATCH);
        let b = || file("b.rs", Change::Modified, PATCH);
        page.loaded(Ok(review(vec![a(), b()])));
        page.keys(b"j");
        page.loaded(Ok(review(vec![
            file("0.rs", Change::Added, PATCH),
            a(),
            b(),
        ])));
        assert_eq!(
            page.picked().unwrap().path,
            "b.rs",
            "the pick follows its file"
        );
        page.keys(b"\r");
        page.loaded(Err("git took too long".into()));
        assert_eq!(
            page.reading.as_deref(),
            Some("b.rs"),
            "a failed reload keeps it"
        );
        page.loaded(Ok(review(vec![a()])));
        assert!(page.reading.is_none(), "committed: back to the list");
        assert_eq!(page.cursor, 0);
    }

    #[test]
    fn draws_no_control_characters_from_the_repository() {
        let mut page = Page::default();
        page.loaded(Ok(review(vec![file(
            "evil\x1b]0;x\x07.md",
            Change::Untracked,
            "@@ -0,0 +1,1 @@\n+\x1b[2Jboom\tok",
        )])));
        let list = screen(&page, 60, 10);
        assert!(!list.contains('\x1b'), "{list:?}");
        page.keys(b"\r");
        let s = screen(&page, 60, 10);
        assert!(!s.contains('\x1b') && !s.contains('\x07'), "{s:?}");
        assert!(s.contains("[2Jboom    ok"), "{s}");
    }

    #[test]
    fn wraps_a_long_line_under_its_number_and_scrolls() {
        let long = "x".repeat(100);
        let patch = format!(
            "@@ -1,1 +1,40 @@\n+{long}\n{}",
            (2..=40)
                .map(|i| format!("+l{i}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        let mut page = Page::default();
        page.loaded(Ok(review(vec![file("a.rs", Change::Modified, &patch)])));
        page.keys(b"\r");
        let s = screen(&page, 50, 14);
        assert!(s.contains("    1 + xxxx"), "{s}");
        assert!(s.contains("        xxxx"), "the rest under it: {s}");
        page.keys(b"G");
        let s = screen(&page, 50, 14);
        assert!(s.contains("   40 + l40"), "{s}");
        page.keys(b"g");
        assert_eq!(page.top.get(), 0);
    }

    #[test]
    fn says_why_when_theres_no_repository() {
        let mut page = Page::default();
        page.loaded(Err("not a git repository: /tmp/x".into()));
        let s = screen(&page, 60, 8);
        assert!(s.contains("isn't a git repository"), "{s}");
        page.loaded(Ok(review(vec![])));
        let s = screen(&page, 60, 8);
        assert!(s.contains("No changes since the last commit."), "{s}");
    }

    #[test]
    fn a_click_on_a_file_reads_it() {
        let mut page = Page::default();
        page.loaded(Ok(review(vec![
            file("a.rs", Change::Modified, PATCH),
            file("b.rs", Change::Modified, PATCH),
        ])));
        screen(&page, 60, 14);
        let (area, _) = page.list_at.get();
        page.click(area.x + 2, area.y + 1);
        assert_eq!(page.reading.as_deref(), Some("b.rs"));
    }
}
