//! The TUI as a person has it: the real `valk` on a terminal, its keys pressed and
//! its screen read (backlog #609).

#![cfg(target_os = "linux")]

mod common;
#[path = "common/tui.rs"]
mod tui;

use tui::{Setup, Tui, busy, comes};

const ESC: &str = "\x1b";
/// The actions key, the only one a session gives up besides Alt's.
const ACTIONS: &str = "\x1c";

/// The top line of the selected row's own pane, on the right at home.
fn at(name: &str) -> String {
    format!("▸ {name} #")
}

#[test]
fn home_answers_renames_watches_adopts_and_closes_the_selected_session() {
    let t = Tui::open("home", (120, 36), busy);
    t.sees(&[
        "Home · 4 need you",
        &at("asker"),
        "Permission: Bash rm -r build",
    ]);
    // The row under the cursor says what its keys do.
    t.press("j", &["Else the old page shows.", "? keys"]);
    t.press(
        "?",
        &["On decision #", "a accept", "d reject", "? every key"],
    );
    t.leaves(ESC, &["d reject"]);
    t.press(
        "j",
        &["filed by agents, not accepted yet", "triage in the backlog"],
    );
    t.press("jjjj", &[&at("worker"), "worker here"]);
    t.press("5", &["1-9 answer a session that asks"]);
    // Tab goes to the next that waits, round to the first.
    t.press("\t", &[&at("asker")]);
    t.press("?", &["On asker", "1-9 answer"]);
    t.press("1", &["answered asker with 1"]);
    t.press("r", &["rename #1 asker"]);
    t.press("\x15gate\r", &[&at("gate")]);
    t.press("r", &["rename #1 gate"]);
    t.leaves(&format!("x{ESC}"), &["rename #1"]);
    t.sees(&[&at("gate")]);
    t.press("f", &["Watch 1", "watching gate · F shows it"]);
    t.press("F", &["Watch · 1 of 4", "Permission: Bash rm -r build"]);
    t.press("f", &["Watch · 0 of 4"]);
    t.press(ESC, &["Home · 4 need you"]);
    t.press("A", &["adopted as #3 gate"]);
    comes(|| t.on.valk(&["todo", "show", "3"]), |s| s.contains("gate"));
    // One `x` asks, any other key keeps it, a second closes it.
    t.press("x", &["close gate? x again closes it"]);
    // It's the top row, so k leaves the cursor there.
    t.leaves("k", &["x again closes it"]);
    t.sees(&[&at("gate")]);
    t.press("x", &["x again closes it"]);
    t.leaves("x", &["x again closes it"]);
    t.sees(&["3 need you"]);
    comes(|| t.on.valk(&["ls"]), |s| !s.contains("gate"));
}

#[test]
fn home_reviews_proposals_and_says_when_nothing_waits() {
    let t = Tui::open("review", (120, 36), |s| {
        for n in ["first", "second", "third"] {
            s.valk(&[
                "decide",
                "--kind",
                "gotcha",
                &format!("The {n} one"),
                "Because.",
            ]);
        }
    });
    let all = t.sees(&["Home · 3 need you", "3 decisions"]);
    assert!(all.contains("Because."), "{all}");
    t.press(
        "\r",
        &["decisions to review 3", "The first one", "The third one"],
    );
    t.press("jd", &["decisions to review 2"]);
    t.press("a", &["decisions to review 1"]);
    t.leaves(ESC, &["decisions to review"]);
    t.press("a", &["accepted #", "all clear"]);
    t.press("\t", &["nothing waits on you"]);
    let kept = t.on.valk(&["decisions"]);
    assert!(
        kept.matches(" one").count() == 2 && !kept.contains("second"),
        "{kept}"
    );
}

#[test]
fn every_section_opens_by_its_key_and_steps_through_its_tabs() {
    let t = Tui::open("sections", (120, 36), busy);
    t.sees(&["Home · 4 need you"]);
    t.press(
        "gb",
        &[
            "Board Features Pull requests",
            "All · Ready · Running · Review t 2 open",
            "to accept 2",
            "The login page is blank",
        ],
    );
    t.press("t", &["nothing ready"]);
    t.press("]", &["no features: one is an item"]);
    t.press("]", &["Pull requests"]);
    t.press("]", &["to accept 2"]);
    t.press("gw", &["Flow 0 open"]);
    t.press("gi", &["Home · 4 need you"]);
    t.press("]", &["Watch · 0 of 4"]);
    t.press("[", &["Home · 4 need you"]);
    t.press("gm", &["To review 1"]);
    t.press("]", &["what you accept is checked here"]);
    t.press("]", &["No skills yet"]);
    t.press("]", &["Rollout plan", "1 new since you last looked"]);
    t.press("]", &["No wiki yet."]);
    t.press("]", &["No lessons yet"]);
    t.press("]", &["To review 1"]);
    t.press("[", &["No lessons yet"]);
    t.press("[[", &["Rollout plan"]);
    t.press("gh", &["Your moves", "In flight", "Finished"]);
    t.press("gc", &["No chats yet"]);
    t.press("gj", &["None yet: n adds one"]);
    t.press("gi", &["Home · 4 need you"]);
    // The older keys, one each.
    for (key, want) in [
        ("b", "to accept 2"),
        ("D", "Rollout plan"),
        ("W", "No wiki yet."),
        ("h", "Your moves"),
        ("J", "None yet: n adds one"),
        ("F", "Not watching anything."),
        ("s", "What it did"),
    ] {
        t.press(key, &[want]);
        t.press(ESC, &["Home · 4 need you", "Sessions 4"]);
    }
    // `g` waits for its second key; one that is no section does nothing.
    t.press("gzj", &["Else the old page shows."]);
}

#[test]
fn the_backlog_accepts_edits_orders_and_drops() {
    let t = Tui::open("backlog", (130, 40), |s| {
        busy(s);
        s.valk(&[
            "todo",
            "add",
            "-k",
            "chore",
            "Tidy the logs",
            "--body",
            "They grow.",
        ]);
    });
    t.press("gb", &["to accept 3", "On Safari."]);
    t.press("a", &["to accept 2", "ready 1", "#1 open"]);
    t.press("\r", &["accept it first: a"]);
    t.press("a", &["to accept 1", "ready 2"]);
    t.press("a", &["ready 3"]);
    t.press("k+", &["(p1)"]);
    t.press("n", &["new "]);
    t.press("\tShip the thing\r", &["added #4 Ship the thing"]);
    t.leaves("/csv\r", &["Tidy the logs"]);
    t.press(ESC, &["Tidy the logs"]);
    let said = t.on.valk(&["todo", "list", "--json"]);
    assert!(said.contains("Ship the thing"), "{said}");
    // Alt-a anywhere: a thought, then back where you were.
    t.press("gm", &["To review 1"]);
    t.press("gi", &["Home · "]);
    t.press("\x1ba", &["new "]);
    t.press("A stray thought\r", &["Home · "]);
    comes(
        || t.on.valk(&["todo", "list"]),
        |s| s.contains("A stray thought"),
    );
}

#[test]
fn a_sessions_actions_key_splits_zooms_renames_and_reviews() {
    let t = Tui::open("actions", (120, 36), busy);
    t.sees(&["Home · 4 need you"]);
    t.press("\x1b1", &["⌂ home", "asker here", "● asks"]);
    t.press(
        ACTIONS,
        &[
            "In this session",
            "split below · beside",
            "every key",
            "esc back",
        ],
    );
    t.leaves(ESC, &["In this session"]);
    t.press("\x1cD", &["This session hasn't written a doc"]);
    t.leaves(ESC, &["hasn't written"]);
    t.press("\x1cC", &["No changes since the last commit."]);
    std::fs::write(t.on.repo.join("src/lib.rs"), "// lib\nfn new() {}\n").unwrap();
    t.leaves("\x1cC", &["No changes since"]);
    t.press("\x1cC", &["1 file +1", "lib.rs src/"]);
    t.leaves("\x1cC", &["lib.rs src/"]);
    t.press("\x1cd", &["decisions to review 1", "Clear the cache first"]);
    t.leaves("a", &["decisions to review"]);
    t.press("\x1cd", &["no decisions to review"]);
    // A shell beside, typed into; then the focus, the zoom and the menu.
    t.press("\x1cv", &["⊞2", "asker here", "$"]);
    t.press("echo $((40+2))\r", &["42"]);
    t.press("\x1cz", &["zoomed 2/2"]);
    t.press("\x1cz", &["asker here"]);
    t.press("\x1bo", &["asker ● asks"]);
    t.press("\x1cp", &["Split right", "Close pane"]);
    t.leaves(ESC, &["Split right"]);
    t.press("\x1cs", &["⊞3"]);
    t.press("exit\r", &["⊞2"]);
    t.press("\x1cr", &["✎"]);
    t.press("\x15mine\r", &["mine"]);
    t.press("\x1c?", &["Every key", "find a session: type"]);
    t.leaves(ESC, &["Every key"]);
    t.press("\x1cb", &["to accept 2"]);
    t.press(ESC, &["asker here"]);
    t.press("\x1c,", &["Settings", "Tab style"]);
    t.leaves(ESC, &["Tab style"]);
    t.press("\x1c/", &["find a session", "5 of 5"]);
    t.leaves(ESC, &["find a session"]);
}

#[test]
fn alt_keys_move_between_tabs_from_anywhere() {
    let t = Tui::open("tabs", (120, 36), busy);
    t.sees(&["Home · 4 need you"]);
    t.press("\x1b2", &["worker here"]);
    t.press("\x1bj", &["finished here"]);
    t.press("\x1bk", &["worker here"]);
    t.press("\x1b9", &["no tab 9"]);
    t.press("\x1bp", &["finished here"]);
    t.press("\x1bn", &["asker here"]);
    t.press("\x1b/", &["find a session", "4 of 4"]);
    t.press("worker", &["1 of 4"]);
    t.press("\r", &["worker here"]);
    t.press("\x1bt", &["5 app", "$"]);
    t.leaves("exit\r", &["5 app"]);
    // The small shell keeps running while it's away.
    t.press("\x1bm", &["mini terminal", "$"]);
    t.press("x=5; echo a$x\r", &["a5"]);
    t.leaves("\x1bm", &["mini terminal"]);
    t.press("\x1bm", &["mini terminal", "a5"]);
    t.leaves("\x1bm", &["mini terminal"]);
    t.press("\x1b3", &["finished here"]);
    t.press("\x1bw", &["Rename", "Close"]);
    t.press("\r", &["Close claude? ↩"]);
    t.leaves(ESC, &["Close claude?"]);
    t.press("\x1bh", &["Home · ", "Sessions "]);
    t.press("\x1bj", &["⌂ home", "asker here"]);
    t.press("\x1d", &["Home · ", "Sessions "]);
    t.press("\x1bk", &["⌂ home", "4 plain"]);
}

#[test]
fn settings_and_keys_are_changed_on_their_pages_and_kept() {
    let t = Tui::open("settings", (120, 40), busy);
    t.sees(&["Home · 4 need you"]);
    let settings =
        || std::fs::read_to_string(t.on.dir.join("config/valkyrie/settings.toml")).unwrap();
    t.press(",", &["Theme", "‹ dracula ›", "settings.toml"]);
    t.leaves("\x1b[C", &["dracula"]);
    t.press("\x1b[D", &["‹ dracula ›"]);
    t.keys("jj\x1b[C");
    comes(settings, |s| !s.contains("tabs = \"underline\""));
    t.press(".", &["Actions", "Mini terminal", "alt m", "home, always"]);
    // Home's key, given to `alt y`; then cleared, then its own again.
    t.press("j\r", &["press"]);
    t.press("\x1by", &["alt y"]);
    comes(settings, |s| s.contains("keys.home = \"alt+y\""));
    t.leaves("\x7f", &["alt y"]);
    comes(settings, |s| s.contains("keys.home = \"none\""));
    t.keys("r");
    comes(settings, |s| !s.contains("keys.home"));
    t.leaves(ESC, &["home, always"]);
}

/// The daemon gone, the TUI waits for another and says what became of the sessions;
/// with none coming, it gives up and leaves the terminal as it was.
#[test]
fn a_dropped_daemon_is_survived_and_a_lost_one_ends_it() {
    let t = Tui::open("dropped", (120, 36), busy);
    t.sees(&["Home · 4 need you"]);
    t.press("jjjjjj", &[&at("worker")]);
    // What's to come back is written down a moment after it starts.
    t.on.saved("plain");
    tui::kill_daemon(&t.on.dir, tui::ON);
    t.sees(&["daemon connection lost; reconnecting…"]);
    t.on.valk(&["ls"]);
    t.sees(&["the daemon restarted; restorable sessions came back with new ids"]);
    // It's this daemon's now: what's pressed reaches it.
    t.press("gb", &["to accept 2"]);
    t.press("a", &["to accept 1"]);
    t.press("gi", &["Sessions 1", "plain"]);
    // From a session it goes home: the ids are other sessions' now.
    t.press("\x1b1", &["1 plain", "$"]);
    t.resize(80, 24);
    tui::kill_daemon(&t.on.dir, tui::ON);
    // Said over the session too, or it only looks stuck (backlog #642).
    let said = t.sees(&["daemon connection lost; reconnecting…"]);
    assert!(said.contains("1 plain"), "{said}");
    t.on.valk(&["ls"]);
    t.sees(&["the daemon restarted", "Home · "]);
    tui::kill_daemon(&t.on.dir, tui::ON);
    t.sees(&["reconnecting…"]);
    t.sees(&["Error: lost the daemon connection"]);
}

/// The daemon writes its list to a file beside it, then renames that over it. Killed
/// in between, it brings back what the list had before (backlog #778).
#[test]
fn a_list_still_being_written_is_not_saved() {
    let dir = std::env::temp_dir().join(format!("valk-tui-saved-{}", std::process::id()));
    let state = dir.join("state/valkyrie");
    std::fs::create_dir_all(&state).unwrap();
    let on = Setup {
        repo: dir.join("app"),
        dir,
    };
    let (list, writing) = (
        state.join("restore-host-1.json"),
        state.join("restore-host-1.json.tmp-7"),
    );
    std::fs::write(&list, "asker").unwrap();
    std::fs::write(&writing, "asker plain").unwrap();
    assert!(!on.has_saved("plain"), "it isn't in the list yet");
    std::fs::rename(&writing, &list).unwrap();
    assert!(on.has_saved("plain"));
}

#[test]
fn q_quits_and_hands_the_terminal_back() {
    let t = Tui::open("quit", (100, 30), |_| {});
    t.sees(&["Home"]);
    t.press("?", &["On Home", "? every key"]);
    t.press("?", &["Every key"]);
    t.leaves(ESC, &["Every key"]);
    t.leaves("q", &["VALKYRIE", "Home"]);
}
