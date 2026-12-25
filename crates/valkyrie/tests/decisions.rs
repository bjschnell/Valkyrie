//! `valk decisions` and `valk decide`: each subcommand's words and refusals, and
//! what goes to the small model (a stand-in) and comes back as proposals.
#![cfg(target_os = "linux")]

mod common;

use common::world::World;
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[test]
fn a_decision_from_proposal_to_retirement() {
    let Some(w) = World::new("dec") else { return };
    let none = w.human("valk decisions").ok();
    assert!(
        none.starts_with("no decisions for ") && none.contains("valk decide "),
        "{none}"
    );
    let none = w.human("valk decisions --user").ok();
    assert!(
        none.starts_with("no decisions for your habits yet"),
        "{none}"
    );
    let none = w.human("valk decisions review").ok();
    assert!(none.ends_with("  nothing in use yet\n"), "{none}");

    let said = w
        .human("echo 'Never npm.' | valk decide 'Use pnpm' - -k constraint --scope 'web/**'")
        .ok();
    assert_eq!(said, "#1 recorded: Use pnpm\n");
    let said = w.agent("valk decide 'Tabs, not spaces'").ok();
    assert_eq!(
        said,
        "#2 proposed: Tabs, not spaces (the user reviews it in Valkyrie before it applies)\n"
    );
    let said = w.human("valk decide 'Small commits' --user").ok();
    assert_eq!(said, "#1 recorded: Small commits\n");
    let why = w.human("valk decide x -k whim").refused();
    assert!(why.contains("one of decision, "), "{why}");

    let list = w.human("valk decisions").ok();
    assert_eq!(
        list,
        "  #1  constraint Use pnpm [web/**]\n  #2  decision   Tabs, not spaces (proposed)\n"
    );
    let habits = w.human("valk decisions --user").ok();
    assert!(
        habits.contains("Small commits") && !habits.contains("pnpm"),
        "{habits}"
    );

    // Reviewing is the user's.
    w.agent("valk decisions accept 2").refused();
    assert_eq!(
        w.human("valk decisions reject 2").ok(),
        "#2 rejected: Tabs, not spaces\n"
    );
    assert!(!w.human("valk decisions").ok().contains("Tabs"));
    assert!(
        w.human("valk decisions --all")
            .ok()
            .contains("Tabs, not spaces (rejected)")
    );
    assert_eq!(
        w.human("valk decisions pin 1").ok(),
        "#1 active: Use pnpm\n"
    );
    assert!(
        w.human("valk decisions")
            .ok()
            .contains("Use pnpm (pinned) [web/**]")
    );
    w.human("valk decisions unpin 1").ok();
    assert!(!w.human("valk decisions").ok().contains("pinned"));
    assert_eq!(
        w.human("valk decisions retire 1").ok(),
        "#1 retired: Use pnpm\n"
    );
    assert_eq!(
        w.human("valk decisions restore 1").ok(),
        "#1 active: Use pnpm\n"
    );
    assert_eq!(
        w.human("valk decisions confirm 1").ok(),
        "#1 active: Use pnpm\n"
    );

    let shown = w.human("valk decisions show 1").ok();
    assert!(shown.contains("Never npm."), "{shown}");
    let why = w.human("valk decisions show 9").refused();
    assert!(why.contains("no decision #9 in "), "{why}");
    let why = w.human("valk decisions --user show 9").refused();
    assert!(why.contains("no decision #9 in your habits"), "{why}");
    for verb in [
        "accept", "reject", "retire", "restore", "confirm", "pin", "unpin",
    ] {
        w.human(&format!("valk decisions {verb} 9")).refused();
    }

    let hit = w.human("valk decisions search pnpm").ok();
    assert!(
        hit.contains("Use pnpm") && hit.lines().count() == 1,
        "{hit}"
    );
    let none = w.human("valk decisions search yarn").ok();
    assert_eq!(
        none,
        "no decision has those words; `valk decisions` lists them all\n"
    );
    // An agent's hit is logged as served, with what it opened.
    w.agent("valk decisions search pnpm").ok();
    w.agent("valk decisions show 1").ok();
    let store = valkyrie_context::Store::new(w.dir.join("state/valkyrie/context"));
    let served: Vec<_> = store
        .served(&w.repo, now())
        .into_iter()
        .map(|s| (s.session, s.id, s.layer))
        .collect();
    use valkyrie_context::served::Layer;
    let to = |layer| ("valk:1".to_owned(), 1, layer);
    assert_eq!(served, [to(Layer::Search), to(Layer::Show)]);

    let review = w.human("valk decisions review").ok();
    assert!(
        review.contains("#1 [constraint, ") && review.contains("your habit #1"),
        "{review}"
    );
    for one in [
        "preview", "export", "mine", "pin 1", "unpin 1", "scope 1", "learn 1", "auto",
    ] {
        let why = w.human(&format!("valk decisions --user {one}")).refused();
        assert!(
            why.contains("that's for a project's decisions; drop --user"),
            "{one}: {why}"
        );
    }
}

#[test]
fn a_scope_is_set_or_proposed_and_answered() {
    let Some(w) = World::new("scope") else { return };
    let everywhere = "Every active decision here has had its scope settled; nothing to ask.\n";
    assert_eq!(w.human("valk decisions scope --propose").ok(), everywhere);
    for title in [
        "Log errors once",
        "Name tests by behavior",
        "Ask before deleting",
    ] {
        w.human(&format!("valk decide '{title}'")).ok();
    }
    assert_eq!(
        w.human("valk decisions scope 1").ok(),
        "#1 Log errors once\n  scope: everywhere\n"
    );
    let said = w.human("valk decisions scope 1 'src/**' '*.toml'").ok();
    assert_eq!(said, "#1 scope: src/**, *.toml\n");
    assert_eq!(
        w.human("valk decisions scope 1 --everywhere").ok(),
        "#1 scope: everywhere\n"
    );
    let why = w.human("valk decisions scope 1 --accept").refused();
    assert!(why.contains("#1 has no proposed scope"), "{why}");
    let why = w.human("valk decisions scope 9").refused();
    assert!(why.contains("no decision #9"), "{why}");

    // The rest as if recorded before decisions had scopes: those go to the model.
    w.human("valk decide 'Keep modules small'").ok();
    let old = "grep -rlE 'Name tests|Ask before|Keep modules' ../state/valkyrie/context \
               | xargs sed -i '/^scope_asked: true$/d'";
    w.human(old).ok();
    w.answer(r#"{"scopes":[{"id":2,"scope":["src/**"]},{"id":3,"scope":[]},{"id":4,"scope":["src/lib.rs"]}]}"#);
    w.human("valk decisions auto off").ok();
    let why = w.human("valk decisions scope --propose").refused();
    assert!(why.contains("`valk decisions auto` is off"), "{why}");
    assert_eq!(w.asked(), "");
    w.human("valk decisions auto claude").ok();
    let said = w.human("valk decisions scope --propose").ok();
    assert!(
        said.starts_with("#2 Name tests by behavior: src/**\n#4 "),
        "{said}"
    );
    assert!(
        said.contains("2 scopes proposed, 1 holds everywhere; review them with"),
        "{said}"
    );
    let asked = w.asked();
    assert!(
        asked.contains("Name tests by behavior") && !asked.contains("Log errors"),
        "{asked}"
    );

    let list = w.human("valk decisions").ok();
    assert!(
        list.contains("Name tests by behavior (scope proposed: src/**)"),
        "{list}"
    );
    let one = w.human("valk decisions scope 2").ok();
    assert!(
        one.contains("  proposed: src/** (`valk decisions scope 2 --accept`"),
        "{one}"
    );
    let health = w.human("valk decisions health").ok();
    assert!(
        health.contains("  #2 has a scope proposed: src/** ("),
        "{health}"
    );
    assert!(health.contains("  2 wait on you: "), "{health}");
    assert_eq!(
        w.human("valk decisions scope 2 --accept").ok(),
        "#2 scope: src/**\n"
    );
    assert_eq!(
        w.human("valk decisions scope 4 --decline").ok(),
        "#4 scope: everywhere\n"
    );
    assert_eq!(w.human("valk decisions scope --propose").ok(), everywhere);
}

#[test]
fn what_you_keep_saying_is_mined_into_proposals() {
    let Some(w) = World::new("mine") else { return };
    let none = w.human("valk decisions mine").ok();
    assert_eq!(
        none,
        "Nothing said 3+ times in 2+ sessions (0 transcripts from the last 30 days).\n"
    );
    let chats = w.dir.join("claude/projects/p");
    std::fs::create_dir_all(&chats).unwrap();
    for (name, said) in [
        (
            "a",
            vec![
                "run the linter before you push",
                "always run the linter before you push",
            ],
        ),
        ("b", vec!["please run the linter before you push"]),
    ] {
        let lines: Vec<String> = said
            .iter()
            .map(|s| json!({"type":"user","cwd":w.repo,"message":{"content":s}}).to_string())
            .collect();
        std::fs::write(chats.join(format!("{name}.jsonl")), lines.join("\n") + "\n").unwrap();
    }
    let dry = w.human("valk decisions mine --dry-run").ok();
    assert!(dry.starts_with("3x in 2 sessions:\n  - "), "{dry}");
    assert_eq!(w.asked(), "", "a dry run asks no model");
    w.human("valk decisions auto off").ok();
    let why = w.human("valk decisions mine").refused();
    assert!(
        why.contains("so nothing goes to the model; --dry-run shows"),
        "{why}"
    );
    assert_eq!(w.asked(), "");
    assert_eq!(
        w.human("valk decisions auto").ok(),
        "off: corrections aren't read\n"
    );
    let all = w.human("valk decisions auto all").ok();
    assert!(
        all.starts_with("all: corrections in Claude and Codex sessions"),
        "{all}"
    );
    w.human("valk decisions auto sometimes").refused();

    w.answer(
        r#"{"decisions":[{"group":1,"kind":"constraint","title":"Lint before pushing","body":"Run it."},
           {"group":7,"title":"From no repeat"}]}"#,
    );
    let said = w.human("valk decisions mine").ok();
    assert!(
        said.starts_with("#1 proposed: Lint before pushing\nReview them with "),
        "{said}"
    );
    assert!(w.asked().contains("linter"), "{}", w.asked());
    let shown = w.human("valk decisions show 1").ok();
    assert!(
        shown.contains("You said this 3 times in 2 sessions, like “"),
        "{shown}"
    );
    // It's known now, so asking again proposes nothing.
    let again = w.human("valk decisions mine").ok();
    assert!(!again.contains("proposed: Lint"), "{again}");
    assert_eq!(w.human("valk decisions").ok().lines().count(), 1);
}

#[test]
fn learning_needs_a_claude_session() {
    let Some(w) = World::new("learn") else { return };
    let why = w.human("valk decisions learn").refused();
    assert!(why.contains("which session?"), "{why}");
    let why = w.human("valk decisions learn 9").refused();
    assert!(why.contains("no session 9"), "{why}");
    w.human("valk new -- sleep 60").ok();
    let why = w.human("valk decisions learn 1").refused();
    assert!(why.contains("isn't a Claude session"), "{why}");
}

#[test]
fn learning_reads_the_session_it_is_told() {
    let Some(w) = World::new("learn2") else {
        return;
    };
    w.human("valk decisions auto off").ok();
    let why = w.agent("valk decisions learn").refused();
    assert!(why.contains("nothing goes to the model"), "{why}");
    w.human("valk decisions auto claude").ok();
    let chat = w.dir.join("t.jsonl");
    let start = json!({"hook_event_name":"SessionStart","source":"startup","session_id":"c1","transcript_path":chat});
    std::fs::write(w.dir.join("start"), start.to_string()).unwrap();
    std::fs::write(&chat, "").unwrap();
    w.agent("valk hook claude < ../start").ok();
    let why = w.human("valk decisions learn 1").refused();
    assert!(why.contains("session 1 has done nothing yet"), "{why}");

    let lines = [
        json!({"type":"user","message":{"content":"cut the release"}}),
        json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"Bash","input":{"command":"make dist"}}]}}),
        json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a","content":"ok"}]}}),
    ];
    let lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    std::fs::write(&chat, lines.join("\n") + "\n").unwrap();
    w.answer(r#"{"decisions":[]}"#);
    let said = w.agent("valk decisions learn").ok();
    assert!(said.starts_with("No procedure to keep in helper"), "{said}");
    w.answer(r#"{"decisions":[{"title":"Cut a release","body":"1. make dist"}]}"#);
    let said = w.human("valk decisions learn 1 --about releases").ok();
    assert!(
        said.starts_with("#1 proposed: Cut a release\nReview it with "),
        "{said}"
    );
    assert!(
        w.asked().contains("make dist") && w.asked().contains("releases"),
        "{}",
        w.asked()
    );
    let said = w.human("valk decisions learn 1").ok();
    assert_eq!(said, "“Cut a release” is already known.\n");
}

/// Health and the review cards say when a rule isn't working, from what the
/// sessions since recorded.
#[test]
fn health_names_the_rules_that_dont_work() {
    let Some(w) = World::new("health") else {
        return;
    };
    w.human("printf 'template: ship\\nuntil: pr\\n' | valk decide 'Ship as a PR' - -k policy")
        .ok();
    w.human("valk decide 'Use pnpm' 'Never npm.' -k constraint")
        .ok();
    w.human(
        "printf 'template: merge-base\\non: conflicting\\n' | valk decide 'Merge main' - -k policy",
    )
    .ok();
    let health = w.human("valk decisions health").ok();
    assert!(
        health.contains("  3 active, 0 proposed, 0 rejected, 0 retired"),
        "{health}"
    );
    assert!(
        health.contains("  healthy: nothing waits on you\n"),
        "{health}"
    );
    let shown = w.human("valk decisions show 1").ok();
    assert!(
        shown.contains("\nIn effect in ") && !shown.contains("Overridden"),
        "{shown}"
    );
    let shown = w.human("valk decisions show 3").ok();
    assert!(
        shown.contains("active, it runs merge-base on a conflicting pull request's"),
        "{shown}"
    );

    let store = valkyrie_context::Store::new(w.dir.join("state/valkyrie/context"));
    let later = now() + 5;
    for n in 1..=4 {
        let record = valkyrie_context::outcome::Record {
            at: later,
            session: format!("s{n}"),
            policy: 1,
            scope: "project".into(),
            project: w.repo.display().to_string(),
            overridden: n < 4,
            how: "reply".into(),
            via: None,
            said: (n == 1).then(|| "no, leave it on the branch".into()),
            name: Some(format!("tab {n}")),
        };
        store.record_outcome(&w.repo, &record, later).unwrap();
    }
    store.record_proposal(&w.repo, 7, 2, later).unwrap();
    for n in ["x", "y"] {
        store
            .record_failures(&w.repo, &[(7, n)], Some(n), later)
            .unwrap();
    }
    let health = w.human("valk decisions health").ok();
    assert!(health.contains("  #1 is getting overridden: "), "{health}");
    assert!(health.contains("no, leave it on the branch"), "{health}");
    assert!(
        health
            .contains("  #2 isn't working: the failure it came from happened in 2 sessions since"),
        "{health}"
    );
    assert!(health.contains("  2 wait on you: "), "{health}");
    let shown = w.human("valk decisions show 1").ok();
    assert!(
        shown.contains("Overridden in 3 of the 4 sessions it kept going since it was accepted"),
        "{shown}"
    );
    assert!(
        shown.contains("What you did instead, newest first:\n  "),
        "{shown}"
    );
    let review = w.human("valk decisions review").ok();
    assert!(review.contains("  Needs a look (2)\n"), "{review}");
    assert!(
        review.contains("overridden in 3 of the 4 sessions it kept going since"),
        "{review}"
    );
    assert!(
        review.contains("the failure it came from happened in 2 sessions since"),
        "{review}"
    );
    // The agent hears the same from its tool.
    let rpc = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"project_health","arguments":{}}});
    std::fs::write(w.dir.join("rpc"), format!("{rpc}\n")).unwrap();
    let said = w.agent("valk mcp < ../rpc").ok();
    assert!(
        said.contains("#1 is getting overridden") && said.contains("#2 isn't working"),
        "{said}"
    );
}
