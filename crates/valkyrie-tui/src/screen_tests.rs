//! What the smaller screens draw, empty, loaded and narrow, and the keys their own
//! tests leave out (backlog #610).

use crate::tests::{answering_app, info, queued};
use crate::{backlog, chats, digest, jobs, reports, review_run, supervisor, watch};
use jiff::tz::TimeZone;
use ratatui::{Frame, Terminal, backend::TestBackend};
use serde_json::{Value, from_value, json};
use valkyrie_proto::supervisor::Watch;
use valkyrie_proto::{
    AgentState, AskKind, ChatSettings, ClientMsg, Digest, DigestEntry, Item, Job, JobEnv,
    JobProposal, JobRunRecord, JobView, PastSession, PrReview, RunReport, SearchHit, SessionInfo,
    SessionKind, SupervisorEntry,
};

const T: &crate::theme::Theme = &crate::theme::VALKYRIE;
const HOUR: u64 = 3_600_000;
const NOW: u64 = 1_795_000_000_000;
const WIDE: (u16, u16) = (120, 30);
const NARROW: (u16, u16) = (44, 24);

/// What `draw` puts on a screen of this size, each run of spaces as one.
fn drawn((w, h): (u16, u16), draw: impl FnOnce(&mut Frame)) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(draw).unwrap();
    let cells = &term.backend().buffer().content;
    let row = |r: &[ratatui::buffer::Cell]| {
        let text: String = r.iter().map(|c| c.symbol()).collect();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    cells
        .chunks(w as usize)
        .map(row)
        // Its keys, which `?` shows, after the screen.
        .chain([crate::keysheet::said()])
        .collect::<Vec<_>>()
        .join("\n")
}

#[track_caller]
fn has(screen: &str, want: &[&str]) {
    for w in want {
        assert!(screen.contains(w), "no {w:?} on:\n{screen}");
    }
}

#[track_caller]
fn lacks(screen: &str, gone: &[&str]) {
    for w in gone {
        assert!(!screen.contains(w), "{w:?} on:\n{screen}");
    }
}

fn of<V: serde::de::DeserializeOwned>(v: Value) -> V {
    from_value(v).unwrap()
}

// Watch.

fn watched(id: u32, name: &str, state: AgentState) -> SessionInfo {
    let mut s = info(id);
    s.name = name.into();
    s.board = Some(u64::from(id));
    s.status.state = state;
    s
}

#[tokio::test]
async fn watch_shows_each_tile_its_state_and_the_bottom_of_its_screen() {
    let dir = std::env::temp_dir().join(format!("valk-tui-tiles-{}", std::process::id()));
    let mut ended = watched(3, "gone", AgentState::Working);
    ended.exited = Some(Some(0));
    ended.overlap = Some("also edits src/a.rs".into());
    let mut busy = watched(1, "login", AgentState::Working);
    busy.status.summary = Some("fixing the form".into());
    busy.report = Some("tests 4/9".into());
    let asker = watched(2, "asker", AgentState::NeedsInput);
    let (mut app, sent) = answering_app(&dir, vec![busy, asker.clone(), ended]).await;
    let show =
        |app: &crate::App, size| drawn(size, |f| app.draw_watch(f, app.watch.as_ref().unwrap()));

    app.open_watch().await;
    let wide = show(&app, WIDE);
    has(
        &wide,
        &[
            "Watch · 3 of",
            "▌1",
            "login",
            "fixing the form ▸ tests 4/9",
            "$ session 1 runs",
            "$ session 2 runs",
            "also edits src/a.rs",
            "↩ attach · / write to it · f stop watching",
        ],
    );
    lacks(&wide, &["1-9 answer"]);
    // Two a row, then the odd one: the first two share a line.
    let first = wide.lines().find(|l| l.contains("login")).unwrap();
    assert!(first.contains("asker"), "{first}");
    // Narrow, they stack.
    let narrow = show(&app, NARROW);
    let first = narrow.lines().find(|l| l.contains("login")).unwrap();
    assert!(!first.contains("asker"), "{first}");
    has(&narrow, &["asker", "gone"]);
    // Too low for its screen: the name still shows.
    has(&show(&app, (44, 12)), &["login"]);

    // Only one that asks is answered.
    app.watch_keys(b"1").await;
    assert_eq!(app.status, "1-9 answer a session that asks");
    app.queue = vec![queued(2)];
    app.watch_keys(b"j1").await;
    assert_eq!(app.status, "1-9 answer a session that asks", "idle, listed");
    let mut q = queued(2);
    q.name = "asker".into();
    q.status.state = AgentState::NeedsInput;
    q.status.ask = Some(AskKind::Permission);
    app.queue = vec![q];
    has(&show(&app, WIDE), &["1-9 answer"]);
    app.watch_keys(b"1").await;
    assert_eq!(app.status, "answered asker with 1");

    // A line for it, its Enter a moment later.
    app.watch_keys(b"/go on").await;
    has(&show(&app, WIDE), &["to asker go on"]);
    app.watch_keys(b"\r").await;
    assert_eq!(app.status, "sent to asker");
    let typed = || -> Vec<(u32, Vec<u8>)> {
        let sent = sent.lock().unwrap();
        sent.iter()
            .filter_map(|m| match m {
                ClientMsg::Input { session, data } => Some((*session, data.to_vec())),
                _ => None,
            })
            .collect()
    };
    let all = [
        (2, b"1".to_vec()),
        (2, b"go on".to_vec()),
        (2, b"\r".to_vec()),
    ];
    for _ in 0..200 {
        if typed().len() >= all.len() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(typed(), all);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn watch_is_left_emptied_and_clicked() {
    let dir = std::env::temp_dir().join(format!("valk-tui-watch-{}", std::process::id()));
    let list = vec![
        watched(1, "login", AgentState::Working),
        watched(2, "docs", AgentState::Idle),
    ];
    let (mut app, sent) = answering_app(&dir, list).await;
    app.open_watch().await;
    let page = |app: &crate::App| {
        drawn(WIDE, |f| app.draw_watch(f, app.watch.as_ref().unwrap()));
    };
    page(&app);
    // A press gives a tile the keys; outside them, nothing.
    let find = |app: &crate::App, id| {
        let w = app.watch.as_ref().unwrap();
        (0..WIDE.0)
            .map(|x| (x, 6))
            .find(|&(x, y)| w.tile_at(x, y) == Some(id))
            .unwrap()
    };
    let (x, y) = find(&app, 2);
    app.watch_mouse(x, y).await;
    assert_eq!(app.watch.as_ref().unwrap().focus, 1);
    app.watch_mouse(0, WIDE.1 - 1).await;
    assert_eq!(app.watch.as_ref().unwrap().focus, 1);
    // `f` stops watching the one with the keys.
    app.watch_keys(b"f").await;
    assert_eq!(app.status, "stopped watching docs");
    let off = sent.lock().unwrap().iter().any(|m| {
        matches!(
            m,
            ClientMsg::Board {
                session: 2,
                on: false,
                ..
            }
        )
    });
    assert!(off);
    app.toggle_watch(99).await;
    // A press on the one that has the keys attaches it.
    let (x, y) = find(&app, 2);
    app.watch_mouse(x, y).await;
    assert_eq!(app.view.as_ref().map(|v| v.id), Some(2));
    app.view = None;

    app.sessions.clear();
    app.open_watch().await;
    for size in [WIDE, NARROW] {
        let empty = drawn(size, |f| app.draw_watch(f, app.watch.as_ref().unwrap()));
        has(&empty, &["Watch · 0 of", "Not watching anything."]);
    }
    app.watch_keys(b"q").await;
    assert!(app.watch.is_none());
    // Closed, a late read, key or press does nothing.
    app.load_watch().await;
    app.watch_keys(b"j").await;
    app.watch_mouse(5, 5).await;
    assert!(app.watch.is_none());
    let mut idle = info(5);
    idle.name = "new".into();
    app.sessions = vec![idle];
    app.toggle_watch(5).await;
    assert_eq!(app.status, "watching new · F shows it");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_line_to_a_tile_is_dropped_by_ctrl_c_and_edited_by_the_arrows() {
    let mut page = watch::Page::default();
    assert!(page.keys(b"/ab\x1b[Dc\x03", &[4]).is_empty());
    assert_eq!(page.typing_to(), None);
    assert_eq!(
        page.keys(b"/ab\x1b[Dc\r", &[4]),
        [watch::Do::Say(4, "acb".into())]
    );
    assert!(page.at_list());
}

// Reports.

fn report(id: u64, ok: bool, read: bool) -> RunReport {
    of(json!({
        "id": id, "job": format!("job{id}"), "session": 3, "started": 0, "cwd": "/srv/mail",
        "agent": "claude", "ok": ok, "why": if ok { None } else { Some("timed out") },
        "message": format!("Said {id}.\n\n- a point"), "at_ms": NOW - id * HOUR, "read": read,
        "place": "personal"
    }))
}

#[test]
fn reports_draws_the_list_a_report_and_what_can_be_done_with_it() {
    let list = [report(1, true, false), report(2, false, true)];
    let show = |p: &reports::Page, list: &[RunReport], live: bool, size| {
        drawn(size, |f| p.draw(f, list, |_| live, |_| live, NOW, T))
    };
    let mut page = reports::Page::list();
    has(
        &show(&page, &[], false, WIDE),
        &["Reports · 0", "None yet: a run started with"],
    );
    let all = show(&page, &list, false, WIDE);
    has(
        &all,
        &[
            "Reports · 2",
            "▌ ● job1 · done Said 1.",
            "1h",
            "● job2 · timed out Said 2.",
            "2h",
            "↩ read · j k move · esc close",
        ],
    );
    has(&show(&page, &list, false, NARROW), &["job1", "job2"]);
    // Longer than the screen, it follows the cursor.
    let many: Vec<RunReport> = (1..40).map(|i| report(i, true, true)).collect();
    let none = |_: &RunReport| None;
    let no_job = |_: &RunReport| None::<String>;
    let mut down = reports::Page::list();
    down.keys(&b"j".repeat(60), &many, none, no_job);
    let end = show(&down, &many, false, NARROW);
    has(&end, &["● job38"]);
    lacks(&end, &["● job1 "]);
    down.keys(&b"k".repeat(60), &many, none, no_job);
    has(&show(&down, &many, false, NARROW), &["▌ ● job1 "]);

    page.keys(b"j\r", &list, none, no_job);
    let one = show(&page, &list, true, WIDE);
    has(
        &one,
        &[
            "● Failed: timed out",
            "finished ",
            "agent claude · folder /srv/mail",
            "Said 2.",
            "a point",
            "r run again · o open its job · s open its session · c reply",
        ],
    );
    let gone = show(&page, &list, false, WIDE);
    has(&gone, &["c reply"]);
    lacks(&gone, &["run again", "s session"]);

    // A long one scrolls, no further than its end.
    let mut long = report(7, true, false);
    long.message = (1..80).map(|i| format!("line {i}\n\n")).collect();
    let long = [long];
    let mut page = reports::Page::reading(7);
    has(&show(&page, &long, false, WIDE), &["line 1\n"]);
    page.keys(b"jjjjj", &long, none, no_job);
    let down = show(&page, &long, false, WIDE);
    lacks(&down, &["line 1\n"]);
    page.keys(&b"j".repeat(300), &long, none, no_job);
    has(&show(&page, &long, false, WIDE), &["line 78"]);
    page.keys(&b"k".repeat(400), &long, none, no_job);
    has(&show(&page, &long, false, WIDE), &["line 1\n"]);

    let mut silent = report(8, true, false);
    silent.message.clear();
    let page = reports::Page::reading(8);
    has(
        &show(&page, &[silent], false, WIDE),
        &["The run left no message."],
    );
    has(&show(&page, &[], false, WIDE), &["No such report"]);
}

/// The run's length, trigger and tokens come from the job's history; without
/// it the page says what the report knows. A command's output keeps its columns
/// and its `#` lines, and a line too wide goes on under itself.
#[test]
fn a_report_says_its_runs_facts_and_shows_output_as_printed() {
    let show = |p: &reports::Page, r: &RunReport, size| {
        let list = [r.clone()];
        drawn(size, |f| p.draw(f, &list, |_| false, |_| true, NOW, T))
    };
    let mut r = report(9, true, true);
    r.started = r.at_ms / 1000 - 95;
    let mut page = reports::Page::reading(9);
    assert_eq!(page.wants_run(), Some(9));
    let before = show(&page, &r, WIDE);
    has(&before, &["● Done", "took 1m 35s"]);
    lacks(&before, &["started by", "tokens"]);

    let mut run = a_run(3, "now", Some((221_000, true)));
    run.usage = Some(of(
        json!({"input_tokens": 48_200, "output_tokens": 1_900, "cost_usd": 0.061}),
    ));
    page.run_read(9, Some(run));
    assert_eq!(page.wants_run(), None);
    for size in [WIDE, NARROW] {
        has(
            &show(&page, &r, size),
            &[
                "took 3m 41s",
                "started by you",
                "tokens 48.2k in · 1.9k out · $0.061",
            ],
        );
    }

    r.agent = "generic".into();
    r.ok = false;
    r.why = Some("exited 1".into());
    r.message = format!(
        "# backup\nSOURCE    SIZE\n~/code  3.1 GB\n{}END",
        "x".repeat(200)
    );
    let list = [r.clone()];
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(WIDE.0, WIDE.1)).unwrap();
    terminal
        .draw(|f| page.draw(f, &list, |_| false, |_| true, NOW, T))
        .unwrap();
    let raw = terminal.backend().to_string();
    for want in ["Failed: exited 1", "# backup", "SOURCE    SIZE", "xEND"] {
        assert!(raw.contains(want), "{want}: {raw}");
    }
    assert!(!raw.contains("generic"), "{raw}");

    r.why = Some("asked a question".into());
    has(&show(&page, &r, WIDE), &["● Asked a question"]);
}

#[test]
fn a_failed_runs_preview_and_an_outcome_without_a_reason() {
    let mut r = report(2, false, false);
    r.message = (1..40).map(|i| format!("l{i}\n")).collect();
    let lines: Vec<String> = reports::failed_lines(&r, T)
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(&lines[..4], ["timed out", "/srv/mail", "", "l1"]);
    assert_eq!(lines.last().unwrap(), "l20", "the top of it only");
    r.why = None;
    assert_eq!(reports::outcome(&r), "failed");
}

// Supervisor.

fn waits() -> Vec<supervisor::Wait> {
    let mut flagged = queued(4);
    flagged.name = "app".into();
    flagged.flag = Some(of(json!({
        "reason": "PR #98 conflicts with main", "pr": "https://github.com/o/r/pull/98", "seq": 7,
        "step": {"action": "merge-base", "why": "conflicting", "alt": "leave"}
    })));
    let launch = of(json!({
        "id": 5, "project": "/r/app", "item": 45, "number": 12, "title": "fix it",
        "why": "its blockers shipped", "agent": "claude", "made": 0
    }));
    let policy = of(json!({
        "id": 31, "project": "/r/app", "title": "merge-base on conflicting", "body": "",
        "kind": "policy", "status": "proposed", "created": 0, "updated": 3
    }));
    supervisor::waiting(&[flagged, queued(5)], &[launch], &[policy])
}

#[test]
fn supervisor_draws_what_waits_the_pull_requests_and_the_log() {
    let show =
        |p: &supervisor::Page, w: &[supervisor::Wait], size| drawn(size, |f| p.draw(f, w, NOW, T));
    let mut page = supervisor::Page::default();
    has(
        &show(&page, &[], WIDE),
        &[
            "Waiting on you · 0",
            "Nothing: no flag, ready item or policy waits.",
            "Loading…",
        ],
    );
    let at = NOW / 1000;
    let entry = |said: &str, policy: Option<u32>| -> SupervisorEntry {
        of(json!({"at": at - 7200, "project": "/r/app", "said": said, "policy": policy}))
    };
    page.loaded(Ok((vec![], true)));
    page.watched(Ok(Watch {
        prs: vec![],
        polled_at: Some(at - 60),
        next_at: Some(at + 180),
        on: true,
    }));
    has(
        &show(&page, &[], WIDE),
        &[
            "0 PRs, read 1m ago, next in 3m",
            "No open pull request of yours.",
            "Nothing yet.",
        ],
    );
    let pr = |state: &str, item: Option<u32>, branch: Option<&str>| {
        of(
            json!({"url": "u", "project": "/r/app", "item": item, "branch": branch,
            "state": state, "detail": format!("it is {state}"), "read_at": at}),
        )
    };
    page.watched(Ok(Watch {
        prs: vec![
            pr("green", Some(45), None),
            pr("pending", None, Some("fix/x")),
            pr("conflicting", None, None),
            pr("unknown", None, None),
        ],
        polled_at: Some(at),
        next_at: None,
        on: true,
    }));
    page.numbers.insert(45, 12);
    page.loaded(Ok((
        vec![
            entry("you took: fix CI", None),
            entry("policy took: base", Some(3)),
        ],
        true,
    )));
    let waits = waits();
    assert_eq!(waits.len(), 3, "one with no step offered doesn't wait here");
    has(
        &show(&page, &waits, WIDE),
        &[
            "Waiting on you · 3",
            "▌ PR app: PR #98 conflicts with main",
            "ready #12 fix it (its blockers shipped) a start · d leave",
            "policy #31 merge-base on conflicting a accept · d reject",
            "4 PRs, read",
            "it is green #12",
            "it is pending fix/x",
            "What it did · last 90 days",
            "2h you took: fix CI app",
            "a take · o other step · d leave · c orchestrator · / search",
        ],
    );
    has(&show(&page, &waits, NARROW), &["Waiting on you · 3", "PR"]);
    page.keys(b"jj", &waits);
    has(&show(&page, &waits, WIDE), &["▌ policy"]);
    page.keys(b"kk", &waits);

    // The other step, and nothing to take with nothing there.
    assert_eq!(
        page.keys(b"o", &waits),
        [supervisor::Do::TakeStep {
            session: 4,
            seq: 7,
            action: valkyrie_proto::StepAction::Leave
        }]
    );
    assert!(page.keys(b"oad", &[]).is_empty());

    // A search narrows both, and says how to end it.
    page.keys(b"/base", &waits);
    let found = show(&page, &waits, WIDE);
    has(
        &found,
        &[
            "Waiting on you · 1",
            "policy took: base",
            "↩ keep esc clear",
        ],
    );
    lacks(&found, &["fix it", "you took: fix CI"]);
    page.keys(b"\r", &waits);
    has(
        &show(&page, &waits, WIDE),
        &["Waiting on you · 1", "a take"],
    );
    page.keys(b"\x1b", &waits);
    has(&show(&page, &waits, WIDE), &["Waiting on you · 3"]);
    assert_eq!(page.keys(b"q", &waits), [supervisor::Do::Close]);

    page.loaded(Ok((vec![], false)));
    has(
        &show(&page, &[], WIDE),
        &["the supervisor is off: `valk supervise on`"],
    );
    page.loaded(Err("no daemon".into()));
    page.watched(Err("no gh".into()));
    has(
        &show(&page, &[], WIDE),
        &[
            "Couldn't load it: no daemon · trying again",
            "Couldn't load it: no gh · trying again",
        ],
    );
}

// The review run.

fn pr(n: u32) -> String {
    format!("https://github.com/o/r/pull/{n}")
}

fn review(n: u32) -> PrReview {
    of(json!({
        "url": pr(n), "title": "Fix the login page",
        "watched": {"url": pr(n), "project": "/r", "branch": "fix/login", "state": "green",
            "detail": "checks passed", "read_at": 1, "order": 2},
        "session": 1, "files": [], "omitted": 0
    }))
}

#[test]
fn a_review_run_draws_reading_the_pr_its_handoff_and_what_went_wrong() {
    let show = |r: &review_run::Run, size| drawn(size, |f| r.draw(f, f.area(), T));
    let keys = |r: &review_run::Run| -> String { r.shown_keys().said() };
    let mut run = review_run::Run::new(vec![pr(7), pr(8)]).unwrap();
    has(
        &show(&run, WIDE),
        &["review run 1 of 2", "PR #7 reading it…"],
    );
    assert_eq!(
        keys(&run),
        "c comment · → skip · o browser · ↩ read the file · j k move · esc leave"
    );

    run.loaded(&pr(7), Err("gh isn't here".into()));
    has(&show(&run, WIDE), &["couldn't read it: gh isn't here"]);
    lacks(&keys(&run), &["merge"]);

    let mut r = review(7);
    run.loaded(&pr(7), Ok(r.clone()));
    let loaded = show(&run, WIDE);
    has(
        &loaded,
        &[
            "PR #7 Fix the login page",
            "● green · checks passed · second to merge",
            "collides with no other open PR",
        ],
    );
    lacks(&loaded, &["its session has ended"]);
    has(&show(&run, NARROW), &["PR #7", "green"]);
    has(&show(&run, (30, 4)), &["review run"]);
    assert!(keys(&run).starts_with("m merge "));

    r.watched.merge_note = Some("merge before #9: conflicts on a.rs".into());
    r.session = None;
    r.diff_error = Some("couldn't read its diff: gone".into());
    run.loaded(&pr(7), Ok(r.clone()));
    has(
        &show(&run, WIDE),
        &[
            "merge before #9: conflicts on a.rs",
            "its session has ended: a comment resumes it",
            "couldn't read its diff: gone",
        ],
    );
    r.handoff = Some(of(
        json!({"done": "the form posts", "left": ["#4", "docs"]}),
    ));
    run.loaded(&pr(7), Ok(r));
    let handed = show(&run, WIDE);
    has(&handed, &["done the form posts", "left #4, docs"]);
    lacks(&handed, &["its session has ended"]);

    run.keys(b"cWhy?");
    has(&show(&run, WIDE), &["comment › Why?▏"]);
    assert_eq!(keys(&run), "↩ send · esc cancel");
    // Cleared, it sends nothing.
    assert_eq!(run.keys(b"\x15\r"), None);
    run.set_busy(Some("merging PR #7…".into()));
    has(&show(&run, WIDE), &["merging PR #7…"]);
    assert_eq!(keys(&run), "esc leave");
    // One merged that isn't on show moves nothing.
    assert_eq!(run.merged(&pr(8)), None);
    assert_eq!(run.url(), Some(pr(7).as_str()));
}

#[test]
fn a_review_run_sums_up_what_it_did() {
    let run = || review_run::Run::new(vec![pr(1), pr(2)]).unwrap();
    assert_eq!(run().summary(), "review run over");
    let mut merged = run();
    merged.merged(&pr(1));
    assert_eq!(merged.summary(), "review run over: merged 1");
    let mut skipped = run();
    skipped.keys(b"\x1b[C");
    assert_eq!(skipped.summary(), "review run over: skipped 1");
}

// Chat.

fn settings() -> ChatSettings {
    ChatSettings {
        folder: "/srv/assistant".into(),
        agent: "claude".into(),
        model: "sonnet".into(),
        env: JobEnv::Inherit,
        idle_minutes: 15,
    }
}

fn entry(key: &str, what: &str, outcome: &str, last_ms: u64) -> DigestEntry {
    of(json!({
        "key": key, "session": null, "repo": "api", "agent": "claude", "what": what,
        "outcome": outcome, "detail": format!("{what} detail"), "prompts": 2,
        "first_ms": last_ms - 60_000, "last_ms": last_ms, "ended_ms": last_ms
    }))
}

fn past(key: &str, what: &str, last_ms: u64) -> PastSession {
    let mut e = serde_json::to_value(entry(key, what, "done", last_ms)).unwrap();
    e["started_ms"] = json!(0);
    e["chat"] = json!(true);
    of(e)
}

fn chat(id: u32, name: &str) -> SessionInfo {
    let mut s = info(id);
    s.kind = SessionKind::Chat;
    s.name = name.into();
    s.status.since_ms = NOW - HOUR;
    s
}

struct Chats {
    page: chats::Page,
    sessions: Vec<SessionInfo>,
    reports: Vec<RunReport>,
}

impl Chats {
    fn show(&self, size: (u16, u16)) -> String {
        let tz = TimeZone::UTC;
        drawn(size, |f| {
            self.page
                .draw(f, &self.sessions, &self.reports, NOW, &tz, T)
        })
    }

    fn keys(&mut self, keys: &str) -> Vec<chats::Do> {
        let tz = TimeZone::UTC;
        self.page
            .keys(keys.as_bytes(), &self.sessions, &self.reports, &tz)
    }

    /// Presses `keys`, which only say `want`.
    #[track_caller]
    fn says(&mut self, keys: &str, want: &str) {
        assert_eq!(self.keys(keys), [chats::Do::Say(want.into())]);
    }
}

fn chats() -> Chats {
    Chats {
        page: chats::Page::default(),
        sessions: Vec::new(),
        reports: Vec::new(),
    }
}

#[test]
fn chat_draws_reading_empty_and_its_groups() {
    let mut c = chats();
    has(
        &c.show(WIDE),
        &["reading…", "n new chat", ", chat settings"],
    );
    let wait = "reading the chat settings: a moment";
    c.says("n", wait);
    c.says(",", wait);
    c.page.past = Some(Vec::new());
    c.page.settings = Some(settings());
    has(&c.show(WIDE), &["No chats yet: n starts one"]);
    has(&c.show(NARROW), &["No chats yet"]);
    c.says("\r", "no chats yet: n starts one");
    c.says("c", "c replies to a report: pick one");
    assert!(c.keys("m").is_empty());

    let mut stuck = past("k2", "", NOW - 30 * HOUR);
    stuck.cannot = Some("its folder is gone".into());
    c.page.past = Some(vec![past("k1", "trip plans", NOW - 200 * HOUR), stuck]);
    c.sessions = vec![chat(7, "")];
    c.reports = vec![report(1, true, false), report(2, false, true)];
    let all = c.show(WIDE);
    has(
        &all,
        &[
            "Reports",
            "› job1 · done Said 1.",
            "report · done",
            "Today",
            "New chat",
            "Yesterday",
            "Older",
            "trip plans",
            "c reply",
        ],
    );
    has(&c.show(NARROW), &["job1", "trip plans"]);
    // Down the list, each kind of row says its own.
    c.keys("j");
    has(&c.show(WIDE), &["report · failed"]);
    c.says("jjm", "open it first: only a running chat moves");
}

#[test]
fn chat_opens_moves_and_says_why_it_cant() {
    let mut c = chats();
    let mut stuck = past("k2", "old", NOW - 2 * HOUR);
    stuck.cannot = Some("its folder is gone".into());
    c.page.past = Some(vec![stuck, past("k1", "trip", NOW - 3 * HOUR)]);
    c.page.settings = Some(settings());
    c.sessions = vec![chat(7, "weekend")];
    has(
        &c.show(WIDE),
        &[
            "› weekend",
            "claude sonnet · lean",
            "m move",
            "/srv/assistant",
        ],
    );
    assert_eq!(
        c.keys("m"),
        [chats::Do::OpenMove {
            chat: 7,
            name: "weekend".into()
        }]
    );
    c.keys("j");
    has(&c.show(WIDE), &["can't start again: its folder is gone"]);
    c.says("\r", "can't start it again: its folder is gone");
    c.says("m", "open it first: only a running chat moves");
    c.keys("jjj");
    assert_eq!(c.keys("k\x1b[B\r"), [chats::Do::Resume("k1".into())]);
    // A second Enter waits for the first.
    assert!(c.keys("\r").is_empty());
    c.page.not_started();
    assert_eq!(c.keys("\r"), [chats::Do::Resume("k1".into())]);
    assert_eq!(c.keys("q"), [chats::Do::Close]);
    assert_eq!(c.keys("\x1b"), [chats::Do::Close]);
}

#[test]
fn chat_searches_what_was_said() {
    let mut c = chats();
    c.page.past = Some(vec![past("k1", "trip", NOW)]);
    c.sessions = vec![chat(7, "weekend")];
    c.keys("/snow");
    let typing = c.show(WIDE);
    has(&typing, &["/ snow", "↩ search esc cancel"]);
    assert_eq!(c.keys("\r"), [chats::Do::Search("snow".into())]);
    has(&c.show(WIDE), &["/ snow · searching…", "esc all chats"]);
    let hit = |key: &str, session: Option<u32>, chat: bool, what: &str| -> SearchHit {
        of(
            json!({"key": key, "session": session, "repo": "", "agent": "claude", "what": what,
            "field": "you", "snippet": "is there\nsnow", "at_ms": NOW, "lines": 1,
            "last_ms": NOW, "chat": chat}),
        )
    };
    // An answer to an older search is dropped.
    c.page
        .hits_read("rain", vec![hit("k9", None, true, "rain")]);
    has(&c.show(WIDE), &["searching…"]);
    c.page.hits_read(
        "snow",
        vec![
            hit("k7", Some(7), true, "weekend"),
            hit("k1", None, true, ""),
            hit("k3", None, false, "work"),
        ],
    );
    let found = c.show(WIDE);
    has(&found, &["/ snow · 2", "› weekend is there snow"]);
    lacks(&found, &["work", "Today"]);
    assert_eq!(c.keys("\r"), [chats::Do::Attach(7)]);
    assert_eq!(c.keys("j\r"), [chats::Do::Resume("k1".into())]);
    // Esc goes back to the list first. A search for nothing is none.
    assert!(c.keys("\x1b").is_empty());
    has(&c.show(WIDE), &["trip"]);
    assert!(c.keys("/ \r").is_empty() && c.page.at_list());
    c.keys("/ab\x7f\x03");
    assert!(c.page.at_list());
    c.keys("/ab");
    c.keys("\x1b");
    assert!(c.page.at_list());
    c.keys("/zzz\r");
    c.page.hits_read("zzz", Vec::new());
    has(&c.show(WIDE), &["No chat said that."]);
}

#[test]
fn a_new_chats_line_takes_a_paste_a_model_and_a_report() {
    let mut c = chats();
    c.page.past = Some(Vec::new());
    c.page.ask_new();
    has(&c.show(WIDE), &["New chat", "Ask anything"]);
    c.page.settings = Some(settings());
    let asks = c.show(WIDE);
    has(
        &asks,
        &[
            "claude · sonnet · lean · /srv/assistant",
            "↩ start · tab change the model · esc cancel",
        ],
    );
    has(&c.show(NARROW), &["Ask anything", "claude"]);
    // The settings' model, then the agent's others, round either way.
    c.keys("\t");
    has(&c.show(WIDE), &["claude · opus"]);
    c.keys("\x1b[Z\x1b[Z");
    has(&c.show(WIDE), &["claude · haiku"]);
    c.keys("\x1b[200~two\nlines\x1b[201~ mroe\x7f\x7f\x7fore");
    has(&c.show(WIDE), &["› two lines more"]);
    assert_eq!(
        c.keys("\r"),
        [chats::Do::Start {
            text: "two lines more".into(),
            model: Some("haiku".into())
        }]
    );
    has(&c.show(WIDE), &["starting…"]);
    assert!(c.keys("\r").is_empty(), "one start at a time");
    c.page.ask_done();
    assert!(c.page.at_list());

    c.reports = vec![report(1, true, false)];
    c.keys("c");
    has(
        &c.show(WIDE),
        &[
            "Reply in a new chat",
            "opens with the report from job1, quoted",
        ],
    );
    c.keys("\x03");
    assert!(c.page.at_list());
    c.keys("n");
    c.keys("\x1b");
    assert!(c.page.at_list());
    // A run that said nothing still has something to quote.
    let mut silent = report(1, true, false);
    silent.message.clear();
    let seed = chats::reply_seed(&silent, &TimeZone::UTC);
    assert!(seed.ends_with("> (no message)\n\n"), "{seed}");
}

#[test]
fn the_chat_settings_dialog_edits_checks_and_picks_a_host() {
    let mut c = chats();
    c.page.past = Some(Vec::new());
    c.page.settings = Some(settings());
    c.keys(",");
    let form = c.show(WIDE);
    has(
        &form,
        &[
            "Chat settings",
            "› home folder /srv/assistant",
            "agent ● claude",
            "model sonnet",
            "account the agent's own login (inherit)",
            "idle ends 15",
            "where chats run; made if it isn't there",
            "↩ save · tab next field",
        ],
    );
    lacks(&form, &["chat host"]);
    has(&c.show(NARROW), &["home folder", "idle ends"]);
    // Each field says what it's for.
    for want in [
        "space or ←/→ to change",
        "what a new chat starts on",
        "an env file only you can read",
        "minutes a chat sits idle",
    ] {
        c.keys("\t");
        has(&c.show(WIDE), &[want]);
    }
    // Refused here: it stays open, and says why until a key.
    assert!(c.keys("x\r").is_empty());
    has(&c.show(WIDE), &["after a whole number of minutes"]);
    c.keys("\x7f");
    lacks(&c.show(WIDE), &["after a whole number of minutes"]);
    assert!(c.keys("\t\x15\r").is_empty());
    has(&c.show(WIDE), &["a chat runs in a folder"]);
    // Refused by the daemon: the same.
    c.keys("/srv/b\x1b[Z\x1b[Z/srv/me.env");
    let [chats::Do::Save(said, None)] = &c.keys("\r")[..] else {
        panic!("not saved")
    };
    assert_eq!(said.folder.to_str(), Some("/srv/b"));
    assert_eq!(said.env, JobEnv::parse("/srv/me.env"));
    let said = said.clone();
    c.page.refused("no such account".into());
    has(&c.show(WIDE), &["no such account"]);
    c.page.saved(said);
    assert!(c.page.at_list());
    c.keys(",");
    has(&c.show(WIDE), &["account /srv/me.env"]);
    c.keys("\x1b");
    assert!(c.page.at_list());
    c.keys(",\x03");
    assert!(c.page.at_list());

    // With other machines, where chats start is first.
    c.page.set_hosts(&["box:7900".into()], None);
    c.keys(",");
    has(
        &c.show(WIDE),
        &[
            "› chat host ● this machine ○ box",
            "where new chats start, for the web app too",
        ],
    );
    let [chats::Do::Save(_, Some(host))] = &c.keys("l\r")[..] else {
        panic!("no host picked")
    };
    assert_eq!(host, "box");
    c.keys("\x1b");
    c.page.set_hosts(&["box:7900".into()], Some("box".into()));
    has(&c.show(WIDE), &["n new chat on box"]);
    assert_eq!(c.keys("n"), [chats::Do::OnHost("box".into())]);
    c.keys(",");
    has(&c.show(WIDE), &["○ this machine ● box"]);
    let [chats::Do::Save(_, Some(host))] = &c.keys("h\r")[..] else {
        panic!("no host picked")
    };
    assert_eq!(host, "", "this machine");
}

// History.

fn day(entries: Vec<DigestEntry>, moves: Value) -> Digest {
    of(json!({
        "since_ms": NOW - 3 * HOUR, "until_ms": NOW, "away": true, "by": "day",
        "entries": entries, "moves": moves, "markdown": "# standup"
    }))
}

fn history(page: &digest::Page, size: (u16, u16)) -> String {
    drawn(size, |f| page.draw(f, |_| false, T))
}

#[test]
fn history_draws_loading_empty_and_what_couldnt_be_read() {
    let tz = &TimeZone::UTC;
    let mut p = digest::Page::default();
    has(&history(&p, WIDE), &["Loading…", "Since you left"]);
    let nothing = "nothing to copy";
    assert_eq!(p.keys(b"y", tz), [digest::Do::Say(nothing.into())]);
    p.loaded(Ok(day(vec![], json!([]))), Ok(vec![]), Ok(vec![]), tz);
    for size in [WIDE, NARROW] {
        has(&history(&p, size), &["Nothing happened in that time."]);
    }
    assert!(p.keys(b"\rR", tz).is_empty(), "no row, nothing to open");
    p.keys(b"l", tz);
    has(&history(&p, WIDE), &["None of those in that time."]);
    p.keys(b"h/zz", tz);
    has(&history(&p, WIDE), &["/ zz▏", "↩ done esc clear"]);
    p.keys("\x7f\x7f\u{e9}\u{20ac}\u{1f600}\r".as_bytes(), tz);
    has(
        &history(&p, WIDE),
        &["/ \u{e9}\u{20ac}\u{1f600}", "Nothing matches the search."],
    );
    p.keys(b"/", tz);
    assert_eq!(p.keys(b"\x03", tz), [digest::Do::Close]);
    p.keys(b"\x1b", tz);
    p.loaded(Err("no log".into()), Err("no".into()), Err("no".into()), tz);
    has(
        &history(&p, WIDE),
        &["Couldn't load History: no log · trying again"],
    );
    p.loading();
    has(&history(&p, WIDE), &["Loading…"]);
    p = digest::Page::default();

    // The window before the first is the last: Ended.
    assert_eq!(p.keys(b"[", tz), [digest::Do::Load]);
    has(&history(&p, WIDE), &["Loading…"]);
    p.loaded(
        Ok(day(vec![], json!([]))),
        Ok(vec![]),
        Err("gone".into()),
        tz,
    );
    has(
        &history(&p, WIDE),
        &["Couldn't read the ended sessions: gone · trying again"],
    );
    let one = vec![past("k1", "trip", NOW - HOUR)];
    p.loaded(Ok(day(vec![], json!([]))), Ok(vec![]), Ok(one), tz);
    has(
        &history(&p, WIDE),
        &["1 session ended, newest first", "trip"],
    );
    let [digest::Do::Copy(text)] = &p.keys(b"y", tz)[..] else {
        panic!("nothing copied")
    };
    has(text, &["trip"]);
}

#[test]
fn history_details_a_step_a_session_and_resumes_it() {
    let tz = &TimeZone::UTC;
    let mut quoted = entry("k1", "fix login", "abandoned", NOW - HOUR);
    quoted.summary = Some("The form posts.".into());
    let mut p = digest::Page::default();
    p.keys(b"]", tz);
    let step = |policy: Option<u32>| -> SupervisorEntry {
        of(
            json!({"at": (NOW - 60_000) / 1000, "project": "/r/api", "said": "took: fix CI",
            "policy": policy, "pr": "https://github.com/o/r/pull/9"}),
        )
    };
    let mut back = past("k1", "fix login", NOW - HOUR);
    back.regrow = Some("fix/login".into());
    let entries = vec![quoted, entry("k2", "bump vite", "done", NOW - 2 * HOUR)];
    let load = |p: &mut digest::Page, step, back| {
        let day = day(entries.clone(), json!([]));
        p.loaded(Ok(day), Ok(vec![step]), Ok(vec![back]), tz)
    };
    load(&mut p, step(Some(3)), back.clone());
    has(
        &history(&p, WIDE),
        &[
            "Today: 1 abandoned, 1 finished",
            "1 supervisor step",
            "supervisor · api · taken by policy #3",
            "pull/9",
        ],
    );
    let nothing = "a supervisor step: nothing to open";
    assert_eq!(p.keys(b"\r", tz), [digest::Do::Say(nothing.into())]);
    assert!(p.keys(b"R", tz).is_empty());
    load(&mut p, step(None), back.clone());
    has(&history(&p, WIDE), &["you answered"]);

    p.keys(b"j", tz);
    has(
        &history(&p, WIDE),
        &[
            "“The form posts.”",
            "2 prompts",
            "R resume it, adding its worktree back on fix/login",
        ],
    );
    let ended = "that session has ended: R resumes it";
    assert_eq!(p.keys(b"\r", tz), [digest::Do::Say(ended.into())]);
    // The last, which can't be resumed; then the first again.
    p.keys(b"G", tz);
    has(&history(&p, WIDE), &["bump vite detail"]);
    let ended = "that session has ended";
    assert_eq!(p.keys(b"\r", tz), [digest::Do::Say(ended.into())]);
    let no = "not one that can be resumed";
    assert_eq!(p.keys(b"R", tz), [digest::Do::Say(no.into())]);
    p.keys(b"gj", tz);
    let mut stuck = back.clone();
    stuck.cannot = Some("its folder is gone".into());
    load(&mut p, step(None), stuck);
    p.keys(b"jk\x1b[B", tz);
    has(&history(&p, WIDE), &["can't resume: its folder is gone"]);
    let no = "can't resume it: its folder is gone";
    assert_eq!(p.keys(b"R", tz), [digest::Do::Say(no.into())]);
    load(&mut p, step(None), back);
    p.keys(b"j", tz);
    assert_eq!(p.keys(b"R", tz), [digest::Do::Resume("k1".into())]);
    // Until it's back only leaving works.
    assert!(!p.at_list() && p.keys(b"jR\r", tz).is_empty());
    assert_eq!(p.keys(b"\x1b", tz), [digest::Do::Close]);
    p.resuming = false;
    assert_eq!(p.keys(b"y", tz), [digest::Do::Copy("# standup".into())]);
    // A reload that couldn't read the rest keeps it, and the first says so.
    let again = |p: &mut digest::Page| {
        let day = day(entries.clone(), json!([]));
        p.refreshed(Ok(day), Err("x".into()), Err("x".into()), tz)
    };
    again(&mut p);
    has(&history(&p, WIDE), &["1 supervisor step"]);
    let day = day(entries.clone(), json!([]));
    p.loaded(Ok(day), Err("x".into()), Ok(vec![]), tz);
    again(&mut p);
    has(
        &history(&p, WIDE),
        &["the supervisor's log couldn't be read"],
    );
}

#[test]
fn historys_moves_say_what_opens_and_who_said_them() {
    let tz = &TimeZone::UTC;
    let mv = |text: &str, door: Value, from: Value| {
        json!({"kind": "merge", "text": text, "what": "fix login", "door": door,
            "from": from, "last_ms": NOW, "marks": ["⚠ CI red"]})
    };
    let k1 = entry("k1", "fix login", "done", NOW - HOUR);
    let moves = json!([
        mv(
            "merge PR #12",
            json!({"to": "pr", "url": pr(12)}),
            json!(["k1", "k2"])
        ),
        mv(
            "read the plan",
            json!({"to": "doc", "id": 15}),
            json!(["k1"])
        ),
        mv("accept #4", json!({"to": "item", "id": 4}), json!(["k1"])),
        mv("go on", json!({"to": "resume", "key": "k1"}), json!(["k1"])),
    ]);
    let mut p = digest::Page::default();
    let back = past("k1", "fix login", NOW - HOUR);
    p.loaded(Ok(day(vec![k1], moves)), Ok(vec![]), Ok(vec![back]), tz);
    has(
        &history(&p, WIDE),
        &["4 moves on you", "⚠ CI red", "said by 2 sessions", "↩ open"],
    );
    has(&history(&p, NARROW), &["merge PR #12"]);
    let mut seen = history(&p, WIDE);
    for _ in 0..3 {
        p.keys(b"j", tz);
        seen += &history(&p, WIDE);
    }
    has(
        &seen,
        &[
            "read doc 15",
            "show the item in the backlog",
            "R resume its session",
            "R resume · / search",
        ],
    );
    assert_eq!(p.keys(b"k\r", tz), [digest::Do::Item(4)]);
    // A move resumes the session it came from.
    assert_eq!(p.keys(b"jR", tz), [digest::Do::Resume("k1".into())]);
}

// Jobs.

fn a_job(name: &str, paused: bool, run: Value) -> Job {
    of(
        json!({"name": name, "cron": "0 7 * * *", "folder": "/srv/news", "paused": paused,
        "quiet": true, "reports": "personal", "run": run}),
    )
}

fn jobs_list() -> Vec<JobView> {
    let agent = json!({"kind": "agent", "agent": "claude", "model": "haiku", "prompt": "read\nthe news",
        "env": "inherit", "permission": "plan", "allowed_tools": ["Read", "Grep"]});
    let command = json!({"kind": "command", "argv": ["df", "-h"], "env": {"file": "/srv/me.env"}});
    let failed = a_run(3, "now", Some((HOUR, false)));
    [
        json!({"job": a_job("news", false, agent), "next_ms": NOW + HOUR, "last": failed}),
        json!({"job": a_job("disk", true, command)}),
    ]
    .map(of)
    .into()
}

/// A run that started two hours ago; `end`, how long it took and whether it was ok.
fn a_run(id: u64, trigger: &str, end: Option<(u64, bool)>) -> JobRunRecord {
    let start = NOW - 2 * HOUR;
    of(
        json!({"id": id, "job": "news", "trigger": trigger, "started_ms": start,
        "ended_ms": end.map(|(took, _)| start + took), "ok": end.map(|(_, ok)| ok),
        "report": (id == 3).then_some(9)}),
    )
}

#[test]
fn jobs_draws_the_list_a_job_and_its_runs() {
    let list = jobs_list();
    let show = |p: &jobs::Page, list: &[JobView], size| {
        drawn(size, |f| {
            p.draw(
                f,
                Some(list),
                &[report(9, false, true)],
                |r| r.id == 3,
                NOW,
                T,
            )
        })
    };
    let none = |_: &JobRunRecord| None;
    let mut page = jobs::Page::list();
    for size in [WIDE, NARROW] {
        has(&show(&page, &[], size), &["None yet: n adds one"]);
        has(&show(&page, &list, size), &["news", "disk"]);
    }
    has(
        &show(&page, &list, WIDE),
        &[
            "Every day at 07:00 · paused",
            "next in 1 h · last run failed",
        ],
    );

    assert_eq!(
        page.keys(b"\r", &list, none),
        [jobs::Do::Runs("news".into())]
    );
    has(
        &show(&page, &list, WIDE),
        &[
            "0 7 * * *",
            "read ⏎ the news",
            "the daemon's login (inherit)",
            "plan, Read, Grep",
            "quiet if it says nothing: no report",
            "in chat, whatever its folder",
            "reading…",
            "r run now · R retry · p pause · e edit · x remove",
        ],
    );
    page.runs_read("news", vec![]);
    has(&show(&page, &list, WIDE), &["None yet: r runs it now."]);
    let say = |s: &str| [jobs::Do::Say(s.into())];
    assert_eq!(
        page.keys(b"\r", &list, none),
        say("no runs yet: r runs it now")
    );
    page.runs_read(
        "news",
        vec![
            a_run(4, "retry", None),
            a_run(3, "now", Some((HOUR + 120_000, false))),
            a_run(2, "missed", Some((5_000, true))),
            a_run(1, "fallback", Some((65_000, true))),
        ],
    );
    let runs = show(&page, &list, WIDE);
    has(
        &runs,
        &[
            "Runs · 4",
            "running",
            "retry",
            "1h 02m",
            "by hand",
            "report · session",
            "Said 9.",
            "missed while down",
            "on the fallback model",
            "1m 05s",
        ],
    );
    has(&show(&page, &list, NARROW), &["news", "Runs"]);
    assert_eq!(
        page.keys(b"\r", &list, none),
        say("it's starting: no session yet")
    );
    assert_eq!(page.keys(b"j\r", &list, none), [jobs::Do::Report(9)]);
    assert_eq!(
        page.keys(b"jjjk\r", &list, none),
        say("that run left no report")
    );
    assert_eq!(
        page.keys(b"k\r", &list, |r| (r.id == 3).then_some(5)),
        [jobs::Do::Report(9)],
        "a report before its session"
    );

    // The command job, and the forms over each.
    page.keys(b"\x1b", &list, none);
    page.keys(b"j\r", &list, none);
    let disk = show(&page, &list, WIDE);
    has(&disk, &["df -h", "/srv/me.env", "p resume"]);
    lacks(&disk, &["R retry"]);
    page.keys(b"e", &list, none);
    has(&show(&page, &list, WIDE), &["Edit disk", "df -h"]);
    page.keys(b"\x03", &list, none);
    page.keys(b"n", &list, none);
    has(&show(&page, &list, WIDE), &["New job", "↩ save"]);
    page.keys(b"\x1b", &list, none);
    page.keys(b"\x1b", &list, none);
    assert_eq!(page.keys(b"q", &list, none), [jobs::Do::Close]);
}

#[test]
fn a_proposed_jobs_dialog_explains_each_field_and_approves() {
    let news = jobs_list().remove(0).job;
    let proposal = |was: Option<&Job>| -> JobProposal {
        of(json!({"id": 6, "job": &news, "was": was, "by": "claude", "made_ms": 0}))
    };
    let none = |_: &JobRunRecord| None;
    let show = |p: &jobs::Page| drawn(WIDE, |f| p.draw(f, Some(&[]), &[], |_| false, NOW, T));
    let change = jobs::Page::answer(&proposal(Some(&news)));
    has(&show(&change), &["Approve the change to news", "↩ approve"]);
    let mut page = jobs::Page::answer(&proposal(None));
    has(&show(&page), &["Approve new job news"]);
    let mut seen = String::new();
    for _ in 0..20 {
        seen += &show(&page);
        page.keys(b"\t", &[], none);
    }
    has(
        &seen,
        &[
            "unique among the jobs",
            "←/→ common times, or type a cron line",
            "your repositories, or type an absolute path",
            "space or ←/→ to change",
            "pinned for every run",
            "@file reads it from the folder at each run",
            "claude's --permission-mode",
            "comma-separated",
            "claude's --mcp-config",
            "minutes before a run is killed",
        ],
    );
    let mut page = jobs::Page::answer(&proposal(None));
    // Back past the first field to the last, and a paste into the name.
    page.keys(b"\x1b[Z\t\x1b[200~er\ns\x1b[201~", &[], none);
    let [jobs::Do::Answer { id: 6, job }] = &page.keys(b"\r", &[], none)[..] else {
        panic!("not approved")
    };
    assert_eq!(job.name, "newser s");
    assert_eq!(page.keys(b"\x1b", &[], none), [jobs::Do::Close]);
}

// The Backlog and Flow.

fn item(id: u32, more: Value) -> Item {
    let mut v = json!({"id": id, "number": id, "title": format!("item {id}"),
        "project": "/r/app", "by": "human", "boot": 7, "created": 0, "updated": 1});
    let all = v.as_object_mut().unwrap();
    all.extend(more.as_object().unwrap().clone());
    of(v)
}

fn board(p: &backlog::Page, all: &[Item], live: &[SessionInfo], size: (u16, u16)) -> String {
    let rows = match p.filter {
        backlog::Filter::Flow => p.flow_rows(all, live, 7),
        backlog::Filter::Features => p.feature_rows(all, live, 7),
        _ => {
            let mut rows = backlog::rows(all, live, 7);
            rows.retain(|(l, i)| p.filter.shows(*l, i) && p.holds(i));
            rows
        }
    };
    drawn(size, |f| p.draw(f, &rows, all, live, 7, NOW, T))
}

#[test]
fn each_backlog_and_work_tab_draws_empty_loaded_and_narrow() {
    use backlog::Filter::{All, Features, Flow, Ready, Review, Running};
    let on = |filter| {
        let mut p = backlog::Page::default();
        p.filter = filter;
        p
    };
    for (tab, says) in [
        (All, "nothing written down: n adds a bug or an idea"),
        (Ready, "nothing ready: every open item waits"),
        (Running, "no agent is on an item"),
        (Review, "nothing in review"),
        (Flow, "nothing in flight"),
        (Features, "no features: one is an item"),
    ] {
        has(&board(&on(tab), &[], &[], WIDE), &[says]);
    }
    let mut agent = info(3);
    agent.status.state = AgentState::Working;
    let live = [agent];
    let all = [
        item(1, json!({"title": "the login"})),
        item(
            2,
            json!({"title": "its form", "parent": 1, "sessions": [3]}),
        ),
        item(
            3,
            json!({"title": "its tests", "parent": 1, "blocked_by": [2]}),
        ),
        item(4, json!({"title": "the docs"})),
    ];
    for tab in [All, Flow, Features] {
        let wide = board(&on(tab), &all, &live, WIDE);
        has(&wide, &["the login", "its form"]);
        has(&board(&on(tab), &all, &live, (80, 24)), &["its form"]);
        has(&board(&on(tab), &all, &live, NARROW), &["#2"]);
    }
    let running = board(&on(Running), &all, &live, WIDE);
    has(&running, &["its form", "tab 3 working"]);
    lacks(&running, &["the docs"]);
    let mut p = on(All);
    p.search.query = "zebra".into();
    has(
        &board(&p, &all, &live, WIDE),
        &["nothing matches “zebra”: esc clears it"],
    );
}

#[test]
fn an_items_detail_shows_its_work_files_and_notes() {
    let one = item(
        1,
        json!({"body": "the long story", "attachments": ["/a/shot.png"],
            "launch": {"agent": "codex", "model": "gpt-5"},
            "notes": [{"at": NOW / 1000 - 7200, "by": "human", "text": "mind the gap"},
                {"at": NOW / 1000 - 60, "by": "claude", "text": "half done"}]}),
    );
    let mut p = backlog::Page::default();
    let facts = of(
        json!({"branch": "fix/x", "ahead": 1, "commits": ["abc12 the form"],
        "diff": "3 files changed", "dirty": 2}),
    );
    p.facts = Some((1, 1, Some(facts)));
    has(
        &board(&p, &[one], &[], WIDE),
        &[
            "launches codex on gpt-5",
            "1 commit · 3 files changed · 2 not committed",
            "abc12 the form",
            "the long story",
            "⎘ shot.png",
            "claude · 1m",
            "half done",
            "you · 2h",
            "mind the gap",
        ],
    );
}

#[test]
fn the_backlogs_prompts_say_what_they_take_and_their_keys() {
    let all = [item(1, json!({"title": "the login"}))];
    let rows = backlog::rows(&all, &[], 7);
    let mut p = backlog::Page::default();
    let mut press = |keys: &[u8]| {
        p.keys(keys, &rows, &[], 7);
        board(&p, &all, &[], WIDE)
    };
    has(
        &press(b"nslow"),
        &[
            "slow",
            "↩ add · alt ↩ add and refine · tab change the kind · esc cancel",
        ],
    );
    lacks(&press(b""), &["Short on detail"]);
    press(b"\x1b");
    has(&press(b"Nmind"), &["note on #1 mind", "↩ note esc cancel"]);
    press(b"\x1b");
    has(
        &press(b"e"),
        &["#1 feature the login", "↩ save · tab change the kind"],
    );
    press(b"\x1b");
    has(
        &press(b"L"),
        &[
            "Launch #1",
            "agent ● claude",
            "› model",
            "worktree its own",
            "empty is the default",
        ],
    );
    has(&press(b"\x1b[B "), &["the repository itself"]);
    has(&press(b"\x1b[A\x1b[A"), &["the model follows the agent"]);
    has(&press(b"l\x1b[B"), &["● codex", "as codex names it"]);
    lacks(&press(b"\x1b"), &["Launch #1"]);
}

// A list longer than the screen (backlog #646).

/// `show` draws a list with its `i`th row selected: each of the `n` rows is on
/// screen while it is, `want` of it and the line under it, if it has one. The
/// rows that aren't, if any.
fn follows(
    what: &str,
    n: usize,
    show: impl Fn(usize) -> String,
    want: impl Fn(usize) -> [String; 2],
) -> Option<String> {
    let hidden: Vec<usize> = (0..n)
        .filter(|&i| {
            let screen = show(i);
            let [row, under] = want(i);
            let mut lines = screen.lines().skip_while(|l| !l.contains(&row));
            lines.next().is_none() || !lines.next().unwrap_or_default().contains(&under)
        })
        .collect();
    (!hidden.is_empty()).then(|| format!("{what}: {hidden:?}"))
}

#[test]
fn a_long_list_shows_the_selected_row_wherever_it_is() {
    const N: usize = 39;
    let mut hidden = Vec::new();
    let j = |i: usize| b"j".repeat(i);
    let tz = TimeZone::UTC;

    let list: Vec<RunReport> = (1..=N as u64).map(|i| report(i, true, true)).collect();
    hidden.extend(follows(
        "reports",
        N,
        |i| {
            let mut page = reports::Page::list();
            page.keys(&j(i), &list, |_| None, |_: &RunReport| None::<String>);
            drawn(NARROW, |f| page.draw(f, &list, |_| true, |_| true, NOW, T))
        },
        |i| [format!("▌ ● job{} ", i + 1), String::new()],
    ));

    let flagged: Vec<_> = (1..=N as u32)
        .map(|i| {
            let mut q = queued(i);
            q.name = format!("app{i:02}");
            q.flag = Some(of(json!({
                "reason": "stuck", "pr": "https://github.com/o/r/pull/98", "seq": 7,
                "step": {"action": "merge-base", "why": "conflicting"}
            })));
            q
        })
        .collect();
    let waits = supervisor::waiting(&flagged, &[], &[]);
    assert_eq!(waits.len(), N);
    hidden.extend(follows(
        "supervisor",
        N,
        |i| {
            let mut page = supervisor::Page::default();
            page.keys(&j(i), &waits);
            drawn(WIDE, |f| page.draw(f, &waits, NOW, T))
        },
        |_| ["▌".into(), String::new()],
    ));

    let past: Vec<_> = (0..N as u64)
        .map(|i| past(&format!("k{i}"), &format!("chat{i:02}"), NOW - i * HOUR))
        .collect();
    hidden.extend(follows(
        "chat",
        N,
        |i| {
            let mut page = chats::Page::default();
            page.past = Some(past.clone());
            page.keys(&j(i), &[], &[], &tz);
            drawn(NARROW, |f| page.draw(f, &[], &[], NOW, &tz, T))
        },
        |i| [format!("› chat{i:02}"), "ended".into()],
    ));

    let command = json!({"kind": "command", "argv": ["df", "-h"], "env": "inherit"});
    let jobs: Vec<JobView> = (0..N)
        .map(|i| of(json!({"job": a_job(&format!("job{i:02}"), true, command.clone())})))
        .collect();
    let none = |_: &JobRunRecord| None;
    hidden.extend(follows(
        "jobs",
        N,
        |i| {
            let mut page = jobs::Page::list();
            page.keys(&j(i), &jobs, none);
            drawn(NARROW, |f| {
                page.draw(f, Some(&jobs), &[], |_| false, NOW, T)
            })
        },
        |i| {
            [
                format!("▌ ● job{i:02}"),
                "▌ Every day at 07:00 · paused".into(),
            ]
        },
    ));
    assert!(hidden.is_empty(), "selected but not on screen: {hidden:#?}");
}

#[test]
fn a_long_report_scrolls_to_its_last_line() {
    let mut long = report(7, true, false);
    long.message = (1..80).map(|i| format!("line {i}\n\n")).collect();
    long.message.push_str("the end");
    let long = [long];
    let mut page = reports::Page::reading(7);
    page.keys(
        &b"j".repeat(300),
        &long,
        |_| None,
        |_: &RunReport| None::<String>,
    );
    let screen = drawn(WIDE, |f| page.draw(f, &long, |_| false, |_| false, NOW, T));
    has(&screen, &["the end"]);
}
