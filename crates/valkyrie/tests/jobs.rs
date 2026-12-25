//! `valk jobs`: what each subcommand prints, what it refuses, and whose it is.
#![cfg(target_os = "linux")]

mod common;

use common::world::World;
use serde_json::Value;

/// A time none of these tests runs at: what fires is what they start.
const NEW_YEAR: &str = "'0 7 1 1 *'";

#[test]
fn a_command_job_from_add_to_rm() {
    let Some(w) = World::new("jobs") else { return };
    let none = "No jobs. Add one with `valk jobs add NAME --cron ...`.\n";
    assert_eq!(w.human("valk jobs").ok(), none);
    assert_eq!(w.human("valk jobs list --json").ok(), "[]\n");
    assert_eq!(w.human("valk jobs history").ok(), "No runs yet.\n");

    // It fails until `fixed` is there.
    w.program("backup", "echo backing up; test -e fixed\n");
    let said = w
        .human(&format!(
            "valk jobs add backup --cron {NEW_YEAR} -C src --quiet --reports inbox -- backup docs"
        ))
        .ok();
    let lines: Vec<&str> = said.lines().collect();
    assert!(lines[0].starts_with("backup  [0 7 1 1 *]  next "), "{said}");
    assert!(lines[0].ends_with("  quiet  reports to inbox"), "{said}");
    let folder = w.repo.join("src");
    assert_eq!(
        lines[1],
        format!("    backup docs  in {}", folder.display())
    );
    let again = format!("valk jobs add backup --cron {NEW_YEAR} -- backup");
    let why = w.human(&again).refused();
    assert!(why.contains("backup"), "{why}");

    let said = w.human("valk jobs run backup").ok();
    assert!(said.starts_with("backup started as session "), "{said}");
    let runs = w.until("valk jobs history backup", "failed: ");
    assert!(
        runs.starts_with("backup ") && runs.contains("(by hand, "),
        "{runs}"
    );
    let list = w.human("valk jobs list").ok();
    assert!(list.contains("\n    last: backup "), "{list}");

    std::fs::write(folder.join("fixed"), "").unwrap();
    let said = w.human("valk jobs retry backup").ok();
    assert!(said.starts_with("backup started as session "), "{said}");
    let runs = w.until("valk jobs history", ": ok");
    // Newest first.
    assert!(runs.lines().next().unwrap().contains("(retry, "), "{runs}");
    assert_eq!(runs.lines().count(), 2, "{runs}");
    let json: Value =
        serde_json::from_str(&w.human("valk jobs history backup --json").ok()).unwrap();
    assert_eq!(
        (&json[0]["ok"], &json[1]["ok"]),
        (&true.into(), &false.into())
    );
    w.human("valk jobs retry backup").refused();

    let said = w.human("valk jobs pause backup").ok();
    assert!(said.contains("[0 7 1 1 *]  paused  quiet"), "{said}");
    let said = w.human("valk jobs resume backup").ok();
    assert!(said.contains("[0 7 1 1 *]  next "), "{said}");

    let said = w
        .human(
            "valk jobs edit backup --cron '0 8 1 1 *' --no-quiet --reports auto -C . -- backup all",
        )
        .ok();
    assert!(said.starts_with("backup  [0 8 1 1 *]  next "), "{said}");
    assert!(
        !said.contains("quiet") && !said.contains("reports to"),
        "{said}"
    );
    assert!(
        said.contains(&format!("    backup all  in {}", w.repo.display())),
        "{said}"
    );
    let json: Value = serde_json::from_str(&w.human("valk jobs list --json").ok()).unwrap();
    assert_eq!(json[0]["job"]["cron"], "0 8 1 1 *", "{json}");
    // `~` is the user's home, which these tests don't have.
    let why = w.human("valk jobs edit backup --env '~/k'").refused();
    let key = common::no_home().join("k");
    assert!(why.contains(&key.display().to_string()), "{why}");
    let why = w.human("valk jobs edit backup --model haiku").refused();
    assert!(
        why.contains("a command job can't become an agent job"),
        "{why}"
    );

    assert_eq!(w.human("valk jobs rm backup").ok(), none);
    // Its runs stay.
    let runs = w.human("valk jobs history backup").ok();
    assert_eq!(runs.lines().count(), 2, "{runs}");
    for verb in ["rm", "pause", "resume", "run", "retry", "edit"] {
        let why = w.human(&format!("valk jobs {verb} backup")).refused();
        assert!(why.contains("backup"), "{verb}: {why}");
    }
}

#[test]
fn an_agent_job_keeps_what_an_edit_leaves_out() {
    let Some(w) = World::new("ajob") else { return };
    let add = format!(
        "valk jobs add mail --cron {NEW_YEAR} --agent claude --model haiku --fallback-model sonnet \
         --env inherit --prompt 'Read it' --permission plan --allow Read --allow Grep \
         --mcp-config m.json --push always --profile lean --timeout 2h"
    );
    let said = w.human(&add).ok();
    assert!(
        said.contains("    claude haiku (fallback sonnet) as "),
        "{said}"
    );
    let job = || -> Value {
        let list: Value = serde_json::from_str(&w.human("valk jobs list --json").ok()).unwrap();
        list[0]["job"].clone()
    };
    let was = job();
    let text = was.to_string();
    for kept in ["Read it", "plan", "Grep", "always", "lean", "7200"] {
        assert!(text.contains(kept), "no {kept} in {text}");
    }
    let config = w.repo.join("m.json").display().to_string();
    assert!(
        text.contains(&config),
        "a relative path is made absolute: {text}"
    );

    let said = w
        .human("valk jobs edit mail --model opus --fallback-model none")
        .ok();
    assert!(said.contains("    claude opus as "), "{said}");
    let now = job().to_string();
    assert_eq!(
        now,
        text.replace("haiku", "opus")
            .replace("\"fallback_model\":\"sonnet\",", "")
    );

    // An account's keys are for the user's eyes only.
    std::fs::write(w.dir.join("key"), "K=1\n").unwrap();
    w.human("chmod 644 ../key").ok();
    let why = w.human("valk jobs edit mail --env ../key").refused();
    assert!(why.contains("can be read by others"), "{why}");
    w.human("chmod 600 ../key").ok();
    let said = w
        .human(
            "valk jobs edit mail --prompt 'Sort it' --env ../key --permission \
             default --allow Bash --mcp-config /n.json --push never --profile none --timeout 90",
        )
        .ok();
    assert!(
        said.contains("    claude opus as ") && said.contains("key"),
        "{said}"
    );
    let now = job().to_string();
    for new in [
        "Sort it", "default", "Bash", "/n.json", "never", "none", "90",
    ] {
        assert!(now.contains(new), "no {new} in {now}");
    }
    for old in ["Read it", "Grep", "m.json", "always", "7200"] {
        assert!(!now.contains(old), "{old} still in {now}");
    }
    let why = w.human("valk jobs edit mail --agent codex").refused();
    assert!(why.contains("codex has no allowed-tools list"), "{why}");
    let why = w.human("valk jobs edit mail -- ls").refused();
    assert!(why.contains("an agent job can't take a command"), "{why}");
}

#[test]
fn a_job_that_lacks_something_is_refused_and_not_kept() {
    let Some(w) = World::new("njob") else { return };
    let agent = "--agent claude --model haiku";
    for (spec, why) in [
        ("-- ls".into(), "a job needs --cron"),
        (format!("--cron {NEW_YEAR}"), "give --agent"),
        (
            format!("--cron {NEW_YEAR} --agent claude"),
            "pins its --model",
        ),
        (format!("--cron {NEW_YEAR} {agent}"), "needs a --prompt"),
        (
            format!("--cron {NEW_YEAR} {agent} --prompt x"),
            "names its account",
        ),
        (
            format!("--cron {NEW_YEAR} --model haiku -- ls"),
            "are for agent jobs",
        ),
        ("--cron whenever -- ls".into(), "whenever"),
        (
            format!("--cron {NEW_YEAR} --timeout 0 -- ls"),
            "a timeout of 0",
        ),
        (
            format!("--cron {NEW_YEAR} --timeout 2d -- ls"),
            "like 90s, 30m or 2h",
        ),
        (
            format!("--cron {NEW_YEAR} --push maybe -- ls"),
            "one of always, failure, never",
        ),
        (
            format!("--cron {NEW_YEAR} --reports fax -- ls"),
            "chat, inbox or auto",
        ),
    ] {
        let said = w.human(&format!("valk jobs add x {spec}")).refused();
        assert!(said.contains(why), "{spec}: {said}");
    }
    assert_eq!(w.human("valk jobs list --json").ok(), "[]\n");
}

#[test]
fn an_agent_proposes_and_the_user_answers() {
    let Some(w) = World::new("pjob") else { return };
    assert_eq!(w.human("valk jobs proposals").ok(), "No job proposals.\n");
    // Adding is the user's.
    w.agent(&format!("valk jobs add nightly --cron {NEW_YEAR} -- make"))
        .refused();
    let said = w
        .agent(&format!(
            "valk jobs propose add nightly --cron {NEW_YEAR} -- make all"
        ))
        .ok();
    assert!(
        said.starts_with("#1 new job \"nightly\", from claude in helper\n"),
        "{said}"
    );
    assert!(said.contains("make all"), "{said}");
    assert!(
        said.ends_with("is scheduled only once they approve it.\n"),
        "{said}"
    );
    assert!(w.human("valk jobs").ok().starts_with("No jobs."));
    let list = w.human("valk jobs proposals").ok();
    assert!(list.starts_with("#1 new job \"nightly\""), "{list}");
    let json: Value = serde_json::from_str(&w.human("valk jobs proposals --json").ok()).unwrap();
    assert_eq!(json[0]["id"], 1);

    w.agent("valk jobs approve 1").refused();
    let said = w.human("valk jobs approve 1").ok();
    assert!(said.starts_with("nightly  [0 7 1 1 *]"), "{said}");
    assert_eq!(w.human("valk jobs proposals").ok(), "No job proposals.\n");

    // A change shows only what it changes.
    let said = w
        .agent("valk jobs propose edit nightly --cron '0 9 1 1 *'")
        .ok();
    assert!(said.contains("change to \"nightly\""), "{said}");
    assert!(
        said.contains("0 7 1 1 * -> 0 9 1 1 *") && !said.contains("make all"),
        "{said}"
    );
    w.human("valk jobs reject 2").ok();
    let list = w.human("valk jobs").ok();
    assert!(list.starts_with("nightly  [0 7 1 1 *]"), "{list}");
    w.human("valk jobs approve 2").refused();
    let why = w
        .agent("valk jobs propose edit gone --cron @daily")
        .refused();
    assert!(why.contains("no job named \"gone\""), "{why}");
}
