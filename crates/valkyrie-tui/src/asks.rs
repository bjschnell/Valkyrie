//! What an agent asks you to accept (backlog #745), where it asks: a line over its
//! session's bar, and the thing itself in a dialog that has the answer's keys. Needs
//! you opens the same dialog. The web's is web/src/components/Asks.tsx.

use crate::edit::LineEdit;
use crate::theme::Theme;
use crate::{Action, App, Key, docs, fit, intent, keysheet, markdown, mouse, next_key, refine};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{self, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph, Widget, Wrap};
use std::cell::Cell;
use std::time::{Duration, Instant};
use valkyrie_proto::{AskOf, AskShown, Move};

/// How long a changed one is on screen before `a`, meant for the last, counts.
const SETTLE: Duration = Duration::from_secs(1);
/// Longest note with a "not yet", as the daemon keeps it.
const NOTE_MAX: usize = 1000;

#[derive(Debug)]
pub(crate) struct Dialog {
    shown: AskShown,
    /// It took the place of the one being read, then.
    newer: Option<Instant>,
    /// The note with a "not yet", as it's typed.
    note: Option<LineEdit>,
    /// The first row of the text on show, and the last that can be.
    top: Cell<u16>,
    last: Cell<u16>,
    page: Cell<u16>,
}

/// What a key in the dialog asks for.
#[derive(Debug, PartialEq, Eq)]
enum Do {
    Close,
    Keys,
    Answer { accept: bool, note: String },
}

fn name(of: AskOf) -> &'static str {
    match of {
        AskOf::Item { .. } => "item",
        AskOf::Intent { .. } => "intent",
        AskOf::Plan { .. } => "plan",
    }
}

/// What `a` on its row opens.
pub(crate) fn reads(of: AskOf) -> &'static str {
    match of {
        AskOf::Item { .. } => "read item",
        AskOf::Intent { .. } => "read intent",
        AskOf::Plan { .. } => "read plan",
    }
}

impl Dialog {
    fn new(shown: AskShown) -> Self {
        Self {
            shown,
            newer: None,
            note: None,
            top: Cell::new(0),
            last: Cell::new(0),
            page: Cell::new(1),
        }
    }

    fn change(&self) -> bool {
        let of = self.shown.ask.of;
        let item = self.shown.item.as_ref();
        matches!(of, AskOf::Intent { .. }) && item.is_some_and(|i| i.intent_change().is_some())
    }

    /// `accept intent and 2 pieces`.
    fn accepts(&self) -> String {
        let pieces = match self.shown.pieces.len() {
            0 => String::new(),
            1 => " and 1 piece".into(),
            n => format!(" and {n} pieces"),
        };
        match self.change() {
            true => format!("accept change{pieces}"),
            false => format!("accept {}{pieces}", name(self.shown.ask.of)),
        }
    }

    fn title(&self) -> &'static str {
        match self.shown.ask.of {
            AskOf::Item { .. } => "Item to accept",
            AskOf::Intent { .. } if self.change() => "Change to the intent to accept",
            AskOf::Intent { .. } => "Draft intent to accept",
            AskOf::Plan { .. } => "Plan to accept",
        }
    }

    /// `#31`, or `doc 18`.
    fn number(&self) -> String {
        match (&self.shown.item, self.shown.ask.of) {
            (Some(i), _) => format!("#{}", i.number),
            (None, AskOf::Plan { id }) => format!("doc {id}"),
            (None, _) => String::new(),
        }
    }

    fn scroll(&self, by: i32) {
        let to = i32::from(self.top.get()) + by;
        let to = to.clamp(0, i32::from(self.last.get()));
        self.top.set(to as u16);
    }

    /// `actions`: the actions key, which opens the keys while you type.
    fn keys(&mut self, mut bytes: &[u8], actions: Option<&[u8]>) -> Option<Do> {
        while !bytes.is_empty() {
            let key = next_key(bytes);
            let whole = key.len() == bytes.len();
            bytes = &bytes[key.len()..];
            if let Some(note) = &mut self.note {
                match key {
                    b"\r" | b"\n" => {
                        let note = note.text().trim().to_owned();
                        return Some(Do::Answer {
                            accept: false,
                            note,
                        });
                    }
                    b"\x1b" if whole => self.note = None,
                    [0x03] => self.note = None,
                    _ if note.key(key) => {}
                    [c, ..] if *c >= 0x20 => {
                        // As much text as came with it, so a paste keeps its letters whole.
                        let more = bytes.iter().take_while(|b| **b >= 0x20 && **b != 0x7f);
                        let more = more.count();
                        let mut typed = key.to_vec();
                        typed.extend(&bytes[..more]);
                        bytes = &bytes[more..];
                        note.insert(&String::from_utf8_lossy(&typed));
                        note.truncate(NOTE_MAX);
                    }
                    _ => {}
                }
                continue;
            }
            match key {
                b"a" if self.newer.is_none_or(|at| at.elapsed() >= SETTLE) => {
                    return Some(Do::Answer {
                        accept: true,
                        note: String::new(),
                    });
                }
                b"d" => self.note = Some(LineEdit::new("")),
                b"j" | b"\x1b[B" | b"\x1bOB" => self.scroll(1),
                b"k" | b"\x1b[A" | b"\x1bOA" => self.scroll(-1),
                b" " | b"\x1b[6~" => self.scroll(i32::from(self.page.get())),
                b"\x1b[5~" => self.scroll(-i32::from(self.page.get())),
                b"g" => self.top.set(0),
                b"G" => self.top.set(self.last.get()),
                b"?" => return Some(Do::Keys),
                b"q" | [0x03] => return Some(Do::Close),
                b"\x1b" if whole => return Some(Do::Close),
                key if Some(key) == actions => return Some(Do::Close),
                _ => {}
            }
        }
        None
    }

    /// The thing itself, in `width` columns.
    fn text(&self, width: u16, t: &Theme) -> Vec<Line<'static>> {
        let AskShown {
            ask,
            item,
            pieces,
            doc,
        } = &self.shown;
        match (ask.of, item, doc) {
            (AskOf::Plan { .. }, _, Some(doc)) => {
                let text = docs::body(doc.text.as_deref().unwrap_or_default());
                markdown::render(&text, width, t).lines
            }
            (AskOf::Item { .. }, Some(item), _) => {
                let mut out = markdown::render(&item.body, width, t).lines;
                if item.body.trim().is_empty() {
                    out = vec!["Only a title: nothing more was written.".fg(t.muted).into()];
                }
                if !item.attachments.is_empty() {
                    out.push(Line::default());
                    out.push("Files with it".fg(t.muted).into());
                    let names = item.attachments.iter().filter_map(|p| p.file_name());
                    out.extend(names.map(|n| format!("  {}", n.to_string_lossy()).fg(t.fg).into()));
                }
                if item.intent_draft.is_some() {
                    out.push(Line::default());
                    let after = "Its draft intent is asked about after this.";
                    out.push(after.fg(t.muted).into());
                }
                out
            }
            (AskOf::Intent { .. }, Some(item), _) => {
                let mut out = intent::draft_lines(item, t);
                let mut all = pieces.clone();
                all.push((**item).clone());
                out.extend(refine::piece_lines(item, &all, t));
                out
            }
            _ => Vec::new(),
        }
    }

    fn meta(&self, now: u64) -> String {
        let ask = &self.shown.ask;
        let mut said = Vec::new();
        if let Some(i) = self.shown.item.as_ref() {
            let repo = i.project.as_ref().and_then(|p| p.file_name());
            said.extend(repo.map(|r| r.to_string_lossy().into_owned()));
            if matches!(ask.of, AskOf::Item { .. }) {
                said.push(i.kind.as_str().to_owned());
                said.push(i.priority.as_str().to_owned());
            }
        } else {
            said.push(self.number());
        }
        if !ask.by.is_empty() {
            said.push(format!("by {}", ask.by));
        }
        said.push(crate::age(ask.at * 1000, now));
        said.join(" · ")
    }

    fn shown_keys(&self) -> keysheet::Keys {
        match self.note {
            Some(_) => keysheet::Keys::typing("Not yet")
                .key("↩", "send")
                .key("esc", "cancel"),
            None => keysheet::Keys::dialog(self.title())
                .key("a", self.accepts())
                .key("d", "not yet, with a note if you like")
                .key("j k", "scroll")
                .key("space", "a page on")
                .key("g G", "top · end")
                .key("esc", "back"),
        }
    }

    fn draw(&self, frame: &mut Frame, now: u64, t: &Theme) {
        let over = frame.area();
        crate::dim(frame, over, t);
        let width = over.width.saturating_sub(4).min(84);
        let inner = width.saturating_sub(4);
        let what = match (&self.shown.item, &self.shown.doc) {
            (Some(i), _) => format!("#{} {}", i.number, i.title),
            (None, Some(d)) => d.title.clone(),
            _ => String::new(),
        };
        let by = match self.shown.ask.by.as_str() {
            "" => "the agent",
            by => by,
        };
        let mut head: Vec<Line> = Vec::new();
        let mut text = Vec::new();
        let mut foot = Vec::new();
        if let Some(note) = &self.note {
            head.push(Line::from(vec![
                format!("Anything {by} should know?").fg(t.fg).bold(),
                "  optional".fg(t.muted),
            ]));
            head.push(Line::default());
            head.push(Line::from(note.spans(inner as usize, t)));
        } else {
            if self.newer.is_some() {
                let said = format!(
                    "{by} changed this while you were reading, so nothing was accepted. This is the new version."
                );
                let rows = crate::comments::wrap(&said, inner as usize);
                head.extend(rows.into_iter().map(|l| Line::from(l.fg(t.needs))));
                head.push(Line::default());
            }
            let title = crate::comments::wrap(&what, inner as usize);
            head.extend(title.into_iter().map(|l| Line::from(l.fg(t.fg).bold())));
            let meta = fit(&self.meta(now), inner as usize);
            head.push(Line::from(meta.fg(t.muted)));
            head.push(Line::default());
            text = self.text(inner, t);
            foot = vec![
                Line::default(),
                Line::from(vec![
                    "a".fg(t.accent).bold(),
                    format!(" {}     ", self.accepts()).fg(t.fg),
                    "d".fg(t.accent).bold(),
                    " not yet".fg(t.fg),
                ]),
            ];
        }
        let all = rows(&text, inner);
        let fixed = (head.len() + foot.len()) as u16 + 2;
        let most = over.height.saturating_sub(2).max(fixed.min(over.height));
        let height = (fixed + all).min(most);
        let rect = Rect::new(
            over.x + over.width.saturating_sub(width) / 2,
            over.y + over.height.saturating_sub(height) / 2,
            width,
            height,
        );
        let mut room = height.saturating_sub(fixed);
        if room < all {
            // A row to say there's more.
            room = room.saturating_sub(1);
        }
        self.page.set(room.max(1));
        self.last.set(all.saturating_sub(room));
        self.top.set(self.top.get().min(self.last.get()));
        let (top, last) = (self.top.get(), self.last.get());

        frame.render_widget(Clear, rect);
        let title = match self.note {
            Some(_) => format!(" Not yet: {} ", self.number()),
            None => format!(" {} ", self.title()),
        };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(style::Style::new().fg(t.accent))
            .title(title.fg(t.fg).bold())
            .padding(Padding::horizontal(1))
            .style(style::Style::new().bg(t.panel).fg(t.fg));
        let block = keysheet::on_border(block, &self.shown_keys(), rect, t);
        let area = block.inner(rect);
        frame.render_widget(block, rect);
        let row = |y: u16, height: u16| {
            Rect::new(area.x, area.y + y, area.width, height).intersection(area)
        };
        let heads = head.len() as u16;
        frame.render_widget(Paragraph::new(head), row(0, heads));
        let read = Paragraph::new(text).wrap(Wrap { trim: false });
        frame.render_widget(read.scroll((top, 0)), row(heads, room));
        let mut at = heads + room;
        if room < all {
            let more = match last - top {
                0 => "the end: k goes back up".to_owned(),
                1 => "↓ 1 more line: j k, or the wheel".into(),
                n => format!("↓ {n} more lines: j k, or the wheel"),
            };
            frame.render_widget(Line::from(more.fg(t.muted)), row(at, 1));
            at += 1;
        }
        let feet = foot.len() as u16;
        frame.render_widget(Paragraph::new(foot), row(at, feet));
    }
}

/// How many rows `text` takes, wrapped to `width`.
fn rows(text: &[Line<'static>], width: u16) -> u16 {
    if width == 0 || text.is_empty() {
        return 0;
    }
    // A word that doesn't fit leaves less than a row empty, so twice covers it.
    let most: usize = text
        .iter()
        .map(|l| 2 * l.width().div_ceil(width as usize).max(1))
        .sum();
    let mut drawn = Buffer::empty(Rect::new(0, 0, width, most.min(6000) as u16));
    Paragraph::new(text.to_vec())
        .wrap(Wrap { trim: false })
        .render(drawn.area, &mut drawn);
    let written = drawn
        .content()
        .chunks(width as usize)
        .rposition(|r| r.iter().any(|c| c.symbol() != " "));
    written.map_or(0, |r| r as u16 + 1)
}

impl App {
    /// What waits to be accepted in the attached tab: the focused pane's first. All of
    /// its panes count, so moving between them doesn't resize them.
    fn asks_here(&self) -> Vec<&Move> {
        let mut out = Vec::new();
        let focused = self.view.as_ref().map(|v| v.id);
        let rest = self
            .pane_ids()
            .into_iter()
            .filter(|id| Some(*id) != focused);
        for id in focused.into_iter().chain(rest) {
            let here = |m: &&Move| m.ask.as_ref().is_some_and(|a| a.session == Some(id));
            out.extend(self.moves.iter().filter(here));
        }
        out
    }

    /// Whether the attached tab has its ask's line, a row of its own.
    pub(crate) fn ask_row(&self) -> bool {
        self.view.is_some() && !self.asks_here().is_empty()
    }

    /// The line over the bar: what's to accept, and the keys that open it.
    pub(crate) fn draw_ask_row(&self, frame: &mut Frame, row: Rect) {
        let asks = self.asks_here();
        let Some(m) = asks.first() else { return };
        let t = self.settings.theme;
        let more = match asks.len() - 1 {
            0 => String::new(),
            n => format!("+{n} more  "),
        };
        let actions = self.settings.keys.get(Action::Tabs).map(Key::label);
        let keys = actions.map(|k| format!("{k} a")).unwrap_or_default();
        let right = more.chars().count() + keys.chars().count() + " read it ".len();
        let head = format!(" ■ {}  ", m.text);
        let room = (row.width as usize).saturating_sub(head.chars().count() + right);
        let what = fit(&m.what, room);
        let gap = room.saturating_sub(Line::from(what.as_str()).width());
        let line = Line::from(vec![
            head.fg(t.accent).bold(),
            what.fg(t.fg),
            " ".repeat(gap).into(),
            more.fg(t.muted),
            keys.fg(t.accent).bold(),
            " read it ".fg(t.muted),
        ]);
        frame.render_widget(Clear, row);
        let panel = style::Style::new().bg(t.panel);
        frame.render_widget(Paragraph::new(line).style(panel), row);
    }

    /// Opens the ask its line names.
    pub(crate) async fn open_ask_here(&mut self) {
        let of = self
            .asks_here()
            .first()
            .and_then(|m| Some(m.ask.as_ref()?.of));
        if let Some(of) = of {
            self.open_ask(of).await;
        }
    }

    pub(crate) async fn open_ask(&mut self, of: AskOf) {
        match self.client.read_ask(of).await {
            Ok(shown) => {
                self.ask = Some(Dialog::new(shown));
                self.sync_paste();
            }
            Err(e) => self.say(format!("can't show it: {e:#}")),
        }
    }

    /// Needs you was pushed: an ask answered elsewhere closes here too.
    pub(crate) fn asks_pushed(&mut self) {
        let waits = |of: AskOf| {
            let asks = self.moves.iter().filter_map(|m| m.ask.as_ref());
            asks.map(|a| a.of).any(|a| a == of)
        };
        if self.ask.as_ref().is_some_and(|d| !waits(d.shown.ask.of)) {
            self.ask = None;
            self.sync_paste();
            self.say("it doesn't wait on you any more".into());
        }
        self.follow_catch_ups();
        // The line came or went, and the program has the rest of the screen.
        if self.view.is_some() {
            self.resize_panes();
        }
    }

    pub(crate) async fn ask_input(&mut self, mut bytes: Vec<u8>) {
        if let Some(cut) = mouse::unfinished(&bytes) {
            self.partial = bytes.split_off(cut);
        }
        let actions = self.settings.keys.get(Action::Tabs).map(Key::bytes);
        for input in mouse::split(&bytes) {
            let Some(dialog) = &mut self.ask else { return };
            let act = match input {
                mouse::Input::Mouse(m) => {
                    match m.kind {
                        mouse::MouseKind::WheelUp => dialog.scroll(-3),
                        mouse::MouseKind::WheelDown => dialog.scroll(3),
                        mouse::MouseKind::Press if self.shown_keys.pointer_at(m.x, m.y) => {
                            self.open_keys();
                        }
                        _ => {}
                    }
                    None
                }
                mouse::Input::Bytes(keys) => dialog.keys(&keys, actions.as_deref()),
            };
            match act {
                None => {}
                Some(Do::Close) => self.ask = None,
                Some(Do::Keys) => return self.open_keys(),
                // What was typed after an answer was for this one, not the next.
                Some(Do::Answer { accept, note }) => {
                    self.answer_ask(accept, note).await;
                    break;
                }
            }
        }
        self.sync_paste();
    }

    async fn answer_ask(&mut self, accept: bool, note: String) {
        let Some(dialog) = &mut self.ask else { return };
        let ask = &dialog.shown.ask;
        let (of, mark) = (ask.of, ask.mark.clone());
        let what = match (of, dialog.change()) {
            (AskOf::Item { .. }, _) => dialog.number(),
            (AskOf::Intent { .. }, true) => format!("{} change", dialog.number()),
            (AskOf::Intent { .. }, _) => format!("{} intent", dialog.number()),
            (AskOf::Plan { .. }, _) => format!("plan ({})", dialog.number()),
        };
        match self.client.answer_ask(of, mark, accept, note).await {
            Ok((_, Some(now))) => {
                // What was typed with a "not yet" is still there to send.
                dialog.shown = *now;
                dialog.newer = Some(Instant::now());
                dialog.top.set(0);
                dialog.note = None;
            }
            Ok((heard, None)) => {
                self.ask = None;
                let did = if accept { "accepted" } else { "not yet" };
                let heard = heard.map(|n| format!(". {n}")).unwrap_or_default();
                self.say(format!("{what} {did}{heard}"));
            }
            Err(e) => self.say(format!("can't: {e:#}")),
        }
    }

    pub(crate) fn draw_ask(&self, frame: &mut Frame) {
        if let Some(dialog) = &self.ask {
            dialog.draw(frame, crate::now_ms(), self.settings.theme);
        }
    }

    pub(crate) fn noting_ask(&self) -> bool {
        self.ask.as_ref().is_some_and(|d| d.note.is_some())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tests::{answering_app, info};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use serde_json::json;
    use valkyrie_proto::{Ask, ClientMsg, Door, Item, MoveKind, ServerMsg};

    const ITEM: AskOf = AskOf::Item { id: 31 };
    const INTENT: AskOf = AskOf::Intent { id: 24 };
    const PLAN: AskOf = AskOf::Plan { id: 18 };

    fn item(id: u32, title: &str, more: serde_json::Value) -> Item {
        let mut v = json!({
            "id": id, "number": id, "title": title, "status": "proposed", "kind": "feature",
            "project": "/r/shop", "created": 1, "updated": 1, "by": "claude",
        });
        v.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        serde_json::from_value(v).unwrap()
    }

    /// What the tests' daemon has for `of`: a changed one as `m2`.
    pub(crate) fn fake(of: AskOf, mark: &str) -> AskShown {
        let ask = Ask {
            of,
            session: Some(1),
            by: "claude".into(),
            at: crate::now_ms() / 1000 - 60,
            mark: mark.into(),
        };
        let mut shown = AskShown {
            ask,
            item: None,
            pieces: Vec::new(),
            doc: None,
        };
        match of {
            AskOf::Item { id } => {
                let body = match mark {
                    "m1" => "The page sorts by date only.",
                    _ => "Every column sorts now.",
                };
                shown.item = Some(Box::new(item(id, "Sort orders", json!({"body": body}))));
            }
            AskOf::Intent { id } => {
                let draft = json!({
                    "status": "open",
                    "intent_draft": {
                        "why": "all or nothing", "done_when": ["each has a switch"],
                        "by": "claude", "at": 1, "boot": 1, "session": 1,
                    },
                });
                shown.item = Some(Box::new(item(id, "Alerts", draft)));
                let of = json!({"parent": id, "filed_by": [1, 1]});
                shown.pieces = vec![item(25, "The page", of)];
            }
            AskOf::Plan { id } => {
                let steps: String = (1..=60).map(|n| format!("- step {n}\n")).collect();
                shown.doc = serde_json::from_value(json!({
                    "id": id, "key": "18", "title": "One switch each", "kind": "plan",
                    "path": "/d/18.md", "by": "claude", "created": "2026-01-15",
                    "text": format!("---\nvalk-id: 18\n---\n# Steps\n\n{steps}"),
                }))
                .unwrap();
            }
        }
        shown
    }

    pub(crate) fn asks(of: AskOf, text: &str, session: u32) -> Move {
        let mut ask = fake(of, "m1").ask;
        ask.session = Some(session);
        let (kind, door) = match of {
            AskOf::Item { id } => (MoveKind::Accept, Door::Item { id }),
            AskOf::Intent { id } => (MoveKind::Approve, Door::Item { id }),
            AskOf::Plan { id } => (MoveKind::Approve, Door::Doc { id }),
        };
        Move {
            kind,
            text: text.into(),
            what: "Sort orders".into(),
            door,
            from: Vec::new(),
            sessions: vec![session],
            marks: Vec::new(),
            last_ms: crate::now_ms(),
            since_ms: None,
            holds: 0,
            quiet: false,
            ask: Some(Box::new(ask)),
        }
    }

    fn push(app: &mut App, moves: Vec<Move>) {
        let queue = ServerMsg::Queue {
            items: Vec::new(),
            moves,
            replies: Vec::new(),
        };
        app.on_push(queue).unwrap();
    }

    fn screen(app: &mut App, w: u16, h: u16) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        let mut shown = keysheet::Shown::default();
        term.draw(|f| shown = app.draw_all(f)).unwrap();
        app.shown_keys = shown;
        let cells = term.backend().buffer().content.clone();
        cells
            .chunks(w as usize)
            .map(|r| r.iter().map(|c| c.symbol()).collect())
            .collect()
    }

    fn dir(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("valk-tui-ask-{name}-{}", std::process::id()))
    }

    fn answers(sent: &std::sync::Mutex<Vec<ClientMsg>>) -> Vec<(String, bool, String)> {
        let of = |m: &ClientMsg| match m {
            ClientMsg::AnswerAsk {
                mark,
                accept,
                comment,
                ..
            } => Some((mark.clone(), *accept, comment.clone())),
            _ => None,
        };
        sent.lock().unwrap().iter().filter_map(of).collect()
    }

    #[tokio::test]
    async fn a_line_over_the_bar_opens_it_and_a_accepts_what_was_read() {
        let dir = dir("line");
        let (mut app, sent) = answering_app(&dir, vec![info(1), info(2)]).await;
        app.view = Some(app.new_pane(1));
        let rows = app.session_size().unwrap().rows;
        let elsewhere = asks(PLAN, "accept plan (doc 18)", 2);
        push(&mut app, vec![elsewhere.clone()]);
        assert_eq!(app.session_size().unwrap().rows, rows, "not this one's");
        push(&mut app, vec![asks(ITEM, "accept #31", 1), elsewhere]);
        // The line has a row of its own, and nothing opens by itself.
        assert_eq!(app.session_size().unwrap().rows, rows - 1);
        assert!(app.ask.is_none());
        let drawn = screen(&mut app, 120, 30);
        let line = &drawn[28];
        assert!(line.starts_with(" ■ accept #31  Sort orders"), "{line}");
        assert!(line.trim_end().ends_with("^\\ a read it"), "{line}");

        assert!(app.session_on_top());
        app.on_input(b"\x1ca".to_vec()).await;
        // Else a picture beside the session is drawn over the dialog (backlog #771).
        assert!(!app.session_on_top());
        let drawn = screen(&mut app, 120, 30).join("\n");
        for said in [
            "Item to accept",
            "#31 Sort orders",
            "shop · feature · p2 · by claude · 1m",
            "sorts by date only",
            "a accept item     d not yet",
            "? keys",
        ] {
            assert!(drawn.contains(said), "no {said:?} on\n{drawn}");
        }
        // It changed since: shown again, and a second press meant for the first is dropped.
        app.on_input(b"a".to_vec()).await;
        app.on_input(b"a".to_vec()).await;
        let drawn = screen(&mut app, 120, 30).join("\n");
        assert!(drawn.contains("nothing was accepted"), "{drawn}");
        assert!(drawn.contains("Every column sorts now."), "{drawn}");
        assert_eq!(answers(&sent), [("m1".into(), true, String::new())]);
        app.ask.as_mut().unwrap().newer = Instant::now().checked_sub(SETTLE);
        app.on_input(b"a".to_vec()).await;
        assert_eq!(answers(&sent).last().unwrap().0, "m2");
        assert!(app.ask.is_none());
        push(&mut app, vec![]);
        assert_eq!(app.session_size().unwrap().rows, rows);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn needs_you_opens_the_same_dialog_and_never_accepts_unread() {
        let dir = dir("home");
        let (mut app, sent) = answering_app(&dir, vec![info(1)]).await;
        push(&mut app, vec![asks(INTENT, "accept intent for #24", 1)]);
        let at = |app: &App| {
            let rows = app.inbox_rows();
            let ask = |r: &crate::InboxRow| matches!(r, crate::InboxRow::Move(_));
            rows.iter().position(ask).unwrap()
        };
        for key in [b"\r", b"a"] {
            app.selected = at(&app);
            app.on_input(key.to_vec()).await;
            assert!(app.ask.is_some());
            assert!(answers(&sent).is_empty());
            let drawn = screen(&mut app, 100, 30).join("\n");
            for said in [
                "Draft intent to accept",
                "all or nothing",
                "- each has a switch",
                "#25 The page",
                "a accept intent and 1 piece",
            ] {
                assert!(drawn.contains(said), "no {said:?} on\n{drawn}");
            }
            // The keys popup is over it, and gives it back.
            app.on_input(b"?".to_vec()).await;
            assert!(app.keys_open);
            app.on_input(b"\x1b".to_vec()).await;
            assert!(!app.keys_open && app.ask.is_some());
            app.on_input(b"\x1b".to_vec()).await;
            assert!(app.ask.is_none());
        }
        // Answered on the web meanwhile.
        app.selected = at(&app);
        app.on_input(b"a".to_vec()).await;
        push(&mut app, vec![]);
        assert!(app.ask.is_none());
        assert!(app.status.contains("doesn't wait on you"), "{}", app.status);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn not_yet_takes_a_note_and_a_long_plan_scrolls_to_its_end() {
        let dir = dir("note");
        let (mut app, sent) = answering_app(&dir, vec![info(1)]).await;
        push(&mut app, vec![asks(PLAN, "accept plan (doc 18)", 1)]);
        app.open_ask(PLAN).await;
        let drawn = screen(&mut app, 80, 24).join("\n");
        assert!(drawn.contains("step 1") && !drawn.contains("valk-id"));
        assert!(drawn.contains("more lines: j k, or the wheel"), "{drawn}");
        assert!(drawn.contains("a accept plan"), "{drawn}");
        app.on_input(b"G".to_vec()).await;
        let drawn = screen(&mut app, 80, 24).join("\n");
        assert!(drawn.contains("step 60") && drawn.contains("the end"));
        app.on_input(b"gj".to_vec()).await;
        app.on_input(b"\x1b[<65;10;10M".to_vec()).await;
        assert_eq!(app.ask.as_ref().unwrap().top.get(), 4);

        // Letters are the note's, `a` and `?` too; esc goes back to reading.
        app.on_input(b"dno".to_vec()).await;
        app.on_input(b"\x1b".to_vec()).await;
        assert!(!app.noting_ask() && app.ask.is_some());
        app.on_input(b"d".to_vec()).await;
        app.on_input("\x1b[200~après a?\x1b[201~".as_bytes().to_vec())
            .await;
        let drawn = screen(&mut app, 80, 24).join("\n");
        assert!(drawn.contains("Not yet: doc 18"), "{drawn}");
        assert!(drawn.contains("Anything claude should know?"), "{drawn}");
        assert!(drawn.contains("après a?"), "{drawn}");
        app.ask.as_mut().unwrap().shown.ask.mark = "m2".into();
        app.on_input(b"\r".to_vec()).await;
        assert_eq!(answers(&sent), [("m2".into(), false, "après a?".into())]);
        assert!(
            app.status.contains("plan (doc 18) not yet"),
            "{}",
            app.status
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A proposal's toast pops just as you go to read this session's ask.
    #[tokio::test]
    async fn a_toast_never_takes_the_key_that_reads_it() {
        let dir = dir("toast");
        let (mut app, sent) = answering_app(&dir, vec![info(1)]).await;
        app.view = Some(app.new_pane(1));
        push(&mut app, vec![asks(ITEM, "accept #31", 1)]);
        app.items = vec![item(40, "Just filed", json!({}))];
        let ping = crate::Ping {
            proposal: Some(40),
            ..crate::Ping::notice("claude proposed #40", None)
        };
        app.toast = Some((ping, Instant::now()));
        app.on_input(b"\x1ca".to_vec()).await;
        assert!(app.ask.is_some());
        let changes = |m: &&ClientMsg| matches!(m, ClientMsg::ChangeItem { .. });
        assert_eq!(sent.lock().unwrap().iter().filter(changes).count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The row that reads an ask makes `^\\`'s panel too tall for 80x24: the arrows it
    /// names reach its last rows, and it opens from its top again (backlog #810).
    #[tokio::test]
    async fn the_arrows_scroll_the_actions_to_their_last_row() {
        let dir = dir("actions");
        let (mut app, sent) = answering_app(&dir, vec![info(1)]).await;
        app.view = Some(app.new_pane(1));
        push(&mut app, vec![asks(ITEM, "accept #31", 1)]);
        let on = json!({"status": "open", "boot": app.boot(), "sessions": [1]});
        let piece = json!({"status": "open", "boot": app.boot(), "parent": 31});
        app.items = vec![item(31, "Sort orders", on), item(32, "The page", piece)];
        let (first, last) = ("read what waits", "find a session");
        app.on_input(b"\x1c".to_vec()).await;
        // Shipping asks first, with a row of what it leaves.
        app.on_input(b"X".to_vec()).await;
        let drawn = screen(&mut app, 80, 24).join("\n");
        assert!(drawn.contains("↑↓ more"), "{drawn}");
        assert!(drawn.contains(first) && !drawn.contains(last), "{drawn}");

        for _ in 0..30 {
            app.on_input(b"\x1b[B".to_vec()).await;
        }
        let drawn = screen(&mut app, 80, 24).join("\n");
        assert!(drawn.contains(last) && app.tab_mode, "{drawn}");
        for _ in 0..30 {
            app.on_input(b"\x1bOA".to_vec()).await;
        }
        let drawn = screen(&mut app, 80, 24).join("\n");
        assert!(drawn.contains(first) && !drawn.contains(last), "{drawn}");

        // Closed while scrolled, it opens from its top; the session got no arrows.
        app.on_input(b"\x1b[B\x1b[B\x1b[B".to_vec()).await;
        app.on_input(b"\x1c".to_vec()).await;
        app.on_input(b"\x1c".to_vec()).await;
        let drawn = screen(&mut app, 80, 24).join("\n");
        assert!(drawn.contains("In this session"), "{drawn}");
        let typed = |m: &&ClientMsg| matches!(m, ClientMsg::Input { .. });
        assert_eq!(sent.lock().unwrap().iter().filter(typed).count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn it_fits_a_small_terminal() {
        for (w, h) in [(80, 24), (40, 12), (20, 6), (6, 3)] {
            for of in [ITEM, INTENT, PLAN] {
                let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
                let mut d = Dialog::new(fake(of, "m1"));
                let t = &crate::theme::VALKYRIE;
                term.draw(|f| d.draw(f, crate::now_ms(), t)).unwrap();
                d.note = Some(LineEdit::new("a long note that runs on and on"));
                term.draw(|f| d.draw(f, crate::now_ms(), t)).unwrap();
            }
        }
    }
}
