//! `valk web`: the web app's server (DESIGN §8.5). It is a separate, opt-in process.
//! It serves the app and bridges each browser WebSocket to the daemon's unix socket,
//! so the daemon itself never listens on a network. It binds to localhost; `tailscale
//! serve` puts HTTPS in front of it, reachable only on the tailnet.

pub mod auth;
#[cfg(all(test, unix))]
mod bridge_tests;
pub mod chat;
pub mod farwatch;
pub mod gate;
mod host;
mod hostlisten;
mod hostproxy;
pub mod notify;
pub mod places;
pub mod probe;
pub mod proof;
pub mod push;
#[cfg(all(test, unix))]
mod push_tests;
mod relay;
mod resend;
#[cfg(test)]
mod route_tests;
pub mod tailscale;
pub mod themes;
#[cfg(test)]
mod ts;

use anyhow::{Context, Result};
use auth::Scope;
use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Json, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use include_dir::{Dir, include_dir};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use valkyrie_proto::client::DaemonInfo;
use valkyrie_proto::codec::{read_frame, write_frame};
use valkyrie_proto::{ClientMsg, SessionId};

/// The web app, which `build.rs` builds from `web/`.
static DIST: Dir = include_dir!("$OUT_DIR/dist");

/// The WebSocket subprotocol; the device token rides as a second one,
/// `bearer.<token>`, since browsers can't set headers on a WebSocket.
const SUBPROTOCOL: &str = "valk.v1";
/// The close code for a device that isn't paired (or was unpaired).
const CLOSE_UNPAIRED: u16 = 4401;
/// The largest file the app can send an agent.
const UPLOAD_MAX: usize = 50 << 20;
/// Keeps phone connections from being dropped as idle by proxies and radios.
const PING_EVERY: Duration = Duration::from_secs(25);

pub struct Options {
    pub listen: SocketAddr,
    pub socket: PathBuf,
    /// Where phones reach the server, for the pairing QR code. Default: this
    /// machine's tailnet name, else the listen address.
    pub url: Option<String>,
    /// Restarted as the upgraded binary.
    pub restarted: bool,
    /// Started by the daemon (backlog #316): no pairing code, and it stops by
    /// itself once the `web_server` setting goes off or the daemon goes away.
    pub managed: bool,
    /// Also listen on this port on this machine's tailnet addresses, for the
    /// user's other machines (`host_listen`). The daemon passes it only
    /// to the server it keeps from the settings, never a `--dev` one's.
    pub host_port: Option<u16>,
}

/// How often a managed server looks at its setting and its daemon.
const MANAGED_EVERY: Duration = Duration::from_secs(2);
/// A managed server outlives its daemon this many looks: long enough for an
/// upgrade to hand the socket over, short enough not to hold the port for long.
const MANAGED_ORPHANED: u32 = 5;
/// The daemon's pid, which it hands the managed server it starts (backlog
/// #421): read as the server starts up, its parent may already be whoever
/// adopted it.
pub const MANAGED_DAEMON_ENV: &str = "VALK_WEB_DAEMON";

/// Ends once a daemon-started server should stop: the setting is off, the daemon
/// that started it died (it was reparented: killed, crashed), or its daemon
/// hasn't answered for a while (it exited, and the next one starts its own).
///
/// The parent counts first (backlog #400): a daemon killed and started again on
/// the same socket answers here, so the old server, on the old binary, would keep
/// the port from the new daemon's own. An upgrade handoff execs in place, as does
/// this server when it follows one, so neither changes the parent, and the
/// exec keeps `MANAGED_DAEMON_ENV`. A server started without it (by a daemon
/// from before #421) takes its parent now for its daemon.
async fn managed_until_stopped(socket: PathBuf) -> &'static str {
    #[cfg(unix)]
    let daemon = std::env::var(MANAGED_DAEMON_ENV)
        .ok()
        .and_then(|pid| pid.parse().ok())
        .unwrap_or_else(std::os::unix::process::parent_id);
    let mut missed = 0;
    loop {
        tokio::time::sleep(MANAGED_EVERY).await;
        if !valkyrie_proto::setting_on("VALK_WEB_SERVER", "web_server") {
            return "the web server was turned off";
        }
        #[cfg(unix)]
        if std::os::unix::process::parent_id() != daemon {
            return "the daemon that started it died";
        }
        match valkyrie_proto::ipc::connect(&socket).await {
            Ok(_) => missed = 0,
            Err(_) => missed += 1,
        }
        if missed >= MANAGED_ORPHANED {
            return "its daemon is gone";
        }
    }
}

/// `run` ends with this once the daemon has been upgraded, or speaks another
/// protocol: this server's binary is out of date, and with it the app it serves.
/// The caller restarts as the daemon's binary (`DaemonInfo::follow`).
#[derive(Debug)]
pub struct Upgraded {
    /// What the daemon said when it came back.
    pub daemon: DaemonInfo,
}

impl std::fmt::Display for Upgraded {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "the daemon was upgraded; restart valk web")
    }
}

impl std::error::Error for Upgraded {}

/// Names this build of the app: the hashed files its page loads. The page reads
/// the same off itself, and reloads when `Hello` brings a different one.
static BUILD: LazyLock<String> = LazyLock::new(|| {
    let html = DIST
        .get_file("index.html")
        .and_then(|f| f.contents_utf8())
        .unwrap_or_default();
    let mut files: Vec<&str> = html
        .split('"')
        .filter(|s| s.starts_with("/assets/"))
        .collect();
    files.sort_unstable();
    files.dedup();
    files.join(" ")
});

pub(crate) struct App {
    store: auth::Store,
    socket: PathBuf,
    /// The address it listens on, which a proof is made for (`proof`).
    listen: SocketAddr,
    /// Sends Web Push; `None` if the VAPID key couldn't be set up.
    push: Option<push::Sender>,
    /// Connected web apps on screen right now.
    visible: AtomicUsize,
    /// Told when the daemon comes back from an upgrade, with what it said in
    /// `upgraded_to`.
    upgraded: tokio::sync::Notify,
    upgraded_to: std::sync::Mutex<Option<DaemonInfo>>,
    /// The daemon said it is a development one (`Hello::dev`) on the connection the
    /// queue watch holds now; false until it says so, and as soon as that drops.
    dev: AtomicBool,
    /// The Host names it answers to (`host`).
    hosts: host::Allowed,
    /// Where `/hosts/{name}/ws` goes for each of the user's other machines
    /// (`hostproxy`).
    far: hostproxy::Locate,
    /// What waits on you on each host, home's under `None`, for the badge every
    /// push carries (`badge_total`).
    badges: std::sync::Mutex<std::collections::HashMap<Option<String>, usize>>,
    /// Pushes waiting to be sent again.
    resend: std::sync::Mutex<resend::Waiting>,
    /// Told when a watch link was kept, so the relay follows it now.
    relay_wake: tokio::sync::Notify,
    /// Where uploads are saved (`pastes::dir()`; a scratch folder in tests).
    pastes: PathBuf,
    /// A test's folder, which goes with it.
    #[cfg(test)]
    _scratch: Option<tests::Scratch>,
}

impl App {
    /// The device a token belongs to: a paired one, or on a development daemon
    /// anyone with `auth::DEV_TOKEN`.
    pub(crate) fn check(&self, token: &str) -> Option<auth::Device> {
        if token == auth::DEV_TOKEN {
            return self.dev.load(Ordering::Relaxed).then(auth::Device::dev);
        }
        self.store.check(token)
    }

    pub(crate) fn set_dev(&self, dev: bool) {
        if dev && !self.dev.swap(true, Ordering::Relaxed) {
            println!(
                "  development daemon: paste `{}` to pair, no code needed",
                auth::DEV_TOKEN
            );
        } else if !dev {
            self.dev.store(false, Ordering::Relaxed);
        }
    }

    pub(crate) fn visible(&self) -> bool {
        self.visible.load(Ordering::Relaxed) > 0
    }

    /// Records host `host`'s count of what waits on you (`None`: home's), and
    /// gives the count across every host, for a push's badge.
    pub(crate) fn badge_total(&self, host: Option<&str>, own: usize) -> usize {
        let mut badges = self.badges.lock().unwrap();
        badges.insert(host.map(str::to_owned), own);
        badges.values().sum()
    }

    /// The count across every host, as last recorded.
    pub(crate) fn badge_now(&self) -> usize {
        self.badges.lock().unwrap().values().sum()
    }

    /// Leaves host `host` out of the badge: no longer followed.
    pub(crate) fn badge_forget(&self, host: &str) {
        self.badges.lock().unwrap().remove(&Some(host.to_owned()));
    }
}

pub fn store() -> Result<auth::Store> {
    auth::Store::open(&valkyrie_proto::state_dir().join("web"))
}

/// Where the latest `valk web` of this user's wrote down that it listens.
fn listening_file() -> PathBuf {
    valkyrie_proto::state_dir().join("web").join("listen")
}

/// Writes down where this server listens, for a program on this machine that
/// looks for it (the desktop app). Only a hint: such a program still has the
/// server prove itself (`proof`), so a stale or wrong one costs nothing.
fn record_listening(addr: SocketAddr) {
    if let Err(e) = std::fs::write(listening_file(), addr.to_string()) {
        tracing::warn!("couldn't record the listen address: {e}");
    }
}

/// Where a `valk web` of this user's last said it listens, if one did. It may
/// have stopped since, or never been this one: ask it for `proof`.
pub fn listening() -> Option<SocketAddr> {
    std::fs::read_to_string(listening_file())
        .ok()?
        .trim()
        .parse()
        .ok()
}

pub async fn run(opts: Options) -> Result<()> {
    let store = store()?;
    let tailnet = tailscale::tailnet().map(|t| t.url);
    let hosts = host::Allowed::new(opts.url.as_deref(), tailnet.as_deref());
    let url = opts
        .url
        .or(tailnet)
        .unwrap_or_else(|| format!("http://{}", opts.listen));
    let listener = tokio::net::TcpListener::bind(opts.listen)
        .await
        .with_context(|| format!("listen on {}", opts.listen))?;
    println!("valk web on http://{}", opts.listen);
    record_listening(listener.local_addr().unwrap_or(opts.listen));
    if !opts.listen.ip().is_loopback() {
        println!(
            "  listening beyond localhost: anyone who can reach {} can try to pair",
            opts.listen
        );
    } else if url.starts_with("https://") {
        if !tailscale::serving(opts.listen.port()) {
            println!(
                "  reach it from your tailnet with: tailscale serve --bg {}",
                opts.listen.port()
            );
        }
        if tailscale::tailnet().is_some_and(|t| !t.certs) {
            println!("  {}", tailscale::CERTS_HELP);
        }
    }
    // Never a pairing code: the daemon starts it, and `valk web` (the front
    // door) shows one to the user at their own terminal.
    if opts.restarted {
        println!("  restarted after an upgrade");
    } else {
        println!("  started by the daemon; `valk web pair` adds a device");
    }
    let push = match store.vapid_secret().and_then(|key| push::Sender::new(&key)) {
        Ok(sender) => Some(sender),
        Err(e) => {
            println!("  no notifications: {e:#}");
            None
        }
    };
    let app = Arc::new(App {
        store,
        socket: opts.socket,
        listen: listener.local_addr().unwrap_or(opts.listen),
        push,
        visible: AtomicUsize::new(0),
        upgraded: tokio::sync::Notify::new(),
        upgraded_to: std::sync::Mutex::default(),
        dev: AtomicBool::new(false),
        hosts,
        far: hostproxy::locate_live(),
        pastes: valkyrie_proto::pastes::dir(),
        badges: Default::default(),
        resend: Default::default(),
        relay_wake: tokio::sync::Notify::new(),
        #[cfg(test)]
        _scratch: None,
    });
    tokio::spawn(notify::run(app.clone()));
    tokio::spawn(relay::run(app.clone()));
    if let Some(port) = opts.host_port {
        tokio::spawn(hostlisten::keep(app.clone(), port));
    }
    let watch = app.clone();
    let managed = opts.managed.then(|| app.socket.clone());
    let router = router(app);
    tokio::select! {
        served = axum::serve(listener, router) => Ok(served?),
        why = async {
            match managed {
                Some(socket) => managed_until_stopped(socket).await,
                None => std::future::pending().await,
            }
        } => {
            println!("valk web stopped: {why}");
            Ok(())
        }
        _ = watch.upgraded.notified() => {
            let daemon = watch.upgraded_to.lock().unwrap().take();
            Err(Upgraded { daemon: daemon.context("upgraded with no Hello")? }.into())
        }
    }
}

fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/api/pair", post(pair))
        .route("/api/pair/code", post(new_short_code))
        .route("/api/pair/code/{id}", get(code_state))
        .route("/api/proof/{id}", get(proof_route))
        .route("/api/push", get(push_key))
        .route("/api/push/subscribe", post(subscribe))
        .route("/api/push/unsubscribe", post(unsubscribe))
        .route("/api/push/test", post(push_test))
        .route("/api/places", get(places_route))
        .route("/api/dirs", get(dirs_route))
        .route("/api/review/{session}", get(review_route))
        .route("/api/step-image/{item}/{name}", get(step_image))
        .route("/api/picture/{session}/{id}", get(picture))
        .route("/picture-frame", get(picture_frame))
        .route("/api/upload", post(upload))
        .route("/api/themes", get(themes_route))
        .route("/themes/{key}/{name}/{*rest}", get(theme_file))
        .route("/ws", get(ws))
        .route("/hosts/{name}/ws", get(host_proxy))
        .route("/hosts/{name}/api/pair", post(host_proxy_pair))
        .route("/hosts/{name}/api/watch", post(host_proxy_watch))
        .route("/hosts/{name}/api/review/{session}", get(host_proxy_review))
        .route(
            "/hosts/{host}/api/step-image/{item}/{name}",
            get(host_proxy_step_image),
        )
        .route(
            "/hosts/{host}/api/picture/{session}/{id}",
            get(host_proxy_picture),
        )
        .route("/hosts/{name}/api/upload", post(host_proxy_upload))
        .route("/api/watching", get(watching_route))
        .fallback(get(asset))
        .layer(axum::middleware::from_fn_with_state(
            app.clone(),
            known_host,
        ))
        .with_state(app)
}

/// The host listener's routes (ADR-0026 §1-2): only the bridge and pairing. No
/// Host or Origin check: the gate let in only the user's own machines, and the
/// page a browser shows from there is another host's (the home server's).
pub(crate) fn host_router(app: Arc<App>) -> Router {
    Router::new()
        .route("/api/pair", post(host_pair))
        .route("/api/watch", post(host_watch))
        .route("/api/hello", get(host_hello))
        .route("/api/review/{session}", get(host_review))
        .route("/api/step-image/{item}/{name}", get(host_step_image))
        .route("/api/picture/{session}/{id}", get(host_picture))
        .route("/api/upload", post(host_upload))
        .route("/ws", get(host_ws))
        .with_state(app)
}

/// `/api/hello` over the host listener: this host's release and
/// protocol, for a connections screen that holds no token here (the TUI's).
/// The gate already let in only the user's own machines, and nothing here
/// says more than the version.
async fn host_hello() -> Response {
    Json(hello()).into_response()
}

fn hello() -> serde_json::Value {
    serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "protocol": valkyrie_proto::PROTOCOL,
    })
}

/// `/api/pair` over the host listener: the device is named for the machine it
/// came through as well ("phone via box").
async fn host_pair(
    State(app): State<Arc<App>>,
    axum::extract::ConnectInfo(node): axum::extract::ConnectInfo<hostlisten::Node>,
    Json(mut req): Json<PairRequest>,
) -> Response {
    req.name = format!("{} via {}", req.name.trim(), node.name);
    let token = match app.store.pair(&req.code, &req.name) {
        Ok(token) => token,
        Err(e) => return (StatusCode::FORBIDDEN, e.to_string()).into_response(),
    };
    tracing::info!(device = req.name, "paired");
    let watch = req
        .watch
        .then(|| app.store.check(&token))
        .flatten()
        .and_then(|device| match app.store.new_watch(&node.name, &device) {
            Ok(watch) => Some(watch),
            Err(e) => {
                tracing::warn!(node = node.name, "no watch link: {e:#}");
                None
            }
        });
    Json(serde_json::json!({ "token": token, "watch": watch })).into_response()
}

/// `/api/watch` over the host listener: a full device's token
/// (`Authorization: Bearer`) makes a watch link for the calling machine, which
/// replaces its older one. A watch link's own token can't make one.
async fn host_watch(
    State(app): State<Arc<App>>,
    axum::extract::ConnectInfo(node): axum::extract::ConnectInfo<hostlisten::Node>,
    headers: HeaderMap,
) -> Response {
    let Some(device) = host_device(&app, &headers) else {
        return unpaired();
    };
    match app.store.new_watch(&node.name, &device) {
        Ok(watch) => {
            tracing::info!(node = node.name, by = device.name, "made a watch link");
            Json(serde_json::json!({ "watch": watch })).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

/// The full device a host-listener request's `Authorization: Bearer` stands
/// for: never the development token, never a watch link.
fn host_device(app: &App, headers: &HeaderMap) -> Option<auth::Device> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("")
        .trim();
    token_device(app, token, false)
}

/// `/api/review/{session}` over the host listener (backlog #494): a session's
/// changes for a browser that reaches this host through its home server, with
/// this host's own token. This host's daemon decides, as `/api/review` does.
async fn host_review(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(session): Path<valkyrie_proto::SessionId>,
) -> Response {
    if host_device(&app, &headers).is_none() {
        return unpaired();
    }
    review_of(&app, session).await
}

/// `/api/step-image/{item}/{name}` over the host listener (backlog #733).
async fn host_step_image(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path((item, name)): Path<(u32, String)>,
) -> Response {
    if host_device(&app, &headers).is_none() {
        return unpaired();
    }
    step_image_of(&app, item, name).await
}

/// `/api/picture/{session}/{id}` over the host listener (backlog #744).
async fn host_picture(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path((session, id)): Path<(valkyrie_proto::SessionId, u32)>,
) -> Response {
    if host_device(&app, &headers).is_none() {
        return unpaired();
    }
    picture_of(&app, session, id).await
}

/// `/api/upload` over the host listener (backlog #494): the file lands on this
/// machine, where its session's agent can read the path.
async fn host_upload(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(q): Query<UploadQuery>,
    body: axum::body::Body,
) -> Response {
    if host_device(&app, &headers).is_none() {
        return unpaired();
    }
    save_upload(&app, q.name, body).await
}

/// `/ws` over the host listener: a device token of this host, never the
/// development token.
async fn host_ws(
    State(app): State<Arc<App>>,
    axum::extract::ConnectInfo(node): axum::extract::ConnectInfo<hostlisten::Node>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    tracing::debug!(node = node.name, peer = %node.addr, "host listener /ws");
    let protocols = headers
        .get(header::SEC_WEBSOCKET_PROTOCOL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let token = protocols
        .split(',')
        .find_map(|p| p.trim().strip_prefix("bearer."))
        .unwrap_or("");
    if token_device(&app, token, false).is_none()
        && let Some(link) = app.store.check_watch(token)
    {
        return upgrade
            .protocols([SUBPROTOCOL])
            .on_upgrade(move |ws| async move {
                let mut presence = Presence {
                    app,
                    visible: false,
                };
                if let Err(e) = bridge(ws, &mut presence, Scope::Watch).await {
                    tracing::debug!(device = link.name, "watch link ended: {e:#}");
                }
            });
    }
    bridge_for(app, &headers, upgrade, false)
}

/// Refuses a request whose Host isn't a name this server is known by (`host`).
async fn known_host(
    State(app): State<Arc<App>>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    // A Host that isn't text is refused below; none at all is no browser (the
    // token still has to match).
    let host = match req.headers().get(header::HOST) {
        Some(v) => v.to_str().unwrap_or("").to_owned(),
        None => match req.uri().authority() {
            Some(a) => a.to_string(),
            None => return next.run(req).await,
        },
    };
    if !app.hosts.known(&host) && app.hosts.recheck_due() {
        // A wedged tailscaled mustn't hold the request; the lookup's thread is
        // left to finish on its own.
        let lookup = tokio::task::spawn_blocking(|| tailscale::tailnet().map(|t| t.url));
        if let Ok(Ok(url)) = tokio::time::timeout(Duration::from_secs(3), lookup).await {
            app.hosts.set_tailnet(url.as_deref());
        }
    }
    if app.hosts.known(&host) {
        return next.run(req).await;
    }
    tracing::warn!(
        host,
        "refused a request for a name this server isn't known by"
    );
    (
        StatusCode::MISDIRECTED_REQUEST,
        "valk web doesn't answer to this name; give its public address with --url",
    )
        .into_response()
}

/// The name the desktop app's page pairs under (`deviceName` in
/// `web/src/components/Pair.tsx`). Its installers' uninstall hooks revoke it with
/// `valk web revoke`, and the app revokes it before it pairs again.
pub const DESKTOP_DEVICE: &str = "Desktop app";

/// A link that pairs whichever browser opens it, once, with a fresh code.
pub fn pairing_link(store: &auth::Store, url: &str) -> Result<String> {
    let code = store.new_code()?;
    Ok(format!("{}/#pair={code}", url.trim_end_matches('/')))
}

/// Where a browser on this machine reaches the server: the listen address, with
/// a wildcard one named as localhost.
pub fn local_url(listen: SocketAddr) -> String {
    let mut addr = listen;
    if addr.ip().is_unspecified() {
        addr.set_ip(match addr {
            SocketAddr::V4(_) => std::net::Ipv4Addr::LOCALHOST.into(),
            SocketAddr::V6(_) => std::net::Ipv6Addr::LOCALHOST.into(),
        });
    }
    format!("http://{addr}")
}

/// Why a phone can't open `url`, and what gives it a way in: `None` unless it names
/// only this machine (`127.0.0.1`, `localhost`) or no address at all (`0.0.0.0`).
pub fn phone_help(url: &str) -> Option<String> {
    let uri: axum::http::Uri = url.parse().ok()?;
    let host = uri.host()?.trim_start_matches('[').trim_end_matches(']');
    let ip = host.parse::<std::net::IpAddr>().ok();
    if ip.is_some_and(|ip| ip.is_unspecified()) {
        return Some(format!(
            "a phone can't open {url}: that means every address of this machine, not one\n  \
             set the phone URL to one it can reach, in Settings → Web server\n  \
             how: {PHONE_DOC}"
        ));
    }
    (host.eq_ignore_ascii_case("localhost") || ip.is_some_and(|ip| ip.is_loopback())).then(|| {
        format!(
            "a phone can't open {url}: that address only works on this machine\n  \
             to add one, install Tailscale and run `valk web` again, or put your own proxy or\n  \
             tunnel in front and set its address as the phone URL in Settings → Web server\n  \
             how: {PHONE_DOC}"
        )
    })
}

const PHONE_DOC: &str = "https://github.com/bjschnell/Valkyrie/blob/main/docs/phone.md";

/// Prints a fresh pairing code as a QR code and a link; with `short`, also a short
/// code to type into an app that can't open the link (an installed iPhone app).
/// No QR code of an address a phone can't open: what it needs instead, and the link
/// and code for a browser on this machine.
/// Only on request: the server's start shouldn't open one into a service's log.
pub fn print_pairing(store: &auth::Store, url: &str, short: bool) -> Result<()> {
    let help = phone_help(url);
    // A browser here can't count on opening 0.0.0.0 either.
    let here = url
        .strip_prefix("http://")
        .and_then(|at| at.trim_end_matches('/').parse().ok())
        .filter(|_| help.is_some())
        .map(local_url);
    let url = here.as_deref().unwrap_or(url);
    let link = pairing_link(store, url)?;
    let short = short.then(|| store.new_short_code(None)).transpose()?;
    if let Some(help) = &help {
        println!("\n  {help}\n");
        println!("  pair a browser on this machine: open {link}");
    } else {
        match qrcode::QrCode::new(link.as_bytes()) {
            Ok(qr) => println!(
                "\n{}\n",
                qr.render::<qrcode::render::unicode::Dense1x2>()
                    .quiet_zone(true)
                    .build()
            ),
            Err(e) => println!("(no QR code: {e})"),
        }
        println!("  pair a device: scan this, or open {link}");
    }
    match short {
        Some(short) => {
            println!(
                "  or type {} into the app's pairing screen (an installed iPhone app can't open links)",
                short.code
            );
            println!(
                "  the link works once, for {} minutes, and the typed code for {}; a paired device stays paired until `valk web revoke`",
                auth::CODE_TTL_SECS / 60,
                auth::SHORT_CODE_TTL_SECS / 60
            );
        }
        None => println!(
            "  the link works once, for {} minutes; a paired device stays paired until `valk web revoke`; `valk web pair` also gives a code to type",
            auth::CODE_TTL_SECS / 60
        ),
    }
    println!("  on this machine, `valk web open` opens it in your browser instead");
    Ok(())
}

/// The tailnet HTTPS name if Tailscale runs here, else the listen address.
pub fn public_url(given: Option<String>, listen: SocketAddr) -> String {
    given
        .or_else(|| tailscale::tailnet().map(|t| t.url))
        .unwrap_or_else(|| format!("http://{listen}"))
}

#[derive(Deserialize)]
struct PairRequest {
    code: String,
    name: String,
    /// Over the host listener: also make a watch link for the calling machine.
    /// The home server asks for one on every host pairing.
    #[serde(default)]
    watch: bool,
}

async fn pair(State(app): State<Arc<App>>, Json(req): Json<PairRequest>) -> Response {
    match app.store.pair(&req.code, &req.name) {
        Ok(token) => {
            tracing::info!(device = req.name, "paired");
            Json(serde_json::json!({ "token": token })).into_response()
        }
        Err(e) => (StatusCode::FORBIDDEN, e.to_string()).into_response(),
    }
}

/// Proves this is the user's `valk web` to a program that wrote a nonce where only
/// the user can read (`proof`). No token: the desktop app asks before it pairs.
async fn proof_route(State(app): State<Arc<App>>, Path(id): Path<String>) -> Response {
    match proof::respond(&proof::dir(), &id, app.listen) {
        Some(answer) => answer.into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// A short code for another device, made by a paired one.
async fn new_short_code(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let Some(device) = device(&app, &headers) else {
        return unpaired();
    };
    match app.store.new_short_code(Some(&device)) {
        Ok(code) => Json(code).into_response(),
        Err(e) => failed(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

/// Whether a short code was used yet, and by which device.
async fn code_state(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if device(&app, &headers).is_none() {
        return unpaired();
    }
    Json(app.store.code_state(&id)).into_response()
}

/// The paired device making an HTTP request (`Authorization: Bearer <token>`).
fn device(app: &App, headers: &HeaderMap) -> Option<auth::Device> {
    if !same_origin(headers) {
        return None;
    }
    let token = headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")?;
    app.check(token.trim())
}

fn unpaired() -> Response {
    (StatusCode::UNAUTHORIZED, "pair this device first").into_response()
}

/// The key browsers subscribe with.
async fn push_key(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if device(&app, &headers).is_none() {
        return unpaired();
    }
    match &app.push {
        Some(sender) => Json(serde_json::json!({ "key": sender.public })).into_response(),
        None => (StatusCode::SERVICE_UNAVAILABLE, "notifications are off").into_response(),
    }
}

/// The sessions now, from the daemon.
async fn sessions(app: &App) -> Result<Vec<valkyrie_proto::SessionInfo>> {
    let (client, _pushes) = valkyrie_proto::client::Client::connect(&app.socket).await?;
    client.list().await
}

fn failed(status: StatusCode, e: impl std::fmt::Display) -> Response {
    (status, e.to_string()).into_response()
}

/// The theme packs on this machine (see `themes`).
async fn themes_route(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if device(&app, &headers).is_none() {
        return unpaired();
    }
    match tokio::task::spawn_blocking(themes::list).await {
        Ok(list) => Json(list).into_response(),
        Err(e) => failed(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// A file of a pack's module, under this run's key (see `themes`).
async fn theme_file(Path((key, name, rest)): Path<(String, String, String)>) -> Response {
    let found = tokio::task::spawn_blocking({
        let rest = rest.clone();
        move || themes::file(&key, &name, &rest)
    })
    .await
    .ok()
    .flatten();
    let Some(bytes) = found else {
        return StatusCode::NOT_FOUND.into_response();
    };
    theme_response(&rest, bytes)
}

fn theme_response(rest: &str, bytes: Vec<u8>) -> Response {
    let mut response = bytes.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(rest)),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    // A subresource of the app; opened on its own, it may do nothing.
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'; sandbox"),
    );
    response
}

/// Where a new session might start (DESIGN §8.8).
async fn places_route(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if device(&app, &headers).is_none() {
        return unpaired();
    }
    let mut running = sessions(&app).await.unwrap_or_default();
    running.sort_by_key(|s| std::cmp::Reverse(s.status.since_ms));
    let result = tokio::task::spawn_blocking(move || {
        let home = places::home();
        let mut recent: Vec<places::Place> = Vec::new();
        for s in running.iter().filter(|s| s.exited.is_none()) {
            let place = places::place(&s.cwd, &home);
            if !recent.iter().any(|p| p.path == place.path) {
                recent.push(place);
            }
        }
        places::Places {
            home: home.to_string_lossy().into_owned(),
            shell: places::shell(),
            recent,
        }
    })
    .await;
    match result {
        Ok(places) => Json(places).into_response(),
        Err(e) => failed(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize)]
struct DirsQuery {
    path: String,
}

/// The folders in one folder, to browse to where a session starts.
async fn dirs_route(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(q): Query<DirsQuery>,
) -> Response {
    if device(&app, &headers).is_none() {
        return unpaired();
    }
    let listed = tokio::task::spawn_blocking(move || places::list(&q.path, &places::home())).await;
    match listed {
        Ok(Ok(listing)) => Json(listing).into_response(),
        Ok(Err(e)) => failed(StatusCode::NOT_FOUND, e),
        Err(e) => failed(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// What a session's agent changed: its repo's diff (DESIGN §8.8).
async fn review_route(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(session): Path<valkyrie_proto::SessionId>,
) -> Response {
    if device(&app, &headers).is_none() {
        return unpaired();
    }
    review_of(&app, session).await
}

/// Session `session`'s changes in its checkout, from this machine's daemon.
async fn review_of(app: &App, session: valkyrie_proto::SessionId) -> Response {
    let list = match sessions(app).await {
        Ok(list) => list,
        Err(e) => return failed(StatusCode::BAD_GATEWAY, format!("daemon: {e:#}")),
    };
    let Some(info) = list.into_iter().find(|s| s.id == session) else {
        return failed(StatusCode::NOT_FOUND, "no such session");
    };
    match tokio::task::spawn_blocking(move || valkyrie_context::review::review(&info.cwd)).await {
        Ok(Ok(review)) => Json(review).into_response(),
        Ok(Err(e)) => failed(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")),
        Err(e) => failed(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// An image a step on a backlog item kept (backlog #733), by its stored name.
async fn step_image(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path((item, name)): Path<(u32, String)>,
) -> Response {
    if device(&app, &headers).is_none() {
        return unpaired();
    }
    step_image_of(&app, item, name).await
}

/// The daemon says where `name` is, if it's an image of a step on `item`. What it
/// is comes from its content, never its name.
async fn step_image_of(app: &App, item: u32, name: String) -> Response {
    use valkyrie_context::work_steps::{MAX_IMAGE, image_type};
    let client = match valkyrie_proto::client::Client::connect(&app.socket).await {
        Ok((client, _pushes)) => client,
        Err(e) => return failed(StatusCode::BAD_GATEWAY, format!("daemon: {e:#}")),
    };
    let path = match client.step_image(item, name).await {
        Ok(path) => path,
        Err(e) => return failed(StatusCode::NOT_FOUND, format!("{e:#}")),
    };
    let read = tokio::task::spawn_blocking(move || {
        let file = std::fs::File::open(path).ok()?;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(file, MAX_IMAGE), &mut bytes).ok()?;
        Some(bytes)
    });
    let Ok(Some(bytes)) = read.await else {
        return failed(StatusCode::NOT_FOUND, "the image is gone");
    };
    match image_type(&bytes) {
        // The headers of a theme's image: opened on its own, it may do nothing.
        Some(kind) => theme_response(&format!("image.{kind}"), bytes),
        None => failed(StatusCode::NOT_FOUND, "not an image"),
    }
}

/// A picture or page an agent showed in a session (backlog #744).
async fn picture(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path((session, id)): Path<(valkyrie_proto::SessionId, u32)>,
) -> Response {
    if device(&app, &headers).is_none() {
        return unpaired();
    }
    picture_of(&app, session, id).await
}

/// The daemon says where its copy is. A page goes as plain text: nothing at an
/// address of this server runs what an agent wrote. The app hands the text to
/// [`picture_frame`], which does.
async fn picture_of(app: &App, session: valkyrie_proto::SessionId, id: u32) -> Response {
    use valkyrie_context::pictures::MAX_BYTES;
    let client = match valkyrie_proto::client::Client::connect(&app.socket).await {
        Ok((client, _pushes)) => client,
        Err(e) => return failed(StatusCode::BAD_GATEWAY, format!("daemon: {e:#}")),
    };
    let path = match client.picture_file(session, id).await {
        Ok(path) => path,
        Err(e) => return failed(StatusCode::NOT_FOUND, format!("{e:#}")),
    };
    let read = tokio::task::spawn_blocking(move || {
        let file = std::fs::File::open(path).ok()?;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(file, MAX_BYTES), &mut bytes).ok()?;
        Some(bytes)
    });
    let Ok(Some(bytes)) = read.await else {
        return failed(StatusCode::NOT_FOUND, "the picture is gone");
    };
    match valkyrie_context::work_steps::image_type(&bytes) {
        Some(kind) => theme_response(&format!("image.{kind}"), bytes),
        None => theme_response("page.txt", bytes),
    }
}

/// Where a page an agent showed runs: a frame with an origin of its own, so not the
/// app's page, storage or token, and no network. It holds nothing itself and takes
/// the page's text from the app around it, once. Writing the page into it keeps this
/// policy, and the app's own (`default-src 'self'`) keeps the frame from leaving.
const PICTURE_FRAME: &str = "<!doctype html><script>\
addEventListener('message',function on(e){\
if(e.source!==parent||typeof e.data!=='string')return;\
removeEventListener('message',on);\
document.open();document.write(e.data);document.close()});\
parent.postMessage('picture-frame','*')</script>";

const PICTURE_FRAME_POLICY: &str = "sandbox allow-scripts allow-forms allow-modals; \
     default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval'; \
     style-src 'unsafe-inline'; img-src data: blob:; media-src data: blob:; \
     font-src data:; form-action 'none'; base-uri 'none'; frame-ancestors 'self'";

async fn picture_frame() -> Response {
    let mut response = theme_response("frame.html", PICTURE_FRAME.into());
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(PICTURE_FRAME_POLICY),
    );
    response
}

#[derive(Deserialize)]
struct UploadQuery {
    name: String,
}

/// A file from the app, saved where the agents read pasted images (`pastes`), so a
/// message can hand its path to the agent. The body is the file itself; it's read
/// only once the device checks out.
async fn upload(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(q): Query<UploadQuery>,
    body: axum::body::Body,
) -> Response {
    if device(&app, &headers).is_none() {
        return unpaired();
    }
    save_upload(&app, q.name, body).await
}

/// Saves the file in `body` in this machine's pastes folder as `name`; its path.
async fn save_upload(app: &App, name: String, body: axum::body::Body) -> Response {
    let Ok(bytes) = axum::body::to_bytes(body, UPLOAD_MAX).await else {
        return too_large();
    };
    let dir = app.pastes.clone();
    let saved =
        tokio::task::spawn_blocking(move || valkyrie_proto::pastes::save(&dir, &name, &bytes))
            .await;
    match saved {
        Ok(Ok(path)) => Json(serde_json::json!({ "path": path })).into_response(),
        Ok(Err(e)) => failed(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(e) => failed(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

fn too_large() -> Response {
    failed(
        StatusCode::PAYLOAD_TOO_LARGE,
        format!("files are at most {} MB", UPLOAD_MAX >> 20),
    )
}

/// A browser's `PushSubscription`, as `toJSON()` gives it.
#[derive(Deserialize)]
struct SubscribeRequest {
    endpoint: String,
    keys: SubscriptionKeys,
}

#[derive(Deserialize)]
struct SubscriptionKeys {
    p256dh: String,
    auth: String,
}

async fn subscribe(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(req): Json<SubscribeRequest>,
) -> Response {
    let Some(device) = device(&app, &headers) else {
        return unpaired();
    };
    if !req.endpoint.starts_with("https://") {
        return (StatusCode::BAD_REQUEST, "push endpoint isn't https").into_response();
    }
    let sub = auth::Subscription {
        device: String::new(),
        endpoint: req.endpoint,
        p256dh: req.keys.p256dh,
        auth: req.keys.auth,
    };
    match app.store.subscribe(&device, sub) {
        Ok(()) => {
            tracing::info!(device = device.name, "push subscribed");
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct UnsubscribeRequest {
    endpoint: String,
}

async fn unsubscribe(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(req): Json<UnsubscribeRequest>,
) -> Response {
    let Some(device) = device(&app, &headers) else {
        return unpaired();
    };
    // Only its own subscriptions.
    let mine = app
        .store
        .subscriptions()
        .iter()
        .any(|s| s.endpoint == req.endpoint && s.device == device.id());
    if mine && let Err(e) = app.store.unsubscribe(&req.endpoint) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    StatusCode::NO_CONTENT.into_response()
}

/// Sends the asking device a notification, to show that pushes arrive.
async fn push_test(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let Some(device) = device(&app, &headers) else {
        return unpaired();
    };
    let note = notify::Note {
        title: "Valkyrie".into(),
        body: "Notifications work. You'll hear from your agents when you're away.".into(),
        session: None,
        seq: 0,
        tag: "test".into(),
        badge: 0,
        urgency: push::Urgency::High,
        from_screen: false,
        clear: Vec::new(),
        url: None,
    };
    Json(notify::send(&app, &note, Some(device.id())).await).into_response()
}

async fn ws(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !same_origin(&headers) {
        return (StatusCode::FORBIDDEN, "cross-origin").into_response();
    }
    bridge_for(app, &headers, upgrade, true)
}

/// `/hosts/{name}/ws` (ADR-0026 §3): the home token and Origin are checked as
/// for `/ws`, then the frames go to and from host `name`'s own `/ws`, with the
/// far token (`host.<token>`) passed on unread.
async fn host_proxy(
    State(app): State<Arc<App>>,
    Path(name): Path<String>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !same_origin(&headers) {
        return (StatusCode::FORBIDDEN, "cross-origin").into_response();
    }
    let protocols = headers
        .get(header::SEC_WEBSOCKET_PROTOCOL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if bearer_device(&app, protocols, true).is_none() {
        return close_unpaired(upgrade);
    }
    let far = hostproxy::far_token(protocols);
    upgrade
        .protocols([SUBPROTOCOL])
        .on_upgrade(move |ws| async move {
            let at = far_host(&app, &name).await;
            hostproxy::pipe(ws, name, at, far).await;
        })
}

/// Where host `name`'s listener is, by `App::far` (`hostproxy::locate`), off the
/// async threads: the lookup runs `tailscale status`.
async fn far_host(app: &Arc<App>, name: &str) -> Result<SocketAddr, hostproxy::Refused> {
    if !hostproxy::valid_name(name) {
        return Err(hostproxy::Refused {
            code: hostproxy::CLOSE_NOT_LISTED,
            why: "not a machine name".into(),
        });
    }
    let (app, name) = (app.clone(), name.to_owned());
    tokio::task::spawn_blocking(move || (app.far)(&name))
        .await
        .unwrap_or_else(|_| {
            Err(hostproxy::Refused {
                code: hostproxy::CLOSE_UNREACHABLE,
                why: "the lookup failed".into(),
            })
        })
}

/// `/hosts/{name}/api/pair`: the browser pairs with a far host it
/// can't reach itself (an https page can't call its plain-http listener). The
/// checks are `/hosts/{name}/ws`'s; then the body goes to that host's
/// `/api/pair`, asking for a watch link as well (§5), and its answer comes back
/// as it came, but for the watch link: that one is kept here, for the relay
/// (`relay`), and the browser never sees it. The far token is never stored or
/// logged here.
async fn host_proxy_pair(
    State(app): State<Arc<App>>,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let at = match far_for_browser(&app, &name, &headers).await {
        Ok(at) => at,
        Err(res) => return *res,
    };
    let body = match serde_json::from_slice::<serde_json::Value>(&body) {
        Ok(serde_json::Value::Object(mut req)) => {
            req.insert("watch".into(), true.into());
            serde_json::to_vec(&req).map(Into::into).unwrap_or(body)
        }
        _ => body,
    };
    match hostproxy::post(at, "/api/pair", None, body).await {
        Ok((status, content_type, answer)) => {
            let answer = if status.is_success() {
                keep_watch(&app, &name, answer)
            } else {
                answer
            };
            let mut res = (status, answer).into_response();
            if let Some(t) = content_type {
                res.headers_mut().insert(header::CONTENT_TYPE, t);
            }
            res
        }
        Err(why) => {
            tracing::debug!(host = name, %at, "host pairing: {why}");
            (StatusCode::BAD_GATEWAY, format!("can't reach {name}")).into_response()
        }
    }
}

/// The far host's answer without its `watch` token, which is kept for host
/// `name` (an older host sends none, and that's no failure).
fn keep_watch(app: &App, name: &str, answer: axum::body::Bytes) -> axum::body::Bytes {
    let Ok(serde_json::Value::Object(mut reply)) = serde_json::from_slice(&answer) else {
        return answer;
    };
    if let Some(serde_json::Value::String(watch)) = reply.remove("watch") {
        match app.store.set_watch_token(name, Some(&watch)) {
            Ok(()) => tracing::info!(host = name, "kept a watch link"),
            Err(e) => tracing::warn!(host = name, "couldn't keep a watch link: {e:#}"),
        }
    }
    serde_json::to_vec(&reply).map(Into::into).unwrap_or(answer)
}

/// The far host `name`'s address, for a request from a paired browser here: the
/// checks `/hosts/{name}/api/pair` makes, with its refusals.
async fn far_for_browser(
    app: &Arc<App>,
    name: &str,
    headers: &HeaderMap,
) -> Result<SocketAddr, Box<Response>> {
    if !same_origin(headers) {
        return Err(Box::new(
            (StatusCode::FORBIDDEN, "cross-origin").into_response(),
        ));
    }
    if device(app, headers).is_none() {
        return Err(Box::new(unpaired()));
    }
    far_host(app, name).await.map_err(|r| {
        tracing::warn!(host = name, "host request refused: {}", r.why);
        let status = match r.code {
            hostproxy::CLOSE_NOT_LISTED => StatusCode::NOT_FOUND,
            hostproxy::CLOSE_NOT_YOURS => StatusCode::FORBIDDEN,
            _ => StatusCode::BAD_GATEWAY,
        };
        Box::new((status, r.why).into_response())
    })
}

#[derive(Deserialize)]
struct WatchRequest {
    /// This browser's token for the far host: it asks there, and isn't kept.
    token: String,
}

/// `/hosts/{name}/api/watch` (backlog #456): turns on pushes from a
/// host paired before watch links. The browser's far token asks the far host
/// for one; it's kept here and the answer says only whether that worked.
async fn host_proxy_watch(
    State(app): State<Arc<App>>,
    Path(name): Path<String>,
    headers: HeaderMap,
    Json(req): Json<WatchRequest>,
) -> Response {
    let at = match far_for_browser(&app, &name, &headers).await {
        Ok(at) => at,
        Err(res) => return *res,
    };
    match hostproxy::post(at, "/api/watch", Some(req.token.trim()), Default::default()).await {
        Ok((status, _, answer)) if status.is_success() => {
            let left = keep_watch(&app, &name, answer);
            if app.store.watch_tokens().contains_key(&name) {
                relay::wake(&app);
                Json(serde_json::json!({ "watching": true })).into_response()
            } else {
                tracing::debug!(host = name, "no watch link in {left:?}");
                (
                    StatusCode::BAD_GATEWAY,
                    format!("{name} sent no watch link: upgrade it"),
                )
                    .into_response()
            }
        }
        // A far host from before watch links has no such route.
        Ok((StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED, _, _)) => (
            StatusCode::BAD_GATEWAY,
            format!("{name} can't watch yet: upgrade it"),
        )
            .into_response(),
        Ok((status, _, answer)) => (status, answer).into_response(),
        Err(why) => {
            tracing::debug!(host = name, %at, "host watch: {why}");
            (StatusCode::BAD_GATEWAY, format!("can't reach {name}")).into_response()
        }
    }
}

/// The header the browser's token for a far host rides in on the home server's
/// `/hosts/{name}/api/review` and `/api/upload` (`Authorization` is home's own).
/// It goes on to that host as its bearer, and is never kept or logged here.
const FAR_TOKEN_HEADER: &str = "x-valk-host-token";

/// The far token a browser sent in `FAR_TOKEN_HEADER`; empty without one (the
/// far host refuses that itself).
fn far_token_header(headers: &HeaderMap) -> String {
    headers
        .get(FAR_TOKEN_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim()
        .to_owned()
}

/// The far host's answer as it came, its status and content type with it; a far
/// host it can't reach is a 502 that names it.
fn far_answer(
    name: &str,
    at: SocketAddr,
    answer: anyhow::Result<(StatusCode, Option<HeaderValue>, axum::body::Bytes)>,
) -> Response {
    match answer {
        Ok((status, content_type, body)) => {
            let mut res = (status, body).into_response();
            if let Some(t) = content_type {
                res.headers_mut().insert(header::CONTENT_TYPE, t);
            }
            res
        }
        Err(why) => {
            tracing::debug!(host = name, %at, "host request: {why}");
            (StatusCode::BAD_GATEWAY, format!("can't reach {name}")).into_response()
        }
    }
}

/// `/hosts/{name}/api/review/{session}` (backlog #494): a far session's
/// changes, for the Changes pane and the Review page. Home's checks are
/// `/hosts/{name}/api/pair`'s; the far host checks its own token and its daemon
/// answers.
async fn host_proxy_review(
    State(app): State<Arc<App>>,
    Path((name, session)): Path<(String, valkyrie_proto::SessionId)>,
    headers: HeaderMap,
) -> Response {
    let at = match far_for_browser(&app, &name, &headers).await {
        Ok(at) => at,
        Err(res) => return *res,
    };
    let token = far_token_header(&headers);
    let path = format!("/api/review/{session}");
    far_answer(&name, at, hostproxy::get(at, &path, &token).await)
}

/// `/hosts/{host}/api/step-image/{item}/{name}` (backlog #733): a far item's image.
async fn host_proxy_step_image(
    State(app): State<Arc<App>>,
    Path((host, item, name)): Path<(String, u32, String)>,
    headers: HeaderMap,
) -> Response {
    // Stored names are `4-1.png`: anything else has no place in the far path.
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b))
    {
        return failed(StatusCode::NOT_FOUND, "no such image");
    }
    let at = match far_for_browser(&app, &host, &headers).await {
        Ok(at) => at,
        Err(res) => return *res,
    };
    let token = far_token_header(&headers);
    let path = format!("/api/step-image/{item}/{name}");
    far_answer(&host, at, hostproxy::get(at, &path, &token).await)
}

/// `/hosts/{host}/api/picture/{session}/{id}` (backlog #744): one shown in a far
/// session.
async fn host_proxy_picture(
    State(app): State<Arc<App>>,
    Path((host, session, id)): Path<(String, valkyrie_proto::SessionId, u32)>,
    headers: HeaderMap,
) -> Response {
    let at = match far_for_browser(&app, &host, &headers).await {
        Ok(at) => at,
        Err(res) => return *res,
    };
    let token = far_token_header(&headers);
    let path = format!("/api/picture/{session}/{id}");
    far_answer(&host, at, hostproxy::get(at, &path, &token).await)
}

/// `/hosts/{name}/api/upload` (backlog #494): a file for a far session's
/// agent, saved on that host, whose path comes back. The far host checks its
/// own token and keeps its own size limit; this one only stops a body too big
/// for any host before it goes.
async fn host_proxy_upload(
    State(app): State<Arc<App>>,
    Path(name): Path<String>,
    headers: HeaderMap,
    Query(q): Query<UploadQuery>,
    body: axum::body::Body,
) -> Response {
    let at = match far_for_browser(&app, &name, &headers).await {
        Ok(at) => at,
        Err(res) => return *res,
    };
    let Ok(bytes) = axum::body::to_bytes(body, UPLOAD_MAX).await else {
        return too_large();
    };
    let token = far_token_header(&headers);
    far_answer(
        &name,
        at,
        hostproxy::upload(at, &q.name, &token, bytes).await,
    )
}

/// `/api/watching`: the hosts whose notices this server relays as pushes.
async fn watching_route(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if device(&app, &headers).is_none() {
        return unpaired();
    }
    let hosts: Vec<String> = app.store.watch_tokens().into_keys().collect();
    Json(serde_json::json!({ "hosts": hosts })).into_response()
}

/// The device the subprotocol header's `bearer.<token>` stands for.
fn bearer_device(app: &App, protocols: &str, dev_ok: bool) -> Option<auth::Device> {
    let token = protocols
        .split(',')
        .find_map(|p| p.trim().strip_prefix("bearer."))
        .unwrap_or("");
    token_device(app, token, dev_ok)
}

/// Upgraded only to close with 4401: a refused handshake looks like a network
/// drop to the browser, and the app must tell "pair again" apart.
fn close_unpaired(upgrade: WebSocketUpgrade) -> Response {
    upgrade
        .protocols([SUBPROTOCOL])
        .on_upgrade(|mut ws| async move {
            let close = axum::extract::ws::CloseFrame {
                code: CLOSE_UNPAIRED,
                reason: "pair this device first".into(),
            };
            let _ = ws.send(Message::Close(Some(close))).await;
        })
}

/// The device `token` stands for. `dev_ok`: the development token counts on a
/// development daemon (never on the host listener, where it's public).
fn token_device(app: &App, token: &str, dev_ok: bool) -> Option<auth::Device> {
    if token == auth::DEV_TOKEN && !dev_ok {
        return None;
    }
    app.check(token)
}

/// The bridge for the device whose token the subprotocol header carries; a
/// refusal closes with 4401. `dev_ok`: the development token counts (never on
/// the host listener).
fn bridge_for(
    app: Arc<App>,
    headers: &HeaderMap,
    upgrade: WebSocketUpgrade,
    dev_ok: bool,
) -> Response {
    let protocols = headers
        .get(header::SEC_WEBSOCKET_PROTOCOL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let Some(device) = bearer_device(&app, protocols, dev_ok) else {
        return close_unpaired(upgrade);
    };
    upgrade
        .protocols([SUBPROTOCOL])
        .on_upgrade(move |ws| async move {
            let mut presence = Presence {
                app,
                visible: false,
            };
            if let Err(e) = bridge(ws, &mut presence, Scope::Full).await {
                tracing::debug!(device = device.name, "bridge ended: {e:#}");
            }
        })
}

/// A browser's Origin must be this server, however a proxy in front names it.
fn same_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        // Not a browser; the token still has to match.
        return true;
    };
    let host = origin.split("://").nth(1).unwrap_or("");
    ["x-forwarded-host", "host"].iter().any(|h| {
        headers
            .get(*h)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.split(',').any(|v| v.trim() == host))
    })
}

/// Messages a browser may not send: switching the daemon's binary, posing as an
/// agent's hooks, and taking a backlog item (or adding one taken), which links
/// the session the caller runs in: here that's `valk web`'s own, if it was started
/// in one.
///
/// Docs: the web app reads with `OpenDoc`, by the key a list gave
/// out, never by path, and writes nothing. `ReadDoc` takes a path and gives an
/// id-less doc an id (a write into the user's file), so it's the CLI's only.
/// Comments (§6) go through: they're the user's, kept beside the doc, not in it.
/// So do the editor's save, restore and delete (§7), by key, which the daemon
/// takes from a human only. `WriteDoc`, `EditDoc` and `SavePlan` are the agents' path, and
/// moving the folder is the CLI's.
///
/// A session's markdown and text files are read by session and
/// path, with every check in the daemon.
fn allowed(msg: &ClientMsg) -> bool {
    !matches!(
        msg,
        ClientMsg::Upgrade { .. }
            | ClientMsg::Hook { .. }
            | ClientMsg::Clients { .. }
            | ClientMsg::TakeItem { .. }
            | ClientMsg::AddItem { take: true, .. }
            | ClientMsg::ReadDoc { .. }
            | ClientMsg::WriteDoc { .. }
            | ClientMsg::EditDoc { .. }
            | ClientMsg::SavePlan { .. }
            | ClientMsg::DocsRoot { root: Some(_), .. }
            | ClientMsg::ShowPictures { .. }
    )
}

/// What a watch link may send (ADR-0026 §5): its hello, the queue and notice
/// streams, without counting as someone who sees a notice, and when you last
/// typed here, so it pushes only once you're away from this machine too. No
/// screen, no input, nothing that changes anything.
fn watch_allowed(msg: &ClientMsg) -> bool {
    matches!(
        msg,
        ClientMsg::Hello { .. }
            | ClientMsg::WatchQueue { .. }
            | ClientMsg::WatchNotices { shows: false, .. }
            | ClientMsg::Presence { .. }
    )
}

/// Whether one connected app is on screen; it stops counting when it disconnects.
struct Presence {
    app: Arc<App>,
    visible: bool,
}

impl Presence {
    fn set(&mut self, visible: bool) {
        if visible != self.visible {
            self.visible = visible;
            if visible {
                self.app.visible.fetch_add(1, Ordering::Relaxed);
            } else {
                self.app.visible.fetch_sub(1, Ordering::Relaxed);
            }
        }
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        self.set(false);
    }
}

/// The app's own messages to `valk web`, which never reach the daemon.
#[derive(Debug, PartialEq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum WebNotice {
    /// Whether this app is on screen, which holds back notifications.
    Visible { visible: bool },
    /// Follow this session's agent transcript (`null`: stop; DESIGN §8.7), or
    /// with `past`, read an ended chat's once (backlog #498).
    Chat {
        session: Option<SessionId>,
        #[serde(default)]
        #[cfg_attr(test, ts(optional))]
        past: Option<String>,
    },
    /// Follow these sessions' transcripts too, for the board (backlog #378): each
    /// comes as `board_chat`, apart from the one `chat` follows. An empty list
    /// stops them.
    FollowBoard { sessions: Vec<SessionId> },
}

/// What `valk web` sends the app of its own, beside the daemon's frames.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum WebMsg {
    /// The followed session's chat (`WebNotice::Chat`).
    Chat(chat::ChatUpdate),
    /// A chat on the board (`WebNotice::FollowBoard`).
    BoardChat(chat::ChatUpdate),
}

/// What `valk web` adds to the daemon's hello: the build of the app it serves
/// (web/src/lib/build.ts), and the protocol that build speaks (lib/protocol.ts).
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct WebHello {
    pub web: String,
    pub app_protocol: u32,
}

/// The daemon's hello, as the app gets it: with the build this server embeds, the
/// protocol that build speaks (the app keeps no copy of its own, so the two can't
/// drift), and without the daemon's binary, which is this machine's business.
fn stamp_hello(frame: &mut serde_json::Value) {
    if frame["t"] != "ok" || frame["reply"]["t"] != "hello" {
        return;
    }
    let stamp = WebHello {
        web: BUILD.to_string(),
        app_protocol: valkyrie_proto::PROTOCOL,
    };
    if let Some(reply) = frame["reply"].as_object_mut() {
        reply.remove("exe");
        if let Ok(serde_json::Value::Object(stamp)) = serde_json::to_value(stamp) {
            reply.extend(stamp);
        }
    }
}

/// One daemon connection per browser connection; frames pass through as JSON,
/// except the app's own messages (`WebNotice`), which stay here.
/// Bridges one browser (or, with `Scope::Watch`, another host's web server
/// following this one) to the daemon.
async fn bridge(mut ws: WebSocket, presence: &mut Presence, scope: Scope) -> Result<()> {
    let socket = presence.app.socket.clone();
    let stream = valkyrie_proto::ipc::connect(&socket)
        .await
        .with_context(|| format!("connect {}", socket.display()))?;
    let (from_daemon, mut to_daemon) = tokio::io::split(stream);
    let mut from_daemon = DaemonFrames::new(from_daemon);
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let (chat_tx, mut chat_rx) = tokio::sync::mpsc::channel::<chat::ChatUpdate>(16);
    // Held only to stop the task when replaced or when the browser leaves.
    let mut _chat: Option<AbortOnDrop> = None;
    // The board's, on a channel of their own: replacing the open chat drains
    // its channel, which must not take the board's updates with it.
    let (board_tx, mut board_rx) = tokio::sync::mpsc::channel::<chat::ChatUpdate>(16);
    let mut board: std::collections::HashMap<SessionId, AbortOnDrop> = Default::default();
    loop {
        tokio::select! {
            msg = ws.recv() => {
                let text = match msg {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Close(_))) | None => return Ok(()),
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => return Err(e.into()),
                };
                let value: serde_json::Value = match serde_json::from_str(&text) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                // A watch link says nothing of a screen and follows no chat.
                match serde_json::from_value::<WebNotice>(value.clone()).ok().filter(|_| scope == Scope::Full) {
                    Some(WebNotice::Visible { visible }) => {
                        presence.set(visible);
                        continue;
                    }
                    Some(WebNotice::Chat { session, past }) => {
                        // The old one stops first, so its messages can't follow the new one's.
                        _chat = None;
                        while chat_rx.try_recv().is_ok() {}
                        if let Some(session) = session {
                            let task = chat::follow(socket.clone(), session, chat_tx.clone());
                            _chat = Some(AbortOnDrop(tokio::spawn(task)));
                        } else if let Some(key) = past {
                            let task = chat::follow_past(socket.clone(), key, chat_tx.clone());
                            _chat = Some(AbortOnDrop(tokio::spawn(task)));
                        }
                        continue;
                    }
                    Some(WebNotice::FollowBoard { sessions }) => {
                        // Those taken off stop; those put on start, each from a
                        // fresh load; the rest carry on.
                        board.retain(|id, _| sessions.contains(id));
                        for id in sessions.into_iter().take(valkyrie_proto::BOARD_MAX) {
                            board.entry(id).or_insert_with(|| {
                                let task = chat::follow(socket.clone(), id, board_tx.clone());
                                AbortOnDrop(tokio::spawn(task))
                            });
                        }
                        continue;
                    }
                    None => {}
                }
                match serde_json::from_value::<ClientMsg>(value.clone()) {
                    Ok(msg) if allowed(&msg) && (scope == Scope::Full || watch_allowed(&msg)) => {
                        let mut value = value;
                        // Only `valk web` itself says which build it is.
                        if let ClientMsg::Hello { .. } = msg
                            && let Some(hello) = value.as_object_mut()
                        {
                            hello.remove("client");
                        }
                        write_frame(&mut to_daemon, &value).await?
                    }
                    _ => {
                        let refusal = serde_json::json!({
                            "t": "err",
                            "req": value["req"],
                            "message": "not allowed from the web app",
                        });
                        ws.send(Message::Text(refusal.to_string().into())).await?;
                    }
                }
            }
            frame = from_daemon.next() => {
                match frame? {
                    Some(mut frame) => {
                        stamp_hello(&mut frame);
                        ws.send(Message::Text(frame.to_string().into())).await?
                    }
                    None => {
                        let _ = ws.send(Message::Close(None)).await;
                        return Ok(());
                    }
                }
            }
            Some(update) = chat_rx.recv() => {
                let update = serde_json::to_string(&WebMsg::Chat(update))?;
                ws.send(Message::Text(update.into())).await?;
            }
            Some(update) = board_rx.recv() => {
                // One taken off since it was sent is dropped here.
                if board.contains_key(&update.session) {
                    let update = serde_json::to_string(&WebMsg::BoardChat(update))?;
                    ws.send(Message::Text(update.into())).await?;
                }
            }
            _ = ping.tick() => ws.send(Message::Ping(Vec::new().into())).await?,
        }
    }
}

/// The daemon's side of the bridge, read in a task of its own. `read_frame` is
/// two reads, and a `select!` that drops it between them would lose the
/// stream's place; a channel's `recv` can be dropped safely.
struct DaemonFrames {
    rx: tokio::sync::mpsc::Receiver<Result<serde_json::Value>>,
    _reader: AbortOnDrop,
}

impl DaemonFrames {
    fn new<R: tokio::io::AsyncRead + Unpin + Send + 'static>(mut r: R) -> Self {
        let (tx, rx) = tokio::sync::mpsc::channel(16);
        let reader = tokio::spawn(async move {
            loop {
                let frame = match read_frame(&mut r).await {
                    Ok(Some(frame)) => Ok(frame),
                    Ok(None) => return,
                    Err(e) => Err(e),
                };
                let failed = frame.is_err();
                if tx.send(frame).await.is_err() || failed {
                    return;
                }
            }
        });
        Self {
            rx,
            _reader: AbortOnDrop(reader),
        }
    }

    /// The next frame; `None` when the daemon hangs up.
    async fn next(&mut self) -> Result<Option<serde_json::Value>> {
        self.rx.recv().await.transpose()
    }
}

/// A task that ends with its owner.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The app's files; any other path is the app itself (it routes in the browser).
async fn asset(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let (file, path) = match DIST.get_file(path) {
        Some(file) if !path.is_empty() => (file, path),
        _ => match DIST.get_file("index.html") {
            Some(file) => (file, "index.html"),
            None => return StatusCode::NOT_FOUND.into_response(),
        },
    };
    let mut response = file.contents().into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(path)),
    );
    // Hashed build files never change; the rest must be checked on every load.
    let cache = if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; connect-src 'self'; img-src 'self' data:; \
             style-src 'self' 'unsafe-inline'; frame-ancestors 'none'",
        ),
    );
    response
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "webp" => "image/webp",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "wasm" => "application/wasm",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Backlog #641.
    #[test]
    fn a_phone_needs_a_way_in_to_an_address_only_this_machine_opens() {
        for local in [
            "http://127.0.0.1:8790",
            "http://127.0.1.1:8790/",
            "http://localhost:8790",
            "http://[::1]:8790",
        ] {
            let help = phone_help(local).unwrap_or_else(|| panic!("{local}: no help"));
            assert!(help.contains("install Tailscale"), "{help}");
        }
        for every in ["http://0.0.0.0:8790", "http://[::]:8790"] {
            let help = phone_help(every).unwrap_or_else(|| panic!("{every}: no help"));
            assert!(help.contains("set the phone URL"), "{help}");
        }
        for reachable in [
            "https://thor.tail1.ts.net",
            "http://192.168.1.20:8790",
            "http://100.101.102.103:8790",
            "https://localhost.example.com",
        ] {
            assert_eq!(phone_help(reachable), None, "{reachable}");
        }
    }

    #[test]
    fn the_apps_own_messages_keep_their_wire_shape() {
        // web/src/web.gen.ts is generated from these types; this pins the JSON
        // the bridge reads and writes to what that file says.
        let notice = |v: serde_json::Value| serde_json::from_value::<WebNotice>(v).ok();
        assert_eq!(
            notice(serde_json::json!({"t": "visible", "visible": true})),
            Some(WebNotice::Visible { visible: true })
        );
        assert_eq!(
            notice(serde_json::json!({"t": "chat", "session": 7})),
            Some(WebNotice::Chat {
                session: Some(7),
                past: None
            })
        );
        assert_eq!(
            notice(serde_json::json!({"t": "chat", "session": null, "past": "1-2"})),
            Some(WebNotice::Chat {
                session: None,
                past: Some("1-2".into())
            })
        );
        assert_eq!(
            notice(serde_json::json!({"t": "chat", "session": null})),
            Some(WebNotice::Chat {
                session: None,
                past: None
            })
        );
        assert_eq!(
            notice(serde_json::json!({"t": "follow_board", "sessions": [3, 9]})),
            Some(WebNotice::FollowBoard {
                sessions: vec![3, 9]
            })
        );
        assert_eq!(notice(serde_json::json!({"t": "list", "req": 1})), None);

        let update = chat::ChatUpdate {
            session: 3,
            past: None,
            items: Vec::new(),
            reset: true,
            more: false,
            missing: true,
            gone: false,
        };
        assert_eq!(
            serde_json::to_value(WebMsg::Chat(update.clone())).unwrap(),
            serde_json::json!({"t": "chat", "session": 3, "items": [], "reset": true, "missing": true})
        );
        assert_eq!(
            serde_json::to_value(WebMsg::BoardChat(update)).unwrap(),
            serde_json::json!({"t": "board_chat", "session": 3, "items": [], "reset": true, "missing": true})
        );
    }

    #[tokio::test]
    async fn daemon_frames_survive_a_select_that_keeps_dropping_them() {
        use tokio::io::AsyncWriteExt;
        const FRAMES: u64 = 200;
        let (mut daemon, web) = tokio::io::duplex(64);
        tokio::spawn(async move {
            for n in 0..FRAMES {
                let frame = valkyrie_proto::codec::encode(&serde_json::json!({ "n": n })).unwrap();
                // Arriving a few bytes at a time, so a read often waits mid-frame.
                for chunk in frame.chunks(3) {
                    daemon.write_all(chunk).await.unwrap();
                    tokio::task::yield_now().await;
                }
            }
        });
        let mut frames = DaemonFrames::new(web);
        let got = tokio::time::timeout(Duration::from_secs(10), async {
            let mut got = Vec::new();
            loop {
                // Stands in for the browser, chat and ping arms winning the race.
                tokio::select! {
                    frame = frames.next() => match frame.unwrap() {
                        Some(frame) => got.push(frame["n"].as_u64().unwrap()),
                        None => return got,
                    },
                    _ = tokio::task::yield_now() => {}
                }
            }
        })
        .await
        .expect("frames stopped arriving");
        assert_eq!(got, (0..FRAMES).collect::<Vec<_>>());
    }

    #[test]
    fn hello_tells_the_app_its_protocol_and_hides_the_exe() {
        let mut hello = serde_json::json!({
            "t": "ok", "req": 1,
            "reply": { "t": "hello", "protocol": 7, "exe": "/home/me/valk" },
        });
        stamp_hello(&mut hello);
        assert_eq!(hello["reply"]["app_protocol"], valkyrie_proto::PROTOCOL);
        assert_eq!(hello["reply"]["web"], BUILD.as_str());
        assert_eq!(hello["reply"]["protocol"], 7, "the daemon's own stays");
        assert!(hello["reply"].get("exe").is_none());

        let mut other = serde_json::json!({ "t": "ok", "req": 2, "reply": { "t": "sessions" } });
        stamp_hello(&mut other);
        assert!(other["reply"].get("app_protocol").is_none());
    }

    #[test]
    fn origin_must_be_this_server() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("127.0.0.1:8790"));
        assert!(same_origin(&h), "no Origin: not a browser");
        h.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:8790"),
        );
        assert!(same_origin(&h));
        h.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.example"),
        );
        assert!(!same_origin(&h));
        // Behind tailscale serve, the public name arrives as the forwarded host.
        h.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://thor.example.ts.net"),
        );
        h.insert(
            "x-forwarded-host",
            HeaderValue::from_static("thor.example.ts.net"),
        );
        assert!(same_origin(&h));
    }

    /// ADR-0010: the dev token is good only while the daemon says it is a
    /// development one; paired devices are unaffected either way.
    #[test]
    fn the_dev_token_works_only_on_a_dev_daemon() {
        let dir = std::env::temp_dir().join(format!("valk-web-dev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = auth::Store::open(&dir).unwrap();
        let paired = store.pair(&store.new_code().unwrap(), "phone").unwrap();
        let app = App {
            store,
            socket: dir.join("d.sock"),
            listen: "127.0.0.1:8790".parse().unwrap(),
            push: None,
            visible: AtomicUsize::new(0),
            upgraded: tokio::sync::Notify::new(),
            upgraded_to: std::sync::Mutex::default(),
            dev: AtomicBool::new(false),
            hosts: host::Allowed::new(None, None),
            far: Box::new(|_| unreachable!("no hosts in this test")),
            badges: Default::default(),
            resend: Default::default(),
            relay_wake: tokio::sync::Notify::new(),
            pastes: dir.join("pastes"),
            _scratch: Some(Scratch(dir.clone())),
        };
        assert!(
            app.check(auth::DEV_TOKEN).is_none(),
            "before the daemon says so"
        );
        assert!(app.check(&paired).is_some());
        app.set_dev(true);
        assert_eq!(app.check(auth::DEV_TOKEN).unwrap().name, "dev");
        assert!(app.check("dev-token ").is_none(), "only the exact token");
        assert!(app.check(&paired).is_some());
        app.set_dev(false);
        assert!(
            app.check(auth::DEV_TOKEN).is_none(),
            "once the daemon is gone"
        );
        assert!(
            app.store.devices().iter().all(|d| d.name != "dev"),
            "never written as a device"
        );
    }

    /// The host listener never takes the development token, even on a
    /// development daemon (which never opens one anyway); paired devices pass.
    #[test]
    fn the_host_listener_refuses_the_dev_token() {
        let app = test_app("hostdev");
        let paired = app
            .store
            .pair(&app.store.new_code().unwrap(), "phone")
            .unwrap();
        app.set_dev(true);
        assert!(token_device(&app, auth::DEV_TOKEN, true).is_some());
        assert!(token_device(&app, auth::DEV_TOKEN, false).is_none());
        assert!(token_device(&app, &paired, false).is_some());
        assert!(token_device(&app, "nonsense", false).is_none());
    }

    /// Over the host listener only `/ws` and `/api/pair` answer, `/ws` without
    /// an Origin check, and a device paired there is named for the machine it
    /// came through.
    #[tokio::test]
    async fn the_host_listener_serves_the_bridge_and_pairing_only() {
        use axum::extract::connect_info::MockConnectInfo;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let app = Arc::new(test_app("hostroutes"));
        let code = app.store.new_code().unwrap();
        let node = hostlisten::Node {
            addr: "100.64.0.9:41000".parse().unwrap(),
            name: "box".into(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let routes = host_router(app.clone()).layer(MockConnectInfo(node));
        tokio::spawn(async move { axum::serve(listener, routes).await });
        let ask = |req: String| async move {
            let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
            tcp.write_all(req.as_bytes()).await.unwrap();
            let mut out = vec![0; 4096];
            let n = tcp.read(&mut out).await.unwrap();
            String::from_utf8_lossy(&out[..n]).into_owned()
        };
        let body = format!(r#"{{"code":"{code}","name":" phone "}}"#);
        let paired = ask(format!(
            "POST /api/pair HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
        assert!(paired.starts_with("HTTP/1.1 200"), "{paired}");
        assert!(
            app.store
                .devices()
                .iter()
                .any(|d| d.name == "phone via box")
        );
        // The page isn't this host's, so no Origin check: the handshake goes on
        // (and a missing token closes it with 4401, not a refusal).
        let ws = ask(
            "GET /ws HTTP/1.1\r\nHost: x\r\nOrigin: http://home.example\r\n\
             Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
                .into(),
        )
        .await;
        assert!(ws.starts_with("HTTP/1.1 101"), "{ws}");
        // Nothing else: not the app, not the API.
        for path in ["/", "/api/code"] {
            let r = ask(format!(
                "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
            ))
            .await;
            assert!(
                r.starts_with("HTTP/1.1 404") || r.starts_with("HTTP/1.1 405"),
                "{path}: {r}"
            );
        }
    }

    /// A far host's `/ws` for the proxy tests: refuses (4401) unless the
    /// handshake carries `bearer.far-token`, then says hello and echoes back
    /// each text frame with "far: " in front.
    async fn fake_far_host() -> SocketAddr {
        async fn far_ws(headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
            let protocols = headers
                .get(header::SEC_WEBSOCKET_PROTOCOL)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_owned();
            upgrade
                .protocols([SUBPROTOCOL])
                .on_upgrade(move |mut ws| async move {
                    if !protocols.split(',').any(|p| p.trim() == "bearer.far-token") {
                        let close = axum::extract::ws::CloseFrame {
                            code: CLOSE_UNPAIRED,
                            reason: "pair this device first".into(),
                        };
                        let _ = ws.send(Message::Close(Some(close))).await;
                        return;
                    }
                    let _ = ws.send(Message::Text("hello from far".into())).await;
                    while let Some(Ok(Message::Text(t))) = ws.recv().await {
                        let _ = ws.send(Message::Text(format!("far: {t}").into())).await;
                    }
                })
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let routes = Router::new().route("/ws", get(far_ws));
        tokio::spawn(async move { axum::serve(listener, routes).await });
        addr
    }

    /// A browser's WebSocket to the home server's `path`, with these subprotocols.
    pub(crate) async fn browser(
        home: SocketAddr,
        path: &str,
        protocols: &str,
    ) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>
    {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut req = format!("ws://{home}{path}").into_client_request().unwrap();
        req.headers_mut()
            .insert(header::SEC_WEBSOCKET_PROTOCOL, protocols.parse().unwrap());
        tokio_tungstenite::connect_async(req).await.unwrap().0
    }

    /// The next text frame, or the close code.
    pub(crate) async fn next_frame(
        ws: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    ) -> Result<String, u16> {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::Message as T;
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .expect("a frame in time");
            match msg {
                Some(Ok(T::Text(t))) => return Ok(t.as_str().to_owned()),
                Some(Ok(T::Close(c))) => return Err(c.map_or(1005, |c| c.code.into())),
                Some(Ok(_)) => continue,
                other => panic!("ended without a close: {other:?}"),
            }
        }
    }

    pub(crate) fn proxy_app(name: &str, far: hostproxy::Locate) -> (App, String) {
        let mut app = test_app(name);
        let token = app
            .store
            .pair(&app.store.new_code().unwrap(), "phone")
            .unwrap();
        app.far = far;
        (app, token)
    }

    /// `/hosts/{name}/ws` pipes frames both ways to the far host's `/ws`, with
    /// the far token passed on as that host's bearer; a far refusal comes back
    /// as 4411, not home's 4401.
    #[tokio::test]
    async fn the_host_proxy_pipes_frames_both_ways() {
        use futures_util::SinkExt;
        let far = fake_far_host().await;
        let (app, home) = proxy_app(
            "proxypipe",
            Box::new(move |name| {
                assert_eq!(name, "box");
                Ok(far)
            }),
        );
        let addr = serve(app).await;
        let mut ws = browser(
            addr,
            "/hosts/box/ws",
            &format!("valk.v1, bearer.{home}, host.far-token"),
        )
        .await;
        assert_eq!(next_frame(&mut ws).await.unwrap(), "hello from far");
        ws.send("ping one".into()).await.unwrap();
        assert_eq!(next_frame(&mut ws).await.unwrap(), "far: ping one");
        ws.send("ping two".into()).await.unwrap();
        assert_eq!(next_frame(&mut ws).await.unwrap(), "far: ping two");

        let mut wrong = browser(
            addr,
            "/hosts/box/ws",
            &format!("valk.v1, bearer.{home}, host.someone-elses"),
        )
        .await;
        assert_eq!(
            next_frame(&mut wrong).await,
            Err(hostproxy::CLOSE_FAR_UNPAIRED)
        );
    }

    /// A bad home token is refused with 4401 before any far host is looked up,
    /// and a cross-origin page gets no handshake at all.
    #[tokio::test]
    async fn the_host_proxy_refuses_a_bad_home_token() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (app, _) = proxy_app(
            "proxytoken",
            Box::new(|_| panic!("looked up a host for a refused device")),
        );
        let addr = serve(app).await;
        for protocols in [
            "valk.v1, bearer.nonsense, host.far-token",
            "valk.v1, host.far-token",
        ] {
            let mut ws = browser(addr, "/hosts/box/ws", protocols).await;
            assert_eq!(
                next_frame(&mut ws).await,
                Err(CLOSE_UNPAIRED),
                "{protocols}"
            );
        }
        let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "GET /hosts/box/ws HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://evil.example\r\n\
             Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        );
        tcp.write_all(req.as_bytes()).await.unwrap();
        let mut out = vec![0; 1024];
        let n = tcp.read(&mut out).await.unwrap();
        let head = String::from_utf8_lossy(&out[..n]);
        assert!(head.starts_with("HTTP/1.1 403"), "{head}");
    }

    /// A host that isn't one of the user's own machines closes with the
    /// lookup's code, and the pipe never opens.
    #[tokio::test]
    async fn the_host_proxy_refuses_a_foreign_node() {
        let (app, home) = proxy_app(
            "proxyforeign",
            Box::new(|name| {
                let hosts = hostproxy::parse_hosts("theirs");
                let status = serde_json::json!({
                    "Self": {"UserID": 1, "TailscaleIPs": ["100.64.0.1"]},
                    "User": {"1": {"LoginName": "me@example.com"},
                             "2": {"LoginName": "them@example.com"}},
                    "Peer": {"k": {"DNSName": "theirs.tail1.ts.net.", "UserID": 2,
                                   "TailscaleIPs": ["100.64.0.6"]}},
                });
                hostproxy::locate(&hosts, &status, name)
            }),
        );
        let addr = serve(app).await;
        let protocols = format!("valk.v1, bearer.{home}, host.far-token");
        let mut ws = browser(addr, "/hosts/theirs/ws", &protocols).await;
        assert_eq!(next_frame(&mut ws).await, Err(hostproxy::CLOSE_NOT_YOURS));
        let mut ws = browser(addr, "/hosts/nobody/ws", &protocols).await;
        assert_eq!(next_frame(&mut ws).await, Err(hostproxy::CLOSE_NOT_LISTED));
    }

    /// A far host's `/api/pair` for the proxy-pairing tests: answers code
    /// "far-code" with a token, anything else with a 403, as `pair` does.
    async fn fake_far_pair() -> SocketAddr {
        async fn far_pair(Json(req): Json<PairRequest>) -> Response {
            if req.code != "far-code" {
                return (StatusCode::FORBIDDEN, "no such code").into_response();
            }
            let token = format!("far-token-for-{}", req.name);
            // A host that makes watch links sends one when asked (#456).
            let watch = req.watch.then_some("far-watch");
            Json(serde_json::json!({ "token": token, "watch": watch })).into_response()
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let routes = Router::new().route("/api/pair", post(far_pair));
        tokio::spawn(async move { axum::serve(listener, routes).await });
        addr
    }

    /// A POST of `body` to the home server's `path`, as a browser on it sends
    /// one, with `extra` headers; the status and body that come back.
    pub(crate) async fn post_json(
        addr: SocketAddr,
        path: &str,
        extra: &str,
        body: &str,
    ) -> (u16, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "POST {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n\
             {extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        tcp.write_all(req.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        tcp.read_to_end(&mut out).await.unwrap();
        let out = String::from_utf8_lossy(&out).into_owned();
        let code = out[9..12].parse().unwrap();
        let body = out.split_once("\r\n\r\n").map_or("", |(_, b)| b).to_owned();
        (code, body)
    }

    /// `/hosts/{name}/api/pair` posts the browser's body to the far host's
    /// `/api/pair` and hands its answer back untouched, a refusal as well.
    #[tokio::test]
    async fn the_host_proxy_pairs_with_the_far_host() {
        let far = fake_far_pair().await;
        let (app, home) = proxy_app(
            "proxypair",
            Box::new(move |name| {
                assert_eq!(name, "box");
                Ok(far)
            }),
        );
        let addr = serve(app).await;
        let bearer = format!("Authorization: Bearer {home}\r\n");
        let (code, body) = post_json(
            addr,
            "/hosts/box/api/pair",
            &bearer,
            r#"{"code":"far-code","name":"phone"}"#,
        )
        .await;
        assert_eq!(code, 200, "{body}");
        // The watch link it asked for stays here; the browser never sees it.
        assert_eq!(body, r#"{"token":"far-token-for-phone"}"#);
        let kept = auth::Store::open(
            &std::env::temp_dir().join(format!("valk-web-proxypair-{}", std::process::id())),
        )
        .unwrap()
        .watch_tokens();
        assert_eq!(kept.get("box").map(String::as_str), Some("far-watch"));
        let (code, body) = post_json(
            addr,
            "/hosts/box/api/pair",
            &bearer,
            r#"{"code":"wrong","name":"phone"}"#,
        )
        .await;
        assert_eq!((code, body.as_str()), (403, "no such code"));
    }

    /// No home token, a bad one or a cross-origin page: refused before any far
    /// host is looked up.
    #[tokio::test]
    async fn the_host_proxy_pairing_wants_a_home_token() {
        let (app, home) = proxy_app(
            "proxypairtoken",
            Box::new(|_| panic!("looked up a host for a refused device")),
        );
        let addr = serve(app).await;
        let body = r#"{"code":"far-code","name":"phone"}"#;
        for (extra, want) in [
            (String::new(), 401),
            ("Authorization: Bearer nonsense\r\n".into(), 401),
            (
                format!("Authorization: Bearer {home}\r\nOrigin: http://evil.example\r\n"),
                403,
            ),
        ] {
            let (code, _) = post_json(addr, "/hosts/box/api/pair", &extra, body).await;
            assert_eq!(code, want, "{extra}");
        }
    }

    /// A host that isn't the user's own, or isn't listed, gets no POST.
    #[tokio::test]
    async fn the_host_proxy_pairing_refuses_a_foreign_node() {
        let (app, home) = proxy_app(
            "proxypairforeign",
            Box::new(|name| {
                let hosts = hostproxy::parse_hosts("theirs");
                let status = serde_json::json!({
                    "Self": {"UserID": 1, "TailscaleIPs": ["100.64.0.1"]},
                    "User": {"1": {"LoginName": "me@example.com"},
                             "2": {"LoginName": "them@example.com"}},
                    "Peer": {"k": {"DNSName": "theirs.tail1.ts.net.", "UserID": 2,
                                   "TailscaleIPs": ["100.64.0.6"]}},
                });
                hostproxy::locate(&hosts, &status, name)
            }),
        );
        let addr = serve(app).await;
        let bearer = format!("Authorization: Bearer {home}\r\n");
        let body = r#"{"code":"far-code","name":"phone"}"#;
        let (code, _) = post_json(addr, "/hosts/theirs/api/pair", &bearer, body).await;
        assert_eq!(code, 403);
        let (code, _) = post_json(addr, "/hosts/nobody/api/pair", &bearer, body).await;
        assert_eq!(code, 404);
    }

    /// A daemon on `app`'s socket for the host listener's tests: it answers
    /// `hello`, `presence` and anything else with `done`, sends each connection
    /// `after_watch` once it asks for the queue, and records every message's `t`.
    #[cfg(unix)]
    pub(crate) fn fake_daemon(
        app: &App,
        after_watch: Vec<valkyrie_proto::ServerMsg>,
    ) -> Arc<std::sync::Mutex<Vec<String>>> {
        use valkyrie_proto::{Reply, ServerMsg};
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let listener = tokio::net::UnixListener::bind(&app.socket).unwrap();
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (log, after_watch) = (log.clone(), after_watch.clone());
                tokio::spawn(async move {
                    let (mut rd, mut wr) = tokio::io::split(stream);
                    while let Ok(Some(msg)) = read_frame::<_, serde_json::Value>(&mut rd).await {
                        let t = msg["t"].as_str().unwrap_or("").to_owned();
                        log.lock().unwrap().push(t.clone());
                        let req = msg["req"].as_u64().unwrap_or(0);
                        let reply = match t.as_str() {
                            "hello" => Reply::Hello {
                                protocol: valkyrie_proto::PROTOCOL,
                                generation: 0,
                                boot: 1,
                                dev: false,
                                exe: None,
                                binary: None,
                                version: Some("test".into()),
                            },
                            "presence" => Reply::Presence { last_ms: 0 },
                            _ => Reply::Done,
                        };
                        let ok = ServerMsg::Ok { req, reply };
                        if write_frame(&mut wr, &ok).await.is_err() {
                            return;
                        }
                        if t == "watch_queue" {
                            for push in &after_watch {
                                let _ = write_frame(&mut wr, push).await;
                            }
                        }
                    }
                });
            }
        });
        seen
    }

    /// `app`'s host listener routes on a free port, with every caller the node
    /// `home`; its address.
    pub(crate) async fn serve_host(app: Arc<App>) -> SocketAddr {
        use axum::extract::connect_info::MockConnectInfo;
        let node = hostlisten::Node {
            addr: "100.64.0.1:41000".parse().unwrap(),
            name: "home".into(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let routes = host_router(app).layer(MockConnectInfo(node));
        tokio::spawn(async move { axum::serve(listener, routes).await });
        addr
    }

    /// A GET of the server's `path` with `extra` headers; the status and body.
    pub(crate) async fn get_req(addr: SocketAddr, path: &str, extra: &str) -> (u16, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req =
            format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n{extra}Connection: close\r\n\r\n");
        tcp.write_all(req.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        tcp.read_to_end(&mut out).await.unwrap();
        let out = String::from_utf8_lossy(&out).into_owned();
        let code = out[9..12].parse().unwrap();
        let body = out.split_once("\r\n\r\n").map_or("", |(_, b)| b).to_owned();
        (code, body)
    }

    /// A far app with a paired phone: its full token and a watch link's token.
    pub(crate) fn far_with_tokens(name: &str) -> (Arc<App>, String, String) {
        let app = test_app(name);
        let full = app
            .store
            .pair(&app.store.new_code().unwrap(), "phone")
            .unwrap();
        let device = app.store.check(&full).unwrap();
        let watch = app.store.new_watch("home", &device).unwrap();
        (Arc::new(app), full, watch)
    }

    /// Over the host listener (#494), `/api/review/{id}` and `/api/upload` take
    /// a full device's token only: a watch link, the development token or none
    /// is refused before the daemon or the disk is touched.
    #[tokio::test]
    async fn the_host_listener_reviews_and_uploads_for_full_devices_only() {
        let (app, full, watch) = far_with_tokens("hostreview");
        let addr = serve_host(app.clone()).await;
        let bearer = |t: &str| format!("Authorization: Bearer {t}\r\n");
        for extra in [bearer(&watch), bearer(auth::DEV_TOKEN), String::new()] {
            let (code, _) = get_req(addr, "/api/review/3", &extra).await;
            assert_eq!(code, 401, "review with {extra}");
            let (code, _) = post_json(addr, "/api/upload?name=a.txt", &extra, "hi").await;
            assert_eq!(code, 401, "upload with {extra}");
        }
        assert!(!app.pastes.exists(), "nothing saved for a refused token");
        // A full device gets to the daemon (none runs here) and the disk.
        let (code, body) = get_req(addr, "/api/review/3", &bearer(&full)).await;
        assert_eq!(code, 502, "{body}");
        assert!(body.starts_with("daemon:"), "{body}");
        let (code, body) = post_json(addr, "/api/upload?name=a.txt", &bearer(&full), "hi").await;
        assert_eq!(code, 200, "{body}");
        let path: serde_json::Value = serde_json::from_str(&body).unwrap();
        let path = std::path::PathBuf::from(path["path"].as_str().unwrap());
        assert!(path.starts_with(&app.pastes), "{path:?}");
        assert_eq!(std::fs::read_to_string(path).unwrap(), "hi");
    }

    /// `/hosts/{name}/api/review/{id}` and `/api/upload` (#494) go to the far
    /// host's listener with `X-Valk-Host-Token` as its bearer, and its answer
    /// comes back: the file lands on the far machine, and the far host's
    /// refusal of a watch link (or no far token) comes back as its 401.
    #[tokio::test]
    async fn the_host_proxy_reviews_and_uploads_on_the_far_host() {
        let (far, full, watch) = far_with_tokens("proxyreviewfar");
        let at = serve_host(far.clone()).await;
        let (app, home) = proxy_app(
            "proxyreview",
            Box::new(move |name| {
                assert_eq!(name, "box");
                Ok(at)
            }),
        );
        let addr = serve(app).await;
        let with = |t: &str| format!("Authorization: Bearer {home}\r\nX-Valk-Host-Token: {t}\r\n");
        let (code, body) = post_json(
            addr,
            "/hosts/box/api/upload?name=my%20photo.jpg",
            &with(&full),
            "jpeg",
        )
        .await;
        assert_eq!(code, 200, "{body}");
        let path: serde_json::Value = serde_json::from_str(&body).unwrap();
        let path = std::path::PathBuf::from(path["path"].as_str().unwrap());
        assert!(
            path.starts_with(&far.pastes),
            "saved on the far host: {path:?}"
        );
        assert!(path.to_string_lossy().ends_with("my_photo.jpg"), "{path:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "jpeg");
        // The far daemon answers the review (here: there is none).
        let (code, body) = get_req(addr, "/hosts/box/api/review/3", &with(&full)).await;
        assert_eq!(code, 502, "{body}");
        assert!(body.starts_with("daemon:"), "the far host's answer: {body}");
        let extras = [
            with(&watch),
            with(""),
            format!("Authorization: Bearer {home}\r\n"),
        ];
        for extra in &extras {
            let (code, _) = get_req(addr, "/hosts/box/api/review/3", extra).await;
            assert_eq!(code, 401, "review with {extra}");
            let (code, _) = post_json(addr, "/hosts/box/api/upload?name=b.txt", extra, "no").await;
            assert_eq!(code, 401, "upload with {extra}");
        }
        let saved = std::fs::read_dir(&far.pastes).unwrap().count();
        assert_eq!(saved, 1, "only the full token's upload landed");
    }

    /// Without home's token, or from another origin, neither route looks a host
    /// up; an unlisted host is a 404.
    #[tokio::test]
    async fn the_host_proxy_reviews_and_uploads_want_a_home_token() {
        let (app, home) = proxy_app(
            "proxyreviewtoken",
            Box::new(|name| {
                assert_eq!(name, "nobody", "looked up a host for a refused device");
                Err(hostproxy::Refused {
                    code: hostproxy::CLOSE_NOT_LISTED,
                    why: "not listed".into(),
                })
            }),
        );
        let addr = serve(app).await;
        let far = "X-Valk-Host-Token: far\r\n";
        for (extra, want) in [
            (far.to_owned(), 401),
            (format!("Authorization: Bearer nonsense\r\n{far}"), 401),
            (
                format!("Authorization: Bearer {home}\r\n{far}Origin: http://evil.example\r\n"),
                403,
            ),
        ] {
            let (code, _) = get_req(addr, "/hosts/box/api/review/3", &extra).await;
            assert_eq!(code, want, "review with {extra}");
            let (code, _) = post_json(addr, "/hosts/box/api/upload?name=a", &extra, "x").await;
            assert_eq!(code, want, "upload with {extra}");
        }
        let ok = format!("Authorization: Bearer {home}\r\n{far}");
        let (code, _) = get_req(addr, "/hosts/nobody/api/review/3", &ok).await;
        assert_eq!(code, 404);
        let (code, _) = post_json(addr, "/hosts/nobody/api/upload?name=a", &ok, "x").await;
        assert_eq!(code, 404);
    }

    /// Over the host listener, a full device's token makes a watch link for the
    /// calling machine (replacing its older one); a watch link's own token
    /// can't make one, and pairing makes one only when asked.
    #[tokio::test]
    async fn the_host_listener_makes_watch_links_for_full_devices_only() {
        let app = Arc::new(test_app("watchmint"));
        let full = app
            .store
            .pair(&app.store.new_code().unwrap(), "phone")
            .unwrap();
        let addr = serve_host(app.clone()).await;
        let bearer = |t: &str| format!("Authorization: Bearer {t}\r\n");
        let (code, body) = post_json(addr, "/api/watch", &bearer(&full), "").await;
        assert_eq!(code, 200, "{body}");
        let watch: serde_json::Value = serde_json::from_str(&body).unwrap();
        let watch = watch["watch"].as_str().unwrap().to_owned();
        assert!(app.store.check_watch(&watch).is_some());
        assert!(
            app.store.check(&watch).is_none(),
            "a watch link is no device"
        );
        // A watch link can't make another, nor can no token or a wrong one.
        for extra in [bearer(&watch), String::new(), bearer("nonsense")] {
            let (code, _) = post_json(addr, "/api/watch", &extra, "").await;
            assert_eq!(code, 401, "{extra}");
        }
        // Asking again replaces the machine's link: one per machine.
        let (code, _) = post_json(addr, "/api/watch", &bearer(&full), "").await;
        assert_eq!(code, 200);
        assert!(
            app.store.check_watch(&watch).is_none(),
            "the older link went"
        );
        let links: Vec<_> = app
            .store
            .devices()
            .into_iter()
            .filter(|d| d.scope == Scope::Watch)
            .collect();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].name, "watch for home");
        // Pairing over the host listener makes one only when asked.
        for (ask, want) in [(false, false), (true, true)] {
            let body = format!(
                r#"{{"code":"{}","name":"tablet","watch":{ask}}}"#,
                app.store.new_code().unwrap()
            );
            let (code, answer) = post_json(addr, "/api/pair", "", &body).await;
            assert_eq!(code, 200, "{answer}");
            let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
            assert!(answer["token"].is_string());
            assert_eq!(answer["watch"].is_string(), want, "{answer}");
        }
    }

    /// A watch link's `/ws` passes its hello, the queue and notice streams and
    /// `presence` to the daemon, and nothing else: no input, no screen, no
    /// notice it would count as seeing, no presence of a page on screen.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_watch_link_reads_only_the_notice_stream() {
        use futures_util::SinkExt;
        let app = Arc::new(test_app("watchscope"));
        let seen = fake_daemon(&app, Vec::new());
        let full = app
            .store
            .pair(&app.store.new_code().unwrap(), "phone")
            .unwrap();
        let device = app.store.check(&full).unwrap();
        let watch = app.store.new_watch("home", &device).unwrap();
        let addr = serve_host(app.clone()).await;
        let mut ws = browser(addr, "/ws", &format!("valk.v1, bearer.{watch}")).await;
        use serde_json::json;
        for (msg, want) in [
            (json!({"t": "hello", "req": 1}), "ok"),
            (json!({"t": "watch_queue", "req": 2}), "ok"),
            (
                json!({"t": "watch_notices", "req": 3, "shows": false}),
                "ok",
            ),
            (json!({"t": "presence", "req": 4}), "ok"),
            (
                json!({"t": "watch_notices", "req": 5, "shows": true}),
                "err",
            ),
            (
                json!({"t": "input", "req": 6, "session": 1, "data": [13]}),
                "err",
            ),
            (json!({"t": "dump", "req": 7, "session": 1}), "err"),
            (json!({"t": "list", "req": 8}), "err"),
            (json!({"t": "kill", "req": 9, "session": 1}), "err"),
            // Said of a page on screen: refused, so it can't hush this host's
            // pushes.
            (json!({"t": "visible", "visible": true}), "err"),
            (json!({"t": "presence", "req": 10}), "ok"),
        ] {
            ws.send(msg.to_string().into()).await.unwrap();
            let reply: serde_json::Value =
                serde_json::from_str(&next_frame(&mut ws).await.unwrap()).unwrap();
            assert_eq!(reply["t"], want, "{msg}");
            assert_eq!(reply["req"], msg["req"], "{msg}");
        }
        assert!(!app.visible());
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "hello",
                "watch_queue",
                "watch_notices",
                "presence",
                "presence"
            ]
        );
        // The same token is no device on the web listener (nor anywhere a
        // device's token is taken).
        assert!(token_device(&app, &watch, true).is_none());
    }

    /// A served router on a free port, and its address.
    pub(crate) async fn serve(app: impl Into<Arc<App>>) -> SocketAddr {
        let app = app.into();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router(app)).await });
        addr
    }

    /// An address that refuses connections. Port 1 is never handed out as a free
    /// one, so no other test can be listening there. (A port held without listening
    /// won't do: macOS leaves a caller waiting instead of refusing.)
    pub(crate) fn refusing() -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], 1))
    }

    pub(crate) fn test_app(name: &str) -> App {
        let dir = std::env::temp_dir().join(format!("valk-web-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        App {
            store: auth::Store::open(&dir).unwrap(),
            socket: dir.join("d.sock"),
            listen: "127.0.0.1:8790".parse().unwrap(),
            push: None,
            visible: AtomicUsize::new(0),
            upgraded: tokio::sync::Notify::new(),
            upgraded_to: std::sync::Mutex::default(),
            dev: AtomicBool::new(false),
            hosts: host::Allowed::new(None, None),
            far: Box::new(|_| unreachable!("no hosts in this test")),
            badges: Default::default(),
            resend: Default::default(),
            relay_wake: tokio::sync::Notify::new(),
            pastes: dir.join("pastes"),
            _scratch: Some(Scratch(dir)),
        }
    }

    /// A test's folder, deleted when this is dropped.
    pub(crate) struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The status line's code for a GET of `/` with these headers.
    async fn status(addr: SocketAddr, host: &str, extra: &str) -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!("GET / HTTP/1.1\r\nHost: {host}\r\n{extra}Connection: close\r\n\r\n");
        tcp.write_all(req.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        tcp.read_to_end(&mut out).await.unwrap();
        let head = String::from_utf8_lossy(&out);
        head.split(' ').nth(1).unwrap().parse().unwrap()
    }

    /// DNS rebinding: a page on a name the attacker points at 127.0.0.1 is its
    /// own origin there, so Origin matching Host proves nothing. Only names this
    /// server is known by get an answer; an IP address can't be rebound.
    #[tokio::test]
    async fn a_rebound_hostname_gets_no_answer() {
        let addr = serve(test_app("rebind")).await;
        let port = addr.port();
        let evil = format!("evil.example:{port}");
        let origin = format!("Origin: http://{evil}\r\n");
        assert_eq!(status(addr, &evil, &origin).await, 421);
        // A proxy can't vouch for it: the browser sets Host itself.
        let forged = format!("{origin}X-Forwarded-Host: 127.0.0.1:{port}\r\n");
        assert_eq!(status(addr, &evil, &forged).await, 421);
        assert_eq!(status(addr, &format!("127.0.0.1:{port}"), "").await, 200);
        assert_eq!(status(addr, &format!("localhost:{port}"), "").await, 200);
        assert_eq!(status(addr, &format!("[::1]:{port}"), "").await, 200);
        // A Host that isn't text fails closed.
        assert_eq!(status(addr, "\u{e9}vil.example", "").await, 421);
    }

    #[test]
    fn the_web_may_not_upgrade_the_daemon_or_fake_hooks() {
        let upgrade = ClientMsg::Upgrade {
            req: 1,
            exe: "/tmp/x".into(),
        };
        assert!(!allowed(&upgrade));
        assert!(!allowed(&ClientMsg::Clients { req: 1 }));
        assert!(allowed(&ClientMsg::List { req: 1 }));
        let take = ClientMsg::TakeItem {
            req: 1,
            id: 1,
            branch: None,
            pr: None,
            steal: false,
            checkout: None,
        };
        assert!(!allowed(&take));
        let add = |take| ClientMsg::AddItem {
            req: 1,
            item: valkyrie_proto::NewItem {
                title: "x".into(),
                body: String::new(),
                kind: Default::default(),
                cwd: None,
                ..Default::default()
            },
            take,
            branch: None,
            pr: None,
        };
        assert!(allowed(&add(false)));
        assert!(!allowed(&add(true)), "nor take as it adds");
        let ship = ClientMsg::ShipMerged {
            req: 1,
            dry_run: false,
            only: Some(vec![1]),
        };
        assert!(allowed(&ship));
    }

    #[test]
    fn a_browser_may_forget_a_lesson() {
        assert!(allowed(&ClientMsg::ForgetLabel {
            req: 1,
            cwd: "/r".into(),
            moment: "c1:toolu_1".into(),
        }));
    }

    #[test]
    fn a_browser_reads_docs_by_key_and_edits_only_by_key() {
        let read = ClientMsg::ReadDoc {
            req: 1,
            which: "repos/valkyrie/notes.md".into(),
        };
        assert!(!allowed(&read), "ReadDoc takes a path and assigns ids");
        assert!(!allowed(&ClientMsg::WriteDoc {
            req: 1,
            doc: valkyrie_proto::NewDoc {
                cwd: "/".into(),
                title: "x".into(),
                kind: Default::default(),
                global: true,
                body: String::new(),
            },
        }));
        assert!(!allowed(&ClientMsg::EditDoc {
            req: 1,
            id: 1,
            base: String::new(),
            body: String::new(),
        }));
        assert!(!allowed(&ClientMsg::DocsRoot {
            req: 1,
            root: Some("/home/me/.ssh".into()),
        }));
        assert!(allowed(&ClientMsg::DocsRoot { req: 1, root: None }));
        assert!(allowed(&ClientMsg::Docs {
            req: 1,
            count_only: true,
            session: None,
        }));
        assert!(allowed(&ClientMsg::DocsSeen { req: 1, at: 0 }));
        // Jobs (backlog #479): the daemon takes changes from a human only, and
        // a paired device, through the bridge, is the user.
        assert!(allowed(&ClientMsg::Jobs {
            req: 1,
            action: valkyrie_proto::JobAction::Run {
                name: "mail".into(),
                retry: false,
            },
        }));
        // What an agent showed: a device looks, and names no file on this machine.
        assert!(allowed(&ClientMsg::Pictures { req: 1, session: 1 }));
        assert!(!allowed(&ClientMsg::ShowPictures {
            req: 1,
            session: 1,
            show: Vec::new(),
        }));
        // A session's files: a device already sees the Review page.
        assert!(allowed(&ClientMsg::SessionFiles {
            req: 1,
            session: 1,
            check: Vec::new(),
        }));
        assert!(allowed(&ClientMsg::ReadSessionFile {
            req: 1,
            session: 1,
            path: "README.md".into(),
        }));
        assert!(allowed(&ClientMsg::OpenDoc {
            req: 1,
            key: "3".into(),
        }));
        // Comments are the user's (ADR-0021 §6): the daemon checks the bridge is
        // a human's, so they go through.
        assert!(allowed(&ClientMsg::DocComments {
            req: 1,
            key: "3".into(),
        }));
        assert!(allowed(&ClientMsg::CommentDoc {
            req: 1,
            key: "3".into(),
            quote: None,
            text: "why?".into(),
        }));
        assert!(allowed(&ClientMsg::ResolveComment {
            req: 1,
            key: "3".into(),
            comment: 1,
        }));
        // The editor: by key, with the hash it loaded.
        assert!(allowed(&ClientMsg::SaveDoc {
            req: 1,
            key: "3".into(),
            base: "abc".into(),
            body: "x".into(),
        }));
        assert!(allowed(&ClientMsg::DocHistory {
            req: 1,
            key: "3".into(),
            version: None,
        }));
        assert!(allowed(&ClientMsg::RestoreDoc {
            req: 1,
            key: "3".into(),
            base: "abc".into(),
            version: "1".into(),
        }));
        assert!(allowed(&ClientMsg::DeleteDoc {
            req: 1,
            key: "3".into(),
            base: "abc".into(),
        }));
        assert!(allowed(&ClientMsg::UndeleteDoc {
            req: 1,
            token: "1".into(),
        }));
        assert!(allowed(&ClientMsg::DeletedDocs { req: 1 }));
        // Resuming a past session is a spawn the phone can already make (#150).
        assert!(allowed(&ClientMsg::History { req: 1 }));
        assert!(allowed(&ClientMsg::Resume {
            req: 1,
            key: "1-1".into(),
            size: valkyrie_proto::Size { cols: 80, rows: 24 },
            env: Vec::new(),
            text: String::new(),
        }));
        // Reading an ended chat starts nothing (#498).
        assert!(allowed(&ClientMsg::PastChat {
            req: 1,
            key: "1-1".into(),
        }));
    }

    #[test]
    fn this_machine_opens_the_listen_address() {
        assert_eq!(
            local_url("127.0.0.1:8790".parse().unwrap()),
            "http://127.0.0.1:8790"
        );
        assert_eq!(
            local_url("0.0.0.0:8790".parse().unwrap()),
            "http://127.0.0.1:8790"
        );
        assert_eq!(local_url("[::]:8790".parse().unwrap()), "http://[::1]:8790");
    }

    #[test]
    fn unknown_paths_serve_the_app() {
        assert_eq!(
            content_type("assets/index-abc.js"),
            "text/javascript; charset=utf-8"
        );
        assert!(DIST.get_file("index.html").is_some());
    }

    /// The build is named the way the page names itself (web/src/lib/build.ts):
    /// its `/assets/` files, sorted.
    #[test]
    fn the_build_is_the_pages_hashed_files() {
        let files: Vec<&str> = BUILD.split(' ').collect();
        assert!(files.iter().any(|f| f.ends_with(".js")), "{files:?}");
        assert!(files.iter().all(|f| f.starts_with("/assets/")), "{files:?}");
        assert!(files.is_sorted());
    }
}
