//! An agent asks the user to accept an item, a draft intent or a plan (backlog
//! #745), with the real binary and a real caller of each kind: only the agent asks,
//! and none of its ways round makes the accept (ADR-0007).
#![cfg(target_os = "linux")]

mod common;

use common::world::World;

fn status(w: &World, n: usize) -> String {
    let list = w.human("valk todo list --all --json").ok();
    let items: serde_json::Value = serde_json::from_str(&list).unwrap();
    let find = |i: &&serde_json::Value| i["number"] == n;
    let item = items.as_array().unwrap().iter().find(find).unwrap();
    item["status"].as_str().unwrap().to_owned()
}

#[test]
fn an_agent_asks_and_only_the_user_accepts() {
    let Some(w) = World::new("asks") else { return };
    w.human("valk todo add 'Mine'").ok();
    w.agent("valk todo add 'Sort orders'").ok();

    // It may take its own filing (ADR-0012), but not start another agent on it: trying
    // to start what isn't accepted asks for it.
    let why = w.agent("valk todo launch 2").refused();
    assert!(why.contains("the user is being asked"), "{why}");
    let asked = w.agent("valk todo ask 2").ok();
    assert!(asked.contains("Needs you"), "{asked}");
    let why = w.agent("valk todo ask 1").refused();
    assert!(why.contains("accepted already"), "{why}");
    let why = w.human("valk todo ask 2").refused();
    assert!(why.contains("accept it yourself"), "{why}");

    // Its own accept, and one from a process that left its tree.
    let why = w.agent("valk todo accept 2").refused();
    assert!(why.contains("for the user"), "{why}");
    let out = w.dir.join("left");
    let line = |to: &std::path::Path| {
        format!(
            "valk todo accept 2 > {0}.new 2>&1; mv {0}.new {0}",
            to.display()
        )
    };
    w.agent(&format!("(setsid sh -c '{}' &)", line(&out))).ok();
    w.until(&format!("cat {}", out.display()), "for the user");

    // One typed into the user's own shell with `valk send`.
    let shell = w.human("valk new --name mine -- sh").ok();
    let typed = w.dir.join("typed");
    std::fs::write(w.dir.join("say.sh"), line(&typed)).unwrap();
    let say = format!("sh {}/say.sh", w.dir.display());
    w.agent(&format!("valk send {} '{say}'", shell.trim())).ok();
    w.agent(&format!("valk send {} '\\r'", shell.trim())).ok();
    w.until(&format!("cat {}", typed.display()), "for the user");
    assert_eq!(status(&w, 2), "proposed");

    // A plan is asked about by its doc; other docs aren't accepted.
    w.agent("echo '# One step' | valk doc write 'The plan' -k plan -")
        .ok();
    w.agent("echo '# Seen' | valk doc write 'A note' -k note -")
        .ok();
    assert!(w.agent("valk doc ask 1").ok().contains("Needs you"));
    let why = w.agent("valk doc ask 2").refused();
    assert!(why.contains("only a plan"), "{why}");

    // The user's accept on the card is the answer too: it can go on.
    w.human("valk todo accept 2").ok();
    w.agent("valk todo take 2 --branch feat/sort").ok();
    assert_eq!(status(&w, 2), "open");
}
