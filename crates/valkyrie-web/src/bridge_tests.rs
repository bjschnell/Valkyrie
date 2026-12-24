//! A browser's `/ws` to the daemon: what goes through, what stays here, and how
//! it ends. Also the daemon stand-in the other tests share.

use crate::tests::{browser, next_frame, proxy_app, serve, test_app};
use crate::{App, hostproxy};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use valkyrie_proto::codec::{read_frame, write_frame};
use valkyrie_proto::{Reply, ServerMsg};

/// A daemon on an app's socket that keeps every message it got, whole. It and
/// its connections go when this does.
pub(crate) struct Daemon {
    pub seen: Arc<Mutex<Vec<Value>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Daemon {
    /// Answers with `reply`, or as a quiet daemon where that gives nothing, and
    /// sends `pushes` to whoever watches the queue.
    pub(crate) fn start(
        app: &App,
        pushes: Vec<ServerMsg>,
        reply: impl Fn(&Value) -> Option<Reply> + Send + Sync + 'static,
    ) -> Daemon {
        let _ = std::fs::remove_file(&app.socket);
        let listener = tokio::net::UnixListener::bind(&app.socket).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (log, reply) = (seen.clone(), Arc::new(reply));
        let task = tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                let (log, reply, pushes) = (log.clone(), reply.clone(), pushes.clone());
                connections.spawn(async move {
                    let (mut rd, mut wr) = tokio::io::split(stream);
                    while let Ok(Some(msg)) = read_frame::<_, Value>(&mut rd).await {
                        log.lock().unwrap().push(msg.clone());
                        let ok = ServerMsg::Ok {
                            req: msg["req"].as_u64().unwrap_or(0),
                            reply: reply(&msg).unwrap_or_else(|| quiet(&msg)),
                        };
                        if write_frame(&mut wr, &ok).await.is_err() {
                            return;
                        }
                        if msg["t"] == "watch_queue" {
                            for push in &pushes {
                                let _ = write_frame(&mut wr, push).await;
                            }
                        }
                    }
                });
            }
        });
        Daemon { seen, task }
    }

    /// The messages of type `t` it got.
    pub(crate) fn got(&self, t: &str) -> Vec<Value> {
        let seen = self.seen.lock().unwrap();
        seen.iter().filter(|m| m["t"] == t).cloned().collect()
    }
}

pub(crate) fn hello(protocol: u32, dev: bool) -> Reply {
    Reply::Hello {
        protocol,
        generation: 0,
        boot: 1,
        dev,
        exe: Some("/home/someone/bin/valk".into()),
        binary: None,
        version: Some("test".into()),
    }
}

fn quiet(msg: &Value) -> Reply {
    match msg["t"].as_str() {
        Some("hello") => hello(valkyrie_proto::PROTOCOL, false),
        Some("presence") => Reply::Presence { last_ms: 0 },
        Some("list") => Reply::Sessions {
            sessions: Vec::new(),
            layouts: Default::default(),
        },
        _ => Reply::Done,
    }
}

/// Waits until `done`, failing the test after five seconds.
#[track_caller]
pub(crate) fn until(done: impl Fn() -> bool) -> impl Future<Output = ()> {
    let from = std::panic::Location::caller();
    async move {
        for _ in 0..500 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never happened: {from}");
    }
}

/// An app with a paired phone, and the phone's `/ws` subprotocols.
fn paired(name: &str) -> (Arc<App>, String) {
    let (app, token) = proxy_app(name, Box::new(|_| unreachable!("no hosts in this test")));
    (Arc::new(app), format!("valk.v1, bearer.{token}"))
}

#[tokio::test]
async fn a_browser_never_gets_a_forbidden_message_to_the_daemon() {
    let (app, protocols) = paired("bridgedeny");
    let daemon = Daemon::start(&app, Vec::new(), |_| None);
    let addr = serve(app).await;
    let mut ws = browser(addr, "/ws", &protocols).await;
    for msg in [
        json!({"t": "upgrade", "req": 1}),
        json!({"t": "take_item", "req": 2, "id": 3}),
        json!({"t": "no_such_message", "req": 4}),
    ] {
        ws.send(msg.to_string().into()).await.unwrap();
        let reply: Value = serde_json::from_str(&next_frame(&mut ws).await.unwrap()).unwrap();
        assert_eq!(reply["t"], "err", "{msg}");
        assert_eq!(reply["req"], msg["req"]);
        assert_eq!(reply["message"], "not allowed from the web app");
    }
    // What isn't JSON is dropped, and the connection carries on.
    ws.send("{oops".into()).await.unwrap();
    ws.send(json!({"t": "list", "req": 5}).to_string().into())
        .await
        .unwrap();
    let reply: Value = serde_json::from_str(&next_frame(&mut ws).await.unwrap()).unwrap();
    assert_eq!((&reply["t"], &reply["req"]), (&json!("ok"), &json!(5)));
    let seen = daemon.seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "{seen:?}");
}

#[tokio::test]
async fn hello_cant_claim_a_build_and_hides_the_daemons_path() {
    let (app, protocols) = paired("bridgehello");
    let daemon = Daemon::start(&app, Vec::new(), |_| None);
    let addr = serve(app).await;
    let mut ws = browser(addr, "/ws", &protocols).await;
    let claim = json!({"t": "hello", "req": 1, "client": {"kind": "tui", "pid": 1, "protocol": 1}});
    ws.send(claim.to_string().into()).await.unwrap();
    let text = next_frame(&mut ws).await.unwrap();
    assert!(!text.contains("someone"), "{text}");
    let reply: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(reply["reply"]["app_protocol"], valkyrie_proto::PROTOCOL);
    assert_eq!(daemon.got("hello"), [json!({"t": "hello", "req": 1})]);
}

#[tokio::test]
async fn an_app_counts_as_on_screen_until_it_says_not_or_goes() {
    let (app, protocols) = paired("bridgevisible");
    let daemon = Daemon::start(&app, Vec::new(), |_| None);
    let shown = app.clone();
    let addr = serve(app).await;
    let visible = |on: bool| json!({"t": "visible", "visible": on}).to_string();
    let mut one = browser(addr, "/ws", &protocols).await;
    let mut two = browser(addr, "/ws", &protocols).await;
    // Said twice, counted once.
    one.send(visible(true).into()).await.unwrap();
    one.send(visible(true).into()).await.unwrap();
    until(|| shown.visible()).await;
    two.send(visible(true).into()).await.unwrap();
    until(|| shown.visible.load(std::sync::atomic::Ordering::Relaxed) == 2).await;
    one.send(visible(false).into()).await.unwrap();
    until(|| shown.visible.load(std::sync::atomic::Ordering::Relaxed) == 1).await;
    // A closed tab says nothing first.
    two.close(None).await.unwrap();
    until(|| !shown.visible()).await;
    assert!(daemon.got("visible").is_empty());
}

#[tokio::test]
async fn chats_answer_apart_from_the_daemons_frames() {
    let (app, protocols) = paired("bridgechat");
    let _daemon = Daemon::start(&app, Vec::new(), |_| None);
    let addr = serve(app).await;
    let mut ws = browser(addr, "/ws", &protocols).await;
    // The daemon has no such session or past chat, and each answer says so.
    for (ask, t, field, value) in [
        (json!({"t": "chat", "session": 7}), "chat", "gone", 7),
        (
            json!({"t": "chat", "session": null, "past": "17-3"}),
            "chat",
            "missing",
            0,
        ),
        (
            json!({"t": "follow_board", "sessions": [9]}),
            "board_chat",
            "gone",
            9,
        ),
    ] {
        ws.send(ask.to_string().into()).await.unwrap();
        let said: Value = serde_json::from_str(&next_frame(&mut ws).await.unwrap()).unwrap();
        assert_eq!(said["t"], t, "{said}");
        assert_eq!(said[field], true, "{said}");
        assert_eq!(said["session"], value, "{said}");
    }
}

#[tokio::test]
async fn the_browser_is_closed_when_the_daemon_goes() {
    let (app, protocols) = paired("bridgegone");
    let daemon = Daemon::start(&app, Vec::new(), |_| None);
    let addr = serve(app).await;
    let mut ws = browser(addr, "/ws", &protocols).await;
    ws.send(json!({"t": "list", "req": 1}).to_string().into())
        .await
        .unwrap();
    next_frame(&mut ws).await.unwrap();
    drop(daemon);
    assert!(next_frame(&mut ws).await.is_err(), "a close");
    // With none running, the next try ends too instead of hanging.
    let mut ws = browser(addr, "/ws", &protocols).await;
    let end = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("ends in time");
    assert!(!matches!(end, Some(Ok(m)) if m.is_text()));
}

#[tokio::test]
async fn an_unpaired_browser_is_told_4401_before_the_daemon_is_asked() {
    let app = Arc::new(test_app("bridgeunpaired"));
    let daemon = Daemon::start(&app, Vec::new(), |_| None);
    let addr = serve(app).await;
    for protocols in [
        "valk.v1",
        "valk.v1, bearer.nonsense",
        "valk.v1, bearer.dev-token",
    ] {
        let mut ws = browser(addr, "/ws", protocols).await;
        assert_eq!(next_frame(&mut ws).await, Err(4401), "{protocols}");
    }
    assert!(daemon.seen.lock().unwrap().is_empty());
}

/// A host that's off, and one that drops the pipe midway, both end in 4502.
#[tokio::test]
async fn a_far_host_that_isnt_there_closes_with_its_own_code() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    // It takes the call and hangs up before any handshake.
    tokio::spawn(async move { while listener.accept().await.is_ok() {} });
    let (app, token) = proxy_app("bridgefaroff", Box::new(move |_| Ok(at)));
    let addr = serve(app).await;
    let protocols = format!("valk.v1, bearer.{token}, host.far");
    let mut ws = browser(addr, "/hosts/box/ws", &protocols).await;
    assert_eq!(next_frame(&mut ws).await, Err(hostproxy::CLOSE_UNREACHABLE));
}

/// A far host that says hello, then drops the line without a word.
async fn drops_the_line() -> std::net::SocketAddr {
    use axum::extract::ws::WebSocketUpgrade;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let ws = |ws: WebSocketUpgrade| async move {
        ws.protocols([crate::SUBPROTOCOL])
            .on_upgrade(|mut ws| async move {
                let _ = ws.recv().await;
            })
    };
    let routes = axum::Router::new().route("/ws", axum::routing::get(ws));
    tokio::spawn(async move { axum::serve(listener, routes).await });
    at
}

/// The app is told which host it lost, not left with a dead connection; and the
/// two that follow a host on their own see the same line go.
#[tokio::test]
async fn a_far_host_lost_midway_is_said_to_be() {
    let at = drops_the_line().await;
    let (app, token) = proxy_app("bridgelost", Box::new(move |_| Ok(at)));
    let app = Arc::new(app);
    let addr = serve(app.clone()).await;
    let protocols = format!("valk.v1, bearer.{token}, host.far");
    let mut ws = browser(addr, "/hosts/box/ws", &protocols).await;
    ws.send("{}".into()).await.unwrap();
    assert_eq!(next_frame(&mut ws).await, Err(hostproxy::CLOSE_UNREACHABLE));

    let far = hostproxy::connect(at, Some("link")).await.unwrap();
    let (client, _pushes, closed) = crate::relay::over_ws(far);
    let hello = client.hello_as(valkyrie_proto::ClientBuild::this("web"));
    let hello = tokio::time::timeout(Duration::from_secs(5), hello).await;
    assert!(hello.expect("ends in time").is_err());
    assert_eq!(closed.await.unwrap(), None, "no code to go by");
}

/// Finding the host can fail outright: that's a host not reached, not a
/// connection that hangs.
#[tokio::test]
async fn a_lookup_that_dies_reads_as_unreachable() {
    let dies: hostproxy::Locate = Box::new(|_| panic!("lookup died (this test means it to)"));
    let (app, token) = proxy_app("bridgedies", dies);
    let addr = serve(app).await;
    let auth = format!("Authorization: Bearer {token}\r\n");
    let got = crate::tests::post_json(addr, "/hosts/box/api/pair", &auth, "{}").await;
    assert_eq!(got, (502, "the lookup failed".into()));
    let protocols = format!("valk.v1, bearer.{token}, host.far");
    let mut ws = browser(addr, "/hosts/box/ws", &protocols).await;
    assert_eq!(next_frame(&mut ws).await, Err(hostproxy::CLOSE_UNREACHABLE));
}
