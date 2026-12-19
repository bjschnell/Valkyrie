//! The web app started with the daemon (backlog #316, ADR-0023): the daemon
//! serving this machine keeps a `valk web --managed` running as its own child,
//! bound to localhost unless `web_listen` names another address, while the
//! `web_server` setting is on (the default). Nothing else runs the server: `valk
//! web` is the front door to it, and the TUI's settings panel and the web app's
//! Settings turn it off and move it. The child is a process of its own, so a bug
//! or a leak in it can't take the sessions down; the daemon counts it, and only
//! it, as the web bridge (`valkyrie_daemon::web::server`).
//!
//! A `valk-web` service from the retired `valk setup web` is stopped and removed
//! the first time the daemon finds one serving it (`service::retire`), and its
//! address carried over to `web_listen` and `web_url`.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use valkyrie_daemon::web::{self, Report};
use valkyrie_proto::NoWindow as _;
use valkyrie_proto::{HostListenState, WebRun, WebServerState};

/// The setting, and the environment variable that overrides it for one run.
pub const KEY: &str = "web_server";
pub const ENV: &str = "VALK_WEB_SERVER";

/// Where it listens unless `web_listen` in `settings.toml` names another address:
/// the same one `valk web` and `valk setup web` default to.
pub const LISTEN: SocketAddr = valkyrie_proto::WEB_LISTEN;

/// How often the daemon looks whether one should be started.
const EVERY: Duration = Duration::from_secs(3);

pub fn on() -> bool {
    valkyrie_proto::setting_on(ENV, KEY)
}

/// Where the server listens and the address phones open, from `settings.toml`.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// `web_listen`: localhost by default; a tailnet IP or `0.0.0.0` puts it
    /// beyond this machine, which `valk web` warns about in its log.
    pub listen: SocketAddr,
    /// `web_url`: the name phones open (a proxy, a tunnel, a MagicDNS alias).
    /// None leaves it to `valk web`: the tailnet name, else the listen address.
    pub url: Option<String>,
    /// `host_port` while `host_listen` is on (ADR-0026 §1): the host listener on
    /// this machine's tailnet addresses. Only the server kept from the settings
    /// has one; a pinned or `--dev` daemon's never does.
    pub host: Option<u16>,
}

impl Place {
    pub fn now() -> Place {
        let (host_on, port) = web::host_now();
        Place {
            host: host_on.then_some(port),
            ..Place::from(
                valkyrie_proto::setting(web::LISTEN).as_deref(),
                valkyrie_proto::setting(web::URL).as_deref(),
            )
        }
    }

    fn from(listen: Option<&str>, url: Option<&str>) -> Place {
        let listen = match listen.map(str::trim).filter(|v| !v.is_empty()) {
            None => LISTEN,
            Some(v) => valkyrie_proto::parse_web_listen(v).unwrap_or_else(|| {
                tracing::warn!(
                    "web_listen = {v:?} isn't an address like 127.0.0.1:8790; using {LISTEN}"
                );
                LISTEN
            }),
        };
        let url = url
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string);
        Place {
            listen,
            url,
            host: None,
        }
    }

    /// `valk web`'s arguments after `web`.
    fn args(&self) -> Vec<String> {
        let mut args = vec![
            "--managed".into(),
            "--listen".into(),
            self.listen.to_string(),
        ];
        if let Some(url) = &self.url {
            args.extend(["--url".into(), url.clone()]);
        }
        if let Some(port) = self.host {
            args.extend(["--host-port".into(), port.to_string()]);
        }
        args
    }
}

/// Which server a daemon keeps.
#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    /// This machine's: as `settings.toml` says.
    Settings,
    /// A `--web ADDR` daemon's (a verify run's, a demo's): on, on `ADDR`,
    /// whatever the settings say, so it doesn't read or change the user's.
    Pinned(Place),
}

/// The server the daemon on `socket` should keep, if any: the one serving this
/// machine follows the settings; one started with `--web ADDR` keeps one there;
/// any other (`--dev`, a test's on a socket of its own) keeps none.
pub fn mode(socket: &Path, dev: bool, web: Option<SocketAddr>) -> Option<Mode> {
    match web {
        Some(listen) => Some(Mode::Pinned(Place {
            listen,
            url: Some(format!("http://{listen}")),
            host: None,
        })),
        None if !dev && socket == valkyrie_proto::default_socket_path() => Some(Mode::Settings),
        None => None,
    }
}

/// How long the default phone URL (the tailnet name) is trusted before
/// `tailscale status` is asked again.
const DEFAULT_URL_EVERY: Duration = Duration::from_secs(60);

/// How long the tailnet addresses the host listener binds are trusted: the
/// server itself looks again this often.
const HOST_EVERY: Duration = Duration::from_secs(30);

/// The host listener as the page shows it, for a server started with `place`:
/// where it binds (this machine's tailnet addresses, as the server finds them)
/// or why it doesn't.
fn host_report(place: &Place, me: Option<&valkyrie_web::gate::Me>) -> HostListenState {
    let Some(port) = place.host else {
        return HostListenState::default();
    };
    let addrs: Vec<String> = me
        .map(|me| {
            me.ips
                .iter()
                .map(|ip| SocketAddr::new(*ip, port).to_string())
                .collect()
        })
        .unwrap_or_default();
    let note = addrs
        .is_empty()
        .then(|| "Tailscale isn't running or is logged out here".to_string());
    HostListenState {
        on: true,
        port,
        addrs,
        note,
    }
}

/// Says the server is starting, before the daemon answers anyone: `valk web up`
/// asked in the moment before `keep`'s first look would otherwise read a daemon
/// that keeps no server.
pub fn starting(mode: &Mode) {
    let (place, pinned) = match mode {
        Mode::Settings => (Place::now(), false),
        Mode::Pinned(place) => (place.clone(), true),
    };
    web::report(Report {
        run: WebRun::Starting,
        listen: place.listen,
        url: place.url.clone(),
        default_url: pinned.then(|| place.url.clone()).flatten(),
        pinned,
        host: HostListenState::default(),
    });
}

/// Runs for as long as the daemon does: starts `exe web --managed` whenever the
/// server should be on and nothing listens on the address, restarts it when
/// `web_listen` or `web_url` changes, stops it when the setting goes off, and
/// reaps it when it stops. Says what it's doing to the daemon's web server page
/// (`valkyrie_daemon::web`) each time it looks.
pub async fn keep(exe: PathBuf, socket: PathBuf, mode: Mode) {
    // After an upgrade handoff, the server the old image started (backlog #318).
    let mut child: Option<(Kid, Place)> = Kid::adopt();
    web::server(child.as_ref().and_then(|(c, _)| c.pid()));
    let mut default_url: Option<(SocketAddr, String, Instant)> = None;
    // This machine on its tailnet, for the host listener's line on the page.
    let mut tailnet: Option<(Option<valkyrie_web::gate::Me>, Instant)> = None;
    let mut retired = false;
    // What the last look found, so a taken port is logged once, not every look.
    let mut last: Option<WebRun> = None;
    loop {
        // First, so the daemon is listening before its server connects to it.
        tokio::time::sleep(EVERY).await;
        if mode == Mode::Settings && !retired {
            retired = true;
            let socket = socket.clone();
            let _ = tokio::task::spawn_blocking(move || retire_service(&socket)).await;
        }
        let (place, on) = match &mode {
            Mode::Settings => (Place::now(), on()),
            Mode::Pinned(place) => (place.clone(), true),
        };
        if let Some((c, started)) = &mut child {
            if c.exited() {
                Kid::forget();
                child = None;
            } else if !on {
                tracing::info!("web_server went off; stopping valk web");
                c.kill().await;
                Kid::forget();
                child = None;
            } else if *started != place {
                tracing::info!(
                    "web_listen, web_url or the host listener changed; restarting valk web"
                );
                c.kill().await;
                Kid::forget();
                child = None;
            }
            if child.is_none() {
                web::server(None);
            }
        }
        let run = if child.is_some() {
            WebRun::Running
        } else if mode == Mode::Settings && crate::service::serving(&socket).is_some() {
            // One `retire_service` couldn't take away.
            WebRun::Service
        } else if !on {
            WebRun::Off
        } else if std::net::TcpListener::bind(place.listen).is_err() {
            // Something else has it: another program, or an old `valk web` in a
            // terminal from before ADR-0023.
            if last != Some(WebRun::Taken) {
                tracing::warn!(
                    "can't start valk web: something else listens on {}, so browsers \
                     there get its app, not this daemon's; `ss -ltnp | grep :{}` names it",
                    place.listen,
                    place.listen.port()
                );
            }
            WebRun::Taken
        } else {
            match start(&exe, &socket, &place, &mode) {
                Ok(c) => {
                    tracing::info!("started valk web on {}", place.listen);
                    Kid::record(&c, &place);
                    web::server(c.id());
                    child = Some((Kid::Spawned(c), place.clone()));
                    WebRun::Running
                }
                Err(e) => {
                    tracing::warn!("couldn't start valk web: {e:#}");
                    WebRun::Taken
                }
            }
        };
        let pinned = matches!(mode, Mode::Pinned(_));
        let fresh = default_url
            .as_ref()
            .is_some_and(|(at, _, when)| *at == place.listen && when.elapsed() < DEFAULT_URL_EVERY);
        if !fresh && !pinned {
            let listen = place.listen;
            if let Ok(url) =
                tokio::task::spawn_blocking(move || valkyrie_web::public_url(None, listen)).await
            {
                default_url = Some((listen, url, Instant::now()));
            }
        }
        let host_fresh = tailnet
            .as_ref()
            .is_some_and(|(_, when)| when.elapsed() < HOST_EVERY);
        if place.host.is_some()
            && run == WebRun::Running
            && !host_fresh
            && let Ok(me) = tokio::task::spawn_blocking(valkyrie_web::gate::me).await
        {
            tailnet = Some((me, Instant::now()));
        }
        let host = host_report(&place, tailnet.as_ref().and_then(|(me, _)| me.as_ref()));
        last = Some(run);
        web::report(Report {
            run,
            listen: place.listen,
            url: place.url.clone(),
            default_url: match pinned {
                true => place.url.clone(),
                false => default_url.as_ref().map(|(_, url, _)| url.clone()),
            },
            pinned,
            host,
        });
    }
}

/// How long `valk web` waits for the daemon's server to answer: through the
/// keeper's first look, a migration's stop, and the server's own start.
const UP_WAIT: Duration = Duration::from_secs(30);

/// Waits until the daemon's web server answers, and says where it is. Fails with
/// what to do when it's off or can't start.
pub async fn up(client: &valkyrie_proto::client::Client) -> anyhow::Result<WebServerState> {
    let deadline = Instant::now() + UP_WAIT;
    loop {
        let state = client.web_server_config(None, None, None).await?;
        let listen: SocketAddr = state.listen.parse()?;
        match state.run {
            WebRun::Running if answers(listen) => return Ok(state),
            WebRun::Off => anyhow::bail!(
                "the web server is off: turn it on on the web server page (Settings in \
                 valk or the web app), or with `valk web server on`"
            ),
            WebRun::Service => anyhow::bail!(
                "an old {} service runs the web app, and the daemon couldn't remove it \
                 (its log says why); `valk setup web --remove` takes it away",
                crate::service::DEFAULT_NAME
            ),
            WebRun::Unmanaged => anyhow::bail!(
                "this daemon keeps no web server: it's a `--dev` one, or on a socket of \
                 its own, and wasn't started with `valk daemon --web ADDR`"
            ),
            _ if Instant::now() >= deadline => match state.run {
                WebRun::Taken => anyhow::bail!(
                    "something else listens on {listen}; stop it, or move the web server \
                     on its page in Settings"
                ),
                _ => anyhow::bail!("the web server didn't answer on {listen} in time"),
            },
            _ => tokio::time::sleep(Duration::from_millis(300)).await,
        }
    }
}

/// Whether something answers on `listen`, from this machine.
fn answers(listen: SocketAddr) -> bool {
    let mut at = listen;
    if at.ip().is_unspecified() {
        at.set_ip(match at {
            SocketAddr::V4(_) => std::net::Ipv4Addr::LOCALHOST.into(),
            SocketAddr::V6(_) => std::net::Ipv6Addr::LOCALHOST.into(),
        });
    }
    std::net::TcpStream::connect_timeout(&at, Duration::from_millis(500)).is_ok()
}

/// `valk web`: the web app's front door. Makes sure the daemon's server runs,
/// says where and how phones reach it, and shows a pairing code when the user
/// asked from their own terminal.
pub async fn front_door(client: &valkyrie_proto::client::Client) -> anyhow::Result<()> {
    let state = up(client).await?;
    let listen: SocketAddr = state.listen.parse()?;
    let reach = if listen.ip().is_loopback() {
        "this machine only"
    } else {
        "reachable beyond this machine: anyone who can reach it can try to pair"
    };
    println!("the web app runs on http://{listen}, {reach}");
    let url = state.url.clone().unwrap_or(state.default_url.clone());
    println!("  phones open {url}");
    if url.starts_with("https://") && listen.ip().is_loopback() {
        use valkyrie_web::tailscale;
        if !tailscale::serving(listen.port()) {
            println!(
                "  put it on your tailnet with: tailscale serve --bg {}",
                listen.port()
            );
            if cfg!(target_os = "linux") {
                println!(
                    "  (if Tailscale refuses: `sudo tailscale set --operator=$USER` once, then again)"
                );
            }
        }
        if tailscale::tailnet().is_some_and(|t| !t.certs) {
            println!("  {}", tailscale::CERTS_HELP);
        }
    }
    println!("  the web server page (Settings, in valk or the web app) turns it off or moves it");
    if client.vouch("pairing a phone").await.is_ok() {
        valkyrie_web::print_pairing(&valkyrie_web::store()?, &url, true)
    } else {
        println!("  `valk web pair` in your own terminal adds a phone");
        Ok(())
    }
}

/// Stops and removes a `valk-web` service from the retired `valk setup web` that
/// serves this daemon, keeping its address: `web_listen` and `web_url` take what
/// it listened on, unless they're set already. Its server goes with it, and
/// `keep` starts the daemon's own there once the port is free.
fn retire_service(socket: &Path) {
    let Some(unit) = crate::service::serving(socket) else {
        return;
    };
    if let Err(e) = crate::service::retire(&unit) {
        tracing::warn!(
            "couldn't remove the old {} service ({}): {e:#}; standing aside for it",
            crate::service::DEFAULT_NAME,
            unit.file.display()
        );
        return;
    }
    tracing::info!(
        "removed the old {} service ({}); the daemon runs the web app now",
        crate::service::DEFAULT_NAME,
        unit.file.display()
    );
    let mut keep: Vec<(&str, String)> = Vec::new();
    if let Some(listen) = unit.listen.filter(|&l| l != LISTEN)
        && valkyrie_proto::setting(web::LISTEN).is_none()
    {
        keep.push((web::LISTEN, format!("\"{listen}\"")));
    }
    if let Some(url) = unit.url.as_deref().filter(|u| !u.contains(['"', '#']))
        && valkyrie_proto::setting(web::URL).is_none()
    {
        keep.push((web::URL, format!("\"{url}\"")));
    }
    if keep.is_empty() {
        return;
    }
    let pairs: Vec<(&str, &str)> = keep.iter().map(|(k, v)| (*k, v.as_str())).collect();
    match valkyrie_proto::set_settings(&pairs) {
        Ok(()) => tracing::info!("kept its address in settings.toml: {keep:?}"),
        Err(e) => tracing::warn!("couldn't keep its address in settings.toml: {e:#}"),
    }
}

/// The server this daemon started: the handle from spawning it, or, after an
/// upgrade handoff (where only the pid crossed the exec), its pid.
enum Kid {
    Spawned(tokio::process::Child),
    #[cfg(unix)]
    Adopted(libc::pid_t),
}

/// `<state dir>/web/managed`: the daemon's pid, then the server's, its listen
/// address and its URL, one per line. Written when it's started, removed when
/// it's reaped, so a pid in it is never one the system has handed out again.
fn record_file() -> PathBuf {
    valkyrie_proto::state_dir().join("web/managed")
}

impl Kid {
    fn pid(&self) -> Option<u32> {
        match self {
            Kid::Spawned(c) => c.id(),
            #[cfg(unix)]
            Kid::Adopted(pid) => u32::try_from(*pid).ok(),
        }
    }

    fn record(child: &tokio::process::Child, place: &Place) {
        let Some(pid) = child.id() else { return };
        let text = format!(
            "{}\n{pid}\n{}\n{}\n{}\n",
            std::process::id(),
            place.listen,
            place.url.as_deref().unwrap_or(""),
            place.host.map(|p| p.to_string()).unwrap_or_default()
        );
        if let Err(e) = std::fs::write(record_file(), text) {
            tracing::warn!("couldn't record the web server's pid: {e}");
        }
    }

    fn forget() {
        let _ = std::fs::remove_file(record_file());
    }

    /// The server an earlier image of this same daemon process started, if one
    /// is on record and still its child.
    fn adopt() -> Option<(Kid, Place)> {
        let text = std::fs::read_to_string(record_file()).ok()?;
        let (kid, place) = Kid::parse(&text, std::process::id())?;
        #[cfg(unix)]
        if let Kid::Adopted(pid) = kid {
            // Unreaped, it's still ours: alive, or a zombie for `exited` to reap.
            let mut status = 0;
            let rc = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
            // Gone (reaped here just now) or not ours after all.
            if rc != 0 {
                Kid::forget();
                return None;
            }
            tracing::info!("kept valk web (pid {pid}) across the upgrade");
        }
        Some((kid, place))
    }

    /// A record's server, when this daemon (`me`) wrote it. One from another
    /// daemon process (a restart, not a handoff) names nobody of ours.
    fn parse(text: &str, me: u32) -> Option<(Kid, Place)> {
        let mut lines = text.lines();
        if lines.next()?.trim().parse::<u32>().ok()? != me {
            return None;
        }
        let _pid: i64 = lines.next()?.trim().parse().ok()?;
        let mut place = Place::from(lines.next(), lines.next());
        // A record from before the host listener has no fifth line.
        place.host = lines.next().and_then(|p| p.trim().parse().ok());
        #[cfg(unix)]
        return Some((Kid::Adopted(_pid as libc::pid_t), place));
        #[cfg(not(unix))]
        {
            // No handoff on Windows: nothing to adopt.
            let _ = place;
            None
        }
    }

    /// Whether it has stopped; reaps it if so.
    fn exited(&mut self) -> bool {
        match self {
            Kid::Spawned(c) => !matches!(c.try_wait(), Ok(None)),
            #[cfg(unix)]
            Kid::Adopted(pid) => {
                let mut status = 0;
                let rc = unsafe { libc::waitpid(*pid, &mut status, libc::WNOHANG) };
                rc != 0
            }
        }
    }

    async fn kill(&mut self) {
        match self {
            Kid::Spawned(c) => {
                let _ = c.kill().await;
            }
            #[cfg(unix)]
            Kid::Adopted(pid) => {
                let pid = *pid;
                unsafe { libc::kill(pid, libc::SIGKILL) };
                let _ = tokio::task::spawn_blocking(move || {
                    let mut status = 0;
                    unsafe { libc::waitpid(pid, &mut status, 0) }
                })
                .await;
            }
        }
    }
}

fn start(
    exe: &Path,
    socket: &Path,
    place: &Place,
    mode: &Mode,
) -> anyhow::Result<tokio::process::Child> {
    // The web app's own directory, private as its store requires.
    let dir = valkyrie_proto::state_dir().join("web");
    valkyrie_proto::ensure_private_dir(&dir)?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("server.log"))?;
    let mut cmd = tokio::process::Command::new(exe);
    cmd.arg("--socket")
        .arg(socket)
        .arg("web")
        .args(place.args())
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        // Nothing the daemon's sessions set for themselves.
        .env_remove("VALK_SESSION")
        // Whose death it goes with, even before it looks at its parent.
        .env(
            valkyrie_web::MANAGED_DAEMON_ENV,
            std::process::id().to_string(),
        )
        .no_window();
    if let Mode::Pinned(_) = mode {
        // It stops by itself when the setting goes off: not the user's setting.
        cmd.env(ENV, "on");
    }
    Ok(cmd.spawn()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_daemon_process_adopts_the_server_it_recorded() {
        let text = "4242\n977\n127.0.0.1:9000\nhttps://valk.example.com\n";
        // Another daemon process (a restart, not a handoff): not ours.
        assert!(Kid::parse(text, 4343).is_none());
        let adopted = Kid::parse(text, 4242);
        #[cfg(unix)]
        {
            let (kid, place) = adopted.expect("ours");
            assert!(matches!(kid, Kid::Adopted(977)));
            assert_eq!(
                place,
                Place::from(Some("127.0.0.1:9000"), Some("https://valk.example.com"))
            );
        }
        #[cfg(not(unix))]
        assert!(adopted.is_none(), "no handoff on Windows");
        assert!(Kid::parse("garbage", 4242).is_none());
        // With the host listener's port on the fifth line.
        #[cfg(unix)]
        {
            let (_, place) = Kid::parse(&format!("{text}7879\n"), 4242).expect("ours");
            assert_eq!(place.host, Some(7879));
            assert_eq!(place.url.as_deref(), Some("https://valk.example.com"));
        }
    }

    #[test]
    fn only_the_settings_server_gets_a_host_listener() {
        // Off by default: no --host-port.
        assert_eq!(Place::from(None, None).host, None);
        let on = Place {
            host: Some(7879),
            ..Place::from(None, None)
        };
        assert_eq!(
            on.args(),
            [
                "--managed",
                "--listen",
                "127.0.0.1:8790",
                "--host-port",
                "7879"
            ]
        );
        // A `--web ADDR` daemon's never has one, nor does a --dev one (no mode).
        let pinned = mode(
            Path::new("/x.sock"),
            false,
            Some("127.0.0.1:9999".parse().unwrap()),
        );
        assert!(matches!(
            pinned,
            Some(Mode::Pinned(Place { host: None, .. }))
        ));
        assert_eq!(
            mode(&valkyrie_proto::default_socket_path(), true, None),
            None
        );
    }

    #[test]
    fn the_host_listener_line_names_the_tailnet_addresses_or_why_not() {
        let on = Place {
            host: Some(7879),
            ..Place::from(None, None)
        };
        let me = valkyrie_web::gate::Me {
            login: "u@example.com".into(),
            ips: vec![
                "100.64.0.7".parse().unwrap(),
                "fd7a:115c:a1e0::7".parse().unwrap(),
            ],
        };
        let h = host_report(&on, Some(&me));
        assert_eq!(h.addrs, ["100.64.0.7:7879", "[fd7a:115c:a1e0::7]:7879"]);
        assert_eq!(h.note, None);
        let out = host_report(&on, None);
        assert!(out.on && out.addrs.is_empty());
        assert!(out.note.unwrap().contains("Tailscale"));
        assert_eq!(
            host_report(&Place::from(None, None), Some(&me)),
            HostListenState::default()
        );
    }

    #[test]
    fn it_listens_on_localhost_unless_told_otherwise() {
        let place = |l, u| Place::from(l, u);
        assert_eq!(place(None, None).listen, LISTEN);
        assert_eq!(place(Some(""), None).listen, LISTEN);
        assert_eq!(place(Some("nonsense"), None).listen, LISTEN);
        assert_eq!(
            place(Some("127.0.0.1:9000"), None).listen,
            "127.0.0.1:9000".parse().unwrap()
        );
        assert_eq!(
            place(Some("[::1]:9000"), None).listen,
            "[::1]:9000".parse().unwrap()
        );
        // A tailnet IP or every interface, as `valk web --listen` takes them.
        assert_eq!(
            place(Some("100.101.102.103:8790"), None).listen,
            "100.101.102.103:8790".parse().unwrap()
        );
        assert_eq!(
            place(Some("0.0.0.0:8790"), None).listen,
            "0.0.0.0:8790".parse().unwrap()
        );
    }

    #[test]
    fn web_url_names_the_address_phones_open() {
        let default = Place::from(None, None);
        assert_eq!(default.url, None);
        assert_eq!(default.args(), ["--managed", "--listen", "127.0.0.1:8790"]);
        let tailnet = Place::from(
            Some("100.101.102.103:9000"),
            Some(" https://thor.tail1.ts.net "),
        );
        assert_eq!(
            tailnet.args(),
            [
                "--managed",
                "--listen",
                "100.101.102.103:9000",
                "--url",
                "https://thor.tail1.ts.net"
            ]
        );
        assert_eq!(Place::from(None, Some("")).url, None);
    }
}
