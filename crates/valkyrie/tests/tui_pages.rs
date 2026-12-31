//! What the TUI's pages do, on the real screen (backlog #609).

#![cfg(target_os = "linux")]

mod common;
#[path = "common/tui.rs"]
mod tui;

use tui::{Tui, busy, comes};

const ESC: &str = "\x1b";
/// Alt-h, home from a session: back to the page it was opened from.
const HOME: &str = "\x1bh";

/// Your editor on a doc is a session of its own; what it wrote is saved when it ends.
#[test]
fn a_doc_is_read_edited_deleted_and_brought_back() {
    let t = Tui::open("docs", (170, 36), |s| {
        busy(s);
        s.program("ed", "sleep 0.5; printf 'And tell support.\\n' >> \"$1\"\n");
    });
    t.press("D", &["Rollout plan", "1 new since you last looked"]);
    t.press("\r", &["Ship the canary first.", "plan · by claude"]);
    t.press("?", &["Keys", "e edit"]);
    t.leaves(ESC, &["e edit"]);
    t.press("e", &["And tell support.", "Saved."]);
    assert!(
        t.on.valk(&["doc", "read", "1"])
            .contains("And tell support.")
    );
    // An editor that changes nothing saves nothing.
    t.on.program("ed", "sleep 0.5\n");
    t.press("e", &["no changes (if your editor runs in the background"]);
    // Someone else's change meanwhile: theirs stays, and yours is kept in a file.
    let valk = env!("CARGO_BIN_EXE_valk");
    let theirs = format!(
        "h=$({valk} doc read 1 | sed -n 's/^hash: *//p'); sleep 0.5; \
         f=$(find {0} -name '*rollout-plan.md'); echo 'Theirs.' >> \"$f\"; echo 'Mine.' >> \"$1\"\n",
        t.on.dir.join("state/valkyrie/docs").display()
    );
    t.on.program("ed", &theirs);
    let said = t.press(
        "e",
        &["not saved, yours is in", "it changed since you opened it"],
    );
    let mine = said
        .split("yours is in ")
        .nth(1)
        .unwrap()
        .split(": ")
        .next()
        .unwrap();
    assert!(std::fs::read_to_string(mine).unwrap().contains("Mine."));
    std::fs::remove_file(mine).unwrap();
    comes(
        || t.on.valk(&["doc", "read", "1"]),
        |s| !s.contains("Mine."),
    );
    t.leaves("t", &["use theirs"]);
    t.press("h", &["History · "]);
    t.leaves(ESC, &["History · "]);
    t.press(ESC, &["1 doc in "]);
    t.press("/", &["/ ▏"]);
    // By title: a word only the text has finds nothing.
    t.leaves("canary", &["Rollout plan"]);
    t.press(
        "\x7f\x7f\x7f\x7f\x7f\x7froll\r",
        &["/ roll esc clears", "Rollout plan"],
    );
    t.leaves(ESC, &["/ roll"]);
    t.press("\r", &["Ship the canary first."]);
    t.press("x", &["x again"]);
    t.press("x", &["z"]);
    comes(
        || t.on.valk(&["doc", "list"]),
        |s| !s.contains("Rollout plan"),
    );
    t.press("t", &["Recently deleted · 1", "Rollout plan"]);
    t.keys("\r");
    let since = std::time::Instant::now();
    while !t.on.valk(&["doc", "list"]).contains("Rollout plan") {
        assert!(since.elapsed().as_secs() < 20, "not back:\n{}", t.screen());
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
fn scrollback_the_mouse_and_a_program_that_ends() {
    let t = Tui::open("scroll", (100, 24), |s| {
        s.program(
            "xdg-open",
            &format!("echo \"$1\" > {}/opened\n", s.dir.display()),
        );
        let long = "seq 1 200; echo see https://example.com/x; exec cat";
        s.valk(&["new", "--name", "long", "--", "sh", "-c", long]);
        let copies = "read x; printf '\\033]52;c;aGVsbG8=\\007'; read x; exit 4";
        s.valk(&["new", "--name", "copier", "--", "sh", "-c", copies]);
        // A full-screen program: the wheel is its arrow keys.
        let full = "printf '\\033[?1049h\\033[?1007hfull screen\\n'; stty -icanon -echo; \
                    head -c 9 | od -An -c; exec cat";
        s.valk(&["new", "--name", "full", "--", "sh", "-c", full]);
    });
    t.press("\x1b1", &["see https://example.com/x"]);
    t.press("\x1b[5;2~", &["19/182 lines back", "\n164\n"]);
    t.press("k", &["20/182 lines back"]);
    t.press("j", &["19/182 lines back"]);
    t.press("g", &["182/182 lines back", "\n1\n"]);
    t.leaves("G", &["lines back"]);
    // The wheel, three lines a notch.
    t.press("\x1b[<64;10;10M", &["3/182 lines back"]);
    t.leaves("\x1b[<65;10;10M", &["lines back"]);
    // A drag copies; a click on a link opens it.
    t.press("\x1b[<0;1;8M\x1b[<32;4;9M\x1b[<0;4;9m", &["copied 7 chars"]);
    t.press(
        "\x1b[<0;10;22M\x1b[<0;10;22m",
        &["opened https://example.com/x"],
    );
    // A tab is clicked to go there, and shows a peek to a mouse that rests on it.
    t.press("\x1b[<35;25;1M", &["copier #2"]);
    t.press(
        "\x1b[<0;25;1M\x1b[<0;25;1m",
        &["2 copier", "copier ○ quiet"],
    );
    t.press("\r", &["copier copied 5 chars"]);
    t.press("\r", &["exited 4", "any key returns"]);
    t.press("q", &["Home", "Sessions 3"]);
    t.press("\x1b3", &["full screen"]);
    t.press("\x1b[<64;10;10M", &["033 [ A 033 [ A 033 [ A"]);
}

#[test]
fn memory_reviews_edits_undoes_and_reads() {
    let t = Tui::open("memory", (120, 36), |s| {
        s.program("ed", "sleep 0.5; sed -i 's/Else/Or else/' \"$1\"\n");
        busy(s);
        for n in ["one", "two"] {
            s.valk(&[
                "decide",
                "--kind",
                "constraint",
                &format!("Keep {n}"),
                "Because.",
            ]);
        }
        s.valk(&["decide", "--kind", "skill", "Cut a release", "1. Tag it."]);
    });
    t.press(
        "gm",
        &["Decisions 4", "To review 4", "Clear the cache first"],
    );
    t.press("\r", &["Else the old page shows.", "? keys"]);
    t.press(ESC, &["To review 4"]);
    // Edited, then accepted as edited.
    t.press("e", &["accepted", "To review 3"]);
    let kept = t.on.valk(&["decisions", "show", "1"]);
    assert!(kept.contains("Or else the old page shows."), "{kept}");
    t.press("d", &["To review 2"]);
    t.press("z", &["To review 3"]);
    t.press("a", &["To review 2"]);
    t.press("a", &["To review 1"]);
    t.leaves("ka", &["To review"]);
    t.press("]]", &["Cut a release"]);
    t.press("\r", &["1. Tag it."]);
    t.press(ESC, &["Skills 1"]);
}

#[test]
fn history_opens_what_ran_and_copies_a_summary() {
    let t = Tui::open("history", (120, 40), busy);
    t.sees(&["Home · 4 need you"]);
    t.press("h", &["24 h away: 2 in flight, 1 finished", "Your moves 1"]);
    // Two that began in the same second are in either order.
    t.press(
        "/worker\r",
        &["/ worker", "claude · app", "working · working", "1 prompt"],
    );
    t.press("\r", &["worker here"]);
    t.press(HOME, &["24 h away:", "/ worker"]);
    t.press(ESC, &["24 h away: 2 in flight, 1 finished", "Your moves 1"]);
    t.press("y", &["copied the summary as markdown"]);
    t.press("]]", &["3 days: 1 asks, 1 working, 1 finished"]);
    t.press("/", &["esc clear"]);
    t.press("work\r", &["/ work", "Today 2"]);
    t.press(ESC, &["Today 3"]);
    t.press("h", &["None of those in that time."]);
    t.press("l", &["Today 3"]);
    t.press(ESC, &["Home · 4 need you"]);
}

#[test]
fn chat_starts_one_and_keeps_its_settings() {
    let t = Tui::open("chat", (120, 40), busy);
    t.sees(&["Home · 4 need you"]);
    t.press("gc", &["No chats yet"]);
    t.press("n", &["New chat", "Ask anything", "claude · sonnet"]);
    t.press("Plan a trip\r", &["assistant ○ quiet"]);
    t.press(HOME, &["Chat", "chat · claude sonnet"]);
    t.press(",", &["Chat settings", "home folder", "idle ends 15"]);
    t.leaves("\t\t\x15opus\r", &["idle ends"]);
    t.press("n", &["claude · opus"]);
    t.leaves(ESC, &["Ask anything"]);
    t.press("\r", &["assistant ○ quiet"]);
    t.press(HOME, &["Chat", "chat · claude", "? keys"]);
    t.press("gi", &["Home · "]);
}

#[test]
fn a_job_is_added_run_paused_edited_and_removed() {
    let t = Tui::open("jobs", (120, 44), |s| {
        s.program("tidy", "echo swept 3 files\n");
    });
    let tidy = t.on.dir.join("bin/tidy").display().to_string();
    t.press("gj", &["None yet: n adds one"]);
    t.press("n", &["New job", "when a time"]);
    let form = format!("tidy\t0 7 * * 1-5\t{}\t \t{tidy}", t.on.repo.display());
    t.press(&form, &["● A command", "name tidy", "bin/tidy"]);
    t.press(
        "\r",
        &["Weekdays at 07:00 · next ", "None yet: r runs it now."],
    );
    t.press("r", &["Runs · 1", "ok by hand", "report"]);
    t.press("p", &["paused"]);
    comes(|| t.on.valk(&["jobs", "list"]), |s| s.contains("paused"));
    t.press("p", &["· next "]);
    t.press("e", &["Edit tidy", "when Weekdays at 07:00 0 7 * * 1-5"]);
    t.press(
        "\x150 9 * * *\r",
        &["Every day at 09:00 · next", "cron line 0 9 * * *"],
    );
    // The list shows the report's first line too: wait for what only the report has.
    t.press("\r", &["swept 3 files", "started by you"]);
    t.press(ESC, &["Runs · 1"]);
    t.press("x", &["x again removes tidy"]);
    t.press("x", &["None yet: n adds one"]);
}

#[test]
fn the_supervisor_and_the_orchestrator_open_from_home() {
    let t = Tui::open("over", (120, 40), busy);
    t.sees(&["Home · 4 need you"]);
    t.press(
        "s",
        &[
            "Supervisor",
            "Nothing: no flag, ready item or policy waits.",
        ],
    );
    t.press("c", &["5 orchestrator"]);
    t.press(HOME, &["Home · 4 need you", "5 ○ orchestrator"]);
    t.press("O", &["5 orchestrator"]);
    t.press(HOME, &["Home · 4 need you"]);
    t.press("W", &["No wiki yet."]);
    t.press("s", &["Map this repository?"]);
    t.press("\r", &["6 wiki"]);
    t.press(HOME, &["No wiki yet."]);
}
