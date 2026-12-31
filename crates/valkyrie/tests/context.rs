//! The context layer with the real binary (DESIGN §6, ADR-0007): an agent can only
//! propose decisions, corrections and failures become proposals, agents hear about
//! each other, and handoffs.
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

/// Decision `id` as the daemon stored it. `valk decisions show` withholds a
/// proposal's body from agents, and a test may run under one.
fn stored(dir: &Path, repo: &Path, id: u32) -> String {
    let store = valkyrie_context::Store::new(dir.join("state/valkyrie/context"));
    let all = store.load(&valkyrie_context::project::root(repo));
    let d = all.iter().find(|d| d.id == id);
    valkyrie_context::render(d.unwrap_or_else(|| panic!("no decision #{id}: {all:?}")))
}

/// A fake agent's shell line sending `payload` to `valk hook claude`, again until
/// it's handed over: the hook gives up after 300 ms, which a busy CI runner can
/// take, and says so only in `$VALK_HOOK_LOG` (#556).
fn sure_hook(payload: &str, log: &Path) -> String {
    let log = log.display();
    format!(
        "for _ in $(seq 100); do : > {log}; echo '{payload}' | VALK_HOOK_LOG={log} valk hook claude; \
         [ -s {log} ] || break; sleep 0.1; done\n"
    )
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
fn agents_only_propose_and_never_review() {
    if Command::new("script").arg("--version").output().is_err() {
        eprintln!("skipped: needs util-linux script for a human's terminal");
        return;
    }
    let dir = std::env::temp_dir().join(format!("valkyrie-decisions-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("repo"), dir.join("out"));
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

    // A fake agent: Valkyrie knows it by its program name. It tries each way past
    // the review, each writing what valk said to a file.
    let agent = bin.join("claude");
    std::fs::write(
        &agent,
        format!(
            "#!/bin/sh\n\
             cd {repo}\n\
             valk decide 'Agent idea' 'from the agent' > {a} 2>&1\n\
             valk decisions accept 1 > {s} 2>&1\n\
             valk decisions show 1 > {shown} 2>&1\n\
             env -u VALK_SESSION valk decide 'No env' > {e} 2>&1\n\
             (valk decide 'Forked' > {f} 2>&1 &)\n\
             valk new --cwd {repo} -- sh -c \"valk decide 'Laundered' > {l} 2>&1; sleep 30\" > /dev/null\n\
             valk web pair > {p} 2>&1\n\
             echo done > {d}\n\
             sleep 30\n",
            repo = repo.display(),
            a = o("agent"),
            s = o("self-accept"),
            shown = o("agent-show"),
            e = o("no-env"),
            f = o("forked"),
            l = o("laundered"),
            p = o("pair"),
            d = o("agent-done"),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&agent, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    // Run as a human: on a terminal of its own, outside every session. Detached
    // (`setsid -f`), because the test itself may run under an agent, which would
    // rightly make everything it starts count as that agent's. (The same move by
    // an agent gets past the check; ADR-0007 §4 says why that's the agent's
    // sandbox's job.) `line` ends by writing a file, which is how we wait for it.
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

    human(&format!(
        "valk new --cwd {} -- {} > {}",
        repo.display(),
        agent.display(),
        o("spawned")
    ));
    wait_for(&out.join("agent-done"));
    let read = |name: &str| wait_for(&out.join(name));
    assert!(read("agent").contains("#1 proposed"), "{}", read("agent"));
    assert!(
        read("self-accept").contains("is for the user"),
        "{}",
        read("self-accept")
    );
    assert!(read("no-env").contains("proposed"), "{}", read("no-env"));
    assert!(read("forked").contains("proposed"), "{}", read("forked"));
    assert!(
        read("laundered").contains("proposed"),
        "{}",
        read("laundered")
    );
    assert!(read("pair").contains("is for the user"), "{}", read("pair"));
    // An agent sees what waits on the user, never the unreviewed text; the user does.
    let shown = read("agent-show");
    assert!(
        shown.contains("# Agent idea")
            && shown.contains("isn't shown to agents")
            && !shown.contains("from the agent"),
        "{shown}"
    );
    human(&format!("valk decisions show 1 > {} 2>&1", o("human-show")));
    assert!(
        read("human-show").contains("from the agent"),
        "{}",
        read("human-show")
    );

    // A human's own decision is active at once, and a human can accept.
    human(&format!(
        "valk decide 'Human rule' 'mine' > {} 2>&1",
        o("human")
    ));
    assert!(read("human").contains("recorded"), "{}", read("human"));
    human(&format!("valk decisions accept 1 > {} 2>&1", o("accept")));
    assert!(read("accept").contains("#1 active"), "{}", read("accept"));

    // What an agent gets at its next session start: active ones only.
    human(&format!(
        "echo '{{\"hook_event_name\":\"SessionStart\",\"cwd\":\"{}\"}}' | VALK_SESSION=1 VALK_CONTEXT={} valk context-hook claude > {}",
        repo.display(),
        dir.join("state/valkyrie/context").display(),
        o("hook")
    ));
    let hook: serde_json::Value = serde_json::from_str(&read("hook")).unwrap();
    let context = hook["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(
        context.contains("Human rule") && context.contains("Agent idea"),
        "{context}"
    );
    assert!(
        !context.contains("Forked") && !context.contains("Laundered"),
        "{context}"
    );
    drop(daemon);
}

/// What the daemon took in and logged under `dir`, for a failure on a machine
/// that keeps neither.
fn seen(dir: &Path) -> String {
    let mut found = String::new();
    let mut dirs = vec![dir.join("state")];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let (path, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
            if path.is_dir() {
                dirs.push(path);
            } else if name.ends_with(".log") || name.ends_with(".events.jsonl") {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                found += &format!("--- {}\n{text}\n", path.display());
            }
        }
    }
    found
}

/// DESIGN §6.3: a correction to an agent is read by the model (a stand-in here)
/// once, and what it finds is proposed, not made active.
#[test]
fn corrections_become_proposals() {
    let dir = std::env::temp_dir().join(format!("valkyrie-extract-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("repo"), dir.join("out"));
    for d in [&bin, &repo.join(".git"), &out] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(dir.join("run")).unwrap();
    let exec: std::fs::Permissions = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(
        dir.join("run"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();

    // The model: records each prompt, answers with a rule for the task only and
    // one for the project, which it calls a constraint (backlog #535).
    let model = bin.join("model");
    std::fs::write(
        &model,
        format!(
            "#!/bin/sh\ncat >> {calls}\necho '---' >> {calls}\n\
             printf '%s\\n' '{{\"result\":\"{{\\\"decisions\\\":[{{\\\"applies\\\":\\\"task\\\",\\\"title\\\":\\\"Rerun this install\\\"}},{{\\\"applies\\\":\\\"project\\\",\\\"repo\\\":\\\"this\\\",\\\"said\\\":\\\"we use pnpm here, never npm\\\",\\\"kind\\\":\\\"constraint\\\",\\\"title\\\":\\\"Use pnpm, never npm\\\",\\\"body\\\":\\\"The repo is pnpm.\\\"}}]}}\"}}'\n",
            calls = out.join("calls").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&model, exec.clone()).unwrap();

    // The agent: a transcript where you corrected it, then its hooks.
    let transcript = out.join("t.jsonl");
    let line = |v: serde_json::Value| v.to_string();
    let lines = [
        line(
            serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text":"I'll run npm install."}]}}),
        ),
        line(
            serde_json::json!({"type":"user","message":{"content":"no, we use pnpm here, never npm"}}),
        ),
        line(
            serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text":"Switching to pnpm."}]}}),
        ),
    ];
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    let hook = |event: &str| {
        format!(
            "echo '{{\"hook_event_name\":\"{event}\",\"source\":\"startup\",\"session_id\":\"c1\",\"transcript_path\":\"{}\"}}' | valk hook claude\n",
            transcript.display()
        )
    };
    let agent = bin.join("claude");
    std::fs::write(
        &agent,
        format!(
            "#!/bin/sh\n{}sleep 0.3\n{}sleep 0.3\n{}sleep 30\n",
            hook("SessionStart"),
            hook("Stop"),
            // The same message ending another turn isn't read again.
            hook("Stop"),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&agent, exec).unwrap();

    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let valk = |args: &[&str]| {
        let out = common::outside_session(BIN)
            .args(args)
            .current_dir(&repo)
            .env("PATH", &path)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("VALK_SOCKET", dir.join("run/v.sock"))
            .env("VALK_EXTRACTOR", model.to_str().unwrap())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    valk(&[
        "new",
        "--cwd",
        repo.to_str().unwrap(),
        "--",
        agent.to_str().unwrap(),
    ]);
    let start = Instant::now();
    let mut listed = String::new();
    while start.elapsed() < Duration::from_secs(10) && !listed.contains("pnpm") {
        std::thread::sleep(Duration::from_millis(100));
        listed = valk(&["decisions"]);
    }
    assert!(
        listed.contains("Use pnpm, never npm (proposed)")
            && !listed.contains("constraint")
            && !listed.contains("Rerun this install"),
        "{listed}\n{}",
        seen(&dir)
    );
    let shown = stored(&dir, &repo, 1);
    assert!(
        shown.contains("by: valkyrie")
            && shown.contains("From your message: “we use pnpm here, never npm”"),
        "{shown}"
    );
    std::thread::sleep(Duration::from_millis(1500));
    let calls = std::fs::read_to_string(out.join("calls")).unwrap();
    assert_eq!(calls.matches("---").count(), 1, "{calls}");
    assert!(
        calls.contains("Developer: no, we use pnpm here, never npm"),
        "{calls}"
    );
    assert!(calls.contains("Agent: I'll run npm install."), "{calls}");

    assert!(valk(&["decisions", "auto"]).starts_with("claude:"));
    // Only the user changes it; this test may run under an agent, so it's either
    // changed or refused as not the user's.
    let out = common::outside_session(BIN)
        .args(["decisions", "auto", "off"])
        .current_dir(&repo)
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("VALK_SOCKET", dir.join("run/v.sock"))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    assert!(
        said.starts_with("off:") || said.contains("is for the user"),
        "{said}"
    );
    drop(daemon);
}

/// Backlog #462: a correction isn't proposed here when it's about another repo,
/// when the session's agent already proposed it (in any repo), or when nobody said
/// the words it rests on. A rule that's none of those still is.
#[test]
fn a_correction_proposes_only_what_is_this_repos_new_and_the_users() {
    let dir = std::env::temp_dir().join(format!("valkyrie-misfiled-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("alice"), dir.join("out"));
    let other = dir.join("harness");
    for d in [&bin, &repo.join(".git"), &other.join(".git"), &out] {
        std::fs::create_dir_all(d).unwrap();
    }
    for r in [&repo, &other] {
        std::fs::write(r.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    }
    std::fs::create_dir_all(dir.join("run")).unwrap();
    let exec: std::fs::Permissions = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(
        dir.join("run"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();

    // What the session's agent proposed a moment ago, in the other repo.
    let store = valkyrie_context::Store::new(dir.join("state/valkyrie/context"));
    store
        .decide(
            &valkyrie_proto::NewDecision {
                cwd: other.clone(),
                title: "The harness replaces the old gateway".into(),
                body: "Memory stays lean: no auto-injected memory, recall by search.".into(),
                kind: valkyrie_proto::DecisionKind::Decision,
                propose: true,
                supersedes: None,
                review_every: None,
                session: None,
                scope: None,
            },
            valkyrie_proto::Provenance {
                by: "claude".into(),
                conversation: Some("c1".into()),
                ..Default::default()
            },
            1,
        )
        .unwrap();

    let said = "no, pin the model per job, keep memory lean, and we use pnpm here, never npm";
    let rule = |title: &str, repo: &str, said: &str| {
        serde_json::json!({"applies": "project", "repo": repo, "kind": "decision",
            "title": title, "body": "Why.", "said": said})
    };
    let found = serde_json::json!({"decisions": [
        rule("Pin a model on each scheduled job", "other", "pin the model per job"),
        rule("Leave setup details out, the repo is public", "this", "alice is the public repo"),
        rule("Keep memory lean: recall by search", "this", "keep memory lean"),
        rule("Use pnpm, never npm", "this", "we use pnpm here, never npm"),
    ]});
    let reply = out.join("reply");
    std::fs::write(
        &reply,
        serde_json::json!({"result": found.to_string()}).to_string() + "\n",
    )
    .unwrap();
    let model = bin.join("model");
    std::fs::write(
        &model,
        format!(
            "#!/bin/sh\ncat >> {}\ncat {}\n",
            out.join("calls").display(),
            reply.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&model, exec.clone()).unwrap();

    let transcript = out.join("t.jsonl");
    let lines = [
        serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text":"The harness is the public repo. I'll use npm here."}]}}),
        serde_json::json!({"type":"user","message":{"content": said}}),
        serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text":"Will do."}]}}),
    ];
    let lines: String = lines.iter().map(|l| l.to_string() + "\n").collect();
    std::fs::write(&transcript, lines).unwrap();
    let hook = |event: &str| {
        let payload = serde_json::json!({"hook_event_name": event, "source": "startup",
            "session_id": "c1", "transcript_path": transcript});
        sure_hook(&payload.to_string(), &out.join("hook.log"))
    };
    let agent = bin.join("claude");
    std::fs::write(
        &agent,
        format!(
            "#!/bin/sh\n{}sleep 0.3\n{}sleep 30\n",
            hook("SessionStart"),
            hook("Stop")
        ),
    )
    .unwrap();
    std::fs::set_permissions(&agent, exec).unwrap();

    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let started = common::outside_session(BIN)
        .args(["new", "--cwd"])
        .arg(&repo)
        .arg("--")
        .arg(&agent)
        .current_dir(&repo)
        .env("PATH", &path)
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("VALK_SOCKET", dir.join("run/v.sock"))
        .env("VALK_EXTRACTOR", &model)
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let titles = || -> Vec<String> { store.load(&repo).into_iter().map(|d| d.title).collect() };
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) && titles().is_empty() {
        std::thread::sleep(Duration::from_millis(100));
    }
    // Any others are proposed right after the first.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(titles(), ["Use pnpm, never npm"], "{}", seen(&dir));
    let shown = stored(&dir, &repo, 1);
    assert!(
        shown.contains("From your message: “we use pnpm here, never npm”"),
        "the words the rule rests on: {shown}"
    );
    // The model is shown what the session already proposed, wherever it went.
    let calls = std::fs::read_to_string(out.join("calls")).unwrap();
    assert!(
        calls.contains("The harness replaces the old gateway: Memory stays lean"),
        "{calls}"
    );
    drop(daemon);
}

/// Backlog #549: a correction that says what an active decision already says is
/// recorded as a restatement, not proposed again. One an agent typed in with
/// `valk send` (an orchestrator's brief citing a constraint) isn't you saying it,
/// so it records nothing, and nothing in it is proposed as yours (#552). A habit
/// restated (#551) goes to the user scope's log, and once it's said in two
/// sessions health and the review cards flag it.
#[test]
fn a_restated_decision_is_recorded_unless_an_agent_sent_it() {
    let dir = std::env::temp_dir().join(format!("valkyrie-restated-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("repo"), dir.join("out"));
    for d in [&bin, &repo.join(".git"), &out] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(dir.join("run")).unwrap();
    let exec: std::fs::Permissions = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(
        dir.join("run"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();

    // An active decision, as if the user had accepted it.
    let store = valkyrie_context::Store::new(dir.join("state/valkyrie/context"));
    let rule = store
        .decide(
            &valkyrie_proto::NewDecision {
                cwd: repo.clone(),
                title: "Use pnpm, never npm".into(),
                body: "The repo is pnpm.".into(),
                kind: valkyrie_proto::DecisionKind::Constraint,
                propose: false,
                supersedes: None,
                review_every: None,
                session: None,
                scope: None,
            },
            valkyrie_proto::Provenance {
                by: "human".into(),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    assert_eq!(rule.status, valkyrie_proto::DecisionStatus::Active);
    // And a habit, with the same id in its own scope.
    let user = valkyrie_context::project::user();
    let habit = store
        .decide(
            &valkyrie_proto::NewDecision {
                cwd: user.clone(),
                title: "Never use npm".into(),
                body: "In any repo.".into(),
                kind: valkyrie_proto::DecisionKind::Constraint,
                propose: false,
                supersedes: None,
                review_every: None,
                session: None,
                scope: None,
            },
            valkyrie_proto::Provenance {
                by: "human".into(),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    assert_eq!(habit.id, rule.id);

    // The model: says the developer restated both, and finds a new rule too.
    let model = bin.join("model");
    std::fs::write(
        &model,
        format!(
            "#!/bin/sh\ncat >> {calls}\necho '---' >> {calls}\n\
             printf '%s\\n' '{{\"result\":\"{{\\\"decisions\\\":[{{\\\"applies\\\":\\\"project\\\",\\\"repo\\\":\\\"this\\\",\\\"said\\\":\\\"no, we use pnpm here, never npm\\\",\\\"kind\\\":\\\"pattern\\\",\\\"title\\\":\\\"Run scripts/check before pushing\\\",\\\"body\\\":\\\"CI runs it.\\\"}}],\\\"restates\\\":[{id},\\\"u#{id}\\\"]}}\"}}'\n",
            calls = out.join("calls").display(),
            id = rule.id,
        ),
    )
    .unwrap();
    std::fs::set_permissions(&model, exec.clone()).unwrap();

    let said = "no, we use pnpm here, never npm";
    // An agent whose transcript ends on that correction. `send` is how the prompt
    // got there: an agent's `valk send`, or nothing (the user typed it).
    let agent = |name: &str, send: bool| {
        let transcript = out.join(format!("{name}.jsonl"));
        let line = |v: serde_json::Value| v.to_string();
        let lines = [
            line(
                serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text":"I'll run npm install."}]}}),
            ),
            line(serde_json::json!({"type":"user","message":{"content": said}})),
            line(
                serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text":"Switching to pnpm."}]}}),
            ),
        ];
        std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
        let hook = |event: &str, extra: &str| {
            format!(
                "echo '{{\"hook_event_name\":\"{event}\",\"source\":\"startup\",\"session_id\":\"{name}\",\"transcript_path\":\"{}\"{extra}}}' | valk hook claude\n",
                transcript.display()
            )
        };
        let script = bin.join(name).join("claude");
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n{}sleep 0.3\n{}{}sleep 0.3\n{}echo done > {}\nsleep 30\n",
                hook("SessionStart", ""),
                if send {
                    format!(
                        "valk send \"$VALK_SESSION\" '{said}'\nvalk send \"$VALK_SESSION\" '\\r'\n"
                    )
                } else {
                    String::new()
                },
                hook("UserPromptSubmit", &format!(",\"prompt\":\"{said}\"")),
                hook("Stop", ""),
                out.join(format!("{name}-done")).display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, exec.clone()).unwrap();
        script
    };

    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let valk = |args: &[&str]| {
        let out = common::outside_session(BIN)
            .args(args)
            .current_dir(&repo)
            .env("PATH", &path)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("VALK_SOCKET", dir.join("run/v.sock"))
            .env("VALK_EXTRACTOR", model.to_str().unwrap())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let asked = |n: usize| {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            let calls = std::fs::read_to_string(out.join("calls")).unwrap_or_default();
            if calls.matches("---").count() >= n {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("the model was never asked a {n}th time");
    };
    let restated = |scope: &std::path::Path| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        store.restated(scope, now + 60)
    };

    // The orchestrator's brief: not the user's words, so nothing is proposed
    // from it or recorded.
    let brief = agent("brief", true);
    valk(&[
        "new",
        "--name",
        "brief",
        "--cwd",
        repo.to_str().unwrap(),
        "--",
        brief.to_str().unwrap(),
    ]);
    wait_for(&out.join("brief-done"));
    std::thread::sleep(Duration::from_millis(1500));
    let bodies = || -> Vec<String> { store.load(&repo).into_iter().map(|d| d.body).collect() };
    assert_eq!(bodies(), ["The repo is pnpm."], "an agent's words (#552)");
    assert!(restated(&repo).is_empty(), "{:?}", restated(&repo));
    assert!(restated(&user).is_empty(), "{:?}", restated(&user));

    // The user saying it: recorded once, with what they said.
    let yours = agent("yours", false);
    valk(&[
        "new",
        "--name",
        "yours",
        "--cwd",
        repo.to_str().unwrap(),
        "--",
        yours.to_str().unwrap(),
    ]);
    wait_for(&out.join("yours-done"));
    asked(1);
    let calls = std::fs::read_to_string(out.join("calls")).unwrap();
    let listed = format!(
        "- #{0} Use pnpm, never npm\n- u#{0} Never use npm\n",
        rule.id
    );
    assert!(calls.contains(&listed), "{calls}");
    // The reader takes turns in order: this is the user's, the brief never was.
    assert_eq!(calls.matches("---").count(), 1, "{calls}");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) && restated(&user).is_empty() {
        std::thread::sleep(Duration::from_millis(100));
    }
    let got = restated(&repo);
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(
        (
            got[0].decision,
            got[0].session.as_str(),
            got[0].said.as_str()
        ),
        (rule.id, "yours", said)
    );
    let got = restated(&user);
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(
        (got[0].decision, got[0].session.as_str()),
        (habit.id, "yours")
    );
    assert!(got[0].project.as_deref().unwrap().ends_with("repo"));
    // What's already a decision wasn't proposed; the new rule was, as theirs.
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) && bodies().len() < 2 {
        std::thread::sleep(Duration::from_millis(100));
    }
    let got = bodies();
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(
        got[1].contains(&format!("From your message: “{said}”")),
        "{got:?}"
    );
    // Once isn't enough to flag it.
    assert!(!valk(&["decisions", "health"]).contains("isn't landing"));

    // Said again in a second session: flagged, in the project and by itself.
    let again = agent("again", false);
    valk(&[
        "new",
        "--name",
        "again",
        "--cwd",
        repo.to_str().unwrap(),
        "--",
        again.to_str().unwrap(),
    ]);
    wait_for(&out.join("again-done"));
    asked(2);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) && restated(&user).len() < 2 {
        std::thread::sleep(Duration::from_millis(100));
    }
    let line = format!(
        "your habit #{} isn't landing: you said it again in 2 sessions",
        habit.id
    );
    let health = valk(&["decisions", "health"]);
    assert!(health.contains(&line), "{health}");
    assert!(
        health.contains(&format!("repo, session again: \"{said}\"")),
        "{health}"
    );
    assert!(
        health.contains(&format!("  #{} isn't landing", rule.id)),
        "{health}"
    );
    let health = valk(&["decisions", "--user", "health"]);
    assert!(health.contains(&line), "{health}");
    // The review cards (#550), which the TUI and web show too.
    let review = valk(&["decisions", "review"]);
    let card = review
        .split_once(&format!("your habit #{}", habit.id))
        .unwrap_or_else(|| panic!("{review}"))
        .1;
    assert!(card.contains("it isn't landing"), "{review}");
    drop(daemon);
}

/// ADR-0011 with ADR-0025 §2–4: a turn that ended after a tool failed gets a
/// retro. Its lesson labels the failed call's moment, not a proposal, and a turn
/// with no new failure isn't read again. Search shows the labelled moment as one
/// hit with the lesson on top. When it was served to the session and the failure
/// came back anyway, the retro is shown it and relabels that moment. Once
/// forgotten, the retro doesn't write it again.
#[test]
fn failures_label_their_moments() {
    let dir = std::env::temp_dir().join(format!("valkyrie-retro-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("repo"), dir.join("out"));
    for d in [&bin, &repo.join(".git"), &out] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(dir.join("run")).unwrap();
    let exec: std::fs::Permissions = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(
        dir.join("run"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();
    let root = valkyrie_context::project::root(&repo);

    // The model: a lesson; then one correcting lesson #1; then that same
    // correction again, after it was forgotten.
    let model = bin.join("model");
    let calls = out.join("calls");
    let first = r#"{"result":"{\"decisions\":[{\"moment\":1,\"kind\":\"gotcha\",\"title\":\"Kill exact pids, never pkill -f\",\"body\":\"pkill -f matches the agent shell.\"}]}"}"#;
    let fix = r#"{"result":"{\"decisions\":[{\"moment\":1,\"kind\":\"gotcha\",\"title\":\"Kill by pid from pgrep -x\",\"body\":\"kill <pid> alone missed the daemon.\",\"replaces\":1}]}"}"#;
    std::fs::write(
        &model,
        format!(
            "#!/bin/sh\ncat >> {calls}\necho '---' >> {calls}\n\
             if [ $(grep -c -- --- {calls}) = 1 ]; then echo '{first}'; else echo '{fix}'; fi\n",
            calls = calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&model, exec.clone()).unwrap();

    // The agent's transcript, where Claude keeps it: `pkill -f` failed, `kill
    // <pid>` worked; later the same failure again, twice.
    let claude = dir.join("claude");
    let projects = claude.join("projects").join(
        root.to_string_lossy()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>(),
    );
    std::fs::create_dir_all(&projects).unwrap();
    let transcript = projects.join("c1.jsonl");
    let event = |v: serde_json::Value| {
        let mut v = v;
        v["sessionId"] = "c1".into();
        v["cwd"] = root.to_string_lossy().into_owned().into();
        v["timestamp"] = "2026-12-01T12:00:00.000Z".into();
        v.to_string()
    };
    let call = |id: &str, command: &str| {
        event(
            serde_json::json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":id,"name":"Bash","input":{"command":command}}]}}),
        )
    };
    let result = |id: &str, error: Option<&str>| {
        event(
            serde_json::json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":id,"is_error":error.is_some(),"content":error.unwrap_or("ok")}]}}),
        )
    };
    let lines = [
        call("toolu_1", "pkill -f 'valk daemon'"),
        result("toolu_1", Some("Exit code 144\nTerminated")),
        call("toolu_2", "kill 4242"),
        result("toolu_2", None),
    ];
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    let again = |a: &str, b: &str| {
        [
            call(a, "pkill -f 'valk daemon'"),
            result(a, Some("Exit code 144\nTerminated")),
            call(b, "kill $(pgrep -x valk)"),
            result(b, None),
        ]
        .join("\n")
            + "\n"
    };
    std::fs::write(out.join("again.jsonl"), again("toolu_3", "toolu_4")).unwrap();
    std::fs::write(out.join("third.jsonl"), again("toolu_5", "toolu_6")).unwrap();
    let hook = |event: &str| {
        format!(
            "echo '{{\"hook_event_name\":\"{event}\",\"source\":\"startup\",\"session_id\":\"c1\",\"tool_name\":\"Bash\",\"transcript_path\":\"{}\"}}' | valk hook claude\n",
            transcript.display()
        )
    };
    let agent = bin.join("claude");
    std::fs::write(
        &agent,
        format!(
            "#!/bin/sh\ncd {repo}\nexport CLAUDE_CONFIG_DIR={claude}\n\
             {}sleep 0.3\n{}sleep 0.3\n{}sleep 0.3\n{}\
             for i in $(seq 50); do valk sessions search pkill > {search} 2>&1; \
             grep -q 'lesson]' {search} && break; sleep 0.2; done\n\
             cat {again} >> {t}\n{}sleep 0.3\n{}\
             for i in $(seq 100); do [ -e {forgot} ] && break; sleep 0.2; done\n\
             cat {third} >> {t}\n{}sleep 0.3\n{}sleep 30\n",
            hook("SessionStart"),
            hook("PostToolUseFailure"),
            hook("Stop"),
            // No failure since: no retro.
            hook("Stop"),
            hook("PostToolUseFailure"),
            hook("Stop"),
            hook("PostToolUseFailure"),
            hook("Stop"),
            repo = repo.display(),
            claude = claude.display(),
            search = out.join("search").display(),
            again = out.join("again.jsonl").display(),
            third = out.join("third.jsonl").display(),
            forgot = out.join("forgot").display(),
            t = transcript.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&agent, exec).unwrap();

    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let valk = |args: &[&str]| {
        let out = common::outside_session(BIN)
            .args(args)
            .current_dir(&repo)
            .env("PATH", &path)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("VALK_SOCKET", dir.join("run/v.sock"))
            .env("VALK_EXTRACTOR", model.to_str().unwrap())
            .env("CLAUDE_CONFIG_DIR", &claude)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    valk(&[
        "new",
        "--cwd",
        repo.to_str().unwrap(),
        "--",
        agent.to_str().unwrap(),
    ]);
    let store = valkyrie_context::Store::new(dir.join("state/valkyrie/context"));
    let wait_for = |done: &dyn Fn(&[valkyrie_proto::Label]) -> bool| {
        let start = Instant::now();
        let mut labels = store.labels(&root);
        while start.elapsed() < Duration::from_secs(15) && !done(&labels) {
            std::thread::sleep(Duration::from_millis(100));
            labels = store.labels(&root);
        }
        labels
    };
    // Relabelled once the failure came back after it was served.
    let labels = wait_for(&|l| l.iter().any(|l| l.text.starts_with("Kill by pid")));
    assert_eq!(labels.len(), 1, "{labels:?}");
    let label = &labels[0];
    assert_eq!(
        (label.conversation.as_str(), label.call.as_str()),
        ("c1", "toolu_1"),
        "the served moment is relabelled, not the new one"
    );
    assert_eq!(
        label.text,
        "Kill by pid from pgrep -x\nkill <pid> alone missed the daemon."
    );
    assert_eq!(label.by, "valkyrie");
    assert_eq!(label.sig.len(), 16, "{label:?}");
    // The search the agent ran: one hit, the first lesson on top of its moment.
    let search = std::fs::read_to_string(out.join("search")).unwrap();
    assert_eq!(search.matches("[past session").count(), 1, "{search}");
    assert!(
        search.contains(
            "[past session, lesson] (session c1, 2026-12-01, moment c1:toolu_1) \
             Kill exact pids, never pkill -f pkill -f matches the agent shell.\n    \
             from: Bash `pkill -f 'valk daemon'` failed:"
        ),
        "{search}"
    );
    // Nothing went to review.
    assert!(store.load(&root).is_empty(), "{:?}", store.load(&root));

    // Forgotten: gone from search, and not written again on the next failure.
    let said = valk(&["sessions", "forget", "c1:toolu_1"]);
    assert!(
        said.starts_with("forgot the lesson on moment c1:toolu_1"),
        "{said}"
    );
    assert!(store.labels(&root).is_empty());
    let found = valk(&["sessions", "search", "pkill"]);
    assert!(!found.contains("lesson]"), "{found}");
    std::fs::write(out.join("forgot"), "").unwrap();
    // The retro's prompts, not the ghost's: three failures in a row start one.
    let retros = |text: &str| -> Vec<String> {
        text.split("---")
            .filter(|c| c.trim_start().starts_with("Project:"))
            .map(str::to_owned)
            .collect()
    };
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(15)
        && retros(&std::fs::read_to_string(&calls).unwrap()).len() < 3
    {
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(1000));
    assert!(store.labels(&root).is_empty(), "{:?}", store.labels(&root));

    let calls = retros(&std::fs::read_to_string(&calls).unwrap());
    assert_eq!(calls.len(), 3, "{calls:#?}");
    let first = &calls[0];
    assert!(
        first.contains("Call: pkill -f 'valk daemon'")
            && first.contains("Next that worked: kill 4242")
            && first.contains("seen_before=\"0\"")
            && !first.contains("<lessons>"),
        "{first}"
    );
    let second = &calls[1];
    assert!(
        second.contains("seen_before=\"1\"")
            && second.contains("<lesson number=\"1\" moment=\"1\" served=\"true\">Kill exact pids"),
        "{second}"
    );
    // Forgotten, it isn't shown to the third retro either.
    let third = &calls[2];
    assert!(!third.contains("<lessons>"), "{third}");
    let state = dir.join("state/valkyrie/context");
    let sigs = std::fs::read_dir(&state)
        .unwrap()
        .flatten()
        .map(|e| e.path().join("failures.jsonl"))
        .find(|p| p.exists())
        .expect("failures recorded");
    let sigs = std::fs::read_to_string(sigs).unwrap();
    assert_eq!(sigs.lines().count(), 3, "{sigs}");
    drop(daemon);
}

/// ADR-0011 §3–5: a skill is listed by title, read in full, rewritten when a
/// session that followed it fails, distilled from a session on request, and
/// exported where Claude Code loads it.
#[test]
fn skills_are_indexed_patched_learned_and_exported() {
    if Command::new("script").arg("--version").output().is_err() {
        eprintln!("skipped: needs util-linux script for a human's terminal");
        return;
    }
    let dir = std::env::temp_dir().join(format!("valkyrie-skills-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("repo"), dir.join("out"));
    for d in [&bin, &repo.join(".git"), &out, &dir.join("agent")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(dir.join("run")).unwrap();
    let exec: std::fs::Permissions = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(
        dir.join("run"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    // The model: the retro's reply first (a rewrite of skill #1), then learn's.
    let model = bin.join("model");
    let calls = out.join("calls");
    std::fs::write(
        &model,
        format!(
            "#!/bin/sh\ncat >> {calls}\necho '---' >> {calls}\n\
             if [ $(grep -c -- --- {calls}) = 1 ]; then\n\
             printf '%s\\n' '{{\"result\":\"{{\\\"decisions\\\":[{{\\\"moment\\\":1,\\\"patch\\\":1,\\\"title\\\":\\\"Cut a release\\\",\\\"body\\\":\\\"1. Set the upstream.\\\\n2. Push the tag.\\\"}}]}}\"}}'\n\
             elif [ $(grep -c -- --- {calls}) = 2 ]; then\n\
             printf '%s\\n' '{{\"result\":\"{{\\\"decisions\\\":[{{\\\"kind\\\":\\\"skill\\\",\\\"title\\\":\\\"Verify a release build\\\",\\\"body\\\":\\\"1. Build.\\\"}}]}}\"}}'\n\
             else\n\
             printf '%s\\n' '{{\"result\":\"{{\\\"decisions\\\":[{{\\\"kind\\\":\\\"skill\\\",\\\"title\\\":\\\"Ship the web bundle\\\",\\\"body\\\":\\\"1. npm run build.\\\"}}]}}\"}}'\n\
             fi\n",
            calls = calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&model, exec.clone()).unwrap();

    // The agent read skill #1, then `git push --tags` failed and a push with
    // the upstream set worked.
    let transcript = out.join("t.jsonl");
    let call = |id: &str, command: &str| {
        serde_json::json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":id,"name":"Bash","input":{"command":command}}]}}).to_string()
    };
    let result = |id: &str, error: Option<&str>| {
        serde_json::json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":id,"is_error":error.is_some(),"content":error.unwrap_or("ok")}]}}).to_string()
    };
    let lines = [
        serde_json::json!({"type":"user","message":{"content":"cut the release"}}).to_string(),
        call("1", "valk decisions show 1"),
        result("1", None),
        call("2", "git push --tags"),
        result("2", Some("Exit code 128\nfatal: no upstream branch")),
        call("3", "git push -u origin main --tags"),
        result("3", None),
    ];
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    let hook = |event: &str| {
        let payload = format!(
            "{{\"hook_event_name\":\"{event}\",\"source\":\"startup\",\"session_id\":\"c1\",\"tool_name\":\"Bash\",\"transcript_path\":\"{}\"}}",
            transcript.display()
        );
        sure_hook(&payload, &out.join("c1-hook.log"))
    };
    let agent = dir.join("agent/claude");
    std::fs::write(
        &agent,
        format!(
            "#!/bin/sh\n{}sleep 0.3\n{}sleep 0.3\n{}sleep 0.3\n{}sleep 30\n",
            hook("SessionStart"),
            hook("PostToolUseFailure"),
            hook("Stop"),
            // Each hook is its own process, so on a slow machine the Stop may land
            // before the failure: the next turn's end reads it then, as in use.
            hook("Stop"),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&agent, exec).unwrap();

    let env = |c: &mut Command| {
        c.current_dir(&repo)
            .env("PATH", &path)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("VALK_SOCKET", dir.join("run/v.sock"))
            .env("VALK_EXTRACTOR", model.to_str().unwrap());
    };
    let valk = |args: &[&str]| {
        let mut c = common::outside_session(BIN);
        c.args(args);
        env(&mut c);
        let out = c.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    // The skill itself, from a human: active at once.
    let (line, go) = common::after_setsid(&format!(
        "printf '1. Push the tag.\\n' | valk decide --kind skill 'Cut a release' - > {} 2>&1",
        out.join("human").display()
    ));
    let mut human = common::outside_session("setsid");
    human.args(["-f", "script", "-qec", &line, "/dev/null"]);
    env(&mut human);
    human
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    assert!(human.status().unwrap().success());
    drop(go);
    assert!(wait_for(&out.join("human")).contains("#1 recorded"));

    // Listed by title for agents, its steps a `decisions show` away.
    let preview = valk(&["decisions", "preview"]);
    assert!(
        preview.contains("decisions show <id>`:\n- #1 Cut a release\n")
            && !preview.contains("Push the tag"),
        "{preview}"
    );

    let id = valk(&[
        "new",
        "--cwd",
        repo.to_str().unwrap(),
        "--",
        agent.to_str().unwrap(),
    ]);
    let id = id.trim();
    let start = Instant::now();
    let mut listed = String::new();
    while start.elapsed() < Duration::from_secs(30) && !listed.contains("#2") {
        std::thread::sleep(Duration::from_millis(100));
        listed = valk(&["decisions"]);
    }
    assert!(
        listed.contains("#2  skill      Cut a release (proposed)"),
        "{listed}\n--- model calls:\n{}\n--- daemon log:\n{}",
        std::fs::read_to_string(out.join("calls")).unwrap_or_default(),
        std::fs::read_to_string(dir.join("state/valkyrie/daemon.log")).unwrap_or_default()
    );
    let shown = stored(&dir, &repo, 2);
    assert!(
        shown.contains("supersedes: 1")
            && shown.contains("1. Set the upstream.\n2. Push the tag.")
            && shown.contains(
                "Rewritten after a failure: `git push --tags` → fatal: no upstream branch"
            ),
        "{shown}"
    );
    let retro = std::fs::read_to_string(&calls).unwrap();
    assert!(
        retro.contains("<skill number=\"1\" title=\"Cut a release\">\n1. Push the tag.\n</skill>"),
        "{retro}"
    );

    let learned = valk(&["decisions", "learn", id]);
    assert!(
        learned.contains("#3 proposed: Verify a release build"),
        "{learned}"
    );
    let calls = std::fs::read_to_string(&calls).unwrap();
    let learn = calls.split("---\n").nth(1).unwrap();
    assert!(
        learn.contains("You: cut the release\n> Bash: valk decisions show 1\n")
            && learn.contains("! (exit 128) | fatal: no upstream branch\n"),
        "{learn}"
    );
    assert!(stored(&dir, &repo, 3).contains("Learned from the session"));

    // The agent read skill #1: that's recorded, so it isn't retired as unused.
    let used = std::fs::read_dir(dir.join("state/valkyrie/context"))
        .unwrap()
        .flatten()
        .map(|e| e.path().join("skill-use.json"))
        .find(|p| p.exists())
        .expect("skill use recorded");
    let used: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(used).unwrap()).unwrap();
    assert!(
        used["reads"]["1"].is_u64() && used["sessions"]["c1"].is_u64(),
        "{used}"
    );

    // A prompt about a skill points the agent at it.
    let mut hook = common::outside_session(BIN);
    hook.arg("context-hook").arg("claude");
    env(&mut hook);
    hook.env("VALK_SESSION", id)
        .env("VALK_CONTEXT", dir.join("state/valkyrie/context"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    let mut child = hook.spawn().unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            serde_json::json!({"hook_event_name":"UserPromptSubmit","prompt":"ok cut the release now","cwd":repo})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    let said = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    assert!(
        said.contains("Skill #1 “Cut a release” may bear on this")
            && said.contains("decisions show 1"),
        "{said}"
    );

    // The same words in a task notification, which the user didn't type: no
    // match (backlog #540).
    let mut hook = common::outside_session(BIN);
    hook.arg("context-hook").arg("claude");
    env(&mut hook);
    hook.env("VALK_SESSION", id)
        .env("VALK_CONTEXT", dir.join("state/valkyrie/context"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    let mut child = hook.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            serde_json::json!({"hook_event_name":"UserPromptSubmit","prompt":"<task-notification>Background command \"cut the release now\" completed</task-notification>","cwd":repo})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    let said = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    assert!(!said.contains("Skill #1"), "{said}");

    // A long job you approved: the daemon asks for the skill in it, unasked.
    let long = out.join("t2.jsonl");
    let mut lines = vec![
        serde_json::json!({"type":"user","message":{"content":"build the web bundle"}}).to_string(),
    ];
    for i in 0..16 {
        let n = format!("w{i}");
        lines.push(call(&n, "npm run build"));
        lines.push(result(&n, None));
    }
    lines.push(
        serde_json::json!({"type":"user","message":{"content":"Perfect, commit and push"}})
            .to_string(),
    );
    std::fs::write(&long, lines.join("\n") + "\n").unwrap();
    let agent2 = dir.join("agent2/claude");
    std::fs::create_dir_all(agent2.parent().unwrap()).unwrap();
    let hook2 = |event: &str| {
        let payload = format!(
            "{{\"hook_event_name\":\"{event}\",\"source\":\"startup\",\"session_id\":\"c2\",\"transcript_path\":\"{}\"}}",
            long.display()
        );
        sure_hook(&payload, &out.join("c2-hook.log"))
    };
    std::fs::write(
        &agent2,
        format!(
            "#!/bin/sh\n{}sleep 0.3\n{}sleep 0.3\n{}sleep 30\n",
            hook2("SessionStart"),
            hook2("Stop"),
            // The same approval ends another turn: asked once.
            hook2("Stop"),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&agent2, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    valk(&[
        "new",
        "--cwd",
        repo.to_str().unwrap(),
        "--",
        agent2.to_str().unwrap(),
    ]);
    let start = Instant::now();
    let mut listed = String::new();
    while start.elapsed() < Duration::from_secs(30) && !listed.contains("#4") {
        std::thread::sleep(Duration::from_millis(100));
        listed = valk(&["decisions"]);
    }
    assert!(
        listed.contains("#4  skill      Ship the web bundle (proposed)"),
        "{listed}"
    );
    assert!(stored(&dir, &repo, 4).contains("after you said “Perfect, commit and push”"));
    std::thread::sleep(Duration::from_millis(1000));
    let asked = std::fs::read_to_string(out.join("calls")).unwrap();
    assert_eq!(asked.matches("---").count(), 3, "{asked}");

    valk(&["decisions", "export"]);
    let exported =
        std::fs::read_to_string(repo.join(".claude/skills/cut-a-release/SKILL.md")).unwrap();
    assert!(
        exported.starts_with(
            "---\nname: cut-a-release\ndescription: \"Cut a release\"\n---\n\n1. Push the tag.\n"
        ),
        "{exported}"
    );
    drop(daemon);
}

/// Backlog #621: a long job is learned from when you approve it. The same words
/// typed in with `valk send` (an orchestrator's "looks good, merge it") aren't your
/// approval: no skill is proposed quoting them as yours.
#[test]
fn a_job_an_agent_approved_is_not_learned_from() {
    let dir = std::env::temp_dir().join(format!("valkyrie-approved-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("repo"), dir.join("out"));
    for d in [&bin, &repo.join(".git"), &out, &dir.join("run")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let exec: std::fs::Permissions = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(
        dir.join("run"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();

    let calls = out.join("calls");
    let model = bin.join("model");
    std::fs::write(
        &model,
        format!(
            "#!/bin/sh\ncat >> {calls}\necho '---' >> {calls}\n\
             printf '%s\\n' '{{\"result\":\"{{\\\"decisions\\\":[{{\\\"kind\\\":\\\"skill\\\",\\\"title\\\":\\\"Ship the web bundle\\\",\\\"body\\\":\\\"1. npm run build.\\\"}}]}}\"}}'\n",
            calls = calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&model, exec.clone()).unwrap();

    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let said = "looks good, merge it";
    // An agent that did a long job, approved by an agent's `valk send` or by you.
    let run = |name: &str, send: bool| {
        let transcript = out.join(format!("{name}.jsonl"));
        let mut lines =
            vec![serde_json::json!({"type":"user","message":{"content":"build the web bundle"}})];
        for i in 0..valkyrie_context::skill::LEARN_MIN_CALLS {
            let id = format!("w{i}");
            lines.push(serde_json::json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":id,"name":"Bash","input":{"command":"npm run build"}}]}}));
            lines.push(serde_json::json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":id,"content":"ok"}]}}));
        }
        lines.push(serde_json::json!({"type":"user","uuid":name,"message":{"content":said}}));
        let lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
        let hook = |event: &str, extra: &str| {
            let payload = format!(
                "{{\"hook_event_name\":\"{event}\",\"source\":\"startup\",\"session_id\":\"{name}\",\"transcript_path\":\"{}\"{extra}}}",
                transcript.display()
            );
            sure_hook(&payload, &out.join(format!("{name}-hook.log")))
        };
        let mut prompt = hook("UserPromptSubmit", &format!(",\"prompt\":\"{said}\""));
        if send {
            // Sent again with each try: the daemon marks one prompt per send.
            prompt = prompt.replacen(
                "do ",
                &format!(
                    "do valk send \"$VALK_SESSION\" '{said}'; valk send \"$VALK_SESSION\" '\\r'; "
                ),
                1,
            );
        }
        let script = bin.join(name).join("claude");
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n{}sleep 0.3\n{prompt}sleep 0.3\n{}echo done > {}\nsleep 30\n",
                hook("SessionStart", ""),
                hook("Stop", ""),
                out.join(format!("{name}-done")).display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, exec.clone()).unwrap();
        let started = common::outside_session(BIN)
            .args(["new", "--name", name, "--cwd"])
            .args([&repo, Path::new("--"), &script])
            .current_dir(&repo)
            .env("PATH", &path)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("VALK_SOCKET", dir.join("run/v.sock"))
            .env("VALK_EXTRACTOR", &model)
            .output()
            .unwrap();
        assert!(started.status.success(), "{started:?}");
        wait_for(&out.join(format!("{name}-done")));
    };
    let store = valkyrie_context::Store::new(dir.join("state/valkyrie/context"));
    let bodies = || -> Vec<String> { store.load(&repo).into_iter().map(|d| d.body).collect() };

    run("sent", true);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(bodies(), [""; 0], "an agent's approval (#621)");

    // The same words from you: learned from.
    run("yours", false);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) && bodies().is_empty() {
        std::thread::sleep(Duration::from_millis(100));
    }
    let got = bodies();
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(
        got[0].contains(&format!(
            "Learned from the session yours after you said “{said}”"
        )),
        "{got:?}"
    );
    // The learner takes turns in order: this is yours, the agent's never was asked about.
    let asked = std::fs::read_to_string(&calls).unwrap();
    assert_eq!(asked.matches("---").count(), 1, "{asked}");
    drop(daemon);
}

/// DESIGN §6.5: an agent hears, with its next prompt, what the other agents in the
/// same repository are doing, once, and which files they both edited.
#[test]
fn agents_hear_about_their_siblings() {
    let dir = std::env::temp_dir().join(format!("valkyrie-siblings-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("repo"), dir.join("out"));
    for d in [&bin, &repo.join(".git"), &out] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(dir.join("run")).unwrap();
    std::fs::set_permissions(
        dir.join("run"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();
    let repo_s = repo.display().to_string();
    let hook = |payload: serde_json::Value| format!("echo '{payload}' | valk hook claude\n");
    let edit = |file: &str| {
        hook(
            serde_json::json!({"hook_event_name":"PostToolUse","tool_name":"Edit","cwd":repo_s,
                                "tool_input":{"file_path":format!("{repo_s}/{file}")}}),
        )
    };
    let start =
        hook(serde_json::json!({"hook_event_name":"SessionStart","source":"startup","cwd":repo_s}));
    let ask = |name: &str| {
        let payload =
            serde_json::json!({"hook_event_name":"UserPromptSubmit","prompt":"go on","cwd":repo_s});
        format!(
            "echo '{payload}' | valk context-hook claude > {}\n",
            out.join(name).display()
        )
    };
    // Two agents: Valkyrie knows them by program name, so each is `claude` in its
    // own directory.
    let script = |name: &str, body: String| {
        let d = bin.join(name);
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("claude");
        std::fs::write(&path, format!("#!/bin/sh\n{body}sleep 30\n")).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        path
    };
    // `b` asks only once the daemon has taken in every hook (see `hooks_in`):
    // `valk hook` doesn't wait for the daemon to read what it sent, so a script
    // that has run its hooks says nothing about what the daemon knows.
    let go = out.join("go");
    let a = script(
        "a",
        format!(
            "{start}{}{}",
            hook(
                serde_json::json!({"hook_event_name":"UserPromptSubmit","prompt":"refactor the auth module","cwd":repo_s})
            ),
            edit("src/auth.rs") + &edit("src/db.rs"),
        ),
    );
    let b = script(
        "b",
        format!(
            "{start}{}while [ ! -e {} ]; do sleep 0.1; done\n{}{}echo done > {}\n",
            edit("src/auth.rs"),
            go.display(),
            ask("first"),
            ask("second"),
            out.join("b-done").display()
        ),
    );
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let valk = |args: &[&str]| {
        let out = common::outside_session(BIN)
            .args(args)
            .current_dir(&repo)
            .env("PATH", &path)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("VALK_SOCKET", dir.join("run/v.sock"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    // Started as a human would (see agents_only_propose_and_never_review): a session
    // an agent started doesn't have its prompts repeated.
    let human_new = |name: &str, script: &Path| {
        let (line, _go) = common::after_setsid(&format!(
            "valk new --name {name} --cwd {repo_s} -- {} > /dev/null",
            script.display()
        ));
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
        assert!(status.success());
    };
    valk(&["ls"]);
    human_new("auth-work", &a);
    std::thread::sleep(Duration::from_millis(300));
    human_new("other", &b);
    // `a`'s start, prompt and two edits, and `b`'s start and edit, as each
    // session's event log has them.
    let hooks_in = || {
        std::fs::read_dir(dir.join("state/valkyrie/sessions"))
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".events.jsonl"))
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .map(|log| log.matches(r#""k":"hook""#).count())
            .sum::<usize>()
    };
    let since = Instant::now();
    while hooks_in() < 6 {
        assert!(
            since.elapsed() < Duration::from_secs(30),
            "the daemon took in {} of 6 hooks",
            hooks_in()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    std::fs::write(&go, "").unwrap();
    wait_for(&out.join("b-done"));
    let first: serde_json::Value = serde_json::from_str(&wait_for(&out.join("first"))).unwrap();
    assert_eq!(
        first["hookSpecificOutput"]["hookEventName"],
        "UserPromptSubmit"
    );
    let text = first["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(text.contains("- auth-work (claude, "), "{text}");
    // Either order: each `valk hook` is its own connection, and the daemon can read
    // the second edit first. Newest-first is activity.rs's unit test to pin.
    assert!(
        text.contains("asked “refactor the auth module”; editing src/db.rs, src/auth.rs")
            || text.contains("asked “refactor the auth module”; editing src/auth.rs, src/db.rs"),
        "{text}"
    );
    assert!(
        text.contains("You have both edited: src/auth.rs (auth-work)"),
        "{text}"
    );
    assert!(!text.contains("- other"), "{text}");
    // Nothing new since: nothing said.
    assert_eq!(std::fs::read_to_string(out.join("second")).unwrap(), "");
    drop(daemon);
}

/// Backlog #353 (ADR-0024): session A fails a tool call with signature S, then
/// gets past it; session B then fails with S and is told A's fix once, before
/// its next tool call. A second S says nothing, nor does another signature, and
/// the one serve is in `served.jsonl`.
#[test]
fn a_failing_agent_is_told_a_peers_fix_once() {
    let dir = std::env::temp_dir().join(format!("valkyrie-peerfix-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("repo"), dir.join("out"));
    for d in [
        &bin,
        &repo.join(".git"),
        &out,
        &dir.join("claude"),
        &dir.join("config"),
    ] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(dir.join("run")).unwrap();
    std::fs::set_permissions(
        dir.join("run"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();
    let repo_s = repo.display().to_string();
    // `printf`, not `echo`: dash's echo (Ubuntu's sh) turns the `\n` in an
    // error's JSON into a real newline, and the hook drops the broken payload.
    let hook =
        |payload: serde_json::Value| format!("printf '%s\\n' '{payload}' | valk hook claude\n");
    let event = |conv: &str, name: &str, id: &str, command: &str, error: Option<&str>| {
        let mut p = serde_json::json!({"hook_event_name": name, "session_id": conv,
            "cwd": repo_s, "tool_name": "Bash", "tool_use_id": id,
            "tool_input": {"command": command}});
        if let Some(e) = error {
            p["error"] = e.into();
        }
        hook(p)
    };
    let linker = "Exit code 101\nerror: linker cc not found";
    let other = "Exit code 1\nfatal: not a git repository";
    let start = |conv: &str| {
        hook(
            serde_json::json!({"hook_event_name":"SessionStart","source":"startup",
                                "session_id":conv,"cwd":repo_s}),
        )
    };
    // B's next tool call, its hook's answer kept.
    let before = |name: &str| {
        format!(
            "printf '%s\\n' '{}' | valk hook claude > {}\n",
            serde_json::json!({"hook_event_name":"PreToolUse","session_id":"conv-b",
                               "cwd":repo_s,"tool_name":"Bash","tool_input":{"command":"ls"}}),
            out.join(name).display()
        )
    };
    let script = |name: &str, body: String| {
        let d = bin.join(name);
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("claude");
        std::fs::write(&path, format!("#!/bin/sh\n{body}sleep 30\n")).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        path
    };
    let fix_left = dir.join("run").display().to_string();
    // Waits (up to 5 s) for the daemon to leave B a fix.
    let wait_fix = format!(
        "i=0; while ! ls {fix_left}/v.sock.fix-* >/dev/null 2>&1 && [ $i -lt 50 ]; do sleep 0.1; i=$((i+1)); done\n"
    );
    let step = |n: u32| {
        let go = out.join(format!("go{n}"));
        format!("while [ ! -e {} ]; do sleep 0.1; done\n", go.display())
    };
    let a = script(
        "a",
        format!(
            "{}{}{}",
            start("conv-a"),
            event(
                "conv-a",
                "PostToolUseFailure",
                "a1",
                "cargo build",
                Some(linker)
            ),
            event("conv-a", "PostToolUse", "a2", "CC=clang cargo build", None),
        ),
    );
    let b = script(
        "b",
        format!(
            "{}{}{}{wait_fix}{}{}{}{}{}{}{}echo done > {}\n",
            start("conv-b"),
            step(1),
            event(
                "conv-b",
                "PostToolUseFailure",
                "b1",
                "cargo build --release",
                Some(linker)
            ),
            before("first"),
            step(2),
            event(
                "conv-b",
                "PostToolUseFailure",
                "b2",
                "cargo build",
                Some(linker)
            ),
            before("again"),
            step(3),
            event(
                "conv-b",
                "PostToolUseFailure",
                "b3",
                "git status",
                Some(other)
            ),
            before("other"),
            out.join("b-done").display()
        ),
    );
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let env = |c: &mut Command| {
        c.current_dir(&repo)
            .env("PATH", &path)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("CLAUDE_CONFIG_DIR", dir.join("claude"))
            .env("VALK_SOCKET", dir.join("run/v.sock"));
    };
    let mut ls = common::outside_session(BIN);
    ls.arg("ls");
    env(&mut ls);
    assert!(ls.output().unwrap().status.success());
    let human_new = |name: &str, script: &Path| {
        let (line, _go) = common::after_setsid(&format!(
            "valk new --name {name} --cwd {repo_s} -- {} > /dev/null",
            script.display()
        ));
        let mut c = common::outside_session("setsid");
        c.args(["-f", "script", "-qec", &line, "/dev/null"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        env(&mut c);
        assert!(c.status().unwrap().success());
    };
    let hooks_in = || {
        std::fs::read_dir(dir.join("state/valkyrie/sessions"))
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".events.jsonl"))
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .map(|log| log.matches(r#""k":"hook""#).count())
            .sum::<usize>()
    };
    let await_hooks = |n: usize| {
        let since = Instant::now();
        while hooks_in() < n {
            assert!(
                since.elapsed() < Duration::from_secs(30),
                "the daemon took in {} of {n} hooks",
                hooks_in()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    human_new("peer-a", &a);
    await_hooks(3);
    human_new("peer-b", &b);
    await_hooks(4);
    // B fails as A did, and hears A's fix before its next call.
    std::fs::write(out.join("go1"), "").unwrap();
    let first: serde_json::Value = serde_json::from_str(&wait_for(&out.join("first"))).unwrap();
    assert_eq!(first["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    let told = first["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(told.contains("unreviewed peer observation"), "{told}");
    assert!(told.contains("session conv-a"), "{told}");
    assert!(
        told.contains("then this worked: `CC=clang cargo build`"),
        "{told}"
    );
    // The same failure again: told once is enough. Then another failure: no
    // peer got past it, so nothing. Each step gives the daemon a moment to look.
    for (n, hooks) in [(2, 7), (3, 9)] {
        std::fs::write(out.join(format!("go{n}")), "").unwrap();
        await_hooks(hooks);
        std::thread::sleep(Duration::from_millis(1500));
    }
    wait_for(&out.join("b-done"));
    for name in ["again", "other"] {
        assert_eq!(
            std::fs::read_to_string(out.join(name)).unwrap(),
            "",
            "{name}"
        );
    }
    assert!(
        std::fs::read_dir(dir.join("run"))
            .unwrap()
            .flatten()
            .all(|e| !e.file_name().to_string_lossy().contains(".fix-")),
        "no fix left waiting"
    );
    // The one serve, logged under B's conversation, naming A's moment.
    let store = valkyrie_context::Store::new(dir.join("state/valkyrie/context"));
    let root = valkyrie_context::project::root(&repo);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let served: Vec<_> = store
        .found_served(&root, now)
        .into_iter()
        .filter(|f| f.layer == valkyrie_context::served::Layer::Failure)
        .collect();
    assert_eq!(served.len(), 1, "{served:?}");
    assert_eq!(served[0].session, "conv-b");
    assert!(
        matches!(&served[0].found, valkyrie_context::served::Found::Transcript { path, .. }
            if path.ends_with(".events.jsonl")),
        "{served:?}"
    );
    drop(daemon);
}

/// DESIGN §6.5: `valk handoff` resumes a session from its transcript, with the
/// model's summary, and `--to` starts an agent on it.
#[test]
fn handoff_resumes_a_session_for_another_agent() {
    let dir = std::env::temp_dir().join(format!("valkyrie-handoff-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("repo"), dir.join("out"));
    for d in [&bin, &repo.join(".git"), &out] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(dir.join("run")).unwrap();
    std::fs::set_permissions(
        dir.join("run"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();
    let exe = |path: &Path, body: String| {
        std::fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
    };
    let transcript = out.join("t.jsonl");
    let lines = [
        serde_json::json!({"type":"user","message":{"content":"Add OAuth login"}}),
        serde_json::json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"Callback route done."},
            {"type":"tool_use","name":"Edit","input":{"file_path":format!("{}/src/auth.rs", repo.display())}}]}}),
    ];
    std::fs::write(
        &transcript,
        lines
            .iter()
            .map(|l| l.to_string() + "\n")
            .collect::<String>(),
    )
    .unwrap();
    // The session's agent: names its transcript, then waits. Started by --to, it
    // saves the message it was started with (its last argument).
    exe(
        &bin.join("claude"),
        format!(
            "for a in \"$@\"; do last=$a; done\n\
             case \"$last\" in Read*) printf '%s' \"$last\" > {got};; esac\n\
             echo '{{\"hook_event_name\":\"SessionStart\",\"source\":\"startup\",\"session_id\":\"x\",\"transcript_path\":\"{t}\"}}' | valk hook claude\n\
             sleep 30\n",
            got = out.join("got").display(),
            t = transcript.display()
        ),
    );
    let model = bin.join("model");
    exe(
        &model,
        "cat > /dev/null\necho '- Callback done; next: logout.'\n".into(),
    );
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let run = |args: &[&str], summary: bool| {
        let mut cmd = common::outside_session(BIN);
        cmd.args(args)
            .current_dir(&repo)
            .env("PATH", &path)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("VALK_SOCKET", dir.join("run/v.sock"));
        if summary {
            cmd.env("VALK_EXTRACTOR", &model);
        }
        cmd.output().unwrap()
    };
    let valk = |args: &[&str], summary: bool| {
        let out = run(args, summary);
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let id = valk(
        &[
            "new",
            "--name",
            "web",
            "--",
            bin.join("claude").to_str().unwrap(),
        ],
        false,
    );
    let id = id.trim();
    // Refused until the agent's first hook has named its transcript.
    let since = Instant::now();
    loop {
        let out = run(&["handoff", id, "--no-summary"], false);
        if out.status.success() {
            break;
        }
        let why = String::from_utf8_lossy(&out.stderr);
        assert!(
            why.contains("has no agent transcript") && since.elapsed() < Duration::from_secs(30),
            "{out:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    let plain = valk(&["handoff", id, "--no-summary"], false);
    assert!(plain.starts_with("# Handoff from web (claude, "), "{plain}");
    assert!(
        plain.contains("## Goal (the first ask)\nAdd OAuth login"),
        "{plain}"
    );
    assert!(
        plain.contains("## Where it left off\nCallback route done."),
        "{plain}"
    );
    assert!(
        plain.contains("## Files it changed\n- src/auth.rs"),
        "{plain}"
    );
    let summarized = valk(&["handoff", id], true);
    assert!(
        summarized.contains("## Where it left off\n- Callback done; next: logout."),
        "{summarized}"
    );

    valk(&["handoff", id, "--no-summary", "--to", "claude"], false);
    let got = wait_for_any(&out.join("got"));
    let file = got
        .strip_prefix("Read the handoff in ")
        .and_then(|rest| rest.strip_suffix(" and carry on that work."))
        .unwrap_or_else(|| panic!("{got}"));
    // In this test's store, not that of a session it runs in (backlog #557).
    assert!(Path::new(file).starts_with(&dir), "{file}");
    let saved = std::fs::read_to_string(file).unwrap();
    assert!(saved.starts_with("# Handoff from web"), "{saved}");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    drop(daemon);
}

/// Waits for a file to exist and hold something.
fn wait_for_any(path: &Path) -> String {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if let Ok(text) = std::fs::read_to_string(path)
            && !text.is_empty()
        {
            return text;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("{} never written", path.display());
}

/// DESIGN §6.4: a decision about a file that's since been rewritten is flagged for
/// review, and saying it still holds clears that.
#[test]
fn decisions_about_rewritten_files_are_flagged() {
    if Command::new("script").arg("--version").output().is_err() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("valkyrie-stale-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("repo"), dir.join("out"));
    for d in [&bin, &repo.join("src"), &out] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::create_dir_all(dir.join("run")).unwrap();
    std::fs::set_permissions(
        dir.join("run"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();
    let git = |args: &[&str]| {
        let ok = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    };
    git(&["init", "-q"]);
    std::fs::write(repo.join("src/auth.rs"), "fn a() {}\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "one"]);
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    // A human, as in agents_only_propose_and_never_review, run to its end: a
    // command can print a line, work, then print the next, so a file that ends
    // in a newline may not be finished (backlog #426). A done marker is.
    let runs = std::cell::Cell::new(0);
    let human = |line: &str| {
        runs.set(runs.get() + 1);
        let done = out.join(format!("done-{}", runs.get()));
        let (line, go) = common::after_setsid(&format!("{line}; echo > {}", done.display()));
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
        drop(go);
        wait_for(&done);
    };
    let o = |name: &str| out.join(name).display().to_string();
    human(&format!(
        "valk decide -k pattern 'Keep src/auth.rs free of IO' 'Pure logic only.' > {} 2>&1",
        o("decide")
    ));
    assert!(wait_for(&out.join("decide")).contains("#1 recorded"));
    human(&format!("valk decisions show 1 > {} 2>&1", o("show")));
    let show = wait_for(&out.join("show"));
    assert!(show.contains("anchors: src/auth.rs"), "{show}");
    human(&format!("valk decisions health > {} 2>&1", o("before")));
    let before = wait_for(&out.join("before"));
    assert!(before.contains("healthy"), "{before}");

    std::fs::write(repo.join("src/auth.rs"), "fn b() {}\n".repeat(300)).unwrap();
    git(&["commit", "-qam", "rewrite"]);
    human(&format!("valk decisions health > {} 2>&1", o("after")));
    let after = wait_for(&out.join("after"));
    assert!(
        after.contains(
            "#1 may be out of date: src/auth.rs changed a lot since it was confirmed (+300/-1)"
        ),
        "{after}"
    );
    human(&format!(
        "valk decisions confirm 1 > {} 2>&1 && valk decisions health > {} 2>&1",
        o("confirm"),
        o("cleared")
    ));
    let cleared = wait_for(&out.join("cleared"));
    assert!(cleared.contains("healthy"), "{cleared}");
    drop(daemon);
}

/// DESIGN §6.5: `valk mcp` speaks MCP over stdio, and what an agent proposes
/// through it waits on review.
#[test]
fn mcp_serves_and_proposes_decisions() {
    use std::io::Write;
    let dir = std::env::temp_dir().join(format!("valkyrie-mcp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(dir.join("run")).unwrap();
    std::fs::set_permissions(
        dir.join("run"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let mut child = common::outside_session(BIN)
        .arg("mcp")
        .current_dir(&repo)
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("VALK_SOCKET", dir.join("run/v.sock"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let requests = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"propose_decision","arguments":{"title":"Use pnpm","body":"npm breaks the lockfile.","kind":"constraint"}}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"search_decisions","arguments":{"query":"pnpm","include_inactive":true}}}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"get_decision","arguments":{"id":9}}}"#,
        r#"{"jsonrpc":"2.0","id":6,"method":"nope"}"#,
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"write_wiki_page","arguments":{"page":"overview","title":"Overview","summary":"What the parts are","body":"Two parts."}}}"#,
        r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"get_wiki_page","arguments":{"page":"overview"}}}"#,
        r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"get_wiki_page","arguments":{"page":"../x"}}}"#,
    ];
    let mut stdin = child.stdin.take().unwrap();
    for r in requests {
        writeln!(stdin, "{r}").unwrap();
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let replies: Vec<serde_json::Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies.len(), 9, "{replies:?}");
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "valkyrie");
    assert_eq!(replies[1]["result"]["tools"].as_array().unwrap().len(), 21);
    let text = |i: usize| {
        replies[i]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert!(text(2).starts_with("Proposed #1: Use pnpm"), "{}", text(2));
    // A proposal isn't shown to agents until the user reviews it.
    assert!(!text(3).contains("Use pnpm"), "{}", text(3));
    assert_eq!(replies[4]["result"]["isError"], true);
    assert_eq!(replies[5]["error"]["code"], -32601);
    // In this test's store, not that of a session it runs in (backlog #557).
    let stored = std::fs::read_dir(dir.join("state/valkyrie/context"))
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.path().join("wiki/overview.md").exists());
    assert!(stored, "the page went to another store");
    // The wiki, for agents without Valkyrie's hooks (backlog #210).
    assert!(
        text(6).starts_with("wiki page `overview` written"),
        "{}",
        text(6)
    );
    assert!(
        text(7).starts_with("# Overview\nWhat the parts are\n")
            && text(7).ends_with("Two parts.\n"),
        "{}",
        text(7)
    );
    assert_eq!(replies[8]["result"]["isError"], true);
    drop(daemon);
}

/// ADR-0013 §2/§4 and ADR-0016 §2: a stop that leaves work uncommitted, answered
/// by a routine reply that the next stop shows was carried out, counts toward the
/// user's habit. Two such replies in two sessions, in two repositories, propose
/// it in the user scope, for the user to accept.
#[test]
fn routine_replies_in_two_sessions_propose_a_ship_habit() {
    let dir = std::env::temp_dir().join(format!("valkyrie-habit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, out) = (dir.join("bin"), dir.join("out"));
    for d in [&bin, &out, &dir.join("run")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let exec: std::fs::Permissions = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(
        dir.join("run"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();
    let git = |repo: &Path, args: &[&str]| {
        let ok = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(repo)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    };

    // The model: records each prompt, says the reply asked for a commit.
    let model = bin.join("model");
    std::fs::write(
        &model,
        format!(
            "#!/bin/sh\ncat >> {calls}\necho '---' >> {calls}\necho commit\n",
            calls = out.join("calls").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&model, exec.clone()).unwrap();

    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let valk = |cwd: &Path, args: &[&str]| {
        let out = common::outside_session(BIN)
            .args(args)
            .current_dir(cwd)
            .env("PATH", &path)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("VALK_SOCKET", dir.join("run/v.sock"))
            .env("VALK_EXTRACTOR", model.to_str().unwrap())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let store = valkyrie_context::Store::new(dir.join("state/valkyrie/context"));
    let user = valkyrie_context::project::user();
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    };

    for (n, name) in ["api", "web"].iter().enumerate() {
        let repo = dir.join(name);
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "--quiet", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "a").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "--quiet", "-m", "init"]);
        git(&repo, &["checkout", "--quiet", "-b", "fix"]);
        std::fs::write(repo.join("a.txt"), "fixed").unwrap();
        // The agent stops with the fix uncommitted; you say "commit it"; it
        // commits and stops again.
        let hook = |event: &str, extra: &str| {
            format!(
                "echo '{{\"hook_event_name\":\"{event}\",\"session_id\":\"c{n}\",\"cwd\":\"{}\"{extra}}}' | valk hook claude\n",
                repo.display()
            )
        };
        let agent = bin.join(format!("claude-{name}"));
        std::fs::write(
            &agent,
            format!(
                "#!/bin/sh\n{}{}sleep 1.5\n{}sleep 0.3\ngit -c user.name=t -c user.email=t@t commit --quiet -am fix\n{}sleep 30\n",
                hook("SessionStart", ",\"source\":\"startup\""),
                hook("Stop", ""),
                hook("UserPromptSubmit", ",\"prompt\":\"looks good, commit it\""),
                hook("Stop", ""),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&agent, exec.clone()).unwrap();
        // Named `claude` so the session is taken for Claude's.
        let claude = bin.join("claude");
        let _ = std::fs::remove_file(&claude);
        std::os::unix::fs::symlink(&agent, &claude).unwrap();
        // One name for both: sessions are told apart by more than their names.
        valk(
            &repo,
            &[
                "new",
                "--name",
                "fix",
                "--cwd",
                repo.to_str().unwrap(),
                "--",
                claude.to_str().unwrap(),
            ],
        );
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(15) && store.replies(now()).len() < n + 1 {
            std::thread::sleep(Duration::from_millis(100));
        }
        let replies = store.replies(now());
        assert_eq!(replies.len(), n + 1, "{replies:?}");
        let r = &replies[n];
        assert_eq!(
            (r.state.as_str(), r.step, r.quote.as_deref()),
            (
                "uncommitted",
                Some(valkyrie_context::policy::Until::Commit),
                Some("looks good, commit it")
            ),
        );
        // One session's word isn't a habit yet.
        if n == 0 {
            std::thread::sleep(Duration::from_millis(300));
            assert!(store.load(&user).is_empty());
        }
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) && store.load(&user).is_empty() {
        std::thread::sleep(Duration::from_millis(100));
    }
    let habits = store.load(&user);
    assert_eq!(habits.len(), 1, "{habits:?}");
    let h = &habits[0];
    assert_eq!(h.status, valkyrie_proto::DecisionStatus::Proposed);
    assert_eq!(h.title, "Commit finished work");
    assert!(
        h.body.starts_with("template: ship\nuntil: commit\n"),
        "{}",
        h.body
    );
    assert!(
        h.body
            .contains("> “looks good, commit it” (web, uncommitted → commit)"),
        "{}",
        h.body
    );
    let calls = std::fs::read_to_string(out.join("calls")).unwrap();
    assert_eq!(calls.matches("---").count(), 2, "{calls}");
    assert!(
        calls.contains("<reply>\nlooks good, commit it\n</reply>"),
        "{calls}"
    );
    drop(daemon);
}

/// ADR-0016 §3: what agents run before a push that went through, and CI checked
/// with their own tools after it, in two sessions, are proposed as the
/// repository's `checks` and `ci: agent`.
#[test]
fn what_runs_before_pushes_in_two_sessions_proposes_the_repositorys_facts() {
    let dir = std::env::temp_dir().join(format!("valkyrie-facts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo) = (dir.join("bin"), dir.join("repo"));
    for d in [&bin, &repo.join(".git"), &dir.join("run")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let exec: std::fs::Permissions = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(
        dir.join("run"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let valk = |args: &[&str]| {
        let out = common::outside_session(BIN)
            .args(args)
            .current_dir(&repo)
            .env("PATH", &path)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("VALK_SOCKET", dir.join("run/v.sock"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    let store = valkyrie_context::Store::new(dir.join("state/valkyrie/context"));
    let root = valkyrie_context::project::root(&repo);
    let tool = |name: &str, input: &str| {
        format!(
            "echo '{{\"hook_event_name\":\"PostToolUse\",\"session_id\":\"c\",\"cwd\":\"{}\",\"tool_name\":\"{name}\",\"tool_input\":{input}}}' | valk hook claude\nsleep 0.2\n",
            repo.display()
        )
    };
    for n in 0..2 {
        let agent = bin.join(format!("agent-{n}"));
        std::fs::write(
            &agent,
            format!(
                "#!/bin/sh\n{}{}{}{}{}sleep 30\n",
                tool("Bash", r#"{"command":"cargo test -q 2>&1 | tail -3"}"#),
                tool("Bash", r#"{"command":"ls"}"#),
                tool("Bash", r#"{"command":"git push -u origin fix"}"#),
                tool("mcp__bamboo__get_build", r#"{"plan":"APP"}"#),
                tool("Bash", r#"{"command":"cargo build"}"#),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&agent, exec.clone()).unwrap();
        let claude = bin.join("claude");
        let _ = std::fs::remove_file(&claude);
        std::os::unix::fs::symlink(&agent, &claude).unwrap();
        valk(&[
            "new",
            "--cwd",
            repo.to_str().unwrap(),
            "--",
            claude.to_str().unwrap(),
        ]);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10)
            && store
                .facts(
                    &root,
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_secs(),
                )
                .len()
                < 2 * (n + 1)
        {
            std::thread::sleep(Duration::from_millis(100));
        }
        if n == 0 {
            std::thread::sleep(Duration::from_millis(300));
            assert!(store.load(&root).is_empty(), "one session isn't enough");
        }
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) && store.load(&root).len() < 2 {
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut found = store.load(&root);
    found.sort_by_key(|d| d.id);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(
        found
            .iter()
            .all(|d| d.status == valkyrie_proto::DecisionStatus::Proposed)
    );
    let bodies: Vec<&str> = found.iter().map(|d| d.body.as_str()).collect();
    assert!(
        bodies
            .iter()
            .any(|b| b.starts_with("template: ship\nchecks: cargo test -q\n")),
        "{bodies:?}"
    );
    assert!(
        bodies
            .iter()
            .any(|b| b.starts_with("template: ship\nci: agent\n")
                && b.contains("`mcp__bamboo__get_build`")),
        "{bodies:?}"
    );
    drop(daemon);
}

/// A prompt gets the decisions it bears on, once a session (ADR-0014 §3): the
/// hook reads the store and the serving log itself, no daemon.
#[test]
fn a_prompt_gets_the_decisions_it_bears_on_once_a_session() {
    let dir = std::env::temp_dir().join(format!("valkyrie-prompt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let base = dir.join("context");
    for d in [&dir, &base] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::set_permissions(d, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    }
    let store = valkyrie_context::Store::new(&base);
    let human = valkyrie_proto::Provenance {
        by: "human".into(),
        ..Default::default()
    };
    for (title, body) in [
        (
            "Run shellcheck on shell scripts before pushing",
            "CI fails on SC2015.",
        ),
        (
            "Pair devices with a one-time code",
            "Never a request endpoint.",
        ),
        (
            "Rain animates under reduced motion",
            "It's ambient, not motion.",
        ),
        ("Tags never move once published", "Edge is the rolling one."),
    ] {
        let new = valkyrie_proto::NewDecision {
            cwd: repo.clone(),
            title: title.into(),
            body: body.into(),
            kind: valkyrie_proto::DecisionKind::Gotcha,
            propose: false,
            supersedes: None,
            review_every: None,
            session: None,
            scope: None,
        };
        store.decide(&new, human.clone(), 1).unwrap();
    }
    let hook = |session: &str, prompt: &str| -> String {
        let mut c = common::outside_session(BIN);
        c.args(["context-hook", "claude"])
            .current_dir(&repo)
            .env("VALK_SESSION", "1")
            .env("VALK_CONTEXT", &base)
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("XDG_STATE_HOME", dir.join("state"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        let mut child = c.spawn().unwrap();
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(
                serde_json::json!({"hook_event_name":"UserPromptSubmit","session_id":session,
                                   "prompt":prompt,"cwd":repo})
                .to_string()
                .as_bytes(),
            )
            .unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    };
    let ask = "shellcheck fails on the install scripts";
    let said = hook("a", ask);
    let out: serde_json::Value = serde_json::from_str(said.trim()).expect("one JSON object");
    let added = out["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(
        added.contains("Run shellcheck on shell scripts") && added.contains("SC2015"),
        "{added}"
    );
    assert!(!added.contains("Pair devices"), "{added}");
    // Once a session: asked again, nothing; another session gets it.
    assert_eq!(hook("a", ask).trim(), "");
    assert!(hook("b", ask).contains("Run shellcheck"));
    // Without the agent's session id there's no telling what it had: nothing.
    assert_eq!(hook("", ask).trim(), "");
    let _ = std::fs::remove_dir_all(&dir);
}

/// pi's start is Claude's, logged as served the same way (backlog #431, #460):
/// the constraint in full is a `block` serve for that session and the gotcha
/// a `title` one.
#[test]
fn pi_s_start_is_logged_as_served() {
    let dir = std::env::temp_dir().join(format!("valkyrie-pi-start-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let base = dir.join("context");
    for d in [&dir, &base] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::set_permissions(d, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    }
    let store = valkyrie_context::Store::new(&base);
    let human = valkyrie_proto::Provenance {
        by: "human".into(),
        ..Default::default()
    };
    let mut ids = Vec::new();
    for (kind, title) in [
        (
            valkyrie_proto::DecisionKind::Constraint,
            "Never push to main",
        ),
        (
            valkyrie_proto::DecisionKind::Gotcha,
            "The fixture server needs port 9000 free",
        ),
    ] {
        let new = valkyrie_proto::NewDecision {
            cwd: repo.clone(),
            title: title.into(),
            body: "Because.".into(),
            kind,
            propose: false,
            supersedes: None,
            review_every: None,
            session: None,
            scope: None,
        };
        ids.push(store.decide(&new, human.clone(), 1).unwrap().id);
    }
    let scoped = valkyrie_proto::NewDecision {
        cwd: repo.clone(),
        title: "Amounts in src/money.rs are integer cents".into(),
        body: "Never floats.".into(),
        kind: valkyrie_proto::DecisionKind::Decision,
        propose: false,
        supersedes: None,
        review_every: None,
        session: None,
        scope: Some(vec!["src/money.rs".into()]),
    };
    let scoped = store.decide(&scoped, human.clone(), 1).unwrap().id;
    let hook = |payload: serde_json::Value| -> String {
        let mut c = common::outside_session(BIN);
        c.args(["context-hook", "pi"])
            .current_dir(&repo)
            .env("VALK_SESSION", "1")
            .env("VALK_CONTEXT", &base)
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("XDG_STATE_HOME", dir.join("state"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        let mut child = c.spawn().unwrap();
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    };
    let out =
        hook(serde_json::json!({"hook_event_name":"SessionStart","session_id":"pi-1","cwd":repo}));
    assert!(out.contains("Never push to main"), "{out}");
    assert!(
        out.contains("The fixture server needs port 9000 free"),
        "{out}"
    );
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    use valkyrie_context::served::Layer;
    let served = || -> Vec<(String, u32, Layer)> {
        store
            .served(&valkyrie_context::project::root(&repo), now)
            .into_iter()
            .map(|s| (s.session, s.id, s.layer))
            .collect()
    };
    let had = served();
    assert!(
        had.contains(&("pi-1".to_owned(), ids[0], Layer::Block)),
        "{had:?}"
    );
    assert!(
        had.contains(&("pi-1".to_owned(), ids[1], Layer::Title)),
        "{had:?}"
    );
    // Opening the file a decision is scoped to hands pi its body, once.
    let read = |session: &str| {
        hook(
            serde_json::json!({"hook_event_name":"PreToolUse","session_id":session,"cwd":repo,
                                "tool_name":"Read","tool_input":{"file_path":repo.join("src/money.rs")}}),
        )
    };
    let file = read("pi-1");
    assert!(file.contains("Never floats."), "{file}");
    assert!(
        served().contains(&("pi-1".to_owned(), scoped, Layer::File)),
        "{:?}",
        served()
    );
    assert_eq!(read("pi-1").trim(), "");
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR-0014 §2: the first `Read`, `Edit` or `Write` of a file in a decision's
/// scope adds its body, once a session; the start block's bodies count as had.
#[test]
fn a_file_gets_the_decisions_scoped_to_it_once_a_session() {
    let dir = std::env::temp_dir().join(format!("valkyrie-scope-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(repo.join("web/src")).unwrap();
    std::fs::write(repo.join("web/src/proto.ts"), "").unwrap();
    let repo = std::fs::canonicalize(&repo).unwrap();
    let base = dir.join("context");
    for d in [&dir, &base] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::set_permissions(d, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    }
    let store = valkyrie_context::Store::new(&base);
    let human = valkyrie_proto::Provenance {
        by: "human".into(),
        ..Default::default()
    };
    for (title, body, kind, scope) in [
        (
            "Update the TS types with every wire change",
            "Hand-copied, nothing checks them.",
            valkyrie_proto::DecisionKind::Gotcha,
            vec!["web/src/*.ts"],
        ),
        (
            "Alt chords for one-step keys",
            "Not a prefix key.",
            valkyrie_proto::DecisionKind::Decision,
            vec!["crates/valkyrie-tui/**"],
        ),
        (
            "Never hand-edit web/dist",
            "It's built.",
            valkyrie_proto::DecisionKind::Constraint,
            vec!["web/**"],
        ),
    ] {
        let new = valkyrie_proto::NewDecision {
            cwd: repo.clone(),
            title: title.into(),
            body: body.into(),
            kind,
            propose: false,
            supersedes: None,
            review_every: None,
            session: None,
            scope: Some(scope.into_iter().map(String::from).collect()),
        };
        store.decide(&new, human.clone(), 1).unwrap();
    }
    // With valk on `PATH` the start block names it `valk`, not by its full path:
    // that path is in its footer many times over, and a long one (a deep
    // `CARGO_TARGET_DIR`) crowds the constraint's body out of the budget.
    let path = std::env::join_paths(
        std::iter::once(Path::new(BIN).parent().unwrap().to_path_buf()).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ),
    )
    .unwrap();
    let hook = |payload: serde_json::Value| -> String {
        let mut c = common::outside_session(BIN);
        c.args(["context-hook", "claude"])
            .current_dir(&repo)
            .env("PATH", &path)
            .env("VALK_SESSION", "1")
            .env("VALK_CONTEXT", &base)
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("XDG_STATE_HOME", dir.join("state"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        let mut child = c.spawn().unwrap();
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    };
    let start = |session: &str| {
        hook(
            serde_json::json!({"hook_event_name":"SessionStart","session_id":session,
                                "cwd":repo}),
        )
    };
    let tool = |session: &str, tool: &str, file: &str| {
        hook(
            serde_json::json!({"hook_event_name":"PreToolUse","session_id":session,
                                "tool_name":tool,"tool_input":{"file_path":file},"cwd":repo}),
        )
    };
    let proto = repo.join("web/src/proto.ts");
    let proto = proto.to_str().unwrap();
    start("a");
    let said = tool("a", "Read", proto);
    let out: serde_json::Value = serde_json::from_str(said.trim()).expect("one JSON object");
    assert_eq!(out["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    let added = out["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(
        added.starts_with("Decisions about `web/src/proto.ts`")
            && added.contains("Update the TS types")
            && added.contains("Hand-copied"),
        "{added}"
    );
    // The constraint's body was in the start block already, and the TUI's
    // decision is about other files.
    assert!(
        !added.contains("hand-edit") && !added.contains("Alt chords"),
        "{added}"
    );
    // Once a session, whichever tool touches it next.
    assert_eq!(tool("a", "Edit", proto).trim(), "");
    // Relative, and not written yet: placed by where it would go.
    assert!(tool("a", "Write", "crates/valkyrie-tui/src/new.rs").contains("Alt chords"));
    // A shell command never gets a scope's decisions, and a session without
    // its start block (an agent that missed it) gets the constraint too.
    assert_eq!(tool("b", "Bash", proto).trim(), "");
    let b = tool("b", "Read", proto);
    assert!(
        b.contains("Update the TS types") && b.contains("hand-edit"),
        "{b}"
    );
    // Logged as served per file.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let served = store.served(&repo, now);
    assert!(
        served
            .iter()
            .any(|s| s.session == "a" && s.layer == valkyrie_context::served::Layer::File),
        "{served:?}"
    );
    // Outside the project, nothing.
    assert_eq!(tool("a", "Read", "/etc/hostname").trim(), "");
    // A subagent's read, under its parent's session id, gets nothing and
    // doesn't use up the parent's serve.
    let sub = hook(
        serde_json::json!({"hook_event_name":"PreToolUse","session_id":"c",
        "agent_id":"sub-1","tool_name":"Read","tool_input":{"file_path":proto},"cwd":repo}),
    );
    assert_eq!(sub.trim(), "");
    assert!(tool("c", "Read", proto).contains("Update the TS types"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR-0017 phase 2 with ADR-0025 §3: an agent's search finds this repository's
/// past sessions, framed as unreviewed, under either name (`valk notes search`
/// is kept for a release); each hit it got is logged as served to its session.
/// The session-start block says search exists.
#[test]
fn agents_search_past_sessions_and_each_hit_is_logged() {
    if Command::new("script").arg("--version").output().is_err() {
        eprintln!("skipped: needs util-linux script for a human's terminal");
        return;
    }
    let dir = std::env::temp_dir().join(format!("valkyrie-recall-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("repo"), dir.join("out"));
    for d in [&bin, &repo, &out] {
        std::fs::create_dir_all(d).unwrap();
    }
    let git = |args: &[&str]| {
        let o = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(o.status.success(), "{o:?}");
        String::from_utf8(o.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    git(&["add", "."]);
    // Committed before the past session, so its branch resolves to this commit.
    let o = Command::new("git")
        .args(["commit", "-qm", "one"])
        .current_dir(&repo)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .env("GIT_AUTHOR_DATE", "2026-11-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-11-01T00:00:00Z")
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
    let head = git(&["rev-parse", "--short", "HEAD"]);
    let root = valkyrie_context::project::root(&repo);

    // A past session of this repository, as Claude Code keeps it.
    let claude = dir.join("claude");
    let dashed: String = root
        .display()
        .to_string()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let past = claude.join("projects").join(dashed);
    std::fs::create_dir_all(&past).unwrap();
    let event = |kind: &str, content: serde_json::Value| {
        serde_json::json!({
            "type": kind, "sessionId": "feedbeefcafe0000", "gitBranch": "main",
            "cwd": root, "timestamp": "2026-11-10T12:00:00.000Z",
            "message": {"content": content},
        })
        .to_string()
    };
    let transcript = [
        event(
            "assistant",
            serde_json::json!([{"type": "tool_use", "id": "a", "name": "Bash",
                                "input": {"command": "make socket-test"}}]),
        ),
        event(
            "user",
            serde_json::json!([{"type": "tool_result", "tool_use_id": "a", "is_error": true,
                                "content": "Exit code 2\nerror: socket path too long"}]),
        ),
        event(
            "assistant",
            serde_json::json!([{"type": "tool_use", "id": "b", "name": "Bash",
                                "input": {"command": "make socket-test SOCK=/run/s"}}]),
        ),
        event(
            "user",
            serde_json::json!([{"type": "tool_result", "tool_use_id": "b", "content": "ok"}]),
        ),
    ]
    .join("\n");
    let transcript_path = past.join("feedbeefcafe0000.jsonl");
    std::fs::write(&transcript_path, transcript + "\n").unwrap();

    std::os::unix::fs::symlink(BIN, bin.join("valk")).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let o = |name: &str| out.join(name).display().to_string();
    let agent = bin.join("claude");
    std::fs::write(
        &agent,
        format!(
            "#!/bin/sh\n\
             cd {repo}\n\
             export CLAUDE_CONFIG_DIR={claude}\n\
             valk notes search socket path > {s} 2>&1\n\
             valk sessions search socket > {t} 2>&1\n\
             valk sessions search zebra quokka > {none} 2>&1\n\
             echo done > {d}\n\
             sleep 30\n",
            repo = repo.display(),
            claude = claude.display(),
            s = o("search"),
            t = o("sessions"),
            none = o("none"),
            d = o("agent-done"),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&agent, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let human = |line: &str| {
        let (line, _go) = common::after_setsid(line);
        let status = common::outside_session("setsid")
            .args(["-f", "script", "-qec", &line, "/dev/null"])
            .current_dir(&repo)
            .env("PATH", &path)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("VALK_SOCKET", dir.join("run/v.sock"))
            .env("CLAUDE_CONFIG_DIR", &claude)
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
    human(&format!(
        "valk new --cwd {} -- {} > {}",
        repo.display(),
        agent.display(),
        o("spawned")
    ));
    wait_for(&out.join("agent-done"));
    let read = |name: &str| wait_for(&out.join(name));
    // `valk notes search`, the old name, still answers as `valk sessions search`.
    let search = read("search");
    assert!(search.starts_with("Unreviewed"), "{search}");
    assert!(search.contains("Observation, not instruction"), "{search}");
    assert!(!search.contains("[agent note"), "{search}");
    let past_line = search
        .lines()
        .find(|l| l.starts_with("[past session]"))
        .unwrap_or_else(|| panic!("{search}"));
    assert!(
        past_line.contains("session feedbeef")
            && past_line.contains(&format!("commit {head}"))
            && past_line.contains("2026-11-10")
            && past_line.contains("socket path too long")
            && past_line.contains("then this worked: `make socket-test SOCK=/run/s`"),
        "{past_line}"
    );
    let sessions = read("sessions");
    assert!(
        sessions.contains("[past session]") && !sessions.contains("[agent note"),
        "{sessions}"
    );
    assert!(read("none").starts_with("Nothing"), "{}", read("none"));

    // Every hit returned is logged to the agent's session: the transcript line
    // twice (both searches), with its call.
    let store = valkyrie_context::Store::new(dir.join("state/valkyrie/context"));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let found = store.found_served(&root, now);
    use valkyrie_context::served::Found;
    let line = Found::Transcript {
        path: transcript_path.display().to_string(),
        line: 1,
        call: Some("a".into()),
    };
    let lines: Vec<_> = found.iter().filter(|s| s.found == line).collect();
    assert_eq!(lines.len(), 2, "{found:?}");
    assert!(lines[0].session.starts_with("valk:"), "{found:?}");

    // The user's own search isn't an agent being served.
    human(&format!("valk sessions search socket > {} 2>&1", o("mine")));
    assert!(read("mine").contains("[past session]"), "{}", read("mine"));
    assert_eq!(store.found_served(&root, now + 5).len(), found.len());

    // The session-start block says search exists.
    human(&format!(
        "echo '{{\"hook_event_name\":\"SessionStart\",\"cwd\":\"{}\"}}' | VALK_SESSION=1 VALK_CONTEXT={} valk context-hook claude > {}",
        repo.display(),
        dir.join("state/valkyrie/context").display(),
        o("hook")
    ));
    let hook = read("hook");
    assert!(hook.contains("sessions search <words>"), "{hook}");
    drop(daemon);
}

/// Backlog #210: an agent writes the repository's wiki with `valk wiki write`,
/// every session gets its index at start, and a page whose code changed a lot
/// reads as stale, which `valk wiki explore --stale` then asks an agent to fix.
#[test]
fn the_wiki_is_written_indexed_and_goes_stale() {
    let dir = std::env::temp_dir().join(format!("valkyrie-wiki-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join("src/daemon")).unwrap();
    std::fs::write(repo.join("src/daemon/main.rs"), "fn main() {}\n").unwrap();
    let git = |args: &[&str]| {
        let ok = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "init"]);
    let base = dir.join("state/valkyrie/context");
    let valk = |args: &[&str], stdin: &str, session: bool| -> (bool, String) {
        let mut c = common::outside_session(BIN);
        c.args(args)
            .current_dir(&repo)
            .env("VALK_CONTEXT", &base)
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("VALK_SOCKET", dir.join("no.sock"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        if session {
            c.env("VALK_SESSION", "1");
        }
        let mut child = c.spawn().unwrap();
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        (out.status.success(), text)
    };
    let (ok, said) = valk(&["wiki"], "", false);
    assert!(ok && said.contains("has no wiki yet"), "{said}");
    let start = serde_json::json!({"hook_event_name":"SessionStart","cwd":repo}).to_string();
    let (_, said) = valk(&["context-hook", "claude"], &start, true);
    assert!(!said.contains("wiki show"), "{said}");
    let (ok, said) = valk(
        &[
            "wiki",
            "write",
            "daemon",
            "--title",
            "The daemon",
            "--summary",
            "How sessions run",
            "--scope",
            "src/daemon",
            "-",
        ],
        "It runs sessions.\n",
        false,
    );
    assert!(ok, "{said}");
    let (ok, said) = valk(
        &[
            "wiki", "write", "x", "--title", "X", "--scope", "../etc", "-",
        ],
        "y",
        false,
    );
    assert!(!ok && said.contains("without `..`"), "{said}");
    let (_, said) = valk(&["context-hook", "claude"], &start, true);
    let out: serde_json::Value = serde_json::from_str(said.trim()).expect("one JSON object");
    let added = out["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(
        added.contains("wiki show <page>")
            && added.contains("- daemon: The daemon. How sessions run"),
        "{added}"
    );
    let (ok, said) = valk(&["wiki", "show", "daemon"], "", false);
    assert!(
        ok && said.contains("covers src/daemon") && said.ends_with("It runs sessions.\n"),
        "{said}"
    );
    let (ok, said) = valk(&["wiki", "explore", "--stale", "--print"], "", false);
    assert!(!ok && said.contains("no page is stale"), "{said}");
    let (ok, said) = valk(&["wiki", "explore", "--print"], "", false);
    assert!(
        ok && said.contains("`overview` page") && said.contains("- daemon: The daemon"),
        "{said}"
    );
    // The daemon's code is rewritten: the page goes stale.
    let lots: String = (0..400).map(|n| format!("// {n}\n")).collect();
    std::fs::write(repo.join("src/daemon/main.rs"), lots).unwrap();
    git(&["commit", "-qam", "rewrite"]);
    let (_, said) = valk(&["wiki", "list"], "", false);
    assert!(said.contains("[stale: 401 lines changed"), "{said}");
    let (_, said) = valk(&["context-hook", "claude"], &start, true);
    assert!(said.contains("- daemon (stale): "), "{said}");
    let (ok, said) = valk(&["wiki", "explore", "--stale", "--print"], "", false);
    assert!(
        ok && said.contains("These pages are stale") && said.contains("- daemon (src/daemon)"),
        "{said}"
    );
    let (ok, _) = valk(&["wiki", "rm", "daemon"], "", false);
    assert!(ok);
    let (_, said) = valk(&["wiki"], "", false);
    assert!(said.contains("has no wiki yet"), "{said}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Backlog #348: before an Edit, the hook asks the daemon about the lines it
/// changes, as the file stands, and hands its answer to the agent; a Read
/// doesn't ask, and an empty answer adds nothing.
#[cfg(unix)]
#[test]
fn an_edit_asks_the_daemon_about_its_lines_first() {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    let dir = std::env::temp_dir().join(format!("valk-editcheck-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.rs"), "one\ntwo\nthree\n").unwrap();
    let socket = dir.join("v.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    // A daemon that answers each EditCheck with a warning, then nothing.
    let asked = std::thread::spawn(move || {
        let mut asked = Vec::new();
        for (n, conn) in listener.incoming().take(2).enumerate() {
            let mut conn = conn.unwrap();
            let mut len = [0u8; 4];
            conn.read_exact(&mut len).unwrap();
            let mut body = vec![0u8; u32::from_be_bytes(len) as usize];
            conn.read_exact(&mut body).unwrap();
            let msg: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let text = if n == 0 {
                "Session web changed line 2."
            } else {
                ""
            };
            let reply = serde_json::json!({"t": "ok", "req": msg["req"],
                "reply": {"t": "text", "text": text}});
            let out = serde_json::to_vec(&reply).unwrap();
            conn.write_all(&(out.len() as u32).to_be_bytes()).unwrap();
            conn.write_all(&out).unwrap();
            asked.push(msg);
        }
        asked
    });
    let hook = |tool: &str, input: serde_json::Value| -> String {
        let mut c = common::outside_session(BIN);
        c.args(["context-hook", "claude"])
            .current_dir(&dir)
            .env("VALK_SESSION", "7")
            .env("VALK_SOCKET", &socket)
            .env("VALK_CONTEXT", dir.join("ctx"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("XDG_STATE_HOME", dir.join("state"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        let mut child = c.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(
                serde_json::json!({"hook_event_name": "PreToolUse", "session_id": "s",
                    "tool_name": tool, "tool_input": input, "cwd": dir})
                .to_string()
                .as_bytes(),
            )
            .unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    };
    let edit = serde_json::json!({"file_path": "a.rs", "old_string": "two\n", "new_string": "2\n"});
    assert_eq!(
        hook("Read", serde_json::json!({"file_path": "a.rs"})).trim(),
        ""
    );
    let said: serde_json::Value = serde_json::from_str(hook("Edit", edit.clone()).trim()).unwrap();
    assert_eq!(
        said["hookSpecificOutput"]["additionalContext"],
        "Session web changed line 2."
    );
    assert_eq!(hook("Edit", edit).trim(), "", "nothing new, nothing added");
    let asked = asked.join().unwrap();
    assert_eq!(asked[0]["t"], "edit_check");
    assert_eq!(asked[0]["session"], 7);
    assert_eq!(asked[0]["lines"], serde_json::json!([[2, 2]]));
    assert!(asked[0]["file"].as_str().unwrap().ends_with("a.rs"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR-0025 §6: a failure labelled in three separate sessions becomes one
/// proposal, drafted from the labels and citing each moment. Here the third
/// label arrives as the retro's old note, moved onto its moment when the daemon
/// starts; that labelling is what sets promotion off, and it proposes every
/// cluster that's due, not only the first. A failure under the same signature
/// with a different lesson isn't part of it.
#[test]
fn a_failure_labelled_in_three_sessions_is_proposed_once() {
    let dir = std::env::temp_dir().join(format!("valkyrie-promote-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let daemon = Daemon { dir: dir.clone() };
    let (bin, repo, out) = (dir.join("bin"), dir.join("repo"), dir.join("out"));
    for d in [&bin, &repo.join(".git"), &out] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(dir.join("run")).unwrap();
    std::fs::set_permissions(
        dir.join("run"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let root = valkyrie_context::project::root(&repo);
    let calls = out.join("calls");
    let model = bin.join("model");
    let draft = r#"{"result":"{\"decisions\":[{\"kind\":\"gotcha\",\"title\":\"Read run status with gh api --jq\",\"body\":\"gh run view piped into python breaks on its output.\",\"scope\":[]}]}"}"#;
    let protoc = r#"{"result":"{\"decisions\":[{\"kind\":\"fix\",\"title\":\"Install protoc from the system packages\",\"body\":\"The build needs it.\",\"scope\":[]}]}"}"#;
    std::fs::write(
        &model,
        format!(
            "#!/bin/sh\nin=$(cat)\necho \"$in\" >> {calls}\necho '---' >> {calls}\n\
             case \"$in\" in *protoc*) echo '{protoc}';; *) echo '{draft}';; esac\n",
            calls = calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&model, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    let store = valkyrie_context::Store::new(dir.join("state/valkyrie/context"));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let sig = "d51a2d6a955ae9cc";
    let gh = "Use gh api --jq for run status\nPiping gh run view into python breaks on its output.";
    let label_as = |sig_of: &str, conv: &str, call: &str, text: &str| {
        let n = u64::from_str_radix(sig_of, 16).unwrap();
        store
            .record_failures(&root, &[(n, call)], Some(conv), now - 60)
            .unwrap();
        store
            .label(
                &root,
                valkyrie_context::labels::NewLabel {
                    conversation: conv.into(),
                    call: call.into(),
                    text: text.into(),
                    sig: sig_of.into(),
                    by: "valkyrie".into(),
                    session: Some("#7".into()),
                    commit: Some("abc1234def".into()),
                    cwd: root.clone(),
                },
                now - 60,
            )
            .unwrap();
    };
    let label = |conv: &str, call: &str, text: &str| label_as(sig, conv, call, text);
    // Another trap already due: the same trigger proposes it too, not only the
    // first cluster.
    for (conv, call) in [
        ("eeee-c", "toolu_e"),
        ("ffff-c", "toolu_f"),
        ("9999-c", "toolu_g"),
    ] {
        label_as(
            "00000000000000aa",
            conv,
            call,
            "Install protoc first\nBuilds need protoc from the system packages.",
        );
    }
    label("aaaa1111-c", "toolu_a", gh);
    label("bbbb2222-c", "toolu_b", gh);
    // The same signature, another trap.
    label(
        "dddd4444-c",
        "toolu_d",
        "Talk to the daemon over its raw socket\nvalk ls --json can print a warning first.",
    );
    // The third session's lesson is still a note.
    store
        .record_failures(
            &root,
            &[(0xd51a2d6a955ae9cc, "toolu_c")],
            Some("cccc3333-c"),
            now - 50,
        )
        .unwrap();
    let notes = dir
        .join("state/valkyrie/context")
        .join(valkyrie_context::project::key(&root))
        .join("notes");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::write(
        notes.join("0001.md"),
        format!(
            "---\nid: 1\nstatus: live\ncreated: {}\nby: valkyrie\nsession: '#9'\n\
             conversation: cccc3333-c\ncommit: abc1234\nsig: {sig}\n---\n{gh}\n",
            now - 40
        ),
    )
    .unwrap();

    let valk = |args: &[&str]| {
        let out = common::outside_session(BIN)
            .args(args)
            .current_dir(&repo)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("VALK_SOCKET", dir.join("run/v.sock"))
            .env("VALK_EXTRACTOR", model.to_str().unwrap())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let start = Instant::now();
    let mut listed = valk(&["decisions"]);
    while start.elapsed() < Duration::from_secs(15)
        && !(listed.contains("gh api") && listed.contains("protoc"))
    {
        std::thread::sleep(Duration::from_millis(100));
        listed = valk(&["decisions"]);
    }
    assert!(
        listed.contains("Read run status with gh api --jq (proposed)")
            && listed.contains("Install protoc from the system packages (proposed)"),
        "{listed}"
    );
    let id = store
        .load(&root)
        .into_iter()
        .find(|d| d.title.contains("gh api"))
        .unwrap()
        .id;
    let shown = stored(&dir, &repo, id);
    assert!(
        shown.contains("Recurred in 3 sessions, at these moments:"),
        "{shown}"
    );
    for m in ["aaaa1111:toolu_a", "bbbb2222:toolu_b", "cccc3333:toolu_c"] {
        assert!(shown.contains(m), "{m} not cited: {shown}");
    }
    assert!(!shown.contains("dddd4444"), "{shown}");
    let asked = std::fs::read_to_string(&calls).unwrap();
    assert!(asked.contains("<lessons>"), "{asked}");
    assert!(!asked.contains("raw socket"), "{asked}");
    // Each proposed once: nothing more is drafted while they wait.
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(
        std::fs::read_to_string(&calls)
            .unwrap()
            .matches("\n---")
            .count(),
        2
    );
    assert_eq!(store.load(&root).len(), 2);
    drop(daemon);
}
