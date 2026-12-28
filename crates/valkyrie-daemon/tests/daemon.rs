//! End-to-end: real daemon on a temp socket, real PTYs, the public client.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use valkyrie_proto::client::{Client, Pushes};
use valkyrie_proto::{NoticeSound, ScreenUpdate, ServerMsg, Size, SpawnSpec};

/// A per-test temp dir, removed when the test ends so runs don't pile up in /tmp.
struct TempDir(PathBuf);

impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The `HOME` of the sessions here. Nothing creates it, so a shell has nowhere to
/// save its history and leaves nothing behind.
fn no_home() -> PathBuf {
    std::env::temp_dir().join(format!("valkyrie-no-home-{}", std::process::id()))
}

async fn start() -> (Client, Pushes, TempDir) {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "valkyrie-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let dir = TempDir(dir);
    start_in(&dir, "run/o.sock").await;
    let (client, pushes) = Client::connect(&dir.join("run/o.sock")).await.unwrap();
    (client, pushes, dir)
}

/// The daemon runs in this process, so its sessions get this process's environment:
/// takes the user's home out of it, and what leads a shell back there past `HOME`.
/// The shells tests type into saved it all to the real `~/.bash_history` (backlog #561).
fn leave_home() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: every test comes through here before it starts a daemon, and what
        // runs beside it reads the environment through std, which locks it.
        unsafe {
            std::env::set_var("HOME", no_home());
            for key in [
                "HISTFILE",
                "ZDOTDIR",
                "XDG_CONFIG_HOME",
                "XDG_DATA_HOME",
                "XDG_CACHE_HOME",
            ] {
                std::env::remove_var(key);
            }
        }
    });
}

/// A daemon with its state in `dir/state`, listening on `dir/<socket>`.
async fn start_in(dir: &std::path::Path, socket: &str) -> (Client, Pushes) {
    leave_home();
    let socket = dir.join(socket);
    let state = dir.join("state");
    let serve_socket = socket.clone();
    tokio::spawn(async move {
        valkyrie_daemon::run(&serve_socket, &state, std::path::Path::new("valk"), false).await
    });
    for _ in 0..100 {
        if let Ok((client, pushes)) = Client::connect(&socket).await {
            return (client, pushes);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("daemon did not start");
}

fn sh(script: &str, size: Size) -> SpawnSpec {
    SpawnSpec {
        command: vec!["sh".into(), "-c".into(), script.into()],
        cwd: Some(std::env::temp_dir()),
        name: None,
        size,
        env: Vec::new(),
        worktree: None,
        hidden: false,
        ..Default::default()
    }
}

const SIZE: Size = Size { cols: 40, rows: 10 };

/// Waits until `dump` satisfies `pred`, returning the last dump.
async fn wait_dump(client: &Client, id: u32, pred: impl Fn(&str) -> bool) -> String {
    let mut text = String::new();
    for _ in 0..200 {
        text = client.dump(id).await.unwrap();
        if pred(&text) {
            return text;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("screen never matched; last:\n{text}");
}

async fn next_push(pushes: &mut Pushes) -> ServerMsg {
    tokio::time::timeout(Duration::from_secs(3), pushes.recv())
        .await
        .expect("timed out waiting for push")
        .expect("connection closed")
}

/// Backlog #561: the shells tests type into saved what was typed to the user's real
/// `~/.bash_history`. This one isn't interactive, so it saves nothing even when it fails.
#[tokio::test]
async fn sessions_get_a_home_that_is_not_the_users() {
    let (client, _pushes, dir) = start().await;
    let said = dir.join("said");
    let script = format!("echo \"$HOME|$HISTFILE\" > '{}'; sleep 5", said.display());
    let id = client.spawn(sh(&script, SIZE)).await.unwrap().id;
    let mut text = String::new();
    for _ in 0..200 {
        text = std::fs::read_to_string(&said).unwrap_or_default();
        if text.ends_with('\n') {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(text.trim(), format!("{}|", no_home().display()));
    client.kill(id).await.unwrap();
}

#[tokio::test]
async fn attach_starts_with_full_snapshot_of_existing_output() {
    let (client, mut pushes, _dir) = start().await;
    let id = client
        .spawn(sh("printf before-attach; sleep 5", SIZE))
        .await
        .unwrap()
        .id;
    wait_dump(&client, id, |t| t.contains("before-attach")).await;

    client.attach(id, SIZE).await.unwrap();
    let ServerMsg::Screen { update, .. } = next_push(&mut pushes).await else {
        panic!("expected screen")
    };
    assert!(update.full);
    assert_eq!(update.rows.len(), SIZE.rows as usize);
    assert_eq!(update.rows[0].spans[0].text, "before-attach");
    client.kill(id).await.unwrap();
}

/// Scrolling back reads history the screen lost, and a program's copy (OSC 52)
/// reaches the attached client.
#[tokio::test]
async fn scrollback_and_program_copies_reach_the_client() {
    let (client, mut pushes, _dir) = start().await;
    let id = client
        .spawn(sh(
            "seq 1 30; read go; printf '\\033]52;c;aGk=\\007'; sleep 5",
            SIZE,
        ))
        .await
        .unwrap()
        .id;
    wait_dump(&client, id, |t| t.contains("30")).await;
    let text = |rows: &[valkyrie_proto::Row]| -> Vec<String> {
        rows.iter()
            .map(|r| r.spans.iter().map(|s| s.text.as_str()).collect())
            .collect()
    };
    let (from_top, history, rows) = client
        .scrollback(id, valkyrie_proto::ScrollAnchor::Up(99))
        .await
        .unwrap();
    assert_eq!(from_top, 0);
    assert!(history >= 20, "history {history}");
    assert_eq!(text(&rows)[..3], ["1", "2", "3"]);

    client.attach(id, SIZE).await.unwrap();
    client.input(id, b"\r".to_vec()).unwrap();
    loop {
        if let ServerMsg::Clipboard { session, text } = next_push(&mut pushes).await {
            assert_eq!((session, text.as_str()), (id, "hi"));
            break;
        }
    }
    client.kill(id).await.unwrap();
}

/// DESIGN §8.4: an image a program drew while nobody was attached reaches the client
/// that attaches later, after the screen and asking for no reply; one drawn while
/// attached arrives live, at the cursor.
#[tokio::test]
async fn images_reach_clients_live_and_on_attach() {
    let (client, mut pushes, _dir) = start().await;
    let id = client
        .spawn(sh(
            // Like a real image program: no echo, and the daemon's answers (the
            // terminal's `OK`) read raw.
            "stty -echo; printf 'ab\\033_Ga=T,i=4;AAAA\\033\\\\'; read -r go; \
             printf 'xyz\\033_Ga=p,i=4\\033\\\\'; sleep 5",
            SIZE,
        ))
        .await
        .unwrap()
        .id;
    wait_dump(&client, id, |t| t.contains("ab")).await;
    client.attach(id, SIZE).await.unwrap();
    let ServerMsg::Screen { update, .. } = next_push(&mut pushes).await else {
        panic!("expected the screen first")
    };
    assert!(update.full);
    let ServerMsg::Graphics { x, y, data, .. } = next_push(&mut pushes).await else {
        panic!("expected the replayed image")
    };
    assert_eq!(
        (x, y, data.as_str()),
        (2, 0, "\x1b_Ga=T,i=4,q=2;AAAA\x1b\\")
    );
    client.input(id, b"\r".to_vec()).unwrap();
    loop {
        if let ServerMsg::Graphics { x, y, data, .. } = next_push(&mut pushes).await {
            assert_eq!((x, y, data.as_str()), (5, 0, "\x1b_Ga=p,i=4,q=2\x1b\\"));
            break;
        }
    }
    // The image commands never show as text.
    assert!(!client.dump(id).await.unwrap().contains("_G"));
    client.kill(id).await.unwrap();
}

/// Sessions take login-bound variables from the client that spawns them, not from
/// whichever login started the daemon (DESIGN §8.1); `None` unsets one.
#[tokio::test]
async fn spawn_applies_the_clients_login_env() {
    let (client, _pushes, _dir) = start().await;
    let mut spec = sh(r#"printf '%s|%s' "$SSH_AUTH_SOCK" "${HOME-unset}""#, SIZE);
    spec.env = vec![
        ("SSH_AUTH_SOCK".into(), Some("/tmp/agent.test".into())),
        ("HOME".into(), None),
    ];
    let id = client.spawn(spec).await.unwrap().id;
    wait_dump(&client, id, |t| t.trim_end() == "/tmp/agent.test|unset").await;
}

/// A daemon started from inside an agent (`valk upgrade --local` from Claude Code's
/// Bash tool) carries that agent's per-run markers. Passed on, they made every new
/// claude think it was a child and stop saving its transcript, which blanked the
/// web chat (#243). Sessions start without them, whoever asks; the user's own
/// agent settings stay.
#[tokio::test]
async fn sessions_start_without_an_agents_runtime_markers() {
    let (client, _pushes, _dir) = start().await;
    let mut spec = sh(
        r#"printf '%s|%s|%s|%s' "${CLAUDE_CODE_CHILD_SESSION-unset}" "${CLAUDECODE-unset}" \
           "${CLAUDE_CODE_MESSAGING_TOKEN-unset}" "${CLAUDE_CODE_USE_BEDROCK-unset}""#,
        SIZE,
    );
    spec.env = vec![
        ("CLAUDE_CODE_CHILD_SESSION".into(), Some("1".into())),
        ("CLAUDECODE".into(), Some("1".into())),
        ("CLAUDE_CODE_MESSAGING_TOKEN".into(), Some("secret".into())),
        ("CLAUDE_CODE_USE_BEDROCK".into(), Some("1".into())),
    ];
    let id = client.spawn(spec).await.unwrap().id;
    wait_dump(&client, id, |t| t.trim_end() == "unset|unset|unset|1").await;
}

#[tokio::test]
async fn input_round_trips_and_diffs_follow() {
    let (client, mut pushes, _dir) = start().await;
    // `R` marks that stty has applied, so only cat (not the tty) echoes.
    let script = "stty raw -echo; printf R; exec cat";
    let id = client.spawn(sh(script, SIZE)).await.unwrap().id;
    wait_dump(&client, id, |t| t == "R\n").await;
    client.attach(id, SIZE).await.unwrap();
    let _snapshot = next_push(&mut pushes).await;

    client.input(id, b"xyz".to_vec()).unwrap();
    let mut last = None;
    for _ in 0..20 {
        if let ServerMsg::Screen { update, .. } = next_push(&mut pushes).await {
            let done = update.cursor.x == 4;
            last = Some(update);
            if done {
                break;
            }
        }
    }
    let update: ScreenUpdate = last.unwrap();
    assert!(!update.full);
    assert_eq!(update.cursor.x, 4);
    assert_eq!(client.dump(id).await.unwrap(), "Rxyz\n");
    client.kill(id).await.unwrap();
}

#[tokio::test]
async fn resize_reaches_the_program() {
    let (client, _pushes, _dir) = start().await;
    let id = client
        .spawn(sh("read x; stty size; sleep 5", SIZE))
        .await
        .unwrap()
        .id;
    client
        .attach(id, Size { cols: 50, rows: 12 })
        .await
        .unwrap();
    client.input(id, b"\r".to_vec()).unwrap();
    let text = wait_dump(&client, id, |t| t.contains("12 50")).await;
    assert!(text.contains("12 50"), "{text}");
    client.kill(id).await.unwrap();
}

#[tokio::test]
async fn attaching_after_exit_still_reports_exit_code() {
    let (client, mut pushes, _dir) = start().await;
    let id = client
        .spawn(sh("printf bye; exit 3", SIZE))
        .await
        .unwrap()
        .id;
    for _ in 0..200 {
        if client.list().await.unwrap()[0].exited.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(client.list().await.unwrap()[0].exited, Some(Some(3)));

    client.attach(id, SIZE).await.unwrap();
    assert!(matches!(
        next_push(&mut pushes).await,
        ServerMsg::Screen { .. }
    ));
    assert_eq!(
        next_push(&mut pushes).await,
        ServerMsg::Exited {
            session: id,
            code: Some(3)
        }
    );
    // The exit can be seen before the reader has put the last output on the
    // screen: wait for it rather than read the screen at once.
    let text = wait_dump(&client, id, |t| t == "bye\n").await;
    assert_eq!(text, "bye\n");
}

#[tokio::test]
async fn kill_removes_session_and_unknown_ids_error() {
    let (client, _pushes, dir) = start().await;
    let id = client.spawn(sh("sleep 30", SIZE)).await.unwrap().id;
    assert_eq!(client.list().await.unwrap().len(), 1);
    client.kill(id).await.unwrap();
    assert!(client.list().await.unwrap().is_empty());
    assert!(client.kill(id).await.is_err());
    assert!(client.attach(999, SIZE).await.is_err());
    let transcripts: Vec<_> = std::fs::read_dir(dir.join("state/sessions"))
        .unwrap()
        .filter(|e| e.as_ref().unwrap().path().extension() == Some("raw".as_ref()))
        .collect();
    assert_eq!(transcripts.len(), 1);
    let name = transcripts[0].as_ref().unwrap().file_name();
    assert!(
        name.to_string_lossy().ends_with(&format!("-{id}.raw")),
        "{name:?}"
    );
}

#[tokio::test]
async fn the_board_holds_four_sessions_in_the_order_they_went_on() {
    let (client, _pushes, _dir) = start().await;
    let mut ids = Vec::new();
    for _ in 0..5 {
        ids.push(client.spawn(sh("sleep 30", SIZE)).await.unwrap().id);
    }
    let board = |list: &[valkyrie_proto::SessionInfo]| {
        let mut on: Vec<_> = list.iter().filter_map(|s| Some((s.board?, s.id))).collect();
        on.sort();
        on.into_iter().map(|(_, id)| id).collect::<Vec<_>>()
    };
    assert!(board(&client.list().await.unwrap()).is_empty());
    for &id in ids[..4].iter().rev() {
        client.board(id, true).await.unwrap();
        // One millisecond apart at least, so the order is the order they went on.
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let on = vec![ids[3], ids[2], ids[1], ids[0]];
    assert_eq!(board(&client.list().await.unwrap()), on);
    // Again is no change; a fifth is refused.
    client.board(ids[2], true).await.unwrap();
    assert_eq!(board(&client.list().await.unwrap()), on);
    let full = client.board(ids[4], true).await.unwrap_err();
    assert!(format!("{full:#}").contains("holds 4"), "{full:#}");
    // Off makes room.
    client.board(ids[1], false).await.unwrap();
    client.board(ids[4], true).await.unwrap();
    assert_eq!(
        board(&client.list().await.unwrap()),
        vec![ids[3], ids[2], ids[0], ids[4]]
    );
    assert!(client.board(999, true).await.is_err());
}

#[tokio::test]
async fn spawn_failure_is_an_error_reply() {
    let (client, _pushes, _dir) = start().await;
    let mut spec = sh("true", SIZE);
    spec.command = vec!["/nonexistent/agent".into()];
    assert!(client.spawn(spec.clone()).await.is_err());
    spec.command = vec![];
    assert!(client.spawn(spec).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn input_to_a_program_not_reading_stdin_does_not_stall_the_daemon() {
    let (client, _pushes, _dir) = start().await;
    let stuck = client.spawn(sh("sleep 30", SIZE)).await.unwrap().id;
    let live = client
        .spawn(sh("printf ok; sleep 30", SIZE))
        .await
        .unwrap()
        .id;
    // Far more than the tty input buffer holds; a blocking write would wedge a worker.
    for _ in 0..64 {
        client.input(stuck, vec![b'x'; 64 * 1024]).unwrap();
    }
    let text = tokio::time::timeout(
        // Debug JSON decoding of the 4 MiB input backlog takes longer on shared
        // CI runners. A blocked PTY writer would wait for the 30-second sleep,
        // so this still detects a worker stalled by synchronous input writes.
        Duration::from_secs(10),
        wait_dump(&client, live, |t| t.contains("ok")),
    )
    .await
    .expect("daemon stalled");
    assert!(text.contains("ok"));
    client.kill(stuck).await.unwrap();
    client.kill(live).await.unwrap();
}

#[tokio::test]
async fn exit_is_detected_while_a_background_job_holds_the_tty() {
    let (client, _pushes, _dir) = start().await;
    let id = client
        .spawn(sh("sleep 30 & exit 4", SIZE))
        .await
        .unwrap()
        .id;
    let mut exited = None;
    for _ in 0..200 {
        exited = client.list().await.unwrap()[0].exited;
        if exited.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(exited, Some(Some(4)));
    client.kill(id).await.unwrap();
}

#[tokio::test]
async fn kill_takes_down_the_whole_process_group() {
    let (client, _pushes, _dir) = start().await;
    let id = client
        .spawn(sh("sleep 300 & echo bg=$!; wait", SIZE))
        .await
        .unwrap()
        .id;
    let text = wait_dump(&client, id, |t| t.contains("bg=")).await;
    let bg: i32 = text
        .trim()
        .trim_start_matches("bg=")
        .parse()
        .expect("background pid");
    client.kill(id).await.unwrap();
    let alive = |pid| unsafe { libc::kill(pid, 0) == 0 };
    for _ in 0..300 {
        if !alive(bg) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("background job {bg} survived kill");
}

// ---- M1: agent state and the attention queue (DESIGN §14) ----

use serde_json::json;
use valkyrie_proto::{AgentState, AskKind, QueueItem};

/// Waits for a `Queue` push satisfying `pred`, skipping other pushes.
async fn wait_queue(pushes: &mut Pushes, pred: impl Fn(&[QueueItem]) -> bool) -> Vec<QueueItem> {
    let mut last = Vec::new();
    for _ in 0..50 {
        match tokio::time::timeout(Duration::from_secs(3), pushes.recv()).await {
            Ok(Some(ServerMsg::Queue { items, .. })) => {
                if pred(&items) {
                    return items;
                }
                last = items;
            }
            Ok(Some(_)) => {}
            Ok(None) => panic!("connection closed"),
            Err(_) => break,
        }
    }
    panic!("queue never matched; last: {last:?}");
}

fn hook_at(client: &Client, id: u32, t: u64, payload: serde_json::Value) {
    client.hook(id, "claude", t, payload).unwrap();
}

#[tokio::test]
async fn hooks_drive_state_and_the_queue() {
    let (client, mut pushes, _dir) = start().await;
    let id = client.spawn(sh("sleep 30", SIZE)).await.unwrap().id;
    client.watch_queue().await.unwrap();
    wait_queue(&mut pushes, |q| q.is_empty()).await;

    hook_at(
        &client,
        id,
        1,
        json!({"hook_event_name": "UserPromptSubmit"}),
    );
    hook_at(
        &client,
        id,
        2,
        json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash",
               "tool_input": {"command": "cargo test"}}),
    );
    let q = wait_queue(&mut pushes, |q| !q.is_empty()).await;
    assert_eq!(q[0].session, id);
    assert_eq!(q[0].status.state, AgentState::NeedsInput);
    assert_eq!(q[0].status.ask, Some(AskKind::Permission));
    assert_eq!(
        q[0].status.summary.as_deref(),
        Some("Permission: Bash cargo test")
    );
    assert!(q[0].status.hooked);

    // Approval shows up only as the tool finishing.
    hook_at(
        &client,
        id,
        3,
        json!({"hook_event_name": "PostToolUse", "tool_name": "Bash"}),
    );
    wait_queue(&mut pushes, |q| q.is_empty()).await;
    assert_eq!(
        client.list().await.unwrap()[0].status.state,
        AgentState::Working
    );

    hook_at(
        &client,
        id,
        4,
        json!({"hook_event_name": "Stop", "last_assistant_message": "Ran it.\nAll tests pass."}),
    );
    // A finished turn isn't queued for itself (backlog #359): it shows on its row,
    // and only a move its work leaves would put it in front of you.
    let status = finished(&client).await;
    assert!(
        status
            .summary
            .as_deref()
            .unwrap()
            .starts_with("All tests pass."),
        "{:?}",
        status.summary
    );
    assert!(!valkyrie_agents::queued(&status));
    client.kill(id).await.unwrap();
}

/// The first session's status once its turn has ended.
async fn finished(client: &Client) -> valkyrie_proto::AgentStatus {
    for _ in 0..300 {
        let status = client.list().await.unwrap()[0].status.clone();
        if status.state == AgentState::ReviewReady {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the turn never ended");
}

#[tokio::test]
async fn attaching_marks_a_finished_turn_seen_but_not_an_open_question() {
    let (client, _pushes, dir) = start().await;
    let id = client.spawn(sh("sleep 30", SIZE)).await.unwrap().id;
    // A second connection watches, so attach pushes don't interleave with the queue.
    let (watch, mut queue) = Client::connect(&dir.join("run/o.sock")).await.unwrap();
    watch.watch_queue().await.unwrap();

    hook_at(&client, id, 1, json!({"hook_event_name": "Stop"}));
    assert!(!finished(&client).await.seen);
    client.attach(id, SIZE).await.unwrap();
    assert!(client.list().await.unwrap()[0].status.seen);
    client.detach().await.unwrap();

    hook_at(
        &client,
        id,
        2,
        json!({"hook_event_name": "PreToolUse", "tool_name": "AskUserQuestion",
               "tool_input": {"questions": [{"question": "Which DB?"}]}}),
    );
    wait_queue(&mut queue, |q| q.len() == 1).await;
    client.attach(id, SIZE).await.unwrap();
    // Still waiting for an answer: it stays queued while attached.
    let s = &client.list().await.unwrap()[0].status;
    assert_eq!(s.state, AgentState::NeedsInput);
    assert!(s.seen);
    assert!(valkyrie_agents::queued(s));
    client.kill(id).await.unwrap();
}

#[tokio::test]
async fn a_notify_reaches_the_clients_watching_notices_and_counts_them() {
    let (client, _pushes, dir) = start().await;
    // Nobody watching: the sender hears so, to deliver it itself.
    assert_eq!(client.notify("deploy done", None).await.unwrap(), 0);

    // A queue watcher alone gets no notices; a relay (the web server's kind, which
    // doesn't `show`) gets them without being counted.
    let (web, mut web_pushes) = Client::connect(&dir.join("run/o.sock")).await.unwrap();
    web.watch_queue().await.unwrap();
    assert_eq!(client.notify("still nobody", None).await.unwrap(), 0);
    web.watch_notices(false).await.unwrap();
    assert_eq!(client.notify("relay only", None).await.unwrap(), 0);
    loop {
        match tokio::time::timeout(Duration::from_secs(5), web_pushes.recv()).await {
            Ok(Some(ServerMsg::Notice { text, .. })) => {
                assert_eq!(text, "relay only");
                break;
            }
            Ok(Some(_)) => continue,
            other => panic!("the relay got no notice: {other:?}"),
        }
    }

    let (tui, mut tui_pushes) = Client::connect(&dir.join("run/o.sock")).await.unwrap();
    tui.watch_notices(true).await.unwrap();
    // Asking again doesn't count it twice.
    tui.watch_notices(true).await.unwrap();
    let sent = client
        .notify("  deploy\x1b[2J done\n ", Some(NoticeSound::Request))
        .await
        .unwrap();
    assert_eq!(sent, 1);
    let notice = loop {
        match tokio::time::timeout(Duration::from_secs(5), tui_pushes.recv()).await {
            Ok(Some(ServerMsg::Notice { text, sound, .. })) => break (text, sound),
            Ok(Some(_)) => continue,
            other => panic!("no notice: {other:?}"),
        }
    };
    // Control characters are gone, so a toast can't carry an escape sequence.
    assert_eq!(
        notice,
        ("deploy [2J done".to_string(), Some(NoticeSound::Request))
    );
    // The relay heard it too.
    loop {
        match tokio::time::timeout(Duration::from_secs(5), web_pushes.recv()).await {
            Ok(Some(ServerMsg::Notice { text, .. })) if text == "deploy [2J done" => break,
            Ok(Some(_)) => continue,
            other => panic!("the relay missed it: {other:?}"),
        }
    }
    assert!(client.notify("  \n ", None).await.is_err());
    // A viewer that goes away stops counting. A dropped `Client` keeps its socket
    // open, so this one is a connection of its own to close.
    assert_eq!(client.notify("two", None).await.unwrap(), 1);
    let mut raw = valkyrie_proto::ipc::connect(&dir.join("run/o.sock"))
        .await
        .unwrap();
    valkyrie_proto::codec::write_frame(
        &mut raw,
        &valkyrie_proto::ClientMsg::WatchNotices {
            req: 1,
            shows: true,
        },
    )
    .await
    .unwrap();
    let _: Option<ServerMsg> = valkyrie_proto::codec::read_frame(&mut raw).await.unwrap();
    assert_eq!(client.notify("three", None).await.unwrap(), 2);
    drop(raw);
    let mut watchers = 2;
    for _ in 0..50 {
        watchers = client.notify("anyone?", None).await.unwrap();
        if watchers == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(watchers, 1);
}

#[tokio::test]
async fn bell_and_failed_exit_queue_plain_programs() {
    let (client, mut pushes, _dir) = start().await;
    client.watch_queue().await.unwrap();
    let bell = client
        .spawn(sh("printf '\\a'; sleep 30", SIZE))
        .await
        .unwrap()
        .id;
    let q = wait_queue(&mut pushes, |q| q.len() == 1).await;
    assert_eq!(q[0].session, bell);
    assert_eq!(q[0].status.ask, Some(AskKind::Bell));
    assert_eq!(q[0].status.agent, "generic");

    let failed = client.spawn(sh("exit 3", SIZE)).await.unwrap().id;
    let q = wait_queue(&mut pushes, |q| q.len() == 2).await;
    let item = q.iter().find(|i| i.session == failed).unwrap();
    assert_eq!(item.status.state, AgentState::Blocked);
    assert_eq!(item.status.summary.as_deref(), Some("exited with code 3"));
    // Needs input ranks above blocked.
    assert_eq!(q[0].session, bell);
    client.kill(bell).await.unwrap();
}

#[tokio::test]
async fn claude_sessions_get_hook_settings_and_screen_heuristics() {
    let (client, mut pushes, dir) = start().await;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fake = bin.join("claude");
    // Echoes what Valkyrie passed it, then shows a folder-trust prompt.
    std::fs::write(
        &fake,
        "#!/bin/sh\nprintf '%s|%s|%s\\n' \"$1\" \"$VALK_SESSION\" \"$VALK_SOCKET\"\n\
         printf 'Quick safety check: Is this a project you created or one you trust?\\n'\nsleep 30\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    client.watch_queue().await.unwrap();
    let mut spec = sh("", SIZE);
    spec.command = vec![fake.to_string_lossy().into_owned()];
    let id = client.spawn(spec).await.unwrap().id;

    let q = wait_queue(&mut pushes, |q| q.len() == 1).await;
    assert_eq!(q[0].status.agent, "claude");
    assert_eq!(q[0].status.ask, Some(AskKind::Screen));
    assert!(!q[0].status.hooked);
    let text = client.dump(id).await.unwrap().replace('\n', "");
    let socket = std::path::absolute(dir.join("run/o.sock")).unwrap();
    assert!(
        text.starts_with(&format!("--settings|{id}|{}", socket.display())),
        "{text}"
    );
    // The displayed command is what the user typed, not the hook-augmented one.
    assert_eq!(client.list().await.unwrap()[0].command.len(), 1);
    client.kill(id).await.unwrap();
}

#[tokio::test]
async fn claude_titles_name_a_session_until_the_user_does() {
    let (client, _pushes, dir) = start().await;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fake = bin.join("claude");
    // Claude Code's titles: its placeholder, then the topic behind a spinner, then a
    // later retitle that must not move the name.
    std::fs::write(
        &fake,
        "#!/bin/sh\nprintf '\\033]0;\\342\\234\\263 Claude Code\\007'\nsleep 0.2\n\
         printf '\\033]0;\\342\\227\\220 Fix the login bug\\007'\nsleep 0.2\n\
         printf '\\033]0;\\342\\234\\263 Something else\\007ready'\nsleep 30\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let mut spec = sh("", SIZE);
    spec.command = vec![fake.to_string_lossy().into_owned()];
    let id = client.spawn(spec).await.unwrap().id;
    // A shell's title is its last command, never a name.
    let shell = client
        .spawn(sh("printf '\\033]0;make test\\007ok'; sleep 30", SIZE))
        .await
        .unwrap()
        .id;
    wait_dump(&client, id, |t| t.contains("ready")).await;
    wait_dump(&client, shell, |t| t.contains("ok")).await;
    let info = |id| {
        let client = client.clone();
        async move {
            let list = client.list().await.unwrap();
            list.into_iter().find(|s| s.id == id).unwrap()
        }
    };
    let s = info(id).await;
    assert_eq!(s.name, "Fix the login bug");
    assert!(s.auto_name);
    let sh_info = info(shell).await;
    assert_ne!(sh_info.name, "make test");
    assert!(!sh_info.auto_name);

    // The user's name wins; clearing it gives the topic back.
    client.rename(id, Some("auth".into())).await.unwrap();
    let s = info(id).await;
    assert_eq!((s.name.as_str(), s.auto_name), ("auth", false));
    client.rename(id, None).await.unwrap();
    let s = info(id).await;
    assert_eq!((s.name.as_str(), s.auto_name), ("Fix the login bug", true));
    client.kill(id).await.unwrap();
    client.kill(shell).await.unwrap();
}

#[tokio::test]
async fn every_session_writes_a_replayable_event_log() {
    let (client, _pushes, dir) = start().await;
    let id = client
        .spawn(sh("printf hi; sleep 30", SIZE))
        .await
        .unwrap()
        .id;
    wait_dump(&client, id, |t| t.contains("hi")).await;
    hook_at(
        &client,
        id,
        1,
        json!({"hook_event_name": "UserPromptSubmit"}),
    );
    for _ in 0..200 {
        if client.list().await.unwrap()[0].status.state == AgentState::Working {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    client.kill(id).await.unwrap();
    let log = std::fs::read_dir(dir.join("state/sessions"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.to_string_lossy().ends_with(".events.jsonl"))
        .unwrap();
    let lines: Vec<serde_json::Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let kinds: Vec<&str> = lines.iter().map(|l| l["k"].as_str().unwrap()).collect();
    assert_eq!(kinds[0], "start");
    assert!(kinds.contains(&"out"), "{kinds:?}");
    let hook = lines.iter().find(|l| l["k"] == "hook").unwrap();
    assert_eq!(hook["payload"]["hook_event_name"], "UserPromptSubmit");
    assert_eq!(hook["off"], 2, "points just past `hi` in the transcript");
    let state = lines.iter().find(|l| l["k"] == "state").unwrap();
    assert_eq!(state["status"]["state"], "working");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&log).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

// ---- Review regressions ----

#[tokio::test]
async fn a_client_dying_with_unread_frames_still_detaches() {
    let (client, _pushes, dir) = start().await;
    let id = client
        .spawn(sh("while :; do echo tick; sleep 0.01; done", SIZE))
        .await
        .unwrap()
        .id;
    let mut raw = tokio::net::UnixStream::connect(dir.join("run/o.sock"))
        .await
        .unwrap();
    valkyrie_proto::codec::write_frame(
        &mut raw,
        &valkyrie_proto::ClientMsg::Attach {
            req: 1,
            session: id,
            size: Some(SIZE),
        },
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(client.list().await.unwrap()[0].clients, 1);
    // Closing with unread data in the receive buffer sends RST: the daemon sees
    // ECONNRESET, not EOF.
    drop(raw);
    for _ in 0..200 {
        if client.list().await.unwrap()[0].clients == 0 {
            client.kill(id).await.unwrap();
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("attach count leaked");
}

#[tokio::test]
async fn hooks_from_a_different_agent_are_ignored_unless_the_session_is_plain() {
    let (client, _pushes, dir) = start().await;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fake = bin.join("claude");
    std::fs::write(&fake, "#!/bin/sh\nsleep 30\n").unwrap();
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let mut spec = sh("", SIZE);
    spec.command = vec![fake.to_string_lossy().into_owned()];
    let claude = client.spawn(spec).await.unwrap().id;
    let shell = client.spawn(sh("sleep 30", SIZE)).await.unwrap().id;

    // A `codex exec` run by Claude inherits VALK_SESSION.
    let prompt = json!({"hook_event_name": "UserPromptSubmit"});
    client.hook(claude, "codex", 1, prompt.clone()).unwrap();
    client.hook(shell, "codex", 1, prompt.clone()).unwrap();
    client
        .hook(shell, "nonsense", 2, json!({"hook_event_name": "Stop"}))
        .unwrap();
    let state = |id| {
        let client = client.clone();
        async move {
            let list = client.list().await.unwrap();
            list.into_iter().find(|s| s.id == id).unwrap().status
        }
    };
    for _ in 0..200 {
        if state(shell).await.state == AgentState::Working {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let s = state(shell).await;
    assert_eq!(s.state, AgentState::Working, "unknown agent must not apply");
    assert!(s.hooked);
    let c = state(claude).await;
    assert_eq!(c.state, AgentState::Idle);
    assert!(!c.hooked);
    assert_eq!(client.hello().await.unwrap(), valkyrie_proto::PROTOCOL);
    client.kill(claude).await.unwrap();
    client.kill(shell).await.unwrap();
}

/// DESIGN §8.3: a fresh daemon brings back what the last one hosted. The agent
/// resumes the conversation its hooks named, the shell starts over, and neither a
/// killed session, a program that ended, nor an arbitrary command comes back.
#[tokio::test]
async fn a_fresh_daemon_restores_agents_and_shells() {
    let (client, mut pushes, dir) = start().await;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let claude = bin.join("claude");
    std::fs::write(&claude, "#!/bin/sh\nexec sleep 100\n").unwrap();
    std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let spawn = |command: &[&str], name: &str| SpawnSpec {
        command: command.iter().map(|s| s.to_string()).collect(),
        cwd: Some(dir.to_path_buf()),
        name: Some(name.into()),
        size: SIZE,
        env: Vec::new(),
        worktree: None,
        hidden: false,
        ..Default::default()
    };
    let agent = client
        .spawn(spawn(
            &[claude.to_str().unwrap(), "--model", "x", "hello"],
            "agent",
        ))
        .await
        .unwrap()
        .id;
    // On a profile of its own (backlog #453), and unattended (backlog #450),
    // which both come back with it.
    let shell = client
        .spawn(SpawnSpec {
            profile: Some(valkyrie_proto::ContextProfile::None),
            unattended: Some(valkyrie_proto::Unattended {
                job: "nightly".into(),
                job_name: None,
                push: valkyrie_proto::PushPolicy::Never,
                quiet: false,
                ..Default::default()
            }),
            ..spawn(&["sh"], "shell")
        })
        .await
        .unwrap();
    assert_eq!(shell.profile, valkyrie_proto::ContextProfile::None);
    client
        .spawn(spawn(&["sleep", "100"], "sleeper"))
        .await
        .unwrap();
    let gone = client.spawn(spawn(&["sh"], "gone")).await.unwrap().id;
    client.spawn(spawn(&["true"], "quick")).await.unwrap();
    client
        .hook(
            agent,
            "claude",
            1,
            serde_json::json!({"hook_event_name": "SessionStart", "source": "startup",
                               "session_id": "conv-1"}),
        )
        .unwrap();
    client.kill(gone).await.unwrap();

    let list = valkyrie_daemon::restore_path(&dir.join("state"), &dir.join("run/o.sock"));
    let names = |text: &str| -> Vec<String> {
        let v: serde_json::Value = serde_json::from_str(text).unwrap();
        v["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap().to_owned())
            .collect()
    };
    // `quick` ends at once but stays listed for the exit grace, then goes.
    let mut text = String::new();
    for _ in 0..80 {
        text = std::fs::read_to_string(&list).unwrap_or_default();
        if text.contains("conv-1")
            && !text.is_empty()
            && names(&text) == ["agent", "shell", "sleeper"]
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(names(&text), ["agent", "shell", "sleeper"], "{text}");
    assert!(text.contains("conv-1"), "{text}");

    // The next daemon (the first one stands in for a dead one). Lists are per socket,
    // so another socket starts with nothing to restore until given this one's list.
    let next_list = valkyrie_daemon::restore_path(&dir.join("state"), &dir.join("run/next.sock"));
    assert_ne!(next_list, list);
    // Plus one that cannot come back now (its cwd is gone): it stays listed.
    let mut saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&list).unwrap()).unwrap();
    saved["sessions"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!(
        {"name": "lost", "command": ["sh"], "cwd": dir.join("gone").to_str().unwrap()}));
    std::fs::write(&next_list, saved.to_string()).unwrap();
    let (next, mut next_pushes) = start_in(&dir, "run/next.sock").await;
    let sessions = next.list().await.unwrap();
    let got: Vec<(&str, Vec<&str>)> = sessions
        .iter()
        .map(|s| {
            (
                s.name.as_str(),
                s.command.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (
                "agent",
                vec![
                    claude.to_str().unwrap(),
                    "--resume",
                    "conv-1",
                    "--model",
                    "x"
                ]
            ),
            ("shell", vec!["sh"]),
        ]
    );
    // Through symlinks: macOS's temp dir is under /var, a link to /private/var.
    let same = |p: &std::path::Path| std::fs::canonicalize(p).unwrap();
    assert!(sessions.iter().all(|s| same(&s.cwd) == same(&dir)));
    let profiles: Vec<_> = sessions.iter().map(|s| s.profile).collect();
    assert_eq!(
        profiles,
        [
            valkyrie_proto::ContextProfile::Full,
            valkyrie_proto::ContextProfile::None
        ]
    );
    let jobs: Vec<_> = sessions
        .iter()
        .map(|s| s.unattended.as_ref().map(|u| (u.job.as_str(), u.push)))
        .collect();
    assert_eq!(
        jobs,
        [None, Some(("nightly", valkyrie_proto::PushPolicy::Never))]
    );
    let mut kept = String::new();
    for _ in 0..30 {
        kept = std::fs::read_to_string(&next_list).unwrap_or_default();
        if !kept.is_empty() && names(&kept).len() == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(names(&kept), ["lost", "agent", "shell"], "{kept}");
    // Each daemon's `nightly` files its report as it ends, into the folder: only
    // then can that be deleted.
    client.watch_queue().await.unwrap();
    next.watch_queue().await.unwrap();
    for s in sessions {
        next.kill(s.id).await.unwrap();
    }
    for s in client.list().await.unwrap() {
        let _ = client.kill(s.id).await;
    }
    wait_reports(&mut pushes, |r| r.len() == 1).await;
    wait_reports(&mut next_pushes, |r| r.len() == 1).await;
}

/// A second look (backlog #441) or a peer's fix (backlog #718) a dead daemon left
/// pending isn't handed to the session that gets its number next; another daemon's,
/// beside it, stays.
#[tokio::test]
async fn a_fresh_daemon_drops_what_was_left_pending() {
    use valkyrie_context::{ghost, peerfix};
    let (_client, _pushes, dir) = start().await;
    let (next_socket, other) = (dir.join("run/next.sock"), dir.join("run/o.sock"));
    let left = |id| {
        [
            ghost::pending(&next_socket, id),
            peerfix::pending(&next_socket, id),
        ]
    };
    let others = [ghost::pending(&other, 1), peerfix::pending(&other, 1)];
    for path in left(1).iter().chain(&others) {
        ghost::leave(path, "for another session").unwrap();
    }

    let (next, _next_pushes) = start_in(&dir, "run/next.sock").await;
    let id = next.spawn(sh("sleep 100", SIZE)).await.unwrap().id;
    assert_eq!(id, 1);
    let [look, fix] = left(id);
    assert_eq!(ghost::claim(&look), None);
    assert_eq!(peerfix::claim(&fix), None);
    assert!(others.iter().all(|path| path.exists()));
    next.kill(id).await.unwrap();
}

#[tokio::test]
async fn exited_shells_and_successes_leave_the_list_failures_stay() {
    let (client, _pushes, _dir) = start().await;
    let shell = SpawnSpec {
        command: vec!["sh".into()],
        ..sh("", SIZE)
    };
    let exited = client.spawn(shell).await.unwrap().id;
    client.spawn(sh("exit 0", SIZE)).await.unwrap();
    let failed = client.spawn(sh("exit 3", SIZE)).await.unwrap().id;
    // `exit` passes on the last command's code; a shell leaves anyway.
    client.input(exited, b"false; exit\r".to_vec()).unwrap();
    let mut ids = Vec::new();
    for _ in 0..100 {
        ids = client.list().await.unwrap().iter().map(|s| s.id).collect();
        if ids == [failed] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(ids, [failed], "only the failure is still listed");
    // Kept, unlisted, for the restore list's grace; then dropped altogether.
    let mut dropped = false;
    for _ in 0..100 {
        if client.dump(exited).await.is_err() {
            dropped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(dropped, "an exited shell was never dropped");
    client.kill(failed).await.unwrap();
}

#[tokio::test]
async fn move_reorders_the_list() {
    let (client, _pushes, _dir) = start().await;
    let mut ids = Vec::new();
    for _ in 0..3 {
        ids.push(client.spawn(sh("sleep 30", SIZE)).await.unwrap().id);
    }
    let order =
        |list: Vec<valkyrie_proto::SessionInfo>| list.iter().map(|s| s.id).collect::<Vec<_>>();
    client.move_session(ids[2], 0).await.unwrap();
    assert_eq!(
        order(client.list().await.unwrap()),
        [ids[2], ids[0], ids[1]]
    );
    // Past the end goes last; a new session goes after them all.
    client.move_session(ids[2], 99).await.unwrap();
    let fourth = client.spawn(sh("sleep 30", SIZE)).await.unwrap().id;
    assert_eq!(
        order(client.list().await.unwrap()),
        [ids[0], ids[1], ids[2], fourth]
    );
    assert!(client.move_session(999, 0).await.is_err());
    for id in ids.into_iter().chain([fourth]) {
        client.kill(id).await.unwrap();
    }
}

#[tokio::test]
async fn a_client_that_stops_reading_holds_a_bounded_backlog_and_resyncs() {
    // A TUI whose terminal stalled (SSH from a sleeping laptop) stops taking pushes.
    let (client, mut pushes, _dir) = start().await;
    let id = client
        .spawn(sh("i=0; while :; do i=$((i+1)); echo line $i; done", SIZE))
        .await
        .unwrap()
        .id;
    client.attach(id, SIZE).await.unwrap();
    // Replies still arrive while the pushes pile up.
    let mut waited = 0;
    while !pushes.take_lagged() {
        client.dump(id).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        waited += 1;
        assert!(waited < 200, "never lagged");
    }
    let mut held = 0;
    while let Ok(msg) = pushes.try_recv() {
        assert!(matches!(msg, ServerMsg::Screen { .. }), "{msg:?}");
        held += 1;
    }
    assert!(held <= 1024, "held {held}");
    // Attaching again starts over from a full snapshot.
    client.attach(id, SIZE).await.unwrap();
    loop {
        if let ServerMsg::Screen { update, .. } = next_push(&mut pushes).await
            && update.full
        {
            break;
        }
    }
    client.kill(id).await.unwrap();
}

#[tokio::test]
async fn splits_keep_a_tabs_panes_together() {
    use valkyrie_proto::Side;
    let (client, mut pushes, _dir) = start().await;
    let a = client.spawn(sh("sleep 30", SIZE)).await.unwrap().id;
    let b = client.spawn(sh("sleep 30", SIZE)).await.unwrap().id;
    let c = client
        .split(a, Side::Right, sh("sleep 30", SIZE))
        .await
        .unwrap()
        .id;
    let d = client
        .split(c, Side::Down, sh("sleep 30", SIZE))
        .await
        .unwrap()
        .id;
    assert!(
        client
            .split(999, Side::Up, sh("sleep 30", SIZE))
            .await
            .is_err()
    );
    let tabs = || async {
        let (list, layouts) = client.list_tabs().await.unwrap();
        let order: Vec<u32> = list.iter().map(|s| s.id).collect();
        let panes: Vec<Vec<u32>> = layouts.iter().map(|p| p.sessions()).collect();
        (order, panes)
    };
    // A split pane follows the one it split, so the tab's panes stay together.
    assert_eq!(tabs().await, (vec![a, c, d, b], vec![vec![a, c, d]]));

    client.ratio(a, d, 300).await.unwrap();
    assert!(client.ratio(a, b, 300).await.is_err(), "not split");
    // Moves are by tab: any pane moves the whole tab.
    client.move_session(b, 0).await.unwrap();
    assert_eq!(tabs().await.0, [b, a, c, d]);
    client.move_session(d, 0).await.unwrap();
    assert_eq!(tabs().await.0, [a, c, d, b]);
    client.move_session(b, 1).await.unwrap();
    assert_eq!(
        tabs().await.0,
        [a, c, d, b],
        "one tab, so b is already second"
    );

    // One connection watches every pane, each at its size.
    let small = Size { cols: 20, rows: 5 };
    client
        .attach_panes(vec![(a, SIZE), (c, small), (d, small)])
        .await
        .unwrap();
    let mut seen = std::collections::HashMap::new();
    while seen.len() < 3 {
        if let ServerMsg::Screen { session, update } = next_push(&mut pushes).await {
            seen.entry(session).or_insert(update.size);
        }
    }
    assert_eq!((seen[&a], seen[&c], seen[&d]), (SIZE, small, small));

    // A pane that goes leaves the layout; the last one left is a plain tab.
    client.kill(c).await.unwrap();
    assert_eq!(tabs().await, (vec![a, d, b], vec![vec![a, d]]));
    client.kill(d).await.unwrap();
    assert_eq!(tabs().await, (vec![a, b], vec![]));
    for id in [a, b] {
        client.kill(id).await.unwrap();
    }
}

#[tokio::test]
async fn splits_come_back_after_a_restart() {
    use valkyrie_proto::Side;
    let (client, _pushes, dir) = start().await;
    let shell = |name: &str| SpawnSpec {
        command: vec!["sh".into()],
        cwd: Some(dir.to_path_buf()),
        name: Some(name.into()),
        size: SIZE,
        env: Vec::new(),
        worktree: None,
        hidden: false,
        ..Default::default()
    };
    let a = client.spawn(shell("left")).await.unwrap().id;
    client.spawn(shell("alone")).await.unwrap();
    let right = client
        .split(a, Side::Right, shell("right"))
        .await
        .unwrap()
        .id;
    let list = valkyrie_daemon::restore_path(&dir.join("state"), &dir.join("run/o.sock"));
    let mut text = String::new();
    for _ in 0..50 {
        text = std::fs::read_to_string(&list).unwrap_or_default();
        if text.contains("layouts") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(text.contains("layouts"), "{text}");
    // A reboot ends the shells before the daemon: one that exits leaves the lists
    // at once, but keeps its place in its split on the restore list.
    client.input(right, b"exit\n".to_vec()).unwrap();
    for _ in 0..50 {
        if client.list().await.unwrap().iter().all(|s| s.id != right) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (listed, layouts) = client.list_tabs().await.unwrap();
    assert!(listed.iter().all(|s| s.id != right) && layouts.is_empty());
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let text = std::fs::read_to_string(&list).unwrap();
    assert!(text.contains("layouts") && text.contains("right"), "{text}");

    let next_list = valkyrie_daemon::restore_path(&dir.join("state"), &dir.join("run/next.sock"));
    std::fs::write(&next_list, &text).unwrap();
    let (next, _p) = start_in(&dir, "run/next.sock").await;
    let (sessions, layouts) = next.list_tabs().await.unwrap();
    let name = |id: u32| sessions.iter().find(|s| s.id == id).unwrap().name.clone();
    let names: Vec<String> = sessions.iter().map(|s| s.name.clone()).collect();
    assert_eq!(names, ["left", "right", "alone"]);
    assert_eq!(layouts.len(), 1);
    let panes: Vec<String> = layouts[0].sessions().into_iter().map(name).collect();
    assert_eq!(panes, ["left", "right"]);
    for s in sessions {
        next.kill(s.id).await.unwrap();
    }
    for s in client.list().await.unwrap() {
        let _ = client.kill(s.id).await;
    }
}

// ---- M2: project decisions ----

use valkyrie_proto::{DecisionKind, DecisionStatus, NewDecision, ReviewAction};

/// Waits for a `Proposals` push satisfying `pred`, skipping other pushes.
async fn wait_proposals(pushes: &mut Pushes, pred: impl Fn(&[u32]) -> bool) -> Vec<u32> {
    let mut last = Vec::new();
    for _ in 0..50 {
        match tokio::time::timeout(Duration::from_secs(3), pushes.recv()).await {
            Ok(Some(ServerMsg::Proposals { items })) => {
                let ids: Vec<u32> = items.iter().map(|d| d.id).collect();
                if pred(&ids) {
                    return ids;
                }
                last = ids;
            }
            Ok(Some(_)) => {}
            Ok(None) => panic!("connection closed"),
            Err(_) => break,
        }
    }
    panic!("proposals never matched; last: {last:?}");
}

/// Plumbing only: who may make a decision active or review one depends on the
/// process asking, so crates/valkyrie/tests/decisions.rs checks that with real
/// sessions. Here the test process may be under an agent, or detached, so its
/// decisions are proposed and its reviews may be refused.
#[tokio::test]
async fn decisions_are_proposed_pushed_and_listed() {
    let (client, mut pushes, dir) = start().await;
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(repo.join("src")).unwrap();
    let repo = std::fs::canonicalize(repo).unwrap();
    client.watch_queue().await.unwrap();
    wait_proposals(&mut pushes, |p| p.is_empty()).await;

    let new = |title: &str| NewDecision {
        cwd: repo.join("src"),
        title: title.into(),
        body: "why".into(),
        kind: DecisionKind::Constraint,
        propose: true,
        supersedes: None,
        review_every: None,
        session: None,
        scope: None,
    };
    let first = client.decide(new("First")).await.unwrap();
    assert_eq!(first.status, DecisionStatus::Proposed);
    assert_eq!(first.project, repo);
    // Outside git (no HEAD), and never taken from the client.
    assert_eq!(first.provenance.commit, None);
    let second = client.decide(new("Second")).await.unwrap();
    wait_proposals(&mut pushes, |p| p == [first.id, second.id]).await;

    // Whoever asks, a review either goes through (and the push follows) or is
    // refused as not the user's.
    match client
        .review(
            repo.clone(),
            first.id,
            ReviewAction::Reject,
            Some(first.updated),
        )
        .await
    {
        Ok(d) => {
            assert_eq!(d.status, DecisionStatus::Rejected);
            wait_proposals(&mut pushes, |p| p == [second.id]).await;
        }
        Err(e) => assert!(e.to_string().contains("is for the user"), "{e:#}"),
    }

    let listed = client.decisions(Some(repo.join("src"))).await.unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(client.decisions(None).await.unwrap().len(), 2);
    // The files are where the store says, for the hook to read.
    let store = valkyrie_context::Store::new(dir.join("state/context"));
    assert_eq!(store.load(&repo).len(), 2);
}

#[tokio::test]
async fn spawn_can_start_in_a_new_worktree() {
    let (client, _pushes, dir) = start().await;
    let repo = dir.join("repos/app");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    };
    git(&["init", "--quiet"]);
    git(&["commit", "--quiet", "--allow-empty", "-m", "init"]);

    let info = client
        .spawn(SpawnSpec {
            cwd: Some(repo.clone()),
            name: Some("Fix login".into()),
            worktree: Some(String::new()),
            hidden: false,
            ..sh(
                "pwd; sleep 5",
                Size {
                    cols: 120,
                    rows: 10,
                },
            )
        })
        .await
        .unwrap();
    let made = std::fs::canonicalize(dir.join("repos/app-fix-login")).unwrap();
    assert_eq!(info.cwd, made);
    wait_dump(&client, info.id, |t| t.contains("app-fix-login")).await;

    // Outside a repository it refuses, and nothing starts.
    let err = client
        .spawn(SpawnSpec {
            cwd: Some(dir.join("repos")),
            worktree: Some(String::new()),
            hidden: false,
            ..sh("true", SIZE)
        })
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("not in a git repository"), "{err}");
    assert_eq!(client.list().await.unwrap().len(), 1);

    // A session that fails to start takes its worktree away with it.
    let err = client
        .spawn(SpawnSpec {
            command: Vec::new(),
            cwd: Some(repo.clone()),
            name: Some("broken".into()),
            worktree: Some(String::new()),
            hidden: false,
            ..sh("", SIZE)
        })
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("empty command"), "{err}");
    let broken = dir.join("repos/app-broken");
    for _ in 0..200 {
        if !broken.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!broken.exists(), "the failed session's worktree stayed");
}

/// ADR-0011 §6: a skill no agent read while the project was worked in is asked
/// about, and retired once the question has gone unanswered for long; a skill
/// read lately is left alone. Counting only, no model.
#[tokio::test]
async fn unread_skills_are_flagged_then_retired() {
    use valkyrie_proto::Provenance;
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = TempDir(std::env::temp_dir().join(format!(
        "valkyrie-test-idle-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )));
    let _ = std::fs::remove_dir_all(&*dir);
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let repo = std::fs::canonicalize(repo).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let day = 86_400;
    let store = valkyrie_context::Store::new(dir.join("state/context"));
    let skill = |title: &str, days_ago: u64| {
        let new = NewDecision {
            cwd: repo.clone(),
            title: title.into(),
            body: "1. Do it.".into(),
            kind: DecisionKind::Skill,
            propose: false,
            supersedes: None,
            review_every: None,
            session: None,
            scope: None,
        };
        let by = Provenance {
            by: "human".into(),
            ..Default::default()
        };
        store.decide(&new, by, now - days_ago * day).unwrap()
    };
    let old = skill("Cut a release", 100);
    let idle = skill("Rotate the keys", 100);
    let used = skill("Verify a change", 100);
    store
        .update_skill_use(&repo, now - 100 * day, |u| {
            // Ten sessions worked here lately; one read a skill.
            for i in 0..10 {
                u.sessions.insert(format!("s{i}"), now - day - i);
            }
            u.reads.insert(used.id, now - day);
            // The oldest was asked about 50 days ago, and nobody answered.
            u.flagged.insert((old.id, old.updated), now - 50 * day);
        })
        .unwrap();

    let (client, _pushes) = start_in(&dir, "run/o.sock").await;
    let list = client.decisions(Some(repo.clone())).await.unwrap();
    let get = |id: u32| list.iter().find(|d| d.id == id).unwrap();
    assert_eq!(get(old.id).status, DecisionStatus::Retired);
    assert!(
        get(idle.id).fresh.review.as_deref().is_some_and(|why| why
            .contains("no agent read it in 100 days of work here")
            && why.contains("retired in 45 days")),
        "{:?}",
        get(idle.id).fresh
    );
    assert_eq!(get(used.id).status, DecisionStatus::Active);
    assert_eq!(get(used.id).fresh.review, None);
    // When it was first asked about is kept, so a restart doesn't skip the wait.
    let asked = store.skill_use(&repo).flagged;
    assert_eq!(
        asked.keys().copied().collect::<Vec<_>>(),
        [(idle.id, idle.updated)]
    );
}

/// Backlog #550: the review queue is a card per active decision, with its
/// reach and evidence, what needs a look first and the quiet ones last.
#[tokio::test]
async fn the_review_queue_puts_what_needs_a_look_first() {
    use valkyrie_context::outcome::Record;
    use valkyrie_context::served::{Layer, Serve};
    use valkyrie_proto::{CardGroup, Provenance};
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = TempDir(std::env::temp_dir().join(format!(
        "valkyrie-test-cards-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )));
    let _ = std::fs::remove_dir_all(&*dir);
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let repo = std::fs::canonicalize(repo).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let day = 86_400;
    let store = valkyrie_context::Store::new(dir.join("state/context"));
    let decide = |title: &str, kind: DecisionKind, body: &str| {
        let new = NewDecision {
            cwd: repo.clone(),
            title: title.into(),
            body: body.into(),
            kind,
            propose: false,
            supersedes: None,
            review_every: None,
            session: None,
            scope: None,
        };
        let by = Provenance {
            by: "human".into(),
            ..Default::default()
        };
        store.decide(&new, by, now - 30 * day).unwrap()
    };
    let quiet = decide(
        "Use tabs",
        DecisionKind::Decision,
        "From your message: “tabs please”",
    );
    let policy = decide(
        "Ship as a PR",
        DecisionKind::Policy,
        "template: ship\nuntil: pr",
    );
    for (i, session) in ["a", "b", "c"].iter().enumerate() {
        let record = Record {
            at: now - day + i as u64,
            session: (*session).into(),
            policy: policy.id,
            scope: repo.display().to_string(),
            project: repo.display().to_string(),
            overridden: true,
            how: "reply".into(),
            via: None,
            said: Some("merge it yourself".into()),
            name: None,
        };
        store.record_outcome(&repo, &record, now).unwrap();
    }
    let serves = [
        Serve {
            session: "s1".into(),
            id: quiet.id,
            layer: Layer::Block,
            at: now - day,
        },
        Serve {
            session: "s2".into(),
            id: quiet.id,
            layer: Layer::Show,
            at: now - day,
        },
    ];
    store.record_served(&repo, &serves, now).unwrap();

    let (client, _pushes) = start_in(&dir, "run/o.sock").await;
    let cards = client.decision_cards(Some(repo.clone())).await.unwrap();
    let got: Vec<(u32, CardGroup)> = cards.iter().map(|c| (c.decision.id, c.group)).collect();
    assert_eq!(
        got,
        [(policy.id, CardGroup::Look), (quiet.id, CardGroup::Quiet)]
    );
    let o = cards[0].overridden.as_ref().unwrap();
    assert_eq!((o.overridden, o.flagged), (3, true));
    assert_eq!((cards[1].sessions, cards[1].reads), (2, 1));
    assert_eq!(cards[1].quote.as_deref(), Some("tabs please"));
    assert_eq!(client.decision_cards(None).await.unwrap().len(), 2);
}

/// `Hello` names the daemon's binary for clients to follow, and `Clients` lists the
/// clients that said who they are, each current only on the daemon's protocol and
/// binary. A connection that closes leaves the list.
#[tokio::test]
async fn clients_say_their_build_and_the_daemon_tells_who_is_behind() {
    use valkyrie_proto::ClientBuild;
    let (client, _pushes, dir) = start().await;
    let socket = dir.join("run/o.sock");
    let info = client.hello_info().await.unwrap();
    assert_eq!(info.exe.as_deref(), Some(Path::new("valk")));
    assert!(client.clients().await.unwrap().is_empty(), "a plain Hello");

    let current = ClientBuild::this("tui");
    let old_protocol = ClientBuild {
        protocol: valkyrie_proto::PROTOCOL - 1,
        pid: 2,
        ..ClientBuild::this("web")
    };
    let other_binary = ClientBuild {
        pid: 3,
        binary: Some((0, 0)),
        ..ClientBuild::this("web")
    };
    // Not a kind `valk upgrade` names: never listed.
    let stranger = ClientBuild {
        kind: "\x1b]0;pwned\x07".into(),
        pid: 5,
        ..ClientBuild::this("tui")
    };
    let mut held = Vec::new();
    for build in [&current, &old_protocol, &other_binary, &stranger] {
        let (c, p) = Client::connect(&socket).await.unwrap();
        c.hello_as(build.clone()).await.unwrap();
        held.push((c, p));
    }
    let mut clients = client.clients().await.unwrap();
    clients.sort_by_key(|c| c.client.pid);
    let seen: Vec<_> = clients.iter().map(|c| (c.client.pid, c.current)).collect();
    assert_eq!(
        seen,
        [(2, false), (3, false), (current.pid, true)],
        "{clients:?}"
    );

    drop(held);

    // A connection of its own to close: a dropped `Client` keeps its socket open.
    let mut raw = valkyrie_proto::ipc::connect(&socket).await.unwrap();
    let hello = valkyrie_proto::ClientMsg::Hello {
        req: 1,
        client: Some(ClientBuild { pid: 4, ..current }),
    };
    valkyrie_proto::codec::write_frame(&mut raw, &hello)
        .await
        .unwrap();
    let _: Option<valkyrie_proto::ServerMsg> =
        valkyrie_proto::codec::read_frame(&mut raw).await.unwrap();
    let listed = async || {
        client
            .clients()
            .await
            .unwrap()
            .iter()
            .any(|c| c.client.pid == 4)
    };
    assert!(listed().await);
    drop(raw);
    for _ in 0..100 {
        if !listed().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("a closed connection is still listed");
}

#[tokio::test]
async fn hidden_sessions_stay_off_the_lists_and_end_with_their_connection() {
    use valkyrie_proto::codec::{read_frame, write_frame};
    use valkyrie_proto::{ClientMsg, Reply};
    let (client, mut pushes, dir) = start().await;
    let shown = client.spawn(sh("sleep 30", SIZE)).await.unwrap().id;
    // A bare connection, which closing is a plain drop (a `Client` keeps its
    // socket open until the daemon hangs up).
    let mut conn = valkyrie_proto::ipc::connect(&dir.join("run/o.sock"))
        .await
        .unwrap();
    let mut spec = sh("printf mini-hi; sleep 30", SIZE);
    spec.hidden = true;
    write_frame(&mut conn, &ClientMsg::Spawn { req: 1, spec })
        .await
        .unwrap();
    let hidden = loop {
        match read_frame::<_, ServerMsg>(&mut conn).await.unwrap() {
            Some(ServerMsg::Ok {
                reply: Reply::Session { info },
                ..
            }) => break info.id,
            Some(ServerMsg::Err { message, .. }) => panic!("{message}"),
            _ => {}
        }
    };

    // Nobody lists it, but whoever knows its id can watch it.
    let ids: Vec<_> = client.list().await.unwrap().iter().map(|s| s.id).collect();
    assert_eq!(ids, vec![shown]);
    wait_dump(&client, hidden, |t| t.contains("mini-hi")).await;
    client.attach_panes(vec![(hidden, SIZE)]).await.unwrap();
    let ServerMsg::Screen { session, .. } = next_push(&mut pushes).await else {
        panic!("expected screen")
    };
    assert_eq!(session, hidden);

    // It goes with the connection that spawned it; the visible one stays.
    drop(conn);
    for _ in 0..100 {
        if client.dump(hidden).await.is_err() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        client.dump(hidden).await.is_err(),
        "hidden session survived"
    );
    assert!(client.dump(shown).await.is_ok());
    client.kill(shown).await.unwrap();
}

/// A newer client's request this daemon doesn't know fails on its own, saying to
/// upgrade, and the connection carries on: additions don't bump `PROTOCOL`.
#[tokio::test]
async fn a_request_from_a_newer_client_fails_alone() {
    use valkyrie_proto::codec::{read_frame, write_frame};
    use valkyrie_proto::{ClientMsg, Reply};
    let (_client, _pushes, dir) = start().await;
    let mut raw = valkyrie_proto::ipc::connect(&dir.join("run/o.sock"))
        .await
        .unwrap();
    let future = serde_json::json!({"t": "from_the_future", "req": 9, "what": 1});
    write_frame(&mut raw, &future).await.unwrap();
    // One without a `req`, like `Input`, is dropped without an answer.
    write_frame(&mut raw, &serde_json::json!({"t": "nudge_the_future"}))
        .await
        .unwrap();
    write_frame(&mut raw, &ClientMsg::List { req: 10 })
        .await
        .unwrap();
    let mut replies = Vec::new();
    while replies.len() < 2 {
        let msg = read_frame::<_, ServerMsg>(&mut raw).await.unwrap().unwrap();
        if matches!(msg, ServerMsg::Ok { .. } | ServerMsg::Err { .. }) {
            replies.push(msg);
        }
    }
    match &replies[0] {
        ServerMsg::Err { req: 9, message } => {
            assert!(message.contains("from_the_future"), "{message}");
            assert!(message.contains("valk upgrade"), "{message}");
        }
        other => panic!("expected an error for req 9, got {other:?}"),
    }
    assert!(
        matches!(
            &replies[1],
            ServerMsg::Ok {
                req: 10,
                reply: Reply::Sessions { .. }
            }
        ),
        "{:?}",
        replies[1]
    );
}

/// The daemon's `Hello` names its binary, so `valk upgrade` can tell another build
/// on the same protocol; this test process is the daemon's build.
#[tokio::test]
async fn hello_names_the_daemons_binary() {
    let (client, _pushes, _dir) = start().await;
    let info = client.hello_info().await.unwrap();
    assert_eq!(info.binary, valkyrie_proto::binary_id());
    assert!(!info.other_build());
}

/// Reads pushes until a `Reports` matches `pred`; returns it and the last queue
/// pushed on the way.
async fn wait_reports(
    pushes: &mut Pushes,
    pred: impl Fn(&[valkyrie_proto::RunReport]) -> bool,
) -> (Vec<valkyrie_proto::RunReport>, Option<Vec<QueueItem>>) {
    let mut queue = None;
    for _ in 0..100 {
        match tokio::time::timeout(Duration::from_secs(3), pushes.recv()).await {
            Ok(Some(ServerMsg::Reports { items })) if pred(&items) => return (items, queue),
            Ok(Some(ServerMsg::Queue { items, .. })) => queue = Some(items),
            Ok(Some(_)) => {}
            Ok(None) => panic!("connection closed"),
            Err(_) => break,
        }
    }
    panic!("reports never matched");
}

fn unattended(script: &str, job: &str, push: valkyrie_proto::PushPolicy) -> SpawnSpec {
    SpawnSpec {
        unattended: Some(valkyrie_proto::Unattended {
            job: job.into(),
            job_name: None,
            push,
            quiet: false,
            ..Default::default()
        }),
        ..sh(script, SIZE)
    }
}

#[tokio::test]
async fn a_jobs_reports_override_sets_its_reports_place() {
    use valkyrie_proto::{Place, PushPolicy};
    let (client, mut pushes, _dir) = start().await;
    client.watch_queue().await.unwrap();
    let mut spec = unattended("echo done", "build", PushPolicy::Never);
    let run = spec.unattended.as_mut().unwrap();
    run.reports = Some(Place::Project);
    // A client can't pick the place itself: the daemon decides it.
    run.place = Place::Personal;
    client.spawn(spec).await.unwrap();
    let (reports, _) = wait_reports(&mut pushes, |r| r.len() == 1).await;
    assert_eq!(reports[0].place, Place::Project);
}

#[tokio::test]
async fn an_unattended_run_files_a_report_and_never_queues() {
    use valkyrie_proto::PushPolicy;
    let (client, mut pushes, _dir) = start().await;
    client.watch_queue().await.unwrap();
    let (reports, _) = wait_reports(&mut pushes, |_| true).await;
    assert!(reports.is_empty());

    // A plain command that fails: its screen is the report.
    let failed = client
        .spawn(unattended(
            "echo disk 91% full; exit 3",
            "disk",
            PushPolicy::OnFailure,
        ))
        .await
        .unwrap();
    assert_eq!(failed.unattended.as_ref().unwrap().job, "disk");
    let (reports, queue) = wait_reports(&mut pushes, |r| r.len() == 1).await;
    let r = &reports[0];
    assert_eq!(
        (r.job.as_str(), r.session, r.ok),
        ("disk", failed.id, false)
    );
    assert_eq!(r.why.as_deref(), Some("exited 3"));
    assert!(r.message.contains("disk 91% full"), "{}", r.message);
    assert!(!r.read);
    assert_eq!(r.push, PushPolicy::OnFailure);
    assert_eq!(r.started, failed.created_unix);
    // Its folder is outside every listed repository: a personal report, for
    // Chat (#526), whatever the client sent.
    assert_eq!(r.place, valkyrie_proto::Place::Personal);
    // A failed plain program would be Stuck; an unattended one never queues.
    assert!(queue.unwrap_or_default().is_empty());

    // An agent run that stops on a permission: a failure report, not Needs you.
    let id = client
        .spawn(unattended("sleep 30", "mail", PushPolicy::Always))
        .await
        .unwrap()
        .id;
    hook_at(
        &client,
        id,
        1,
        json!({"hook_event_name": "UserPromptSubmit"}),
    );
    hook_at(
        &client,
        id,
        2,
        json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash",
               "tool_input": {"command": "rm -rf build"}}),
    );
    let (reports, queue) = wait_reports(&mut pushes, |r| r.len() == 2).await;
    let r = &reports[0];
    assert_eq!((r.session, r.ok), (id, false));
    assert_eq!(r.why.as_deref(), Some("stopped for a permission"));
    assert_eq!(r.message, "Permission: Bash rm -rf build");
    assert!(queue.unwrap_or_default().is_empty());
    let status = client
        .list()
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.id == id)
        .unwrap()
        .status;
    assert_eq!(status.state, AgentState::NeedsInput);
    assert!(!status.seen);

    // Answered at the desk, its turn ends: one report a run, so no second.
    hook_at(
        &client,
        id,
        3,
        json!({"hook_event_name": "PostToolUse", "tool_name": "Bash"}),
    );
    hook_at(
        &client,
        id,
        4,
        json!({"hook_event_name": "Stop", "last_assistant_message": "Cleaned."}),
    );
    finished_of(&client, id).await;

    // Opening it marks it read, and the run's state seen.
    let report = reports[0].id;
    client.mark_report_read(report).await.unwrap();
    let (reports, _) =
        wait_reports(&mut pushes, |r| r.iter().any(|r| r.id == report && r.read)).await;
    assert_eq!(reports.len(), 2);
    let status = client
        .list()
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.id == id)
        .unwrap()
        .status;
    assert!(status.seen);
    assert!(client.mark_report_read(999).await.is_err());
    client.kill(id).await.unwrap();
}

#[tokio::test]
async fn an_unattended_turn_end_reports_the_whole_last_reply() {
    let (client, mut pushes, _dir) = start().await;
    client.watch_queue().await.unwrap();
    let id = client
        .spawn(unattended(
            "sleep 30",
            "brief",
            valkyrie_proto::PushPolicy::Never,
        ))
        .await
        .unwrap()
        .id;
    hook_at(
        &client,
        id,
        1,
        json!({"hook_event_name": "UserPromptSubmit"}),
    );
    let long = format!("Morning brief.\n{}", "- item\n".repeat(50));
    hook_at(
        &client,
        id,
        2,
        json!({"hook_event_name": "Stop", "last_assistant_message": long}),
    );
    let (reports, _) = wait_reports(&mut pushes, |r| r.len() == 1).await;
    assert!(reports[0].ok);
    assert_eq!(reports[0].message, long.trim());
    assert_eq!(reports[0].headline(), "Morning brief.");
    client.kill(id).await.unwrap();
}

/// Session `id`'s status once its turn has ended.
async fn finished_of(client: &Client, id: u32) -> valkyrie_proto::AgentStatus {
    for _ in 0..300 {
        let status = client
            .list()
            .await
            .unwrap()
            .into_iter()
            .find(|s| s.id == id)
            .unwrap()
            .status;
        if status.state == AgentState::ReviewReady {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the turn never ended");
}

/// Runs of `name`, newest first, once `pred` holds for them.
async fn wait_runs(
    client: &Client,
    name: &str,
    pred: impl Fn(&[valkyrie_proto::JobRunRecord]) -> bool,
) -> Vec<valkyrie_proto::JobRunRecord> {
    let mut runs = Vec::new();
    for _ in 0..150 {
        let reply = client
            .jobs(valkyrie_proto::JobAction::History {
                name: Some(name.into()),
            })
            .await
            .unwrap();
        let valkyrie_proto::Reply::JobRuns { runs: got } = reply else {
            panic!("expected runs");
        };
        runs = got;
        if pred(&runs) {
            return runs;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("runs never matched; last: {runs:?}");
}

/// Adding and running scheduled jobs is the user's (backlog #479), over the
/// socket as in the daemon: this test's own process is an agent's, or has no
/// terminal (CI), and is refused, unless someone runs it from their own
/// terminal. Listing jobs and reading their history is anyone's. The runs
/// themselves are tested in the daemon's `jobs` module, as the user.
#[tokio::test]
async fn adding_or_running_a_job_over_the_socket_is_the_users() {
    use valkyrie_proto::{Job, JobAction, JobEnv, JobRun, PushPolicy, Reply};
    let (client, _pushes, _dir) = start().await;
    let put = JobAction::Put {
        job: Box::new(Job {
            name: "backup".into(),
            cron: "0 7 * * *".into(),
            folder: std::env::temp_dir(),
            profile: None,
            push: PushPolicy::Never,
            timeout_secs: None,
            paused: false,
            quiet: false,
            reports: None,
            run: JobRun::Command {
                argv: vec!["true".into()],
                env: JobEnv::Inherit,
            },
        }),
        replace: false,
    };
    let at_a_terminal = match client.jobs(put).await {
        Ok(_) => true,
        Err(e) => {
            let e = e.to_string();
            assert!(e.starts_with("adding a job is for the user, not "), "{e}");
            false
        }
    };
    let run = JobAction::Run {
        name: "backup".into(),
        retry: false,
    };
    match client.jobs(run).await {
        Ok(_) => assert!(at_a_terminal),
        Err(e) => {
            assert!(!at_a_terminal, "{e:#}");
            assert!(
                e.to_string()
                    .starts_with("running a job is for the user, not "),
                "{e:#}"
            );
        }
    }
    let Reply::Jobs { jobs, .. } = client.jobs(JobAction::List).await.unwrap() else {
        panic!("expected jobs");
    };
    assert_eq!(jobs.len(), usize::from(at_a_terminal));
    assert!(wait_runs(&client, "backup", |_| true).await.len() <= 1);
}

/// #475: the per-daemon stores (reports, launch offers, reruns) save through
/// `ensure_private_dir(state_dir)`, which refuses a 0755 folder. The daemon makes
/// a fresh state folder 0700, and tightens a loose one we own, such as one an older
/// CLI made with a plain `create_dir_all`.
#[tokio::test]
async fn state_folder_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    for loose in [false, true] {
        let dir = scratch();
        if loose {
            std::fs::DirBuilder::new()
                .create(dir.join("state"))
                .unwrap();
            std::fs::set_permissions(dir.join("state"), std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
        start_in(&dir, "run/o.sock").await;
        assert_eq!(mode(&dir.join("state")), 0o700, "loose={loose}");
    }
}

/// A temp dir like `start`'s, with no daemon in it yet.
fn scratch() -> TempDir {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "valkyrie-test-private-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    TempDir(dir)
}
