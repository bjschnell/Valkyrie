//! Every `ClientMsg` over a real connection, by the client's own methods: one
//! answer that's a yes and, where the daemon can say no, one that's a no. What
//! went over the wire is written down and checked against the messages in the
//! protocol's source, so a new one fails here until it's asked both ways.
//!
//! It runs in a process of its own. Asking as the user changes their settings,
//! repositories and docs, so that process has a home of its own, and a `gh` and
//! agents that are scripts.

use crate::context::{Caller, EVERY_CALLER};
use crate::lock::Locked;
use crate::session::Session;
use crate::{Registry, UpgradeRequest, work};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncWriteExt, DuplexStream};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use valkyrie_proto::client::{Client, Pushes};
use valkyrie_proto::codec::{read_frame, write_frame};
use valkyrie_proto::{
    AgentState, AskOf, AutoMode, ChatMoveTo, ClientBuild, CloseAct, DecisionKind, DecisionStatus,
    DigestGroup, DocKind, Item, ItemChange, ItemKind, ItemStatus, Job, JobAction, JobEnv, JobRun,
    NewDecision, NewDoc, NewItem, PromptSent, Quota, Reply, RepoEdit, ReviewAction, ScrollAnchor,
    SessionId, Side, Size, SpawnSpec, StepAction, TermColors, Wrap,
};

const SIZE: Size = Size { cols: 60, rows: 12 };
/// No session has this id.
const NOBODY: SessionId = 9999;
const PR: &str = "https://github.com/o/r/pull/5";
const BOOT: u64 = 7;

/// Messages the daemon never answers: what each does is checked instead.
const UNANSWERED: &[&str] = &[
    "input",
    "here",
    "resize",
    "cell_pixels",
    "term_images",
    "term_colors",
    "half_written",
    "hook",
    "quota",
];

/// Requests with nothing to refuse: reads anyone may make, whoever asks.
const NEVER_REFUSED: &[&str] = &[
    "hello",
    "clients",
    "presence",
    "list",
    "detach",
    "watch_queue",
    "watch_notices",
    "items",
    "decisions",
    "decision_cards",
    "overrides",
    "lessons",
    "wiki",
    "repos",
    "served_to",
    "history",
    "digest",
    "search",
    "supervisor_log",
    "supervisor_watch",
    "deleted_docs",
    "free_disk",
    "memory",
    "answer_told",
];

/// What was asked, by its name on the wire, and whether it was ever answered
/// (yes, no).
type Asked = Arc<Mutex<BTreeMap<String, (bool, bool)>>>;

struct World {
    dir: PathBuf,
    registry: Arc<Registry>,
    asked: Asked,
}

/// Every message of the protocol by its name on the wire, from its source.
fn messages() -> BTreeSet<String> {
    let source = include_str!("../../valkyrie-proto/src/lib.rs");
    let mut found = BTreeSet::new();
    for line in source
        .lines()
        .skip_while(|l| !l.starts_with("pub enum ClientMsg {"))
        .skip(1)
        .take_while(|l| !l.starts_with('}'))
    {
        let Some(name) = line.strip_prefix("    ") else {
            continue;
        };
        if !name.starts_with(|c: char| c.is_ascii_uppercase()) {
            continue;
        }
        let mut wire = String::new();
        for c in name.chars().take_while(char::is_ascii_alphanumeric) {
            if c.is_ascii_uppercase() && !wire.is_empty() {
                wire.push('_');
            }
            wire.push(c.to_ascii_lowercase());
        }
        found.insert(wire);
    }
    found
}

#[test]
fn every_request_is_answered_and_refused() {
    const HOME: &str = "VALK_TEST_REQUESTS_HOME";
    if let Some(dir) = std::env::var_os(HOME) {
        return tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(tokio::task::LocalSet::new().run_until(async {
                let asked = ask_everything(PathBuf::from(dir));
                let limit = Duration::from_secs(120);
                tokio::time::timeout(limit, asked).await.expect("stuck");
            }));
    }
    // Short, for the sockets; canonical, as git spells it.
    let dir = std::env::temp_dir().join(format!("valk-req-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["bin", "home", "tmp"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let dir = valkyrie_proto::canonical(&dir).unwrap();
    script(
        &dir.join("bin/claude"),
        "[ \"$1\" = -p ] && { cat > /dev/null; echo 'a summary'; exit; }\nexec sleep 60",
    );
    script(
        &dir.join("bin/gh"),
        "case \"$1 $2\" in\n\
         'pr view') echo '{\"title\":\"Add a thing\",\"headRefOid\":\"h1\"}' ;;\n\
         'pr diff') printf 'diff --git a/a.txt b/a.txt\\n--- a/a.txt\\n+++ b/a.txt\\n@@ -1 +1 @@\\n-one\\n+two\\n' ;;\n\
         'pr merge') echo \"$*\" >> \"$HOME/merged\" ;;\n\
         *) exit 1 ;;\n\
         esac",
    );
    std::fs::write(
        dir.join("home/.gitconfig"),
        "[user]\n\tname = t\n\temail = t@t\n[init]\n\tdefaultBranch = main\n",
    )
    .unwrap();
    let path = std::env::var("PATH").unwrap_or_default();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .args([
            "--exact",
            "requests_tests::every_request_is_answered_and_refused",
            "--nocapture",
        ])
        .env_clear()
        .env("PATH", format!("{}:{path}", dir.join("bin").display()))
        .env("HOME", dir.join("home"))
        .env("TMPDIR", dir.join("tmp"))
        .env(HOME, &dir);
    // So a coverage run counts it.
    if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
        child.env("LLVM_PROFILE_FILE", profile);
    }
    let out = child.output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn registry_in(dir: &Path) -> (Arc<Registry>, mpsc::Receiver<UpgradeRequest>) {
    crate::new_registry(
        dir.join("v.sock"),
        &dir.join("state"),
        Path::new("/bin/true"),
        1,
        0,
        BOOT,
        false,
    )
    .unwrap()
}

async fn ask_everything(dir: PathBuf) {
    let repo = dir.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "first"]);

    // Two things the daemon works out over time are put on its disk before it
    // starts: an item it offers to launch, and a review it's waiting on.
    let state = dir.join("state");
    valkyrie_proto::ensure_private_dir(&state).unwrap();
    let file = |stem| crate::restore::per_daemon(&state, &dir.join("v.sock"), stem);
    let offer = |id: u64, item: u32| {
        json!({"id": id, "project": repo, "item": item, "number": item, "title": "offered",
               "agent": "claude", "model": "", "why": "ready", "waived": [], "made": 1})
    };
    let book = json!({"pending": [offer(1, 1), offer(2, 2)]});
    std::fs::write(file("dispatch"), book.to_string()).unwrap();

    let (registry, _upgrades) = registry_in(&dir);
    tokio::spawn(crate::publish_queue(registry.clone()));
    let w = std::rc::Rc::new(World {
        dir,
        registry,
        asked: Asked::default(),
    });
    // One that fails doesn't hide what the ones after it find.
    let mut failed = Vec::new();
    macro_rules! ask {
        ($($section:ident)*) => {$({
            w.as_user();
            let (w, repo) = (w.clone(), repo.clone());
            let section = tokio::task::spawn_local(async move { $section(&w, &repo).await });
            if section.await.is_err() {
                failed.push(stringify!($section));
            }
        })*};
    }
    ask!(connections sessions panes typing settings decisions wiki_and_repos backlog launches);
    ask!(pull_requests docs files chats past jobs supervisor upgrade);
    for s in w.registry.all() {
        s.kill();
    }

    assert!(failed.is_empty(), "failed: {failed:?}");
    let asked = w.asked.locked().clone();
    let mut wrong = Vec::new();
    for t in messages() {
        let got = asked.get(&t).copied();
        let want = match &*t {
            t if UNANSWERED.contains(&t) => (false, false),
            t if NEVER_REFUSED.contains(&t) => (true, false),
            _ => (true, true),
        };
        if got != Some(want) {
            wrong.push(format!("{t}: (yes, no) was {got:?}, should be {want:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

impl World {
    fn as_caller(&self, agent: Option<&str>, session: Option<Arc<Session>>) {
        *EVERY_CALLER.locked() = Some(Caller {
            agent: agent.map(str::to_owned),
            session,
            bridge: false,
            desktop: false,
        });
    }

    fn as_user(&self) {
        self.as_caller(None, None);
    }

    fn as_agent(&self) {
        self.as_caller(Some("claude"), None);
    }

    /// A connection of its own: the daemon settles who types on one at its first.
    fn client(&self) -> (Client, Pushes) {
        let (client, pushes, _) = self.client_served();
        (client, pushes)
    }

    /// `client`, and the daemon's end of it, to be hung up.
    fn client_served(&self) -> (Client, Pushes, AbortHandle) {
        let (stream, serving) = connect(self.registry.clone(), self.asked.clone());
        let (rd, wr) = tokio::io::split(stream);
        let (client, pushes) = Client::over(rd, wr, true);
        (client, pushes, serving)
    }

    /// A request the client has no method for.
    async fn raw(&self, mut msg: Value) -> Result<Value, String> {
        let (stream, _) = connect(self.registry.clone(), self.asked.clone());
        let (mut rd, mut wr) = tokio::io::split(stream);
        msg["req"] = 1.into();
        write_frame(&mut wr, &msg).await.unwrap();
        let answer = read_frame::<_, Value>(&mut rd).await.unwrap().unwrap();
        match answer["t"].as_str() {
            Some("ok") => Ok(answer["reply"].clone()),
            _ => Err(answer["message"].as_str().unwrap().to_owned()),
        }
    }

    async fn start(&self, name: &str, cwd: &Path, script: &str) -> Arc<Session> {
        let spec = SpawnSpec {
            name: Some(name.into()),
            cwd: Some(cwd.into()),
            ..sh(script)
        };
        let info = self.client().0.spawn(spec).await.unwrap();
        self.registry.get(info.id).unwrap()
    }
}

/// A connection to the daemon that writes down what's asked on it.
fn connect(registry: Arc<Registry>, asked: Asked) -> (DuplexStream, AbortHandle) {
    let (ours, theirs) = tokio::net::UnixStream::pair().unwrap();
    let serving = tokio::spawn(crate::serve(theirs, registry)).abort_handle();
    let (client, tap) = tokio::io::duplex(1 << 20);
    let (mut from_client, mut to_client) = tokio::io::split(tap);
    let (mut from_daemon, mut to_daemon) = ours.into_split();
    let names: Arc<Mutex<BTreeMap<u64, String>>> = Arc::default();
    let (sent, log) = (names.clone(), asked.clone());
    tokio::spawn(async move {
        while let Ok(Some(msg)) = read_frame::<_, Value>(&mut from_client).await {
            let t = msg["t"].as_str().unwrap().to_owned();
            log.locked().entry(t.clone()).or_default();
            if let Some(req) = msg["req"].as_u64() {
                sent.locked().insert(req, t);
            }
            if write_frame(&mut to_daemon, &msg).await.is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        while let Ok(Some(msg)) = read_frame::<_, Value>(&mut from_daemon).await {
            if let Some(t) = msg["req"].as_u64().and_then(|r| names.locked().remove(&r)) {
                let mut asked = asked.locked();
                let got = asked.get_mut(&t).unwrap();
                match msg["t"].as_str() {
                    Some("ok") => got.0 = true,
                    _ => got.1 = true,
                }
            }
            if write_frame(&mut to_client, &msg).await.is_err() {
                break;
            }
        }
        // An upgrade that works answers by hanging up.
        if names.locked().values().any(|t| t == "upgrade") {
            asked.locked().get_mut("upgrade").unwrap().0 = true;
        }
        let _ = to_client.shutdown().await;
    });
    (client, serving)
}

fn sh(script: &str) -> SpawnSpec {
    SpawnSpec {
        command: vec!["sh".into(), "-c".into(), script.into()],
        size: SIZE,
        ..Default::default()
    }
}

#[track_caller]
fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

/// The daemon said no, and why.
#[track_caller]
fn refused<T: Debug, E: std::fmt::Display>(answer: Result<T, E>, why: &str) {
    match answer {
        Ok(yes) => panic!("not refused: {yes:?}"),
        Err(e) => assert!(e.to_string().contains(why), "refused with {e}"),
    }
}

/// Refused because the caller is an agent.
#[track_caller]
fn users_only<T: Debug>(answer: anyhow::Result<T>) {
    refused(answer, "is for the user, not claude");
}

#[track_caller]
fn until(done: impl Fn() -> bool) -> impl Future<Output = ()> {
    let from = std::panic::Location::caller();
    async move {
        for _ in 0..1000 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never happened: {from}");
    }
}

async fn connections(w: &World, _: &Path) {
    let (tui, _pushes) = w.client();
    let info = tui.hello_as(ClientBuild::this("tui")).await.unwrap();
    assert_eq!((info.protocol, info.boot), (valkyrie_proto::PROTOCOL, BOOT));
    assert_eq!(info.exe.as_deref(), Some(Path::new("/bin/true")));
    assert_eq!(tui.hello().await.unwrap(), valkyrie_proto::PROTOCOL);
    let clients = tui.clients().await.unwrap();
    assert_eq!(clients.len(), 1, "only the one that said who it is");

    // An agent's TUI isn't you at the keyboard; yours is.
    assert_eq!(tui.presence().await.unwrap(), 0);
    w.as_agent();
    let (agents, _pushes) = w.client();
    agents.here().unwrap();
    assert_eq!(agents.presence().await.unwrap(), 0);
    w.as_user();
    tui.here().unwrap();
    assert!(tui.presence().await.unwrap() > 0);

    tui.cell_pixels(None, 9, 18).unwrap();
    tui.term_images(false).unwrap();
    let colors = TermColors {
        fg: [1; 3],
        bg: [2; 3],
        ansi: Vec::new(),
    };
    tui.term_colors(None, Some(colors.clone())).unwrap();
    // The connection takes its messages in order: answered, so the others are in.
    tui.presence().await.unwrap();
    assert_eq!(*w.registry.host.cell_px.locked(), Some((9, 18)));
    let none = &w.registry.host.no_images;
    assert!(none.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!(*w.registry.host.colors.locked(), Some(colors));

    let quota = Quota {
        at: crate::session::now_ms(),
        limits: vec![valkyrie_proto::QuotaLimit {
            name: "5h".into(),
            used: 40,
            resets_at: None,
        }],
    };
    let msg = json!({"t": "quota", "quota": quota});
    let (mut raw, _) = connect(w.registry.clone(), w.asked.clone());
    write_frame(&mut raw, &msg).await.unwrap();
    until(|| w.registry.quota.borrow().is_some()).await;

    tui.watch_notices(true).await.unwrap();
    assert_eq!(tui.notify("backup done", None).await.unwrap(), 1);
    refused(tui.notify(" \n", None).await, "nothing to notify");
    tui.watch_queue().await.unwrap();

    tui.vouch("pairing a phone").await.unwrap();
    w.as_agent();
    users_only(tui.vouch("pairing a phone").await);
    w.as_user();

    // Hung up, it's off the list.
    let (mut web, _) = connect(w.registry.clone(), w.asked.clone());
    let hello = json!({"t": "hello", "req": 1, "client": ClientBuild::this("web")});
    write_frame(&mut web, &hello).await.unwrap();
    let connected = || w.registry.clients.locked().len();
    until(|| connected() == 2).await;
    drop(web);
    until(|| connected() == 1).await;
}

async fn sessions(w: &World, repo: &Path) {
    let (c, _pushes) = w.client();
    refused(
        c.spawn(SpawnSpec {
            command: vec!["/no/such/program".into()],
            size: SIZE,
            ..Default::default()
        })
        .await,
        "/no/such/program",
    );
    let agent = SpawnSpec {
        command: vec!["claude".into()],
        cwd: Some(repo.into()),
        ..sh("")
    };
    let first = c.spawn(agent).await.unwrap().id;
    let second = c.spawn(sh("sleep 60")).await.unwrap().id;
    let ids = async || -> Vec<SessionId> { c.list().await.unwrap().iter().map(|s| s.id).collect() };
    assert_eq!(ids().await, [first, second]);
    c.move_session(second, 0).await.unwrap();
    assert_eq!(ids().await, [second, first]);
    refused(c.move_session(NOBODY, 0).await, "no session 9999");

    c.rename(first, Some("mine".into())).await.unwrap();
    refused(c.rename(NOBODY, None).await, "no session 9999");
    c.board(first, true).await.unwrap();
    refused(c.board(NOBODY, true).await, "no session 9999");
    c.report(first, Some("tests 4/5".into()), 60).await.unwrap();
    refused(c.report(NOBODY, None, 60).await, "no session 9999");
    let wrap = Wrap {
        done: "all of it".into(),
        ..Default::default()
    };
    c.wrap(first, Some(wrap.clone())).await.unwrap();
    refused(c.wrap(NOBODY, Some(wrap)).await, "no session 9999");
    let info = w.registry.get(first).unwrap().info();
    assert_eq!(info.name, "mine");
    assert_eq!(info.wrap.unwrap().done, "all of it");

    // A turn that ended unwatched is news until it's marked seen.
    let hook = |event: &str| json!({"hook_event_name": event, "cwd": repo, "prompt": "go"});
    c.hook(first, "claude", 1, hook("UserPromptSubmit"))
        .unwrap();
    c.hook(first, "claude", 2, hook("Stop")).unwrap();
    let status = || w.registry.get(first).unwrap().info().status;
    until(|| status().state == AgentState::ReviewReady).await;
    assert!(!status().seen);
    c.mark_seen(first, status().seq).await.unwrap();
    assert!(status().seen);
    refused(c.mark_seen(NOBODY, 1).await, "no session 9999");

    refused(
        w.raw(json!({"t": "siblings", "session": NOBODY})).await,
        "no session",
    );
    let said = w
        .raw(json!({"t": "siblings", "session": first}))
        .await
        .unwrap();
    assert_eq!(said["t"], "text");
    let check = |id| json!({"t": "edit_check", "session": id, "file": repo.join("a.txt")});
    refused(w.raw(check(NOBODY)).await, "no session");
    assert_eq!(w.raw(check(first)).await.unwrap()["text"], "");
    let said = c.untangle(first, "stuck".into()).await.unwrap();
    assert!(said.starts_with("No conflict here"), "{said}");
    refused(c.untangle(NOBODY, "x".into()).await, "no session 9999");

    refused(
        w.raw(json!({"t": "my_turn"})).await,
        "not in a valk session",
    );
    w.as_caller(Some("claude"), w.registry.get(first).ok());
    assert_eq!(w.raw(json!({"t": "my_turn"})).await.unwrap()["t"], "turn");
    // What an agent starts names its session (#668); the user's names nobody,
    // even from a shell in one.
    let started_by = |id| w.registry.get(id).unwrap().info().started_by;
    assert_eq!(started_by(second), None);
    let (agents, _pushes) = w.client();
    let third = agents.spawn(sh("sleep 60")).await.unwrap().id;
    let pane = agents.split(second, Side::Right, sh("sleep 60")).await;
    let pane = pane.unwrap().id;
    assert_eq!(
        (started_by(third), started_by(pane)),
        (Some(first), Some(first))
    );
    w.as_caller(None, w.registry.get(first).ok());
    let (users, _pushes) = w.client();
    let own = users.spawn(sh("sleep 60")).await.unwrap().id;
    assert_eq!(started_by(own), None);
    w.as_user();
    for id in [third, pane, own] {
        c.kill(id).await.unwrap();
    }

    c.kill(second).await.unwrap();
    assert_eq!(ids().await, [first]);
    refused(c.kill(second).await, "no session");
    assert_eq!(c.close_out(first, CloseAct::Close).await.unwrap(), "closed");
    refused(c.close_out(first, CloseAct::Close).await, "no session");
}

async fn panes(w: &World, _: &Path) {
    let (c, _pushes) = w.client();
    let left = c.spawn(sh("sleep 60")).await.unwrap().id;
    let right = c.split(left, Side::Right, sh("sleep 60")).await.unwrap().id;
    refused(
        c.split(NOBODY, Side::Right, sh("sleep 60")).await,
        "no session 9999",
    );
    let (listed, tabs) = c.list_tabs().await.unwrap();
    assert_eq!((listed.len(), tabs.len()), (2, 1), "one tab, two panes");
    c.ratio(left, right, 300).await.unwrap();
    refused(c.ratio(left, NOBODY, 300).await, "are not split");

    c.attach(left, SIZE).await.unwrap();
    refused(c.attach(NOBODY, SIZE).await, "no session 9999");
    let clients = |id| w.registry.get(id).unwrap().info().clients;
    assert_eq!((clients(left), clients(right)), (1, 0));
    // One that's gone since is left out; all of them gone is refused.
    c.attach_panes(vec![(left, SIZE), (right, SIZE), (NOBODY, SIZE)])
        .await
        .unwrap();
    assert_eq!((clients(left), clients(right)), (1, 1));
    refused(
        c.attach_panes(vec![(NOBODY, SIZE)]).await,
        "none of these sessions exist",
    );
    c.detach().await.unwrap();
    assert_eq!((clients(left), clients(right)), (0, 0));
    c.kill(left).await.unwrap();
    c.kill(right).await.unwrap();
}

async fn typing(w: &World, _: &Path) {
    let (c, _pushes) = w.client();
    let script = "while read l; do echo \"<$l> $(stty size)\"; done";
    let id = c.spawn(sh(script)).await.unwrap().id;
    let shows = async |what: &str| {
        for _ in 0..500 {
            if c.dump(id).await.unwrap().contains(what) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no {what:?} in {}", c.dump(id).await.unwrap());
    };
    c.input(id, b"one\n".to_vec()).unwrap();
    shows("<one> 12 60").await;
    c.resize(id, Size { cols: 70, rows: 14 }).unwrap();
    c.input(id, b"two\n".to_vec()).unwrap();
    shows("<two> 14 70").await;
    refused(c.dump(NOBODY).await, "no session 9999");
    // The same, but answered.
    c.type_keys(id, b"typed\n".to_vec()).await.unwrap();
    shows("<typed>").await;
    refused(c.type_keys(NOBODY, b"x".to_vec()).await, "no session 9999");
    let (_, _, rows) = c.scrollback(id, ScrollAnchor::Up(0)).await.unwrap();
    assert!(!rows.is_empty());
    refused(
        c.scrollback(NOBODY, ScrollAnchor::Up(0)).await,
        "no session 9999",
    );
    // At work, it takes the prompt for later.
    let hook = json!({"hook_event_name": "UserPromptSubmit", "prompt": "go"});
    c.hook(id, "claude", 1, hook).unwrap();
    assert_eq!(
        c.prompt(id, "three".into()).await.unwrap(),
        PromptSent::Queued
    );
    shows("<three>").await;
    refused(c.prompt(NOBODY, "x".into()).await, "no session 9999");
    c.kill(id).await.unwrap();
}

async fn settings(w: &World, _: &Path) {
    let (c, _pushes) = w.client();
    let kept = || {
        std::fs::read_to_string(valkyrie_proto::config_dir().join("settings.toml"))
            .unwrap_or_default()
    };
    assert!(
        valkyrie_proto::config_dir().starts_with(&w.dir),
        "not the user's"
    );
    // Read by anyone, changed by the user.
    w.as_agent();
    c.web_server(None).await.unwrap();
    users_only(c.web_server(Some(true)).await);
    c.context(None).await.unwrap();
    users_only(c.context(Some(false)).await);
    c.web_server_config(None, None, None).await.unwrap();
    users_only(c.web_server_config(Some(true), None, None).await);
    users_only(c.web_server_host(true).await);
    assert!(c.hosts(None).await.unwrap().is_empty());
    users_only(c.hosts(Some(vec!["box".into()])).await);
    c.chat_host(None).await.unwrap();
    users_only(c.chat_host(Some("box".into())).await);
    c.piece_reviews(None).await.unwrap();
    users_only(c.piece_reviews(Some(true)).await);
    c.follow_main(None).await.unwrap();
    users_only(c.follow_main(Some(false)).await);
    assert_eq!(kept(), "", "a refused change was saved");

    w.as_user();
    c.web_server(Some(false)).await.unwrap();
    assert!(!c.context(Some(false)).await.unwrap());
    assert!(c.context(Some(true)).await.unwrap());
    let state = c
        .web_server_config(None, Some("127.0.0.1:9911".into()), None)
        .await
        .unwrap();
    assert_eq!(state.listen, "127.0.0.1:9911");
    refused(
        c.web_server_config(None, Some("nowhere".into()), None)
            .await,
        "isn't an address",
    );
    assert!(c.web_server_host(true).await.unwrap().host.on);
    assert_eq!(c.hosts(Some(vec!["Box".into()])).await.unwrap(), ["box"]);
    refused(
        c.hosts(Some(vec!["a b".into()])).await,
        "isn't a machine name",
    );
    let (_, chat) = c.chat_host(Some("box".into())).await.unwrap();
    assert_eq!(chat.as_deref(), Some("box"));
    refused(
        c.chat_host(Some("den".into())).await,
        "isn't one of your connections",
    );
    assert!(c.piece_reviews(Some(true)).await.unwrap());
    c.follow_main(Some(false)).await.unwrap();
    refused(
        c.follow_main(Some(true)).await,
        "only the daemon serving this machine",
    );
    let kept = kept();
    for line in ["web_server = off", "127.0.0.1:9911", "box"] {
        assert!(kept.contains(line), "no {line:?} in {kept}");
    }

    // Only the server the daemon keeps says where it listens: here, this process.
    let bound = async || c.web_host_bound(vec!["100.64.0.1:7879".into()], None).await;
    refused(bound().await, "only the daemon's own web server");
    crate::web::server(Some(std::process::id()));
    bound().await.unwrap();
    assert_eq!(crate::web::host_bound().unwrap().addrs, ["100.64.0.1:7879"]);
    crate::web::server(None);
}

async fn decisions(w: &World, repo: &Path) {
    let (c, _pushes) = w.client();
    let new = |title: &str| NewDecision {
        cwd: repo.into(),
        title: title.into(),
        body: "why".into(),
        kind: DecisionKind::Decision,
        propose: true,
        supersedes: None,
        review_every: None,
        session: None,
        scope: None,
    };
    w.as_agent();
    let d = c.decide(new("Use pnpm")).await.unwrap();
    assert_eq!(d.status, DecisionStatus::Proposed);
    refused(c.decide(new(" ")).await, "title");
    let review = async |action| {
        c.review(repo.into(), d.id, action, Some(d.updated))
            .await
            .map(|d| d.status)
    };
    users_only(review(ReviewAction::Accept).await);
    // Unreviewed text isn't an agent's to read.
    let listed = c.decisions(Some(repo.into())).await.unwrap();
    assert!(!listed[0].body.contains("why"));
    w.as_user();
    assert_eq!(
        review(ReviewAction::Accept).await.unwrap(),
        DecisionStatus::Active
    );
    assert_eq!(c.decisions(None).await.unwrap()[0].body, "why");
    c.overrides().await.unwrap();
    c.decision_cards(Some(repo.into())).await.unwrap();
    let served = json!({"t": "served_to", "project": repo, "id": d.id});
    assert_eq!(w.raw(served).await.unwrap()["sessions"], json!([]));

    assert_eq!(c.auto(Some(AutoMode::Off)).await.unwrap(), "off");
    w.as_agent();
    users_only(c.auto(Some(AutoMode::All)).await);
    assert_eq!(c.auto(None).await.unwrap(), "off");
    w.as_user();

    let label = valkyrie_context::labels::NewLabel {
        conversation: "conv".into(),
        call: "call-1".into(),
        text: "Run the tests with four jobs".into(),
        sig: "cargo".into(),
        by: "retro".into(),
        session: None,
        commit: None,
        cwd: repo.into(),
    };
    let root = valkyrie_context::project::root(repo);
    w.registry.context.locked().label(&root, label, 1).unwrap();
    assert_eq!(c.lessons().await.unwrap().len(), 1);
    refused(c.forget_label(repo.into(), "call-9".into()).await, "call-9");
    let gone = c.forget_label(repo.into(), "call-1".into()).await.unwrap();
    assert_eq!((&*gone.call, &*gone.by), ("call-1", "user"));
    assert!(c.lessons().await.unwrap().is_empty());
}

async fn wiki_and_repos(w: &World, repo: &Path) {
    let (c, _pushes) = w.client();
    refused(
        c.wiki_page(repo.into(), "overview".into()).await,
        "no wiki page",
    );
    let page = valkyrie_context::wiki::NewPage {
        slug: "overview".into(),
        title: "Overview".into(),
        body: "What's where.".into(),
        ..Default::default()
    };
    let root = valkyrie_context::project::root(repo);
    let written = w
        .registry
        .context
        .locked()
        .write_wiki(&root, &page, None, 1);
    written.unwrap();
    assert_eq!(c.wiki(repo.into()).await.unwrap().pages.len(), 1);
    let read = c.wiki_page(repo.into(), "overview".into()).await.unwrap();
    assert_eq!(read.title, "Overview");

    let explore = async |agent: &str| {
        c.wiki_explore(repo.into(), false, agent.into(), SIZE, Vec::new())
            .await
    };
    refused(explore("bash").await, "not bash");
    let explorer = explore("claude").await.unwrap();
    assert_eq!(
        explore("claude").await.unwrap().id,
        explorer.id,
        "one at a time"
    );
    c.kill(explorer.id).await.unwrap();
    refused(c.tutor("bash".into(), SIZE, Vec::new()).await, "not bash");
    let tutor = c.tutor("claude".into(), SIZE, Vec::new()).await.unwrap();
    assert_eq!(tutor.cwd, w.dir.join("home"));
    c.kill(tutor.id).await.unwrap();

    let add = |path: PathBuf| RepoEdit::Add { path };
    refused(
        c.repo_edit(add(w.dir.join("tmp"))).await,
        "isn't a git repository",
    );
    let list = c.repo_edit(add(repo.into())).await.unwrap();
    assert!(list.repos.iter().any(|r| r.path == repo), "{list:?}");
    assert_eq!(c.repos().await.unwrap(), list);
}

fn item(title: &str, repo: &Path) -> NewItem {
    NewItem {
        title: title.into(),
        cwd: Some(repo.into()),
        ..Default::default()
    }
}

async fn accept(c: &Client, id: u32) -> anyhow::Result<Item> {
    let status = ItemStatus::Open;
    let (item, _) = c.change_item(id, ItemChange::Status { status }).await?;
    Ok(item)
}

/// Items #1 and #2 are the ones the daemon starts out offering to launch.
async fn backlog(w: &World, repo: &Path) {
    let (c, _pushes) = w.client();
    refused(c.add_item(item(" ", repo)).await, "say what it is");
    for id in [1, 2] {
        assert_eq!(c.add_item(item("offered", repo)).await.unwrap().id, id);
    }
    w.as_agent();
    let filed = c.add_item(item("a find", repo)).await.unwrap();
    assert_eq!(filed.status, ItemStatus::Proposed);
    refused(accept(&c, filed.id).await, "the user");
    users_only(c.delete_item(filed.id).await);
    users_only(c.ship_merged(false, None).await);
    refused(
        c.add_and_take(item("x", repo), None, None).await,
        "from inside a valk session",
    );
    w.as_user();
    let open = accept(&c, filed.id).await.unwrap();
    assert_eq!(open.status, ItemStatus::Open);
    assert_eq!(c.items().await.unwrap().len(), 3);
    let noted = c.note_item(filed.id, "look here".into()).await.unwrap();
    assert_eq!(noted.notes.len(), 1);
    refused(c.note_item(77, "x".into()).await, "77");
    assert!(c.item_facts(filed.id).await.unwrap().is_none());
    refused(c.item_facts(77).await, "77");
    steps(w, &c, filed.id).await;
    asks(w, &c, repo).await;
    let (shipped, kept) = c.ship_merged(true, None).await.unwrap();
    assert!(shipped.is_empty() && kept.is_empty(), "no branches yet");

    // Taken from inside a session, which it's then on.
    let take = async || {
        c.take_item(filed.id, Some("fix/a".into()), None, None, false)
            .await
    };
    refused(take().await, "from inside a valk session");
    refused(c.my_item().await, "not in a valk session");
    let s = w.start("worker", repo, "sleep 60").await;
    w.as_caller(Some("claude"), Some(s.clone()));
    let taken = take().await.unwrap();
    assert_eq!(taken.branch.as_deref(), Some("fix/a"));
    assert_eq!(c.my_item().await.unwrap().id, filed.id);
    w.as_user();

    // A session with an agent and no item can be given one.
    let adopt = async |id| {
        c.adopt_session(id, Some("What it does".into()), ItemKind::Chore)
            .await
    };
    let loose = w.start("loose", repo, "sleep 60").await;
    refused(adopt(loose.id).await, "only an agent's lane");
    loose.kill();
    let agent = SpawnSpec {
        command: vec!["claude".into()],
        cwd: Some(repo.into()),
        ..sh("")
    };
    let lane = c.spawn(agent).await.unwrap().id;
    let adopted = adopt(lane).await.unwrap();
    assert_eq!(adopted.title, "What it does");
    refused(adopt(lane).await, "is already on");
    c.kill(lane).await.unwrap();
    s.kill();
    let (gone, _) = c.delete_item(adopted.id).await.unwrap();
    assert_eq!(gone.id, adopted.id);
}

/// The steps on an item (#733): any agent records one, and only the user answers it.
async fn steps(w: &World, c: &Client, id: u32) {
    use valkyrie_proto::{NewImage, NewStep, StepKind, StepState};
    let png = w.dir.join("shot.png");
    std::fs::write(&png, b"\x89PNG\r\n\x1a\n").unwrap();
    let step = NewStep {
        kind: StepKind::Mockup,
        images: vec![NewImage {
            path: png,
            label: "mockup".into(),
        }],
        ..Default::default()
    };
    w.as_agent();
    refused(c.record_step(77, step.clone()).await, "77");
    let item = c.record_step(id, step).await.unwrap();
    let stands = item.steps.unwrap().stands;
    assert_eq!(stands[0].state, StepState::Reported);
    assert_ne!(stands[0].by, "human");
    // An orchestrator is an agent as any other: the peer says so, not the message.
    users_only(c.answer_step(id, 1, true, String::new()).await);
    users_only(c.answer_step(id, 1, false, "no".into()).await);
    w.as_user();
    let (item, _) = c.answer_step(id, 1, true, "good".into()).await.unwrap();
    let of = item.steps.unwrap();
    assert_eq!(of.count, 2);
    let mockup = of.mockup.unwrap();
    assert_eq!(mockup.state, valkyrie_proto::MockupState::Approved);
    assert!(mockup.unheard, "no agent is on it to hear");
    let told = w
        .raw(json!({"t": "answer_told", "of": {"is": "mockup", "id": id}}))
        .await
        .unwrap();
    assert_eq!(told["heard"], false, "{told}");
    let (steps, answers, moved) = c.item_steps(id).await.unwrap();
    assert_eq!((steps.len(), answers.len(), moved.len()), (1, 1, 0));
    refused(c.item_steps(77).await, "77");
    let image = c.step_image(id, "1-1.png".into()).await.unwrap();
    assert!(image.exists());
    let read = c.read_step_image(id, "1-1.png".into()).await.unwrap();
    assert_eq!(read, std::fs::read(image).unwrap());
    refused(
        c.read_step_image(id, "steps.jsonl".into()).await,
        "no image steps.jsonl",
    );
    refused(
        c.step_image(id, "steps.jsonl".into()).await,
        "no image steps.jsonl",
    );
}

/// An agent asks from its session, and only the user reads or answers it (#745).
async fn asks(w: &World, c: &Client, repo: &Path) {
    let s = w.start("asker", repo, "sleep 60").await;
    w.as_caller(Some("claude"), Some(s.clone()));
    let id = c.add_item(item("asked about", repo)).await.unwrap().id;
    let of = AskOf::Item { id };
    c.ask_user(of).await.unwrap();
    users_only(c.read_ask(of).await);
    users_only(c.answer_ask(of, "m".into(), true, String::new()).await);
    w.as_user();
    refused(c.ask_user(of).await, "accept it yourself");
    let read = c.read_ask(of).await.unwrap();
    assert_eq!(read.ask.session, Some(s.info().id));
    let stale = c.answer_ask(of, "old".into(), true, String::new());
    let (note, now) = stale.await.unwrap();
    assert_eq!((note, now.unwrap().ask.mark), (None, read.ask.mark.clone()));
    let yes = c.answer_ask(of, read.ask.mark, true, String::new());
    assert!(yes.await.unwrap().1.is_none());
    s.kill();
    c.delete_item(id).await.unwrap();
}

async fn launches(w: &World, repo: &Path) {
    let (c, _pushes) = w.client();
    refused(
        c.launch_item(1, "bash", false, SIZE, None).await,
        "not bash",
    );
    let filed = c.add_item(item("by hand", repo)).await.unwrap();
    let info = c
        .launch_item(filed.id, "claude", false, SIZE, None)
        .await
        .unwrap();
    assert!(info.name.contains("by hand"), "{}", info.name);
    assert_eq!(w.registry.get(info.id).unwrap().info().started_by, None);
    refused(
        c.launch_item(filed.id, "claude", false, SIZE, None).await,
        "session",
    );
    // An agent's launch names the agent's session (#668).
    let next = c.add_item(item("by an agent", repo)).await.unwrap();
    w.as_caller(Some("claude"), w.registry.get(info.id).ok());
    let (agent, _pushes) = w.client();
    let launched = agent.launch_item(next.id, "claude", false, SIZE, None);
    let launched = launched.await.unwrap().id;
    w.as_user();
    let by = w.registry.get(launched).unwrap().info().started_by;
    assert_eq!(by, Some(info.id));
    c.kill(launched).await.unwrap();
    c.delete_item(next.id).await.unwrap();
    c.kill(info.id).await.unwrap();

    let idea = c.add_item(item("an idea", repo)).await.unwrap();
    refused(c.refine_item(idea.id, "bash", SIZE, None).await, "not bash");
    let by = c.refine_item(idea.id, "claude", SIZE, None).await.unwrap();
    assert!(by.name.starts_with("Refine #"), "{}", by.name);
    c.half_written(by.id, "phone", true).unwrap();
    c.delete_item(idea.id).await.unwrap();

    let offers = c.launch_offers().await.unwrap();
    assert_eq!(offers.iter().map(|o| o.item).collect::<Vec<_>>(), [1, 2]);
    w.as_agent();
    users_only(c.answer_launch(repo.into(), 1, true).await);
    w.as_user();
    assert!(
        c.answer_launch(repo.into(), 1, false)
            .await
            .unwrap()
            .is_none()
    );
    refused(
        c.answer_launch(repo.into(), 1, true).await,
        "answered or replaced",
    );
    let started = c.answer_launch(repo.into(), 2, true).await.unwrap();
    c.kill(started.unwrap().id).await.unwrap();

    // A worktree of a branch that's merged goes; an agent only gets to look.
    git(repo, &["worktree", "add", "-q", "-b", "old", "../app-old"]);
    let old = w.dir.join("app-old");
    std::fs::write(old.join("b.txt"), "two\n").unwrap();
    git(&old, &["add", "."]);
    git(&old, &["commit", "-qm", "second"]);
    git(repo, &["merge", "-q", "--no-ff", "-m", "merge", "old"]);
    w.as_agent();
    let prune = async |remove| c.prune_worktrees(repo.into(), false, remove).await;
    users_only(prune(true).await);
    let (_, found) = prune(false).await.unwrap();
    assert!(found.iter().any(|t| t.path == old), "{found:?}");
    assert!(old.exists(), "looking removed it");
    w.as_user();
    let (_, left) = prune(true).await.unwrap();
    assert!(!old.exists(), "{left:?}");
    // An agent may look at the install; fixing it and hiding what's wrong are yours.
    w.as_agent();
    users_only(c.doctor(true).await);
    users_only(c.hide_findings().await);
    c.doctor(false).await.unwrap();
    w.as_user();
    c.doctor(true).await.unwrap();
    c.hide_findings().await.unwrap();
    c.free_disk().await.unwrap();
    c.low_memory().await.unwrap();
}

/// A session on an item whose pull request conflicts, as the PR poll finds it.
async fn conflicting(w: &World, repo: &Path) -> Arc<Session> {
    let (c, _pushes) = w.client();
    let filed = c.add_item(item("has a PR", repo)).await.unwrap();
    let s = w.start("author", repo, "sleep 60").await;
    s.as_agent("claude");
    w.as_caller(Some("claude"), Some(s.clone()));
    c.take_item(
        filed.id,
        Some("fix/pr".into()),
        Some(PR.into()),
        None,
        false,
    )
    .await
    .unwrap();
    w.as_user();
    let lookup: work::PrLookup = Arc::new(|_, url| work::Pr::Open {
        url: url.to_owned(),
        failed: vec![],
        conflicts: Some("main".into()),
        head: "h1".into(),
        settled: true,
        author: String::new(),
    });
    w.registry.ship_merged_prs(lookup).await;
    s
}

async fn pull_requests(w: &World, repo: &Path) {
    let (c, _pushes) = w.client();
    refused(
        c.review_pr(PR.into()).await,
        "isn't a pull request the PR poll watches",
    );
    refused(
        c.comment_pr(PR.into(), "split it".into()).await,
        "no session of PR #5 is running",
    );
    let s = conflicting(w, repo).await;
    let watch = c.supervisor_watch(false).await.unwrap();
    assert_eq!(watch.prs.len(), 1);

    let review = c.review_pr(PR.into()).await.unwrap();
    assert_eq!((&*review.title, review.files.len()), ("Add a thing", 1));
    assert_eq!(review.session, Some(s.id));
    assert_eq!(
        review.proof, None,
        "nothing to show without a Done when list"
    );
    w.as_agent();
    users_only(c.comment_pr(PR.into(), "split it".into()).await);
    users_only(c.merge_pr(PR.into()).await);
    w.as_user();
    let said = c.comment_pr(PR.into(), "split it".into()).await.unwrap();
    assert!(said.contains("author"), "{said}");

    // The step the supervisor offers for the conflict.
    let seq = s.flag().expect("flagged").0;
    let take = async |seq| c.take_step(s.id, seq, StepAction::Leave).await;
    w.as_agent();
    users_only(take(seq).await);
    w.as_user();
    refused(take(seq + 50).await, "has moved on since");
    let said = take(seq).await.unwrap();
    assert!(said.contains("left session"), "{said}");

    assert!(!w.dir.join("home/merged").exists(), "merged too early");
    tokio::spawn(crate::watch_prs(w.registry.clone()));
    let said = c.merge_pr(PR.into()).await.unwrap();
    assert_eq!(said, "merged PR #5");
    let ran = std::fs::read_to_string(w.dir.join("home/merged")).unwrap();
    assert_eq!(ran.trim(), format!("pr merge {PR} --merge"));
    s.kill();
}

async fn docs(w: &World, repo: &Path) {
    let (c, _pushes) = w.client();
    let new = |title: &str| NewDoc {
        cwd: repo.into(),
        title: title.into(),
        kind: DocKind::Plan,
        global: false,
        body: "First line\n".into(),
    };
    refused(c.write_doc(new(" ")).await, "title");
    let written = c.write_doc(new("The plan")).await.unwrap();
    let listed = c.docs().await.unwrap().0;
    assert_eq!(listed.len(), 1);
    let key = listed[0].key.clone();
    assert_eq!(c.docs_listing().await.unwrap().docs.len(), 1);
    refused(c.session_docs(NOBODY).await, "no session 9999");
    let read = c.read_doc(written.id.to_string()).await.unwrap();
    assert!(read.text.as_deref().unwrap().contains("First line"));
    refused(c.read_doc("77".into()).await, "77");
    let edited = c
        .edit_doc(written.id, read.hash.unwrap(), "Second line\n".into())
        .await
        .unwrap();
    refused(c.edit_doc(77, String::new(), "x".into()).await, "77");

    let open = c.open_doc(key.clone()).await.unwrap();
    assert_eq!(open.hash, edited.hash);
    refused(
        c.open_doc("../secret.md".into()).await,
        "no doc ../secret.md",
    );
    let base = open.hash.unwrap();
    let save =
        async |base: &str, body: &str| c.save_doc(key.clone(), base.into(), body.into()).await;
    let (saved, conflict) = save(&base, "Third line\n").await.unwrap();
    assert!(!conflict);
    assert!(
        save(&base, "Lost\n").await.unwrap().1,
        "written over an edit"
    );

    let (versions, _) = c.doc_history(key.clone(), None).await.unwrap();
    let oldest = versions.last().unwrap().version.clone();
    let (_, text) = c
        .doc_history(key.clone(), Some(oldest.clone()))
        .await
        .unwrap();
    assert!(text.unwrap().contains("line"));
    refused(
        c.doc_history(key.clone(), Some("nope".into())).await,
        "nope isn't a version",
    );
    let now = saved.hash.unwrap();
    let restore = async |version: &str| {
        c.restore_doc(key.clone(), now.clone(), version.into())
            .await
    };
    refused(restore("nope").await, "nope isn't a version");

    let (said, _) = c
        .comment_doc(key.clone(), Some("line".into()), "which?".into())
        .await
        .unwrap();
    assert_eq!(said.len(), 1);
    refused(
        c.comment_doc(key.clone(), None, " ".into()).await,
        "needs some text",
    );
    assert_eq!(c.doc_comments(key.clone()).await.unwrap().len(), 1);
    refused(c.doc_comments("gone.md".into()).await, "no doc gone.md");
    let resolve = async |n| c.resolve_comment(key.clone(), n).await;
    refused(resolve(77).await, "77");
    resolve(said[0].id).await.unwrap();

    // The user's alone, however the doc came to be.
    w.as_agent();
    users_only(save(&now, "x").await);
    users_only(restore(&oldest).await);
    users_only(c.delete_doc(key.clone(), now.clone()).await);
    users_only(c.undelete_doc("x".into()).await);
    users_only(c.docs_seen(1).await);
    users_only(c.docs_root(Some(w.dir.join("elsewhere"))).await);
    w.as_user();
    let (restored, conflict) = restore(&oldest).await.unwrap();
    assert!(!conflict);
    c.docs_seen(crate::session::now_ms() / 1000).await.unwrap();

    let deleted = c.delete_doc(key.clone(), now).await.unwrap();
    assert!(deleted.is_err(), "deleted over an edit");
    let deleted = c.delete_doc(key.clone(), restored.hash.unwrap()).await;
    let token = deleted.unwrap().expect("deleted");
    refused(c.open_doc(key.clone()).await, "no doc");
    assert_eq!(c.deleted_docs().await.unwrap()[0].token, token);
    refused(c.undelete_doc("nope".into()).await, "isn't a deleted doc");
    assert_eq!(c.undelete_doc(token).await.unwrap().key, key);

    let root = w.dir.join("home/notes");
    std::fs::create_dir_all(&root).unwrap();
    let set = c.docs_root(Some(root.clone())).await.unwrap();
    assert_eq!(Path::new(&set), root);

    // A plan is saved for a session's agent only.
    let draft = json!({"t": "save_plan", "path": "/p/plan.md", "cwd": repo, "body": "# Draft"});
    refused(w.raw(draft.clone()).await, "only a session's agent");
    let s = w.start("planner", repo, "sleep 60").await;
    w.as_caller(Some("claude"), Some(s.clone()));
    let said = w.raw(draft).await.unwrap()["text"].to_string();
    assert!(said.contains("saved this plan as doc"), "{said}");
    w.as_user();
    s.kill();
}

async fn files(w: &World, repo: &Path) {
    let (c, _pushes) = w.client();
    let s = w.start("files", repo, "sleep 60").await;
    std::fs::write(repo.join("new.txt"), "fresh\n").unwrap();
    let (listed, _) = c.session_files(s.id, Vec::new()).await.unwrap();
    assert!(listed.iter().any(|f| f.path == "new.txt"), "{listed:?}");
    refused(c.session_files(NOBODY, Vec::new()).await, "no session 9999");
    let (_, text) = c.read_session_file(s.id, "new.txt").await.unwrap();
    assert_eq!(text, "fresh\n");
    refused(
        c.read_session_file(s.id, "../v.sock").await,
        "not a plain path",
    );

    let show = |what: &Path| {
        vec![valkyrie_proto::NewPicture {
            what: what.display().to_string(),
            label: String::new(),
        }]
    };
    std::fs::write(repo.join("flow.html"), "<p>one").unwrap();
    let shown = c.show_pictures(s.id, show(&repo.join("flow.html"))).await;
    let id = shown.unwrap()[0].id;
    refused(
        c.show_pictures(s.id, show(&repo.join("new.txt"))).await,
        "isn't a png",
    );
    assert_eq!(c.pictures(s.id).await.unwrap().len(), 1);
    refused(c.pictures(NOBODY).await, "no session 9999");
    assert!(c.picture_file(s.id, id).await.unwrap().exists());
    refused(c.picture_file(s.id, 77).await, "no picture 77");
    assert_eq!(c.read_picture(s.id, id).await.unwrap(), b"<p>one");
    refused(c.read_picture(s.id, 77).await, "no picture 77");
    s.kill();
}

async fn chats(w: &World, repo: &Path) {
    let (c, _pushes) = w.client();
    let mut settings = c.chat_settings(None).await.unwrap();
    assert!(settings.folder.starts_with(&w.dir), "{settings:?}");
    settings.idle_minutes = 90;
    w.as_agent();
    users_only(c.chat_settings(Some(settings.clone())).await);
    w.as_user();
    let kept = c.chat_settings(Some(settings.clone())).await.unwrap();
    assert_eq!(kept.idle_minutes, 90);
    settings.agent = "bash".into();
    refused(c.chat_settings(Some(settings)).await, "bash");

    refused(
        c.start_chat("--help".into(), None, SIZE).await,
        "can't start with '-'",
    );
    let info = c
        .start_chat("plan a trip".into(), None, SIZE)
        .await
        .unwrap();
    let chat = w.registry.get(info.id).unwrap();
    assert!(chat.is_chat());
    let said = |kind: &str, text: &str| {
        json!({"type": kind, "message": {"content": [{"type": "text", "text": text}]}}).to_string()
    };
    let transcript = w.dir.join("chat.jsonl");
    let lines = [said("user", "plan a trip"), said("assistant", "To where?")];
    std::fs::write(&transcript, lines.join("\n")).unwrap();
    chat.set_chat_path(transcript);

    let to = |cwd: &Path| ChatMoveTo {
        cwd: cwd.into(),
        agent: "claude".into(),
        model: String::new(),
        profile: None,
        summary: "- a trip".into(),
        transcript: false,
        size: SIZE,
    };
    w.as_agent();
    users_only(c.draft_move(chat.id).await);
    users_only(c.move_chat(chat.id, to(repo)).await);
    w.as_user();
    let (summary, fallback) = c.draft_move(chat.id).await.unwrap();
    assert_eq!((&*summary, fallback), ("a summary", None));
    refused(
        c.move_chat(chat.id, to(&w.dir.join("gone"))).await,
        "no folder",
    );
    let moved = c.move_chat(chat.id, to(repo)).await.unwrap();
    assert_eq!(moved.origin.unwrap().session, chat.id);
    c.kill(moved.id).await.unwrap();
    chat.kill();
}

/// Two sessions that ended before the daemon started: one at work, one a chat.
async fn past(w: &World, _: &Path) {
    let (c, _pushes) = w.client();
    let sessions = w.dir.join("state/sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let now = crate::session::now_ms();
    let home = w.dir.join("home");
    let log = |n: u64, chat: bool| {
        let key = format!("{}-{n}", (now - 60_000) * 1_000_000);
        let mut start = json!({"k": "start", "t": now - 60_000, "off": 0, "agent": "claude",
            "command": ["claude", "fix the kite"], "cwd": home, "name": "kites"});
        if chat {
            start["chat"] = true.into();
        }
        let lines = [
            start,
            json!({"k": "conversation", "t": now - 59_000, "off": 0, "id": format!("conv-{n}")}),
            json!({"k": "hook", "t": now - 50_000, "off": 0, "agent": "claude", "ignored": false,
                "payload": {"cwd": home, "hook_event_name": "UserPromptSubmit",
                    "prompt": "fix the kite"}}),
            json!({"k": "exit", "t": now - 30_000, "off": 0, "code": 0}),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(sessions.join(format!("{key}.events.jsonl")), text).unwrap();
        key
    };
    let (work, chat) = (log(900, false), log(901, true));
    let listed = c.history().await.unwrap();
    assert!(listed.iter().any(|p| p.entry.key == work), "{listed:?}");
    let found = c.search("kite".into(), None, None, None).await.unwrap();
    assert!(found.total >= 1, "{found:?}");
    c.digest(None, DigestGroup::Repo).await.unwrap();

    c.past_chat(&chat).await.unwrap();
    refused(c.past_chat(&work).await, "wasn't a chat");
    refused(c.past_chat("../x").await, "is not a past chat");
    let back = c.resume(&work, SIZE).await.unwrap();
    assert_eq!(back.command[..3], ["claude", "--resume", "conv-900"]);
    refused(c.resume("1-1", SIZE).await, "no past session 1-1");
    c.kill(back.id).await.unwrap();
}

async fn jobs(w: &World, _: &Path) {
    let (c, _pushes) = w.client();
    let put = || JobAction::Put {
        job: Box::new(Job {
            name: "backup".into(),
            cron: "0 7 * * *".into(),
            folder: w.dir.join("home"),
            profile: None,
            push: Default::default(),
            timeout_secs: None,
            paused: false,
            quiet: false,
            reports: None,
            run: JobRun::Command {
                argv: vec!["false".into()],
                env: JobEnv::Inherit,
            },
        }),
        replace: false,
    };
    w.as_agent();
    users_only(c.jobs(put()).await);
    w.as_user();
    let Reply::Jobs { jobs, .. } = c.jobs(put()).await.unwrap() else {
        panic!("not jobs");
    };
    assert_eq!(jobs[0].job.name, "backup");
    // It fails, and its report says so until it's read.
    let run = JobAction::Run {
        name: "backup".into(),
        retry: false,
    };
    c.jobs(run).await.unwrap();
    let reports = || w.registry.host.reports.subscribe().borrow().clone();
    until(|| !reports().is_empty()).await;
    let report = reports()[0].clone();
    assert!(!report.ok && !report.read);
    c.mark_report_read(report.id).await.unwrap();
    assert!(reports()[0].read);
    refused(c.mark_report_read(77).await, "no report 77");
}

async fn supervisor(w: &World, repo: &Path) {
    let (c, _pushes) = w.client();
    w.as_agent();
    users_only(c.supervise(Some(false)).await);
    users_only(c.supervisor_session(repo.into(), SIZE, Vec::new()).await);
    w.as_user();
    let start = async || c.supervisor_session(repo.into(), SIZE, Vec::new()).await;
    c.supervise(Some(false)).await.unwrap();
    assert!(!c.supervisor_log().await.unwrap().1);
    refused(start().await, "the supervisor is off");
    c.supervise(Some(true)).await.unwrap();
    assert!(c.supervisor_log().await.unwrap().1);
    let info = start().await.unwrap();
    assert_eq!(start().await.unwrap().id, info.id, "one at a time");
    // It can't type into a plain shell an agent opened (#694).
    w.as_agent();
    let opened = w.start("opened", repo, "cat").await;
    assert!(opened.driven() && !opened.runs_agent());
    w.as_caller(Some("claude"), w.registry.get(info.id).ok());
    let (orchestrator, _pushes) = w.client();
    refused(
        orchestrator.type_keys(opened.id, b"hi\r".to_vec()).await,
        "not an agent session",
    );
    opened.kill();
    w.as_user();
    c.kill(info.id).await.unwrap();

    refused(
        c.review_verdict(true, "read it all".into()).await,
        "only a reviewer Valkyrie started",
    );
    // A daemon that has a reviewer at work: session 1, its first.
    let dir = w.dir.join("reviewing");
    let state = dir.join("state");
    valkyrie_proto::ensure_private_dir(&state).unwrap();
    let now = crate::session::now_ms();
    let track = json!({"item": 1, "project": repo, "branch": "fix/pr", "head": "h1", "patch": "",
        "state": {"running": {"session": 1, "started_ms": now}}, "since_ms": now, "green_ms": now,
        "rounds": 0, "found": null, "late": false, "boot": BOOT, "checkout": null});
    let book = json!({"prs": {PR: track}, "done": []});
    let file = crate::restore::per_daemon(&state, &dir.join("v.sock"), "piece-reviews");
    std::fs::write(file, book.to_string()).unwrap();
    let there = World {
        registry: registry_in(&dir).0,
        dir,
        asked: w.asked.clone(),
    };
    let reviewer = there.start("reviewer", repo, "sleep 60").await;
    there.as_caller(Some("claude"), Some(reviewer.clone()));
    let (c, _pushes) = there.client();
    let verdict = async |text: &str| c.review_verdict(true, text.into()).await;
    refused(verdict(" ").await, "say what you checked");
    let said = verdict("read it all").await.unwrap();
    assert!(said.contains("stop here"), "{said}");
    refused(verdict("again").await, "you aren't reviewing");
    reviewer.kill();
    w.as_user();
}

/// A binary that can't take over is refused. One that can is handed the daemon,
/// which here is only asked for: this process would be replaced.
async fn upgrade(w: &World, _: &Path) {
    let dir = w.dir.join("upgrading");
    std::fs::create_dir_all(&dir).unwrap();
    let (registry, mut upgrades) = registry_in(&dir);
    let there = World {
        registry,
        dir: dir.clone(),
        asked: w.asked.clone(),
    };
    let (c, _pushes, serving) = there.client_served();
    let new = dir.join("valk");
    refused(c.upgrade("valk".into()).await, "is not an absolute path");
    script(&new, "echo 0");
    refused(c.upgrade(new.clone()).await, "speaks handoff format");
    script(
        &new,
        &format!("cat > /dev/null; echo {}", crate::HANDOFF_VERSION),
    );
    let answer = tokio::spawn(async move { c.upgrade(new).await });
    let request = upgrades.recv().await.unwrap();
    assert_eq!(request.exe, dir.join("valk"));
    serving.abort();
    answer.await.unwrap().unwrap();
}
