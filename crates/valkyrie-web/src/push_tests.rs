//! Pushes over a push service of the test's own: what it's sent, and what each
//! answer does to the subscription.

use crate::auth::Subscription;
use crate::bridge_tests::{Daemon, hello, until};
use crate::notify::{self, Note};
use crate::push::{self, Outcome, Sender, Urgency};
use crate::tests::test_app;
use crate::{App, auth};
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
/// topic is one Apple refuses.
pub(crate) async fn service() -> (SocketAddr, Posts) {
    let posts = Posts::default();
    let kept = posts.clone();
    let take = move |uri: axum::http::Uri, headers: HeaderMap, body: axum::body::Bytes| async move {
        let path = uri.path().to_owned();
        let status: u16 = path.split('/').nth(1).unwrap().parse().unwrap();
        if !takes_topic(headers["topic"].to_str().unwrap()) {
            return (StatusCode::BAD_REQUEST, "BadWebPushTopic");
        }
        kept.lock().unwrap().push((path, headers, body.to_vec()));
        (StatusCode::from_u16(status).unwrap(), "said why")
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let routes = axum::Router::new().fallback(take);
    tokio::spawn(async move { axum::serve(listener, routes).await });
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
