//! Follows the user's other machines for the TUI (ADR-0026 §4-5, backlog
//! #532), read-only, over the watch links home already holds in `watch.json`
//! (`auth::Scope::Watch`). `relay` follows the same links to push to the phone;
//! this hands every push on as it came, for a list to show.
//!
//! The far host is what keeps it read-only: it lets a watch link send nothing
//! but its hello, the queue and notice streams and `Presence`
//! (`watch_allowed`). Nothing here changes a host; acting on one is
//! `valk --remote`'s.
//!
//! The tokens are read from `watch.json` and used for the handshake. They're
//! never written, logged or handed to the caller, and forgetting a refused one
//! stays the relay's.

use crate::hostproxy::{self, Locate};
use crate::relay::over_ws;
use anyhow::anyhow;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_tungstenite::tungstenite;
use valkyrie_proto::{ClientBuild, HostNews, HostSaid, PROTOCOL};

/// Waits between tries at a host that isn't there. Someone is looking at the
/// list, so they're shorter than the relay's.
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(60);
/// How often `watch.json` is looked at again for a link that's missing or was
/// refused: turning pushes on in the web app puts one there.
const RELINK: Duration = Duration::from_secs(5);
/// How often a quiet link is checked, and how long the host gets to answer: a
/// machine that went to sleep closes nothing, and its rows would look live.
const ALIVE_EVERY: Duration = Duration::from_secs(20);
const ALIVE_WAIT: Duration = Duration::from_secs(10);

/// A host's watch token, by its name.
type Token = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Where a host's link and address come from.
struct Source {
    token: Token,
    far: Locate,
}

/// Follows each entry of `hosts` until the receiver is dropped. Call it on a
/// tokio runtime. The first news of a host is how its link went.
pub fn follow_hosts(entries: Vec<String>) -> UnboundedReceiver<HostNews> {
    follow_from(
        entries,
        Arc::new(Source {
            token: Box::new(|name| crate::store().ok()?.watch_tokens().remove(name)),
            far: hostproxy::locate_live(),
        }),
    )
}

fn follow_from(entries: Vec<String>, source: Arc<Source>) -> UnboundedReceiver<HostNews> {
    let (out, news) = unbounded_channel();
    for entry in entries {
        let (out, source) = (out.clone(), source.clone());
        tokio::spawn(async move {
            tokio::select! {
                () = out.closed() => {}
                () = follow(&entry, &source, &out) => {}
            }
        });
    }
    news
}

/// Follows one host for good, reconnecting after it goes away.
async fn follow(entry: &str, source: &Arc<Source>, out: &UnboundedSender<HostNews>) {
    let name = entry.split(':').next().unwrap_or(entry);
    let say = |said| {
        let _ = out.send(HostNews {
            entry: entry.to_owned(),
            said,
        });
    };
    let mut wait = RETRY_FIRST;
    // The link the host refused: not tried again until it's another one.
    let mut refused: Option<String> = None;
    let mut unlinked = false;
    loop {
        let Some(token) = (source.token)(name) else {
            if !std::mem::replace(&mut unlinked, true) {
                say(HostSaid::NotLinked);
            }
            tokio::time::sleep(RELINK).await;
            continue;
        };
        unlinked = false;
        if refused.as_ref() == Some(&token) {
            tokio::time::sleep(RELINK).await;
            continue;
        }
        let began = std::time::Instant::now();
        let end = follow_once(name, &token, source, &say).await;
        if began.elapsed() > RETRY_MAX {
            wait = RETRY_FIRST;
        }
        match end {
            HostSaid::Refused => {
                say(HostSaid::Refused);
                refused = Some(token);
                continue;
            }
            HostSaid::Outdated(theirs) => {
                say(HostSaid::Outdated(theirs));
                wait = RETRY_MAX;
            }
            end => say(end),
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(RETRY_MAX);
    }
}

/// Follows host `name` once, saying what it pushes, until the link ends: how it
/// ended.
async fn follow_once(
    name: &str,
    token: &str,
    source: &Arc<Source>,
    say: &impl Fn(HostSaid),
) -> HostSaid {
    let at = {
        // It runs `tailscale status`.
        let (source, name) = (source.clone(), name.to_owned());
        match tokio::task::spawn_blocking(move || (source.far)(&name)).await {
            Ok(Ok(at)) => at,
            Ok(Err(r)) => return HostSaid::Away(r.why),
            Err(_) => return HostSaid::Away("the lookup failed".into()),
        }
    };
    let far = match hostproxy::connect(at, Some(token)).await {
        Ok(far) => far,
        Err(e) => {
            tracing::debug!(host = name, "following it: {e:#}");
            return HostSaid::Away(match e.downcast_ref::<tungstenite::Error>() {
                Some(tungstenite::Error::Io(e))
                    if e.kind() == std::io::ErrorKind::ConnectionRefused =>
                {
                    format!(
                        "not listening on {}: turn on Other machines there",
                        at.port()
                    )
                }
                _ => format!("{name} didn't answer on the tailnet"),
            });
        }
    };
    let (client, mut pushes, mut closed) = over_ws(far);
    let run = async {
        let hello = tokio::time::timeout(ALIVE_WAIT, client.hello_as(ClientBuild::this("tui")));
        let info = hello.await.map_err(|_| anyhow!("no hello"))??;
        if info.protocol != PROTOCOL {
            return anyhow::Ok(HostSaid::Outdated(info.protocol));
        }
        tokio::time::timeout(ALIVE_WAIT, client.watch_queue())
            .await
            .map_err(|_| anyhow!("no answer"))??;
        say(HostSaid::Linked);
        let mut alive = tokio::time::interval(ALIVE_EVERY);
        alive.tick().await;
        loop {
            tokio::select! {
                msg = pushes.recv() => match msg {
                    Some(msg) => say(HostSaid::Push(Box::new(msg))),
                    None => return Err(anyhow!("closed")),
                },
                _ = alive.tick() => {
                    tokio::time::timeout(ALIVE_WAIT, client.presence())
                        .await
                        .map_err(|_| anyhow!("no answer"))??;
                }
            }
        }
    };
    let ended = tokio::select! {
        r = run => r,
        code = &mut closed => match code {
            Ok(Some(crate::CLOSE_UNPAIRED)) => return HostSaid::Refused,
            _ => return HostSaid::Away(format!("{name} went away")),
        },
    };
    match ended {
        Ok(end) => end,
        Err(e) => {
            tracing::debug!(host = name, "its link ended: {e:#}");
            // A refusal may land just after the request it failed.
            match tokio::time::timeout(Duration::from_millis(200), closed).await {
                Ok(Ok(Some(crate::CLOSE_UNPAIRED))) => HostSaid::Refused,
                _ => HostSaid::Away(format!("{name} went away")),
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::tests::{fake_daemon, serve_host, test_app};
    use std::sync::Mutex;
    use valkyrie_proto::ServerMsg;

    /// Whatever link `held` has, for a host at `at`.
    fn source(at: std::net::SocketAddr, held: &Arc<Mutex<Option<String>>>) -> Arc<Source> {
        let held = held.clone();
        Arc::new(Source {
            token: Box::new(move |name| {
                assert_eq!(name, "box");
                held.lock().unwrap().clone()
            }),
            far: Box::new(move |_| Ok(at)),
        })
    }

    async fn next(news: &mut UnboundedReceiver<HostNews>) -> HostSaid {
        let n = tokio::time::timeout(Duration::from_secs(5), news.recv())
            .await
            .expect("news in time")
            .unwrap();
        assert_eq!(n.entry, "box:7900", "named as `hosts` has it");
        n.said
    }

    fn watch_link(far: &crate::App) -> String {
        let full = far
            .store
            .pair(&far.store.new_code().unwrap(), "phone")
            .unwrap();
        let device = far.store.check(&full).unwrap();
        far.store.new_watch("home", &device).unwrap()
    }

    /// Over the real host listener and a real watch link: the far host's jobs
    /// come as they are, its other pushes too (#541), and its daemon was asked
    /// for nothing but the stream. Dropping the receiver ends the link.
    #[tokio::test]
    async fn a_far_hosts_jobs_come_over_its_watch_link() {
        let far = Arc::new(test_app("farjobs"));
        let push = |v: serde_json::Value| serde_json::from_value::<ServerMsg>(v).unwrap();
        let seen = fake_daemon(
            &far,
            vec![
                push(serde_json::json!({"t": "queue", "items": []})),
                push(serde_json::json!({"t": "jobs", "jobs": [{"job": {
                    "name": "mail", "cron": "@daily", "folder": "/h",
                    "run": {"kind": "command", "argv": ["true"]}}}]})),
            ],
        );
        let held = Arc::new(Mutex::new(Some(watch_link(&far))));
        let at = serve_host(far.clone()).await;
        let mut news = follow_from(vec!["box:7900".into()], source(at, &held));
        assert_eq!(next(&mut news).await, HostSaid::Linked);
        assert!(matches!(next(&mut news).await, HostSaid::Push(m)
            if matches!(*m, ServerMsg::Queue { .. })));
        match next(&mut news).await {
            HostSaid::Push(m) => match *m {
                ServerMsg::Jobs { jobs, .. } => assert_eq!(jobs[0].job.name, "mail"),
                m => panic!("{m:?}"),
            },
            said => panic!("{said:?}"),
        }
        assert_eq!(*seen.lock().unwrap(), ["hello", "watch_queue"]);
        assert_eq!(Arc::strong_count(&held), 2);
        drop(news);
        for _ in 0..100 {
            if Arc::strong_count(&held) == 1 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("still following");
    }

    /// No link, then a revoked one: each is said once, and a good one that
    /// turns up later is followed without asking again.
    #[tokio::test]
    async fn a_missing_or_refused_link_says_so_until_theres_a_good_one() {
        let far = Arc::new(test_app("farrefused"));
        let _seen = fake_daemon(&far, Vec::new());
        let good = watch_link(&far);
        let at = serve_host(far).await;
        let held = Arc::new(Mutex::new(None));
        let mut news = follow_from(vec!["box:7900".into()], source(at, &held));
        assert_eq!(next(&mut news).await, HostSaid::NotLinked);
        for (token, want) in [
            ("revoked".to_owned(), HostSaid::Refused),
            (good, HostSaid::Linked),
        ] {
            *held.lock().unwrap() = Some(token);
            let n = tokio::time::timeout(RELINK * 2, news.recv()).await;
            assert_eq!(n.expect("in time").unwrap().said, want);
        }
    }

    /// Nothing listening: said plainly, never with the token in it.
    #[tokio::test]
    async fn a_host_that_isnt_there_is_away() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = free.local_addr().unwrap();
        drop(free);
        let held = Arc::new(Mutex::new(Some("s3cret".to_owned())));
        let mut news = follow_from(vec!["box:7900".into()], source(at, &held));
        let HostSaid::Away(why) = next(&mut news).await else {
            panic!("not away")
        };
        assert!(why.contains("not listening on"), "{why}");
        assert!(!why.contains("s3cret"));
    }
}
