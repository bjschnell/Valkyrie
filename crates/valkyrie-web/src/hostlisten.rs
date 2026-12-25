//! The host listener (ADR-0026 §1): `host_port` on this machine's tailnet
//! addresses only, for the user's other machines. Never 0.0.0.0, a LAN address
//! or localhost. Each connection passes the WhoIs gate (`gate`) before HTTP;
//! behind it are only `/ws` (which still wants a device token of this host) and
//! `/api/pair` (which takes nothing unless a code is open, ADR-0009). Never on a
//! development daemon, whose `dev-token` is public (ADR-0010).

use crate::App;
use crate::gate::{self, Gate, Me, Verdict};
use crate::tailscale;
use axum::serve::{IncomingStream, Listener};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc};

/// How often the tailnet addresses are looked at again: Tailscale may come up,
/// log out, or move this node after the server started.
const RECHECK: Duration = Duration::from_secs(30);
/// How long one caller's WhoIs may take before it's refused.
const WHOIS_WAIT: Duration = Duration::from_secs(3);
/// Callers looked up at once, per address.
const LOOKING: usize = 32;

type AskMe = dyn Fn() -> Option<Me> + Send + Sync;
type AskGate = dyn Fn(SocketAddr, &Me) -> Verdict + Send + Sync;

/// What the listener asks Tailscale; tests answer for it.
struct Tailnet {
    /// This machine, or `None` without Tailscale.
    me: Box<AskMe>,
    /// The gate's verdict on a caller.
    check: Box<AskGate>,
    whois_wait: Duration,
    recheck: Duration,
}

impl Tailnet {
    fn live() -> Tailnet {
        let gate = Gate::new();
        Tailnet {
            me: Box::new(|| gate::me(tailscale::command())),
            check: Box::new(move |peer, me| {
                gate.check(peer, me, |peer| gate::whois(tailscale::command(), peer))
            }),
            whois_wait: WHOIS_WAIT,
            recheck: RECHECK,
        }
    }
}

/// A caller that passed the gate: its address and its node's name.
#[derive(Clone, Debug)]
pub(crate) struct Node {
    pub addr: SocketAddr,
    pub name: String,
}

/// One tailnet address's listener, which hands axum only connections the gate
/// let in. Each one is looked up on its own task, so a slow WhoIs holds up only
/// its own caller.
struct Gated {
    passed: mpsc::Receiver<(TcpStream, Node)>,
    local: SocketAddr,
    /// Accepts and looks up callers; stops (freeing the port) with this.
    acceptor: tokio::task::JoinHandle<()>,
}

impl Drop for Gated {
    fn drop(&mut self) {
        self.acceptor.abort();
    }
}

impl Gated {
    fn new(
        listener: TcpListener,
        app: Arc<App>,
        tailnet: Arc<Tailnet>,
        me: Me,
    ) -> std::io::Result<Gated> {
        let local = listener.local_addr()?;
        let (tx, passed) = mpsc::channel(LOOKING);
        let looking = Arc::new(Semaphore::new(LOOKING));
        let acceptor = tokio::spawn(async move {
            loop {
                let (stream, peer) = match listener.accept().await {
                    Ok(pair) => pair,
                    Err(e) => {
                        tracing::debug!("host listener accept: {e}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                };
                if app.dev.load(Ordering::Relaxed) {
                    tracing::warn!(%peer, "refused: a development daemon has no host listener");
                    continue;
                }
                // Too many lookups at once: drop the caller rather than queue it.
                let Ok(permit) = looking.clone().try_acquire_owned() else {
                    tracing::warn!(%peer, "host listener refused: too many callers at once");
                    continue;
                };
                let (tailnet, me, tx) = (tailnet.clone(), me.clone(), tx.clone());
                tokio::spawn(async move {
                    let _permit = permit;
                    if let Some(node) = admit(tailnet, me, peer).await {
                        let _ = tx
                            .send((
                                stream,
                                Node {
                                    addr: peer,
                                    name: node,
                                },
                            ))
                            .await;
                    }
                });
            }
        });
        Ok(Gated {
            passed,
            local,
            acceptor,
        })
    }
}

/// The gate's verdict on `peer`: its node's name when it may go on.
async fn admit(tailnet: Arc<Tailnet>, me: Me, peer: SocketAddr) -> Option<String> {
    let wait = tailnet.whois_wait;
    let look = tokio::task::spawn_blocking(move || (tailnet.check)(peer, &me));
    match tokio::time::timeout(wait, look).await {
        Ok(Ok(Verdict::In { node })) => Some(node),
        Ok(Ok(Verdict::Out(why))) => {
            tracing::warn!(%peer, "host listener refused {why}");
            None
        }
        _ => {
            tracing::warn!(%peer, "host listener refused: tailscale whois didn't answer");
            None
        }
    }
}

impl Listener for Gated {
    type Io = TcpStream;
    type Addr = Node;

    async fn accept(&mut self) -> (TcpStream, Node) {
        match self.passed.recv().await {
            Some(pair) => pair,
            // The acceptor is gone: nothing more will come.
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<Node> {
        Ok(Node {
            addr: self.local,
            name: String::new(),
        })
    }
}

impl axum::extract::connect_info::Connected<IncomingStream<'_, Gated>> for Node {
    fn connect_info(stream: IncomingStream<'_, Gated>) -> Node {
        stream.remote_addr().clone()
    }
}

/// Why nothing listens when Tailscale isn't there, as the page says it.
const NO_TAILSCALE: &str = "Tailscale isn't running or is logged out here";

/// Keeps the host listener on `port` for as long as the server runs: binds the
/// tailnet addresses `tailscale status` reports, and binds again when they
/// change. Without Tailscale nothing binds, and it looks again later. Each look
/// it tells the daemon where it listens, for the web server page (backlog #489).
pub(crate) async fn keep(app: Arc<App>, port: u16) {
    keep_on(app, port, Arc::new(Tailnet::live())).await
}

async fn keep_on(app: Arc<App>, port: u16, tailnet: Arc<Tailnet>) {
    let mut bound: Option<(Me, Vec<tokio::task::JoinHandle<()>>)> = None;
    let mut said: Option<String> = None;
    // Where it listens, or why not, as the daemon is told.
    let mut told: (Vec<String>, Option<String>) = (Vec::new(), Some(NO_TAILSCALE.into()));
    loop {
        let ask = tailnet.clone();
        let me = tokio::task::spawn_blocking(move || (ask.me)())
            .await
            .ok()
            .flatten();
        if bound.as_ref().map(|(m, _)| m) != me.as_ref() {
            if let Some((_, tasks)) = bound.take() {
                tasks.iter().for_each(|t| t.abort());
            }
            let say = match &me {
                None => {
                    told = (Vec::new(), Some(NO_TAILSCALE.into()));
                    "host listener: Tailscale is missing or logged out; not listening".to_string()
                }
                Some(me) => {
                    let mut tasks = Vec::new();
                    let mut on = Vec::new();
                    for ip in &me.ips {
                        let at = SocketAddr::new(*ip, port);
                        match TcpListener::bind(at).await {
                            Ok(listener) => {
                                let gated = match Gated::new(
                                    listener,
                                    app.clone(),
                                    tailnet.clone(),
                                    me.clone(),
                                ) {
                                    Ok(gated) => gated,
                                    Err(e) => {
                                        tracing::warn!("host listener on {at}: {e}");
                                        continue;
                                    }
                                };
                                on.push(at.to_string());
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
                    let why = on.is_empty().then(|| {
                        format!("couldn't listen on port {port}; web/server.log says why")
                    });
                    told = (on.clone(), why);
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
        tell(&app.socket, &told).await;
        tokio::time::sleep(tailnet.recheck).await;
    }
}

/// Tells the daemon where the host listener listens. Again next look if it
/// doesn't answer; a daemon that doesn't run this server refuses it.
async fn tell(socket: &std::path::Path, (addrs, note): &(Vec<String>, Option<String>)) {
    let told = async {
        let (client, _pushes) = valkyrie_proto::client::Client::connect(socket).await?;
        client.web_host_bound(addrs.clone(), note.clone()).await
    };
    if let Err(e) = told.await {
        tracing::debug!("host listener: couldn't tell the daemon where it listens: {e:#}");
    }
}

#[cfg(test)]
mod gated_tests;
