//! Docs with the real binary (ADR-0021): an agent writes and edits docs with its
//! provenance filled in by the daemon, an edit from a stale read is refused, and
//! only the user moves the docs folder.
#![cfg(target_os = "linux")]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_valk");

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
    while start.elapsed() < Duration::from_secs(15) {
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
fn an_agent_writes_and_edits_docs_and_only_the_user_moves_them() {
    if Command::new("script").arg("--version").output().is_err() {
        eprintln!("skipped: needs util-linux script for a human's terminal");
        return;
    }
    let dir = std::env::temp_dir().join(format!("valkyrie-docs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("myrepo"), dir.join("out"));
    for d in [&bin, &repo.join(".git"), &out] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let o = |name: &str| out.join(name).display().to_string();
    let vault = dir.join("vault/valk");

    // A fake agent, known by its program name. It writes a doc, edits it once from
    // a stale hash and once from a fresh one, and tries to move the docs folder.
    let agent = bin.join("claude");
    std::fs::write(
        &agent,
        format!(
            "#!/bin/sh\n\
             cd {repo}\n\
             printf '# Plan\\n\\n1. one\\n' | valk doc write 'The plan' -k plan - > {w} 2>&1\n\
             valk doc edit 1 --base 0000000000000000 'stale' > {stale} 2>&1\n\
             H=$(valk doc read 1 | head -1 | sed 's/.*hash \\([0-9a-f]*\\).*/\\1/')\n\
             printf '# Plan\\n\\n1. one\\n2. two\\n' | valk doc edit 1 --base \"$H\" - > {e} 2>&1\n\
             valk doc root {elsewhere} > {r} 2>&1\n\
             echo done > {d}\n\
             sleep 30\n",
            repo = repo.display(),
            w = o("write"),
            stale = o("stale"),
            e = o("edit"),
            r = o("root"),
            elsewhere = dir.join("elsewhere").display(),
            d = o("agent-done"),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&agent, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    // A human: on a terminal of its own, outside every session (as in context.rs).
    let human = |line: &str| {
        let (line, _go) = common::after_setsid(line);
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
        assert!(status.success(), "{line}");
    };
    std::fs::create_dir_all(dir.join("run")).unwrap();
    std::fs::set_permissions(
        dir.join("run"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();

    // The user points docs at a vault folder first.
    human(&format!(
        "valk doc root {} > {} 2>&1",
        vault.display(),
        o("set")
    ));
    assert!(
        wait_for(&out.join("set")).contains("vault/valk"),
        "{}",
        wait_for(&out.join("set"))
    );

    human(&format!(
        "valk new --cwd {} -- {} > {}",
        repo.display(),
        agent.display(),
        o("spawned")
    ));
    wait_for(&out.join("agent-done"));
    let read = |name: &str| wait_for(&out.join(name));
    assert!(read("write").contains("doc 1 written"), "{}", read("write"));
    assert!(
        read("stale").contains("changed since you read it"),
        "{}",
        read("stale")
    );
    assert!(read("edit").contains("doc 1 edited"), "{}", read("edit"));
    assert!(read("root").contains("is for the user"), "{}", read("root"));
    assert!(!dir.join("elsewhere").exists());

    // In the repository's folder, with who wrote it worked out by the daemon.
    let file = std::fs::read_dir(vault.join("repos/myrepo"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("valk-id: 1\nkind: plan\ntitle: \"The plan\"\n"),
        "{text}"
    );
    assert!(text.contains("by: \"claude\"\n"), "{text}");
    assert!(text.contains("edited:\n  - \"claude, "), "{text}");
    assert!(
        text.ends_with("---\n\n# Plan\n\n1. one\n2. two\n"),
        "{text}"
    );
    // The version it replaced is kept.
    let history: Vec<_> = std::fs::read_dir(dir.join("state/valkyrie/docs-history/1"))
        .unwrap()
        .collect();
    assert_eq!(history.len(), 1);

    // The user can move it back to the default.
    human(&format!("valk doc root --default > {} 2>&1", o("reset")));
    assert!(
        read("reset").contains("state/valkyrie/docs"),
        "{}",
        read("reset")
    );
    drop(daemon);
}

/// Backlog #714: the plan a Claude session writes to `~/.claude/plans` reaches the
/// user as a doc of that session, by the hook alone.
#[test]
fn a_plan_in_claudes_own_folder_becomes_the_sessions_doc() {
    let dir = std::env::temp_dir().join(format!("valkyrie-plan-hook-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("myrepo"), dir.join("out"));
    let plans = dir.join("claude/plans/c-1-drafts");
    for d in [&bin, &repo.join(".git"), &out, &plans, &dir.join("run")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode;
    std::fs::set_permissions(dir.join("run"), mode(0o700)).unwrap();
    let agent = bin.join("claude");
    let plan = plans.join("plan-for-review.md");
    std::fs::write(
        &agent,
        format!(
            "#!/bin/sh\n\
             cd {repo}\n\
             export CLAUDE_CONFIG_DIR={claude}\n\
             printf '# My plan\\n\\none\\n' > {plan}\n\
             echo '{{\"hook_event_name\":\"PostToolUse\",\"tool_name\":\"Write\",\"session_id\":\"c-1\",\"cwd\":\"{repo}\",\"tool_input\":{{\"file_path\":\"{plan}\"}}}}' | valk hook claude > {hook} 2>&1\n\
             printf '# My plan\\n\\ntwo\\n' > {plan}\n\
             echo '{{\"hook_event_name\":\"Stop\",\"session_id\":\"c-1\",\"cwd\":\"{repo}\"}}' | valk hook claude > {stop} 2>&1\n\
             for _ in $(seq 100); do valk doc read 1 > {read} 2>&1; grep -q two {read} && break; sleep 0.1; done\n\
             valk doc list > {list} 2>&1\n\
             echo done > {done}\n\
             sleep 30\n",
            repo = repo.display(),
            claude = dir.join("claude").display(),
            plan = plan.display(),
            hook = out.join("hook").display(),
            stop = out.join("stop").display(),
            read = out.join("read").display(),
            list = out.join("list").display(),
            done = out.join("done").display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&agent, mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap_or_default();
    let status = common::outside_session(BIN)
        .args(["new", "--cwd"])
        .arg(&repo)
        .arg("--")
        .arg(&agent)
        .env("PATH", format!("{}:{path}", bin.display()))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("VALK_SOCKET", dir.join("run/v.sock"))
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
    wait_for(&out.join("done"));
    let read = |name: &str| std::fs::read_to_string(out.join(name)).unwrap();
    // Nothing if the daemon took longer than the hook waits; it's saved anyway.
    let said = read("hook");
    assert!(
        said.is_empty() || said.contains("saved this plan as doc 1"),
        "{said}"
    );
    let doc = read("read");
    assert!(
        doc.contains("title: \"My plan\"") && doc.contains("by: \"claude\""),
        "{doc}"
    );
    assert!(doc.contains("two\n"), "{doc}");
    assert_eq!(
        read("list").matches("My plan").count(),
        1,
        "{}",
        read("list")
    );
}
