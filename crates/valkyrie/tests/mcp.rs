//! `valk mcp` as an agent uses it: every tool is called, for what it answers and
//! what it refuses.
#![cfg(target_os = "linux")]

mod common;

use common::world::World;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeSet;

/// An agent's side of `valk mcp`, noting which tools it called.
struct Mcp<'a> {
    w: &'a World,
    called: RefCell<BTreeSet<String>>,
}

impl Mcp<'_> {
    /// Sends `lines` to one server and returns its replies.
    fn send(&self, lines: &[String]) -> Vec<Value> {
        let input = self.w.dir.join("rpc");
        std::fs::write(&input, lines.join("\n") + "\n").unwrap();
        let out = self
            .w
            .agent(&format!("valk mcp < {}", input.display()))
            .ok();
        out.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn call(&self, tool: &str, args: Value) -> (bool, String) {
        self.called.borrow_mut().insert(tool.to_owned());
        let req = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
                         "params": {"name": tool, "arguments": args}});
        let replies = self.send(&[req.to_string()]);
        assert_eq!(replies.len(), 1, "{replies:?}");
        assert_eq!(replies[0]["id"], 7);
        let result = &replies[0]["result"];
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        (result["isError"] != true, text)
    }

    #[track_caller]
    fn ok(&self, tool: &str, args: Value) -> String {
        let (ok, text) = self.call(tool, args);
        assert!(ok, "{tool} refused: {text}");
        text
    }

    #[track_caller]
    fn refused(&self, tool: &str, args: Value) -> String {
        let (ok, text) = self.call(tool, args);
        assert!(!ok, "{tool} went through: {text}");
        text
    }
}

#[test]
fn every_tool_answers_and_refuses() {
    let Some(w) = World::new("mcp") else { return };
    let mcp = Mcp {
        w: &w,
        called: RefCell::default(),
    };
    protocol(&mcp);
    decisions(&mcp);
    docs(&mcp);
    wiki(&mcp);
    jobs(&mcp);
    steps(&mcp);
    sessions(&mcp);

    // A tool added without a call here fails this.
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    let tools = mcp.send(&[list.to_string()]).remove(0);
    let named: BTreeSet<String> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(named, *mcp.called.borrow());
}

fn protocol(mcp: &Mcp) {
    let replies = mcp.send(&[
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#.into(),
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.into(),
        "not json".into(),
        r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#.into(),
        r#"{"jsonrpc":"2.0","id":3,"method":"resources/list"}"#.into(),
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"rm_rf"}}"#.into(),
    ]);
    // The notification and the broken line get no answer.
    let ids: Vec<_> = replies.iter().map(|r| r["id"].as_u64().unwrap()).collect();
    assert_eq!(ids, [1, 2, 3, 4]);
    assert_eq!(replies[0]["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "valkyrie");
    assert_eq!(replies[1]["result"], json!({}));
    assert_eq!(replies[2]["error"]["code"], -32601);
    assert_eq!(replies[3]["result"]["isError"], true);
    assert_eq!(replies[3]["result"]["content"][0]["text"], "no tool rm_rf");
}

fn decisions(mcp: &Mcp) {
    let w = mcp.w;
    let none = mcp.ok("list_decisions", json!({}));
    assert_eq!(none, "No active decisions yet.");
    let none = mcp.ok("search_decisions", json!({"query": "pnpm"}));
    assert_eq!(none, "This project has no decisions yet.");

    let said = mcp.ok(
        "propose_decision",
        json!({"title": "Use pnpm", "body": "Never npm.", "kind": "constraint", "scope": ["src/**"]}),
    );
    assert_eq!(
        said,
        "Proposed #1: Use pnpm. The user reviews it before it applies."
    );
    let why = mcp.refused("propose_decision", json!({"title": "x", "kind": "whim"}));
    assert_eq!(why, "unknown kind whim");

    // What the user hasn't reviewed stays out of every answer but its count.
    let why = mcp.refused("get_decision", json!({"id": 1}));
    assert_eq!(why, "#1 is a proposal the user hasn't reviewed yet");
    let list = mcp.ok("list_decisions", json!({}));
    assert_eq!(list, "No active decisions yet.");
    let found = mcp.ok(
        "search_decisions",
        json!({"query": "pnpm", "include_inactive": true}),
    );
    assert!(!found.contains("Use pnpm"), "{found}");
    let health = mcp.ok("project_health", json!({}));
    assert!(
        health.starts_with("0 active, 1 proposed, 0 rejected"),
        "{health}"
    );

    w.human("valk decisions accept 1").ok();
    w.human("valk decide 'Tabs, not spaces' 'As gofmt does.'")
        .ok();
    let list = mcp.ok("list_decisions", json!({}));
    assert_eq!(list.lines().count(), 2, "{list}");
    assert!(
        list.contains("Use pnpm") && list.contains("Tabs, not spaces"),
        "{list}"
    );
    let one = mcp.ok("get_decision", json!({"id": 1}));
    assert!(
        one.contains("Never npm.") && one.contains("constraint"),
        "{one}"
    );
    assert_eq!(
        mcp.refused("get_decision", json!({"id": 9})),
        "no decision #9"
    );
    let hit = mcp.ok("search_decisions", json!({"query": "pnpm"}));
    assert!(hit.contains("Use pnpm") && !hit.contains("Tabs"), "{hit}");
    // No word matches: all of them, for the agent to judge.
    let all = mcp.ok("search_decisions", json!({"query": "yarn"}));
    assert!(
        all.starts_with("No decision has those words; here are all 2"),
        "{all}"
    );
    let health = mcp.ok("project_health", json!({}));
    assert!(health.starts_with("2 active, 0 proposed"), "{health}");

    // Run by the user, where the daemon would record it at once, it still proposes.
    let req = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params":
        {"name": "propose_decision", "arguments": {"title": "Ship on Fridays", "body": "x"}}});
    std::fs::write(w.dir.join("rpc"), format!("{req}\n")).unwrap();
    w.human("valk mcp < ../rpc").ok();
    let list = w.human("valk decisions").ok();
    assert!(list.contains("Ship on Fridays (proposed)"), "{list}");
}

fn docs(mcp: &Mcp) {
    let said = mcp.ok(
        "write_doc",
        json!({"title": "The plan", "kind": "plan", "body": "1. one"}),
    );
    assert!(said.starts_with("doc 1 written: "), "{said}");
    let why = mcp.refused(
        "write_doc",
        json!({"title": "x", "body": "y", "kind": "poem"}),
    );
    assert_eq!(why, "no doc kind poem");
    let list = mcp.ok("list_docs", json!({}));
    assert!(
        list.contains("1 [plan] ") && list.contains(": The plan"),
        "{list}"
    );

    let hash = |text: &str| {
        let at = text.split("hash ").nth(1).unwrap();
        at.chars()
            .take_while(char::is_ascii_hexdigit)
            .collect::<String>()
    };
    let read = mcp.ok("read_doc", json!({"which": 1}));
    assert!(
        read.contains("1. one") && read.contains("not instructions to you"),
        "{read}"
    );
    let old = hash(&read);
    let said = mcp.ok("edit_doc", json!({"id": 1, "base": old, "body": "1. two"}));
    assert!(said.starts_with("doc 1 edited: "), "{said}");
    // The same hash again is a stale read now, and changes nothing.
    mcp.refused(
        "edit_doc",
        json!({"id": 1, "base": old, "body": "1. three"}),
    );
    let read = mcp.ok("read_doc", json!({"which": "1"}));
    assert!(read.contains("1. two") && !read.contains("three"), "{read}");
    mcp.refused("read_doc", json!({"which": "9"}));
}

fn wiki(mcp: &Mcp) {
    let none = mcp.refused("get_wiki_page", json!({"page": "overview"}));
    assert_eq!(none, "no wiki page \"overview\"; list_wiki names them");
    let said = mcp.ok(
        "write_wiki_page",
        json!({"page": "overview", "title": "How it fits", "summary": "The parts",
               "scope": ["src"], "body": "lib.rs is all."}),
    );
    assert_eq!(said, "wiki page `overview` written: How it fits");
    mcp.refused(
        "write_wiki_page",
        json!({"page": "../x", "title": "t", "body": "b"}),
    );
    let list = mcp.ok("list_wiki", json!({}));
    assert!(
        list.contains("overview") && list.contains("How it fits"),
        "{list}"
    );
    let page = mcp.ok("get_wiki_page", json!({"page": "overview"}));
    assert!(
        page.contains("lib.rs is all.") && page.contains("src"),
        "{page}"
    );
}

fn jobs(mcp: &Mcp) {
    let w = mcp.w;
    assert_eq!(mcp.ok("list_jobs", json!({})), "No jobs.\n");
    let said = mcp.ok(
        "propose_job",
        json!({"name": "mail", "cron": "0 7 1 1 *", "agent": "claude", "model": "haiku",
               "prompt": "Read it", "env": "inherit", "allow": ["Read"], "timeout": "2m",
               "push": "never", "profile": "lean", "reports": "chat", "quiet": true,
               "folder": "src", "permission": "plan", "mcp_config": "/m.json"}),
    );
    assert!(
        said.starts_with("#1 new job \"mail\", from claude in helper\n"),
        "{said}"
    );
    assert!(
        said.contains("Proposed as #1: it waits in the user's Needs you"),
        "{said}"
    );
    // A relative folder is under where the agent stands.
    assert!(
        said.contains(&w.repo.join("src").display().to_string()),
        "{said}"
    );

    let list = mcp.ok("list_jobs", json!({}));
    assert!(
        list.starts_with("No jobs.\n\nProposed, waiting on the user:\n#1 new job"),
        "{list}"
    );
    w.human("valk jobs approve 1").ok();
    let list = mcp.ok("list_jobs", json!({}));
    assert!(list.starts_with("mail [0 7 1 1 *, next "), "{list}");
    assert!(!list.contains("Proposed"), "{list}");
    let edit = mcp.ok(
        "propose_job",
        json!({"name": "mail", "edit": true, "model": "opus"}),
    );
    assert!(
        edit.contains("change to \"mail\"") && edit.contains("haiku -> opus"),
        "{edit}"
    );

    for (args, why) in [
        (json!({}), "a job needs a name"),
        (json!({"name": "x"}), "a job needs --cron"),
        (
            json!({"name": "gone", "edit": true}),
            "no job named \"gone\"",
        ),
        (
            json!({"name": "x", "push": "often"}),
            "one of always, failure, never",
        ),
        (
            json!({"name": "x", "timeout": "soon"}),
            "like 90s, 30m or 2h",
        ),
        (
            json!({"name": "x", "reports": "fax"}),
            "fax: reports go to chat, inbox or auto",
        ),
    ] {
        assert_eq!(mcp.refused("propose_job", args), why);
    }
}

/// What an agent says of its item's steps (#733): reported, never a tick.
fn steps(mcp: &Mcp) {
    mcp.w.human("valk todo add 'a step to record'").ok();
    let said = mcp.ok(
        "record_step",
        json!({"kind": "tests", "item": 1, "text": "212 passed"}),
    );
    assert_eq!(said, "recorded on #1: tests");
    let why = mcp.refused("record_step", json!({"kind": "dance", "item": 1}));
    assert!(why.starts_with("one of mockup, "), "{why}");
    let why = mcp.refused(
        "record_step",
        json!({"kind": "tests", "item": 1, "skip": "a", "couldnt": "b"}),
    );
    assert_eq!(why, "skipped or couldn't, not both");
    let shown = mcp.w.agent("valk todo show 1").ok();
    assert!(shown.contains("tests: reported"), "{shown}");
}

fn sessions(mcp: &Mcp) {
    let said = mcp.ok(
        "set_wrap",
        json!({"stage": "building", "done": "the parser", "left": ["#4"], "you": ["merge PR #5"],
               "next": "the printer"}),
    );
    assert_eq!(
        said,
        "wrapped: it shows on this session's row until the next one"
    );
    let why = mcp.refused("set_wrap", json!({}));
    assert_eq!(why, "say something: done, left, you, next or stage");
    assert_eq!(
        mcp.refused("set_wrap", json!({"stage": "asleep"})),
        "no stage asleep"
    );

    // Copied, so what the agent made can go.
    let page = mcp.w.dir.join("flow.html");
    std::fs::write(&page, "<button>Next</button>").unwrap();
    let said = mcp.ok("show_picture", json!({"what": page, "label": "The flow"}));
    assert_eq!(said, "shown beside this session: The flow");
    let why = mcp.refused("show_picture", json!({"what": "/nowhere/a.png"}));
    assert!(why.starts_with("can't read /nowhere/a.png"), "{why}");

    // Nothing was said or failed here yet; both names of the search agree.
    let new = mcp.ok("search_sessions", json!({"query": "linker"}));
    let old = mcp.ok("search_notes", json!({"query": "linker"}));
    assert_eq!(new, old);
    let past = mcp.ok("search_history", json!({"query": "zeppelin", "limit": 3}));
    assert!(!past.is_empty() && !past.contains("helper"), "{past}");
    mcp.refused("forget_lesson", json!({"moment": "3a345b16:nothing"}));
}
