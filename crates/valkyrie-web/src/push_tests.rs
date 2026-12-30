//! Pushes over a push service of the test's own: what it's sent, and what each
//! answer does to the subscription.

use crate::auth::Subscription;
use crate::bridge_tests::{Daemon, hello, until};
use crate::notify::{self, Note};
use crate::push::{self, Outcome, Sender, Urgency};
use crate::tests::test_app;
use crate::{App, auth, resend};
use axum::http::{HeaderMap, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::elliptic_curve::sec1::ToSec1Point;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(crate) type Posts = Arc<Mutex<Vec<(String, HeaderMap, Vec<u8>)>>>;

/// Whether Apple takes `topic`: base64 for URLs, at most 32 characters, and of a
/// length base64 can have (it refused `job-1`: no text of 5 is any).
fn takes_topic(topic: &str) -> bool {
    topic.len() <= 32
        && topic.len() % 4 != 1
        && topic
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A push service: `/<status>/...` is answered with that status, unless the
/// topic is one Apple refuses. `/503,201/...` gives one answer after another, the
/// last from then on, and `?<when>` is its `Retry-After`.
pub(crate) async fn service() -> (SocketAddr, Posts) {
    service_after(0).await
}

/// One that hangs up on the first `lost` connections, as a network that isn't
/// back yet.
async fn service_after(lost: usize) -> (SocketAddr, Posts) {
    let posts = Posts::default();
    let kept = posts.clone();
    let take = move |uri: axum::http::Uri, headers: HeaderMap, body: axum::body::Bytes| async move {
        let path = uri.path().to_owned();
        let mut said = HeaderMap::new();
        if !takes_topic(headers["topic"].to_str().unwrap()) {
            return (StatusCode::BAD_REQUEST, said, "BadWebPushTopic");
        }
        if let Some(when) = uri.query() {
            said.insert("retry-after", when.parse().unwrap());
        }
        let mut kept = kept.lock().unwrap();
        let before = kept.iter().filter(|(p, ..)| *p == path).count();
        let answers: Vec<&str> = path.split('/').nth(1).unwrap().split(',').collect();
        let status = answers[before.min(answers.len() - 1)].parse().unwrap();
        kept.push((path, headers, body.to_vec()));
        (StatusCode::from_u16(status).unwrap(), said, "said why")
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let routes = axum::Router::new().fallback(take);
    tokio::spawn(async move {
        for _ in 0..lost {
            drop(listener.accept().await);
        }
        axum::serve(listener, routes).await
    });
    (at, posts)
}

fn sender() -> Sender {
    let mut sender = Sender::new(&push::new_secret().unwrap()).unwrap();
    sender.plain_http = true;
    sender
}

/// A browser's subscription at `endpoint`, with keys a message can be sealed to.
fn subscription(endpoint: String) -> Subscription {
    let secret = p256::SecretKey::from_slice(&push::new_secret().unwrap()).unwrap();
    Subscription {
        device: String::new(),
        endpoint,
        p256dh: URL_SAFE_NO_PAD.encode(secret.public_key().to_sec1_point(false)),
        auth: URL_SAFE_NO_PAD.encode([7; 16]),
    }
}

async fn post(sender: &Sender, endpoint: String) -> anyhow::Result<Outcome> {
    post_tagged(sender, endpoint, "s7").await
}

async fn post_tagged(sender: &Sender, endpoint: String, tag: &str) -> anyhow::Result<Outcome> {
    let sub = subscription(endpoint);
    let ttl = Duration::from_secs(60);
    sender
        .send(&sub, b"the secret plan", tag, Urgency::High, ttl)
        .await
}

#[tokio::test]
async fn a_push_is_sealed_signed_and_marked_urgent() {
    let (at, posts) = service().await;
    let sender = sender();
    let sent = post(&sender, format!("http://{at}/201/abc")).await.unwrap();
    assert_eq!(sent, Outcome::Sent);
    let posts = posts.lock().unwrap();
    let (path, headers, body) = &posts[0];
    assert_eq!(path, "/201/abc");
    for (name, value) in [
        ("ttl", "60"),
        ("urgency", "high"),
        ("content-encoding", "aes128gcm"),
    ] {
        assert_eq!(headers[name], value, "{name}");
    }
    let signed = headers["authorization"].to_str().unwrap();
    assert!(signed.starts_with("vapid t="), "{signed}");
    assert!(signed.ends_with(&format!("k={}", sender.public)));
    assert!(
        !body.windows(6).any(|w| w == b"secret"),
        "sent in the clear"
    );
}

/// Apple refused `job-1` and every push about decisions for a month (#613).
#[tokio::test]
async fn every_tag_is_sent_as_a_topic_the_push_service_takes() {
    let (at, posts) = service().await;
    let sender = sender();
    let tags = [
        "s7",
        "s1000",
        "job-1",
        "decisions",
        "report-42",
        "disk@box",
        "s3@box.tail1234.ts.net:7900",
        "chat-1798160711000000000-12@a-rather-long-machine-name",
        "caf\u{e9}@box",
    ];
    for tag in tags {
        let sent = post_tagged(&sender, format!("http://{at}/201/x"), tag).await;
        assert_eq!(sent.map_err(|e| format!("{tag}: {e:#}")), Ok(Outcome::Sent));
    }
    let topics = || -> Vec<String> {
        let posts = posts.lock().unwrap();
        let topic = |h: &HeaderMap| h["topic"].to_str().unwrap().to_owned();
        posts.iter().map(|(_, h, _)| topic(h)).collect()
    };
    let distinct: std::collections::HashSet<_> = topics().into_iter().collect();
    assert_eq!(
        distinct.len(),
        tags.len(),
        "one tag replaced another's push"
    );
    // The same tag again replaces the first.
    let again = post(&sender, format!("http://{at}/201/x")).await;
    assert_eq!(again.unwrap(), Outcome::Sent);
    assert_eq!(topics().last(), topics().first());
}

#[tokio::test]
async fn each_answer_of_the_push_service_has_its_outcome() {
    let (at, _) = service().await;
    let sender = sender();
    for (status, want) in [
        (200, Outcome::Sent),
        (404, Outcome::Gone),
        (410, Outcome::Gone),
    ] {
        let got = post(&sender, format!("http://{at}/{status}/x")).await;
        assert_eq!(got.unwrap(), want, "{status}");
    }
    let err = post(&sender, format!("http://{at}/500/x"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("said why"), "{err:#}");
}

/// The endpoint's address is the subscription's secret.
#[tokio::test]
async fn an_unreachable_service_is_an_error_that_doesnt_name_the_endpoint() {
    let sender = sender();
    // Port 1 on this machine: nothing listens there.
    let err = post(&sender, "https://127.0.0.1:1/subscription-secret".into())
        .await
        .unwrap_err();
    assert!(
        !format!("{err:#}").contains("subscription-secret"),
        "{err:#}"
    );
}

#[tokio::test]
async fn a_push_goes_over_tls_or_not_at_all() {
    let mut sender = sender();
    sender.plain_http = false;
    let (at, posts) = service().await;
    let err = post(&sender, format!("http://{at}/201/x"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("isn't https"));
    assert!(posts.lock().unwrap().is_empty());
}

fn note() -> Note {
    Note {
        title: "Valkyrie".into(),
        body: "hello".into(),
        session: None,
        seq: 0,
        tag: "test".into(),
        badge: 0,
        urgency: Urgency::Normal,
        from_screen: false,
        clear: Vec::new(),
        url: None,
    }
}

/// `app` with pushes on, and a device subscribed at each of `endpoints`.
pub(crate) fn subscribed(app: &mut App, endpoints: &[String]) -> Vec<auth::Device> {
    app.push = Some(sender());
    endpoints
        .iter()
        .enumerate()
        .map(|(i, endpoint)| {
            let code = app.store.new_code().unwrap();
            let token = app.store.pair(&code, &format!("phone {i}")).unwrap();
            let device = app.store.check(&token).unwrap();
            app.store
                .subscribe(&device, subscription(endpoint.clone()))
                .unwrap();
            device
        })
        .collect()
}

#[tokio::test]
async fn one_dead_subscription_is_forgotten_and_stops_no_other() {
    let (at, _) = service().await;
    let mut app = test_app("pushdead");
    let endpoints = ["410/gone", "500/broken", "201/fine"].map(|e| format!("http://{at}/{e}"));
    let devices = subscribed(&mut app, &endpoints);
    let d = notify::send(&app, &note(), None).await;
    assert_eq!((d.subscribed, d.sent, d.errors.len()), (3, 1, 1), "{d:?}");
    let left: Vec<_> = app
        .store
        .subscriptions()
        .into_iter()
        .map(|s| s.endpoint)
        .collect();
    assert_eq!(left, endpoints[1..], "only the one that's gone");
    // Asked for one device, only that one hears.
    let d = notify::send(&app, &note(), Some(devices[2].id())).await;
    assert_eq!((d.subscribed, d.sent), (1, 1));
}

/// `notify::run` end to end: the daemon's notice reaches the phone, and its being
/// a development one lasts only as long as it does.
#[tokio::test]
async fn a_daemons_notice_reaches_the_phone() {
    let (at, posts) = service().await;
    let mut app = test_app("pushrun");
    subscribed(&mut app, &[format!("http://{at}/201/phone")]);
    let app = Arc::new(app);
    let notice = valkyrie_proto::ServerMsg::Notice {
        text: "backup done".into(),
        sound: None,
        disk: false,
    };
    let daemon = Daemon::start(&app, vec![notice], |m| {
        (m["t"] == "hello").then(|| hello(valkyrie_proto::PROTOCOL, true))
    });
    let _run = tokio::spawn(notify::run(app.clone()));
    until(|| posts.lock().unwrap().len() == 1).await;
    assert!(app.check(auth::DEV_TOKEN).is_some());
    // Watching doesn't count as someone who saw it.
    assert_eq!(daemon.got("watch_notices")[0]["shows"], false);
    drop(daemon);
    until(|| app.check(auth::DEV_TOKEN).is_none()).await;
}

/// A laptop that wakes without a network lost what it pushed then (#709).
#[tokio::test]
async fn a_push_that_cant_reach_the_service_is_sent_again() {
    let (at, posts) = service_after(2).await;
    let mut app = test_app("pushagain");
    subscribed(&mut app, &[format!("http://{at}/201/phone")]);
    let app = Arc::new(app);
    let notice = valkyrie_proto::ServerMsg::Notice {
        text: "backup done".into(),
        sound: None,
        disk: false,
    };
    let _daemon = Daemon::start(&app, vec![notice], |_| None);
    let _run = tokio::spawn(notify::run(app.clone()));
    until(|| posts.lock().unwrap().len() == 1).await;
}

fn tagged(tag: &str, clear: &[&str]) -> Note {
    Note {
        tag: tag.into(),
        clear: clear.iter().map(|t| (*t).to_owned()).collect(),
        ..note()
    }
}

/// `app` with a phone whose push service is there after `lost` connections.
async fn phone_after(name: &str, lost: usize) -> (Arc<App>, Posts) {
    let (at, posts) = service_after(lost).await;
    let mut app = test_app(name);
    subscribed(&mut app, &[format!("http://{at}/201/phone")]);
    (Arc::new(app), posts)
}

/// The tags still waiting to be sent again, each with what it closes.
fn waiting(app: &App) -> Vec<(String, Vec<String>)> {
    let notes = app.resend.lock().unwrap().notes();
    notes.into_iter().map(|n| (n.tag, n.clear)).collect()
}

/// Longer than every wait before a push is given up.
async fn all_tries() {
    tokio::time::sleep(Duration::from_millis(600)).await;
}

#[tokio::test]
async fn a_push_sent_again_never_lands_on_a_newer_one() {
    let (app, posts) = phone_after("pushnewer", 1).await;
    let d = resend::push(&app, &tagged("s7", &[])).await;
    assert_eq!((d.sent, d.errors.len()), (0, 1));
    assert_eq!(waiting(&app).len(), 1);
    // The session asks something else, and that one arrives.
    assert_eq!(resend::push(&app, &tagged("s7", &[])).await.sent, 1);
    assert_eq!(waiting(&app), []);
    all_tries().await;
    assert_eq!(posts.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_push_dealt_with_since_isnt_sent_again() {
    let (app, posts) = phone_after("pushdealt", 3).await;
    for tag in ["s1", "s2", "s3"] {
        resend::push(&app, &tagged(tag, &["s4"])).await;
    }
    // Answered at the desk, with nothing else to push, or with.
    app.resend.lock().unwrap().dealt_with(&["s1".into()]);
    assert_eq!(resend::push(&app, &tagged("s4", &["s2"])).await.sent, 1);
    // What's left no longer closes the one just shown.
    assert_eq!(waiting(&app), [("s3".to_owned(), vec![])]);
    until(|| posts.lock().unwrap().len() == 2).await;
    all_tries().await;
    assert_eq!(posts.lock().unwrap().len(), 2, "s4 and s3, once each");
    assert_eq!(waiting(&app), []);
}

#[tokio::test]
async fn a_push_isnt_sent_again_to_a_device_unpaired_since() {
    let (app, posts) = phone_after("pushunpaired", 1).await;
    resend::push(&app, &note()).await;
    app.store.revoke("phone 0").unwrap();
    until(|| waiting(&app).is_empty()).await;
    assert!(posts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_push_is_given_up_after_its_last_try() {
    // The first try and three more, all lost.
    let (app, posts) = phone_after("pushgiveup", 4).await;
    resend::push(&app, &note()).await;
    until(|| waiting(&app).is_empty()).await;
    all_tries().await;
    assert!(posts.lock().unwrap().is_empty());
}

/// A push service that's busy or down for a moment lost the push for good (#717).
#[tokio::test]
async fn a_push_turned_away_for_now_is_sent_again() {
    for status in [429, 500, 503] {
        let (at, posts) = service().await;
        let mut app = test_app(&format!("pushbusy{status}"));
        subscribed(&mut app, &[format!("http://{at}/{status},201/phone")]);
        let app = Arc::new(app);
        let d = resend::push(&app, &note()).await;
        assert_eq!((d.sent, d.errors.len()), (0, 1), "{status}");
        assert_eq!(waiting(&app).len(), 1, "{status}: nothing waits");
        until(|| waiting(&app).is_empty()).await;
        assert_eq!(posts.lock().unwrap().len(), 2, "{status}");
    }
}

#[tokio::test]
async fn a_push_waits_as_long_as_its_service_asks() {
    let (at, posts) = service().await;
    let mut app = test_app("pushretryafter");
    // One asks for a second, one for nothing, one for longer than a push is worth.
    let endpoints = ["429,201/slow?1", "503,201/quick", "503,201/never?999999999"]
        .map(|e| format!("http://{at}/{e}"));
    subscribed(&mut app, &endpoints);
    let app = Arc::new(app);
    let began = std::time::Instant::now();
    resend::push(&app, &note()).await;
    let count = |of: &str| {
        let posts = posts.lock().unwrap();
        posts.iter().filter(|(p, ..)| p.ends_with(of)).count()
    };
    until(|| count("quick") == 2).await;
    until(|| count("slow") == 2).await;
    assert!(
        began.elapsed() >= Duration::from_secs(1),
        "sooner than it asked"
    );
    until(|| waiting(&app).is_empty()).await;
    assert_eq!(count("never"), 1);
}

/// However many tries it took, that's one push lost; one that arrived is none.
#[tokio::test]
async fn a_push_turned_away_every_time_counts_once_for_settings() {
    let (at, posts) = service().await;
    let mut app = test_app("pushbusycount");
    let endpoints = ["503/down", "503,201/blip"].map(|e| format!("http://{at}/{e}"));
    subscribed(&mut app, &endpoints);
    let web_dir = app.pastes.parent().unwrap().to_owned();
    let app = Arc::new(app);
    for _ in 0..2 {
        resend::push(&app, &note()).await;
        until(|| waiting(&app).is_empty()).await;
    }
    let shown = || valkyrie_proto::push::refusals(&web_dir, notify::now_ms());
    until(|| !shown().is_empty()).await;
    let counts: Vec<_> = shown().into_iter().map(|r| (r.device, r.count)).collect();
    assert_eq!(counts, [("phone 0".to_owned(), 2)]);
    assert_eq!(posts.lock().unwrap().len(), 8 + 3, "four tries each time");
}

/// It refused this push itself, so another try would only be refused again.
#[tokio::test]
async fn a_refused_push_isnt_sent_again() {
    let (at, posts) = service().await;
    let mut app = test_app("pushnotagain");
    subscribed(&mut app, &[format!("http://{at}/400/x")]);
    let app = Arc::new(app);
    resend::push(&app, &note()).await;
    assert_eq!(waiting(&app), []);
    assert_eq!(posts.lock().unwrap().len(), 1);
}

/// Apple refused 120 pushes over weeks while every test push arrived, and only
/// the log said so (#613, #622).
#[tokio::test]
async fn pushes_a_service_keeps_refusing_are_written_down_for_settings() {
    let (at, _) = service().await;
    let mut app = test_app("pushrefused");
    let endpoints = ["400/refused", "201/fine"].map(|e| format!("http://{at}/{e}"));
    let devices = subscribed(&mut app, &endpoints);
    let web_dir = app.pastes.parent().unwrap().to_owned();
    let now = notify::now_ms();
    let shown = || valkyrie_proto::push::refusals(&web_dir, now);
    notify::send(&app, &note(), None).await;
    assert_eq!(shown(), [], "one may be a blip");
    notify::send(&app, &note(), None).await;
    let refused = shown();
    assert_eq!(refused.len(), 1, "only the refused device: {refused:?}");
    let r = &refused[0];
    assert_eq!((r.device.as_str(), r.count), ("phone 0", 2));
    assert_eq!(r.why, "400 Bad Request: said why");
    assert!(now <= r.since_ms && r.since_ms <= r.last_ms, "{r:?}");
    // One that arrives doesn't hide them: Apple took the tests all along.
    let works = subscription(format!("http://{at}/201/works"));
    app.store.subscribe(&devices[0], works.clone()).unwrap();
    let d = notify::send(&app, &note(), Some(devices[0].id())).await;
    assert_eq!((d.sent, d.errors.len()), (1, 1));
    assert_eq!(shown()[0].count, 3);
    // Turned off on that device, there's nothing left to lose.
    app.store.unsubscribe(&endpoints[0]).unwrap();
    assert_eq!(shown().len(), 1, "still subscribed at its other endpoint");
    app.store.unsubscribe(&works.endpoint).unwrap();
    assert_eq!(shown(), []);
}

#[tokio::test]
async fn an_unpaired_devices_refusals_go_with_it() {
    let (at, _) = service().await;
    let mut app = test_app("pushrevoked");
    subscribed(&mut app, &[format!("http://{at}/400/x")]);
    let web_dir = app.pastes.parent().unwrap().to_owned();
    for _ in 0..2 {
        notify::send(&app, &note(), None).await;
    }
    let shown = || valkyrie_proto::push::refusals(&web_dir, notify::now_ms());
    assert_eq!(shown().len(), 1);
    app.store.revoke("phone 0").unwrap();
    assert_eq!(shown(), []);
}

/// Not reaching the service (this machine is offline) is no refusal of its.
#[tokio::test]
async fn an_unreachable_service_refused_nothing() {
    let mut app = test_app("pushoffline");
    subscribed(&mut app, &["https://127.0.0.1:1/x".into()]);
    let web_dir = app.pastes.parent().unwrap().to_owned();
    for _ in 0..2 {
        let d = notify::send(&app, &note(), None).await;
        assert_eq!(d.errors.len(), 1);
    }
    assert_eq!(
        valkyrie_proto::push::refusals(&web_dir, notify::now_ms()),
        []
    );
}

#[test]
fn a_refusal_reads_as_one_short_line() {
    let why = |body: &str| push::Refused::new(StatusCode::BAD_REQUEST, body).why;
    assert_eq!(
        why(r#"{"reason":"BadWebPushTopic"}"#),
        "400 Bad Request: BadWebPushTopic"
    );
    assert_eq!(why("\n said\twhy\nmore"), "400 Bad Request: said why");
    assert_eq!(why("<html>\n<p>no"), "400 Bad Request");
    assert_eq!(why(""), "400 Bad Request");
    assert!(why(&"x".repeat(5000)).chars().count() < 200);
}
