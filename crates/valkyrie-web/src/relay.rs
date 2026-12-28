//! Pushes from the user's other machines (ADR-0026 §5, backlog #456). A push
//! subscription belongs to one origin and its VAPID key, so only this server can
//! reach the phone. For each host in `hosts` that gave a watch link
//! (`auth::Scope::Watch`, kept in `watch.json`), this server follows that host's
//! `/ws` through its host listener, read-only, and pushes what needs you there
//! by `notify`'s rules (`Watch::take`), tagged with the host (`Note::on_host`):
//! waiting sessions, decisions, ready items and proposed jobs (#524), reports,
//! a disk running low (#542).
//!
//! It's a client of the far daemon, as a phone is, never the home daemon talking
//! to it: the home daemon never sees these frames, and the far host lets a watch
//! link send nothing but its hello, the queue and notice streams and `Presence`
//! (`watch_allowed`). Daemons don't drive each other.
//!
//! "Away" is home's rule (no keypress here, no app on screen) and the far
//! host's own: a keypress there within `notify`'s window holds its pushes back.

use crate::App;
use crate::hostproxy::{self, Far};
use crate::notify::{Note, Watch};
use crate::resend;
use anyhow::{Result, bail};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use valkyrie_proto::ClientBuild;
use valkyrie_proto::client::Client;
use valkyrie_proto::codec::{read_frame, write_frame};

/// How often the `hosts` list and the watch links are looked at again.
const RESCAN: Duration = Duration::from_secs(30);
/// How often pending items are checked, as `notify` does.
const TICK: Duration = Duration::from_secs(5);
/// Waits between tries at a host that went away: it may be asleep a while.
const RETRY_FIRST: Duration = Duration::from_secs(10);
const RETRY_MAX: Duration = Duration::from_secs(300);
/// A host that speaks another protocol is tried again this much later: until
/// one side is upgraded, its messages may not decode.
const RETRY_OUTDATED: Duration = Duration::from_secs(1800);

/// Follows every host with a watch link, for as long as the server runs.
pub(crate) async fn run(app: Arc<App>) {
    run_over(app, || {
        valkyrie_proto::setting(hostproxy::HOSTS).map(|v| {
            hostproxy::parse_hosts(&v)
                .into_iter()
                .map(|h| h.name)
                .collect()
        })
    })
    .await
}

/// `listed` reads the names in `hosts`; `None` when the list can't be read.
async fn run_over(app: Arc<App>, listed: impl Fn() -> Option<Vec<String>>) {
    let mut following: HashMap<String, (String, Follower)> = HashMap::new();
    loop {
        let listed = listed();
        let mut tokens = app.store.watch_tokens();
        // A host taken off the list is forgotten: its link too. A list that
        // can't be read forgets nothing.
        if let Some(listed) = &listed {
            for name in tokens
                .keys()
                .filter(|n| !listed.contains(n))
                .cloned()
                .collect::<Vec<_>>()
            {
                tracing::info!(host = name, "no longer listed: dropping its watch link");
                let _ = app.store.set_watch_token(&name, None);
                tokens.remove(&name);
            }
        }
        following.retain(|name, (token, _)| {
            let keep = tokens.get(name) == Some(token);
            if !keep {
                app.badge_forget(name);
            }
            keep
        });
        for (name, token) in tokens {
            following.entry(name.clone()).or_insert_with(|| {
                let task = tokio::spawn(follow(app.clone(), name, token.clone()));
                (token, Follower(task))
            });
        }
        tokio::select! {
            _ = tokio::time::sleep(RESCAN) => {}
            _ = app.relay_wake.notified() => {}
        }
    }
}

/// Follows a watch link kept just now without waiting for the next rescan.
pub(crate) fn wake(app: &App) {
    app.relay_wake.notify_one();
}

/// Stops its host's task when dropped.
struct Follower(tokio::task::JoinHandle<()>);

impl Drop for Follower {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How following a host ended.
#[derive(Debug)]
enum End {
    /// The far host no longer takes the link: revoked there.
    Refused,
    Outdated(u32),
    Lost(anyhow::Error),
}

/// Follows host `name` with `token` until its link is refused, reconnecting
/// after it goes away. One `Watch` lasts across reconnects, so nothing pushes
/// twice.
async fn follow(app: Arc<App>, name: String, token: String) {
    let (out, mut notes) = mpsc::unbounded_channel::<Note>();
    let sender = app.clone();
    let _sending = Follower(tokio::spawn(async move {
        while let Some(note) = notes.recv().await {
            let d = resend::push(&sender, &note).await;
            tracing::info!(
                tag = note.tag,
                sent = d.sent,
                of = d.subscribed,
                "relayed a push"
            );
        }
    }));
    let mut watch = Watch::default();
    let mut wait = RETRY_FIRST;
    loop {
        let began = std::time::Instant::now();
        let end = follow_once(&app, &name, &token, &mut watch, &out).await;
        app.badge_forget(&name);
        match end {
            End::Refused => {
                tracing::warn!(
                    host = name,
                    "{name} refused its watch link: turn pushes on again from Connections"
                );
                let _ = app.store.set_watch_token(&name, None);
                return;
            }
            End::Outdated(theirs) => {
                tracing::info!(
                    host = name,
                    theirs,
                    ours = valkyrie_proto::PROTOCOL,
                    "another protocol; not following it"
                );
                tokio::time::sleep(RETRY_OUTDATED).await;
                continue;
            }
            End::Lost(e) => tracing::debug!(host = name, "watch link: {e:#}"),
        }
        // A link that held a while starts its waits over.
        if began.elapsed() > RETRY_MAX {
            wait = RETRY_FIRST;
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(RETRY_MAX);
    }
}

/// Follows host `name` once, until the link ends, putting what's to push on
/// `out`, tagged with the host.
async fn follow_once(
    app: &Arc<App>,
    name: &str,
    token: &str,
    watch: &mut Watch,
    out: &mpsc::UnboundedSender<Note>,
) -> End {
    let relay = |note: Note, watch: &Watch| {
        let mut note = note.on_host(name);
        note.badge = app.badge_total(Some(name), watch.badge());
        let _ = out.send(note);
    };
    let at = match crate::far_host(app, name).await {
        Ok(at) => at,
        Err(r) => return End::Lost(anyhow::anyhow!(r.why)),
    };
    let far = match hostproxy::connect(at, Some(token)).await {
        Ok(far) => far,
        Err(e) => return End::Lost(e),
    };
    let (client, mut pushes, mut closed) = over_ws(far);
    let run = async {
        let info = client.hello_as(ClientBuild::this("web")).await?;
        if info.protocol != valkyrie_proto::PROTOCOL {
            return Ok(Some(info.protocol));
        }
        client.watch_queue().await?;
        // Relayed, never shown to anyone here: `valk notify` there doesn't count
        // this as someone who saw it.
        let _ = client.watch_notices(false).await;
        tracing::info!(host = name, "following its notices");
        let mut home: Option<Client> = None;
        let mut tick = tokio::time::interval(TICK);
        loop {
            tokio::select! {
                msg = pushes.recv() => match msg {
                    Some(msg) => {
                        for note in watch.take(&msg, app.visible(), now_ms()) {
                            relay(note, watch);
                        }
                        let closing: Vec<_> =
                            watch.closing().iter().map(|t| format!("{t}@{name}")).collect();
                        app.resend.lock().unwrap().dealt_with(&closing);
                        app.badge_total(Some(name), watch.badge());
                    }
                    None => bail!("{name} closed the link"),
                },
                _ = tick.tick() => {
                    if !watch.has_pending() {
                        continue;
                    }
                    let there = client.presence().await?;
                    let here = home_presence(app, &mut home).await;
                    for note in watch.due(now_ms(), there.max(here), app.visible()) {
                        relay(note, watch);
                    }
                }
            }
        }
    };
    let result: Result<Option<u32>> = tokio::select! {
        r = run => r,
        code = &mut closed => match code {
            Ok(Some(crate::CLOSE_UNPAIRED)) => return End::Refused,
            _ => Err(anyhow::anyhow!("{name} went away")),
        },
    };
    match result {
        Ok(Some(theirs)) => End::Outdated(theirs),
        Ok(None) => End::Lost(anyhow::anyhow!("ended")),
        // A refusal may land just before the reply that failed.
        Err(e) => match closed.try_recv() {
            Ok(Some(crate::CLOSE_UNPAIRED)) => End::Refused,
            _ => End::Lost(e),
        },
    }
}

/// When you last typed at home, on a connection kept for it; 0 if the daemon
/// can't say (which never holds a push back on home's account).
async fn home_presence(app: &App, home: &mut Option<Client>) -> u64 {
    if home.is_none()
        && let Ok((client, _)) = Client::connect(&app.socket).await
    {
        *home = Some(client);
    }
    let Some(client) = home else { return 0 };
    match client.presence().await {
        Ok(ms) => ms,
        Err(_) => {
            *home = None;
            0
        }
    }
}

/// A protocol `Client` over the far host's `/ws`: each text frame there is one
/// framed message here, both ways. The receiver says how it closed: the far
/// host's close code, if it sent one.
pub(crate) fn over_ws(
    far: Far,
) -> (
    Client,
    valkyrie_proto::client::Pushes,
    tokio::sync::oneshot::Receiver<Option<u16>>,
) {
    let (ours, theirs) = tokio::io::duplex(1 << 20);
    let (rd, wr) = tokio::io::split(ours);
    let (client, pushes) = Client::over(rd, wr, false);
    let (closed_tx, closed) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut from_client, mut to_client) = tokio::io::split(theirs);
        let (mut to_far, mut from_far) = far.split();
        let code = loop {
            tokio::select! {
                frame = read_frame::<_, serde_json::Value>(&mut from_client) => match frame {
                    Ok(Some(v)) => {
                        if to_far.send(Message::Text(v.to_string().into())).await.is_err() {
                            break None;
                        }
                    }
                    _ => {
                        let _ = to_far.send(Message::Close(None)).await;
                        break None;
                    }
                },
                msg = from_far.next() => match msg {
                    Some(Ok(Message::Text(t))) => {
                        let Ok(v) = serde_json::from_str::<serde_json::Value>(t.as_str()) else { continue };
                        if write_frame(&mut to_client, &v).await.is_err() {
                            break None;
                        }
                    }
                    Some(Ok(Message::Close(c))) => break c.map(|c| u16::from(c.code)),
                    Some(Ok(_)) => continue,
                    Some(Err(_)) | None => break None,
                },
            }
        };
        let _ = closed_tx.send(code);
    });
    (client, pushes, closed)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(all(test, unix))]
mod follow_tests;

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::tests::{fake_daemon, serve_host, test_app};
    use valkyrie_proto::{PushPolicy, RunReport, ServerMsg};

    fn report() -> RunReport {
        RunReport {
            id: 4,
            job: "mail".into(),
            job_name: None,
            session: 7,
            started: 0,
            cwd: "/".into(),
            agent: "claude".into(),
            ok: false,
            why: Some("asked a question".into()),
            message: "Which inbox?".into(),
            at_ms: 0,
            read: false,
            push: PushPolicy::Always,
            place: Default::default(),
            waiting: false,
        }
    }

    /// The far host's report and notice come out of the relay at once, tagged
    /// with the host and opening the Inbox; the far daemon got only the watch
    /// link's own requests.
    #[tokio::test]
    async fn a_far_hosts_report_and_notice_are_relayed_tagged() {
        let far = Arc::new(test_app("relayfar"));
        let seen = fake_daemon(
            &far,
            vec![
                // What's there when it connects is old news; what comes after isn't.
                ServerMsg::Reports { items: Vec::new() },
                ServerMsg::Reports {
                    items: vec![report()],
                },
                ServerMsg::Notice {
                    text: "backup done".into(),
                    sound: None,
                    disk: false,
                },
            ],
        );
        let full = far
            .store
            .pair(&far.store.new_code().unwrap(), "phone")
            .unwrap();
        let watch = far
            .store
            .new_watch("home", &far.store.check(&full).unwrap())
            .unwrap();
        let at = serve_host(far.clone()).await;
        let mut home = test_app("relayhome");
        home.far = Box::new(move |name| {
            assert_eq!(name, "box");
            Ok(at)
        });
        let home = Arc::new(home);
        let (out, mut notes) = mpsc::unbounded_channel();
        let following = {
            let home = home.clone();
            tokio::spawn(async move {
                let mut watch_state = Watch::default();
                follow_once(&home, "box", &watch, &mut watch_state, &out).await
            })
        };
        let mut next = async || {
            tokio::time::timeout(Duration::from_secs(5), notes.recv())
                .await
                .expect("a note in time")
                .unwrap()
        };
        let r = next().await;
        assert_eq!(r.title, "mail · asked a question · on box");
        assert_eq!(r.tag, "report-4@box");
        // Its own page on that host (#503).
        assert_eq!(r.url.as_deref(), Some("/#/report/4@box"));
        let n = next().await;
        assert_eq!(n.title, "Valkyrie · on box");
        assert_eq!(n.body, "backup done");
        assert!(
            n.tag.starts_with("notice-") && n.tag.ends_with("@box"),
            "{}",
            n.tag
        );
        following.abort();
        assert_eq!(
            seen.lock().unwrap()[..3],
            ["hello", "watch_queue", "watch_notices"]
        );
    }

    /// What an agent on a far host proposes (backlog #524): a job pushes at once,
    /// tagged and opening the Inbox; that and the far moves, decisions, ready
    /// and filed items count on the badge, and stop when the host is gone.
    #[tokio::test]
    async fn a_far_hosts_needs_you_is_relayed_and_counted() {
        let far = Arc::new(test_app("relayneeds"));
        let push = |v: serde_json::Value| serde_json::from_value::<ServerMsg>(v).unwrap();
        let _seen = fake_daemon(
            &far,
            vec![
                push(serde_json::json!({"t": "queue", "items": [], "moves": [{
                    "kind": "ship", "text": "ship #4", "what": "w",
                    "door": {"to": "item", "id": 4}, "from": ["k"], "last_ms": 0
                }]})),
                push(serde_json::json!({"t": "jobs", "jobs": []})),
                push(serde_json::json!({"t": "jobs", "jobs": [], "proposals": [{
                    "id": 3, "by": "claude", "session_name": "assistant", "made_ms": 0,
                    "job": {"name": "mail", "cron": "@daily", "folder": "/h",
                            "run": {"kind": "command", "argv": ["true"]}}
                }]})),
            ],
        );
        let full = far
            .store
            .pair(&far.store.new_code().unwrap(), "phone")
            .unwrap();
        let watch = far
            .store
            .new_watch("home", &far.store.check(&full).unwrap())
            .unwrap();
        let at = serve_host(far.clone()).await;
        let mut home = test_app("relayneedshome");
        home.far = Box::new(move |_| Ok(at));
        let home = Arc::new(home);
        let (out, mut notes) = mpsc::unbounded_channel();
        let following = {
            let home = home.clone();
            tokio::spawn(async move {
                follow_once(&home, "box", &watch, &mut Watch::default(), &out).await
            })
        };
        let n = tokio::time::timeout(Duration::from_secs(5), notes.recv())
            .await
            .expect("a note in time")
            .unwrap();
        assert_eq!(n.title, "A new job: mail, to approve · on box");
        assert_eq!(n.tag, "job-3@box");
        assert_eq!(n.url.as_deref(), Some("/"));
        // The job and the move, on top of home's own.
        assert_eq!(n.badge, 2);
        assert_eq!(home.badge_total(None, 1), 3);
        home.badge_forget("box");
        assert_eq!(home.badge_total(None, 1), 1);
        following.abort();
    }

    /// A far host's disk that starts running low (backlog #542) pushes once,
    /// tagged, though its daemon raises a toast as well, and counts on the badge.
    #[tokio::test]
    async fn a_far_hosts_low_disk_is_relayed_once_and_counted() {
        let far = Arc::new(test_app("relaydisk"));
        let _seen = fake_daemon(
            &far,
            vec![
                ServerMsg::Disk { low: Vec::new() },
                ServerMsg::Notice {
                    text: "Disk low: 1.0 GB free".into(),
                    sound: None,
                    disk: true,
                },
                ServerMsg::Disk {
                    low: vec![valkyrie_proto::LowDisk {
                        path: "/srv".into(),
                        free: 1_000_000_000,
                        total: 100_000_000_000,
                    }],
                },
                ServerMsg::Notice {
                    text: "backup done".into(),
                    sound: None,
                    disk: false,
                },
            ],
        );
        let full = far
            .store
            .pair(&far.store.new_code().unwrap(), "phone")
            .unwrap();
        let watch = far
            .store
            .new_watch("home", &far.store.check(&full).unwrap())
            .unwrap();
        let at = serve_host(far.clone()).await;
        let mut home = test_app("relaydiskhome");
        home.far = Box::new(move |_| Ok(at));
        let home = Arc::new(home);
        let (out, mut notes) = mpsc::unbounded_channel();
        let following = {
            let home = home.clone();
            tokio::spawn(async move {
                follow_once(&home, "box", &watch, &mut Watch::default(), &out).await
            })
        };
        let mut next = async || {
            tokio::time::timeout(Duration::from_secs(5), notes.recv())
                .await
                .expect("a note in time")
                .unwrap()
        };
        let n = next().await;
        assert_eq!(n.title, "Disk low · on box");
        assert_eq!(n.body, "1.0 GB free of 100.0 GB under /srv");
        assert_eq!(n.tag, "disk@box");
        assert_eq!(n.url.as_deref(), Some("/"));
        assert_eq!(n.badge, 1);
        // The toast went nowhere: the next push is the notice after it.
        assert_eq!(next().await.body, "backup done");
        assert_eq!(home.badge_total(None, 1), 2);
        following.abort();
    }

    /// A link the far host no longer takes (revoked there) ends as refused, so
    /// the relay forgets it rather than trying it forever.
    #[tokio::test]
    async fn a_revoked_watch_link_ends_refused() {
        let far = Arc::new(test_app("relayrevoked"));
        let _seen = fake_daemon(&far, Vec::new());
        let at = serve_host(far).await;
        let mut home = test_app("relayrevokedhome");
        home.far = Box::new(move |_| Ok(at));
        let home = Arc::new(home);
        let (out, _notes) = mpsc::unbounded_channel();
        let end = tokio::time::timeout(
            Duration::from_secs(5),
            follow_once(&home, "box", "revoked", &mut Watch::default(), &out),
        )
        .await
        .expect("ends in time");
        assert!(matches!(end, End::Refused), "{end:?}");
    }
}
