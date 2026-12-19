//! The host listener (ADR-0026 §1): `host_port` on this machine's tailnet
//! addresses only, for the user's other machines. Never 0.0.0.0, a LAN address
//! or localhost. Each connection passes the WhoIs gate (`gate`) before HTTP;
//! behind it are only `/ws` (which still wants a device token of this host) and
//! `/api/pair` (which takes nothing unless a code is open, ADR-0009). Never on a
//! development daemon, whose `dev-token` is public (ADR-0010).

use crate::App;
use crate::gate::{self, Gate, Me, Verdict};
use axum::serve::{IncomingStream, Listener};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};

/// How often the tailnet addresses are looked at again: Tailscale may come up,
/// log out, or move this node after the server started.
const RECHECK: Duration = Duration::from_secs(30);
/// How long one WhoIs may hold the accept loop.
const WHOIS_WAIT: Duration = Duration::from_secs(3);

/// A caller that passed the gate: its address and its node's name.
#[derive(Clone, Debug)]
pub(crate) struct Node {
    pub addr: SocketAddr,
    pub name: String,
}

/// One tailnet address's listener, which hands axum only connections the gate
/// lets in.
struct Gated {
    listener: TcpListener,
    app: Arc<App>,
    gate: Arc<Gate>,
    me: Me,
}

impl Listener for Gated {
    type Io = TcpStream;
    type Addr = Node;

    async fn accept(&mut self) -> (TcpStream, Node) {
        loop {
            let (stream, peer) = match self.listener.accept().await {
                Ok(pair) => pair,
                Err(e) => {
                    tracing::debug!("host listener accept: {e}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            if self.app.dev.load(Ordering::Relaxed) {
                tracing::warn!(%peer, "refused: a development daemon has no host listener");
                continue;
            }
            let (gate, me) = (self.gate.clone(), self.me.clone());
            let look = tokio::task::spawn_blocking(move || gate.check(peer, &me, gate::whois));
            match tokio::time::timeout(WHOIS_WAIT, look).await {
                Ok(Ok(Verdict::In { node })) => {
                    return (
                        stream,
                        Node {
                            addr: peer,
                            name: node,
                        },
                    );
                }
                Ok(Ok(Verdict::Out(why))) => {
                    tracing::warn!(%peer, "host listener refused {why}");
                }
                _ => tracing::warn!(%peer, "host listener refused: tailscale whois didn't answer"),
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Node> {
        Ok(Node {
            addr: self.listener.local_addr()?,
            name: String::new(),
        })
    }
}

impl axum::extract::connect_info::Connected<IncomingStream<'_, Gated>> for Node {
    fn connect_info(stream: IncomingStream<'_, Gated>) -> Node {
        stream.remote_addr().clone()
    }
}

/// Keeps the host listener on `port` for as long as the server runs: binds the
/// tailnet addresses `tailscale status` reports, and binds again when they
/// change. Without Tailscale nothing binds, and it looks again later.
pub(crate) async fn keep(app: Arc<App>, port: u16) {
    let gate = Arc::new(Gate::new());
    let mut bound: Option<(Me, Vec<tokio::task::JoinHandle<()>>)> = None;
    let mut said: Option<String> = None;
    loop {
        let me = tokio::task::spawn_blocking(gate::me).await.ok().flatten();
        if bound.as_ref().map(|(m, _)| m) != me.as_ref() {
            if let Some((_, tasks)) = bound.take() {
                tasks.iter().for_each(|t| t.abort());
            }
            let say = match &me {
                None => {
                    "host listener: Tailscale is missing or logged out; not listening".to_string()
                }
                Some(me) => {
                    let mut tasks = Vec::new();
                    let mut on = Vec::new();
                    for ip in &me.ips {
                        let at = SocketAddr::new(*ip, port);
                        match TcpListener::bind(at).await {
                            Ok(listener) => {
                                on.push(at.to_string());
                                let gated = Gated {
                                    listener,
                                    app: app.clone(),
                                    gate: gate.clone(),
                                    me: me.clone(),
                                };
                                let router = crate::host_router(app.clone())
                                    .into_make_service_with_connect_info::<Node>();
                                tasks.push(tokio::spawn(async move {
                                    let _ = axum::serve(gated, router).await;
                                }));
                            }
                            Err(e) => tracing::warn!("host listener: can't listen on {at}: {e}"),
                        }
                    }
                    // Nothing bound (the port is taken): try again next look.
                    bound = (!tasks.is_empty()).then(|| (me.clone(), tasks));
                    if on.is_empty() {
                        format!("host listener: couldn't listen on port {port}")
                    } else {
                        format!(
                            "host listener on {} for {}'s machines",
                            on.join(", "),
                            me.login
                        )
                    }
                }
            };
            if said.as_deref() != Some(say.as_str()) {
                println!("  {say}");
                said = Some(say);
            }
        }
        tokio::time::sleep(RECHECK).await;
    }
}
