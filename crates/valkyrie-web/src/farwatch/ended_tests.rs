//! How following a host ends, as the TUI is told.

use super::*;
use crate::bridge_tests::{Daemon, hello};
use crate::hostproxy::{CLOSE_NOT_YOURS, Refused};
use crate::tests::{far_with_tokens, serve_host};
use std::sync::Mutex;

/// Follows `box` once at whatever `far` says; how it ended, and what it said.
async fn once(far: Locate, link: &str) -> (HostSaid, Vec<HostSaid>) {
    let source = Arc::new(Source {
        token: Box::new(|_| unreachable!("given the link")),
        far,
    });
    let said = Mutex::new(Vec::new());
    let say = |s| said.lock().unwrap().push(s);
    let end = follow_once("box", link, &source, &say);
    let end = tokio::time::timeout(Duration::from_secs(5), end).await;
    (end.expect("ends in time"), said.into_inner().unwrap())
}

#[tokio::test]
async fn a_host_that_isnt_yours_is_away_and_never_called() {
    let refuse: Locate = Box::new(|_| {
        Err(Refused {
            code: CLOSE_NOT_YOURS,
            why: "owned by another login".into(),
        })
    });
    let away = HostSaid::Away("owned by another login".into());
    assert_eq!(once(refuse, "link").await, (away, vec![]));
}

#[tokio::test]
async fn a_newer_host_is_outdated_and_never_linked() {
    let (far, _, link) = far_with_tokens("endednew");
    let _daemon = Daemon::start(&far, Vec::new(), |m| {
        (m["t"] == "hello").then(|| hello(PROTOCOL + 1, false))
    });
    let at = serve_host(far.clone()).await;
    let (end, said) = once(Box::new(move |_| Ok(at)), &link).await;
    assert_eq!((end, said), (HostSaid::Outdated(PROTOCOL + 1), vec![]));
}

/// Its daemon stops: the link was up, and then it's away.
#[tokio::test]
async fn a_host_whose_daemon_stops_went_away() {
    let (far, _, link) = far_with_tokens("endedgone");
    let daemon = Daemon::start(&far, Vec::new(), |_| None);
    let at = serve_host(far.clone()).await;
    tokio::spawn(async move {
        while daemon.got("watch_queue").is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // Its answer goes first.
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(daemon);
    });
    let (end, said) = once(Box::new(move |_| Ok(at)), &link).await;
    assert_eq!(end, HostSaid::Away("box went away".into()));
    assert_eq!(said, [HostSaid::Linked]);
}

#[tokio::test]
async fn a_lookup_that_dies_or_a_host_that_isnt_one_is_away() {
    let dies: Locate = Box::new(|_| panic!("lookup died (this test means it to)"));
    let away = HostSaid::Away("the lookup failed".into());
    assert_eq!(once(dies, "link").await, (away, vec![]));
    // It takes the call and hangs up, as the gate does. The link stays out of it.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    tokio::spawn(async move { while listener.accept().await.is_ok() {} });
    let away = HostSaid::Away("box didn't answer on the tailnet".into());
    assert_eq!(
        once(Box::new(move |_| Ok(at)), "s3cret").await,
        (away, vec![])
    );
}
