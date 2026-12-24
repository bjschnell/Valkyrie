//! Which hosts are followed, and what ends it.

use super::*;
use crate::bridge_tests::{Daemon, hello, until};
use crate::tests::{far_with_tokens, serve_host, test_app};
use valkyrie_proto::Reply;

/// A home whose every host is at `at`, following what `listed` names.
fn home(name: &str, at: std::net::SocketAddr) -> crate::App {
    let mut home = test_app(name);
    home.far = Box::new(move |_| Ok(at));
    home
}

fn relaying(app: &Arc<App>, listed: Option<&'static [&'static str]>) -> Follower {
    let run = run_over(app.clone(), move || {
        listed.map(|l| l.iter().map(|n| n.to_string()).collect())
    });
    Follower(tokio::spawn(run))
}

#[tokio::test]
async fn a_link_kept_later_is_followed_at_once_and_forgotten_once_revoked() {
    let (far, _, link) = far_with_tokens("relaywakefar");
    let daemon = Daemon::start(&far, Vec::new(), |_| None);
    let home = Arc::new(home("relaywake", serve_host(far.clone()).await));
    let _relay = relaying(&home, Some(&["box", "den"]));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(daemon.got("watch_queue").is_empty());

    home.store.set_watch_token("box", Some(&link)).unwrap();
    wake(&home);
    until(|| daemon.got("watch_queue").len() == 1).await;

    // A link the far host never gave: dropped here, the good one kept.
    home.store.set_watch_token("den", Some("revoked")).unwrap();
    wake(&home);
    until(|| !home.store.watch_tokens().contains_key("den")).await;
    assert!(home.store.watch_tokens().contains_key("box"));
}

/// A host taken off `hosts` loses its link; a list that can't be read (a typo in
/// settings.toml) loses nothing.
#[tokio::test]
async fn only_a_readable_list_without_the_host_drops_its_link() {
    let (far, _, link) = far_with_tokens("relaylistfar");
    let daemon = Daemon::start(&far, Vec::new(), |_| None);
    let home = Arc::new(home("relaylist", serve_host(far.clone()).await));
    home.store.set_watch_token("box", Some(&link)).unwrap();
    let unreadable = relaying(&home, None);
    until(|| daemon.got("watch_queue").len() == 1).await;
    assert!(home.store.watch_tokens().contains_key("box"));
    drop(unreadable);
    let _relay = relaying(&home, Some(&["den"]));
    until(|| home.store.watch_tokens().is_empty()).await;
}

#[tokio::test]
async fn a_host_on_another_protocol_isnt_followed() {
    let (far, _, link) = far_with_tokens("relayoldfar");
    let theirs = valkyrie_proto::PROTOCOL + 1;
    let daemon = Daemon::start(&far, Vec::new(), move |m| {
        (m["t"] == "hello").then(|| hello(theirs, false))
    });
    let home = Arc::new(home("relayold", serve_host(far.clone()).await));
    let (out, _notes) = mpsc::unbounded_channel();
    let end = follow_once(&home, "box", &link, &mut Watch::default(), &out).await;
    assert!(matches!(end, End::Outdated(p) if p == theirs), "{end:?}");
    assert!(daemon.got("watch_queue").is_empty());
}

#[tokio::test]
async fn a_host_that_cant_be_reached_is_lost_not_refused() {
    let mut unlisted = test_app("relaylost");
    unlisted.far = Box::new(|_| {
        Err(hostproxy::Refused {
            code: hostproxy::CLOSE_UNREACHABLE,
            why: "it's asleep".into(),
        })
    });
    let (out, _notes) = mpsc::unbounded_channel();
    let end = follow_once(
        &Arc::new(unlisted),
        "box",
        "link",
        &mut Watch::default(),
        &out,
    )
    .await;
    assert!(
        matches!(&end, End::Lost(e) if e.to_string() == "it's asleep"),
        "{end:?}"
    );
}

/// Your last keypress at home holds a far push back; a home daemon that can't
/// say never does, and is asked again once it's back.
#[tokio::test]
async fn home_says_when_you_last_typed_if_it_can() {
    let app = test_app("relaypresence");
    let mut kept = None;
    assert_eq!(home_presence(&app, &mut kept).await, 0);
    let typed =
        |m: &serde_json::Value| (m["t"] == "presence").then_some(Reply::Presence { last_ms: 42 });
    let daemon = Daemon::start(&app, Vec::new(), typed);
    assert_eq!(home_presence(&app, &mut kept).await, 42);
    drop(daemon);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(home_presence(&app, &mut kept).await, 0);
    let _daemon = Daemon::start(&app, Vec::new(), typed);
    assert_eq!(home_presence(&app, &mut kept).await, 42);
}

/// All the way: a far daemon's notice, over its link, to the phone's push service.
#[tokio::test]
async fn a_far_notice_reaches_the_phone_by_way_of_home() {
    let (far, _, link) = far_with_tokens("relaypushfar");
    let notice = valkyrie_proto::ServerMsg::Notice {
        text: "backup done".into(),
        sound: None,
        disk: false,
    };
    let _daemon = Daemon::start(&far, vec![notice], |_| None);
    let (service, posts) = crate::push_tests::service().await;
    let mut home = home("relaypush", serve_host(far.clone()).await);
    crate::push_tests::subscribed(&mut home, &[format!("http://{service}/201/phone")]);
    home.store.set_watch_token("box", Some(&link)).unwrap();
    let _relay = relaying(&Arc::new(home), Some(&["box"]));
    until(|| posts.lock().unwrap().len() == 1).await;
}
