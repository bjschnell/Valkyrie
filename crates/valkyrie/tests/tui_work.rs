//! Work moved along from the TUI, on the real screen (backlog #609).

#![cfg(target_os = "linux")]

mod common;
#[path = "common/tui.rs"]
mod tui;

use std::process::Command;
use tui::{BIN, DONE, PROMPT, Setup, Tui, agent, busy, comes, listed};

const ESC: &str = "\x1b";
const HOME: &str = "\x1bh";

#[test]
fn an_item_is_started_noted_returned_shipped_and_deleted() {
    let t = Tui::open("items", (130, 40), busy);
    t.sees(&["Home · 4 need you"]);
    t.press("gb", &["to accept 2"]);
    t.press("a", &["to accept 1", "ready 1"]);
    t.press("a", &["ready 2"]);
    t.press("gN", &["▏"]);
    t.press("Only on 17.2\r", &["noted on #1"]);
    t.press("e", &["▏"]);
    t.press(
        "\x15The login page is empty\r",
        &["saved #1 The login page is empty"],
    );
    t.press("P", &["#1 is in priority order"]);
    t.press("B", &["#1 isn't started"]);
    t.press("K", &["#1 isn't a piece of a feature"]);
    t.press("R", &["the supervisor offers nothing to start"]);
    t.press(">", &["placed by you: P puts it back"]);
    t.press("P", &["#1 back in priority order"]);
    t.press("L", &["agent", "model"]);
    t.leaves(ESC, &["model"]);
    // Started: an agent in a worktree of its own, on the item.
    t.press("\r", &["⌂ home", "claude"]);
    t.press(HOME, &["#1 p2 bug", "fix/1-the-login-page-is-empty"]);
    t.press("x", &["an agent is still running on #1"]);
    t.press("B", &["B again stops its agent and returns #1"]);
    t.press("B", &["#1 back in the backlog"]);
    t.press("s", &["#1 shipped"]);
    t.press("S", &["nothing merged to ship"]);
    t.press("G", &["shipped · p2"]);
    t.press("?", &["o reopen"]);
    t.press("o", &["#1 open"]);
    t.press("d", &["dropped"]);
    t.press("Gx", &["for good"]);
    t.press("x", &["deleted #"]);
    t.sees(&["Review t 1 open"]);
}

#[test]
fn a_docs_comments_and_versions() {
    let t = Tui::open("comments", (120, 40), busy);
    t.sees(&["Home · 4 need you"]);
    t.press("D", &["Rollout plan"]);
    t.press("\r", &["Ship the canary first."]);
    // The list, then what it's about, then the words.
    t.press("c", &["Comments"]);
    t.press("nj\r", &["› ▏", "send"]);
    t.press(
        "Which canary?\r",
        &["Which canary?", "the comment stays open here"],
    );
    t.press("x", &["resolved"]);
    t.leaves(ESC, &["n new", "Which canary?"]);
    t.press("y", &["copied"]);
    t.on.program("ed", "sleep 0.5; echo 'Ship it all.' > \"$1\"\n");
    t.press("e", &["Ship it all.", "Saved."]);
    t.press("h", &["History · "]);
    t.press("j\r", &["As it was", "Ship the canary first."]);
    t.press("R", &["Restored. What it replaced is in its history."]);
    comes(
        || t.on.valk(&["doc", "read", "1"]),
        |s| s.contains("canary first"),
    );
}

#[test]
fn tabs_are_dragged_clicked_closed_and_listed() {
    let t = Tui::open("strip", (140, 30), busy);
    t.sees(&["Home · 4 need you"]);
    t.press("\x1b1", &["1 asker", "2 worker", "3 finished"]);
    let col = |name: &str| {
        let raw = t.raw();
        let top = raw.lines().next().unwrap().to_owned();
        top[..top.find(name).unwrap()].chars().count() + 1
    };
    // Dragged past the one after it.
    let (a, b) = (col("asker"), col("finished"));
    t.press(
        &format!("\x1b[<0;{a};1M\x1b[<32;{b};1M\x1b[<0;{b};1m"),
        &["1 worker", "asker"],
    );
    t.press(
        &format!("\x1b[<0;{0};1M\x1b[<0;{0};1m", col("worker")),
        &["worker here"],
    );
    // Its own menu, on a right click.
    t.press(
        &format!("\x1b[<2;{};1M", col("worker")),
        &["Rename", "Close"],
    );
    t.leaves(ESC, &["Rename"]);
    t.press("\x1bw", &["Rename", "Close"]);
    t.press("\r", &["Close claude? ↩"]);
    t.leaves("\r", &["worker"]);
    t.press(
        &format!("\x1b[<0;{0};1M\x1b[<0;{0};1m", col("+ new") + 2),
        &["4 app"],
    );
    t.press(
        &format!("\x1b[<0;{0};1M\x1b[<0;{0};1m", col("home")),
        &["Home · "],
    );
}

/// What `valk doctor` finds is a row at home that counts for nothing, until it's
/// hidden (backlog #373).
#[test]
fn an_install_that_needs_a_look_is_said_at_home_and_hidden_there() {
    let dead = |s: &Setup, name: &str| {
        let run = s.dir.join("state/valkyrie/run");
        std::fs::create_dir_all(&run).unwrap();
        for dir in [
            s.dir.join("state"),
            s.dir.join("state/valkyrie"),
            run.clone(),
        ] {
            let mode = std::os::unix::fs::PermissionsExt::from_mode(0o700);
            std::fs::set_permissions(dir, mode).unwrap();
        }
        let path = run.join(name);
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        let touched = Command::new("touch")
            .args(["-d", "2 hours ago"])
            .arg(path)
            .status();
        assert!(touched.unwrap().success());
    };
    let t = Tui::open("doctor", (120, 36), |s| dead(s, "Old.sock"));
    t.on.run(&["doctor"]);
    t.sees(&["nothing needs you", "■ install", "1 dead socket"]);
    t.press(
        "k",
        &[
            "install needs a look",
            "Old.sock",
            "`valk doctor --fix`",
            "d hide",
        ],
    );
    t.leaves("d", &["■ install"]);
    // Looked at again, it stays hidden; another one brings it back.
    t.on.run(&["doctor"]);
    t.leaves("", &["■ install"]);
    dead(&t.on, "Older.sock");
    t.on.run(&["doctor"]);
    t.sees(&["■ install", "2 dead sockets"]);
}

#[test]
fn a_disk_running_low_is_said_at_home_and_freed_from_there() {
    let t = Tui::open("disk", (120, 36), |s| s.disk(3));
    t.sees(&[
        "Home · 1 needs you",
        "disk low 3.0 GB free",
        "3.0 GB free of 1.0 TB",
    ]);
    t.press("\r", &["No build output to delete"]);
}

#[test]
fn a_finished_agent_is_closed_out_and_a_new_one_composed() {
    let t = Tui::open("compose", (120, 36), |s| {
        s.valk(&["todo", "add", "-k", "bug", "The login page is blank"]);
        agent(s, "finished", &[PROMPT, DONE]);
    });
    t.sees(&["Sessions 1"]);
    t.press("/", &["›"]);
    t.press("fix the footer\t", &["app · claude"]);
    t.press("\r", &["⌂ home"]);
    t.press(HOME, &["Sessions 2"]);
    t.press("#", &["no open item matches"]);
    t.leaves(ESC, &["no open item matches"]);
}

#[test]
fn the_supervisors_offers_are_left_and_taken() {
    let t = Tui::open("offers", (120, 36), |s| {
        s.valk(&["todo", "add", "-k", "bug", "The login page is blank"]);
        s.valk(&["todo", "add", "-k", "bug", "The footer is gone"]);
    });
    t.press("gb", &["to accept 2"]);
    t.press("a", &["to accept 1", "ready 1"]);
    t.press("a", &["#1 ready: R starts it, X leaves it"]);
    t.press("X", &["left #1: it's offered again once it changes"]);
    // An offer isn't on Home (#794): the supervisor's page has it, off the composer.
    t.press("gi", &["Home · all clear", "nothing needs you"]);
    t.press("j", &["Start the orchestrator"]);
    t.press(
        "s",
        &[
            "Supervisor",
            "ready #2 The footer is gone",
            "you left: start #1",
        ],
    );
    t.press("a", &["started session #1", "you took: start #2"]);
    t.press(ESC, &["all clear", "Sessions 1"]);
    // What's next is a key on the composer: the top ready item.
    t.press("kkkk", &["What's next?"]);
    t.press("?", &["On New session", "s start app#1"]);
    // A key it lists works with it open.
    t.press("s", &["⌂ home", "1 #2 The footer"]);
    t.press(HOME, &["Sessions 2"]);
}

/// What was accepted comes back for review: kept, reworded, retired and brought back.
#[test]
fn an_accepted_decision_is_kept_reworded_and_retired() {
    let t = Tui::open("cards", (120, 36), |s| {
        s.program("ed", "sleep 0.4; sed -i 's/Because/Since/' \"$1\"\n");
        for n in ["one", "two", "three"] {
            let title = format!("Keep {n}");
            s.valk(&["decide", "--kind", "constraint", &title, "Because."]);
        }
    });
    t.press("gm", &["To review 3"]);
    t.press("a", &["To review 2", "accepted #1 Keep one"]);
    t.press("a", &["To review 1"]);
    t.press("a", &["Constraints 3"]);
    t.press("]", &["No evidence either way 3", "reached 0 sessions"]);
    t.press("e", &["reworded #1 Keep one"]);
    t.sees(&["Since."]);
    comes(
        || t.on.valk(&["decisions", "show", "1"]),
        |s| s.contains("Since."),
    );
    t.press("a", &["kept #1 Keep one"]);
    t.press("/", &["esc clear"]);
    t.press("three\r", &["way 1", "#3 · constraint"]);
    t.press("x", &["x again retires #3 “Keep three”"]);
    t.press("x", &["retired #3 Keep three; z brings it back"]);
    comes(|| t.on.valk(&["decisions"]), |s| !s.contains("Keep three"));
    t.press("z", &["#3 Keep three is in use again", "way 1"]);
    t.press(ESC, &["way 3"]);
    t.press("A", &["kept 3"]);
}

/// Filed while you're in a session: its toast says so, and a key there answers it.
#[test]
fn a_new_proposal_is_answered_from_a_session() {
    let t = Tui::open("toast", (130, 30), busy);
    t.sees(&["Home · 4 need you"]);
    t.press("\x1b1", &["⌂ home", "asker here"]);
    t.on.valk(&["todo", "add", "-k", "bug", "The clock is wrong"]);
    t.sees(&["The clock is wrong"]);
    t.keys("\x1ca");
    comes(
        || t.on.valk(&["todo", "show", "3"]),
        |s| s.contains(" · open"),
    );
    t.on.valk(&["todo", "add", "-k", "bug", "The clock is slow"]);
    t.sees(&["The clock is slow"]);
    t.press("\x1cb", &["Backlog ", "The clock is slow"]);
    t.press(ESC, &["asker here"]);
    // Alt-a, from here too, comes back here.
    t.press("\x1ba", &["new "]);
    t.press("Say which clock\r", &["asker here"]);
}

/// A job's failed run waits at home; its report is read there, and replied to in Chat.
#[test]
fn a_failed_job_is_read_and_replied_to_from_home() {
    let t = Tui::open("failed", (130, 40), |s| {
        s.program("sweep", "echo no space left; exit 2\n");
    });
    let sweep = t.on.dir.join("bin/sweep").display().to_string();
    t.press("gj", &["None yet: n adds one"]);
    t.press("n", &["New job"]);
    let form = format!("sweep\t0 7 * * *\t{}\t \t{sweep}", t.on.repo.display());
    t.press(&form, &["● A command", "bin/sweep"]);
    t.press("\r", &["None yet: r runs it now."]);
    t.press("r", &["Runs · 1", "failed"]);
    t.press(ESC, &["Jobs · 1", "last run failed: exited 2"]);
    t.press(ESC, &["Home · 1 needs you", "sweep", "no space left"]);
    t.press(
        "\r",
        &["● Failed: exited 2", "started by you", "no space left"],
    );
    t.press("?", &["c reply"]);
    t.press(
        "c",
        &[
            "Reply in a new chat",
            "opens with the report from sweep, quoted",
        ],
    );
    t.leaves(ESC, &["Reply in a new chat"]);
    t.press(ESC, &["Home · all clear"]);
    t.press("u", &["Reports · 1", "sweep"]);
    t.press("\r", &["● Failed: exited 2"]);
}

#[test]
fn home_pairs_a_device_and_starts_the_tutor() {
    let t = Tui::open("tutor", (130, 40), |_| {});
    t.press("p", &["add a device: type", "works once, for 5 minutes"]);
    t.press("??", &["t starts the tutor"]);
    t.press("t", &["⌂ home"]);
    t.press(HOME, &["Sessions 1"]);
}

/// GitHub, as far as one green pull request of yours goes: merged once told to.
const GH: &str = r#"at=$(dirname "$0")/..
echo "$@" >> "$at/gh.log"
state=OPEN
[ -e "$at/merged" ] && state=MERGED
case "$2" in
  user) echo me;;
  # Nothing found: each is asked about on its own.
  graphql) echo '{"data":{"viewer":{"login":"me"},"search":{"nodes":[]}}}';;
  view)
    case "$*" in
      *title*) echo "Fix the login page";;
      *) echo '{"state":"'$state'","url":"https://github.com/o/r/pull/7","mergeable":"MERGEABLE",
          "baseRefName":"main","headRefOid":"aaa","author":{"login":"me"},
          "statusCheckRollup":[{"conclusion":"SUCCESS","name":"ci"}]}';;
    esac;;
  diff) printf '%s\n' 'diff --git a/src/lib.rs b/src/lib.rs' '--- a/src/lib.rs' \
      '+++ b/src/lib.rs' '@@ -1 +1,2 @@' ' // lib' '+// more';;
  merge) touch "$at/merged";;
  *) exit 1;;
esac
"#;

#[test]
fn a_pull_request_is_read_commented_on_and_merged_from_home() {
    let t = Tui::open("prs", (150, 44), |s| {
        s.program("gh", GH);
        s.git(&["checkout", "-q", "-b", "fix/login"]);
        // The agent itself takes the item and says what's left for you.
        s.program(
            "worker/claude",
            &format!(
                "{}printf '%s\\n' '{PROMPT}' | {BIN} hook claude\n\
                 {BIN} todo add --take 'The login page is blank' --branch fix/login \
                 --pr https://github.com/o/r/pull/7\n\
                 {BIN} wrap --done 'Fixed it' --you 'merge PR #7' --stage your-review\n\
                 printf '%s\\n' '{DONE}' | {BIN} hook claude\nexec cat\n",
                listed()
            ),
        );
        let worker = s.dir.join("bin/worker/claude");
        s.valk(&["new", "--name", "worker", "--", worker.to_str().unwrap()]);
    });
    let log = || std::fs::read_to_string(t.on.dir.join("gh.log")).unwrap();
    t.sees(&["● merge PR #7", "accept #1", "↩ review run"]);
    t.press(
        "gi\r",
        &[
            "review run 1 of 1",
            "done Fixed it",
            "fix/login · 1 file +1 −0",
        ],
    );
    t.press("o", &["opened https://github.com/o/r/pull/7"]);
    t.press("c", &["comment ›"]);
    t.press("Why?\r", &["comment sent to worker"]);
    assert!(!log().contains("pr merge"), "{}", log());
    t.press("m", &["review run over: merged 1"]);
    let merge = "pr merge https://github.com/o/r/pull/7 --merge";
    assert!(log().contains(merge), "{}", log());
    // Read again, it's no longer yours to merge: the session's row says it was.
    t.leaves("", &["● merge PR #7"]);
}

/// A program's picture lands where it drew it, below the tabs, on your terminal.
#[test]
fn a_picture_is_passed_on_and_a_dead_programs_mouse_is_taken_back() {
    let size = (120, 30);
    let mut t = Tui::open("picture", size, |s| {
        let draws = "read go; printf '\\033_Ga=T,f=24,s=1,v=1;AAAA\\033\\\\'; exec cat";
        s.valk(&["new", "--name", "draws", "--", "sh", "-c", draws]);
        // One that takes the mouse and dies with it.
        let mouse = "printf '\\033[?1000h\\033[?1006hmouse on'; read go; exit 3";
        s.valk(&["new", "--name", "mouse", "--", "sh", "-c", mouse]);
    });
    t.press("\x1b1", &["draws", "+ new"]);
    let (_, y, data) = t.picture(size, |t| t.keys("go\r"));
    assert!(data.contains("AAAA"), "{data:?}");
    assert!(y >= 3, "below the tab strip: {y}");
    t.press("\x1b2", &["mouse on"]);
    t.press("\r", &["exited"]);
}

/// The keys at home that open something by themselves, without `g`.
#[test]
fn homes_own_keys_open_the_backlog_jobs_digest_and_a_shell() {
    let t = Tui::open("keys", (130, 40), busy);
    t.sees(&["Home · 4 need you"]);
    t.press("b", &["Review t 2 open"]);
    t.press(ESC, &["Home · "]);
    t.press("J", &["None yet: n adds one"]);
    t.press(ESC, &["Home · "]);
    t.press("w", &["Your moves", "In flight"]);
    t.press(ESC, &["Home · "]);
    t.press("n", &["5 app"]);
}

/// An agent tries to start what isn't accepted: it's read and accepted in its session,
/// with your own key (backlog #745).
#[test]
fn what_an_agent_asks_for_is_accepted_where_it_asks() {
    let t = Tui::open("asks", (120, 34), |s: &Setup| {
        let said = s.dir.join("said");
        s.program(
            "asker/claude",
            &format!(
                "{}{BIN} todo add 'Sort orders' --body 'By customer too.'\n\
                 {BIN} todo launch 1 2> {said}\n{BIN} todo accept 1 2>> {said}\n\
                 echo 'asker here'\nexec cat\n",
                listed(),
                said = said.display()
            ),
        );
        let program = s.dir.join("bin/asker/claude");
        s.valk(&["new", "--name", "asker", "--", program.to_str().unwrap()]);
        comes(|| s.valk(&["dump", "1"]), |d| d.contains("asker here"));
        let said = std::fs::read_to_string(said).unwrap();
        assert!(said.contains("the user is being asked to"), "{said}");
        assert!(said.contains("is for the user, not claude"), "{said}");
    });
    t.sees(&["accept #1", "Sort orders"]);
    t.press(
        "\x1b1",
        &["asker here", "■ accept #1 Sort orders", "a read it"],
    );
    t.press(
        "\x1ca",
        &[
            "Item to accept",
            "By customer too.",
            "a accept item d not yet",
        ],
    );
    t.leaves("a", &["Item to accept", "■ accept #1"]);
    comes(
        || t.on.valk(&["todo", "show", "1"]),
        |s| s.contains("open") && !s.contains("proposed"),
    );
}
