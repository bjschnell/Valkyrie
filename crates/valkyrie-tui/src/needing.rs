//! Alt-n (backlog #760): one run through every session that waits on you, in Needs
//! you's order, each once, and the page it ends on. `web/src/lib/needing.ts` mirrors who
//! it goes to; both are tested on `needing.json`.

use crate::keys::{Action, Key};
use crate::keysheet::{self, Keys};
use crate::mouse::{self, Input, MouseKind};
use crate::{App, InboxRow, TabHit, find_direct, fit, next_key, personal_run, step_held};
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Clear, Paragraph};
use valkyrie_proto::{SessionId, SessionInfo, Stand};

/// The run going on, and what's kept between runs.
#[derive(Default)]
pub(crate) struct Needing {
    run: Option<Run>,
    /// Those a run has shown. Opening a blocked one takes it off the queue, and it
    /// still needs you.
    kept: Vec<SessionId>,
    /// The page a run ends on, over home: those it showed.
    end: Option<Vec<SessionId>>,
}

/// Where a run last landed, and every session it has shown, the one it began in too.
#[derive(Clone)]
struct Run {
    at: SessionId,
    shown: Vec<SessionId>,
}

/// `1 agent`, `2 agents`: `n` with the word for it.
fn count(n: usize, one: &str, more: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { more })
}

impl App {
    /// The sessions that wait on you, each once: Needs you's sessions and moves in its
    /// order, then any other whose dot says so, the longest wait first. This machine's
    /// only. One of `kept` counts while it's blocked or stopped, off the queue or not.
    fn needing_you(&self, kept: &[SessionId]) -> Vec<SessionId> {
        let live = |id: SessionId| {
            let mut all = self.sessions.iter();
            all.find(|s| s.id == id && s.exited.is_none())
        };
        let mut out = Vec::new();
        let mut add = |id| {
            if !out.contains(&id) {
                out.push(id);
            }
        };
        for row in self.waiting_rows() {
            match row {
                InboxRow::Queue(i) => {
                    if live(self.queue[i].session).is_some() {
                        add(self.queue[i].session);
                    }
                }
                // An agent at work again has its move back, whatever it left before.
                InboxRow::Move(i) => (self.moves[i].sessions.iter())
                    .filter(|&&id| live(id).is_some_and(|s| s.stands() == Stand::NeedsYou))
                    .for_each(|&id| add(id)),
                _ => {}
            }
        }
        let mut rest: Vec<&SessionInfo> = (self.sessions.iter())
            .filter(|s| s.exited.is_none() && s.unattended.is_none())
            .filter(|s| match s.stand {
                Some(Stand::NeedsYou) => true,
                Some(Stand::Blocked | Stand::Stopped) => kept.contains(&s.id),
                _ => false,
            })
            .collect();
        rest.sort_by_key(|s| (s.status.since_ms, s.id));
        rest.into_iter().for_each(|s| add(s.id));
        out
    }

    /// The agents at work, in tab order.
    fn at_work(&self) -> Vec<&SessionInfo> {
        (self.sessions.iter())
            .filter(|s| !s.kind.is_chat() && !personal_run(s))
            .filter(|s| s.stands() == Stand::Working)
            .collect()
    }

    /// The run from `here`, and whether it's one going on: it does while you are where
    /// it left you; anywhere else starts one.
    fn run_from(&self, here: Option<SessionId>) -> (Run, bool) {
        match &self.needing.run {
            Some(run) if Some(run.at) == here => (run.clone(), true),
            _ => {
                let shown = here.into_iter().collect();
                (Run { at: 0, shown }, false)
            }
        }
    }

    /// Those any run has shown, and who needs you with them.
    fn waiting_for(&self, run: &Run) -> (Vec<SessionId>, Vec<SessionId>) {
        let kept: Vec<SessionId> = (self.needing.kept.iter().chain(&run.shown))
            .copied()
            .collect();
        let waiting = self.needing_you(&kept);
        (kept, waiting)
    }

    /// Where `next_needing` would go from here.
    pub(crate) fn up_next(&self) -> Option<SessionId> {
        let (run, _) = self.run_from(self.view.as_ref().map(|v| v.id));
        let (_, waiting) = self.waiting_for(&run);
        waiting.into_iter().find(|id| !run.shown.contains(id))
    }

    /// Goes to the next session that needs you, each once a run. With none left, the
    /// run ends on a page that says so; with none at all, you stay where you are.
    pub(crate) async fn next_needing(&mut self) {
        let here = self.view.as_ref().map(|v| v.id);
        let (mut run, on) = self.run_from(here);
        self.needing.run = None;
        let (kept, waiting) = self.waiting_for(&run);
        match waiting.iter().find(|id| !run.shown.contains(id)) {
            Some(&id) => {
                run.at = id;
                run.shown.push(id);
                self.needing.kept = kept;
                self.needing.kept.push(id);
                self.needing.kept.sort_unstable();
                self.needing.kept.dedup();
                self.switch_to(id).await;
                self.needing.run = Some(run);
            }
            None if on => {
                self.detach().await;
                self.status.clear();
                self.needing.end = Some(run.shown);
            }
            None => {
                let who = match here.is_some_and(|id| waiting.contains(&id)) {
                    true => "no other agent needs you",
                    false => "no agent needs you",
                };
                self.say(match self.at_work().len() {
                    0 => who.into(),
                    n => format!("{who} · {n} still working"),
                });
            }
        }
    }

    /// The page a run ended on is up.
    pub(crate) fn needing_over(&self) -> bool {
        self.view.is_none() && self.needing.end.is_some()
    }

    pub(crate) fn close_needing(&mut self) {
        self.needing.end = None;
    }

    /// Keys and clicks on the page a run ended on.
    pub(crate) async fn needing_input(&mut self, mut bytes: Vec<u8>) {
        if let Some(cut) = mouse::unfinished(&bytes) {
            self.partial = bytes.split_off(cut);
        }
        for input in mouse::split(&bytes) {
            match input {
                Input::Bytes(keys) if self.needing_over() => {
                    Box::pin(self.needing_keys(&keys)).await
                }
                Input::Mouse(m) if self.needing_over() => {
                    let at = Position::new(m.x, m.y);
                    let tabs = self.tabs_area().filter(|tabs| tabs.contains(at));
                    if m.kind != MouseKind::Press {
                        continue;
                    }
                    let Some(tabs) = tabs else { continue };
                    if let Some(TabHit::Home) = self.tab_hit(tabs, m.x, m.y) {
                        self.close_needing();
                    } else {
                        self.tab_click(tabs, m).await;
                        self.tab_drag = None;
                    }
                }
                // Something earlier in the read left the page: the rest is that's.
                Input::Bytes(keys) => Box::pin(self.on_input(keys)).await,
                Input::Mouse(_) => {}
            }
        }
    }

    async fn needing_keys(&mut self, keys: &[u8]) {
        let mut rest = keys;
        while !rest.is_empty() && self.needing_over() {
            let key = next_key(rest);
            if let Some((0, action, len)) = find_direct(rest, &self.settings.keys) {
                rest = &rest[len..];
                match action {
                    Action::Needing => self.next_needing().await,
                    // It has no strip to walk: `keys_asked` opens the keys with it.
                    Action::Tabs => {}
                    _ => {
                        self.close_needing();
                        self.on_direct(action).await;
                    }
                }
                continue;
            }
            // Home's own way to a section and to settings, from here too.
            if key == b"g" || key == b"," {
                self.close_needing();
                break;
            }
            rest = &rest[key.len()..];
            if matches!(key, b"\x1b" | b"\r" | b"\n" | b"q") {
                self.close_needing();
            }
        }
        if !rest.is_empty() {
            Box::pin(self.on_input(rest.to_vec())).await;
        }
    }

    /// The page a run ends on, where the session was: who you went past, what else
    /// waits, and who is at work.
    pub(crate) fn draw_needing(&self, frame: &mut ratatui::Frame) {
        let Some(shown) = &self.needing.end else {
            return;
        };
        let t = self.settings.theme;
        let whole = frame.area();
        frame.render_widget(Clear, whole);
        frame
            .buffer_mut()
            .set_style(whole, Style::new().bg(t.bg).fg(t.fg));
        let [body, bar] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(whole);
        let (main, tabs) = self.split_tabs(body);
        if let Some(tabs) = tabs {
            self.draw_tabs(frame, tabs);
        }

        let waiting = self.needing_you(&self.needing.kept);
        let past = waiting.iter().filter(|id| shown.contains(id)).count();
        let new = waiting.len() - past;
        // Decisions, filed items, another host's: Home has those.
        let sessions = self.queue.iter().filter(|q| !step_held(q)).count();
        let moves = (self.moves.iter())
            .filter(|m| m.sessions.iter().any(|id| waiting.contains(id)))
            .count();
        let home = self.need_you().saturating_sub(sessions + moves);

        let mut lines = vec![Line::default()];
        lines.push(match waiting.is_empty() && home == 0 {
            true => Line::from("Nothing needs you".fg(t.fg).bold()),
            false => Line::from("That is everyone for now".fg(t.fg).bold()),
        });
        if past > 0 {
            let still = if past == 1 {
                "It still needs"
            } else {
                "They still need"
            };
            lines.push(
                format!("You skipped {past}. {still} you.")
                    .fg(t.needs)
                    .into(),
            );
        }
        if new > 0 {
            let now = if new == 1 { "needs" } else { "need" };
            lines.push(format!("{new} more {now} you now.").fg(t.needs).into());
        }
        if home > 0 {
            let on = count(home, "other thing waits", "other things wait");
            lines.push(format!("{on} on Home.").fg(t.muted).into());
        }
        let unheard = self.far.unheard();
        if !unheard.is_empty() {
            let who = unheard.join(", ");
            lines.push(format!("{who} not heard from.").fg(t.muted).into());
        }
        lines.push(Line::default());

        let area = Rect {
            x: main.x + 2.min(main.width),
            width: main.width.saturating_sub(4),
            ..main
        };
        let work = self.at_work();
        lines.push(match work.is_empty() {
            true => "Nobody is working".fg(t.muted).into(),
            false => "Still working".fg(t.muted).into(),
        });
        let room = (area.height as usize).saturating_sub(lines.len() + 1);
        let fits = if work.len() > room {
            room.saturating_sub(1)
        } else {
            room
        };
        for s in work.iter().take(fits) {
            let (number, title) = match self.item_on(s.id) {
                Some(i) => (format!("#{} ", i.number), i.title),
                None => (String::new(), s.name.clone()),
            };
            let left = (area.width as usize).saturating_sub(2 + number.chars().count());
            lines.push(Line::from(vec![
                "○ ".fg(t.working),
                number.fg(t.muted),
                fit(&title, left).fg(t.fg),
            ]));
        }
        if work.len() > fits {
            lines.push(
                format!("  and {} more", work.len() - fits)
                    .fg(t.muted)
                    .into(),
            );
        }
        frame.render_widget(Paragraph::new(lines), area);

        let label = |a| self.settings.keys.get(a).map(Key::label);
        let mut keys = Keys::page("After going through everyone");
        if let Some(key) = label(Action::Needing).filter(|_| !waiting.is_empty()) {
            keys = keys.key(key, "go through who still needs you");
        }
        keys = keys.key("↩", "home").key("esc", "home");
        if let Some(key) = label(Action::Last) {
            keys = keys.key(key, "the session you were last on");
        }
        let line = keysheet::footer(&keys.sections(), bar, t);
        frame.render_widget(Paragraph::new(line).style(Style::new().bg(t.panel)), bar);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{answering_app, info, queued, whole};
    use valkyrie_proto::{Move, ServerMsg};

    const ALT_N: &[u8] = b"\x1bn";

    fn session(id: SessionId, stand: &str) -> SessionInfo {
        let mut s = info(id);
        s.name = format!("s{id}");
        s.stand = Some(serde_json::from_value(stand.into()).unwrap());
        s
    }

    fn merge(of: &[SessionId], since: u64, holds: u32) -> Move {
        serde_json::from_value(serde_json::json!({"kind": "merge",
            "text": format!("merge {of:?} {since}"), "what": "w",
            "door": {"to": "pr", "url": "https://x/1"}, "from": ["k"], "sessions": of,
            "last_ms": since, "holds": holds}))
        .unwrap()
    }

    fn push(app: &mut App, items: Vec<valkyrie_proto::QueueItem>, moves: Vec<Move>) {
        let replies = Vec::new();
        app.on_push(ServerMsg::Queue {
            items,
            moves,
            replies,
        })
        .unwrap();
    }

    async fn app(name: &str, sessions: Vec<SessionInfo>) -> (App, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("valk-{name}-{}", std::process::id()));
        let (app, _) = answering_app(&dir, sessions).await;
        (app, dir)
    }

    fn here(app: &App) -> Option<SessionId> {
        app.view.as_ref().map(|v| v.id)
    }

    /// The cases the web app is tested on too (`needing.test.ts`).
    #[tokio::test]
    async fn who_needs_you_is_the_same_as_on_the_web() {
        use valkyrie_proto::{HostNews, HostSaid};
        let (mut app, dir) = app("needing", Vec::new()).await;
        app.follow_hosts(vec!["box:7900".into()]);
        let hear = |app: &mut App, said| {
            app.on_far(HostNews {
                entry: "box:7900".into(),
                said,
            })
        };
        hear(&mut app, HostSaid::Linked);
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../valkyrie-proto/tests/fixtures/needing.json"
        ))
        .unwrap();
        for case in cases {
            let ids = |v: &serde_json::Value| -> Vec<SessionId> {
                serde_json::from_value(v.clone()).unwrap_or_default()
            };
            app.sessions = (case["sessions"].as_array().unwrap().iter())
                .map(|s| {
                    let id = s["id"].as_u64().unwrap() as u32;
                    let mut i = session(id, s["stand"].as_str().unwrap());
                    i.status.since_ms = s["since"].as_u64().unwrap_or(0);
                    i.exited = s["exited"].as_bool().map(|_| Some(0));
                    i
                })
                .collect();
            let rows = |far: bool| {
                let (mut items, mut moves) = (Vec::new(), Vec::new());
                for r in case["rows"].as_array().unwrap() {
                    if r["far"].as_bool().unwrap_or_default() != far {
                        continue;
                    }
                    let since = r["since"].as_u64().unwrap();
                    let holds = r["holds"].as_u64().unwrap_or(0) as u32;
                    if let Some(id) = r["session"].as_u64() {
                        let mut q = queued(id as u32);
                        (q.status.since_ms, q.holds) = (since, holds);
                        items.push(q);
                    } else {
                        moves.push(merge(&ids(&r["of"]), since, holds));
                    }
                }
                (items, moves)
            };
            let (items, moves) = rows(false);
            push(&mut app, items, moves);
            let (items, moves) = rows(true);
            let replies = Vec::new();
            let far = ServerMsg::Queue {
                items,
                moves,
                replies,
            };
            hear(&mut app, HostSaid::Push(Box::new(far)));
            let got = app.needing_you(&ids(&case["kept"]));
            assert_eq!(serde_json::json!(got), case["want"], "{}", case["name"]);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_run_shows_each_once_and_ends_on_who_was_skipped() {
        let of = [
            (1, "working"),
            (2, "needs_you"),
            (3, "needs_you"),
            (4, "blocked"),
        ];
        let sessions = of.map(|(id, stand)| session(id, stand));
        let (mut app, dir) = app("run", sessions.to_vec()).await;
        let moves = || vec![merge(&[3], 1, 0), merge(&[2], 5, 0)];
        push(&mut app, vec![queued(4)], moves());
        for id in [4, 3, 2] {
            app.on_input(ALT_N.to_vec()).await;
            assert_eq!(here(&app), Some(id));
            // Read, a blocked one leaves the queue; it still needs you.
            push(&mut app, Vec::new(), moves());
        }
        // One is answered; the others were skipped.
        // (Going home reads the fake daemon's list again, where 2 still waits.)
        let answered = |app: &mut App| {
            app.sessions[1].stand = Some(Stand::Working);
            push(app, Vec::new(), vec![merge(&[3], 1, 0)]);
        };
        answered(&mut app);
        app.on_input(ALT_N.to_vec()).await;
        assert_eq!(here(&app), None);
        answered(&mut app);
        let screen = whole(&mut app, 100, 24).join("\n");
        for want in [
            "That is everyone for now",
            "You skipped 2. They still need you.",
            "Still working",
            "○ s1",
        ] {
            assert!(screen.contains(want), "{want}: {screen}");
        }
        // `?` says its keys; esc shuts them, and leaves the page.
        app.on_input(b"?".to_vec()).await;
        let keys = whole(&mut app, 100, 24).join("\n");
        assert!(keys.contains("go through who still needs you"), "{keys}");
        app.on_input(b"\x1b".to_vec()).await;
        assert!(app.needing_over());
        // j is home's, which is behind it.
        let row = app.selected;
        app.on_input(b"j".to_vec()).await;
        assert!(app.needing_over() && app.selected == row);
        // A new run goes back to the skipped ones.
        for id in [3, 4] {
            app.on_input(ALT_N.to_vec()).await;
            assert_eq!(here(&app), Some(id));
            answered(&mut app);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_end_says_nothing_needs_you_and_leads_home_or_back() {
        let sessions = vec![session(1, "working"), session(2, "resting")];
        let (mut app, dir) = app("run-end", sessions).await;
        push(&mut app, vec![queued(2)], Vec::new());
        app.on_input(ALT_N.to_vec()).await;
        push(&mut app, Vec::new(), Vec::new());
        app.on_input(ALT_N.to_vec()).await;
        let screen = whole(&mut app, 100, 24).join("\n");
        assert!(screen.contains("Nothing needs you"), "{screen}");
        assert!(!screen.contains("skipped"), "{screen}");
        // Nobody to go to: it stays, and says so.
        app.on_input(ALT_N.to_vec()).await;
        assert!(app.needing_over());
        assert_eq!(app.status, "no agent needs you · 1 still working");
        // Back to the last session.
        app.on_input(b"\x1bp".to_vec()).await;
        assert_eq!((here(&app), app.needing_over()), (Some(2), false));
        // One you opened yourself: with nobody to go to, you stay in it.
        app.on_input(ALT_N.to_vec()).await;
        assert_eq!(here(&app), Some(2));
        // From the end, ↩ and `g` go home.
        for key in [&b"\r"[..], b"\x1b", b"q", b"gi"] {
            app.needing.end = Some(vec![2]);
            app.view = None;
            app.on_input(key.to_vec()).await;
            assert!(!app.needing_over(), "{key:?}");
            assert_eq!(here(&app), None);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_end_counts_what_waits_on_home_and_who_came_since() {
        let (mut app, dir) = app("run-home", vec![session(2, "needs_you")]).await;
        app.needing.end = Some(Vec::new());
        push(
            &mut app,
            Vec::new(),
            vec![merge(&[2], 1, 0), merge(&[], 2, 0)],
        );
        let screen = whole(&mut app, 100, 24).join("\n");
        assert!(screen.contains("1 more needs you now."), "{screen}");
        assert!(screen.contains("1 other thing waits on Home."), "{screen}");
        assert!(screen.contains("Nobody is working"), "{screen}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
