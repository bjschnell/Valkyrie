//! The backlog with the real binary (DESIGN §8.12): an item written down with a
//! screenshot starts an agent in a worktree of its own with a brief for its kind,
//! and shipping it takes the clean worktree and merged branch away again. An agent
//! takes accepted items with their branch and pull request, which the user then
//! ships in one go once merged.
#![cfg(target_os = "linux")]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_valk");
const PR: &str = "https://github.com/o/r/pull/7";

/// Kills the isolated daemon's whole session, whatever the test did.
struct Daemon {
    dir: PathBuf,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        common::stop_daemon(&self.dir);
    }
}

fn wait_for(path: &Path) -> String {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if let Ok(text) = std::fs::read_to_string(path)
            && text.ends_with('\n')
        {
            return text;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("{} never written", path.display());
}

#[test]
fn an_item_launches_in_its_own_worktree_and_ships_clean() {
    if Command::new("script").arg("--version").output().is_err() {
        eprintln!("skipped: needs util-linux script for a human's terminal");
        return;
    }
    let dir = std::env::temp_dir().join(format!("valkyrie-backlog-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("repo"), dir.join("out"));
    for d in [&bin, &repo, &out] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap()
    };
    assert!(git(&["init", "-q", "-b", "main"]).status.success());
    std::fs::write(repo.join("README"), "hi\n").unwrap();
    git(&["add", "."]);
    assert!(git(&["commit", "-qm", "one"]).status.success());
    let shot = dir.join("shot.png");
    std::fs::write(&shot, b"not really a png").unwrap();

    // A stand-in agent: where it ran and the brief it was given, then it's done.
    let o = |name: &str| out.join(name).display().to_string();
    let agent = bin.join("claude");
    std::fs::write(
        &agent,
        format!(
            "#!/bin/sh\nfor a; do last=$a; done\n\
             if [ \"$VALK_ITEM\" = 5 ]; then echo on5 > {l5}; exec sleep 60; fi\npwd > {p}\n\
             valk todo note 'fixed the off-by-one; check IME input' > {n}.tmp 2>&1; mv {n}.tmp {n}\n\
             valk todo note -i no-folder#1 'seen while on #1' > {x}.tmp 2>&1; mv {x}.tmp {x}\n\
             valk todo edit 1 -t 'Done already' > {e}.tmp 2>&1; mv {e}.tmp {e}\n\
             valk todo take 2 -b fix/3-clients --pr {pr} > {t}.tmp 2>&1; mv {t}.tmp {t}\n\
             valk todo take 3 -b fix/4-open > {t4}.tmp 2>&1; mv {t4}.tmp {t4}\n\
             valk todo take 3 -b fix/3-clients > {r4}.tmp 2>&1; mv {r4}.tmp {r4}\n\
             valk todo take 1 -b fix/3-clients > {r1}.tmp 2>&1; mv {r1}.tmp {r1}\n\
             valk todo note -i 2 'merged upstream' > {tn}.tmp 2>&1; mv {tn}.tmp {tn}\n\
             valk todo take 4 > {h5}.tmp 2>&1; mv {h5}.tmp {h5}\n\
             valk todo take 4 --steal > {s5}.tmp 2>&1; mv {s5}.tmp {s5}\n\
             valk todo add --take -k bug 'Found along the way' --branch fix/found > {af}.tmp 2>&1; mv {af}.tmp {af}\n\
             valk todo take 5 --pr {pr} > {afp}.tmp 2>&1; mv {afp}.tmp {afp}\n\
             valk todo note -i 5 'fixed the overflow too' > {afn}.tmp 2>&1; mv {afn}.tmp {afn}\n\
             valk todo add 'For later' > {al}.tmp 2>&1; mv {al}.tmp {al}\n\
             valk todo take 6 > {alt}.tmp 2>&1; mv {alt}.tmp {alt}\n\
             valk todo add 'Left for you' > {a8}.tmp 2>&1; mv {a8}.tmp {a8}\n\
             valk todo launch 1 > {al1}.tmp 2>&1; mv {al1}.tmp {al1}\n\
             valk todo ship 2 > {s}.tmp 2>&1; mv {s}.tmp {s}\n\
             valk todo ship --merged --yes > {sm}.tmp 2>&1; mv {sm}.tmp {sm}\n\
             printf '%s\\n' \"$last\" > {b}.tmp && mv {b}.tmp {b}\n",
            b = o("brief"),
            p = o("pwd"),
            n = o("note"),
            x = o("not-mine"),
            e = o("agent-edit"),
            t = o("take"),
            t4 = o("take4"),
            tn = o("take-note"),
            s = o("agent-ship"),
            sm = o("agent-ship-merged"),
            r4 = o("retake4"),
            r1 = o("retake1"),
            h5 = o("held5"),
            l5 = o("launched5"),
            af = o("add-take"),
            afp = o("add-take-pr"),
            afn = o("add-take-note"),
            al = o("add-later"),
            alt = o("take-later"),
            a8 = o("add-left"),
            al1 = o("agent-relaunch1"),
            s5 = o("agent-steal5"),
            pr = PR,
        ),
    )
    .unwrap();
    std::fs::set_permissions(&agent, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    // A human, as in context.rs: on a terminal of its own, outside every session.
    // `script` runs detached, so its output appears in `out/<name>` by a rename once
    // the command is done: printed line by line, a partial file can end in `\n` too.
    let human = |cmd: &str, name: &str| {
        let line = format!("{cmd} > {o}.tmp 2>&1; mv {o}.tmp {o}", o = o(name));
        let (line, _go) = common::after_setsid(&line);
        let status = common::outside_session("setsid")
            .args(["-f", "script", "-qec", &line, "/dev/null"])
            .current_dir(&repo)
            .env("PATH", &path)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("VALK_SOCKET", dir.join("run/v.sock"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "{cmd}");
    };

    human(
        &format!(
            "valk todo add -k bug -f {} 'Tab rename eats the last letter'",
            shot.display()
        ),
        "add",
    );
    assert_eq!(
        wait_for(&out.join("add")),
        "#1 Tab rename eats the last letter (repo)\n"
    );

    human("valk todo add --no-folder 'Someone else'", "add2");
    wait_for(&out.join("add2"));
    // Reworded and made a chore; the body, left out, stays.
    human(
        "valk todo edit no-folder#1 -t 'Someone else, renamed' -k chore -b 'the detail'",
        "edit",
    );
    assert_eq!(
        wait_for(&out.join("edit")),
        "no-folder#1 Someone else, renamed [p2 · chore] (no folder)\n"
    );
    human("valk todo edit no-folder#1 -k bug", "edit2");
    assert_eq!(
        wait_for(&out.join("edit2")),
        "no-folder#1 Someone else, renamed [p2 · bug] (no folder)\n"
    );
    human("valk todo show no-folder#1", "show2");
    assert!(
        wait_for(&out.join("show2")).contains("\nthe detail\n"),
        "the body is kept"
    );
    // Accepted items an agent will take on outside a launch.
    human("valk todo add 'Clients stay connected'", "add3");
    wait_for(&out.join("add3"));
    human("valk todo add 'Still open'", "add4");
    wait_for(&out.join("add4"));
    // Priority and what comes first decide what's next: #1 waits on #3.
    human("valk todo edit 1 -p p1 --after 3", "after");
    assert_eq!(
        wait_for(&out.join("after")),
        "#1 Tab rename eats the last letter [p1 after #3 · bug] (repo)\n"
    );
    human("valk todo edit 3 --after 1", "loop");
    assert!(
        wait_for(&out.join("loop")).contains("#1 already waits on #3"),
        "no loops"
    );
    human("valk todo next -C .", "next");
    assert_eq!(
        wait_for(&out.join("next")),
        "#2 Clients stay connected [p2 · feature] (repo)\n"
    );
    human("valk todo list -C .", "ordered");
    let ordered = wait_for(&out.join("ordered"));
    let at = |id: &str| ordered.find(id).unwrap_or(usize::MAX);
    assert!(at("#2 ") < at("#3 ") && at("#3 ") < at("#1 "), "{ordered}");
    assert!(ordered.contains("(after #3)"), "{ordered}");
    human("valk todo edit 1 -p p2 --not-after 3", "unafter");
    assert_eq!(
        wait_for(&out.join("unafter")),
        "#1 Tab rename eats the last letter [p2 · bug] (repo)\n"
    );
    human("valk todo take 2", "human-take");
    assert!(
        wait_for(&out.join("human-take")).contains("from inside a valk session"),
        "outside every session there's nothing to follow"
    );
    // One session at a time on an item: the user's own, here, holds #4.
    human("valk todo add 'Held elsewhere'", "add5");
    wait_for(&out.join("add5"));
    let in_session = |script: &str, name: &str| {
        let cmd = format!("valk new --name {name} -- sh -c '{script}; exec sleep 60'");
        human(&cmd, name);
        let id = wait_for(&out.join(name));
        assert!(id.trim().parse::<u32>().is_ok(), "{id}");
        id.trim().to_owned()
    };
    let holder = in_session(
        &format!(
            "valk todo take 4 > {o}.tmp 2>&1; mv {o}.tmp {o}",
            o = o("take5")
        ),
        "hold5",
    );
    assert!(wait_for(&out.join("take5")).contains("#4 Held elsewhere taken"));
    human("valk todo launch 1", "launch");
    let launched = wait_for(&out.join("launch"));
    assert!(launched.trim().parse::<u32>().is_ok(), "{launched}");
    let worktree = dir.join("repo-fix-1-tab-rename-eats-the-last");
    assert_eq!(
        wait_for(&out.join("pwd")).trim(),
        worktree.to_str().unwrap()
    );
    let brief = wait_for(&out.join("brief"));
    assert!(
        brief.starts_with("Fix this bug from my backlog."),
        "{brief}"
    );
    assert!(
        brief.contains("# Tab rename eats the last letter\n"),
        "{brief}"
    );
    let kept = dir.join("state/valkyrie/backlog/files/0001/1-shot.png");
    assert!(brief.contains(&format!("- {}", kept.display())), "{brief}");
    assert_eq!(std::fs::read(&kept).unwrap(), b"not really a png");

    // The stand-in has exited: the item waits on review.
    let start = Instant::now();
    let list = loop {
        let _ = std::fs::remove_file(out.join("list"));
        human("valk todo list", "list");
        let list = wait_for(&out.join("list"));
        if list.contains("to review") || start.elapsed() > Duration::from_secs(10) {
            break list;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    assert!(list.contains("#1") && list.contains("to review"), "{list}");
    // A pull request open waits on review, whatever its session does.
    let three = list.lines().find(|l| l.starts_with("#2 ")).unwrap_or("");
    assert!(three.contains("PR #7 open"), "{list}");

    // What the agent fixed along the way, filed and taken in one go: proposed, but
    // tracked like any taken item; and never launched before the user accepts it.
    assert_eq!(
        wait_for(&out.join("add-take")),
        "#5 Found along the way (repo), taken; proposed until the user accepts it\n"
    );
    assert!(
        wait_for(&out.join("add-take-pr"))
            .contains("#5 Found along the way taken (branch fix/found, PR")
    );
    assert!(wait_for(&out.join("add-take-note")).starts_with("noted on #5"));
    let six = list.lines().find(|l| l.starts_with("#5 ")).unwrap_or("");
    assert!(
        six.contains("PR #7 open") && six.ends_with(" (PR) (agent-filed)"),
        "{list}"
    );
    // One repository's items, named by any of its worktrees; or those with no folder.
    human(
        &format!("valk todo list -C {}", worktree.display()),
        "list-repo",
    );
    let ids = |list: &str| -> Vec<String> {
        list.lines()
            .filter_map(|l| l.split_whitespace().next().map(str::to_owned))
            .collect()
    };
    let in_repo = ids(&wait_for(&out.join("list-repo")));
    assert!(
        in_repo.contains(&"#1".into()) && !in_repo.contains(&"no-folder#1".into()),
        "{in_repo:?}"
    );
    human("valk todo list --no-folder", "list-none");
    assert_eq!(ids(&wait_for(&out.join("list-none"))), ["no-folder#1"]);
    human(
        &format!("valk todo list -C {}", dir.display()),
        "list-outside",
    );
    assert!(
        wait_for(&out.join("list-outside")).contains("is not in a git repository"),
        "a folder outside git names no repository"
    );
    // Its own find, filed plainly: it may take it once the user says go ahead
    // in that session, and then the card follows it.
    let later = wait_for(&out.join("add-later"));
    assert!(later.starts_with("#6 For later"), "{later}");
    // Filed while on #5 with no parent: how to make it a piece (backlog #570). The
    // bug filed before it is a find of its own.
    assert!(
        later.contains("part of #5? `valk todo edit 6 --parent 5`"),
        "{later}"
    );
    assert!(!wait_for(&out.join("add-take")).contains("part of"));
    let took = wait_for(&out.join("take-later"));
    assert!(took.contains("#6 For later taken"), "{took}");
    let seven = list.lines().find(|l| l.starts_with("#6 ")).unwrap_or("");
    assert!(seven.ends_with(" (agent-filed)"), "{list}");
    // Filed and not taken, it waits on the user like any proposal.
    assert!(wait_for(&out.join("add-left")).starts_with("#7 Left for you"));
    let eight = list.lines().find(|l| l.starts_with("#7 ")).unwrap_or("");
    assert!(
        eight.contains("proposed") && !eight.contains("agent-filed"),
        "{list}"
    );
    // An agent's own session counts: it can't put a second one on its item.
    let refused = wait_for(&out.join("agent-relaunch1"));
    assert!(
        refused.contains(&format!(
            "#1 is already being worked on in session {}",
            launched.trim()
        )) && refused.contains("you're already on it"),
        "{refused}"
    );
    human("valk todo launch 5", "launch6");
    let refused = wait_for(&out.join("launch6"));
    assert!(
        refused.contains("#5 is proposed; accept it first"),
        "{refused}"
    );

    // The agent's handoff landed on its own item.
    assert_eq!(
        wait_for(&out.join("note")),
        "noted on #1 Tab rename eats the last letter\n"
    );
    let edited = wait_for(&out.join("agent-edit"));
    assert!(edited.contains("is for the user"), "{edited}");
    // Its note on an item it isn't on lands too, as an aside that says where
    // it came from and stays out of that item's brief (backlog #153).
    let aside = wait_for(&out.join("not-mine"));
    assert!(
        aside.starts_with("noted on no-folder#1 Someone else"),
        "{aside}"
    );
    human("valk todo show no-folder#1", "show2-aside");
    let show2 = wait_for(&out.join("show2-aside"));
    assert!(
        show2.contains("note from claude (while on #1):\nseen while on #1"),
        "{show2}"
    );
    human("valk todo show 1", "show");
    let show = wait_for(&out.join("show"));
    assert!(
        show.contains("fix/1-tab-rename-eats-the-last: 0 commits"),
        "{show}"
    );
    assert!(
        show.contains("note from claude:\nfixed the off-by-one; check IME input"),
        "{show}"
    );

    // The agent took #2 and #3 with their branches, and may note them, but
    // shipping stays the user's.
    assert_eq!(
        wait_for(&out.join("take")),
        format!("#2 Clients stay connected taken (branch fix/3-clients, PR {PR})\n")
    );
    assert!(wait_for(&out.join("take4")).contains("taken (branch fix/4-open)"));
    assert!(wait_for(&out.join("take-note")).starts_with("noted on #2"));
    let refused = wait_for(&out.join("agent-ship"));
    assert!(refused.contains("is for the user"), "{refused}");
    let refused = wait_for(&out.join("agent-ship-merged"));
    assert!(refused.contains("is for the user"), "{refused}");
    // Nor may it point an item at another branch, which ship merged would judge.
    let refused = wait_for(&out.join("retake4"));
    assert!(refused.contains("only the user changes that"), "{refused}");
    let refused = wait_for(&out.join("retake1"));
    assert!(refused.contains("its launch's branch"), "{refused}");
    // Nor take #4 from the session on it, which only the user may.
    let refused = wait_for(&out.join("held5"));
    assert!(
        refused.contains(&format!(
            "#4 is already being worked on in session {holder} (sh, \"hold5\"); leave it to that session"
        )) && !refused.contains("--steal"),
        "{refused}"
    );
    let refused = wait_for(&out.join("agent-steal5"));
    assert!(refused.contains("is for the user"), "{refused}");
    // The user, in another session, is refused too, then hands it over with --steal.
    let take = |name: &str, steal: &str| {
        format!(
            "valk todo take 4{steal} > {o}.tmp 2>&1; mv {o}.tmp {o}",
            o = o(name)
        )
    };
    let stealer = in_session(
        &format!(
            "{}; {}",
            take("take5-again", ""),
            take("steal5", " --steal")
        ),
        "steal5-tab",
    );
    let refused = wait_for(&out.join("take5-again"));
    assert!(
        refused.contains("stop it first or take it with --steal"),
        "{refused}"
    );
    assert!(wait_for(&out.join("steal5")).contains("#4 Held elsewhere taken"));
    // Another session can't take an agent's find before the user accepts it.
    in_session(
        &format!(
            "valk todo take 7 > {o}.tmp 2>&1; mv {o}.tmp {o}",
            o = o("take8-other")
        ),
        "take8-tab",
    );
    let refused = wait_for(&out.join("take8-other"));
    assert!(
        refused.contains("#7 is proposed; accept it first"),
        "{refused}"
    );
    human("valk todo list --json", "list-json");
    let items: serde_json::Value = serde_json::from_str(&wait_for(&out.join("list-json"))).unwrap();
    let five = items
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == 5)
        .unwrap();
    assert_eq!(
        five["sessions"],
        serde_json::json!([stealer.parse::<u32>().unwrap()])
    );
    // A take never locks the user out: their launch hands it over, and the old
    // session keeps running. One launched on it does hold it.
    human("valk todo launch 4", "launch5");
    let on5 = wait_for(&out.join("launch5")).trim().to_owned();
    assert_eq!(wait_for(&out.join("launched5")), "on5\n");
    human("valk todo list --json", "list-json2");
    let items: serde_json::Value =
        serde_json::from_str(&wait_for(&out.join("list-json2"))).unwrap();
    let five = items
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == 5)
        .unwrap();
    assert_eq!(
        five["sessions"],
        serde_json::json!([on5.parse::<u32>().unwrap()])
    );
    human("valk ls", "ls");
    assert!(
        wait_for(&out.join("ls")).contains("steal5-tab"),
        "still running"
    );
    human("valk todo launch 4", "relaunch5");
    let refused = wait_for(&out.join("relaunch5"));
    assert!(
        refused.contains(&format!("#4 is already being worked on in session {on5}"))
            && refused.contains("attach to it, or stop it first"),
        "{refused}"
    );

    // Back to the backlog: the launched session is stopped and forgotten, the
    // branch and worktree stay for the next launch, and the lane reads backlog.
    human("valk todo return 4", "return5");
    let said = wait_for(&out.join("return5"));
    assert!(
        said.contains("#4 Held elsewhere: back in the backlog"),
        "{said}"
    );
    human("valk ls", "ls-after-return");
    let ls = wait_for(&out.join("ls-after-return"));
    assert!(
        !ls.lines()
            .any(|l| l.split_whitespace().next() == Some(on5.as_str())),
        "its session is gone: {ls}"
    );
    human("valk todo list --json", "list-json3");
    let items: serde_json::Value =
        serde_json::from_str(&wait_for(&out.join("list-json3"))).unwrap();
    let five = items
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == 5)
        .unwrap();
    assert!(five["sessions"].is_null() || five["sessions"] == serde_json::json!([]));
    assert!(five["checkout"].is_string(), "worktree kept: {five}");
    assert_eq!(five["status"], "open");
    human("valk todo return 4", "return5-again");
    let refused = wait_for(&out.join("return5-again"));
    assert!(refused.contains("#4 isn't started"), "{refused}");
    // One with a pull request is in review, not unstarted.
    human("valk todo return 2", "return3");
    let refused = wait_for(&out.join("return3"));
    assert!(refused.contains("#2 has a pull request"), "{refused}");

    human("valk todo show 2", "show3");
    let show = wait_for(&out.join("show3"));
    assert!(show.contains(&format!("\npr: {PR}\n")), "{show}");
    assert!(
        show.contains("\nbranch: fix/3-clients\n"),
        "no checkout: {show}"
    );
    // Shown, but marked: a take's note never goes into a brief.
    assert!(
        show.contains("note from claude (from a take):\nmerged upstream"),
        "{show}"
    );

    // #2's branch is merged; #3's has work that isn't; #1's worktree has nothing
    // of its own yet.
    for args in [
        &["checkout", "-q", "-b", "fix/3-clients"][..],
        &["commit", "-q", "--allow-empty", "-m", "keep clients"],
        &["checkout", "-q", "-b", "fix/4-open", "main"],
        &["commit", "-q", "--allow-empty", "-m", "wip"],
        &["checkout", "-q", "main"],
        &["merge", "-q", "--ff-only", "fix/3-clients"],
        &["checkout", "-q", "-b", "fix/found"],
        &["commit", "-q", "--allow-empty", "-m", "found it"],
        &["checkout", "-q", "main"],
        &["merge", "-q", "--ff-only", "fix/found"],
    ] {
        let done = git(args);
        assert!(done.status.success(), "{args:?}: {done:?}");
    }
    // First only what would ship; --yes ships it.
    let repo_at = std::fs::canonicalize(&repo).unwrap();
    human("valk todo ship --merged", "would-ship");
    let would = wait_for(&out.join("would-ship"));
    assert!(
        would.contains(&format!(
            "#2 Clients stay connected: would ship fix/3-clients (set by a take), merged into main at {}\n",
            repo_at.display()
        )),
        "{would}"
    );
    // Shipping the agent's own item is the user's confirm, and its acceptance.
    assert!(
        would.contains(&format!(
            "#5 Found along the way: would ship fix/found (agent-filed, not yet accepted), merged into main at {}\n",
            repo_at.display()
        )),
        "{would}"
    );
    assert!(
        would.contains("2 may ship: `valk todo ship --merged --yes`"),
        "{would}"
    );
    human("valk todo show 2", "still-open");
    assert!(wait_for(&out.join("still-open")).contains(" · open · "));
    human("valk todo ship --merged --yes", "ship-merged");
    let merged = wait_for(&out.join("ship-merged"));
    assert!(
        merged.contains(&format!(
            "#2 Clients stay connected: shipped fix/3-clients (set by a take), merged into main at {}\n",
            repo_at.display()
        )),
        "{merged}"
    );
    assert!(
        merged
            .contains("#5 Found along the way: shipped fix/found (agent-filed, not yet accepted)"),
        "{merged}"
    );
    assert!(
        merged.contains("#3 Still open: kept, not merged\n"),
        "{merged}"
    );
    assert!(
        merged.contains("#1 Tab rename eats the last letter: kept, no commits of its own\n"),
        "{merged}"
    );
    human("valk todo list --all", "list-all");
    let list = wait_for(&out.join("list-all"));
    let line = |id: &str| list.lines().find(|l| l.starts_with(id)).unwrap_or("");
    assert!(line("#2 ").contains("shipped"), "{list}");
    assert!(line("#2 ").ends_with(" (PR)"), "{list}");
    assert!(
        line("#5 ").contains("shipped") && !line("#5 ").contains("agent-filed"),
        "{list}"
    );
    assert!(!line("#3 ").contains("shipped"), "{list}");
    assert!(worktree.exists(), "#1 stays as it was");

    human("valk todo ship 1", "ship");
    let ship = wait_for(&out.join("ship"));
    assert!(ship.contains("shipped"), "{ship}");
    assert!(
        ship.contains("and branch fix/1-tab-rename-eats-the-last"),
        "{ship}"
    );
    assert!(!worktree.exists());
    let branches = String::from_utf8(git(&["branch", "--list"]).stdout).unwrap();
    assert!(!branches.contains("fix/1"), "{branches}");
    drop(daemon);
}

/// A claude session started outside the backlog, adopted by the user: an item
/// titled by its prompt, on its branch, with its card following it; its agent is
/// told once on its next prompt, and notes it with no `VALK_ITEM`. An agent can't
/// adopt, a shell has no lane to follow, and a session goes on one item only.
#[test]
fn the_user_adopts_an_ad_hoc_session_into_the_backlog() {
    if Command::new("script").arg("--version").output().is_err() {
        eprintln!("skipped: needs util-linux script for a human's terminal");
        return;
    }
    let dir = std::env::temp_dir().join(format!("valkyrie-adopt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("repo"), dir.join("out"));
    for d in [&bin, &repo, &out] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap()
    };
    assert!(git(&["init", "-q", "-b", "main"]).status.success());
    std::fs::write(repo.join("README"), "hi\n").unwrap();
    git(&["add", "."]);
    assert!(git(&["commit", "-qm", "one"]).status.success());
    assert!(git(&["checkout", "-qb", "fix/login-loop"]).status.success());

    let o = |name: &str| out.join(name).display().to_string();
    let repo_s = repo.display().to_string();
    // printf, not echo: dash's echo (Ubuntu's /bin/sh) turns the payload's escaped
    // `\n` into a real line break, and the JSON no longer parses.
    let hook =
        |payload: serde_json::Value| format!("printf '%s\\n' '{payload}' | valk hook claude\n");
    let ask = |name: &str| {
        let payload =
            serde_json::json!({"hook_event_name":"UserPromptSubmit","prompt":"go on","cwd":repo_s});
        format!(
            "printf '%s\\n' '{payload}' | valk context-hook claude > {o}.tmp; mv {o}.tmp {o}\n",
            o = o(name)
        )
    };
    // The stand-in: asked something, it tries to adopt itself, then waits for the
    // user to adopt it, hears about it, and notes and shows its item by no id.
    let agent = bin.join("claude");
    std::fs::write(
        &agent,
        format!(
            "#!/bin/sh\n{start}{prompt}\
             valk todo adopt $VALK_SESSION > {sa}.tmp 2>&1; mv {sa}.tmp {sa}\n\
             while [ ! -e {adopted} ]; do sleep 0.1; done\n\
             {told}{again}\
             valk todo note 'adopted and noted' > {n}.tmp 2>&1; mv {n}.tmp {n}\n\
             valk todo show > {s}.tmp 2>&1; mv {s}.tmp {s}\n\
             exec sleep 60\n",
            start = hook(
                serde_json::json!({"hook_event_name":"SessionStart","source":"startup","cwd":repo_s})
            ),
            prompt = hook(
                serde_json::json!({"hook_event_name":"UserPromptSubmit","prompt":"fix the login redirect loop\nand more","cwd":repo_s})
            ),
            sa = o("self-adopt"),
            adopted = o("adopted"),
            told = ask("told"),
            again = ask("told-again"),
            n = o("note"),
            s = o("show"),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&agent, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let human = |cmd: &str, name: &str| {
        let line = format!("{cmd} > {o}.tmp 2>&1; mv {o}.tmp {o}", o = o(name));
        let (line, _go) = common::after_setsid(&line);
        let status = common::outside_session("setsid")
            .args(["-f", "script", "-qec", &line, "/dev/null"])
            .current_dir(&repo)
            .env("PATH", &path)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("VALK_SOCKET", dir.join("run/v.sock"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "{cmd}");
    };
    let new = |cmd: &str, name: &str| {
        human(&format!("valk new --cwd {repo_s} -- {cmd}"), name);
        let id = wait_for(&out.join(name));
        assert!(id.trim().parse::<u32>().is_ok(), "{id}");
        id.trim().to_owned()
    };

    let shell = new("sh -c 'exec sleep 60'", "shell");
    human(&format!("valk todo adopt {shell}"), "adopt-shell");
    assert!(
        wait_for(&out.join("adopt-shell")).contains("isn't running claude, codex, pi or copilot"),
        "a shell has no lane to follow"
    );
    let session = new(&agent.display().to_string(), "agent");
    assert!(
        wait_for(&out.join("self-adopt")).contains("is for the user, not claude"),
        "an agent can't adopt"
    );
    // Its prompt reaches the daemon by a hook, which doesn't wait for the daemon
    // to read it: adopt once the session's event log has it, which the daemon
    // writes as it takes the prompt in. Retrying the adopt for a fixed while
    // gave up on a loaded CI runner (backlog #257).
    let prompt_in = || {
        std::fs::read_dir(dir.join("state/valkyrie/sessions"))
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .ends_with(&format!("-{session}.events.jsonl"))
            })
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .any(|log| {
                log.lines()
                    .any(|l| l.contains(r#""k":"hook""#) && l.contains("UserPromptSubmit"))
            })
    };
    let start = Instant::now();
    while !prompt_in() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "the daemon never took in session {session}'s prompt"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    human(&format!("valk todo adopt {session} -k bug"), "adopt");
    assert_eq!(
        wait_for(&out.join("adopt")),
        format!(
            "#1 fix the login redirect loop (repo, branch fix/login-loop): session {session} is on it\n"
        )
    );
    human(&format!("valk todo adopt {session}"), "adopt-again");
    assert!(
        wait_for(&out.join("adopt-again")).contains("is already on #1"),
        "one item per session"
    );
    std::fs::write(out.join("adopted"), "").unwrap();

    let told = wait_for(&out.join("told"));
    assert!(told.contains("as item #1"), "{told}");
    assert!(told.contains("valk todo note"), "{told}");
    let again = std::fs::read_to_string(out.join("told-again")).unwrap_or_default();
    assert!(!again.contains("as item #1"), "told once: {again}");
    assert_eq!(
        wait_for(&out.join("note")),
        "noted on #1 fix the login redirect loop\n"
    );
    let show = wait_for(&out.join("show"));
    assert!(
        show.starts_with("#1 fix the login redirect loop [p2 · bug · open · by human]"),
        "{show}"
    );
    assert!(show.contains("branch: fix/login-loop\n"), "{show}");
    assert!(show.contains("adopted and noted"), "{show}");

    human("valk todo list", "list");
    let list = wait_for(&out.join("list"));
    assert!(
        list.contains("#1") && !list.contains("backlog"),
        "the card follows the session: {list}"
    );

    // Pi's hooks report its turns as Claude's do, so its lane can follow it too
    // (backlog #459). The agent is read from the program's name.
    let pi = bin.join("pi");
    std::fs::write(&pi, "#!/bin/sh\nexec sleep 60\n").unwrap();
    std::fs::set_permissions(&pi, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let pi_session = new(&pi.display().to_string(), "pi");
    human(
        &format!("valk todo adopt {pi_session} -t 'tidy the pi lane'"),
        "adopt-pi",
    );
    let adopted = wait_for(&out.join("adopt-pi"));
    assert!(
        adopted.contains("#2 tidy the pi lane")
            && adopted.contains(&format!("session {pi_session} is on it")),
        "{adopted}"
    );
    drop(daemon);
}

/// An agent drops or rewords only the items it filed itself (ADR-0018): the user's
/// accepted items and another agent's proposals are theirs, not its.
#[test]
fn agents_drop_and_reword_only_their_own_items() {
    if Command::new("script").arg("--version").output().is_err() {
        eprintln!("skipped: needs util-linux script for a human's terminal");
        return;
    }
    let dir = std::env::temp_dir().join(format!("valkyrie-own-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("repo"), dir.join("out"));
    for d in [&bin, &repo, &out] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();
    let o = |name: &str| out.join(name).display().to_string();
    let run =
        |cmd: &str, name: &str| format!("{cmd} > {o}.tmp 2>&1; mv {o}.tmp {o}\n", o = o(name));
    // Two stand-in agents: `a` files #2 and #3 and manages its own; `b` goes after
    // the user's #1 and a's #2. Both are `claude`, so each has a folder of its own.
    let stand_in = |who: &str, script: String| {
        let at = bin.join(who);
        std::fs::create_dir_all(&at).unwrap();
        let agent = at.join("claude");
        std::fs::write(&agent, format!("#!/bin/sh\n{script}exec sleep 60\n")).unwrap();
        std::fs::set_permissions(&agent, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        agent.display().to_string()
    };
    let a = stand_in(
        "a",
        [
            run("valk todo add 'From a'", "a-add2"),
            run("valk todo edit 2 -t 'From a, reworded'", "a-edit2"),
            run("valk todo add 'Also from a'", "a-add3"),
            run("valk todo drop 3", "a-drop3"),
        ]
        .concat(),
    );
    let b = stand_in(
        "b",
        [
            run("valk todo drop 1", "b-drop1"),
            run("valk todo edit 2 -t 'Hijacked'", "b-edit2"),
            run("valk todo drop 2", "b-drop2"),
        ]
        .concat(),
    );
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let human = |cmd: &str, name: &str| {
        let line = run(cmd, name);
        let (line, _go) = common::after_setsid(line.trim_end());
        let status = common::outside_session("setsid")
            .args(["-f", "script", "-qec", &line, "/dev/null"])
            .current_dir(&repo)
            .env("PATH", &path)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("VALK_SOCKET", dir.join("run/v.sock"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "{cmd}");
    };
    let new = |cmd: &str, name: &str| {
        human(&format!("valk new --cwd {} -- {cmd}", repo.display()), name);
        let id = wait_for(&out.join(name));
        assert!(id.trim().parse::<u32>().is_ok(), "{id}");
    };

    human("valk todo add --no-folder 'The user’s'", "add1");
    assert!(wait_for(&out.join("add1")).starts_with("#1 "));
    new(&a, "agent-a");
    assert!(wait_for(&out.join("a-add2")).starts_with("#2 From a"));
    assert!(
        wait_for(&out.join("a-edit2")).starts_with("#2 From a, reworded"),
        "its own proposal is its to reword"
    );
    assert!(wait_for(&out.join("a-add3")).starts_with("#3 Also from a"));
    let dropped = wait_for(&out.join("a-drop3"));
    assert!(dropped.contains("#3 Also from a: dropped"), "{dropped}");

    new(&b, "agent-b");
    for name in ["b-drop1", "b-edit2", "b-drop2"] {
        let said = wait_for(&out.join(name));
        assert!(
            said.contains("is for the user, not claude"),
            "{name}: {said}"
        );
    }
    human("valk todo show 1", "show1");
    let show = wait_for(&out.join("show1"));
    assert!(show.contains("· open ·"), "{show}");
    human("valk todo show 2", "show2");
    let show = wait_for(&out.join("show2"));
    assert!(
        show.starts_with("#2 From a, reworded") && show.contains("· proposed ·"),
        "{show}"
    );
    // The user still may.
    human("valk todo drop 1", "drop1");
    assert!(wait_for(&out.join("drop1")).contains("#1 The user’s: dropped"));
    drop(daemon);
}

/// Backlog #731: an agent's intent is a draft whatever it asks for, another agent is
/// told it waits and not what it says, and it's in no brief until the user accepts it.
#[test]
fn an_agents_intent_reaches_no_brief_until_the_user_accepts_it() {
    if Command::new("script").arg("--version").output().is_err() {
        eprintln!("skipped: needs util-linux script for a human's terminal");
        return;
    }
    let dir = std::env::temp_dir().join(format!("valkyrie-intent-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("repo"), dir.join("out"));
    for d in [&bin, &repo, &out] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();
    let git = Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(git.success());
    let run = |cmd: &str, name: &str| {
        let o = out.join(name).display().to_string();
        format!("{cmd} > {o}.tmp 2>&1; mv {o}.tmp {o}\n")
    };
    let agent = |who: &str, script: String| {
        let at = bin.join(who);
        std::fs::create_dir_all(&at).unwrap();
        let file = at.join("claude");
        std::fs::write(&file, format!("#!/bin/sh\n{script}exec sleep 60\n")).unwrap();
        std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        file.display().to_string()
    };
    let author = agent(
        "author",
        [
            run(
                "valk todo intent 1 --set 'Why: SECRET\nDone when:\n- it opens'",
                "a-set",
            ),
            run("valk todo intent 1", "a-read"),
            run("yes | valk todo intent 1 --accept", "a-accept"),
        ]
        .concat(),
    );
    let other = agent(
        "other",
        [
            run("valk todo show 1", "b-show"),
            run("valk todo list --json", "b-list"),
            run("valk todo note -i 1 found", "b-note"),
            run("yes | valk todo intent 1 --discard", "b-discard"),
        ]
        .concat(),
    );
    // Started by a launch: it keeps the brief it was given.
    std::fs::write(
        bin.join("claude"),
        format!(
            "#!/bin/sh\nfor a; do :; done\nprintf '%s\\n' \"$a\" > {o}/brief.tmp; mv {o}/brief.tmp {o}/brief\nexec sleep 60\n",
            o = out.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        bin.join("claude"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let human = |cmd: &str, name: &str| {
        let line = run(cmd, name);
        let (line, go) = common::after_setsid(line.trim_end());
        let status = common::outside_session("setsid")
            .args(["-f", "script", "-qec", &line, "/dev/null"])
            .current_dir(&repo)
            .env("PATH", &path)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("VALK_SOCKET", dir.join("run/v.sock"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "{cmd}");
        drop(go);
        wait_for(&out.join(name))
    };
    let read = |name: &str| wait_for(&out.join(name));

    assert!(human("valk todo add 'Tabs'", "add").starts_with("#1 "));
    human(
        &format!("valk new --cwd {} -- {author}", repo.display()),
        "new-a",
    );
    assert!(
        read("a-set").contains("draft intent saved"),
        "{}",
        read("a-set")
    );
    assert!(read("a-read").contains("SECRET"), "its own words");
    assert!(read("a-accept").contains("is for the user, not claude"));

    human(
        &format!("valk new --cwd {} -- {other}", repo.display()),
        "new-b",
    );
    assert!(read("b-discard").contains("is for the user, not claude"));
    for name in ["b-show", "b-list", "b-note"] {
        assert!(!read(name).contains("SECRET"), "{name}: {}", read(name));
    }
    assert!(read("b-show").contains("draft intent by claude, not accepted yet"));

    let launched = human("valk todo launch 1 --no-worktree", "launch1");
    assert!(
        launched.contains("its draft intent isn't accepted"),
        "{launched}"
    );
    let brief = read("brief");
    assert!(
        !brief.contains("SECRET") && !brief.contains("intent"),
        "{brief}"
    );

    let took = human("echo y | valk todo intent 1 --accept", "accept");
    assert!(
        took.contains("SECRET") && took.contains("intent accepted"),
        "{took}"
    );
    human("valk todo return 1", "return");
    std::fs::remove_file(out.join("brief")).unwrap();
    human("valk todo launch 1 --no-worktree", "launch2");
    let brief = read("brief");
    assert!(
        brief.contains("Why:\nSECRET\n\nDone when:\n- it opens\n"),
        "{brief}"
    );

    // The user's own is accepted as it's saved, and reads back as it was written.
    let mine = human(
        "{ valk todo intent 1 --set 'Why: mine'; valk todo intent 1; }",
        "mine",
    );
    assert!(
        mine.contains("intent saved") && mine.contains("Why:\nmine\n"),
        "{mine}"
    );

    // Backlog #746: what an agent changes of that is the lines, and it waits.
    human(
        "valk todo intent 1 --add 'it opens' --add 'it prints'",
        "own",
    );
    let builder = agent(
        "builder",
        [
            run("valk todo take 1", "c-take"),
            run("valk todo intent 1 --set 'Why: all new'", "c-set"),
            run("valk todo intent 1 --add 'it OPENS'", "c-same"),
            run(
                "valk todo intent 1 --add 'it exports' --reword 'it prints' 'it prints on A4'",
                "c-change",
            ),
        ]
        .concat(),
    );
    human("valk todo return 1", "return2");
    human(
        &format!("valk new --cwd {} -- {builder}", repo.display()),
        "new-c",
    );
    let refused = read("c-set");
    assert!(
        refused.contains("propose the lines that change"),
        "{refused}"
    );
    assert!(read("c-same").contains("already"), "{}", read("c-same"));
    let change =
        "~ it prints on A4\n  was: it prints\n+ it exports\n(1 other check stays as it is)";
    let said = read("c-change");
    assert!(said.contains(change), "{said}");
    let waits = human("valk todo intent 1", "waits");
    assert!(
        waits.contains("Done when:\n- it opens\n- it prints\n") && waits.contains(change),
        "{waits}"
    );
    let took = human("echo y | valk todo intent 1 --accept", "accept2");
    assert!(took.contains("intent change accepted"), "{took}");
    let now = human("valk todo intent 1", "now");
    assert_eq!(
        now.replace('\r', ""),
        "Why:\nmine\n\nDone when:\n- it opens\n- it prints on A4\n- it exports\n"
    );

    // Backlog #747: shipped, whether it's what was meant is the user's to say.
    human("valk todo ship 1", "ship");
    let asked = human("valk todo show 1", "asked");
    assert!(asked.contains("is this what you meant?"), "{asked}");
    let guess = agent("guess", run("valk todo meant 1 yes", "d-yes"));
    human(
        &format!("valk new --cwd {} -- {guess}", repo.display()),
        "new-d",
    );
    let refused = read("d-yes");
    assert!(refused.contains("is for the user, not claude"), "{refused}");
    let no = human("valk todo meant 1 no 'it prints sideways'", "no");
    assert!(no.contains("filed as #2 it prints sideways"), "{no}");
    let filed = human("valk todo show 2", "filed");
    assert!(
        filed.contains("filed because #1 wasn't what you meant"),
        "{filed}"
    );
    drop(daemon);
}

/// Backlog #411: a session that makes its own worktree for the item it takes
/// (a piece started while its PR waits on review) records it with `--checkout`,
/// and shipping the item takes that worktree away as it does a launch's. Only a
/// worktree of the item's repository on its branch is taken that way.
#[test]
fn shipping_takes_away_the_worktree_a_take_recorded() {
    if Command::new("script").arg("--version").output().is_err() {
        eprintln!("skipped: needs util-linux script for a human's terminal");
        return;
    }
    let dir = std::env::temp_dir().join(format!("valkyrie-take-wt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("repo"), dir.join("out"));
    for d in [&bin, &repo, &out] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap()
    };
    assert!(git(&["init", "-q", "-b", "main"]).status.success());
    std::fs::write(repo.join("README"), "hi\n").unwrap();
    git(&["add", "."]);
    assert!(git(&["commit", "-qm", "one"]).status.success());
    // Another worktree of the repository, on another branch.
    let elsewhere = dir.join("repo-elsewhere");
    let added = git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "fix/else",
        elsewhere.to_str().unwrap(),
    ]);
    assert!(added.status.success() && elsewhere.is_dir());

    let o = |name: &str| out.join(name).display().to_string();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let human = |cmd: &str, name: &str| {
        let line = format!("{cmd} > {o}.tmp 2>&1; mv {o}.tmp {o}", o = o(name));
        let (line, _go) = common::after_setsid(&line);
        let status = common::outside_session("setsid")
            .args(["-f", "script", "-qec", &line, "/dev/null"])
            .current_dir(&repo)
            .env("PATH", &path)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("VALK_SOCKET", dir.join("run/v.sock"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "{cmd}");
    };
    human("valk todo add 'Next piece'", "add");
    wait_for(&out.join("add"));

    // A session in the main checkout, as one whose PR waits on review sits in its
    // own: it makes a worktree beside it and takes the item there.
    let run =
        |cmd: &str, name: &str| format!("{cmd} > {o}.tmp 2>&1; mv {o}.tmp {o}; ", o = o(name));
    let script = [
        run("valk todo take 1 -b feat/1-next --checkout .", "main"),
        run(
            "valk todo take 1 -b feat/1-next --checkout ../repo-elsewhere",
            "other-branch",
        ),
        run(
            "git worktree add -q -b feat/1-next ../repo-1 && echo ok",
            "worktree",
        ),
        run(
            "valk todo take 1 -b feat/1-next --checkout ../repo-1",
            "take",
        ),
    ]
    .concat();
    human(
        &format!("valk new --name taker -- sh -c '{script}exec sleep 60'"),
        "taker",
    );
    assert!(wait_for(&out.join("taker")).trim().parse::<u32>().is_ok());
    let main = wait_for(&out.join("main"));
    assert!(main.contains("is the main checkout"), "{main}");
    let other = wait_for(&out.join("other-branch"));
    assert!(
        other.contains("is on fix/else, not the item's branch feat/1-next"),
        "{other}"
    );
    assert_eq!(wait_for(&out.join("worktree")), "ok\n");
    let worktree = std::fs::canonicalize(dir.join("repo-1")).unwrap();
    assert_eq!(
        wait_for(&out.join("take")),
        format!(
            "#1 Next piece taken (branch feat/1-next, in {})\n",
            worktree.display()
        )
    );

    human("valk todo ship 1", "ship");
    let shipped = wait_for(&out.join("ship"));
    assert!(shipped.contains("took away"), "{shipped}");
    assert!(!worktree.exists(), "the take's worktree went: {shipped}");
    assert!(elsewhere.is_dir(), "another worktree stays");
    drop(daemon);
}

/// Steps (#733) with the real binary: `valk todo step` runs a command and keeps how
/// it ended, passes its exit code on, and a daemon started later still has them.
#[test]
fn a_step_keeps_its_proof_across_a_daemon_restart() {
    let dir = std::env::temp_dir().join(format!("valkyrie-steps-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _daemon = Daemon { dir: dir.clone() };
    let (repo, socket) = (dir.join("repo"), dir.join("d.sock"));
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    for args in [
        &["init", "-q"][..],
        &["commit", "-qm", "x", "--allow-empty"],
    ] {
        let git = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status();
        assert!(git.unwrap().success());
    }
    let valk = |args: &[&str]| {
        let mut cmd = common::outside_session(BIN);
        cmd.env("XDG_STATE_HOME", dir.join("state"));
        cmd.arg("--socket").arg(&socket).args(args);
        let out = cmd.current_dir(&repo).output().unwrap();
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (out.status.code(), text(&out.stdout), text(&out.stderr))
    };
    let start = || {
        let mut cmd = common::outside_session(BIN);
        cmd.env("XDG_STATE_HOME", dir.join("state"));
        cmd.arg("--socket").arg(&socket).arg("daemon");
        let child = cmd.stderr(std::process::Stdio::null()).spawn().unwrap();
        let began = Instant::now();
        while std::os::unix::net::UnixStream::connect(&socket).is_err() {
            assert!(began.elapsed() < Duration::from_secs(10), "no daemon");
            std::thread::sleep(Duration::from_millis(20));
        }
        child
    };
    let mut first = start();
    let (code, _, err) = valk(&["todo", "add", "-k", "bug", "it breaks"]);
    assert_eq!(code, Some(0), "{err}");
    let step = |args: &[&str]| valk(&[&["todo", "step", "-i", "1"], args].concat());

    let (code, out, err) = step(&["failing-test", "--", "sh", "-c", "echo boom; exit 4"]);
    assert_eq!((code, out.trim()), (Some(4), "boom"), "{err}");
    let (code, _, err) = step(&["failing-test", "--", "no-such-command"]);
    assert_eq!(code, Some(127));
    assert!(err.contains("the command never ran"), "{err}");
    let (code, _, err) = step(&["tests", "--", "true"]);
    assert_eq!(code, Some(0), "{err}");
    let (code, _, err) = step(&["mockup", "--skip", ""]);
    assert_ne!(code, Some(0));
    assert!(err.contains("why"), "{err}");

    first.kill().unwrap();
    first.wait().unwrap();
    let mut second = start();
    let (_, out, err) = valk(&["todo", "show", "1"]);
    second.kill().unwrap();
    second.wait().unwrap();
    for said in [
        "failing-test: failed, as it should (by ",
        "    $ sh -c 'echo boom; exit 4'",
        "    not seen passing yet",
        "tests: passed (by ",
    ] {
        assert!(out.contains(said), "{said}\n{out}{err}");
    }
}
