//! The host listener over real sockets: a caller the gate doesn't let in never
//! gets a byte of HTTP back, whatever went wrong while asking.

use super::*;
use crate::tests::test_app;
use std::sync::atomic::AtomicUsize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const HELLO: &str = "GET /api/hello HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";

fn me() -> Me {
    Me {
        login: "me@example.com".into(),
        ips: vec!["100.64.0.1".parse().unwrap()],
    }
}

/// A tailnet whose gate answers with `check`, and quickly gives up on a slow one.
fn tailnet(check: impl Fn(SocketAddr) -> Verdict + Send + Sync + 'static) -> Tailnet {
    Tailnet {
        me: Box::new(|| Some(me())),
        check: Box::new(move |peer, _| check(peer)),
        whois_wait: Duration::from_millis(200),
        recheck: Duration::from_millis(50),
    }
}

fn laptop() -> Verdict {
    Verdict::In {
        node: "laptop".into(),
    }
}

/// Serves `app`'s host routes behind `tailnet`'s gate; the address.
async fn serve(app: Arc<App>, tailnet: Tailnet) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let gated = Gated::new(listener, app.clone(), Arc::new(tailnet), me()).unwrap();
    let router = crate::host_router(app).into_make_service_with_connect_info::<Node>();
    tokio::spawn(async move { axum::serve(gated, router).await });
    at
}

/// Everything `at` sends back to `req`; empty when it just hangs up.
async fn ask(at: SocketAddr, req: &str) -> String {
    let mut tcp = TcpStream::connect(at).await.unwrap();
    let _ = tcp.write_all(req.as_bytes()).await;
    let mut got = Vec::new();
    // A refused caller may see a reset rather than an end.
    let _ = tokio::time::timeout(Duration::from_secs(5), tcp.read_to_end(&mut got))
        .await
        .expect("answered or hung up in time");
    String::from_utf8_lossy(&got).into_owned()
}

#[tokio::test]
async fn a_caller_the_gate_lets_in_is_served_under_its_nodes_name() {
    let app = Arc::new(test_app("gatedin"));
    let at = serve(app.clone(), tailnet(|_| laptop())).await;
    assert!(ask(at, HELLO).await.starts_with("HTTP/1.1 200"));
    let body = format!(
        r#"{{"code":"{}","name":"phone"}}"#,
        app.store.new_code().unwrap()
    );
    let paired = ask(
        at,
        &format!(
            "POST /api/pair HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    )
    .await;
    assert!(paired.starts_with("HTTP/1.1 200"), "{paired}");
    assert_eq!(app.store.devices()[0].name, "phone via laptop");
}

#[tokio::test]
async fn a_refused_caller_never_reaches_http() {
    let app = Arc::new(test_app("gatedout"));
    let at = serve(
        app,
        tailnet(|_| Verdict::Out("owned by another login".into())),
    )
    .await;
    assert_eq!(ask(at, HELLO).await, "");
}

/// The gate as it runs for real, asked by a caller that isn't on the tailnet:
/// refused on its address alone, before Tailscale is asked anything.
#[tokio::test]
async fn the_real_gate_refuses_a_caller_from_outside_the_tailnet() {
    let app = Arc::new(test_app("gatedlive"));
    let at = serve(app, Tailnet::live()).await;
    assert_eq!(ask(at, HELLO).await, "");
}

#[tokio::test]
async fn a_whois_that_hangs_or_dies_refuses() {
    let slow = tailnet(|_| {
        std::thread::sleep(Duration::from_millis(800));
        laptop()
    });
    let at = serve(Arc::new(test_app("gatedslow")), slow).await;
    assert_eq!(ask(at, HELLO).await, "");
    let dies = tailnet(|_| panic!("whois died (this test means it to)"));
    let at = serve(Arc::new(test_app("gateddies")), dies).await;
    assert_eq!(ask(at, HELLO).await, "");
}

#[tokio::test]
async fn a_development_daemon_lets_no_one_in_and_asks_nothing() {
    let app = Arc::new(test_app("gateddev"));
    app.set_dev(true);
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    let gate = tailnet(move |_| {
        count.fetch_add(1, Ordering::Relaxed);
        laptop()
    });
    let at = serve(app.clone(), gate).await;
    assert_eq!(ask(at, HELLO).await, "");
    assert_eq!(asked.load(Ordering::Relaxed), 0);
    // The daemon that takes the socket next isn't one.
    app.set_dev(false);
    assert!(ask(at, HELLO).await.starts_with("HTTP/1.1 200"));
}

/// One caller's slow lookup doesn't hold up the next, and past `LOOKING` at once
/// a caller is dropped, not queued.
#[tokio::test]
async fn lookups_run_side_by_side_up_to_a_limit() {
    let (open, shut) = std::sync::mpsc::channel::<()>();
    let shut = std::sync::Mutex::new(shut);
    let looking = Arc::new(AtomicUsize::new(0));
    let count = looking.clone();
    let mut gate = tailnet(move |_| {
        // All but one wait here for the test to finish with them.
        if count.fetch_add(1, Ordering::Relaxed) != LOOKING - 1 {
            let _ = shut.lock().unwrap().recv();
        }
        laptop()
    });
    gate.whois_wait = Duration::from_secs(30);
    let at = serve(Arc::new(test_app("gatedbusy")), gate).await;
    let mut waiting = Vec::new();
    for _ in 0..LOOKING - 1 {
        waiting.push(TcpStream::connect(at).await.unwrap());
    }
    let lookups = async |n: usize| {
        for _ in 0..50 {
            if looking.load(Ordering::Relaxed) >= n {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    };
    assert!(lookups(LOOKING - 1).await);
    // One place left: served while the others still wait.
    assert!(ask(at, HELLO).await.starts_with("HTTP/1.1 200"));
    // Taken by another that waits (it may be a moment before it's free again)...
    loop {
        waiting.push(TcpStream::connect(at).await.unwrap());
        if lookups(LOOKING + 1).await {
            break;
        }
    }
    // ...the next is dropped without being looked up.
    assert_eq!(ask(at, HELLO).await, "");
    assert_eq!(looking.load(Ordering::Relaxed), LOOKING + 1);
    drop(open);
}

#[cfg(target_os = "linux")]
mod keeping {
    use super::*;
    use crate::bridge_tests::{Daemon, until};
    use std::sync::Mutex;

    /// A loopback address of this test's own (any 127.x.y.z is, on Linux), so
    /// nothing else takes its port between looking for one and listening on it.
    fn own(last: u8) -> SocketAddr {
        let ip = std::net::Ipv4Addr::new(127, 77, 0, last);
        std::net::TcpListener::bind((ip, 0))
            .unwrap()
            .local_addr()
            .unwrap()
    }

    /// What the daemon was last told: where it listens, and why not.
    fn told(daemon: &Daemon) -> (Vec<String>, String) {
        let last = daemon.got("web_host_bound").pop().unwrap_or_default();
        let addrs = last["addrs"].as_array().cloned().unwrap_or_default();
        (
            addrs
                .iter()
                .filter_map(|a| Some(a.as_str()?.into()))
                .collect(),
            last["note"].as_str().unwrap_or("").into(),
        )
    }

    /// Tailscale coming up, and logging out again, starts and stops it, and the
    /// daemon hears of each.
    #[tokio::test]
    async fn it_listens_only_while_tailscale_is_up() {
        let app = Arc::new(test_app("keepup"));
        let daemon = Daemon::start(&app, Vec::new(), |_| None);
        let at = own(1);
        let up = Arc::new(Mutex::new(None::<Me>));
        let mut net = tailnet(|_| laptop());
        let now = up.clone();
        net.me = Box::new(move || now.lock().unwrap().clone());
        let _keep = tokio::spawn(keep_on(app, at.port(), Arc::new(net)));

        until(|| told(&daemon) == (vec![], NO_TAILSCALE.into())).await;
        assert!(TcpStream::connect(at).await.is_err());

        *up.lock().unwrap() = Some(Me {
            ips: vec![at.ip()],
            ..me()
        });
        until(|| told(&daemon) == (vec![at.to_string()], String::new())).await;
        assert!(ask(at, HELLO).await.starts_with("HTTP/1.1 200"));

        *up.lock().unwrap() = None;
        until(|| told(&daemon) == (vec![], NO_TAILSCALE.into())).await;
        until(|| std::net::TcpListener::bind(at).is_ok()).await;
    }

    #[tokio::test]
    async fn a_taken_port_is_said_and_tried_again() {
        let app = Arc::new(test_app("keeptaken"));
        let daemon = Daemon::start(&app, Vec::new(), |_| None);
        let at = own(2);
        let other = std::net::TcpListener::bind(at).unwrap();
        let mut net = tailnet(|_| laptop());
        net.me = Box::new(move || {
            Some(Me {
                ips: vec![at.ip()],
                ..me()
            })
        });
        let _keep = tokio::spawn(keep_on(app, at.port(), Arc::new(net)));
        until(|| told(&daemon).1.contains("couldn't listen on port")).await;
        assert!(told(&daemon).0.is_empty());
        drop(other);
        until(|| told(&daemon) == (vec![at.to_string()], String::new())).await;
    }
}

/// A `tailscale` that runs `script`, with the arguments it was given.
#[cfg(unix)]
fn cli(script: &str) -> std::process::Command {
    let mut cli = std::process::Command::new("sh");
    cli.args(["-c", script, "tailscale"]);
    cli
}

#[cfg(unix)]
#[test]
fn whois_asks_about_the_caller_and_takes_no_failure_for_an_answer() {
    let peer: SocketAddr = "100.64.0.9:41000".parse().unwrap();
    let answer =
        r#"{"Node":{"ComputedName":"laptop"},"UserProfile":{"LoginName":"me@example.com"}}"#;
    let good = format!(r#"[ "$*" = "whois --json 100.64.0.9:41000" ] && echo '{answer}'"#);
    let caller = gate::whois(cli(&good), peer).unwrap();
    assert_eq!(
        (&*caller.node, &*caller.login),
        ("laptop", "me@example.com")
    );
    // An answer and a failure is a failure.
    for bad in [
        &*format!("echo '{answer}'; exit 1"),
        "echo nonsense",
        "exit 0",
    ] {
        assert_eq!(gate::whois(cli(bad), peer), None, "{bad}");
    }
    let missing = std::process::Command::new("/nonexistent/tailscale");
    assert_eq!(gate::whois(missing, peer), None);
}

#[cfg(unix)]
#[test]
fn this_machine_is_read_from_status() {
    let status = r#"{"Self":{"UserID":1,"TailscaleIPs":["100.64.0.1","192.168.1.5"]},"User":{"1":{"LoginName":"me@example.com"}}}"#;
    let good = format!(r#"[ "$*" = "status --json" ] && echo '{status}'"#);
    // Never the LAN address: only the tailnet's are listened on.
    assert_eq!(gate::me(cli(&good)), Some(me()));
    for bad in [&*format!("echo '{status}'; exit 1"), "echo nonsense"] {
        assert_eq!(gate::me(cli(bad)), None, "{bad}");
    }
}
