//! The daemon's web server page (backlog #321): `ClientMsg::WebServerConfig`
//! reads and writes `web_server`, `web_listen`, `web_url`, and the host
//! listener's `host_listen` and `host_port` (ADR-0026 §1) in `settings.toml`,
//! and says what the server is doing. The server itself is kept by `valk
//! daemon` (`autoweb` in the `valkyrie` crate), which reports here with
//! [`report`] as it starts, stands aside or finds the port taken.
//!
//! The server is the daemon's own child (ADR-0023), and only that child is the
//! web bridge, acting for the devices the user paired: [`server`] names it by
//! pid and start time, so neither another process reading `valk web` nor one
//! that got its pid later passes for it (backlog #322).

use crate::Registry;
use crate::context::Peer;
use anyhow::{Context, Result, bail};
use std::net::SocketAddr;
use std::sync::Mutex;
use valkyrie_proto::{HostListenState, Reply, WebRun, WebServerState};

/// The settings, and the environment variable that overrides `web_server`.
pub const ON: &str = "web_server";
pub const ON_ENV: &str = "VALK_WEB_SERVER";
pub const LISTEN: &str = "web_listen";
pub const URL: &str = "web_url";
/// The host listener for the user's other machines: off by
/// default, on `host_port` (7879) when on.
pub const HOST_ON: &str = "host_listen";
pub const HOST_PORT: &str = "host_port";

/// What the keeper last said: what it's doing, for which address and URL, and
/// the URL phones open by default.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub run: WebRun,
    pub listen: SocketAddr,
    pub url: Option<String>,
    pub default_url: Option<String>,
    /// A `valk daemon --web ADDR` server: on, where it was told, whatever
    /// `settings.toml` says.
    pub pinned: bool,
    /// The host listener as the keeper started it: on and its port, and the
    /// tailnet addresses it binds or why it doesn't.
    pub host: HostListenState,
}

static REPORTED: Mutex<Option<Report>> = Mutex::new(None);

/// The server the keeper runs now: its pid, and when that process started.
static SERVER: Mutex<Option<(i32, u64)>> = Mutex::new(None);

/// Held by a test that names the server, since they share `SERVER`.
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
pub(crate) static ONE_SERVER: Mutex<()> = Mutex::new(());

/// The keeper names the server it just started or adopted, or None once it's
/// gone. A pid whose start can't be read names nobody.
pub fn server(pid: Option<u32>) {
    let pinned = pid
        .and_then(|p| i32::try_from(p).ok())
        .and_then(|p| Some((p, crate::foreground::started(p)?)));
    *SERVER.lock().unwrap() = pinned;
}

/// Whether `pid`, which started at `started`, is the server this daemon runs.
pub(crate) fn is_server(pid: i32, started: Option<u64>) -> bool {
    started.is_some() && *SERVER.lock().unwrap() == Some((pid, started.unwrap_or_default()))
}

/// `is_server`, reading when `pid` started.
pub(crate) fn is_server_pid(pid: i32) -> bool {
    pid > 0 && is_server(pid, crate::foreground::started(pid))
}

/// Where the server's host listener bound, as the server last said, and the
/// pid that said it (backlog #489).
static BOUND: Mutex<Option<(i32, HostBound)>> = Mutex::new(None);

/// What the server says its host listener bound: the addresses it listens on,
/// or why none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostBound {
    pub addrs: Vec<String>,
    pub note: Option<String>,
}

/// What the server the keeper runs now last said about its host listener; None
/// until it says, and for anything an earlier server said.
pub fn host_bound() -> Option<HostBound> {
    let server = (*SERVER.lock().unwrap())?;
    BOUND
        .lock()
        .unwrap()
        .as_ref()
        .filter(|(pid, _)| *pid == server.0)
        .map(|(_, bound)| bound.clone())
}

/// `ClientMsg::WebHostBound` from `pid`: kept only from the server the keeper runs.
fn take_bound(pid: i32, bound: HostBound) -> Result<Reply> {
    if !is_server_pid(pid) {
        bail!("only the daemon's own web server says where its host listener listens");
    }
    *BOUND.lock().unwrap() = Some((pid, bound));
    Ok(Reply::Done)
}

/// The keeper says what the server is doing. None reported means this daemon
/// keeps no server (`--dev`, a socket of its own).
pub fn report(report: Report) {
    *REPORTED.lock().unwrap() = Some(report);
}

/// What the keeper last reported; None for a daemon that keeps no server.
pub fn reported() -> Option<Report> {
    REPORTED.lock().unwrap().clone()
}

/// The address `valk daemon --web ADDR` pinned the server to, if it did.
pub(crate) fn pinned() -> Option<SocketAddr> {
    let reported = REPORTED.lock().unwrap();
    reported.as_ref().filter(|r| r.pinned).map(|r| r.listen)
}

/// `web_listen` as the keeper reads it: the default when unset or not an
/// address with a port.
pub fn listen_now() -> SocketAddr {
    valkyrie_proto::setting(LISTEN)
        .as_deref()
        .and_then(valkyrie_proto::parse_web_listen)
        .unwrap_or(valkyrie_proto::WEB_LISTEN)
}

/// `web_url`, when one is set.
pub fn url_now() -> Option<String> {
    valkyrie_proto::setting(URL)
        .map(|u| u.trim().to_owned())
        .filter(|u| !u.is_empty())
}

/// `host_listen` and `host_port` as the keeper reads them: off unless the file
/// says `on` or `true`, and 7879 unless the port is a number.
pub fn host_now() -> (bool, u16) {
    let yes = |v: &str| matches!(v.trim().trim_matches('"'), "true" | "on");
    let on = valkyrie_proto::setting(HOST_ON).is_some_and(|v| yes(&v));
    let port = valkyrie_proto::setting(HOST_PORT)
        .and_then(|p| p.trim().parse::<u16>().ok())
        .filter(|&p| p != 0)
        .unwrap_or(valkyrie_proto::HOST_PORT);
    (on, port)
}

/// A `web_url` the file can keep and a phone can open: `http(s)://` and no
/// spaces, quotes or `#` (which starts a comment in `settings.toml`).
fn check_url(url: &str) -> Result<()> {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        bail!("the phone URL starts with https:// or http://");
    };
    if rest.is_empty()
        || url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '#'))
    {
        bail!("{url:?} isn't a URL a phone can open");
    }
    Ok(())
}

/// What the server is doing, from what's in the file now and what the keeper
/// last said.
fn state(reported: Option<Report>) -> WebServerState {
    if let Some(r) = reported.as_ref().filter(|r| r.pinned) {
        return WebServerState {
            on: true,
            listen: r.listen.to_string(),
            url: r.url.clone(),
            default_url: r
                .default_url
                .clone()
                .unwrap_or_else(|| format!("http://{}", r.listen)),
            run: r.run,
            host: HostListenState {
                note: Some("a server started with --web has none".into()),
                ..r.host.clone()
            },
            push_refused: Vec::new(),
        };
    }
    decide(
        valkyrie_proto::setting_on(ON_ENV, ON),
        listen_now(),
        url_now(),
        host_now(),
        reported,
    )
}

/// `state` once the file is read: a change the keeper hasn't acted on yet reads
/// as starting.
fn decide(
    on: bool,
    listen: SocketAddr,
    url: Option<String>,
    (host_on, host_port): (bool, u16),
    reported: Option<Report>,
) -> WebServerState {
    let run = match &reported {
        _ if !on => WebRun::Off,
        None => WebRun::Unmanaged,
        Some(r) if r.run == WebRun::Service => WebRun::Service,
        Some(r) if r.listen != listen || r.url != url => WebRun::Starting,
        Some(r) => r.run,
    };
    let host = host_state(host_on, host_port, run, reported.as_ref().map(|r| &r.host));
    let default_url = reported
        .and_then(|r| r.default_url)
        .unwrap_or_else(|| format!("http://{listen}"));
    WebServerState {
        on,
        listen: listen.to_string(),
        url,
        default_url,
        run,
        host,
        push_refused: Vec::new(),
    }
}

/// The host listener as the file asks for it (`on`, `port`), and where it
/// listens as the keeper last said, or why it doesn't.
fn host_state(
    on: bool,
    port: u16,
    run: WebRun,
    reported: Option<&HostListenState>,
) -> HostListenState {
    let off = |note: &str| HostListenState {
        on,
        port,
        addrs: Vec::new(),
        note: on.then(|| note.to_string()),
    };
    match run {
        _ if !on => off(""),
        WebRun::Unmanaged => off("this daemon keeps no web server (a --dev one never listens)"),
        WebRun::Off => off("the web server is off"),
        WebRun::Service | WebRun::Taken => off("the web server isn't running"),
        WebRun::Starting => off("starting"),
        WebRun::Running => match reported {
            Some(r) if r.on && r.port == port => HostListenState {
                on,
                port,
                ..r.clone()
            },
            _ => off("starting"),
        },
    }
}

/// The pushes that keep being refused, as the web server wrote them down under
/// this state folder.
fn push_refused(state_dir: &std::path::Path) -> Vec<valkyrie_proto::PushRefusals> {
    valkyrie_proto::push::refusals(&state_dir.join("web"), crate::session::now_ms())
}

/// What a `ClientMsg::WebServerConfig` sets: each field when `Some`.
#[derive(Debug, Default)]
pub(crate) struct WebChange {
    pub on: Option<bool>,
    pub listen: Option<String>,
    pub url: Option<String>,
    pub host_on: Option<bool>,
    pub host_port: Option<u16>,
}

impl Registry {
    /// `ClientMsg::WebHostBound`.
    pub(crate) fn web_host_bound(&self, bound: HostBound, peer: Option<Peer>) -> Result<Reply> {
        match peer {
            Some(peer) => take_bound(peer.pid(), bound),
            None => bail!("only the daemon's own web server says where its host listener listens"),
        }
    }

    /// `ClientMsg::WebServerConfig`.
    pub(crate) fn web_server_config(&self, change: WebChange, peer: Option<Peer>) -> Result<Reply> {
        let WebChange {
            on,
            listen,
            url,
            host_on,
            host_port,
        } = change;
        if on.is_some()
            || listen.is_some()
            || url.is_some()
            || host_on.is_some()
            || host_port.is_some()
        {
            self.caller(peer).vouch("changing the web server")?;
            let mut pairs: Vec<(&str, String)> = Vec::new();
            if let Some(on) = on {
                pairs.push((ON, if on { "on" } else { "off" }.into()));
            }
            if let Some(listen) = &listen {
                let addr = valkyrie_proto::parse_web_listen(listen).with_context(|| {
                    format!("{:?} isn't an address like 127.0.0.1:8790", listen.trim())
                })?;
                pairs.push((LISTEN, format!("\"{addr}\"")));
            }
            if let Some(url) = &url {
                let url = url.trim();
                if !url.is_empty() {
                    check_url(url)?;
                }
                pairs.push((URL, format!("\"{url}\"")));
            }
            if let Some(on) = host_on {
                pairs.push((HOST_ON, if on { "on" } else { "off" }.into()));
            }
            if let Some(port) = host_port {
                if port == 0 {
                    bail!("the host listener's port is a number from 1 to 65535");
                }
                pairs.push((HOST_PORT, port.to_string()));
            }
            let pairs: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (*k, v.as_str())).collect();
            valkyrie_proto::set_settings(&pairs)
                .context("couldn't save the settings in settings.toml")?;
        }
        let reported = REPORTED.lock().unwrap().clone();
        Ok(Reply::WebServerState {
            state: WebServerState {
                push_refused: push_refused(&valkyrie_proto::state_dir()),
                ..state(reported)
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_refused_pushes_the_web_server_wrote_down() {
        let dir = std::env::temp_dir().join(format!("valkyrie-refused-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("web")).unwrap();
        let now = crate::session::now_ms();
        // With the device's id, which is the web server's own.
        let kept = format!(
            r#"[{{"device_id":"ab","device":"iPhone","count":120,"since_ms":1,"last_ms":{now},"why":"400 Bad Request"}}]"#
        );
        std::fs::write(dir.join("web/refusals.json"), kept).unwrap();
        let refused = push_refused(&dir);
        assert_eq!(
            (refused[0].device.as_str(), refused[0].count),
            ("iPhone", 120)
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_change_the_keeper_has_not_seen_reads_as_starting() {
        let local = valkyrie_proto::WEB_LISTEN;
        let every: SocketAddr = "0.0.0.0:8790".parse().unwrap();
        let reported = |run, listen| {
            Some(Report {
                run,
                listen,
                url: None,
                default_url: Some("https://thor.tail1.ts.net".into()),
                pinned: false,
                host: HostListenState::default(),
            })
        };
        let decide = |on, listen, url, reported| decide(on, listen, url, (false, 7879), reported);
        let now = decide(true, local, None, reported(WebRun::Running, local));
        assert_eq!(now.run, WebRun::Running);
        assert_eq!(now.listen, "127.0.0.1:8790");
        assert_eq!(now.default_url, "https://thor.tail1.ts.net");
        // Just moved: starting until the keeper restarts it there.
        let moved = decide(true, every, None, reported(WebRun::Running, local));
        assert_eq!(moved.run, WebRun::Starting);
        let named = decide(
            true,
            local,
            Some("https://v.example".into()),
            reported(WebRun::Running, local),
        );
        assert_eq!(named.run, WebRun::Starting);
        // Off wins; a service stands in wherever it listens; no keeper, no server.
        assert_eq!(
            decide(false, local, None, reported(WebRun::Running, local)).run,
            WebRun::Off
        );
        assert_eq!(
            decide(true, every, None, reported(WebRun::Service, local)).run,
            WebRun::Service
        );
        assert_eq!(
            decide(true, local, None, reported(WebRun::Taken, local)).run,
            WebRun::Taken
        );
        let none = decide(true, local, None, None);
        assert_eq!(none.run, WebRun::Unmanaged);
        assert_eq!(none.default_url, "http://127.0.0.1:8790");
    }

    #[test]
    fn the_host_listener_says_where_it_listens_or_why_not() {
        let bound = HostListenState {
            on: true,
            port: 7879,
            addrs: vec!["100.64.0.7:7879".into()],
            note: None,
        };
        // Off: no note, whatever the keeper said.
        let off = host_state(false, 7879, WebRun::Running, Some(&bound));
        assert!(!off.on && off.addrs.is_empty() && off.note.is_none());
        // On, and the keeper runs it there.
        assert_eq!(host_state(true, 7879, WebRun::Running, Some(&bound)), bound);
        // Just turned on, or moved: starting until the keeper restarts the server.
        let unseen = HostListenState::default();
        let note = |h: HostListenState| h.note.unwrap_or_default();
        assert_eq!(
            note(host_state(true, 7879, WebRun::Running, Some(&unseen))),
            "starting"
        );
        assert_eq!(
            note(host_state(true, 7000, WebRun::Running, Some(&bound))),
            "starting"
        );
        // The keeper's own reason (Tailscale logged out) comes through.
        let out = HostListenState {
            on: true,
            port: 7879,
            addrs: vec![],
            note: Some("Tailscale isn't running or is logged out".into()),
        };
        assert_eq!(host_state(true, 7879, WebRun::Running, Some(&out)), out);
        // No server, no host listener; a --dev daemon keeps none.
        assert_eq!(
            note(host_state(true, 7879, WebRun::Off, None)),
            "the web server is off"
        );
        assert!(note(host_state(true, 7879, WebRun::Unmanaged, None)).contains("--dev"));
    }

    #[tokio::test]
    async fn only_the_user_changes_the_web_server() {
        use crate::context::{AS_CALLER, Caller};
        let dir = std::env::temp_dir().join(format!("valkyrie-webcfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            std::path::Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        AS_CALLER.with(|cell| {
            *cell.borrow_mut() = Some(Box::new(|| Caller {
                agent: Some("claude".into()),
                session: None,
                bridge: false,
                desktop: false,
            }))
        });
        // Refused before anything is written, so this machine's file is safe.
        for change in [
            WebChange {
                on: Some(false),
                ..WebChange::default()
            },
            WebChange {
                listen: Some("0.0.0.0:8790".to_string()),
                ..WebChange::default()
            },
            WebChange {
                url: Some(String::new()),
                ..WebChange::default()
            },
            WebChange {
                host_on: Some(true),
                ..WebChange::default()
            },
            WebChange {
                host_port: Some(7000),
                ..WebChange::default()
            },
        ] {
            let e = registry.web_server_config(change, None).unwrap_err();
            assert!(format!("{e:#}").contains("is for the user"), "{e:#}");
        }
        // Asking is anyone's.
        assert!(matches!(
            registry.web_server_config(WebChange::default(), None),
            Ok(Reply::WebServerState { .. })
        ));
        AS_CALLER.with(|cell| *cell.borrow_mut() = None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn only_the_server_the_keeper_named_is_the_bridge() {
        let _one = crate::lock::Locked::locked(&ONE_SERVER);
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        let started = crate::foreground::started(pid);
        assert!(!is_server_pid(pid), "nobody named yet");
        server(Some(child.id()));
        assert!(is_server_pid(pid));
        assert!(is_server(pid, started));
        // Its pid, handed out again to a process that started at another time.
        assert!(!is_server(pid, started.map(|s| s + 1)));
        assert!(!is_server(pid, None));
        // Anyone else, whatever its command line says.
        assert!(!is_server_pid(std::process::id() as i32));
        // Only the server says where its host listener bound (#489), and only
        // what the server running now said counts.
        let bound = HostBound {
            addrs: vec!["100.64.0.1:7879".into()],
            note: None,
        };
        assert!(take_bound(std::process::id() as i32, HostBound::default()).is_err());
        assert_eq!(host_bound(), None, "not said yet");
        assert!(matches!(take_bound(pid, bound.clone()), Ok(Reply::Done)));
        assert_eq!(host_bound(), Some(bound));
        server(None);
        assert!(!is_server_pid(pid));
        assert_eq!(host_bound(), None, "said by a server that's gone");
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn a_phone_url_is_one_the_file_keeps_and_a_phone_opens() {
        assert!(check_url("https://thor.tail1.ts.net").is_ok());
        assert!(check_url("http://192.168.1.4:8790/").is_ok());
        assert!(check_url("thor.tail1.ts.net").is_err());
        assert!(check_url("https://").is_err());
        assert!(check_url("https://a b").is_err());
        assert!(check_url("https://x/#y").is_err());
        assert!(check_url("https://x\"\nweb_server = off").is_err());
    }
}
