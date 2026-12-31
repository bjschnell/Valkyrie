//! What the TUI looks and sounds like: the theme and whether sessions take its
//! colors, how the tabs are drawn and on which side, which sound pings make
//! (or none), whether to look for a newer release, and the direct keys (`keys`, which `.` remaps). Kept in
//! `settings.toml` in Valkyrie's config directory, which `,` edits (or any editor:
//! it is plain `key = value`). At start `$VALK_THEME`, `$VALK_SESSION_COLORS`,
//! `$VALK_TABS`, `$VALK_TAB_SIDE`, `$VALK_TAB_DETAIL`, `$VALK_SOUND`,
//! `$VALK_PROJECT_CONTEXT` and `$VALK_UPDATES` win over it.

use crate::keys::Keymap;
use crate::ping::Noise;
use crate::theme::{DRACULA, Theme};
use std::path::{Path, PathBuf};

/// How the tab strip is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabStyle {
    /// Flat tabs on the page, the attached one underlined in the accent.
    Underline,
    /// Flat tabs; the attached one has an accent bar along its top and no rule
    /// under it, so it opens into the session like a folder's tab.
    Folder,
    /// Cards on a darker strip, the attached one marked with a bar.
    Cards,
}

/// Where the tabs are: a strip above the session, or a column beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabSide {
    Top,
    Left,
    Right,
}

impl TabStyle {
    pub const ALL: &[TabStyle] = &[TabStyle::Underline, TabStyle::Folder, TabStyle::Cards];

    pub fn name(self) -> &'static str {
        match self {
            TabStyle::Underline => "underline",
            TabStyle::Folder => "folder",
            TabStyle::Cards => "cards",
        }
    }

    /// Rows a strip on top takes: the name, then (unless `minimal`) what runs and
    /// its state; under flat tabs their rule, and over folder tabs the attached
    /// one's bar.
    pub fn rows(self, minimal: bool) -> u16 {
        let text = if minimal { 1 } else { 2 };
        match self {
            TabStyle::Folder => text + 2,
            TabStyle::Underline => text + 1,
            TabStyle::Cards => text,
        }
    }
}

impl TabSide {
    pub const ALL: &[TabSide] = &[TabSide::Top, TabSide::Left, TabSide::Right];

    pub fn name(self) -> &'static str {
        match self {
            TabSide::Top => "top",
            TabSide::Left => "left",
            TabSide::Right => "right",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Settings {
    pub theme: &'static Theme,
    /// Sessions draw their default and ANSI colors from the theme, not from the
    /// terminal Valkyrie runs in.
    pub themed_sessions: bool,
    pub tabs: TabStyle,
    pub tab_side: TabSide,
    /// Each tab is one row, its state's icon and its name, with no program or
    /// state word: the peek still has those.
    pub minimal_tabs: bool,
    /// The TUI starts on the Chat section instead of the Inbox (#499). The
    /// Inbox's count still carries what waits on you.
    pub open_on_chat: bool,
    /// Work's Flow shows tiles, not rows (backlog #483): `t` there, as last picked.
    pub flow_tiles: bool,
    /// Pings make a sound, `noise`; off is `none` in the panel. `noise` stays as
    /// it was, so `sound = on` brings it back.
    pub sound: bool,
    pub noise: Noise,
    /// Toasts also go out as desktop notifications (not over SSH).
    pub desktop: bool,
    /// An agent's new backlog proposal pops up as a toast (#194).
    pub proposals: bool,
    /// Agents in Valkyrie sessions get the project's decisions.
    pub context: bool,
    /// The home screen says when a newer release is out (release builds; GitHub is
    /// asked at most once a day).
    pub updates: bool,
    /// Which features get used is counted in `usage.jsonl` for `valk stats`
    /// (backlog #176). Off by default; nothing leaves the machine.
    pub analytics: bool,
    /// The daemon keeps `valk web` running on localhost (backlog #316). The
    /// daemon reads it, as it reads `context`.
    pub web_server: bool,
    /// The daemon follows main (backlog #377): `follow_main`, which the daemon
    /// writes; the panel asks it to, as for `web_server`.
    pub follow_main: bool,
    /// A second agent reviews each piece's pull request (backlog #571):
    /// `piece_reviews`, which the daemon writes too. Off by default: it costs quota.
    pub piece_reviews: bool,
    pub keys: Keymap,
}

impl PartialEq for Settings {
    fn eq(&self, other: &Self) -> bool {
        // Two tuples: one of 13 has no `==`.
        let look = |s: &Self| {
            (
                s.theme.name,
                s.themed_sessions,
                s.tabs,
                s.tab_side,
                s.minimal_tabs,
                s.open_on_chat,
                s.flow_tiles,
            )
        };
        let rest = |s: &Self| {
            (
                s.sound,
                s.noise,
                s.desktop,
                s.proposals,
                s.context,
                s.updates,
                s.analytics,
                s.web_server,
                s.follow_main,
                s.piece_reviews,
                s.keys,
            )
        };
        look(self) == look(other) && rest(self) == rest(other)
    }
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.to_toml())
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: &DRACULA,
            themed_sessions: true,
            tabs: TabStyle::Underline,
            tab_side: TabSide::Top,
            minimal_tabs: false,
            open_on_chat: false,
            flow_tiles: false,
            sound: true,
            desktop: true,
            proposals: true,
            noise: Noise::Chime,
            context: true,
            updates: true,
            analytics: false,
            web_server: true,
            follow_main: false,
            piece_reviews: false,
            keys: Keymap::default(),
        }
    }
}

/// The rows of the settings panel, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Theme,
    SessionColors,
    Tabs,
    TabSide,
    TabDetail,
    OpenOn,
    Sound,
    Desktop,
    Proposals,
    Context,
    Updates,
    Analytics,
    WebServer,
    /// The user's other machines: a page of its own, kept by the
    /// daemon (`hosts`).
    Connections,
    FollowMain,
    PieceReviews,
}

impl Field {
    pub const ALL: &[Field] = &[
        Field::Theme,
        Field::SessionColors,
        Field::Tabs,
        Field::TabSide,
        Field::TabDetail,
        Field::OpenOn,
        Field::Sound,
        Field::Desktop,
        Field::Proposals,
        Field::Context,
        Field::Updates,
        Field::Analytics,
        Field::WebServer,
        Field::Connections,
        Field::FollowMain,
        Field::PieceReviews,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Field::Theme => "Theme",
            Field::SessionColors => "Sessions",
            Field::Tabs => "Tab style",
            Field::TabSide => "Tabs on",
            Field::TabDetail => "Tab detail",
            Field::OpenOn => "Open on",
            Field::Sound => "Sound",
            Field::Desktop => "Desktop",
            Field::Proposals => "Proposals",
            Field::Context => "Context",
            Field::Updates => "Updates",
            Field::Analytics => "Analytics",
            Field::WebServer => "Web server",
            Field::Connections => "Connections",
            Field::FollowMain => "Auto-update",
            Field::PieceReviews => "PR reviews",
        }
    }
}

impl Settings {
    /// The file, else the picks older versions kept one per file, then the
    /// environment over either.
    pub fn load() -> Settings {
        let mut settings = Settings::kept(&path());
        for (key, var) in [
            ("theme", "VALK_THEME"),
            ("session_colors", "VALK_SESSION_COLORS"),
            ("tabs", "VALK_TABS"),
            ("tab_side", "VALK_TAB_SIDE"),
            ("tab_detail", "VALK_TAB_DETAIL"),
            ("open_on", "VALK_OPEN_ON"),
            ("sound", "VALK_SOUND"),
            ("desktop", "VALK_DESKTOP"),
            ("proposals", "VALK_PROPOSALS"),
            ("context", "VALK_PROJECT_CONTEXT"),
            ("updates", "VALK_UPDATES"),
            ("analytics", "VALK_ANALYTICS"),
            ("web_server", "VALK_WEB_SERVER"),
            ("follow_main", "VALK_FOLLOW_MAIN"),
            ("piece_reviews", "VALK_PIECE_REVIEWS"),
        ] {
            if let Ok(value) = std::env::var(var) {
                settings.set(key, &value);
            }
        }
        settings
    }

    /// What `path` holds, else the picks older versions kept one per file; no
    /// environment.
    pub fn kept(path: &Path) -> Settings {
        let mut settings = Settings::default();
        match std::fs::read_to_string(path) {
            Ok(text) => settings.apply(&text),
            Err(_) => settings.apply_legacy(),
        }
        settings
    }

    /// Keeps `field` as it is in `self`, and only it: the rest of the file stays as
    /// it is, so neither an environment override nor another TUI's older picks
    /// are written over it. Failing to save is not worth an error.
    pub fn save_field(&self, field: Field, path: &Path) {
        Settings::save_with(path, |kept| match field {
            Field::Theme => kept.theme = self.theme,
            Field::SessionColors => kept.themed_sessions = self.themed_sessions,
            Field::Tabs => kept.tabs = self.tabs,
            Field::TabSide => kept.tab_side = self.tab_side,
            Field::TabDetail => kept.minimal_tabs = self.minimal_tabs,
            Field::OpenOn => kept.open_on_chat = self.open_on_chat,
            Field::Sound => (kept.sound, kept.noise) = (self.sound, self.noise),
            Field::Desktop => kept.desktop = self.desktop,
            Field::Proposals => kept.proposals = self.proposals,
            Field::Context => kept.context = self.context,
            Field::Updates => kept.updates = self.updates,
            Field::Analytics => kept.analytics = self.analytics,
            Field::WebServer => kept.web_server = self.web_server,
            // The daemon's to write.
            Field::FollowMain | Field::PieceReviews | Field::Connections => {}
        });
    }

    /// Keeps the keymap as it is in `self`, and only it (as `save_field`).
    pub fn save_keys(&self, path: &Path) {
        Settings::save_with(path, |kept| kept.keys = self.keys);
    }

    /// Keeps whether Flow shows tiles, and only it (as `save_field`).
    pub fn save_flow(&self, path: &Path) {
        Settings::save_with(path, |kept| kept.flow_tiles = self.flow_tiles);
    }

    fn save_with(path: &Path, change: impl FnOnce(&mut Settings)) {
        let mut kept = Settings::kept(path);
        change(&mut kept);
        let Some(dir) = path.parent() else { return };
        let _ = std::fs::create_dir_all(dir);
        // Whole or not at all: a new file renamed over the old.
        let new = dir.join(".settings.toml.new");
        let mut text = kept.to_toml();
        let others = others(&std::fs::read_to_string(path).unwrap_or_default());
        if !others.is_empty() {
            text.push_str("# Not the TUI's: kept as they were.\n");
            text.push_str(&others);
        }
        if std::fs::write(&new, text).is_ok() {
            let _ = std::fs::rename(&new, path);
        }
    }

    pub fn to_toml(self) -> String {
        format!(
            "# Valkyrie's TUI settings. `,` in valk changes them too.\n\
             theme = \"{}\"     # {}\n\
             session_colors = \"{}\"  # theme | terminal\n\
             tabs = \"{}\"      # {}\n\
             tab_side = \"{}\"  # {}\n\
             tab_detail = \"{}\"  # full | minimal: a row per tab, its state and name\n\
             open_on = \"{}\"   # inbox (Home) | chat: the section valk starts on\n\
             flow = \"{}\"      # rows | tiles: how Work shows Flow\n\
             sound = \"{}\"     # none | {}\n\
             desktop = {}      # toasts also go out as desktop notifications (not over SSH)\n\
             proposals = {}    # an agent's new backlog proposal pops up as a toast\n\
             context = {}      # agents in Valkyrie sessions get the project's decisions\n\
             updates = {}      # say when a newer release is out (asks GitHub once a day)\n\
             analytics = {}    # count which features get used, for `valk stats` (stays on this machine)\n\
             web_server = {}   # the daemon keeps the web app running, on localhost only\n\
             # Direct keys, where they differ from the defaults: `.` on the home screen.\n\
             {}",
            self.theme.name,
            names(crate::theme::all().iter().map(|t| t.name)),
            self.value(Field::SessionColors),
            self.tabs.name(),
            names(TabStyle::ALL.iter().map(|s| s.name())),
            self.tab_side.name(),
            names(TabSide::ALL.iter().map(|s| s.name())),
            self.value(Field::TabDetail),
            // The stored word, not the "home" the panel shows (#581).
            if self.open_on_chat { "chat" } else { "inbox" },
            if self.flow_tiles { "tiles" } else { "rows" },
            self.value(Field::Sound),
            names(Noise::ALL.iter().map(|n| n.name())),
            self.desktop,
            self.proposals,
            self.context,
            self.updates,
            self.analytics,
            self.web_server,
            self.keys.to_toml(),
        )
    }

    /// Takes `key = value` lines (a flat TOML file); unknown keys, unknown values
    /// and anything else are skipped, so a typo costs one setting, not all of them.
    pub fn apply(&mut self, text: &str) {
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("");
            if let Some((key, value)) = line.split_once('=') {
                let value = value.trim();
                let value = value.trim_matches('"').trim_matches('\'');
                self.set(key.trim(), value);
            }
        }
    }

    fn set(&mut self, key: &str, value: &str) {
        let value = value.trim();
        match key {
            "theme" => {
                if let Some(theme) = Theme::by_name(value) {
                    self.theme = theme;
                }
            }
            "session_colors" => match value {
                "theme" => self.themed_sessions = true,
                "terminal" => self.themed_sessions = false,
                _ => {}
            },
            "tabs" => {
                if let Some(&style) = find(TabStyle::ALL, value, |s| s.name()) {
                    self.tabs = style;
                }
            }
            "tab_side" => {
                if let Some(&side) = find(TabSide::ALL, value, |s| s.name()) {
                    self.tab_side = side;
                }
            }
            "tab_detail" => match value {
                "full" => self.minimal_tabs = false,
                "minimal" => self.minimal_tabs = true,
                _ => {}
            },
            // Older files say on or off.
            "sound" => match value {
                "true" | "on" => self.sound = true,
                "false" | "off" | "none" => self.sound = false,
                _ => {
                    if let Some(&noise) = find(Noise::ALL, value, |n| n.name()) {
                        (self.sound, self.noise) = (true, noise);
                    }
                }
            },
            "desktop" => match value {
                "true" | "on" => self.desktop = true,
                "false" | "off" => self.desktop = false,
                _ => {}
            },
            "proposals" => match value {
                "true" | "on" => self.proposals = true,
                "false" | "off" => self.proposals = false,
                _ => {}
            },
            "open_on" => match value {
                "inbox" => self.open_on_chat = false,
                "chat" => self.open_on_chat = true,
                _ => {}
            },
            "flow" => match value {
                "rows" => self.flow_tiles = false,
                "tiles" => self.flow_tiles = true,
                _ => {}
            },
            "context" => match value {
                "true" | "on" => self.context = true,
                "false" | "off" => self.context = false,
                _ => {}
            },
            "updates" => match value {
                "true" | "on" => self.updates = true,
                "false" | "off" => self.updates = false,
                _ => {}
            },
            "analytics" => match value {
                "true" | "on" => self.analytics = true,
                "false" | "off" => self.analytics = false,
                _ => {}
            },
            // As the daemon reads it: only `false` or `off` turns it off.
            "web_server" => self.web_server = !matches!(value, "false" | "off"),
            // As the daemon reads it: only `true` or `on` turns it on.
            "follow_main" => self.follow_main = matches!(value, "true" | "on"),
            "piece_reviews" => self.piece_reviews = matches!(value, "true" | "on"),
            _ => {
                if let Some(action) = key.strip_prefix("keys.") {
                    self.keys.set(action, value);
                }
            }
        }
    }

    /// Before settings.toml, each pick had its own file in the state directory.
    fn apply_legacy(&mut self) {
        let dir = valkyrie_proto::state_dir();
        for (key, file) in [
            ("theme", "tui-theme"),
            ("tabs", "tui-tabs"),
            ("sound", "tui-sound"),
        ] {
            if let Ok(value) = std::fs::read_to_string(dir.join(file)) {
                self.set(key, &value);
            }
        }
    }

    /// The value shown for `field` in the panel.
    pub fn value(&self, field: Field) -> &'static str {
        match field {
            Field::Theme => self.theme.name,
            Field::SessionColors => {
                if self.themed_sessions {
                    "theme"
                } else {
                    "terminal"
                }
            }
            Field::Tabs => self.tabs.name(),
            Field::TabSide => self.tab_side.name(),
            Field::TabDetail => {
                if self.minimal_tabs {
                    "minimal"
                } else {
                    "full"
                }
            }
            Field::Sound => {
                if self.sound {
                    self.noise.name()
                } else {
                    "none"
                }
            }
            Field::OpenOn => {
                if self.open_on_chat {
                    "chat"
                } else {
                    "home"
                }
            }
            Field::Desktop => on_off(self.desktop),
            Field::Proposals => on_off(self.proposals),
            Field::Context => on_off(self.context),
            Field::Updates => on_off(self.updates),
            Field::Analytics => on_off(self.analytics),
            Field::WebServer => on_off(self.web_server),
            Field::FollowMain => on_off(self.follow_main),
            Field::PieceReviews => on_off(self.piece_reviews),
            Field::Connections => "other hosts",
        }
    }

    /// Steps `field` to its next value (`by` 1) or its previous (`by` -1).
    pub fn cycle(&mut self, field: Field, by: isize) {
        match field {
            Field::Theme => {
                self.theme = *step(crate::theme::all(), self.theme.name, by, |t: &&Theme| {
                    t.name
                })
            }
            Field::Tabs => self.tabs = *step(TabStyle::ALL, self.tabs.name(), by, |s| s.name()),
            Field::TabSide => {
                self.tab_side = *step(TabSide::ALL, self.tab_side.name(), by, |s| s.name())
            }
            Field::SessionColors => self.themed_sessions = !self.themed_sessions,
            Field::TabDetail => self.minimal_tabs = !self.minimal_tabs,
            Field::OpenOn => self.open_on_chat = !self.open_on_chat,
            Field::Desktop => self.desktop = !self.desktop,
            Field::Proposals => self.proposals = !self.proposals,
            // None, then each noise.
            Field::Sound => {
                let choices: Vec<Option<Noise>> = std::iter::once(None)
                    .chain(Noise::ALL.iter().copied().map(Some))
                    .collect();
                let current = self.value(Field::Sound);
                match *step(&choices, current, by, |c| c.map_or("none", |n| n.name())) {
                    Some(noise) => (self.sound, self.noise) = (true, noise),
                    None => self.sound = false,
                }
            }
            Field::Context => self.context = !self.context,
            Field::Updates => self.updates = !self.updates,
            Field::Analytics => self.analytics = !self.analytics,
            Field::WebServer => self.web_server = !self.web_server,
            Field::FollowMain => self.follow_main = !self.follow_main,
            Field::PieceReviews => self.piece_reviews = !self.piece_reviews,
            // A page, not a value.
            Field::Connections => {}
        }
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// Whether agents in Valkyrie sessions get the project's decisions: the setting as
/// kept now, so the hook that injects them honors a change at once. Hooks call
/// this on every session start, so it reads one small file.
pub fn context_enabled() -> bool {
    Settings::load().context
}

/// `settings.toml` under `$XDG_CONFIG_HOME/valkyrie`, else `~/.config/valkyrie`
/// (`%APPDATA%\Valkyrie` on Windows).
pub fn path() -> PathBuf {
    valkyrie_proto::config_dir().join("settings.toml")
}

fn names<'a>(all: impl Iterator<Item = &'a str>) -> String {
    all.collect::<Vec<_>>().join(" | ")
}

fn find<'a, T>(all: &'a [T], name: &str, name_of: impl Fn(&T) -> &str) -> Option<&'a T> {
    all.iter()
        .find(|x| name_of(x).eq_ignore_ascii_case(name.trim()))
}

fn step<'a, T>(all: &'a [T], current: &str, by: isize, name_of: impl Fn(&T) -> &str) -> &'a T {
    let i = all.iter().position(|x| name_of(x) == current).unwrap_or(0);
    &all[(i as isize + by).rem_euclid(all.len() as isize) as usize]
}

/// The keys `to_toml` writes, or drops when they're back on their defaults.
const OURS: [&str; 14] = [
    "theme",
    "session_colors",
    "tabs",
    "tab_side",
    "tab_detail",
    // Gone since #763: an older file's is dropped.
    "hints",
    "open_on",
    "sound",
    "desktop",
    "proposals",
    "context",
    "updates",
    "analytics",
    "web_server",
];

/// The `key = value` lines of `text` the TUI doesn't own (`max_running`, a
/// hand-added key), as they were: a save rewrites only its own (#136).
fn others(text: &str) -> String {
    text.lines()
        .filter(|line| {
            let line = line.split('#').next().unwrap_or("");
            line.split_once('=').is_some_and(|(key, _)| {
                let key = key.trim();
                !OURS.contains(&key) && !key.starts_with("keys.")
            })
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_settings_read_back() {
        let mut s = Settings::default();
        s.cycle(Field::Theme, 1);
        s.cycle(Field::Tabs, 1);
        s.cycle(Field::TabSide, -1);
        s.cycle(Field::TabDetail, 1);
        s.cycle(Field::Sound, -1);
        s.cycle(Field::SessionColors, 1);
        s.cycle(Field::Context, 1);
        s.cycle(Field::Updates, 1);
        s.cycle(Field::Proposals, 1);
        s.cycle(Field::Analytics, 1);
        s.cycle(Field::OpenOn, 1);
        s.keys
            .bind(crate::keys::Action::Home, Some(crate::keys::Key::Alt(b'#')));
        let mut back = Settings::default();
        back.apply(&s.to_toml());
        assert_eq!(back, s);
        assert_eq!(
            back.tab_side,
            TabSide::Right,
            "-1 from top wraps to the last"
        );
        assert!(back.minimal_tabs);
        assert!(!back.sound);
        assert_eq!(s.value(Field::Sound), "none", "-1 from chime is none");
        assert!(!back.themed_sessions);
        assert!(!back.context);
        assert!(!back.updates);
        assert!(back.analytics);
        assert!(back.open_on_chat);
    }

    #[test]
    fn opens_on_the_inbox_unless_chat_is_named() {
        let mut s = Settings::default();
        // Shown as Home, stored as `inbox` still (#581).
        assert_eq!(s.value(Field::OpenOn), "home");
        assert!(s.to_toml().contains("open_on = \"inbox\""));
        s.apply("open_on = maybe\n");
        assert!(!s.open_on_chat);
        s.apply("open_on = \"chat\"\n");
        assert!(s.open_on_chat);
        s.apply("open_on = inbox\n");
        assert!(!s.open_on_chat);
    }

    #[test]
    fn analytics_is_off_unless_turned_on_and_the_hooks_read_it_alike() {
        let mut s = Settings::default();
        assert!(!s.analytics);
        assert!(!valkyrie_context::usage::enabled_in(&s.to_toml()));
        s.apply("analytics = maybe\n");
        assert!(!s.analytics);
        s.apply("analytics = on\n");
        assert!(s.analytics);
        assert!(valkyrie_context::usage::enabled_in(&s.to_toml()));
    }

    #[test]
    fn context_is_on_unless_turned_off() {
        let mut s = Settings::default();
        assert!(s.context);
        s.apply("context = maybe\n");
        assert!(s.context);
        s.apply("context = off\n");
        assert!(!s.context);
        s.apply("context = \"on\"\n");
        assert!(s.context);
    }

    #[test]
    fn pr_reviews_are_off_unless_turned_on() {
        let mut s = Settings::default();
        assert_eq!(s.value(Field::PieceReviews), "off");
        s.apply("piece_reviews = maybe\n");
        assert!(!s.piece_reviews);
        s.apply("piece_reviews = on\n");
        assert!(s.piece_reviews);
        s.apply("piece_reviews = off\n");
        assert!(!s.piece_reviews);
    }

    #[test]
    fn sound_is_a_noise_or_none() {
        let mut s = Settings::default();
        s.apply("sound = \"zap\"\n");
        assert_eq!((s.sound, s.noise), (true, Noise::Zap));
        // Off keeps the noise, so on brings it back.
        s.apply("sound = off\n");
        assert_eq!(
            (s.sound, s.noise, s.value(Field::Sound)),
            (false, Noise::Zap, "none")
        );
        s.apply("sound = on\n");
        assert_eq!(s.value(Field::Sound), "zap");
        let mut back = Settings::default();
        back.apply(&s.to_toml());
        assert_eq!(back.value(Field::Sound), "zap");
        s.cycle(Field::Sound, 1);
        assert_eq!(s.value(Field::Sound), "1up");
        s.cycle(Field::Sound, 1);
        assert_eq!(s.value(Field::Sound), "none", "the last wraps to none");
    }

    #[test]
    fn a_bad_line_costs_only_itself() {
        let mut s = Settings::default();
        s.apply("theme = \"nope\"\ntabs = cards  # a comment\nsound = maybe\nwhat = 1\n");
        assert_eq!(s.theme.name, DRACULA.name);
        assert_eq!(s.tabs, TabStyle::Cards);
        assert!(s.sound);
    }

    #[test]
    fn saving_one_field_keeps_the_rest_of_the_file() {
        let dir = std::env::temp_dir().join(format!("valkyrie-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("settings.toml");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &file,
            "theme = 'dracula'\ntabs = \"cards\"\nmax_running = 5  # mine\nkeys.home = \"alt+#\"\n",
        )
        .unwrap();
        // Started with VALK_THEME=cyberpunk, then muted: only sound is saved.
        let mut running = Settings::kept(&file);
        running.set("theme", "cyberpunk");
        running.sound = false;
        running.save_field(Field::Sound, &file);
        let kept = Settings::kept(&file);
        assert_eq!(kept.theme.name, "dracula");
        assert_eq!(kept.tabs, TabStyle::Cards);
        assert!(!kept.sound);
        // A key the TUI doesn't know survives the save, once (#136).
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(
            text.matches("max_running = 5  # mine\n").count(),
            1,
            "{text}"
        );
        // A keymap reset to its default isn't brought back from the old file.
        running.keys = crate::keys::Keymap::default();
        running.save_keys(&file);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("keys.home"), "{text}");
        assert_eq!(text.matches("max_running = 5").count(), 1, "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn desktop_is_on_until_turned_off() {
        let mut s = Settings::default();
        assert!(s.desktop);
        s.apply("desktop = off\n");
        assert_eq!(s.value(Field::Desktop), "off");
        let mut back = Settings::default();
        back.apply(&s.to_toml());
        assert!(!back.desktop);
        s.set("desktop", "on");
        assert!(s.desktop);
    }

    #[test]
    fn the_web_server_runs_until_turned_off_as_the_daemon_reads_it() {
        let mut s = Settings::default();
        assert!(s.web_server);
        // `valk web server off` and the web app write it this way.
        s.apply("web_server = off\n");
        assert_eq!(s.value(Field::WebServer), "off");
        let mut back = Settings::default();
        back.apply(&s.to_toml());
        assert!(!back.web_server);
        s.apply("web_server = maybe\n");
        assert!(s.web_server, "only off turns it off, for the daemon too");
    }

    #[test]
    fn proposals_pop_up_until_turned_off() {
        let mut s = Settings::default();
        assert!(s.proposals);
        s.apply("proposals = off\n");
        assert!(!s.proposals);
        let mut back = Settings::default();
        back.apply(&s.to_toml());
        assert!(!back.proposals);
    }

    #[test]
    fn every_value_cycles_back_to_itself() {
        let start = Settings::default();
        for &field in Field::ALL {
            let mut s = start;
            let n = match field {
                Field::Theme => crate::theme::all().len(),
                Field::Tabs => TabStyle::ALL.len(),
                Field::TabSide => TabSide::ALL.len(),
                Field::Sound => Noise::ALL.len() + 1,
                Field::SessionColors
                | Field::TabDetail
                | Field::OpenOn
                | Field::Desktop
                | Field::Proposals
                | Field::Context
                | Field::Updates
                | Field::Analytics
                | Field::WebServer
                | Field::FollowMain
                | Field::PieceReviews => 2,
                Field::Connections => 1,
            };
            for _ in 0..n {
                s.cycle(field, 1);
            }
            assert_eq!(s.value(field), start.value(field), "{field:?}");
        }
    }

    #[test]
    fn flows_tiles_are_kept_and_nothing_else_with_them() {
        let dir = std::env::temp_dir().join(format!("valkyrie-flow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.toml");
        std::fs::write(&file, "desktop = false\nhints = true\n").unwrap();
        let picked = Settings {
            flow_tiles: true,
            ..Settings::default()
        };
        picked.save_flow(&file);
        let kept = Settings::kept(&file);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(kept.flow_tiles && !kept.desktop);
    }

    /// "Key hints" is gone (#763): a file that has it still loads, and the next save
    /// drops the line.
    #[test]
    fn a_file_with_the_old_key_hints_setting_still_loads() {
        let file = std::env::temp_dir().join(format!("valkyrie-hints-{}.toml", std::process::id()));
        std::fs::write(
            &file,
            "hints = true\ntab_side = \"left\"\nmax_running = 3\n",
        )
        .unwrap();
        let kept = Settings::kept(&file);
        assert_eq!(kept.tab_side, TabSide::Left);
        kept.save_flow(&file);
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(!text.contains("hints"), "{text}");
        assert!(text.contains("max_running = 3"), "{text}");
    }
}
