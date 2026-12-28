//! The web server page (backlog #321): Enter on the settings panel's Web server
//! row. A dialog, as the keys page is: whether the daemon keeps the web app
//! running, where it listens (this machine, or every interface after a second
//! press), its port, the address phones open, whether the user's other
//! machines may connect (the host listener, ADR-0026 §1), and what it's doing.
//! The daemon keeps these in `settings.toml` (`ClientMsg::WebServerConfig`).

use crate::theme::Theme;
use ratatui::layout::Rect;
use ratatui::style::{self, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use valkyrie_proto::{WebRun, WebServerState};

const LOCAL: &str = "127.0.0.1";
const EVERY: &str = "0.0.0.0";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Row {
    Start,
    Listen,
    Port,
    Url,
    /// "Let my other machines connect": `host_listen`.
    Host,
}

impl Row {
    pub(crate) const ALL: [Row; 5] = [Row::Start, Row::Listen, Row::Port, Row::Url, Row::Host];

    fn label(self) -> &'static str {
        match self {
            Row::Start => "Start",
            Row::Listen => "Listen on",
            Row::Port => "Port",
            Row::Url => "Phone URL",
            Row::Host => "Other machines",
        }
    }

    /// Typed in, not picked with ←→.
    fn typed(self) -> bool {
        matches!(self, Row::Port | Row::Url)
    }
}

/// A change that takes a second press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Arm {
    /// Turning it off: the web app this may be serving stops.
    Off,
    /// Every interface: anyone who reaches the port can try to pair.
    Every,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Page {
    pub cursor: usize,
    /// What the daemon said last; none until it answers.
    pub state: Option<WebServerState>,
    /// Why the last change was refused, until the next one.
    pub error: Option<String>,
    /// The port or URL being typed, on the cursor's row.
    pub editing: Option<String>,
    pub armed: Option<Arm>,
}

/// What a key on the page asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Do {
    Nothing,
    /// Back to the settings panel.
    Close,
    Set {
        on: Option<bool>,
        listen: Option<String>,
        url: Option<String>,
    },
    /// Turn the host listener on or off.
    Host(bool),
}

/// `127.0.0.1:8790` → (`127.0.0.1`, `8790`); `[::1]:9000` → (`::1`, `9000`).
fn split(listen: &str) -> (&str, &str) {
    let (host, port) = listen.rsplit_once(':').unwrap_or((listen, ""));
    (host.trim_start_matches('[').trim_end_matches(']'), port)
}

fn join(host: &str, port: &str) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

impl Page {
    fn row(&self) -> Row {
        Row::ALL[self.cursor.min(Row::ALL.len() - 1)]
    }

    fn host(&self) -> Option<&str> {
        self.state.as_ref().map(|s| split(&s.listen).0)
    }

    /// The daemon answered: a change went through, or it's polled.
    pub(crate) fn loaded(&mut self, state: Result<WebServerState, String>) {
        match state {
            Ok(state) => {
                self.state = Some(state);
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// One key. Mouse reports and pastes are the caller's to drop.
    pub(crate) fn key(&mut self, key: &[u8], whole: bool) -> Do {
        let row = self.row();
        if let Some(text) = &mut self.editing {
            match key {
                b"\r" => {
                    let text = self.editing.take().unwrap_or_default();
                    return self.save(row, text.trim());
                }
                b"\x1b" if whole => self.editing = None,
                [0x7f] | [0x08] => {
                    text.pop();
                }
                [c] if (0x20..0x7f).contains(c)
                    && (row == Row::Url || (c.is_ascii_digit() && text.len() < 5)) =>
                {
                    text.push(*c as char);
                }
                _ => {}
            }
            return Do::Nothing;
        }
        let Some(state) = &self.state else {
            return match key {
                b"\x1b" if whole => Do::Close,
                b"q" | [0x03] => Do::Close,
                _ => Do::Nothing,
            };
        };
        let last = Row::ALL.len() - 1;
        let armed = self.armed.take();
        match key {
            b"k" | b"\x1b[A" | b"\x1bOA" => self.cursor = self.cursor.saturating_sub(1),
            b"j" | b"\x1b[B" | b"\x1bOB" => self.cursor = (self.cursor + 1).min(last),
            b"\x1b" if whole => return Do::Close,
            b"q" | [0x03] => return Do::Close,
            b"\r" | b" " | b"h" | b"l" | b"\x1b[D" | b"\x1bOD" | b"\x1b[C" | b"\x1bOC" => {
                if row.typed() {
                    if matches!(key, b"\r" | b" ") {
                        self.editing = Some(match row {
                            Row::Port => split(&state.listen).1.to_owned(),
                            _ => state.url.clone().unwrap_or_default(),
                        });
                    }
                    return Do::Nothing;
                }
                let toward = match key {
                    b"h" | b"\x1b[D" | b"\x1bOD" => Some(false),
                    b"l" | b"\x1b[C" | b"\x1bOC" => Some(true),
                    _ => None,
                };
                return self.flip(row, toward, armed);
            }
            _ => {}
        }
        Do::Nothing
    }

    /// ←→ (or Enter) on Start or Listen on. On Listen on, ← is this machine, →
    /// every interface, and Enter the other one; only every interface takes a
    /// second press.
    fn flip(&mut self, row: Row, toward: Option<bool>, armed: Option<Arm>) -> Do {
        let Some(state) = &self.state else {
            return Do::Nothing;
        };
        let (host, port) = split(&state.listen);
        match row {
            Row::Start if state.on && armed != Some(Arm::Off) => {
                self.armed = Some(Arm::Off);
                Do::Nothing
            }
            Row::Start => Do::Set {
                on: Some(!state.on),
                listen: None,
                url: None,
            },
            Row::Listen => {
                let every = toward.unwrap_or(host != EVERY);
                let to = if every { EVERY } else { LOCAL };
                if to == host {
                    Do::Nothing
                } else if every && armed != Some(Arm::Every) {
                    self.armed = Some(Arm::Every);
                    Do::Nothing
                } else {
                    Do::Set {
                        on: None,
                        listen: Some(join(to, port)),
                        url: None,
                    }
                }
            }
            Row::Host => {
                let to = toward.unwrap_or(!state.host.on);
                if to == state.host.on {
                    Do::Nothing
                } else {
                    Do::Host(to)
                }
            }
            Row::Port | Row::Url => Do::Nothing,
        }
    }

    fn save(&mut self, row: Row, text: &str) -> Do {
        let Some(state) = &self.state else {
            return Do::Nothing;
        };
        let (host, port) = split(&state.listen);
        match row {
            Row::Port if text != port && !text.is_empty() => Do::Set {
                on: None,
                listen: Some(join(host, text)),
                url: None,
            },
            Row::Url if text != state.url.as_deref().unwrap_or("") => Do::Set {
                on: None,
                listen: None,
                url: Some(text.to_owned()),
            },
            _ => Do::Nothing,
        }
    }

    /// What the server is doing, as a word in its state color and a line.
    fn run(&self, t: &Theme) -> (Span<'static>, String) {
        let Some(s) = &self.state else {
            return ("…".fg(t.muted), "asking the daemon".into());
        };
        let at = format!("http://{}", s.listen);
        match s.run {
            WebRun::Running => ("running".fg(t.done), at),
            WebRun::Starting => ("starting".fg(t.working), at),
            WebRun::Off => ("off".fg(t.muted), "the daemon doesn't run it".into()),
            WebRun::Service => (
                "stood aside".fg(t.muted),
                "an old valk-web service runs it: valk setup web --remove".into(),
            ),
            WebRun::Taken => (
                "port taken".fg(t.blocked),
                format!("something else listens on {}", s.listen),
            ),
            WebRun::Unmanaged => (
                "not kept".fg(t.muted),
                "this daemon doesn't start one".into(),
            ),
        }
    }

    fn value(&self, row: Row) -> String {
        let Some(s) = &self.state else {
            return String::new();
        };
        let (host, port) = split(&s.listen);
        match row {
            Row::Start if self.armed == Some(Arm::Off) => "off? press again".into(),
            Row::Start => if s.on { "on" } else { "off" }.into(),
            Row::Listen if self.armed == Some(Arm::Every) => "all interfaces? press again".into(),
            Row::Listen => match host {
                LOCAL => "this machine".into(),
                EVERY => "all interfaces".into(),
                other => format!("{other} (settings.toml)"),
            },
            Row::Port => port.into(),
            Row::Url => match &s.url {
                Some(url) => url.clone(),
                None => format!("{} (default)", s.default_url),
            },
            Row::Host if s.host.on => "can connect".into(),
            Row::Host => "can't connect".into(),
        }
    }

    /// The host listener's line: where it listens for the user's other machines,
    /// or why it doesn't. Shown while it's on, or on its row.
    fn host_line(&self) -> Option<String> {
        let s = self.state.as_ref()?;
        let h = &s.host;
        // A `--web` daemon's is off with port 0, and says why (#568).
        if let (false, Some(why)) = (h.on, &h.note) {
            return (self.row() == Row::Host).then(|| format!("not listening: {why}"));
        }
        if !h.on {
            return (self.row() == Row::Host).then(|| {
                format!(
                    "on: your tailnet machines reach port {}, each paired with a code",
                    h.port
                )
            });
        }
        Some(match &h.note {
            Some(why) => format!("not listening: {why}"),
            None => format!("on {}, your own machines only", h.addrs.join(", ")),
        })
    }

    /// Two lines for each device whose push service keeps refusing its pushes
    /// (backlog #622): how many since when, then the last one's time and reason.
    fn refused_lines(&self) -> Vec<(String, String)> {
        let refused = self.state.iter().flat_map(|s| &s.push_refused);
        refused
            .take(3)
            .map(|r| {
                (
                    format!(
                        "{} pushes to {} refused since {}",
                        r.count,
                        r.device,
                        crate::jobs::when(r.since_ms)
                    ),
                    format!("last {}: {}", crate::jobs::when(r.last_ms), r.why),
                )
            })
            .collect()
    }

    /// The line under the rows: why a change was refused, the pairing warning,
    /// or what a press does here.
    fn note(&self) -> Option<String> {
        if let Some(e) = &self.error {
            return Some(e.clone());
        }
        let state = self.state.as_ref()?;
        if self.armed == Some(Arm::Every) || self.host() == Some(EVERY) {
            return Some(format!(
                "anyone who can reach port {} can try to pair",
                split(&state.listen).1
            ));
        }
        if self.armed == Some(Arm::Off) {
            return Some("the web app stops, this page in a browser too".into());
        }
        if self.editing.is_some() && self.row() == Row::Url {
            return Some(format!("empty is the default, {}", state.default_url));
        }
        None
    }

    /// The dialog, in the middle of `area`, over what the caller dimmed.
    pub(crate) fn draw(&self, frame: &mut ratatui::Frame, t: &Theme) {
        let area = frame.area();
        let width = 64.min(area.width);
        let inner = (width as usize).saturating_sub(2);
        let (word, at) = self.run(t);
        let mut lines = vec![
            Line::default(),
            Line::from(vec![
                "  ".into(),
                word.bold(),
                "  ".into(),
                crate::fit(&at, inner.saturating_sub(16)).fg(t.muted),
            ]),
            Line::default(),
        ];
        for (i, &row) in Row::ALL.iter().enumerate() {
            let here = i == self.cursor;
            let typing = here && self.editing.is_some();
            let arrow = |a: &'static str| {
                if here && !row.typed() {
                    a.fg(t.accent)
                } else {
                    "  ".into()
                }
            };
            let value = match &self.editing {
                Some(text) if typing => format!("{text}▏"),
                _ => self.value(row),
            };
            let room = inner.saturating_sub(18);
            let value = crate::fit(&value, room);
            let mut line = Line::from(vec![
                format!("  {:<12}", row.label()).fg(if here { t.fg } else { t.muted }),
                arrow("‹ "),
                if here {
                    value.fg(t.accent).bold()
                } else {
                    value.fg(t.fg)
                },
                arrow(" ›"),
            ]);
            let pad = inner.saturating_sub(line.width());
            line.spans.push(" ".repeat(pad).into());
            lines.push(if here {
                line.style(style::Style::new().bg(t.selection))
            } else {
                line
            });
        }
        lines.push(Line::default());
        if let Some(host) = self.host_line() {
            lines.push(Line::from(
                format!("  {}", crate::fit(&host, inner.saturating_sub(2))).fg(t.muted),
            ));
        }
        for (what, last) in self.refused_lines() {
            let room = inner.saturating_sub(2);
            lines.push(Line::from(
                format!("  {}", crate::fit(&what, room)).fg(t.blocked),
            ));
            lines.push(Line::from(
                format!("  {}", crate::fit(&last, room)).fg(t.muted),
            ));
        }
        if let Some(note) = self.note() {
            let color = if self.error.is_some() {
                t.blocked
            } else {
                t.needs
            };
            lines.push(Line::from(
                format!("  {}", crate::fit(&note, inner.saturating_sub(2))).fg(color),
            ));
        }
        lines.push(Line::default());
        let height = lines.len() as u16 + 2;
        let rect = Rect::new(
            area.x + area.width.saturating_sub(width) / 2,
            area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        )
        .intersection(area);
        let hint = |k: &'static str, w: &'static str| [k.fg(t.accent).bold(), w.fg(t.muted)];
        let hints: Vec<Span> = if self.editing.is_some() {
            [hint(" ↩ ", "save "), hint(" esc ", "cancel ")].concat()
        } else if self.row().typed() {
            [
                hint(" ↑↓ ", "choose "),
                hint(" ↩ ", "edit "),
                hint(" esc ", "back "),
            ]
            .concat()
        } else {
            [
                hint(" ↑↓ ", "choose "),
                hint(" ←→ ", "change "),
                hint(" esc ", "back "),
            ]
            .concat()
        };
        frame.render_widget(Clear, rect);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(style::Style::new().fg(t.accent))
            .title(" Web server ".fg(t.fg).bold())
            .title_bottom(Line::from(hints).centered())
            .style(style::Style::new().bg(t.panel).fg(t.fg));
        frame.render_widget(Paragraph::new(lines).block(block), rect);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(listen: &str, on: bool) -> Page {
        Page {
            state: Some(WebServerState {
                on,
                listen: listen.into(),
                url: None,
                default_url: "https://thor.tail1.ts.net".into(),
                run: WebRun::Running,
                host: valkyrie_proto::HostListenState {
                    port: 7879,
                    ..Default::default()
                },
                push_refused: Vec::new(),
            }),
            ..Page::default()
        }
    }

    fn set_listen(to: &str) -> Do {
        Do::Set {
            on: None,
            listen: Some(to.into()),
            url: None,
        }
    }

    #[test]
    fn every_interface_and_off_take_a_second_press() {
        let mut p = page("127.0.0.1:8790", true);
        // Start: off asks first.
        assert_eq!(p.key(b"l", true), Do::Nothing);
        assert_eq!(p.armed, Some(Arm::Off));
        assert_eq!(
            p.key(b"l", true),
            Do::Set {
                on: Some(false),
                listen: None,
                url: None
            }
        );
        // Moving away disarms.
        p.key(b"l", true);
        p.key(b"j", true);
        assert_eq!(p.armed, None);
        assert_eq!(p.key(b"l", true), Do::Nothing);
        assert!(p.note().unwrap().contains("can try to pair"));
        assert_eq!(p.key(b"l", true), set_listen("0.0.0.0:8790"));
        // Back to this machine at once, from every interface or a tailnet IP.
        let mut p = page("0.0.0.0:9000", true);
        p.cursor = 1;
        assert_eq!(p.key(b"h", true), set_listen("127.0.0.1:9000"));
        let mut p = page("100.101.102.103:8790", true);
        p.cursor = 1;
        assert_eq!(p.value(Row::Listen), "100.101.102.103 (settings.toml)");
        assert_eq!(p.key(b"h", true), set_listen("127.0.0.1:8790"));
        assert_eq!(p.key(b"\r", true), Do::Nothing);
        assert_eq!(p.key(b"\r", true), set_listen("0.0.0.0:8790"));
        // Already there: nothing to do.
        let mut p = page("127.0.0.1:8790", true);
        p.cursor = 1;
        assert_eq!(p.key(b"h", true), Do::Nothing);
    }

    #[test]
    fn the_port_and_url_are_typed_and_saved_with_enter() {
        let mut p = page("[::1]:8790", true);
        p.cursor = 2;
        p.key(b"\r", true);
        assert_eq!(p.editing.as_deref(), Some("8790"));
        for k in [
            &[0x7f][..],
            &[0x7f],
            &[0x7f],
            &[0x7f],
            b"9",
            b"x",
            b"1",
            b"0",
            b"0",
        ] {
            p.key(k, true);
        }
        assert_eq!(p.editing.as_deref(), Some("9100"));
        assert_eq!(p.key(b"\r", true), set_listen("[::1]:9100"));
        // Esc gives up; Enter on what's there already sends nothing.
        p.key(b"\r", true);
        assert_eq!(p.key(b"\x1b", true), Do::Nothing);
        assert_eq!(p.editing, None);
        p.key(b"\r", true);
        assert_eq!(p.key(b"\r", true), Do::Nothing);
        // The URL: empty is the default.
        p.cursor = 3;
        assert_eq!(p.value(Row::Url), "https://thor.tail1.ts.net (default)");
        p.key(b"\r", true);
        for c in "https://v.example".bytes() {
            p.key(&[c], true);
        }
        assert_eq!(
            p.key(b"\r", true),
            Do::Set {
                on: None,
                listen: None,
                url: Some("https://v.example".into())
            }
        );
    }

    #[test]
    fn other_machines_turn_on_and_say_where_they_connect() {
        let mut p = page("127.0.0.1:8790", true);
        p.cursor = 4;
        assert_eq!(p.value(Row::Host), "can't connect");
        assert!(p.host_line().unwrap().contains("port 7879"));
        // ← is already off; → or Enter turns it on, at once.
        assert_eq!(p.key(b"h", true), Do::Nothing);
        assert_eq!(p.key(b"l", true), Do::Host(true));
        assert_eq!(p.key(b"\r", true), Do::Host(true));
        // Off and not on its row: no line.
        p.cursor = 0;
        assert_eq!(p.host_line(), None);
        let host = &mut p.state.as_mut().unwrap().host;
        host.on = true;
        host.addrs = vec!["100.64.0.7:7879".into()];
        assert_eq!(
            p.host_line().as_deref(),
            Some("on 100.64.0.7:7879, your own machines only")
        );
        p.state.as_mut().unwrap().host = valkyrie_proto::HostListenState {
            on: true,
            port: 7879,
            addrs: vec![],
            note: Some("Tailscale isn't running or is logged out here".into()),
        };
        assert!(
            p.host_line()
                .unwrap()
                .starts_with("not listening: Tailscale")
        );
        p.cursor = 4;
        assert_eq!(p.value(Row::Host), "can connect");
        assert_eq!(p.key(b"\r", true), Do::Host(false));
    }

    #[test]
    fn a_web_daemons_other_machines_row_says_why_not_port_0() {
        // A `valk daemon --web ADDR` daemon has no host listener (#568).
        let mut p = page("127.0.0.1:8790", true);
        p.state.as_mut().unwrap().host = valkyrie_proto::HostListenState {
            on: false,
            port: 0,
            addrs: vec![],
            note: Some("a server started with --web has none".into()),
        };
        p.cursor = 4;
        assert_eq!(
            p.host_line().as_deref(),
            Some("not listening: a server started with --web has none")
        );
        p.cursor = 0;
        assert_eq!(p.host_line(), None);
    }

    #[test]
    fn refused_pushes_say_how_many_when_and_why() {
        let mut p = page("127.0.0.1:8790", true);
        assert!(p.refused_lines().is_empty());
        let last_ms = 1_798_160_711_000;
        p.state.as_mut().unwrap().push_refused = vec![valkyrie_proto::PushRefusals {
            device: "iPhone".into(),
            count: 120,
            since_ms: last_ms - 86_400_000,
            last_ms,
            why: "400 Bad Request: BadWebPushTopic".into(),
        }];
        let (since, last) = (
            crate::jobs::when(last_ms - 86_400_000),
            crate::jobs::when(last_ms),
        );
        assert_eq!(
            p.refused_lines(),
            [(
                format!("120 pushes to iPhone refused since {since}"),
                format!("last {last}: 400 Bad Request: BadWebPushTopic"),
            )]
        );
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| p.draw(frame, crate::theme::all()[0]))
            .unwrap();
        let screen = terminal.backend().to_string();
        for want in ["120 pushes to iPhone", "BadWebPushTopic"] {
            assert!(screen.contains(want), "{want}: {screen}");
        }
    }

    #[test]
    fn esc_goes_back_even_before_the_daemon_answers() {
        let mut p = Page::default();
        assert_eq!(p.key(b"j", true), Do::Nothing);
        assert_eq!(p.key(b"\x1b", true), Do::Close);
        assert_eq!(page("127.0.0.1:8790", true).key(b"q", true), Do::Close);
    }
}
