//! Every kind of line each agent writes, and the card or message it becomes.
//! `tests` in `chat.rs` has a turn of each; these are the rest.

use super::tests::{feed, kinds};
use super::*;

fn detail(item: &Item) -> &Detail {
    match item {
        Item::Tool { detail, .. } => detail,
        other => panic!("not a card: {other:?}"),
    }
}

/// A tool of Claude's, called with `input`, as its card reads before it ends.
fn card(name: &str, input: Value) -> Item {
    let line = json!({"type": "assistant", "uuid": "a", "message": {"content": [
        {"type": "tool_use", "id": "t", "name": name, "input": input}]}});
    feed(Agent::Claude, &[line]).remove(0)
}

#[test]
fn lines_that_arent_understood_are_skipped() {
    for agent in [Agent::Claude, Agent::Codex, Agent::Pi, Agent::Copilot] {
        let mut m = Mapper::new(agent, "/w/app");
        for line in [
            "",
            "not json",
            "[1]",
            "\"text\"",
            "{}",
            r#"{"type": "new"}"#,
            r#"{"type": 3, "message": 4, "payload": 5, "data": 6}"#,
            r#"{"type": "message", "message": {"role": "new"}}"#,
            r#"{"type": "user", "message": {"content": 7}}"#,
            r#"{"type": "event_msg", "payload": {"type": "new"}}"#,
            r#"{"type": "event_msg", "payload": {"type": "task_complete"}}"#,
            r#"{"type": "event_msg", "payload": {"type": "item_completed", "item": {}}}"#,
            r#"{"type": "system", "subtype": "new"}"#,
            r#"{"type": "system", "subtype": "turn_duration"}"#,
        ] {
            assert_eq!(m.line(line.as_bytes()), [], "{agent:?}: {line}");
        }
    }
}

/// A result whose call was before what was read has no card to go on.
#[test]
fn a_result_without_its_call_is_dropped() {
    let claude = json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "t9", "content": "x"}]}});
    let pi = json!({"type": "message", "message": {"role": "toolResult", "toolCallId": "t9"}});
    let copilot = json!({"type": "tool.execution_complete",
        "data": {"toolCallId": "t9", "success": true}});
    assert_eq!(feed(Agent::Claude, &[claude]), []);
    assert_eq!(feed(Agent::Pi, &[pi]), []);
    assert_eq!(feed(Agent::Copilot, &[copilot]), []);
}

// -- Claude Code -----------------------------------------------------------------

#[test]
fn a_claude_call_that_fails_isnt_one_you_refused() {
    let result = |id: &str, text: &str| {
        json!({"type": "user", "uuid": id, "message": {"content": [
            {"type": "tool_result", "tool_use_id": id, "is_error": true, "content": text}]}})
    };
    let calls: Vec<Value> = ["a", "b", "c", "d"]
        .iter()
        .map(|id| json!({"type": "tool_use", "id": id, "name": "Bash", "input": {"command": id}}))
        .collect();
    let items = feed(
        Agent::Claude,
        &[
            json!({"type": "assistant", "uuid": "u", "message": {"content": calls}}),
            result("a", "Exit code 1\nthe patch was rejected"),
            result("b", "The user doesn't want to proceed with this tool use."),
            result("c", "The tool use was rejected"),
            result("d", "Permission for this action has been denied."),
        ],
    );
    assert_eq!(
        kinds(&items),
        [
            "Bash a Error",
            "Bash b Denied",
            "Bash c Denied",
            "Bash d Denied"
        ]
    );
}

#[test]
fn claude_lines_you_didnt_write_arent_yours() {
    let user = |extra: Value| {
        let mut line = json!({"type": "user", "uuid": "u", "message": {"content": "hi"}});
        line.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        line
    };
    let hidden = [
        user(json!({"isSidechain": true})),
        user(json!({"isMeta": true})),
        user(json!({"isCompactSummary": true})),
        user(json!({"origin": {"kind": "peer"}})),
        user(json!({"message": {"content": "<command-name>/clear</command-name>"}})),
        user(json!({"message": {"content": "Another Claude session sent a message: hi"}})),
        user(json!({"message": {"content": [{"type": "document"}]}})),
    ];
    assert_eq!(feed(Agent::Claude, &hidden), []);
    let yours = [user(json!({"origin": {"kind": "human"}}))];
    assert_eq!(kinds(&feed(Agent::Claude, &yours)), ["user hi"]);
}

#[test]
fn a_claude_message_typed_while_it_worked_shows() {
    let queued = |prompt: &str, mode: &str| {
        json!({"type": "attachment", "uuid": prompt, "attachment":
            {"type": "queued_command", "commandMode": mode, "prompt": prompt}})
    };
    let items = feed(
        Agent::Claude,
        &[
            queued("also the docs", "prompt"),
            queued("a task ended", "task-notification"),
            queued("<reminder>", "prompt"),
            json!({"type": "attachment", "attachment": {"type": "file", "prompt": "x"}}),
        ],
    );
    assert_eq!(kinds(&items), ["user also the docs"]);
}

#[test]
fn a_claude_conversation_is_marked_where_it_breaks() {
    let items = feed(
        Agent::Claude,
        &[
            json!({"type": "system", "subtype": "turn_duration", "durationMs": 7_384_000}),
            json!({"type": "system", "subtype": "compact_boundary"}),
            json!({"type": "user", "uuid": "u", "message": {"content": [
                {"type": "text", "text": "[Request interrupted by user for tool use]"}]}}),
            json!({"type": "assistant", "uuid": "a", "message": {"content": [
                {"type": "thinking", "thinking": "hm"}, {"type": "text", "text": "  "}]}}),
        ],
    );
    assert_eq!(
        kinds(&items),
        [
            "mark Worked for 2h 3m",
            "mark Conversation compacted",
            "mark Interrupted"
        ]
    );
}

#[test]
fn a_paste_cut_short_shows_as_it_was_written() {
    for text in [
        "see <pasted_content id=\"a",
        "see <pasted_content id=\"a\">half",
    ] {
        let line = json!({"type": "user", "uuid": "u", "message": {"content": text}});
        assert_eq!(
            kinds(&feed(Agent::Claude, &[line])),
            [format!("user {text}")]
        );
    }
}

/// What each of Claude's tools says on its one line.
#[test]
fn a_card_names_what_its_tool_works_on() {
    let at = |path: &str| json!({"file_path": format!("/w/app/{path}")});
    for (name, input, line) in [
        ("Read", at("src/a.rs"), "Read src/a.rs"),
        // Another folder that starts with the same letters isn't inside.
        (
            "Read",
            json!({"file_path": "/w/apple/a.rs"}),
            "Read /w/apple/a.rs",
        ),
        ("Grep", json!({"pattern": "fn a"}), "Grep fn a"),
        (
            "Grep",
            json!({"pattern": "fn a", "path": "/w/app/src"}),
            "Grep fn a in src",
        ),
        (
            "Glob",
            json!({"pattern": "*.rs", "path": "/etc"}),
            "Glob *.rs in /etc",
        ),
        (
            "Task",
            json!({"description": "Find it", "prompt": "Look"}),
            "Task Find it",
        ),
        (
            "Agent",
            json!({"prompt": "Look  for\nit"}),
            "Agent Look for it",
        ),
        ("TodoWrite", json!({"todos": [{}, {}]}), "TodoWrite 2 todos"),
        ("TodoWrite", json!({}), "TodoWrite 0 todos"),
        (
            "Skill",
            json!({"id": "7", "n": 3, "skill": "verify"}),
            "Skill verify",
        ),
        ("Sleep", json!({"ms": 5}), "Sleep "),
    ] {
        let item = card(name, input);
        assert_eq!(
            kinds(std::slice::from_ref(&item)),
            [format!("{line} Running")]
        );
        assert_eq!(*detail(&item), Detail::default(), "{line}");
    }
}

#[test]
fn an_opened_card_shows_the_edit_or_the_file() {
    let edits = card(
        "MultiEdit",
        json!({"file_path": "/w/app/a.rs", "edits": [
            {"old_string": "a\n", "new_string": "b\n"},
            {"old_string": "", "new_string": "c\nd\n"}]}),
    );
    let Item::Tool { summary, .. } = &edits else {
        panic!()
    };
    assert_eq!(summary, "a.rs (+3/-1)");
    let diff = detail(&edits).diff.as_deref().unwrap();
    assert_eq!(diff.matches("+++ b/a.rs").count(), 2, "{diff}");
    assert!(diff.contains("-a\n+b") && diff.contains("+c\n+d"), "{diff}");

    let notebook = card(
        "NotebookEdit",
        json!({"notebook_path": "/w/app/n.ipynb", "new_source": "print(1)"}),
    );
    assert_eq!(
        kinds(std::slice::from_ref(&notebook)),
        ["NotebookEdit n.ipynb Running"]
    );
    assert_eq!(detail(&notebook).file.as_deref(), Some("n.ipynb"));
    assert_eq!(detail(&notebook).content.as_deref(), Some("print(1)"));
}

/// A question without a header is named by itself.
#[test]
fn a_question_without_a_header_is_named_by_itself() {
    let item = card(
        "AskUserQuestion",
        json!({"questions": [
            {"question": "Which port?", "options": [{"label": "80"}, {"label": "81", "description": " "}]},
            {"question": "Which hosts?", "multiSelect": true, "options": []}]}),
    );
    assert_eq!(
        kinds(std::slice::from_ref(&item)),
        ["AskUserQuestion Which port? · Which hosts? Running"]
    );
    assert_eq!(
        detail(&item).content.as_deref(),
        Some("Which port?\n  1. 80\n  2. 81\n\n(pick any)\nWhich hosts?")
    );
    assert_eq!(detail(&card("AskUserQuestion", json!({}))).content, None);
}

/// Long text is cut between letters, never inside one.
#[test]
fn long_text_is_cut_between_letters() {
    // Three bytes a letter, so neither limit falls between two.
    let long = "€".repeat(MAX_DETAIL);
    let item = card("Bash", json!({"command": long}));
    let Item::Tool { summary, .. } = &item else {
        panic!()
    };
    assert_eq!(*summary, format!("{}…", "€".repeat(MAX_SUMMARY / 3)));
    let command = detail(&item).command.as_deref().unwrap();
    assert_eq!(command, format!("{}…", "€".repeat(MAX_DETAIL / 3)));
}

/// A result's parts that aren't text are named.
#[test]
fn a_result_reads_as_text_whatever_it_holds() {
    for (content, text) in [
        (json!("plain"), "plain"),
        (
            json!([{"type": "text", "text": "a"}, {"type": "image"}, {}]),
            "a\n[image]\n",
        ),
        (Value::Null, ""),
        (json!({"n": 1}), "{\"n\":1}"),
    ] {
        assert_eq!(result_text(&content), text);
    }
}

// -- Codex -----------------------------------------------------------------------

fn codex(item: Value) -> Vec<Item> {
    let line = json!({"type": "event_msg", "payload": {"type": "item_completed", "item": item}});
    feed(Agent::Codex, &[line])
}

/// `a_codex_turn` has what an ordinary turn holds; these are the other items, and
/// the other ways one ends.
#[test]
fn a_codex_items_other_endings() {
    for (item, lines) in [
        (
            json!({"type": "UserMessage", "id": "u", "content": [
                {"type": "text", "text": "<environment_context>"}]}),
            vec![],
        ),
        (json!({"type": "UserMessage", "id": "u"}), vec![]),
        (
            json!({"type": "AgentMessage", "id": "m", "content": [{"type": "Text", "text": " "}]}),
            vec![],
        ),
        (
            json!({"type": "CommandExecution", "id": "c", "command": "ls -l", "status": "declined"}),
            vec!["Bash ls -l Denied"],
        ),
        (
            json!({"type": "CommandExecution", "id": "c", "command": ["git", "log"],
                "status": "failed", "exit_code": 128, "formatted_output": "no"}),
            vec!["Bash git log Error"],
        ),
        (
            json!({"type": "CommandExecution", "id": "c", "status": "completed"}),
            vec!["Bash  Ok"],
        ),
        (
            json!({"type": "FileChange", "id": "f", "status": "declined", "changes": {
                "/w/app/old.rs": {"type": "delete", "content": "x"}}}),
            vec!["Delete old.rs Denied"],
        ),
        (json!({"type": "FileChange", "id": "f"}), vec![]),
        (
            json!({"type": "McpToolCall", "id": "p", "server": "docs", "tool": "find",
                "arguments": {"query": "zeppelin"}, "status": "completed", "result":
                {"content": [{"type": "text", "text": "two"}], "isError": false}}),
            vec!["docs.find zeppelin Ok"],
        ),
        (
            json!({"type": "ContextCompaction", "id": "k"}),
            vec!["mark Conversation compacted"],
        ),
        // An item this version doesn't know still shows, by its first words.
        (
            json!({"type": "Extension", "kind": "clock", "id": "e", "status": "failed"}),
            vec!["Extension clock Error"],
        ),
        (
            json!({"type": "Sleep", "id": "z", "for": "a minute", "status": "completed"}),
            vec!["Sleep a minute Ok"],
        ),
    ] {
        assert_eq!(kinds(&codex(item.clone())), lines, "{item}");
    }
    let failed = codex(
        json!({"type": "CommandExecution", "id": "c", "command": "x",
        "status": "failed", "exit_code": 128, "formatted_output": "no\n"}),
    );
    assert_eq!(detail(&failed[0]).result.as_deref(), Some("exit 128\nno"));
    let stopped = json!({"type": "event_msg",
        "payload": {"type": "turn_aborted", "reason": "replaced"}});
    assert_eq!(kinds(&feed(Agent::Codex, &[stopped])), ["mark Stopped"]);
}

// -- pi --------------------------------------------------------------------------

fn pi(message: Value) -> Value {
    json!({"type": "message", "id": message["id"], "message": message})
}

#[test]
fn each_pi_tool_gets_claudes_card() {
    let edit = |old: &str, new: &str| json!({"oldText": old, "newText": new});
    let calls: Vec<Value> = [
        ("write", json!({"path": "/w/app/a.txt", "content": "1\n2\n"})),
        ("grep", json!({"pattern": "fn", "path": "/w/app/src"})),
        ("find", json!({"pattern": "*.rs"})),
        ("edit", json!({"path": "old.rs", "oldText": "x\n", "newText": "y\n"})),
        (
            "edit",
            json!({"path": "two.rs", "edits": [edit("a\n", "b\n"), edit("c\n", "")]}),
        ),
        ("deploy", json!({"target": "staging"})),
    ]
    .into_iter()
    .enumerate()
    .map(|(n, (name, args))| json!({"type": "toolCall", "id": n.to_string(), "name": name, "arguments": args}))
    .collect();
    let items = feed(
        Agent::Pi,
        &[pi(json!({"role": "assistant", "content": calls}))],
    );
    assert_eq!(
        kinds(&items),
        [
            "Write a.txt (+2 lines) Running",
            "Grep fn in src Running",
            "Glob *.rs Running",
            "Edit old.rs (+1/-1) Running",
            "MultiEdit two.rs (+1/-2) Running",
            "deploy staging Running",
        ]
    );
}

#[test]
fn pi_prompts_and_commands_you_ran() {
    let items = feed(
        Agent::Pi,
        &[
            pi(json!({"id": "u1", "role": "user", "content": [
                {"type": "text", "text": "like this"}, {"type": "image"}, {"type": "audio"}]})),
            pi(json!({"id": "u2", "role": "user", "content": "<skill>"})),
            pi(json!({"id": "u3", "role": "assistant", "content": [{"type": "text", "text": ""}]})),
            pi(json!({"id": "b1", "role": "bashExecution", "command": "ls", "exitCode": 0})),
            pi(
                json!({"id": "b2", "role": "bashExecution", "command": "sleep 9",
                "cancelled": true, "output": "^C"}),
            ),
        ],
    );
    assert_eq!(
        kinds(&items),
        [
            "user like this\n[image]",
            "Bash ls Ok",
            "Bash sleep 9 Error"
        ]
    );
    assert_eq!(detail(&items[2]).result.as_deref(), Some("^C"));
}

// -- Copilot ---------------------------------------------------------------------

#[test]
fn each_copilot_tool_gets_claudes_card() {
    let calls: Vec<Value> = [
        ("glob", json!({"pattern": "*.rs"})),
        (
            "rg",
            json!({"pattern": "fn", "paths": "/w/app/src", "head_limit": 5}),
        ),
        (
            "edit",
            json!({"path": "/w/app/a.rs", "old_str": "a\n", "new_str": "b\nc\n"}),
        ),
        ("create", json!({"path": "/w/app/b.rs", "file_text": "x\n"})),
        ("fetch", json!({"url": "https://example.com"})),
    ]
    .into_iter()
    .map(|(name, args)| json!({"name": name, "arguments": args}))
    .collect();
    let line = json!({"type": "assistant.message", "id": "e",
        "data": {"content": "On it.", "toolRequests": calls}});
    let items = feed(Agent::Copilot, &[line]);
    assert_eq!(
        kinds(&items),
        [
            "say On it.",
            "Glob *.rs Running",
            "Grep fn in src Running",
            "Edit a.rs (+2/-1) Running",
            "Write b.rs (+1 lines) Running",
            "fetch https://example.com Running",
        ]
    );
    // Without ids of their own, the calls still have one each.
    let ids: std::collections::HashSet<&str> = items.iter().map(Item::id).collect();
    assert_eq!(ids.len(), items.len());
}

#[test]
fn copilot_prompts_and_how_calls_end() {
    let ev = |t: &str, data: Value| json!({"type": t, "id": "e", "data": data});
    let call = |id: &str| {
        let calls = json!([{"toolCallId": id, "name": "bash", "arguments": {"command": id}}]);
        ev(
            "assistant.message",
            json!({"messageId": format!("m{id}"), "toolRequests": calls}),
        )
    };
    let items = feed(
        Agent::Copilot,
        &[
            ev("user.message", json!({"content": "<system_notification>"})),
            ev(
                "user.message",
                json!({"content": "", "attachments": [{"type": "image"}, {"type": "file"}]}),
            ),
            call("a"),
            call("b"),
            ev(
                "tool.execution_complete",
                json!({"toolCallId": "a", "success": false, "error": {"message": "timed out"}}),
            ),
            ev(
                "tool.execution_complete",
                json!({"toolCallId": "b", "success": true, "shellExecution": {"exitCode": 0},
                    "result": {"content": "<shellId: 0 completed with exit code 0>"}}),
            ),
        ],
    );
    assert_eq!(kinds(&items), ["user [image]", "Bash a Error", "Bash b Ok"]);
    assert_eq!(detail(&items[1]).result.as_deref(), Some("timed out"));
    assert_eq!(detail(&items[2]).result, None);
}

/// A patch that failed changed nothing, and each of its cards says so.
#[test]
fn a_copilot_patch_that_fails_fails_every_card() {
    let patch = "*** Begin Patch\n*** Update File: /w/app/a.rs\n*** Move to: /w/app/b.rs\n\
                 @@\n-x\n+y\n*** Delete File: /w/app/c.rs\n*** End Patch\n";
    let items = feed(
        Agent::Copilot,
        &[
            json!({"type": "assistant.message", "id": "e", "data": {"toolRequests": [
                {"toolCallId": "p", "name": "apply_patch", "arguments": patch},
                {"toolCallId": "q", "name": "apply_patch", "arguments": "nothing"}]}}),
            json!({"type": "tool.execution_complete", "id": "f",
                "data": {"toolCallId": "p", "success": false}}),
        ],
    );
    assert_eq!(
        kinds(&items),
        ["Edit a.rs (+1/-1) Error", "Delete c.rs Error"]
    );
    assert_eq!(
        detail(&items[0]).diff.as_deref(),
        Some("--- a/a.rs\n+++ b/a.rs\n@@\n-x\n+y")
    );
}
