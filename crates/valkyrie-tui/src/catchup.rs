//! The catch-up over a pane whose session waits on you (backlog #761): its item, where
//! it got to, what it asks and what that frees up, on rows of its own, so nothing of
//! the program's is hidden. The web's is web/src/components/SessionWork.tsx.

use crate::keys::{Action, Key};
use crate::theme::Theme;
use crate::{App, backlog, fit, stage_cells};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;
use valkyrie_proto::catchup::{Asked, catch_up, waits};
use valkyrie_proto::{SessionId, Stand, session_work, tiles};

/// Where a pane with a catch-up is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    /// It waits on you; `typed` once you typed into it since.
    Asks { typed: bool },
    /// You typed, and its agent went back to work. Until you leave or it stops again.
    Answered,
}

/// A pane shorter than this has the item and what's asked only, and one shorter than
/// `SHORT_ROWS` nothing.
const ALL_ROWS: u16 = 18;
const SHORT_ROWS: u16 = 10;
const LABEL: usize = 11;

impl App {
    /// Brings each pane's catch-up in line with what its session waits for. The caller
    /// resizes the panes.
    pub(crate) fn follow_catch_ups(&mut self) {
        let on = self.pane_ids();
        self.catch_ups.retain(|id, _| on.contains(id));
        for id in on {
            let Some(info) = self.sessions.iter().find(|s| s.id == id) else {
                self.catch_ups.remove(&id);
                continue;
            };
            let was = self.catch_ups.get(&id).copied();
            let at_it = matches!(info.stands(), Stand::Working | Stand::Paused);
            let now = match was {
                Some(Phase::Asks { .. }) if waits(info) => was,
                _ if waits(info) => Some(Phase::Asks { typed: false }),
                Some(Phase::Asks { typed: true } | Phase::Answered) if at_it => {
                    Some(Phase::Answered)
                }
                _ => None,
            };
            match now {
                Some(phase) => self.catch_ups.insert(id, phase),
                None => self.catch_ups.remove(&id),
            };
        }
    }

    /// `bytes` of yours went to `id`.
    pub(crate) fn catch_up_typed(&mut self, id: SessionId, bytes: &[u8]) {
        // The terminal's own word that it has the keyboard, or hasn't.
        if matches!(bytes, b"" | b"\x1b[I" | b"\x1b[O") {
            return;
        }
        if let Some(Phase::Asks { typed }) = self.catch_ups.get_mut(&id) {
            *typed = true;
        }
    }

    /// What the catch-up leaves the program of its pane `r`.
    pub(crate) fn under_catch_up(&self, id: SessionId, r: Rect) -> Rect {
        let rows = match self.catch_up_lines(id, r).len() as u16 {
            0 => 0,
            // And the rule under them.
            n => n + 1,
        };
        Rect {
            y: r.y + rows,
            height: r.height - rows,
            ..r
        }
    }

    /// Draws it over the top of its whole pane `r`.
    pub(crate) fn draw_catch_up(&self, buf: &mut Buffer, id: SessionId, r: Rect) {
        let mut lines = self.catch_up_lines(id, r);
        if lines.is_empty() {
            return;
        }
        let rule = "─".repeat(r.width.into());
        lines.push(rule.fg(self.settings.theme.border).into());
        for (y, line) in (r.y..).zip(&lines) {
            let row = Rect::new(r.x, y, r.width, 1);
            buf.set_style(row, Style::new().bg(self.page_bg()));
            buf.set_line(row.x, row.y, line, row.width);
        }
    }

    /// Its rows in pane `r`, without the rule under them; none when it has no
    /// catch-up, nothing is known, or `r` has no room.
    fn catch_up_lines(&self, id: SessionId, r: Rect) -> Vec<Line<'static>> {
        let Some(phase) = self.catch_ups.get(&id) else {
            return Vec::new();
        };
        let Some(info) = self.sessions.iter().find(|s| s.id == id) else {
            return Vec::new();
        };
        if r.height < SHORT_ROWS {
            return Vec::new();
        }
        let t = self.settings.theme;
        let width = r.width as usize;
        let item = session_work(&self.items, self.boot(), id).item;
        let flags = self.flag_reasons();
        let flag = flags.get(&id).map(String::as_str);
        let said = catch_up(info, item, &self.items, &self.moves, flag);

        let mut lines = Vec::new();
        if let Some(item) = item {
            let seen = backlog::seen(&self.items, &self.sessions, self.boot(), &flags);
            let stage = tiles::on_item(info, &seen).and_then(|(_, stage)| stage);
            let stage = match stage {
                Some(at) => stage_cells(Some(&at), t),
                None => Span::default(),
            };
            let room = width.saturating_sub(LABEL + stage.width() + 1);
            let title = fit(&item.title, room);
            let gap = " ".repeat(room.saturating_sub(title.width()));
            lines.push(Line::from(vec![
                label(&format!("#{}", item.number), t),
                title.fg(t.fg).bold(),
                gap.into(),
                stage,
            ]));
        }
        let row = |name: &str, text: Span<'static>| Line::from(vec![label(name, t), text]);
        let fits = |text: &str| fit(text, width.saturating_sub(LABEL + 1));
        let whole = r.height >= ALL_ROWS;
        if let Some(done) = said.so_far.filter(|_| whole) {
            lines.push(row("so far", fits(&done).fg(t.fg)));
        }
        match (phase, said.asked) {
            (Phase::Answered, _) => {
                let now = match info.stands() {
                    Stand::Paused => "its agent goes on when its limit is over",
                    _ => "its agent is working again",
                };
                let mut line = row("answered", fits(now).fg(t.working));
                let key = self.settings.keys.get(Action::Needing).map(Key::label);
                if let Some((key, next)) = key.zip(self.next_named()) {
                    let left = width.saturating_sub(line.width() + 3 + key.width() + 7);
                    if left > 3 {
                        line.push_span("   ");
                        line.push_span(key.fg(t.accent).bold());
                        line.push_span(format!(" next: {}", fit(&next, left)).fg(t.muted));
                    }
                }
                lines.push(line);
            }
            (_, Some(Asked::You(text))) => {
                lines.push(row("asks you", fits(&text).fg(t.needs).bold()));
            }
            (_, Some(Asked::Stopped(text))) => {
                let color = match info.stands() {
                    Stand::Stopped => t.stopped,
                    _ => t.blocked,
                };
                lines.push(row("stopped", fits(&text).fg(color).bold()));
            }
            (_, None) => {}
        }
        if let Some(frees) = said.frees.filter(|_| whole) {
            lines.push(row("frees up", fits(&frees).fg(t.fg)));
        }
        lines
    }

    /// Who Alt-n goes to from here: its item's number, else its name.
    fn next_named(&self) -> Option<String> {
        let id = self.up_next()?;
        if let Some(item) = session_work(&self.items, self.boot(), id).item {
            return Some(format!("#{}", item.number));
        }
        let info = self.sessions.iter().find(|s| s.id == id)?;
        Some(info.name.clone())
    }
}

fn label(text: &str, t: &Theme) -> Span<'static> {
    format!(" {text:<width$}", width = LABEL - 1).fg(t.muted)
}

#[cfg(test)]
mod tests {
    use crate::App;
    use crate::tests::{Sent, answering_app, info, whole};
    use serde_json::json;
    use valkyrie_proto::{ClientMsg, Item, ServerMsg, SessionId, SessionInfo, Size};

    fn session(id: SessionId, stand: &str) -> SessionInfo {
        let mut s = info(id);
        s.name = format!("s{id}");
        s.stand = Some(serde_json::from_value(stand.into()).unwrap());
        s.wrap = serde_json::from_value(json!({"done": "Drew the page."})).unwrap();
        s
    }

    fn item(id: u32, title: &str, more: serde_json::Value) -> Item {
        let mut i = json!({"id": id, "number": id, "title": title, "status": "open",
            "project": "/app", "created": 1, "updated": 1, "boot": 0});
        for (k, v) in more.as_object().unwrap() {
            i[k] = v.clone();
        }
        serde_json::from_value(i).unwrap()
    }

    /// Session 1 on item 24, which waits on you, and session 2 on 31, next.
    async fn app(name: &str, size: (u16, u16)) -> (App, Sent, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("valk-catch-{name}-{}", std::process::id()));
        let sessions = vec![session(1, "needs_you"), session(2, "needs_you")];
        let (mut app, sent) = answering_app(&dir, sessions).await;
        app.fixed_size = Some(Size {
            cols: size.0,
            rows: size.1 - 1,
        });
        let boot = app.boot();
        let on = |id: u32| json!({"sessions": [id], "boot": boot});
        app.items = vec![
            item(24, "Choose alerts", on(1)),
            item(25, "Email settings", json!({"blocked_by": [24]})),
            item(31, "Sort orders", on(2)),
        ];
        push(&mut app, &["approve the mockups"]);
        app.refresh().await;
        app.switch_to(1).await;
        (app, sent, dir)
    }

    fn push(app: &mut App, asks: &[&str]) {
        let moves = asks.iter().map(|text| {
            serde_json::from_value(json!({"kind": "other", "text": text, "what": "",
                "door": {"to": "session", "id": 1}, "from": ["k"], "sessions": [1],
                "last_ms": 1}))
            .unwrap()
        });
        let moves = moves.collect();
        app.on_push(ServerMsg::Queue {
            items: Vec::new(),
            moves,
            replies: Vec::new(),
        })
        .unwrap();
    }

    fn stands(app: &mut App, stand: &str) {
        app.sessions[0] = session(1, stand);
        push(app, &[]);
    }

    /// The height of session 1's program.
    fn rows(app: &App) -> u16 {
        let sizes = app.pane_sizes();
        sizes.iter().find(|p| p.0 == 1).unwrap().1.rows
    }

    #[tokio::test]
    async fn says_what_it_was_about_on_rows_of_its_own_then_answered_and_who_is_next() {
        let (mut app, sent, dir) = app("run", (100, 30)).await;
        let screen = whole(&mut app, 100, 30);
        let at = screen.iter().position(|r| r.contains("#24 ")).unwrap();
        let text: Vec<&str> = screen[at..at + 4].iter().map(|r| r.trim()).collect();
        assert!(text[0].starts_with("#24       Choose alerts"), "{text:?}");
        assert!(text[0].ends_with('▫') || text[0].ends_with('▪'), "{text:?}");
        assert_eq!(text[1], "so far    Drew the page.");
        assert_eq!(text[2], "asks you  approve the mockups");
        assert_eq!(text[3], "frees up  1 piece: #25 Email settings");
        assert!(screen[at + 4].starts_with("────"), "{screen:#?}");
        assert!(
            !screen.concat().contains("Got to"),
            "the re-entry card says it again"
        );
        assert!(screen.last().unwrap().trim().ends_with("? keys"));
        let less = rows(&app);

        // Its agent went on by itself: nothing to say any more, and its rows come back.
        stands(&mut app, "working");
        assert_eq!(rows(&app), less + 5);
        assert!(!whole(&mut app, 100, 30).concat().contains("so far"));
        // The daemon reads on a task of its own.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(sent.lock().unwrap().iter().any(|m| {
            matches!(m, ClientMsg::Resize { session: 1, size, .. } if size.rows == less + 5)
        }));

        // Asked again and answered here: it stays, at the same size.
        app.sessions[0] = session(1, "needs_you");
        push(&mut app, &["approve the mockups"]);
        assert_eq!(rows(&app), less);
        app.on_input(b"\x1b[I".to_vec()).await;
        app.on_input(b"yes\r".to_vec()).await;
        stands(&mut app, "working");
        assert_eq!(rows(&app), less);
        let screen = whole(&mut app, 100, 30).join("\n");
        let want = "answered  its agent is working again   alt n next: #31";
        assert!(screen.contains(want), "{screen}");
        assert!(!screen.contains("asks you"), "{screen}");
        // Its turn ends with nothing for you.
        stands(&mut app, "resting");
        assert!(!whole(&mut app, 100, 30).concat().contains("answered"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn answered_goes_once_you_leave_and_focus_alone_is_no_answer() {
        let (mut app, _, dir) = app("leave", (100, 30)).await;
        app.on_input(b"\x1b[I".to_vec()).await;
        stands(&mut app, "working");
        assert!(!whole(&mut app, 100, 30).concat().contains("answered"));
        app.sessions[0] = session(1, "needs_you");
        push(&mut app, &["go?"]);
        app.on_input(b"y".to_vec()).await;
        stands(&mut app, "working");
        assert!(whole(&mut app, 100, 30).concat().contains("answered"));
        app.switch_to(2).await;
        app.sessions[0] = session(1, "working");
        app.switch_to(1).await;
        app.sessions[0] = session(1, "working");
        app.follow_catch_ups();
        assert!(!whole(&mut app, 100, 30).concat().contains("answered"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_short_pane_keeps_the_item_and_the_ask() {
        let (mut app, _, dir) = app("short", (80, 16)).await;
        let screen = whole(&mut app, 80, 16).join("\n");
        assert!(
            screen.contains("Choose alerts") && screen.contains("asks you"),
            "{screen}"
        );
        assert!(
            !screen.contains("so far") && !screen.contains("frees up"),
            "{screen}"
        );
        app.fixed_size = Some(Size { cols: 80, rows: 8 });
        assert_eq!(rows(&app), app.main_area().unwrap().height, "no room: none");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn without_an_item_or_a_wrap_up_it_guesses_nothing() {
        let (mut app, _, dir) = app("bare", (100, 30)).await;
        app.items.clear();
        app.sessions[0].wrap = None;
        app.sessions[0].status.summary = Some("I think it's done".into());
        let screen = whole(&mut app, 100, 30).join("\n");
        assert!(screen.contains("asks you  approve the mockups"), "{screen}");
        for no in ["so far", "frees up", "I think", "#24"] {
            assert!(!screen.contains(no), "{no}: {screen}");
        }
        push(&mut app, &[]);
        assert_eq!(
            rows(&app),
            app.main_area().unwrap().height,
            "nothing known: no rows"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
