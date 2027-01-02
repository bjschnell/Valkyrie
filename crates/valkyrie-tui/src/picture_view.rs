//! A session's picture, drawn by the TUI (backlog #771): in the docs column beside it,
//! as large as that holds, and over the session at full size. The text around it is
//! ratatui's; the picture goes to the terminal after each frame (`show_pictures`), and
//! is taken off whenever something else is on top, since images lie over text.

use crate::keysheet::{self, Keys};
use crate::kitty::{self, Place, Ready};
use crate::pictures::Shot;
use crate::theme::Theme;
use crate::{App, RunDone, links, next_key, term};
use ratatui::layout::Rect;
use ratatui::style::Stylize;
use ratatui::text::Line;
use ratatui::widgets::{Clear, Paragraph};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};
use valkyrie_proto::SessionId;

/// The terminal's names for the picture in the column and the one over the session: a
/// program in a session picks low ones.
const IDS: [u32; 2] = [0x7661_6c01, 0x7661_6c02];
/// One cell in pixels where the terminal doesn't say.
const CELL: (u16, u16) = (10, 20);
/// How long a terminal has to say whether it draws.
const ANSWER_WAIT: Duration = Duration::from_secs(3);
/// A window being dragged to a size isn't sent a picture for every step.
const SETTLE: Duration = Duration::from_millis(200);
/// Columns and rows an arrow moves the full-size picture by.
const STEP: (u32, u32) = (8, 4);
/// The narrowest the window over the session gets, for its title.
const MIN_WINDOW: u16 = 40;

/// Whether pictures are drawn here: the desktop's viewer isn't in front of you, or the
/// files are on another machine.
pub(crate) fn draws_here() -> bool {
    crate::remote().is_some() || !links::has_desktop()
}

const CANT: &str = "this terminal can't draw pictures: open it on the web or phone";

/// A picture asked for, until the terminal says whether it draws.
#[derive(Debug)]
pub(crate) struct Asked {
    what: Wants,
    at: Instant,
}

/// Where a picture asked for goes.
#[derive(Debug)]
enum Wants {
    /// The column beside `session`.
    Beside {
        session: SessionId,
        shot: Shot,
        title: String,
        about: String,
    },
    /// A window of its own.
    Window(Box<Window>),
}

/// One picture kept on an item's step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Kept {
    pub item: u32,
    pub name: String,
    pub title: String,
}

/// What a picture is called: its label, if the agent gave it one.
pub(crate) fn title(label: &str) -> String {
    let label = valkyrie_context::shown(label, false).replace('\n', " ");
    match label.trim() {
        "" => "picture".into(),
        said => said.to_owned(),
    }
}

/// Pictures in a window of their own, one at a time (backlog #788): a mockup's, from
/// the backlog page, or one from a review run's proof.
#[derive(Debug, Default)]
pub(crate) struct Window {
    shots: Vec<Kept>,
    at: usize,
    /// The ones that were on screen.
    seen: BTreeSet<usize>,
    /// The mockup they are, by item and step: seen whole, it can be approved.
    mockup: Option<(u32, u32)>,
    /// Said after the title, as a review run's pull request.
    about: String,
    /// What to say if the terminal can't draw.
    cant: String,
    pub(crate) view: View,
}

/// What a key in the window comes to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Went {
    Stays,
    /// Another picture is to be fetched.
    Turned,
    Closed,
}

impl Window {
    /// `None` with no picture to show.
    fn new(shots: Vec<Kept>) -> Option<Window> {
        (!shots.is_empty()).then(|| Window {
            shots,
            ..Window::default()
        })
    }

    /// Mockup `step` of item `id`, each of `images` with its label.
    pub(crate) fn mockup(id: u32, step: u32, images: Vec<(String, String)>) -> Option<Window> {
        let kept = |(name, title)| Kept {
            item: id,
            name,
            title,
        };
        Some(Window {
            mockup: Some((id, step)),
            cant: "this terminal can't draw pictures: approve it in the web app or on your phone"
                .into(),
            ..Window::new(images.into_iter().map(kept).collect())?
        })
    }

    /// One picture from the proof of the pull request `about`.
    pub(crate) fn proof(shot: Kept, about: String, cant: String) -> Option<Window> {
        Some(Window {
            about,
            cant,
            ..Window::new(vec![shot])?
        })
    }

    /// What closing it leaves to do before its mockup can be approved.
    fn left(&self) -> Option<String> {
        let (seen, all) = (self.seen.len(), self.shots.len());
        (self.mockup.is_some() && seen < all).then(|| {
            format!("{seen} of {all} pictures seen: a can approve it once you've seen all")
        })
    }

    /// Over the page it was opened from, which is dimmed.
    pub(crate) fn draw(&self, frame: &mut ratatui::Frame, area: Rect, t: &Theme) {
        crate::dim(frame, area, t);
        let (x, y) = (area.width.min(4), area.height.min(1));
        let rect = Rect {
            x: area.x + x,
            y: area.y + y,
            width: area.width.saturating_sub(2 * x),
            height: area.height.saturating_sub(2 * y),
        };
        let v = &self.view;
        let mut about = String::new();
        if self.shots.len() > 1 {
            about += &format!("· {} of {} ", self.at + 1, self.shots.len());
        }
        if !self.about.is_empty() {
            about += &format!("· {} ", self.about);
        }
        if v.big {
            about += &v.size_said();
        }
        let room = (rect.width as usize).saturating_sub(about.chars().count() + 5);
        let title = Line::from(vec![
            format!(" {} ", crate::fit(&v.title, room)).fg(t.fg).bold(),
            about.fg(t.muted),
        ]);
        let inner = crate::panel(title.clone(), t, true).inner(rect);
        let back = match (v.big, self.mockup) {
            (false, None) => "back to the proof",
            _ => "back",
        };
        let keys = Keys::dialog("On this picture")
            .key_if(v.file.is_some() && !v.big, "↩", "full size")
            .key_if(!v.big && self.shots.len() > 1, "j k", "next, previous")
            .key_if(
                v.big && v.spills(inner),
                "h j k l",
                "move around it, as the arrows do",
            )
            .key("esc", back);
        let block = keysheet::on_border(crate::panel(title, t, true), &keys, rect, t);
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        v.rooms.iter().for_each(|r| r.set(inner));
        if v.copies[usize::from(v.big)].is_none() {
            let said = match &v.failed {
                Some(e) => format!("Couldn't get it: {e}").fg(t.needs),
                None => "Getting the picture…".fg(t.muted),
            };
            let said = Paragraph::new(Line::from(said)).wrap(ratatui::widgets::Wrap { trim: true });
            frame.render_widget(said, inner);
        }
    }

    fn shot(&self) -> &Kept {
        &self.shots[self.at]
    }

    /// The one on show was drawn. The mockup, once that was the last of them.
    fn saw(&mut self) -> Option<(u32, u32)> {
        let new = self.seen.insert(self.at);
        self.mockup
            .filter(|_| new && self.seen.len() == self.shots.len())
    }

    /// Fitted, `j` and `k` go through the pictures; at full size they move around one.
    pub(crate) fn keys(&mut self, mut bytes: &[u8]) -> Went {
        let was = self.at;
        while !bytes.is_empty() {
            let key = next_key(bytes);
            let (key, rest) = (&bytes[..key.len()], &bytes[key.len()..]);
            let last = self.shots.len() - 1;
            match key {
                b"j" | b"l" | b"\x1b[B" | b"\x1bOB" | b"\x1b[C" | b"\x1bOC" if !self.view.big => {
                    self.at = (self.at + 1).min(last);
                }
                b"k" | b"h" | b"\x1b[A" | b"\x1bOA" | b"\x1b[D" | b"\x1bOD" if !self.view.big => {
                    self.at = self.at.saturating_sub(1);
                }
                // An escape with more after it isn't the key.
                b"\x1b" if !rest.is_empty() => {}
                // The one turned to isn't here to enlarge yet.
                b"\r" | b"\n" if self.at != was => {}
                _ if !self.view.keys(key) => return Went::Closed,
                _ => {}
            }
            bytes = rest;
        }
        match self.at == was {
            true => Went::Stays,
            false => Went::Turned,
        }
    }
}

#[cfg(test)]
impl Asked {
    pub(crate) fn long_ago(&mut self) {
        self.at -= ANSWER_WAIT;
    }
}

/// One copy of the picture, ready for the terminal, and which one it is.
#[derive(Debug)]
struct Copy {
    ready: Ready,
    n: u64,
}

/// The picture open beside a session.
#[derive(Debug, Default)]
pub(crate) struct View {
    title: String,
    about: String,
    /// Which open picture this is: an answer for another is dropped.
    n: u64,
    /// The file, once it's here.
    file: Option<Arc<Vec<u8>>>,
    failed: Option<String>,
    /// Fitted to the column, and at full size; `fitting` while one is being made.
    copies: [Option<Copy>; 2],
    fitting: [bool; 2],
    /// The pixels the column's copy was made for.
    fits: (u32, u32),
    /// Over the session at full size, from this pixel on.
    big: bool,
    at: (u32, u32),
    /// Where each has room, as last drawn.
    rooms: [Cell<Rect>; 2],
}

/// A copy came, or why not.
#[derive(Debug)]
pub(crate) struct Fitted {
    n: u64,
    which: usize,
    fits: (u32, u32),
    got: Result<(Arc<Vec<u8>>, Ready), String>,
}

/// What the terminal holds and shows of ours.
#[derive(Debug, Default)]
pub(crate) struct OnScreen {
    sent: [Option<u64>; 2],
    placed: [Option<Place>; 2],
    resized: Option<Instant>,
    /// Counts pictures and copies, so none is taken for another.
    count: u64,
}

impl OnScreen {
    /// Every image was cleared off the terminal.
    pub(crate) fn cleared(&mut self) {
        (self.sent, self.placed) = Default::default();
    }

    /// The terminal has another size: what's on it may have gone, and is in the wrong
    /// place if not.
    pub(crate) fn resized(&mut self) {
        self.resized = Some(Instant::now());
    }

    fn next(&mut self) -> u64 {
        self.count += 1;
        self.count
    }
}

/// One cell in pixels, and whether the terminal said so.
fn cell() -> ((u16, u16), bool) {
    #[cfg(test)]
    return (CELL, true);
    #[cfg_attr(test, allow(unreachable_code))]
    match crate::cell_pixels() {
        Some(cell) => (cell, true),
        None => (CELL, false),
    }
}

fn pixels(room: Rect, cell: (u16, u16)) -> (u32, u32) {
    (
        u32::from(room.width) * u32::from(cell.0),
        u32::from(room.height) * u32::from(cell.1),
    )
}

impl View {
    /// What its title says of the full-size copy.
    fn size_said(&self) -> String {
        match self.copies[1].as_ref().map(|c| &c.ready) {
            Some(r) if (r.width, r.height) == r.own => {
                format!("· full size · {}×{} ", r.width, r.height)
            }
            Some(r) => format!(
                "· {}×{}, shrunk from {}×{} ",
                r.width, r.height, r.own.0, r.own.1
            ),
            None => String::new(),
        }
    }

    /// Whether the full-size copy is larger than `room`.
    fn spills(&self, room: Rect) -> bool {
        let room = pixels(room, cell().0);
        let copy = self.copies[1].as_ref();
        copy.is_some_and(|c| c.ready.width > room.0 || c.ready.height > room.1)
    }

    /// Nothing of it here yet.
    fn fetching(n: u64, title: String, about: String) -> View {
        View {
            title,
            about,
            n,
            fitting: [true, false],
            ..View::default()
        }
    }

    /// In the column `rect`.
    pub(crate) fn draw(&self, frame: &mut ratatui::Frame, rect: Rect, t: &Theme) {
        frame.render_widget(Clear, rect);
        let own = self.copies[0].as_ref().map(|c| c.ready.own);
        let about = match own {
            Some((w, h)) => format!("{} · {w}×{h}", self.about),
            None => self.about.clone(),
        };
        let keys = Keys::page("On this picture")
            .key_if(self.file.is_some(), "↩", "enlarge")
            .key("esc", "back to the list");
        let room = rect.width.saturating_sub(4) as usize;
        let title = crate::fit(&self.title, room);
        let about = crate::fit(
            &about,
            room.saturating_sub(title.chars().count() + 2).max(1),
        );
        let block = crate::section_block(t)
            .title(Line::from(vec![
                format!(" {title} ").fg(t.fg).bold(),
                format!(" {about} ").fg(t.muted),
            ]))
            .title_bottom(keysheet::footer(&keys, rect, t).left_aligned());
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        // A row under the title, and a column of room each side.
        let inner = Rect {
            x: inner.x + 1,
            y: inner.y + 1,
            width: inner.width.saturating_sub(2),
            height: inner.height.saturating_sub(1),
        };
        self.rooms[0].set(inner);
        let said = match (&self.failed, own) {
            (Some(e), _) => format!("Couldn't get it: {e}").fg(t.needs),
            (None, None) => "Getting the picture…".fg(t.muted),
            _ => return,
        };
        let said = Paragraph::new(Line::from(said)).wrap(ratatui::widgets::Wrap { trim: true });
        frame.render_widget(said, inner);
    }

    /// Over the session, in `area`, which is dimmed: as large as the picture, up to
    /// all but a margin of it.
    pub(crate) fn draw_big(&self, frame: &mut ratatui::Frame, area: Rect, t: &Theme) {
        if !self.big {
            return;
        }
        crate::dim(frame, area, t);
        // The border, and `panel`'s column of room each side.
        let (most_w, most_h) = (
            area.width.saturating_sub(8 + 4),
            area.height.saturating_sub(4 + 2),
        );
        let ready = self.copies[1].as_ref().map(|c| &c.ready);
        let ((cw, ch), _) = cell();
        let cells = |px: u32, one: u16| px.div_ceil(u32::from(one)).min(u32::from(u16::MAX)) as u16;
        let (w, h) = match ready {
            Some(r) => (cells(r.width, cw), cells(r.height, ch)),
            None => (most_w, most_h),
        };
        let (w, h) = (w.max(MIN_WINDOW).min(most_w) + 4, h.min(most_h) + 2);
        let rect = Rect {
            x: area.x + area.width.saturating_sub(w) / 2,
            y: area.y + area.height.saturating_sub(h) / 2,
            width: w,
            height: h,
        }
        .intersection(area);
        let size = self.size_said();
        let title = crate::fit(
            &self.title,
            (w as usize).saturating_sub(size.chars().count() + 5),
        );
        let title = Line::from(vec![format!(" {title} ").fg(t.fg).bold(), size.fg(t.muted)]);
        let inner = crate::panel(title.clone(), t, true).inner(rect);
        let keys = Keys::dialog("On this picture")
            .key_if(
                self.spills(inner),
                "h j k l",
                "move around it, as the arrows do",
            )
            .key("esc", "back");
        let block = keysheet::on_border(crate::panel(title, t, true), &keys, rect, t);
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        self.rooms[1].set(inner);
        if ready.is_none() {
            let said = match &self.failed {
                Some(e) => format!("Couldn't draw it: {e}").fg(t.needs),
                None => "Getting it at full size…".fg(t.muted),
            };
            frame.render_widget(Paragraph::new(Line::from(said)), inner);
        }
    }

    /// Moves the full-size picture by cells, as far as its edges.
    fn pan(&mut self, x: i32, y: i32) {
        let Some(copy) = self.copies[1].as_ref().filter(|_| self.big) else {
            return;
        };
        let (cell, _) = cell();
        let room = pixels(self.rooms[1].get(), cell);
        let go = |at: u32, by: i32, step: u32, one: u16, side: u32, room: u32| {
            let by = i64::from(by) * i64::from(step) * i64::from(one);
            (i64::from(at) + by).clamp(0, i64::from(side.saturating_sub(room))) as u32
        };
        self.at = (
            go(self.at.0, x, STEP.0, cell.0, copy.ready.width, room.0),
            go(self.at.1, y, STEP.1, cell.1, copy.ready.height, room.1),
        );
    }

    /// Whether it's still open after `bytes`.
    pub(crate) fn keys(&mut self, mut bytes: &[u8]) -> bool {
        while !bytes.is_empty() {
            let key = next_key(bytes);
            let whole = key.len() == bytes.len();
            bytes = &bytes[key.len()..];
            match key {
                b"\r" | b"\n" if self.file.is_some() && !self.big => {
                    (self.big, self.at) = (true, (0, 0));
                }
                b"h" | b"\x1b[D" | b"\x1bOD" => self.pan(-1, 0),
                b"l" | b"\x1b[C" | b"\x1bOC" => self.pan(1, 0),
                b"k" | b"\x1b[A" | b"\x1bOA" => self.pan(0, -1),
                b"j" | b"\x1b[B" | b"\x1bOB" => self.pan(0, 1),
                b"\x1b" if !whole => {}
                b"\x1b" | b"q" | [0x03] if self.big => self.big = false,
                b"\x1b" | b"q" | [0x03] => return false,
                _ => {}
            }
        }
        true
    }

    pub(crate) fn is_big(&self) -> bool {
        self.big
    }

    /// The copy to have on screen, and where.
    fn wanted(&self) -> Option<(usize, &Copy, Place)> {
        let which = usize::from(self.big);
        let room = self.rooms[which].get();
        let copy = self.copies[which].as_ref()?;
        if room.is_empty() {
            return None;
        }
        let size = (copy.ready.width, copy.ready.height);
        let (cell, known) = cell();
        let place = match which {
            0 => Place {
                size,
                ..kitty::whole(copy.ready.own, room, cell)
            },
            _ => Place {
                // Its cells are a guess: held to them, it can't spill over.
                exact: known,
                ..kitty::part(size, room, cell, self.at)
            },
        };
        Some((which, copy, place))
    }
}

impl App {
    /// Opens a picture here once the terminal says it can, with what its row says.
    pub(crate) fn ask_picture(&mut self, session: SessionId, shot: Shot, key: &str) {
        let row = self.beside.as_ref().and_then(|b| b.page.row(key));
        let (title, about) = row.map_or_else(Default::default, |d| {
            let at = d.created.parse::<jiff::Timestamp>().ok();
            let at = at.map(|at| crate::age(at.as_millisecond().max(0) as u64, crate::now_ms()));
            let about = [Some(shot.word().to_owned()), Some(d.by.clone()), at];
            let about: Vec<String> = about.into_iter().flatten().collect();
            let about: Vec<&str> = about
                .iter()
                .map(String::as_str)
                .filter(|s| !s.is_empty())
                .collect();
            (d.title.clone(), about.join(" · "))
        });
        self.ask_to_draw(Wants::Beside {
            session,
            shot,
            title,
            about,
        });
    }

    /// Opens `window` once the terminal says it can draw.
    pub(crate) fn ask_window(&mut self, window: Window) {
        self.ask_to_draw(Wants::Window(Box::new(window)));
    }

    fn ask_to_draw(&mut self, what: Wants) {
        self.picture_asked = Some(Asked {
            what,
            at: Instant::now(),
        });
        // Every time: a TUI in a tab may be looked at from another terminal by now.
        self.ask_draws();
    }

    /// The terminal said whether it draws: opens the picture waiting on that.
    pub(crate) fn picture_answered(&mut self, draws: bool) {
        let Some(asked) = self.picture_asked.take() else {
            return;
        };
        if !draws {
            return self.say(match asked.what {
                Wants::Window(w) => w.cant,
                Wants::Beside { .. } => CANT.into(),
            });
        }
        match asked.what {
            Wants::Beside {
                session,
                shot,
                title,
                about,
            } => {
                let n = self.on_screen.next();
                let Some(b) = self.beside.as_mut().filter(|b| b.session == session) else {
                    return;
                };
                b.picture = Some(View::fetching(n, title, about));
                self.fetch_picture(n, Some(session), shot, self.column_pixels());
            }
            Wants::Window(window) => {
                self.window = Some(*window);
                self.turn_window();
            }
        }
    }

    /// The window goes with the page it was opened from.
    pub(crate) fn settle_window(&mut self) {
        let (backlog, run) = (self.backlog.is_some(), self.run.is_some());
        self.window
            .take_if(|w| !if w.mockup.is_some() { backlog } else { run });
    }

    /// Gets the picture the window is on.
    fn turn_window(&mut self) {
        let n = self.on_screen.next();
        let fits = self.screen().map_or((800, 480), |s| {
            pixels(Rect::new(0, 0, s.cols, s.rows), cell().0)
        });
        let Some(w) = &mut self.window else { return };
        let Kept { item, name, title } = w.shot().clone();
        // The room stays as it was drawn: the window doesn't move.
        let rooms = std::mem::take(&mut w.view.rooms);
        w.view = View {
            rooms,
            ..View::fetching(n, title, String::new())
        };
        let room = pixels(w.view.rooms[0].get(), cell().0);
        let fits = if room.0 > 0 && room.1 > 0 { room } else { fits };
        self.fetch_picture(n, None, Shot::Mockup(item, name), fits);
    }

    /// Keys while the window is open.
    pub(crate) fn window_keys(&mut self, bytes: &[u8]) {
        match self.window.as_mut().map(|w| w.keys(bytes)) {
            Some(Went::Closed) => {
                if let Some(left) = self.window.take().and_then(|w| w.left()) {
                    self.say(left);
                }
            }
            Some(Went::Turned) => self.turn_window(),
            Some(Went::Stays) | None => {}
        }
    }

    /// Reads the file off the key loop and fits it: `picture_fitted` hears it.
    fn fetch_picture(&self, n: u64, session: Option<SessionId>, shot: Shot, fits: (u32, u32)) {
        let Some(tx) = self.run_done.clone() else {
            return;
        };
        let client = self.client.clone();
        tokio::spawn(async move {
            let got = match (shot, session) {
                (Shot::Mockup(item, name), _) => client.read_step_image(item, name).await,
                (Shot::Picture(id) | Shot::Page(id), Some(session)) => {
                    client.read_picture(session, id).await
                }
                _ => return,
            };
            let got = match got {
                Ok(file) => fit(Arc::new(file), Some(fits)).await,
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(RunDone::Fitted(Fitted {
                n,
                which: 0,
                fits,
                got,
            }));
        });
    }

    /// The picture the keyboard is on: the window's, over any beside a session.
    fn open_view(&self) -> Option<&View> {
        let beside = || self.beside.as_ref().and_then(|b| b.picture.as_ref());
        self.window.as_ref().map(|w| &w.view).or_else(beside)
    }

    fn open_view_mut(&mut self) -> Option<&mut View> {
        match &mut self.window {
            Some(w) => Some(&mut w.view),
            None => self.beside.as_mut().and_then(|b| b.picture.as_mut()),
        }
    }

    /// Once a second: a terminal that never answers can't draw either.
    pub(crate) fn picture_tick(&mut self) {
        let late = |a: &Asked| a.at.elapsed() >= ANSWER_WAIT;
        if self.picture_asked.as_ref().is_some_and(late) {
            self.picture_answered(false);
        }
    }

    /// The room the column has for a picture, near enough before it's first drawn.
    fn column_pixels(&self) -> (u32, u32) {
        let room = self.beside_area().unwrap_or(Rect::new(0, 0, 80, 24));
        let room = Rect {
            width: room.width.saturating_sub(3).max(1),
            height: room.height.saturating_sub(3).max(1),
            ..room
        };
        pixels(room, cell().0)
    }

    pub(crate) fn picture_fitted(&mut self, f: Fitted) {
        let n = self.on_screen.next();
        // Either's: one beside a session goes on loading under the window.
        let window = self.window.as_mut().map(|w| &mut w.view);
        let beside = self.beside.as_mut().and_then(|b| b.picture.as_mut());
        let Some(view) = window.into_iter().chain(beside).find(|v| v.n == f.n) else {
            return;
        };
        view.fitting[f.which] = false;
        match f.got {
            Ok((file, ready)) => {
                view.file = Some(file);
                view.copies[f.which] = Some(Copy { ready, n });
                if f.which == 0 {
                    view.fits = f.fits;
                }
            }
            Err(e) => view.failed = Some(e),
        }
    }

    /// Makes the copies the open picture lacks: the full-size one when it's first
    /// enlarged, and the column's again at another size.
    fn fit_picture(&mut self) {
        let Some(tx) = self.run_done.clone() else {
            return;
        };
        let Some(v) = self.open_view_mut() else {
            return;
        };
        let Some(file) = v.file.clone().filter(|_| v.failed.is_none()) else {
            return;
        };
        let room = pixels(v.rooms[0].get(), cell().0);
        // A copy of the whole picture serves any room as large.
        let serves = |c: &Copy| {
            let whole = (c.ready.width, c.ready.height) == c.ready.own;
            whole && c.ready.width <= room.0 && c.ready.height <= room.1
        };
        let stale = v.fits != room && !v.copies[0].as_ref().is_some_and(serves);
        let which = match v.big {
            true if v.copies[1].is_none() => 1,
            false if stale && room.0 > 0 && room.1 > 0 => 0,
            _ => return,
        };
        if std::mem::replace(&mut v.fitting[which], true) {
            return;
        }
        let n = v.n;
        tokio::spawn(async move {
            let got = fit(file, (which == 0).then_some(room)).await;
            let _ = tx.send(RunDone::Fitted(Fitted {
                n,
                which,
                fits: room,
                got,
            }));
        });
    }

    /// Whether nothing is over the picture that's open.
    fn picture_in_view(&self) -> bool {
        if self.window.is_some() {
            return self.window_on_top();
        }
        self.beside_shown()
            && !self.diff_shown()
            && self.session_on_top()
            && !self.keys_open
            && !self.help
            && self.peeked().is_none()
            && !self.needing_over()
    }

    /// Whether nothing is over the window.
    pub(crate) fn window_on_top(&self) -> bool {
        !self.keys_open
            && !self.help
            && self.ask.is_none()
            && self.switcher.is_none()
            && self.menu.is_none()
            && !self.tab_mode
            && !self.mini_open()
            && !self.needing_over()
    }

    /// Has the terminal show the picture that's open, where the frame just drawn left
    /// room for it, and nothing else of ours.
    pub(crate) fn show_pictures(&mut self) -> std::io::Result<()> {
        if let Some(at) = self.on_screen.resized {
            if at.elapsed() < SETTLE {
                return Ok(());
            }
            self.on_screen.resized = None;
            self.on_screen.cleared();
        }
        self.fit_picture();
        // Borrowed from here on, while what's on screen is written down.
        let mut on = std::mem::take(&mut self.on_screen);
        let view = self.open_view();
        let wanted = view
            .filter(|_| self.picture_in_view())
            .and_then(View::wanted);
        let drawn = wanted.is_some();
        let mut out = String::new();
        for (which, id) in IDS.into_iter().enumerate() {
            match &wanted {
                Some((w, copy, place)) if *w == which => {
                    if on.sent[which] != Some(copy.n) {
                        out += &kitty::send(id, &copy.ready.png);
                        (on.sent[which], on.placed[which]) = (Some(copy.n), None);
                    }
                    if on.placed[which] != Some(*place) {
                        out += &kitty::place(id, place);
                        on.placed[which] = Some(*place);
                    }
                }
                // Closed, its data goes too.
                _ if view.is_none() && on.sent[which].is_some() => {
                    out += &kitty::clear(id, true);
                    (on.sent[which], on.placed[which]) = (None, None);
                }
                _ if on.placed[which].is_some() => {
                    out += &kitty::clear(id, false);
                    on.placed[which] = None;
                }
                _ => {}
            }
        }
        self.on_screen = on;
        if !out.is_empty() {
            let mut to = term::outer();
            to.write_all(out.as_bytes())?;
            to.flush()?;
        }
        // Only what the terminal was handed counts as seen (backlog #756).
        if let Some(seen) = self.window.as_mut().filter(|_| drawn).and_then(Window::saw)
            && let Some(page) = &mut self.backlog
        {
            page.opened = Some(seen);
        }
        Ok(())
    }
}

/// `file` as the terminal takes it, made off the key loop.
async fn fit(
    file: Arc<Vec<u8>>,
    within: Option<(u32, u32)>,
) -> Result<(Arc<Vec<u8>>, Ready), String> {
    let made =
        tokio::task::spawn_blocking(move || kitty::ready(&file, within).map(|ready| (file, ready)));
    match made.await {
        Ok(got) => got.map_err(|e| format!("{e:#}")),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(names: &[&str]) -> Window {
        let kept = |n: &&str| Kept {
            item: 7,
            name: format!("{n}.png"),
            title: (*n).to_owned(),
        };
        let mut w = Window::new(names.iter().map(kept).collect()).unwrap();
        w.mockup = Some((7, 2));
        w.view.file = Some(Arc::default());
        w
    }

    #[test]
    fn a_mockup_is_seen_once_every_picture_was_on_screen() {
        assert!(Window::new(Vec::new()).is_none());
        let mut w = window(&["desktop", "phone", "dark"]);
        assert_eq!(w.saw(), None);
        // Two in one read: the one passed over wasn't on screen.
        assert_eq!(w.keys(b"jj"), Went::Turned);
        assert_eq!(w.shot().title, "dark");
        assert_eq!(w.saw(), None);
        assert_eq!(w.keys(b"j"), Went::Stays, "the last one");
        assert!(w.left().unwrap().starts_with("2 of 3 pictures seen"));
        assert_eq!(w.keys(b"\x1b[A"), Went::Turned);
        assert_eq!(w.shot().title, "phone");
        assert_eq!(w.saw(), Some((7, 2)));
        assert_eq!((w.saw(), w.left()), (None, None), "said once");
    }

    #[test]
    fn at_full_size_the_keys_move_around_it_and_esc_goes_back_a_step() {
        let mut w = window(&["desktop", "phone"]);
        assert_eq!(w.keys(b"\r"), Went::Stays);
        assert!(w.view.is_big());
        assert_eq!(w.keys(b"j"), Went::Stays);
        assert_eq!(w.shot().title, "desktop");
        assert_eq!(w.keys(b"\x1b"), Went::Stays);
        assert!(!w.view.is_big());
        assert_eq!(w.keys(b"\x1b"), Went::Closed);
    }

    #[test]
    fn at_full_size_the_way_to_its_keys_is_whole_inside_the_border() {
        let ready = Ready {
            width: 3000,
            height: 1000,
            own: (3000, 1000),
            png: Vec::new(),
        };
        let view = View {
            title: "After".into(),
            big: true,
            copies: [None, Some(Copy { ready, n: 1 })],
            ..View::default()
        };
        let screen = ratatui::backend::TestBackend::new(100, 30);
        let mut terminal = ratatui::Terminal::new(screen).unwrap();
        keysheet::begin(Some("^\\".into()));
        let drawn = |f: &mut ratatui::Frame| view.draw_big(f, f.area(), &crate::theme::DRACULA);
        let buffer = terminal.draw(drawn).unwrap().buffer.clone();
        let row = |y| -> String { (0..100).map(|x| buffer[(x, y)].symbol()).collect() };
        let foot = (0..30).map(row).find(|r| r.contains('╰')).unwrap();
        let foot = foot.trim();
        assert!(foot.starts_with("╰ esc back "), "{foot}");
        assert!(foot.ends_with(" ? keys ╯"), "{foot}");
    }
}
