//! `/hosts/{name}/ws` (ADR-0026 §3): the home web server's pipe to another of
//! the user's machines. `/hosts/{name}/api/pair` (§2) goes the same way, with
//! the same checks, so the browser can pair with a host it can't reach itself;
//! so do `/hosts/{name}/api/review/{id}` and `/api/upload` (#494), with the far
//! token in an `X-Valk-Host-Token` header the far host gets as its bearer. The browser opens it with its home device token and the
//! far host's; this server checks the home one (and the Origin, as `/ws` does),
//! then opens `ws://<the host's tailnet address>:<its host_port>/ws` and pipes
//! frames both ways. The far host's token goes on in the far handshake's
//! subprotocol header, unread and never stored, and the home daemon never sees a
//! frame.
//!
//! It goes only to a host named in `hosts` (`settings.toml`, no secrets) that
//! `tailscale status` lists as owned by this machine's login, untagged and not
//! shared in: the same rules the host listener's gate applies to callers, so the
//! proxy can't be pointed anywhere else on the network.
//!
//! The browser's subprotocols: `valk.v1`, `bearer.<home token>`, and
//! `host.<far token>`. How a pipe ends, as close codes:
//! - 4401: the home token is refused (pair this device with home again), as `/ws`;
//! - 4404: `name` isn't in `hosts`;
//! - 4403: tailscale doesn't list `name` as one of the user's own machines;
//! - 4502: the host can't be reached (off, no host listener, timed out);
//! - 4411: the far host refused its token (pair this device with that host);
//! - any other code the far host closed with, as it sent it.

use crate::gate::{self, Caller, Me, Verdict};
use axum::extract::ws::{CloseFrame, Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use tokio_tungstenite::tungstenite::{self, client::IntoClientRequest};

/// The port a host listens on for the user's other machines unless its entry
/// names another (`host_port`'s default).
pub const HOST_PORT: u16 = 7879;
/// The `settings.toml` key that lists the hosts.
pub const HOSTS: &str = valkyrie_proto::HOSTS_KEY;
/// The subprotocol prefix the far host's token rides under.
const FAR_PREFIX: &str = "host.";
/// How long to wait for the far host's handshake.
const CONNECT_WAIT: Duration = Duration::from_secs(8);

pub const CLOSE_NOT_LISTED: u16 = 4404;
pub const CLOSE_NOT_YOURS: u16 = 4403;
pub const CLOSE_UNREACHABLE: u16 = 4502;
pub const CLOSE_FAR_UNPAIRED: u16 = 4411;

/// One entry of `hosts`: a tailnet node name, and the port its host listener is on.
#[derive(Debug, Clone, PartialEq)]
pub struct HostEntry {
    pub name: String,
    pub port: u16,
}

/// Why a pipe can't be opened, with its close code.
#[derive(Debug, Clone, PartialEq)]
pub struct Refused {
    pub code: u16,
    pub why: String,
}

impl Refused {
    fn new(code: u16, why: impl Into<String>) -> Refused {
        Refused {
            code,
            why: why.into(),
        }
    }
}

/// Where the pipe for host `name` goes: injected so tests need no Tailscale.
pub(crate) type Locate = Box<dyn Fn(&str) -> Result<SocketAddr, Refused> + Send + Sync + 'static>;

/// The real lookup: `hosts` from `settings.toml`, then `tailscale status`.
pub(crate) fn locate_live() -> Locate {
    Box::new(|name| {
        let hosts = parse_hosts(&valkyrie_proto::setting(HOSTS).unwrap_or_default());
        let status = tailscale_status()
            .ok_or_else(|| Refused::new(CLOSE_UNREACHABLE, "Tailscale is missing or logged out"))?;
        locate(&hosts, &status, name)
    })
}

pub(crate) fn tailscale_status() -> Option<serde_json::Value> {
    let out = crate::tailscale::command()
        .args(["status", "--json"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| serde_json::from_slice(&out.stdout).ok())
        .flatten()
}

/// `hosts` as `settings.toml` holds it: names, each with an optional `:port`,
/// as a TOML array (`["box", "laptop:7900"]`) or one comma-separated string.
pub fn parse_hosts(value: &str) -> Vec<HostEntry> {
    valkyrie_proto::split_hosts(value)
        .into_iter()
        .filter_map(|entry| {
            let (name, port) = match entry.rsplit_once(':') {
                Some((name, port)) => (name, port.parse().ok()?),
                None => (entry.as_str(), HOST_PORT),
            };
            valid_name(name).then(|| HostEntry {
                name: name.to_owned(),
                port,
            })
        })
        .collect()
}

/// A tailnet machine name: letters, digits and dashes (a DNS label).
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The address the pipe for `name` goes to: listed in `hosts`, and a peer
/// `status` (`tailscale status --json`) lists as this machine's login's own.
pub fn locate(
    hosts: &[HostEntry],
    status: &serde_json::Value,
    name: &str,
) -> Result<SocketAddr, Refused> {
    let name = name.to_ascii_lowercase();
    let entry = hosts
        .iter()
        .find(|h| h.name == name)
        .ok_or_else(|| Refused::new(CLOSE_NOT_LISTED, format!("{name} isn't one of your hosts")))?;
    let me = gate::parse_me(status)
        .ok_or_else(|| Refused::new(CLOSE_UNREACHABLE, "Tailscale is logged out"))?;
    let peers = status["Peer"].as_object();
    let peer = peers
        .into_iter()
        .flat_map(|p| p.values())
        .find(|p| peer_name(p).is_some_and(|n| n == name))
        .ok_or_else(|| {
            Refused::new(
                CLOSE_NOT_YOURS,
                format!("tailscale doesn't list {name} on your tailnet"),
            )
        })?;
    judge_peer(&me, status, peer)?;
    let ips: Vec<IpAddr> = peer["TailscaleIPs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|ip| ip.as_str()?.parse().ok())
        .filter(gate::is_tailnet)
        .collect();
    // IPv4 first: the far listener binds both, and v4 is the one every
    // tailnet has.
    let ip = ips
        .iter()
        .find(|ip| ip.is_ipv4())
        .or(ips.first())
        .ok_or_else(|| Refused::new(CLOSE_UNREACHABLE, format!("{name} has no tailnet address")))?;
    Ok(SocketAddr::new(*ip, entry.port))
}

/// A peer's machine name: its DNS name's first label, else its host name.
fn peer_name(peer: &serde_json::Value) -> Option<String> {
    let dns = peer["DNSName"].as_str().unwrap_or("").trim_end_matches('.');
    let name = dns
        .split('.')
        .next()
        .filter(|n| !n.is_empty())
        .or_else(|| peer["HostName"].as_str())?;
    Some(name.to_ascii_lowercase())
}

/// The gate's own rules (`gate::judge`), on a node `tailscale status` lists.
fn judge_peer(
    me: &Me,
    status: &serde_json::Value,
    peer: &serde_json::Value,
) -> Result<(), Refused> {
    let user = peer["UserID"]
        .as_u64()
        .map(|id| id.to_string())
        .or_else(|| peer["UserID"].as_str().map(str::to_owned))
        .unwrap_or_default();
    let caller = Caller {
        node: peer_name(peer).unwrap_or_default(),
        login: status["User"][&user]["LoginName"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_owned(),
        tagged: peer["Tags"].as_array().is_some_and(|t| !t.is_empty()),
        shared: peer["ShareeNode"].as_bool() == Some(true),
    };
    match gate::judge(me, Some(&caller)) {
        Verdict::In { .. } => Ok(()),
        Verdict::Out(why) => Err(Refused::new(CLOSE_NOT_YOURS, why)),
    }
}

/// The far host's token from the browser's subprotocol header, as it came.
pub(crate) fn far_token(protocols: &str) -> Option<String> {
    protocols
        .split(',')
        .find_map(|p| p.trim().strip_prefix(FAR_PREFIX))
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
}

async fn close(ws: &mut WebSocket, code: u16, reason: String) {
    let frame = CloseFrame {
        code,
        reason: reason.into(),
    };
    let _ = ws.send(Message::Close(Some(frame))).await;
}

/// Opens the far host's `/ws` at `at` with `token`, then pipes `browser`'s frames
/// to it and its frames back, until either side closes.
pub(crate) async fn pipe(
    mut browser: WebSocket,
    name: String,
    at: Result<SocketAddr, Refused>,
    token: Option<String>,
) {
    let at = match at {
        Ok(at) => at,
        Err(r) => {
            tracing::warn!(host = name, "host proxy refused: {}", r.why);
            return close(&mut browser, r.code, r.why).await;
        }
    };
    let far = match connect(at, token.as_deref()).await {
        Ok(far) => far,
        Err(why) => {
            tracing::debug!(host = name, %at, "host proxy: {why}");
            return close(
                &mut browser,
                CLOSE_UNREACHABLE,
                format!("can't reach {name}"),
            )
            .await;
        }
    };
    let (mut to_far, mut from_far) = far.split();
    loop {
        tokio::select! {
            msg = browser.recv() => {
                let msg = match msg {
                    Some(Ok(msg)) => msg,
                    // The browser went: tell the far host it's over.
                    Some(Err(_)) | None => {
                        let _ = to_far.send(tungstenite::Message::Close(None)).await;
                        return;
                    }
                };
                let done = matches!(msg, Message::Close(_));
                if to_far.send(to_tungstenite(msg)).await.is_err() || done {
                    return;
                }
            }
            msg = from_far.next() => {
                let msg = match msg {
                    Some(Ok(msg)) => msg,
                    Some(Err(e)) => {
                        tracing::debug!(host = name, "host proxy: {e}");
                        return close(&mut browser, CLOSE_UNREACHABLE, format!("lost {name}")).await;
                    }
                    None => return close(&mut browser, CLOSE_UNREACHABLE, format!("lost {name}")).await,
                };
                // Frames only: tungstenite answers pings itself.
                let Some(msg) = from_tungstenite(msg) else { continue };
                let done = matches!(msg, Message::Close(_));
                if browser.send(msg).await.is_err() || done {
                    return;
                }
            }
        }
    }
}

pub(crate) type Far =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

pub(crate) async fn connect(at: SocketAddr, token: Option<&str>) -> anyhow::Result<Far> {
    let mut req = format!("ws://{at}/ws").into_client_request()?;
    let protocols = match token {
        Some(token) => format!("{}, bearer.{token}", crate::SUBPROTOCOL),
        None => crate::SUBPROTOCOL.to_owned(),
    };
    req.headers_mut().insert(
        axum::http::header::SEC_WEBSOCKET_PROTOCOL,
        protocols.parse()?,
    );
    let (far, _) = tokio::time::timeout(CONNECT_WAIT, tokio_tungstenite::connect_async(req))
        .await
        .map_err(|_| anyhow::anyhow!("timed out"))??;
    Ok(far)
}

/// What a far host answered: its status, content type and body, untouched.
pub(crate) type Answer = (
    axum::http::StatusCode,
    Option<axum::http::HeaderValue>,
    axum::body::Bytes,
);

/// How long a review or an upload may take on the far host: a diff of a big
/// checkout, or a photo over a slow link, outlasts `CONNECT_WAIT`.
const SLOW_WAIT: Duration = Duration::from_secs(60);

/// A plain-http client for the far host's listener, giving up after `wait`.
fn client(wait: Duration) -> anyhow::Result<reqwest::Client> {
    // reqwest is built without a default TLS provider (see `push`); this one
    // talks plain http over the tailnet, but the client wants one all the same.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    Ok(reqwest::Client::builder()
        .timeout(wait)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}

/// Sends `req`, with `bearer` as its `Authorization` if given.
async fn answer(mut req: reqwest::RequestBuilder, bearer: Option<&str>) -> anyhow::Result<Answer> {
    if let Some(token) = bearer {
        req = req.bearer_auth(token);
    }
    let res = req.send().await?;
    let status = axum::http::StatusCode::from_u16(res.status().as_u16())?;
    let content_type = res
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| axum::http::HeaderValue::from_bytes(v.as_bytes()).ok());
    Ok((status, content_type, res.bytes().await?))
}

/// Posts `body` to the far host's `path` (`/api/pair`, `/api/watch`) at `at`,
/// with `bearer` as its `Authorization` if given, and gives back its status,
/// content type and body untouched.
pub(crate) async fn post(
    at: SocketAddr,
    path: &str,
    bearer: Option<&str>,
    body: axum::body::Bytes,
) -> anyhow::Result<Answer> {
    let req = client(CONNECT_WAIT)?
        .post(format!("http://{at}{path}"))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body);
    answer(req, bearer).await
}

/// GETs the far host's `path` (`/api/review/{id}`) with the browser's token for
/// it as the bearer.
pub(crate) async fn get(at: SocketAddr, path: &str, bearer: &str) -> anyhow::Result<Answer> {
    let req = client(SLOW_WAIT)?.get(format!("http://{at}{path}"));
    answer(req, Some(bearer)).await
}

/// Posts a file to the far host's `/api/upload` as `name`, with the browser's
/// token for it as the bearer.
pub(crate) async fn upload(
    at: SocketAddr,
    name: &str,
    bearer: &str,
    file: axum::body::Bytes,
) -> anyhow::Result<Answer> {
    let mut url = reqwest::Url::parse(&format!("http://{at}/api/upload"))?;
    url.query_pairs_mut().append_pair("name", name);
    let req = client(SLOW_WAIT)?
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        .body(file);
    answer(req, Some(bearer)).await
}

fn to_tungstenite(msg: Message) -> tungstenite::Message {
    use tungstenite::protocol::{CloseFrame as TClose, frame::coding::CloseCode};
    match msg {
        Message::Text(t) => tungstenite::Message::Text(t.as_str().into()),
        Message::Binary(b) => tungstenite::Message::Binary(b),
        Message::Ping(b) => tungstenite::Message::Ping(b),
        Message::Pong(b) => tungstenite::Message::Pong(b),
        Message::Close(c) => tungstenite::Message::Close(c.map(|c| TClose {
            code: CloseCode::from(c.code),
            reason: c.reason.as_str().into(),
        })),
    }
}

/// The far host's frame as the browser gets it; its "unpaired" (4401) becomes
/// 4411, so the app can tell it from home's own.
fn from_tungstenite(msg: tungstenite::Message) -> Option<Message> {
    Some(match msg {
        tungstenite::Message::Text(t) => Message::Text(t.as_str().into()),
        tungstenite::Message::Binary(b) => Message::Binary(b),
        tungstenite::Message::Ping(_) | tungstenite::Message::Pong(_) => return None,
        tungstenite::Message::Frame(_) => return None,
        tungstenite::Message::Close(c) => Message::Close(c.map(|c| {
            let code = match u16::from(c.code) {
                crate::CLOSE_UNPAIRED => CLOSE_FAR_UNPAIRED,
                code => code,
            };
            CloseFrame {
                code,
                reason: c.reason.as_str().into(),
            }
        })),
    })
}

#[cfg(test)]
mod frame_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_the_hosts_list() {
        let want = vec![
            HostEntry {
                name: "box".into(),
                port: HOST_PORT,
            },
            HostEntry {
                name: "laptop".into(),
                port: 7900,
            },
        ];
        assert_eq!(parse_hosts(r#"["box", "laptop:7900"]"#), want);
        assert_eq!(parse_hosts("Box, laptop:7900"), want);
        assert_eq!(parse_hosts(""), vec![]);
        // Not a machine name, or a bad port: left out.
        assert_eq!(parse_hosts(r#"["a.b", "c/d", "e:x", "box"]"#), want[..1]);
    }

    fn status() -> serde_json::Value {
        json!({
            "Self": {"UserID": 1, "TailscaleIPs": ["100.64.0.1"], "DNSName": "home.tail1.ts.net."},
            "User": {
                "1": {"LoginName": "user@example.com"},
                "2": {"LoginName": "other@example.com"},
            },
            "Peer": {
                "k1": {"DNSName": "box.tail1.ts.net.", "UserID": 1,
                       "TailscaleIPs": ["fd7a:115c:a1e0::5", "100.64.0.5"]},
                "k2": {"DNSName": "theirs.tail1.ts.net.", "UserID": 2,
                       "TailscaleIPs": ["100.64.0.6"]},
                "k3": {"DNSName": "server.tail1.ts.net.", "UserID": 1, "Tags": ["tag:server"],
                       "TailscaleIPs": ["100.64.0.7"]},
                "k4": {"DNSName": "lent.other.ts.net.", "UserID": 1, "ShareeNode": true,
                       "TailscaleIPs": ["100.64.0.8"]},
            }
        })
    }

    #[test]
    fn goes_only_to_the_users_own_listed_machines() {
        let hosts = parse_hosts(r#"["box:7900", "theirs", "server", "lent", "gone"]"#);
        assert_eq!(
            locate(&hosts, &status(), "BOX"),
            Ok("100.64.0.5:7900".parse().unwrap())
        );
        for (name, code, why) in [
            ("theirs", CLOSE_NOT_YOURS, "another login"),
            ("server", CLOSE_NOT_YOURS, "tagged"),
            ("lent", CLOSE_NOT_YOURS, "shared"),
            ("gone", CLOSE_NOT_YOURS, "doesn't list"),
            ("unlisted", CLOSE_NOT_LISTED, "isn't one of your hosts"),
        ] {
            let r = locate(&hosts, &status(), name).unwrap_err();
            assert_eq!(r.code, code, "{name}: {r:?}");
            assert!(r.why.contains(why), "{name}: {}", r.why);
        }
        // A typed address can't be listed, so the proxy can't be aimed at one.
        let typed = parse_hosts("100.64.0.5");
        assert!(typed.is_empty(), "an address isn't a machine name");
        let logged_out = json!({"Self": {"UserID": 1}});
        assert_eq!(
            locate(&hosts, &logged_out, "box").unwrap_err().code,
            CLOSE_UNREACHABLE
        );
    }

    #[test]
    fn finds_the_far_token() {
        assert_eq!(
            far_token("valk.v1, bearer.home, host.far-1").as_deref(),
            Some("far-1")
        );
        assert_eq!(far_token("valk.v1, bearer.home"), None);
        assert_eq!(far_token("valk.v1, host."), None);
    }
}
