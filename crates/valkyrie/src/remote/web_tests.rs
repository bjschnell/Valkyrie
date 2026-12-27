//! The other machine's web app and daemon, over a stand-in for `ssh`: what's
//! asked there, and what the user reads when it goes wrong.

use super::*;
use crate::alone_tests::{Ran, alone, calls, until};
use std::io::{Read as _, Write as _};
use std::net::SocketAddr;

/// `ssh`: `$UP` and `$SETUP` are what `valk web up` and `valk setup web` there
/// exit with, `$ADDRESS` what `valk web address` prints and `$LINK` `valk web
/// open`. The tunnel says it's forwarded, as `ssh` runs its `LocalCommand` then,
/// and holds until `$HOME/closed` is there; with `$HOME/late`, it finds the port
/// taken only after a while. With `$HOME/drops`, it closes while the link is made.
const SSH: &str = r#"case "$*" in
  *" web up") exit "$UP";;
  *" setup web --local") exit "$SETUP";;
  *" web address") echo "Welcome to box"; echo "$ADDRESS";;
  *" -N "*) if [ -e "$HOME/late" ]; then /bin/sleep 1; exit 255; fi
    echo valk-forwarded; until [ -e "$HOME/closed" ]; do /bin/sleep 0.02; done
    : > "$HOME/ended"; exit 255;;
  *" open --print") if [ -e "$HOME/drops" ]; then
      : > "$HOME/closed"; until [ -e "$HOME/ended" ]; do /bin/sleep 0.02; done; /bin/sleep 0.2
    fi
    printf '%s\r\n' "$LINK"; echo "from there" >&2;;
  *" bridge") [ -e "$HOME/reply" ] || { echo "me@box: Permission denied" >&2; exit 255; }
    /usr/bin/head -c 1 > /dev/null; /bin/cat "$HOME/reply"; /bin/cat > /dev/null;;
  *) echo "not faked: $*" >&2; exit 1;;
esac"#;

fn there(test: &str, env: &[(&str, &str)], body: impl AsyncFnOnce(&Path, Host)) -> Option<Ran> {
    let mut all = vec![
        ("UP", "0"),
        ("SETUP", "0"),
        ("ADDRESS", "127.0.0.1:8799"),
        ("LINK", "http://127.0.0.1:8799/#pair=Code-1"),
    ];
    all.extend(env);
    let programs = [("ssh", SSH), ("xdg-open", ""), ("open", "")];
    alone(test, &programs, &all, |dir| {
        std::fs::create_dir_all(dir.join("home")).unwrap();
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(body(dir, Host::parse("box").unwrap()))
    })
}

/// What was run there, in order: the end of each command line.
fn asked(dir: &Path) -> Vec<String> {
    let ends = |c: &String| c.rsplit_once(" valk ").map(|(_, a)| a.to_owned());
    calls(dir).iter().filter_map(ends).collect()
}

fn serve(listener: std::net::TcpListener) {
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let _ = stream.read(&mut [0; 256]);
            let _ = stream.write_all(b"HTTP/1.0 200 OK\r\n\r\n");
        }
    });
}

/// A port of its own, which `box` is given, where a web app answers once the
/// tunnel's `ssh` has started.
fn answering(dir: &Path, host: &Host) -> u16 {
    let port = free_port();
    known_on(host, port);
    let dir = dir.to_owned();
    std::thread::spawn(move || {
        until("the tunnel", || {
            calls(&dir).iter().any(|c| c.contains(" -N "))
        });
        serve(std::net::TcpListener::bind(("127.0.0.1", port)).unwrap());
    });
    port
}

/// Nobody answers on it: bound, then let go.
fn free_port() -> u16 {
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    free.local_addr().unwrap().port()
}

fn known_on(host: &Host, port: u16) {
    let file = remote::hosts_file();
    valkyrie_proto::private_dir_all(file.parent().unwrap()).unwrap();
    let hosts = serde_json::json!({ "hosts": [{ "host": host, "port": port }] });
    std::fs::write(file, hosts.to_string()).unwrap();
}

#[test]
fn the_other_machines_web_app_opens_here_paired_until_the_tunnel_goes() {
    let test = concat!(
        module_path!(),
        "::the_other_machines_web_app_opens_here_paired_until_the_tunnel_goes"
    );
    let ran = there(test, &[], async |dir, host| {
        let port = answering(dir, &host);
        let link = format!("http://127.0.0.1:{port}/#pair=Code-1");
        let (at, opened) = (dir.to_owned(), format!("open {link}"));
        std::thread::spawn(move || {
            until("the browser", || {
                calls(&at).iter().any(|c| c.ends_with(&opened))
            });
            std::fs::write(at.join("home/closed"), "").unwrap();
        });
        let ended = web(&host).await.unwrap_err().to_string();
        assert!(ended.starts_with("the tunnel to box closed ("), "{ended}");
        assert_eq!(
            asked(dir),
            [
                "web up",
                "web address",
                "web --listen 127.0.0.1:8799 open --print"
            ]
        );
        // It pairs only for a person at a terminal, so it's given one.
        let paired = calls(dir).into_iter().find(|c| c.ends_with("open --print"));
        assert!(paired.unwrap().contains(" -tt box "));
        let forward = format!(" -N -L 127.0.0.1:{port}:127.0.0.1:8799 box");
        assert!(calls(dir).iter().any(|c| c.ends_with(&forward)));
        println!("on {port}");
    });
    if let Some(ran) = ran {
        assert!(ran.out.contains("opened box's web app in your browser"));
        let port = ran
            .out
            .split_once("\non ")
            .unwrap()
            .1
            .lines()
            .next()
            .unwrap();
        assert!(ran.out.contains(&format!(
            "box stays on http://127.0.0.1:{port} until Ctrl-C"
        )));
    }
}

#[test]
fn a_tunnel_that_ends_at_once_names_the_port() {
    let test = concat!(
        module_path!(),
        "::a_tunnel_that_ends_at_once_names_the_port"
    );
    there(test, &[], async |dir, host| {
        let port = free_port();
        known_on(&host, port);
        std::fs::write(dir.join("home/closed"), "").unwrap();
        let ended = web(&host).await.unwrap_err().to_string();
        assert!(
            ended.starts_with("the tunnel to box's 127.0.0.1:8799 closed (")
                && ended.ends_with(&format!("is port {port} free here?")),
            "{ended}"
        );
        assert!(!asked(dir).iter().any(|a| a.contains("open")), "paired");
    });
}

/// Another program on the port would be sent the pairing code (backlog #648).
#[test]
fn a_port_taken_here_is_named_and_nothing_is_paired() {
    let test = concat!(
        module_path!(),
        "::a_port_taken_here_is_named_and_nothing_is_paired"
    );
    there(test, &[], async |dir, host| {
        let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = other.local_addr().unwrap().port();
        serve(other);
        known_on(&host, port);
        // Ends the tunnel, were there one.
        std::fs::write(dir.join("home/closed"), "").unwrap();
        let said = web(&host).await.unwrap_err().to_string();
        assert!(said.contains(&format!("port {port} ")), "{said}");
        assert!(!calls(dir).iter().any(|c| c.contains(" -N ")), "forwarded");
        assert!(!asked(dir).iter().any(|a| a.contains("open")), "paired");
    });
}

/// The same, taken between the check and `ssh` getting to it.
#[test]
fn a_port_taken_while_ssh_connects_is_not_the_tunnel() {
    let test = concat!(
        module_path!(),
        "::a_port_taken_while_ssh_connects_is_not_the_tunnel"
    );
    there(test, &[], async |dir, host| {
        let port = answering(dir, &host);
        std::fs::write(dir.join("home/late"), "").unwrap();
        let said = web(&host).await.unwrap_err().to_string();
        assert!(
            said.ends_with(&format!("is port {port} free here?")),
            "{said}"
        );
        assert!(!asked(dir).iter().any(|a| a.contains("open")), "paired");
    });
}

/// Whatever has the port by then would get the code (backlog #652).
#[test]
fn a_tunnel_that_closes_while_the_link_is_made_opens_nothing() {
    let test = concat!(
        module_path!(),
        "::a_tunnel_that_closes_while_the_link_is_made_opens_nothing"
    );
    let ran = there(test, &[], async |dir, host| {
        answering(dir, &host);
        std::fs::write(dir.join("home/drops"), "").unwrap();
        let said = web(&host).await.unwrap_err().to_string();
        assert!(said.starts_with("the tunnel to box closed ("), "{said}");
        assert!(asked(dir).iter().any(|a| a.ends_with("open --print")));
    });
    if let Some(ran) = ran {
        assert!(!ran.out.contains("#pair="), "{}", ran.out);
    }
}

#[test]
fn a_web_app_that_cant_start_there_is_said() {
    let test = concat!(module_path!(), "::a_web_app_that_cant_start_there_is_said");
    there(test, &[("UP", "1")], async |dir, host| {
        let e = remote::start_web(&host, Auth::Never).await.unwrap_err();
        assert_eq!(
            e.to_string(),
            "the web app isn't running on box; `valk web` there says why"
        );
        assert_eq!(asked(dir), ["web up"]);
        assert!(calls(dir)[0].contains("BatchMode=yes"));
    });
}

/// A `valk` there from before `web up` and `web address`: clap's usage error.
#[test]
fn an_older_valk_there_is_asked_the_old_way() {
    let test = concat!(module_path!(), "::an_older_valk_there_is_asked_the_old_way");
    let env = [("UP", "2"), ("ADDRESS", "error: unrecognized")];
    there(test, &env, async |dir, host| {
        let at = remote::start_web(&host, Auth::Ask).await.unwrap();
        assert_eq!(
            at,
            SocketAddr::from(([127, 0, 0, 1], remote::REMOTE_WEB_PORT))
        );
        assert_eq!(asked(dir), ["web up", "setup web --local", "web address"]);
    });
}

#[test]
fn an_older_valk_there_that_fails_too_is_said() {
    let test = concat!(
        module_path!(),
        "::an_older_valk_there_that_fails_too_is_said"
    );
    there(test, &[("UP", "2"), ("SETUP", "1")], async |_, host| {
        let e = remote::start_web(&host, Auth::Ask).await.unwrap_err();
        assert_eq!(
            e.to_string(),
            "couldn't start valk web on box (`valk setup web --local` there failed)"
        );
    });
}

#[test]
fn no_pairing_link_there_quotes_what_was_said() {
    let test = concat!(
        module_path!(),
        "::no_pairing_link_there_quotes_what_was_said"
    );
    there(test, &[("LINK", "not for an agent")], async |_, host| {
        let at = "0.0.0.0:8799".parse().unwrap();
        let link = remote::pairing_link(&host, Auth::Ask, "http://127.0.0.1:8791/", at);
        assert_eq!(
            link.await.unwrap_err().to_string(),
            "box made no pairing link: not for an agent from there"
        );
    });
}

#[test]
fn a_host_that_refuses_is_quoted_and_a_newer_one_is_named() {
    let test = concat!(
        module_path!(),
        "::a_host_that_refuses_is_quoted_and_a_newer_one_is_named"
    );
    there(test, &[], async |dir, host| {
        let proxy = Proxy::start(host, None).unwrap();
        let connect = async || {
            let conn = proxy.handle().connect(&proxy.socket).await;
            conn.map(drop).unwrap_err().to_string()
        };
        assert_eq!(
            connect().await,
            "couldn't reach valk on box: me@box: Permission denied"
        );
        // Then one that answers `hello` with another protocol.
        let hello = serde_json::json!({
            "t": "ok", "req": 1,
            "reply": { "t": "hello", "protocol": 9999, "generation": 0 },
        });
        let reply = dir.join("home/reply");
        std::fs::write(&reply, valkyrie_proto::codec::encode(&hello).unwrap()).unwrap();
        let said = connect().await;
        assert!(
            said.starts_with("valk on box speaks protocol 9999, this one "),
            "{said}"
        );
        // Neither got through, so `ssh` may still ask for a password.
        assert!(!calls(dir).iter().any(|c| c.contains("BatchMode")));
        let socket = proxy.socket.clone();
        drop(proxy);
        assert!(!socket.exists());
    });
}

/// The terminal is the TUI's once a connection got through: a password asked
/// for on a reconnect would be typed into it.
#[test]
fn ssh_never_asks_on_the_terminal_once_connected() {
    let test = concat!(
        module_path!(),
        "::ssh_never_asks_on_the_terminal_once_connected"
    );
    there(test, &[], async |dir, host| {
        let hello = serde_json::json!({
            "t": "ok", "req": 1,
            "reply": { "t": "hello", "protocol": valkyrie_proto::PROTOCOL, "generation": 0 },
        });
        let reply = valkyrie_proto::codec::encode(&hello).unwrap();
        std::fs::write(dir.join("home/reply"), reply).unwrap();
        let proxy = Proxy::start(host, None).unwrap();
        for _ in 0..2 {
            proxy.handle().connect(&proxy.socket).await.unwrap();
        }
        let quiet: Vec<bool> = calls(dir)
            .iter()
            .map(|c| c.contains("BatchMode=yes"))
            .collect();
        assert_eq!(quiet, [false, true]);
    });
}
