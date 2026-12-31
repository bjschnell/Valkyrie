//! Every route of both listeners, asked by someone who isn't a paired device.
//! The tables are checked against the routers' source, so a new route fails here
//! until it says who may use it.

use crate::tests::{
    browser, far_with_tokens, get_req, next_frame, post_json, proxy_app, serve, serve_host,
    test_app,
};
use crate::{App, auth, hostproxy};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;

/// Who a route answers.
enum Wants {
    /// A paired device's token: this request without one is refused.
    Device(&'static str, &'static str, &'static str),
    /// Anyone who reaches the listener, and why that's safe.
    Anyone(#[allow(dead_code)] &'static str),
}
use Wants::{Anyone, Device};

const SUBSCRIPTION: &str =
    r#"{"endpoint":"https://push.example/x","keys":{"p256dh":"a","auth":"b"}}"#;
const WS: &str = "a WebSocket is closed with 4401 (`no_websocket_opens_without_a_devices_token`)";

const WEB: &[(&str, Wants)] = &[
    ("/api/pair", Anyone("takes only an open pairing code")),
    ("/api/pair/code", Device("POST", "/api/pair/code", "")),
    ("/api/pair/code/{id}", Device("GET", "/api/pair/code/x", "")),
    (
        "/api/proof/{id}",
        Anyone("answers only a nonce written in the user's own folder"),
    ),
    ("/api/push", Device("GET", "/api/push", "")),
    (
        "/api/push/subscribe",
        Device("POST", "/api/push/subscribe", SUBSCRIPTION),
    ),
    (
        "/api/push/unsubscribe",
        Device(
            "POST",
            "/api/push/unsubscribe",
            r#"{"endpoint":"https://push.example/x"}"#,
        ),
    ),
    ("/api/push/test", Device("POST", "/api/push/test", "")),
    ("/api/places", Device("GET", "/api/places", "")),
    ("/api/dirs", Device("GET", "/api/dirs?path=/", "")),
    ("/api/review/{session}", Device("GET", "/api/review/1", "")),
    (
        "/api/step-image/{item}/{name}",
        Device("GET", "/api/step-image/1/1-1.png", ""),
    ),
    (
        "/api/picture/{session}/{id}",
        Device("GET", "/api/picture/1/1", ""),
    ),
    (
        "/picture-frame",
        Anyone("an empty page: the app writes into it what a device's token got"),
    ),
    (
        "/api/upload",
        Device("POST", "/api/upload?name=a.txt", "hi"),
    ),
    ("/api/themes", Device("GET", "/api/themes", "")),
    (
        "/themes/{key}/{name}/{*rest}",
        Anyone("needs the key only /api/themes gives out"),
    ),
    ("/ws", Anyone(WS)),
    ("/hosts/{name}/ws", Anyone(WS)),
    (
        "/hosts/{name}/api/pair",
        Device("POST", "/hosts/box/api/pair", "{}"),
    ),
    (
        "/hosts/{name}/api/watch",
        Device("POST", "/hosts/box/api/watch", r#"{"token":"t"}"#),
    ),
    (
        "/hosts/{name}/api/review/{session}",
        Device("GET", "/hosts/box/api/review/1", ""),
    ),
    (
        "/hosts/{host}/api/step-image/{item}/{name}",
        Device("GET", "/hosts/box/api/step-image/1/1-1.png", ""),
    ),
    (
        "/hosts/{host}/api/picture/{session}/{id}",
        Device("GET", "/hosts/box/api/picture/1/1", ""),
    ),
    (
        "/hosts/{name}/api/upload",
        Device("POST", "/hosts/box/api/upload?name=a", "hi"),
    ),
    ("/api/watching", Device("GET", "/api/watching", "")),
];

const HOST: &[(&str, Wants)] = &[
    ("/api/pair", Anyone("takes only an open pairing code")),
    ("/api/watch", Device("POST", "/api/watch", "")),
    (
        "/api/hello",
        Anyone("a version, to a machine the gate let in"),
    ),
    ("/api/review/{session}", Device("GET", "/api/review/1", "")),
    (
        "/api/step-image/{item}/{name}",
        Device("GET", "/api/step-image/1/1-1.png", ""),
    ),
    (
        "/api/picture/{session}/{id}",
        Device("GET", "/api/picture/1/1", ""),
    ),
    (
        "/api/upload",
        Device("POST", "/api/upload?name=a.txt", "hi"),
    ),
    ("/ws", Anyone(WS)),
];

/// The paths routed in the function of lib.rs that starts with `signature`.
fn routed(signature: &str) -> Vec<&'static str> {
    let source = include_str!("lib.rs");
    let body = &source[source.find(signature).expect(signature)..];
    // Not "\n}\n": a Windows checkout ends its lines in \r\n.
    let body = &body[..body.find("\n}").unwrap()];
    body.split(".route(")
        .skip(1)
        .map(|r| {
            r.trim_start()
                .trim_start_matches('"')
                .split('"')
                .next()
                .unwrap()
        })
        .collect()
}

#[test]
fn every_route_says_who_may_use_it() {
    let listed = |t: &[(&'static str, Wants)]| t.iter().map(|(r, _)| *r).collect::<Vec<_>>();
    assert_eq!(routed("fn router("), listed(WEB));
    assert_eq!(routed("pub(crate) fn host_router("), listed(HOST));
}

async fn ask(at: SocketAddr, how: &Wants, extra: &str) -> Option<(u16, String)> {
    match how {
        Device("GET", path, _) => Some(get_req(at, path, extra).await),
        Device(_, path, body) => Some(post_json(at, path, extra, body).await),
        Anyone(_) => None,
    }
}

fn bearer(token: &str) -> String {
    format!("Authorization: Bearer {token}\r\n")
}

#[tokio::test]
async fn no_route_answers_without_a_devices_token() {
    let (app, full) = proxy_app(
        "routesweb",
        Box::new(|_| panic!("looked up a host for a refused device")),
    );
    let device = app.store.check(&full).unwrap();
    let watch = app.store.new_watch("home", &device).unwrap();
    let pastes = app.pastes.clone();
    let web = serve(app).await;
    let (host_app, _, host_watch) = far_with_tokens("routeshost");
    let host_pastes = host_app.pastes.clone();
    let host = serve_host(host_app).await;
    for (at, routes, link) in [(web, WEB, &watch), (host, HOST, &host_watch)] {
        for (route, how) in routes {
            for extra in [
                String::new(),
                bearer("nonsense"),
                bearer(auth::DEV_TOKEN),
                // A watch link reads notices, and is no device.
                bearer(link),
                "Authorization: Basic eDp5\r\n".into(),
            ] {
                if let Some((code, body)) = ask(at, how, &extra).await {
                    assert_eq!(code, 401, "{route} with {extra:?}: {body}");
                }
            }
        }
    }
    // A paired browser's token, used by a page from somewhere else.
    let foreign = format!("{}Origin: https://evil.example\r\n", bearer(&full));
    for (route, how) in WEB {
        if let Some((code, _)) = ask(web, how, &foreign).await {
            assert!(code == 401 || code == 403, "{route}: {code}");
        }
    }
    assert!(
        !pastes.exists() && !host_pastes.exists(),
        "a refused upload landed"
    );
}

/// Both listeners' WebSockets, and the one to a far host, close with the code the
/// app reads as "pair again". Over the network the development token is no good even
/// on a development daemon.
#[tokio::test]
async fn no_websocket_opens_without_a_devices_token() {
    let (app, _) = proxy_app(
        "routesws",
        Box::new(|_| panic!("looked up a host for a refused device")),
    );
    let web = serve(app).await;
    let host_app = test_app("routeswshost");
    host_app.set_dev(true);
    let host = serve_host(Arc::new(host_app)).await;
    for (at, path) in [(web, "/ws"), (web, "/hosts/box/ws"), (host, "/ws")] {
        for token in ["", ", bearer.nonsense", ", bearer.dev-token"] {
            let mut ws = browser(at, path, &format!("valk.v1{token}")).await;
            let end = next_frame(&mut ws).await;
            assert_eq!(end, Err(crate::CLOSE_UNPAIRED), "{path} with {token:?}");
        }
    }
}

/// The open ones give a stranger nothing.
#[tokio::test]
async fn the_open_routes_give_a_stranger_nothing() {
    let web = serve(test_app("routesopen")).await;
    let host = serve_host(Arc::new(test_app("routesopenhost"))).await;
    let guess = r#"{"code":"guess","name":"stranger"}"#;
    for at in [web, host] {
        assert_eq!(post_json(at, "/api/pair", "", guess).await.0, 403);
    }
    for path in [
        "/api/proof/x",
        "/api/proof/..%2f..%2fdevices.json",
        "/themes/guess/dracula/index.js",
    ] {
        assert_eq!(get_req(web, path, "").await.0, 404, "{path}");
    }
}

/// `app` served, with its phone's `Authorization`.
async fn phone(name: &str) -> (SocketAddr, Arc<App>, String) {
    let (app, token) = proxy_app(name, Box::new(|_| unreachable!("no hosts in this test")));
    let app = Arc::new(app);
    let at = serve(app.clone()).await;
    (at, app, bearer(&token))
}

#[tokio::test]
async fn a_paired_phone_adds_another_with_a_code_it_can_follow() {
    let (at, _, auth) = phone("routescode").await;
    let (code, body) = post_json(at, "/api/pair/code", &auth, "").await;
    assert_eq!(code, 200, "{body}");
    let short: Value = serde_json::from_str(&body).unwrap();
    let state = format!("/api/pair/code/{}", short["id"].as_str().unwrap());
    let before = get_req(at, &state, &auth).await.1;
    let pair = json!({"code": short["code"], "name": "tablet"}).to_string();
    let (code, body) = post_json(at, "/api/pair", "", &pair).await;
    assert_eq!(code, 200, "{body}");
    let after = get_req(at, &state, &auth).await.1;
    assert_ne!(before, after);
    assert!(after.contains("tablet"), "{after}");
    // The new one is a device like any other.
    let token: Value = serde_json::from_str(&body).unwrap();
    let auth = bearer(token["token"].as_str().unwrap());
    assert_eq!(get_req(at, "/api/watching", &auth).await.0, 200);
}

#[tokio::test]
async fn a_device_manages_only_its_own_push_subscription() {
    let (at, app, auth) = phone("routessub").await;
    let plain = SUBSCRIPTION.replace("https://", "http://");
    assert_eq!(
        post_json(at, "/api/push/subscribe", &auth, &plain).await.0,
        400
    );
    assert!(app.store.subscriptions().is_empty());
    assert_eq!(
        post_json(at, "/api/push/subscribe", &auth, SUBSCRIPTION)
            .await
            .0,
        204
    );
    assert_eq!(app.store.subscriptions().len(), 1);
    // Another device can't end it.
    let other = app
        .store
        .pair(&app.store.new_code().unwrap(), "tablet")
        .unwrap();
    let gone = r#"{"endpoint":"https://push.example/x"}"#;
    assert_eq!(
        post_json(at, "/api/push/unsubscribe", &bearer(&other), gone)
            .await
            .0,
        204
    );
    assert_eq!(app.store.subscriptions().len(), 1);
    assert_eq!(
        post_json(at, "/api/push/unsubscribe", &auth, gone).await.0,
        204
    );
    assert!(app.store.subscriptions().is_empty());
}

#[tokio::test]
async fn a_server_that_cant_push_says_so() {
    let (at, _, auth) = phone("routesnopush").await;
    assert_eq!(get_req(at, "/api/push", &auth).await.0, 503);
    let (code, body) = post_json(at, "/api/push/test", &auth, "").await;
    assert_eq!(code, 200);
    assert!(body.contains("notifications are off"), "{body}");
}

#[cfg(unix)]
#[tokio::test]
async fn a_phone_browses_folders_and_reads_the_themes() {
    let (at, app, auth) = phone("routesdirs").await;
    let root = app.pastes.with_file_name("browse");
    std::fs::create_dir_all(root.join("project")).unwrap();
    let path = |p: &std::path::Path| format!("/api/dirs?path={}", p.display());
    let (code, body) = get_req(at, &path(&root), &auth).await;
    assert_eq!(code, 200, "{body}");
    assert!(body.contains("project"), "{body}");
    assert_eq!(get_req(at, &path(&root.join("nope")), &auth).await.0, 404);
    // With no daemon to say what runs, there's still a home to start from.
    let (code, body) = get_req(at, "/api/places", &auth).await;
    let places: Value = serde_json::from_str(&body).unwrap();
    assert_eq!((code, &places["recent"]), (200, &json!([])));
    assert_eq!(get_req(at, "/api/themes", &auth).await.0, 200);
}

#[tokio::test]
async fn an_upload_over_the_limit_is_refused_unsaved() {
    let app = test_app("routesbig");
    let body = axum::body::Body::from(vec![0u8; crate::UPLOAD_MAX + 1]);
    let res = crate::save_upload(&app, "big.bin".into(), body).await;
    assert_eq!(res.status(), 413);
    assert!(!app.pastes.exists());
}

/// A far host answering `/api/watch` with `status` and `body`.
async fn far(status: u16, body: &'static str) -> SocketAddr {
    let status = axum::http::StatusCode::from_u16(status).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let routes = axum::Router::new().fallback(move || async move { (status, body) });
    tokio::spawn(async move { axum::serve(listener, routes).await });
    at
}

#[tokio::test]
async fn turning_on_a_far_hosts_pushes_says_what_happened() {
    let ask = r#"{"token":" far-token "}"#;
    for (i, (status, body, code, says, kept)) in [
        (
            200,
            r#"{"watch":"link"}"#,
            200,
            r#"{"watching":true}"#,
            true,
        ),
        (200, "{}", 502, "sent no watch link", false),
        (404, "", 502, "can't watch yet", false),
        (
            401,
            "pair this device first",
            401,
            "pair this device",
            false,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let at = far(status, body).await;
        let (app, token) = proxy_app(&format!("routeswatch{i}"), Box::new(move |_| Ok(at)));
        let store = app.pastes.with_file_name("");
        let home = serve(app).await;
        let got = post_json(home, "/hosts/box/api/watch", &bearer(&token), ask).await;
        assert_eq!(got.0, code, "{got:?}");
        assert!(got.1.contains(says), "{got:?}");
        // The link itself never goes to the browser.
        assert!(!got.1.contains("link\""), "{got:?}");
        let store = auth::Store::open(&store).unwrap();
        assert_eq!(store.watch_tokens().contains_key("box"), kept);
        assert_eq!(
            get_req(home, "/api/watching", &bearer(&token))
                .await
                .1
                .contains("box"),
            kept
        );
    }
}

#[tokio::test]
async fn a_far_host_thats_off_is_a_502_that_names_it() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    // It hangs up on every caller, as the gate does.
    tokio::spawn(async move { while listener.accept().await.is_ok() {} });
    let (app, token) = proxy_app(
        "routesoff",
        Box::new(move |name| {
            assert_eq!(name, "box", "looked up a name that isn't one");
            Ok(at)
        }),
    );
    let home = serve(app).await;
    let auth = bearer(&token);
    for (route, how) in WEB.iter().filter(|(r, _)| r.starts_with("/hosts/")) {
        if let Some((code, body)) = ask(home, how, &auth).await {
            assert_eq!((code, &*body), (502, "can't reach box"), "{route}");
        }
    }
    // Not a machine name: refused before anything is looked up.
    let (code, _) = post_json(home, "/hosts/a.b/api/pair", &auth, "{}").await;
    assert_eq!(code, 404);
}

#[test]
fn hosts_are_refused_with_codes_the_app_tells_apart() {
    let codes = [
        crate::CLOSE_UNPAIRED,
        hostproxy::CLOSE_NOT_LISTED,
        hostproxy::CLOSE_NOT_YOURS,
        hostproxy::CLOSE_UNREACHABLE,
        hostproxy::CLOSE_FAR_UNPAIRED,
    ];
    // web/src/lib/fleet.ts reads them by number.
    assert_eq!(codes, [4401, 4404, 4403, 4502, 4411]);
}

/// A theme's module runs in the app, but its files opened on their own do nothing.
#[test]
fn a_theme_file_opened_on_its_own_may_do_nothing() {
    let res = crate::theme_response("img/a.png", b"png".to_vec());
    let header = |name: &str| res.headers()[name].to_str().unwrap();
    assert_eq!(header("content-type"), "image/png");
    assert_eq!(header("x-content-type-options"), "nosniff");
    assert_eq!(header("referrer-policy"), "no-referrer");
    let policy = header("content-security-policy");
    assert!(
        policy.contains("default-src 'none'") && policy.contains("sandbox"),
        "{policy}"
    );
}

/// A type the browser would guess at is named instead: with `nosniff`, a wrong one
/// leaves a blank page.
#[test]
fn files_go_out_as_what_they_are() {
    for (path, want) in [
        ("index.html", "text/html; charset=utf-8"),
        ("assets/index-abc.js", "text/javascript; charset=utf-8"),
        ("a.css", "text/css; charset=utf-8"),
        ("manifest.webmanifest", "application/manifest+json"),
        ("icon.svg", "image/svg+xml"),
        ("photo.jpeg", "image/jpeg"),
        ("font.woff2", "font/woff2"),
        ("m.wasm", "application/wasm"),
        ("a.json", "application/json"),
        ("a.webp", "image/webp"),
        ("a.gif", "image/gif"),
        ("favicon.ico", "image/x-icon"),
        ("robots.txt", "text/plain; charset=utf-8"),
        ("noext", "application/octet-stream"),
        ("x.exe", "application/octet-stream"),
    ] {
        assert_eq!(crate::content_type(path), want, "{path}");
    }
}

/// The daemon's sessions: their changes, and the folders they run in.
#[cfg(unix)]
#[tokio::test]
async fn a_phone_reads_a_sessions_changes_and_starts_beside_it() {
    use crate::bridge_tests::Daemon;
    let (at, app, auth) = phone("routesreview").await;
    let repo = app.pastes.with_file_name("repo");
    let plain = app.pastes.with_file_name("plain");
    for dir in [&repo, &plain] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status();
    assert!(git.unwrap().success());
    std::fs::write(repo.join("new.txt"), "a line\n").unwrap();
    let session = |id: u32, cwd: &std::path::Path, exited: Value| -> valkyrie_proto::SessionInfo {
        serde_json::from_value(json!({
            "id": id, "name": "s", "command": ["sh"], "cwd": cwd, "pid": null,
            "created_unix": 0, "title": null, "clients": 0, "exited": exited,
        }))
        .unwrap()
    };
    let sessions = vec![
        session(1, &repo, Value::Null),
        session(2, &plain, Value::Null),
        // The same folder again is listed once.
        session(3, &repo, Value::Null),
    ];
    let _daemon = Daemon::start(&app, Vec::new(), move |m| {
        (m["t"] == "list").then(|| valkyrie_proto::Reply::Sessions {
            sessions: sessions.clone(),
            layouts: Vec::new(),
        })
    });
    let (code, body) = get_req(at, "/api/review/1", &auth).await;
    assert_eq!(code, 200, "{body}");
    assert!(body.contains("new.txt"), "{body}");
    // A folder with no repository, and a session there isn't.
    assert_eq!(get_req(at, "/api/review/2", &auth).await.0, 422);
    assert_eq!(get_req(at, "/api/review/9", &auth).await.0, 404);
    let places: Value = serde_json::from_str(&get_req(at, "/api/places", &auth).await.1).unwrap();
    assert_eq!(places["recent"].as_array().unwrap().len(), 2, "{places}");
}

/// A step's image (#733): where the daemon says it is, by what it holds.
#[cfg(unix)]
#[tokio::test]
async fn a_phone_sees_a_steps_image_and_nothing_else() {
    use crate::bridge_tests::Daemon;
    let (at, app, auth) = phone("routesstep").await;
    let dir = app.pastes.with_file_name("steps");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("1-1.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    std::fs::write(dir.join("2-1.png"), b"<script>").unwrap();
    let _daemon = Daemon::start(&app, Vec::new(), move |m| {
        // One it has no answer for is refused.
        let name = m["name"].as_str().filter(|n| *n != "steps.jsonl")?;
        (m["t"] == "step_image" && m["id"] == 4).then(|| valkyrie_proto::Reply::Text {
            text: dir.join(name).display().to_string(),
        })
    });
    let of = async |path: &str| get_req(at, path, &auth).await.0;
    assert_eq!(of("/api/step-image/4/1-1.png").await, 200);
    assert_eq!(of("/api/step-image/4/2-1.png").await, 404, "not an image");
    assert_eq!(of("/api/step-image/4/3-1.png").await, 404, "gone");
    assert_eq!(of("/api/step-image/4/steps.jsonl").await, 404);
    assert_eq!(of("/api/step-image/x/1-1.png").await, 400);
}

/// What an agent showed (#744): a page goes out as text, never as a page.
#[cfg(unix)]
#[tokio::test]
async fn a_page_an_agent_showed_is_text_until_the_frame_runs_it() {
    use crate::bridge_tests::Daemon;
    let (at, app, auth) = phone("routespicture").await;
    let dir = app.pastes.with_file_name("pictures");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("1"), b"\x89PNG\r\n\x1a\n").unwrap();
    std::fs::write(dir.join("2"), b"<script>x()</script>").unwrap();
    let _daemon = Daemon::start(&app, Vec::new(), move |m| {
        (m["t"] == "picture_file" && m["session"] == 4).then(|| valkyrie_proto::Reply::Text {
            text: dir.join(m["id"].to_string()).display().to_string(),
        })
    });
    assert_eq!(get_req(at, "/api/picture/4/1", &auth).await.0, 200);
    let page = get_req(at, "/api/picture/4/2", &auth).await;
    assert_eq!((page.0, &*page.1), (200, "<script>x()</script>"));
    assert_eq!(get_req(at, "/api/picture/4/3", &auth).await.0, 404, "gone");
    assert_eq!(get_req(at, "/api/picture/5/1", &auth).await.0, 404);
    let sent = crate::theme_response("page.txt", Vec::new());
    assert_eq!(sent.headers()["content-type"], "text/plain; charset=utf-8");
    assert_eq!(sent.headers()["x-content-type-options"], "nosniff");
}

/// The frame a page runs in: an origin of its own, no network, only in the app.
#[tokio::test]
async fn the_picture_frame_shares_nothing_with_the_app() {
    let res = crate::picture_frame().await;
    assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");
    let policy = res.headers()["content-security-policy"].to_str().unwrap();
    for has in [
        "sandbox allow-scripts",
        "default-src 'none'",
        "form-action 'none'",
        "frame-ancestors 'self'",
    ] {
        assert!(policy.contains(has), "{policy}");
    }
    for not in [
        "same-origin",
        "top-navigation",
        "popups",
        "http",
        "connect-src",
    ] {
        assert!(!policy.contains(not), "{not} in {policy}");
    }
}

/// What `valk web pair` prints opens a code a phone can use.
#[test]
fn a_printed_link_pairs_once() {
    let app = test_app("routesprint");
    crate::print_pairing(&app.store, "https://box.example/", true).unwrap();
    let link = crate::pairing_link(&app.store, "https://box.example/").unwrap();
    let code = link.strip_prefix("https://box.example/#pair=").unwrap();
    assert!(app.store.pair(code, "phone").is_ok());
    assert!(app.store.pair(code, "again").is_err());
}

/// The page itself is checked on every load, so an upgrade shows; its hashed files
/// are kept for good.
#[tokio::test]
async fn only_hashed_files_are_kept_by_the_browser() {
    let cached = async |path: &str| {
        let res = crate::asset(path.parse().unwrap()).await;
        assert_eq!(res.status(), 200, "{path}");
        res.headers()["cache-control"].to_str().unwrap().to_owned()
    };
    let hashed = crate::BUILD.split(' ').next().unwrap();
    assert!(cached(hashed).await.contains("immutable"));
    for page in [
        "/",
        "/index.html",
        "/s/7",
        "/assets/gone-from-this-build.js",
    ] {
        assert_eq!(cached(page).await, "no-cache", "{page}");
    }
}

/// The key a browser subscribes with is the one pushes are signed with.
#[tokio::test]
async fn a_phone_gets_the_key_pushes_are_signed_with() {
    let (mut app, token) = proxy_app("routeskey", Box::new(|_| unreachable!("no hosts")));
    let sender = crate::push::Sender::new(&crate::push::new_secret().unwrap()).unwrap();
    let want = json!({ "key": sender.public });
    app.push = Some(sender);
    let (code, body) = get_req(serve(app).await, "/api/push", &bearer(&token)).await;
    assert_eq!(
        (code, serde_json::from_str::<Value>(&body).unwrap()),
        (200, want)
    );
}
