//! `valk`'s own commands, run as the user and as an agent: what each prints, and
//! what it refuses.
#![cfg(target_os = "linux")]

mod common;

use common::world::World;
use serde_json::{Value, json};

/// What an agent's hook says: `event`, with its transcript in `chat`.
fn hook(w: &World, event: &str, more: Value) {
    let mut said = json!({"hook_event_name": event, "source": "startup", "session_id": "c1",
                          "transcript_path": w.dir.join("t.jsonl")});
    for (key, value) in more.as_object().unwrap() {
        said[key] = value.clone();
    }
    std::fs::write(w.dir.join("said"), said.to_string()).unwrap();
    w.agent("valk hook claude < ../said").ok();
}

/// A conversation the agent had: one ask, one reply.
fn talked(w: &World) {
    let lines = [
        json!({"type":"user","message":{"content":"add the zeppelin route"}}),
        json!({"type":"assistant","message":{"content":[{"type":"text","text":"The zeppelin route is in."}]}}),
    ];
    let lines: Vec<String> = lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(w.dir.join("t.jsonl"), lines.concat()).unwrap();
    hook(w, "SessionStart", json!({}));
    hook(
        w,
        "UserPromptSubmit",
        json!({"prompt": "add the zeppelin route"}),
    );
    hook(
        w,
        "Stop",
        json!({"last_assistant_message": "The zeppelin route is in."}),
    );
}

#[test]
fn a_session_from_new_to_kill() {
    let Some(w) = World::new("new") else { return };
    let id = w
        .human("valk new --name build -- sh -c 'echo building; exec cat'")
        .ok();
    assert_eq!(id, "1\n");
    w.until("valk dump 1", "building");
    let long = "x".repeat(80);
    w.human(&format!(
        "valk new --unattended nightly --push never -- sh -c 'exit 3' {long}"
    ))
    .ok();
    let ls = w.until("valk ls", "exited 3");
    let row = ls.lines().next().unwrap();
    assert!(
        row.starts_with("  1  build ") && row.contains("sh -c echo building; exec cat"),
        "{ls}"
    );
    // A whole brief on the command line is cut short.
    assert!(ls.contains("x…") && !ls.contains(&long), "{ls}");

    w.human(r"valk send 1 'typed\x21\n'").ok();
    w.until("valk dump 1", "typed!");
    let why = w.human(r"valk send 1 '\q'").refused();
    assert!(why.contains(r"unknown escape \q"), "{why}");
    w.human("valk rename 1 shop").ok();
    w.human("valk status -s 1 'tests 4/5'").ok();
    let ls = w.human("valk ls").ok();
    assert!(
        ls.contains("  1  shop ") && ls.contains("\n     ▸ tests 4/5\n"),
        "{ls}"
    );
    w.human("valk status -s 1 --clear").ok();
    assert!(!w.human("valk ls").ok().contains("tests 4/5"));

    w.human("valk kill 1").ok();
    for line in [
        "kill 9",
        "rename 9 x",
        "dump 9",
        "send 9 x",
        "status -s 9 x",
        "wrap -s 9 --done x",
    ] {
        let why = w.human(&format!("valk {line}")).refused();
        assert!(why.contains('9'), "{line}: {why}");
    }
    w.human("valk new --cwd /nowhere/at/all -- true").refused();
    let why = w
        .human("valk new --unattended x --push maybe -- true")
        .refused();
    assert!(why.contains("one of always, failure, never"), "{why}");
    let why = w.human("valk new --profile heavy -- true").refused();
    assert!(why.contains("one of full, lean, none"), "{why}");
}

/// What opens the TUI says so, rather than drawing into a pipe, and starts nothing.
#[test]
fn the_tui_needs_a_terminal() {
    let Some(w) = World::new("tty") else { return };
    for line in [
        "",
        "attach",
        "new --attach -- true",
        "handoff 1 --to claude --attach",
        "todo launch 1 --attach",
        "todo refine 1 --attach",
        "wiki explore --attach",
        "sessions resume 1 --attach",
        "supervise orchestrator --attach",
    ] {
        let why = w.human(&format!("valk {line}")).refused();
        assert!(
            why.contains("the TUI needs an interactive terminal"),
            "{line}: {why}"
        );
    }
    assert_eq!(w.human("valk ls").ok(), "");
}

/// Backlog #732: an item's detail comes from a pipe, and an agent refines it without
/// it counting as started.
#[test]
fn an_item_is_written_from_a_pipe_and_refined() {
    let Some(w) = World::new("refine") else {
        return;
    };
    let add = "printf 'Keep it.\\nDone when:\\n- it is kept\\n' | valk todo add 'Saved carts'";
    w.human(&format!("{add} --body -")).ok();
    let show = w.human("valk todo show 1").ok();
    assert!(
        show.contains("Keep it.\nDone when:\n- it is kept"),
        "{show}"
    );
    let why = w.human("echo x | valk todo add - --body -").refused();
    assert!(why.contains("only one of"), "{why}");

    let id = w.human("valk todo refine 1").ok();
    let show = w.until("valk todo show 1", "being refined by claude");
    assert!(
        show.contains("· open") && show.contains(&format!("in session {}", id.trim())),
        "{show}"
    );
    assert_eq!(
        w.human("valk todo refine 1").ok(),
        id,
        "the one that's there"
    );
    w.human("valk todo drop 1").ok();
    let why = w.human("valk todo refine 1").refused();
    assert!(why.contains("dropped"), "{why}");
}

#[test]
fn an_agent_speaks_for_its_own_session_only() {
    let Some(w) = World::new("own") else { return };
    let outside = "not in a Valkyrie session: say which with --session";
    for line in ["wrap --done x", "status x", "untangle why"] {
        let why = w.human(&format!("valk {line}")).refused();
        assert!(why.contains(outside), "{line}: {why}");
    }
    let why = w.agent("valk wrap").refused();
    assert!(why.contains("say something: --done, --left"), "{why}");
    let why = w.agent("valk wrap --stage asleep").refused();
    assert!(why.contains("one of ") && why.contains("building"), "{why}");
    w.agent("valk wrap --stage building --done 'the parser' --left '#4' --you 'merge PR #5' --next more")
        .ok();
    w.agent("valk wrap --clear").ok();
    let said = w.agent("valk untangle 'both need line 4'").ok();
    assert!(
        said.starts_with("No conflict here is waiting on you"),
        "{said}"
    );
    // Only the session a review was handed to has a verdict to give.
    w.agent("valk verdict pass 'looks right'").refused();
    w.agent("echo 'line 4 is wrong' | valk verdict findings -")
        .refused();
}

#[test]
fn what_was_said_is_found_summarized_and_resumed() {
    let Some(w) = World::new("past") else { return };
    assert_eq!(
        w.human("valk sessions --help > /dev/null; valk sessions recent --json")
            .ok(),
        "[]\n"
    );
    talked(&w);
    // Its turn ended: with nothing for the user, `valk ls` says idle, as before it began.
    w.until("valk ls", "The zeppelin route is in.");
    let hit = w.until("valk search zeppelin", "helper");
    assert!(hit.contains("zeppelin"), "{hit}");
    let json: Value = serde_json::from_str(
        &w.human("valk search zeppelin --json --repo . --since 1d")
            .ok(),
    )
    .unwrap();
    assert!(json.to_string().contains("helper"), "{json}");
    let none = w.human("valk search zeppelin --repo elsewhere").ok();
    assert!(!none.contains("helper"), "{none}");
    w.human("valk search zeppelin --since whenever").refused();

    for by in ["repo", "day"] {
        let said = w.human(&format!("valk summary --since 1d --by {by}")).ok();
        assert!(!said.trim().is_empty());
    }
    let json: Value = serde_json::from_str(&w.human("valk digest --json").ok()).unwrap();
    assert!(json["markdown"].is_string(), "{json}");
    w.human("valk summary --since whenever").refused();

    let pings = w.human("valk pings --repeats").ok();
    assert!(!pings.trim().is_empty());
    let json: Value =
        serde_json::from_str(&w.human("valk pings --json --repeats --repo .").ok()).unwrap();
    assert!(
        json["asked_again"].is_object() || json["asked_again"].is_array(),
        "{json}"
    );
    let stats = w.human("valk stats --weeks 2").ok();
    assert!(!stats.trim().is_empty());
    let json: Value = serde_json::from_str(&w.human("valk stats --json").ok()).unwrap();
    assert!(json.is_object());

    // Ended, it's among the recent ones, and comes back by number.
    w.human("valk kill 1").ok();
    let recent = w.until("valk sessions", "helper");
    assert!(recent.contains('1'), "{recent}");
    let recent = w.human("valk sessions recent --limit 0").ok();
    assert!(!recent.contains("helper"), "{recent}");
    let why = w.human("valk sessions resume nothing-like-it").refused();
    assert!(!why.is_empty());
    let id = w.human("valk sessions resume 1").ok();
    assert!(id.trim().parse::<u32>().is_ok_and(|id| id > 1), "{id}");
}

#[test]
fn a_session_is_handed_to_another_agent() {
    let Some(w) = World::new("hand") else { return };
    let why = w.human("valk handoff 9").refused();
    assert!(why.contains("no session 9"), "{why}");
    w.human("valk new -- sleep 60").ok();
    let why = w.human("valk handoff 1").refused();
    assert!(why.contains("session 1 has no agent transcript"), "{why}");
}

#[test]
fn a_handoff_falls_back_to_the_last_reply() {
    let Some(w) = World::new("hand2") else { return };
    talked(&w);
    w.answer("- Route done; tests next.\n");
    let text = w.human("valk handoff 1").ok();
    assert!(
        text.starts_with("# Handoff from helper (claude, "),
        "{text}"
    );
    assert!(
        text.contains("add the zeppelin route") && text.contains("tests next"),
        "{text}"
    );
    w.program("model", "exit 4\n");
    let ran = w.human("valk handoff 1");
    assert!(
        ran.err.contains("no summary (") && ran.err.contains("its last reply instead"),
        "{ran:?}"
    );
    assert!(ran.ok().contains("The zeppelin route is in."));
    w.program(
        "codex",
        "echo \"$@\" > \"$(dirname \"$0\")/../brief\"; sleep 30\n",
    );
    let id = w
        .human("valk handoff 1 --to codex --no-summary --cwd src")
        .ok();
    let ls = w.human("valk ls").ok();
    assert!(
        ls.contains(&format!("{:>3}  ", id.trim())) && ls.contains("repo/src"),
        "{ls}"
    );
    w.human("valk handoff 1 --to codex --cwd /nowhere/at/all")
        .refused();
}

#[test]
fn agents_started_to_teach_write_and_watch() {
    let Some(w) = World::new("start") else { return };
    // The tutor runs in the user's home, so here there is one.
    let home = w.dir.join("home");
    std::fs::create_dir(&home).unwrap();
    w.human(&format!("HOME={} valk ls", home.display())).ok();
    let brief = w.human("valk tutor --print").ok();
    assert!(brief.contains("Valkyrie"), "{brief}");
    let id = w.human("valk tutor").ok();
    assert_eq!(id, "1\n");
    let brief = w.human("valk wiki explore --print").ok();
    assert!(brief.contains("wiki"), "{brief}");
    let id = w.human("valk wiki explore").ok();
    assert_eq!(id, "2\n");
    let id = w.human("valk supervise orchestrator").ok();
    assert_eq!(id, "3\n");
    let ls = w.human("valk ls").ok();
    assert!(ls.matches(" claude ").count() >= 3, "{ls}");

    let said = w.human("valk supervise off").ok();
    assert!(
        said.starts_with("off: flagged sessions show their flag and offer nothing"),
        "{said}"
    );
    let said = w.human("valk supervise on").ok();
    assert!(
        said.starts_with("on: a flagged session offers a step"),
        "{said}"
    );
    let said = w.human("valk supervise").ok();
    assert!(
        said.contains("\nsecond looks: ") && said.contains(" 0 run, 0 suggested"),
        "{said}"
    );
    let why = w.human("valk supervise on --attach").refused();
    assert!(
        why.contains("--attach goes with `valk supervise orchestrator`"),
        "{why}"
    );
}

/// With no `valk` open it goes to the desktop, and fails when that can't show it.
#[test]
fn a_notice_reaches_the_desktop_when_no_valk_is_open() {
    let Some(w) = World::new("note") else { return };
    w.human("valk ls").ok();
    w.human("valk notify 'build done' --sound done").ok();
    let calls = std::fs::read_to_string(w.dir.join("calls")).unwrap();
    assert!(
        calls.contains("notify-send") && calls.contains("build done"),
        "{calls}"
    );
    assert!(calls.contains("done.wav"), "{calls}");
    for player in ["pw-play", "paplay", "aplay", "afplay"] {
        w.program(player, "exit 1\n");
    }
    w.program("notify-send", "exit 1\n");
    let why = w.human("valk notify again --sound request").refused();
    assert!(
        why.contains("no valk is open and nothing here could show it"),
        "{why}"
    );
}

#[test]
fn a_browser_is_paired_by_the_user_only() {
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = free.local_addr().unwrap().to_string();
    drop(free);
    let Some(w) = World::web("web", &addr) else {
        return;
    };
    assert_eq!(w.human("valk web up").ok(), format!("{addr}\n"));
    assert_eq!(w.human("valk web address").ok(), format!("{addr}\n"));
    assert_eq!(
        w.human("valk web check").ok(),
        format!("{addr} is your valk web\n")
    );
    assert_eq!(w.human("valk web devices").ok(), "");

    for line in ["pair", "open --print", "open"] {
        w.agent(&format!("valk web {line}")).refused();
    }
    let link = w.human("valk web open --print").ok();
    assert!(
        link.starts_with(&format!("http://{addr}/")) && link.lines().count() == 1,
        "{link}"
    );
    let said = w.human("valk web open").ok();
    assert!(
        said.starts_with("opened the web app in your browser\n"),
        "{said}"
    );
    let calls = std::fs::read_to_string(w.dir.join("calls")).unwrap();
    assert!(calls.contains(&format!("http://{addr}/")), "{calls}");
    let said = w.human("SSH_TTY=/dev/pts/9 valk web open").ok();
    assert!(
        said.starts_with("open this in a browser on this machine: http://"),
        "{said}"
    );
    let said = w.human("valk web pair").ok();
    assert!(said.contains(&addr), "{said}");
    assert_eq!(
        w.human("valk web revoke nobody").ok(),
        "unpaired 0 device(s)\n"
    );

    let said = w.human("valk web server").ok();
    let on =
        format!("on: the daemon keeps the web app running on http://{addr}, this machine only\n");
    assert_eq!(said, on);
    let why = w.human("valk web --listen 127.0.0.1:1").refused();
    assert!(why.contains("no longer runs a server by hand"), "{why}");
    let said = w.human("valk web server off").ok();
    assert_eq!(said, "off: the daemon doesn't run the web app\n");
    w.until("valk web check || echo gone", "gone");
    let why = w.human("valk web check").refused();
    assert!(why.contains(&format!("nothing listens on {addr}")), "{why}");
    let why = w.human("valk web open --print").refused();
    assert!(why.contains("nothing answers at "), "{why}");
}

#[test]
fn something_else_on_the_port_isnt_your_web_app() {
    let Some(w) = World::new("stranger") else {
        return;
    };
    let why = w.human("valk web address").refused();
    assert!(
        why.contains("no valk web has said where it listens"),
        "{why}"
    );
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = other.local_addr().unwrap();
    std::thread::spawn(move || {
        for c in other.incoming() {
            use std::io::{Read, Write};
            let mut c = c.unwrap();
            let _ = c.read(&mut [0; 1024]);
            let _ =
                c.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nhi");
        }
    });
    let why = w
        .human(&format!("valk web --listen {addr} check"))
        .refused();
    assert!(
        why.contains(&format!(
            "something answers on {addr}, and it isn't your valk web"
        )),
        "{why}"
    );
}

/// Everything but `upgrade` stops at a daemon of another version, and says what to do.
#[test]
fn a_daemon_of_another_version_is_named() {
    let Some(w) = World::new("other") else { return };
    let fake = |name: &str, answer: Option<Value>| {
        let path = w.dir.join("run").join(name);
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        std::thread::spawn(move || {
            for c in listener.incoming() {
                use std::io::{Read, Write};
                let mut c = c.unwrap();
                let _ = c.read(&mut [0; 4096]);
                if let Some(answer) = &answer {
                    let _ = c.write_all(&valkyrie_proto::codec::encode(answer).unwrap());
                    let _ = c.read(&mut [0; 4096]);
                }
            }
        });
        path.display().to_string()
    };
    let hello =
        json!({"t": "ok", "req": 1, "reply": {"t": "hello", "protocol": 999, "generation": 0}});
    let why = w
        .human(&format!(
            "valk --socket {} ls",
            fake("new", Some(hello.clone()))
        ))
        .refused();
    assert!(
        why.contains("the running daemon speaks protocol 999, this valk"),
        "{why}"
    );
    let why = w
        .human(&format!("valk --socket {} ls", fake("old", None)))
        .refused();
    assert!(why.contains("is older than this valk"), "{why}");
    // One that hangs up only at first was stopping or restarting: asked again.
    let path = w.dir.join("run/back");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let answer = valkyrie_proto::codec::encode(&hello).unwrap();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for (n, c) in listener.incoming().enumerate() {
            let mut c = c.unwrap();
            let _ = c.read(&mut [0; 4096]);
            if n > 0 {
                let _ = c.write_all(&answer);
                let _ = c.read(&mut [0; 4096]);
            }
        }
    });
    let why = w
        .human(&format!("valk --socket {} ls", path.display()))
        .refused();
    assert!(why.contains("speaks protocol 999"), "{why}");
    let long = w.dir.join("x".repeat(120));
    let why = w
        .human(&format!("valk --socket {} ls", long.display()))
        .refused();
    assert!(
        why.contains("bytes, over the ") && why.contains("pick a shorter one"),
        "{why}"
    );
    let none = w.dir.join("run/none");
    let why = w
        .human(&format!("valk --socket {} upgrade --local", none.display()))
        .refused();
    assert!(why.contains("nothing to upgrade"), "{why}");
}

/// A chat's summary is its own agent's on its own account. This one doesn't say
/// which account, so its last reply stands in; the small model is never asked.
#[test]
fn a_chat_is_handed_over_without_the_small_model() {
    let Some(w) = World::new("chat") else { return };
    w.chat();
    talked(&w);
    w.answer("From the small model.\n");
    let ran = w.human("valk handoff 1");
    let why = "no summary (the chat doesn't say which account it started on); using its last reply";
    assert!(ran.err.contains(why), "{ran:?}");
    let text = ran.ok();
    assert!(
        text.starts_with("# Handoff from trip plans (claude, "),
        "{text}"
    );
    assert!(text.contains("The zeppelin route is in."), "{text}");
    assert!(
        w.asked().is_empty() && !text.contains("small model"),
        "{text}"
    );
    // Moving one is the user's.
    w.agent("valk handoff 1 --to codex --no-summary").refused();
    w.program(
        "codex",
        "echo \"$@\" > \"$(dirname \"$0\")/../brief\"; sleep 30\n",
    );
    let id = w
        .human("valk handoff 1 --to codex --no-summary --cwd src")
        .ok();
    let row = w.until("valk ls", " codex ");
    assert!(
        row.contains(&format!("{:>3}  ", id.trim())) && row.contains("repo/src"),
        "{row}"
    );
}

#[test]
fn setup_web_says_where_the_app_is_and_removes_the_old_service() {
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = free.local_addr().unwrap().to_string();
    drop(free);
    let Some(w) = World::web("setup", &addr) else {
        return;
    };
    let said = w.human("valk setup web --remove").ok();
    assert_eq!(said, "valk-web isn't installed\n");
    let here = format!("the web app runs on http://{addr}, this machine only\n");
    let ran = w.agent("valk setup web");
    assert!(ran.err.contains("`valk setup web` is retired"), "{ran:?}");
    let said = ran.ok();
    assert!(said.starts_with(&here), "{said}");
    assert!(
        said.ends_with("`valk web pair` in your own terminal pairs a device\n"),
        "{said}"
    );
    let said = w.human("valk web").ok();
    assert!(
        said.starts_with(&here) && said.contains("pair a browser on this machine: "),
        "{said}"
    );
    assert_eq!(w.human("valk setup web --local").ok(), "");

    // Another daemon's, so this one leaves it until it's asked.
    let unit = w.dir.join("config/systemd/user/valk-web.service");
    std::fs::create_dir_all(unit.parent().unwrap()).unwrap();
    std::fs::write(
        &unit,
        "[Service]\nExecStart=/x/valk --socket /x/v.sock web\n",
    )
    .unwrap();
    let said = w.human("valk setup web --remove --dry-run").ok();
    assert_eq!(
        said,
        format!("would stop valk-web and delete {}\n", unit.display())
    );
    w.agent("valk setup web --remove").refused();
    assert!(unit.exists());
    let said = w.human("valk setup web --remove").ok();
    assert_eq!(said, format!("removed {}\n", unit.display()));
    assert!(!unit.exists());
    let calls = std::fs::read_to_string(w.dir.join("calls")).unwrap();
    assert!(
        calls.contains("systemctl --user") && calls.contains("valk-web"),
        "{calls}"
    );
}

#[test]
fn pairing_with_another_machine_is_the_users() {
    let Some(w) = World::new("far") else { return };
    let why = w.agent("valk remote web box").refused();
    assert!(!why.contains("ssh"), "{why}");
    w.human("valk remote web box").refused();
    w.human("valk remote web -oProxyCommand=x").refused();
}
