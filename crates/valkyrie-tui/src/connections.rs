//! The connections page (ADR-0026 §4, backlog #488): Enter on the settings
//! panel's Connections row. The web app's Settings › Connections for the
//! terminal: this machine, then each of `hosts` (the home daemon's
//! `settings.toml`) with its version, whether it's reachable, when it last
//! answered and whether its pushes come through home.
//!
//! The TUI holds no far host's token that could act: an agent on this machine
//! could read one. (Jobs reads other hosts over home's read-only watch links,
//! `crate::far`.) So a row comes from the host listener's tokenless `/api/hello`, which the
//! tailnet gate lets only the user's own machines reach, and Enter opens the
//! host over `valk --remote` in a session of its own. Pairing a host for the
//! phone is the web app's; this page says where.

use crate::theme::Theme;
use ratatui::layout::Rect;
use ratatui::style::{self, Color, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use std::collections::HashMap;
use valkyrie_proto::{HostAnswer, HostProbe, PROTOCOL};

#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Page {
    pub cursor: usize,
    /// `hosts` as the daemon said last; none until it answers.
    pub hosts: Option<Vec<String>>,
    /// The last answer from each host, by entry.
    pub probes: HashMap<String, HostProbe>,
    /// When each host last answered, ms since the epoch, by entry: this TUI's
    /// clock, kept while it runs.
    pub seen: HashMap<String, u64>,
    /// A check is out.
    pub checking: bool,
    /// The entry being typed after `n`.
    pub adding: Option<String>,
    /// `x` once on this entry: a second press removes it.
    pub armed: Option<String>,
    /// Why the last change was refused, until the next one.
    pub error: Option<String>,
    /// Where the web app is, for the pairing line.
    pub web_url: Option<String>,
    /// `valk --remote HOST`: the list is that machine's, not this one's.
    pub remote: Option<String>,
}

/// What a key on the page asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Do {
    Nothing,
    /// Back to the settings panel.
    Close,
    /// Open this host's sessions: `valk --remote NAME`.
    Open(String),
    /// Write `hosts` as this.
    Set(Vec<String>),
}

/// A row's reachability, as a word in a state color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reach {
    Checking,
    Reachable,
    Outdated,
    Unreachable,
}

impl Reach {
    fn word(self) -> &'static str {
        match self {
            Reach::Checking => "checking",
            Reach::Reachable => "reachable",
            Reach::Outdated => "outdated",
            Reach::Unreachable => "unreachable",
        }
    }

    fn color(self, t: &Theme) -> Color {
        match self {
            Reach::Checking => t.working,
            Reach::Reachable => t.done,
            Reach::Outdated | Reach::Unreachable => t.blocked,
        }
    }
}

/// A `hosts` entry's machine name, without its port.
pub(crate) fn name(entry: &str) -> &str {
    entry.split(':').next().unwrap_or(entry)
}

impl Page {
    /// The daemon's `hosts`, or why it refused a change.
    pub(crate) fn listed(&mut self, hosts: Result<Vec<String>, String>) {
        match hosts {
            Ok(hosts) => {
                self.cursor = self.cursor.min(hosts.len().saturating_sub(1));
                self.probes.retain(|e, _| hosts.contains(e));
                self.hosts = Some(hosts);
                self.error = None;
            }
            Err(e) => {
                // A refused add leaves the cursor where the list still ends.
                self.cursor = self.cursor.min(self.entries().len().saturating_sub(1));
                self.error = Some(e);
            }
        }
    }

    /// What the hosts said, at `now` (ms).
    pub(crate) fn probed(&mut self, probes: Vec<HostProbe>, now: u64) {
        self.checking = false;
        for p in probes {
            if !matches!(p.answer, HostAnswer::Unreachable(_)) {
                self.seen.insert(p.entry.clone(), now);
            }
            self.probes.insert(p.entry.clone(), p);
        }
    }

    pub(crate) fn reach(&self, entry: &str) -> Reach {
        match self.probes.get(entry).map(|p| &p.answer) {
            None => Reach::Checking,
            Some(HostAnswer::Hello { protocol, .. }) if *protocol != PROTOCOL => Reach::Outdated,
            Some(HostAnswer::Hello { .. } | HostAnswer::Older) => Reach::Reachable,
            Some(HostAnswer::Unreachable(_)) => Reach::Unreachable,
        }
    }

    fn entries(&self) -> &[String] {
        self.hosts.as_deref().unwrap_or(&[])
    }

    /// One key. Mouse reports and pastes are the caller's to drop.
    pub(crate) fn key(&mut self, key: &[u8], whole: bool) -> Do {
        if let Some(text) = &mut self.adding {
            match key {
                b"\r" => {
                    let entry = self.adding.take().unwrap_or_default();
                    let entry = entry.trim().to_ascii_lowercase();
                    if entry.is_empty() {
                        return Do::Nothing;
                    }
                    if !valkyrie_proto::valid_host_entry(&entry) {
                        self.error = Some(format!(
                            "{entry:?} isn't a machine name (with an optional :port)"
                        ));
                        return Do::Nothing;
                    }
                    let mut hosts = self.entries().to_vec();
                    if hosts.contains(&entry) {
                        self.error = Some(format!("{entry} is already listed"));
                        return Do::Nothing;
                    }
                    hosts.push(entry);
                    self.cursor = hosts.len() - 1;
                    return Do::Set(hosts);
                }
                b"\x1b" if whole => self.adding = None,
                [0x7f] | [0x08] => {
                    text.pop();
                }
                [c] if (c.is_ascii_alphanumeric() || matches!(c, b'-' | b':'))
                    && text.len() < 69 =>
                {
                    text.push(c.to_ascii_lowercase() as char);
                }
                _ => {}
            }
            return Do::Nothing;
        }
        let armed = self.armed.take();
        let last = self.entries().len().saturating_sub(1);
        let here = self.entries().get(self.cursor).cloned();
        match key {
            b"\x1b" if whole => return Do::Close,
            b"q" | [0x03] => return Do::Close,
            _ if self.remote.is_some() || self.hosts.is_none() => {}
            b"k" | b"\x1b[A" | b"\x1bOA" => self.cursor = self.cursor.saturating_sub(1),
            b"j" | b"\x1b[B" | b"\x1bOB" => self.cursor = (self.cursor + 1).min(last),
            b"n" => {
                self.error = None;
                self.adding = Some(String::new());
            }
            b"\r" => {
                if let Some(entry) = here {
                    return Do::Open(name(&entry).to_owned());
                }
            }
            b"x" => {
                let Some(entry) = here else {
                    return Do::Nothing;
                };
                if armed.as_ref() != Some(&entry) {
                    self.armed = Some(entry);
                    return Do::Nothing;
                }
                let hosts: Vec<String> = self
                    .entries()
                    .iter()
                    .filter(|e| **e != entry)
                    .cloned()
                    .collect();
                return Do::Set(hosts);
            }
            _ => {}
        }
        Do::Nothing
    }

    /// What a row says under its name: why it isn't reachable, or what Enter does.
    fn detail(&self, entry: &str) -> String {
        let name = name(entry);
        match self.probes.get(entry).map(|p| &p.answer) {
            None => "Checking…".into(),
            Some(HostAnswer::Hello { protocol, .. }) if *protocol != PROTOCOL => format!(
                "{name} runs protocol {protocol}, this app speaks {PROTOCOL}: upgrade one of them"
            ),
            Some(HostAnswer::Hello { .. } | HostAnswer::Older) => {
                format!("↩ opens its sessions over valk --remote {name}")
            }
            Some(HostAnswer::Unreachable(why)) => why.clone(),
        }
    }

    /// The row's faint words: version, last seen, pushes.
    fn meta(&self, entry: &str, now: u64) -> String {
        let probe = self.probes.get(entry);
        let version = match probe.map(|p| &p.answer) {
            Some(HostAnswer::Hello { version, .. }) => version.clone(),
            Some(HostAnswer::Older) => "older release".into(),
            _ => "version unknown".into(),
        };
        let seen = match self.seen.get(entry) {
            Some(&at) => format!("seen {} ago", crate::age(at, now)),
            None => "seen never".into(),
        };
        let pushes = match probe {
            Some(p) if p.pushes => "pushes through home",
            Some(_) => "no pushes from it yet",
            None => "",
        };
        [version.as_str(), seen.as_str(), pushes]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// How to pair a host for the phone: the web app's, said where.
    fn pair_lines(&self) -> [String; 2] {
        let at = self.web_url.as_deref().unwrap_or("the web app");
        [
            "To pair a host for your phone: get a code there (p, or valk web pair)".into(),
            format!("and type it in Settings › Connections at {at}"),
        ]
    }

    /// The dialog, in the middle of the screen, over what the caller dimmed.
    pub(crate) fn draw(&self, frame: &mut ratatui::Frame, t: &Theme, now: u64) {
        let area = frame.area();
        let width = 76.min(area.width);
        let inner = (width as usize).saturating_sub(2);
        let room = inner.saturating_sub(4);
        let faint = |s: String| Line::from(format!("  {}", crate::fit(&s, room + 2)).fg(t.muted));
        let mut lines = vec![Line::default()];
        lines.push(Line::from(vec![
            "  This machine  ".fg(t.muted),
            "home".fg(t.fg).bold(),
            format!("  {}", env!("CARGO_PKG_VERSION")).fg(t.muted),
        ]));
        lines.push(Line::default());
        if let Some(host) = &self.remote {
            lines.push(faint(format!(
                "These are {host}'s. Each machine keeps its own: open Connections in"
            )));
            lines.push(faint(
                "the valk you started on the machine you're at.".into(),
            ));
        } else {
            lines.push(Line::from("  Other hosts".fg(t.muted)));
            match &self.hosts {
                None => lines.push(faint("Asking the daemon for its hosts…".into())),
                Some(hosts) if hosts.is_empty() => {
                    lines.push(faint(
                        "None yet. Add a machine on your tailnet that runs Valkyrie with".into(),
                    ));
                    lines.push(faint(
                        "Other machines on in its Web server settings: n, then its name.".into(),
                    ));
                }
                Some(hosts) => {
                    // Three lines a host, under the ten the dialog always has; slide to
                    // keep the cursor in view.
                    let fits = (area.height.saturating_sub(12) / 3).max(1) as usize;
                    let start = self.cursor.saturating_sub(fits.saturating_sub(1));
                    for (i, entry) in hosts.iter().enumerate().skip(start).take(fits) {
                        lines.extend(self.row(entry, i == self.cursor, inner, now, t));
                    }
                }
            }
        }
        lines.push(Line::default());
        if let Some(text) = &self.adding {
            lines.push(Line::from(vec![
                "  Add  ".fg(t.muted),
                format!("{text}▏").fg(t.accent).bold(),
            ]));
            lines.push(faint(
                "its tailnet machine name, with :port if it isn't 7879".into(),
            ));
        } else if let Some(e) = &self.error {
            lines.push(Line::from(
                format!("  {}", crate::fit(e, room + 2)).fg(t.blocked),
            ));
        } else if let Some(entry) = &self.armed {
            lines.push(Line::from(
                format!("  Remove {}? x again", name(entry)).fg(t.needs),
            ));
        } else if self.remote.is_none() {
            for l in self.pair_lines() {
                lines.push(faint(l));
            }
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
        frame.render_widget(Clear, rect);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(style::Style::new().fg(t.accent))
            .title(" Connections ".fg(t.fg).bold())
            .title_bottom(Line::from(self.hints(t)).centered())
            .style(style::Style::new().bg(t.panel).fg(t.fg));
        frame.render_widget(Paragraph::new(lines).block(block), rect);
    }

    /// A host's three lines: name and reachability, its faint words, and why.
    fn row(
        &self,
        entry: &str,
        here: bool,
        inner: usize,
        now: u64,
        t: &Theme,
    ) -> [Line<'static>; 3] {
        let reach = self.reach(entry);
        let room = inner.saturating_sub(6);
        let port = entry.split_once(':').map(|(_, p)| format!(" :{p}"));
        let mut top = Line::from(vec![
            "  ".into(),
            if here {
                name(entry).to_owned().fg(t.fg).bold()
            } else {
                name(entry).to_owned().fg(t.fg)
            },
            port.unwrap_or_default().fg(t.muted),
            "  ".into(),
            reach.word().fg(reach.color(t)),
        ]);
        let pad = inner.saturating_sub(top.width());
        top.spans.push(" ".repeat(pad).into());
        let top = if here {
            top.style(style::Style::new().bg(t.selection))
        } else {
            top
        };
        let meta =
            Line::from(format!("    {}", crate::fit(&self.meta(entry, now), room)).fg(t.muted));
        let why = Line::from(format!("    {}", crate::fit(&self.detail(entry), room)).fg(
            match reach {
                Reach::Outdated | Reach::Unreachable => t.blocked,
                _ => t.muted,
            },
        ));
        [top, meta, why]
    }

    /// At most five, the first the primary action (rule 9).
    fn hints(&self, t: &Theme) -> Vec<Span<'static>> {
        let hint = |k: &'static str, w: &'static str| [k.fg(t.accent).bold(), w.fg(t.muted)];
        if self.adding.is_some() {
            return [hint(" ↩ ", "add "), hint(" esc ", "cancel ")].concat();
        }
        if self.remote.is_some() || self.hosts.is_none() {
            return hint(" esc ", "back ").to_vec();
        }
        if self.entries().is_empty() {
            return [hint(" n ", "add a host "), hint(" esc ", "back ")].concat();
        }
        [
            hint(" ↩ ", "open "),
            hint(" n ", "add "),
            hint(" x ", "remove "),
            hint(" esc ", "back "),
        ]
        .concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(entry: &str, answer: HostAnswer, pushes: bool) -> HostProbe {
        HostProbe {
            entry: entry.into(),
            answer,
            pushes,
        }
    }

    fn page(hosts: &[&str]) -> Page {
        let mut p = Page::default();
        p.listed(Ok(hosts.iter().map(|h| h.to_string()).collect()));
        p
    }

    #[test]
    fn a_row_says_what_the_host_answered() {
        let mut p = page(&["box", "laptop:7900", "far", "old"]);
        assert_eq!(p.reach("box"), Reach::Checking);
        p.probed(
            vec![
                probe(
                    "box",
                    HostAnswer::Hello {
                        version: "0.9.1".into(),
                        protocol: PROTOCOL,
                    },
                    true,
                ),
                probe(
                    "laptop:7900",
                    HostAnswer::Hello {
                        version: "0.8.0".into(),
                        protocol: PROTOCOL - 2,
                    },
                    false,
                ),
                probe(
                    "far",
                    HostAnswer::Unreachable("far didn't answer".into()),
                    false,
                ),
                probe("old", HostAnswer::Older, false),
            ],
            60_000,
        );
        assert_eq!(p.reach("box"), Reach::Reachable);
        assert_eq!(
            p.meta("box", 120_000),
            "0.9.1 · seen 1m ago · pushes through home"
        );
        assert!(p.detail("box").contains("valk --remote box"));
        // A version mismatch is a row, not a failure.
        assert_eq!(p.reach("laptop:7900"), Reach::Outdated);
        assert_eq!(
            p.detail("laptop:7900"),
            format!(
                "laptop runs protocol {}, this app speaks {PROTOCOL}: upgrade one of them",
                PROTOCOL - 2
            )
        );
        assert_eq!(p.reach("far"), Reach::Unreachable);
        assert_eq!(
            p.meta("far", 0),
            "version unknown · seen never · no pushes from it yet"
        );
        assert_eq!(p.reach("old"), Reach::Reachable);
        // Unreachable later keeps when it was last seen.
        p.probed(
            vec![probe("box", HostAnswer::Unreachable("gone".into()), true)],
            90_000,
        );
        assert_eq!(p.seen.get("box"), Some(&60_000));
    }

    #[test]
    fn n_adds_x_twice_removes_and_enter_opens() {
        let mut p = page(&["box"]);
        assert_eq!(p.key(b"\r", true), Do::Open("box".into()));
        p.key(b"n", true);
        for c in b"Laptop:7900" {
            p.key(&[*c], true);
        }
        assert_eq!(p.adding.as_deref(), Some("laptop:7900"));
        assert_eq!(
            p.key(b"\r", true),
            Do::Set(vec!["box".into(), "laptop:7900".into()])
        );
        p.listed(Ok(vec!["box".into(), "laptop:7900".into()]));
        assert_eq!(p.cursor, 1);
        // A refused add puts the cursor back on the list.
        p.key(b"n", true);
        p.key(b"z", true);
        p.key(b"\r", true);
        assert_eq!(p.cursor, 2);
        p.listed(Err("for the user".into()));
        assert_eq!(p.cursor, 1);
        // Enter opens by name, never with the port.
        assert_eq!(p.key(b"\r", true), Do::Open("laptop".into()));
        // Bad and repeated names are refused here.
        p.key(b"n", true);
        p.key(b":", true);
        assert_eq!(p.key(b"\r", true), Do::Nothing);
        assert!(p.error.is_some());
        p.key(b"n", true);
        for c in b"box" {
            p.key(&[*c], true);
        }
        assert_eq!(p.key(b"\r", true), Do::Nothing);
        assert_eq!(p.error.as_deref(), Some("box is already listed"));
        // x asks first; anything else disarms.
        assert_eq!(p.key(b"x", true), Do::Nothing);
        assert_eq!(p.armed.as_deref(), Some("laptop:7900"));
        p.key(b"k", true);
        assert_eq!(p.armed, None);
        assert_eq!(p.key(b"x", true), Do::Nothing);
        assert_eq!(p.key(b"x", true), Do::Set(vec!["laptop:7900".into()]));
        // Esc cancels typing, then goes back.
        p.key(b"n", true);
        assert_eq!(p.key(b"\x1b", true), Do::Nothing);
        assert_eq!(p.adding, None);
        assert_eq!(p.key(b"\x1b", true), Do::Close);
    }

    #[test]
    fn under_remote_and_before_the_daemon_answers_only_esc_works() {
        let mut p = Page {
            remote: Some("box".into()),
            ..page(&["laptop"])
        };
        assert_eq!(p.key(b"\r", true), Do::Nothing);
        assert_eq!(p.key(b"n", true), Do::Nothing);
        assert_eq!(p.key(b"q", true), Do::Close);
        let mut p = Page::default();
        assert_eq!(p.key(b"n", true), Do::Nothing);
        assert_eq!(p.key(b"\x1b", true), Do::Close);
    }
}
