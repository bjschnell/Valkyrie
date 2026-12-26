//! What a window lets its page do, and what the app asks before it does what the
//! page asked for.

use crate::hosts::{Signal, signal};
use std::net::SocketAddr;
use valkyrie_proto::remote::Host;

/// Where the page goes to say it isn't paired, or to switch hosts (`signal`).
/// Never loaded: the window's navigation is where the app hears of it. A page can
/// say only these, so it has no way to call into the app.
const SIGNAL: &str = "valk-desktop";

/// What becomes of a link followed in a window.
#[derive(Debug, PartialEq, Eq)]
pub enum Goes {
    /// The web app's own page: the window loads it.
    Here,
    /// The page said something, or `None` for nothing this app knows.
    Said(Option<Signal>),
    /// A web link out of the app.
    Browser,
    /// Any other scheme would go to whatever the system has for it (a file, a
    /// network share, a program's own handler), with no browser in between to ask.
    Nowhere,
}

/// What becomes of `url`, given with its parts, in the window opened on `addr`: the
/// one address whose pages are the web app's own.
pub fn goes(
    url: &str,
    scheme: &str,
    host: Option<&str>,
    port: Option<u16>,
    addr: SocketAddr,
) -> Goes {
    match scheme {
        SIGNAL => Goes::Said(signal(url)),
        "http" if host == Some("127.0.0.1") && port == Some(addr.port()) => Goes::Here,
        "http" | "https" => Goes::Browser,
        _ => Goes::Nowhere,
    }
}

/// Asked before the app pairs with `host`'s Valkyrie, or this computer's.
pub fn ask_to_pair(host: Option<&Host>) -> String {
    match host {
        None => "Pair this app with Valkyrie on this computer?\n\n\
                 It can then do what you do in a terminal: start agents, answer them \
                 and type into their sessions."
            .to_owned(),
        Some(host) => format!(
            "Pair this app with Valkyrie on {host}?\n\n\
             It can then do there what you do in a terminal over SSH: start agents, \
             answer them and type into their sessions."
        ),
    }
}

/// Asked before the app connects to a host that isn't one of yours yet.
pub fn ask_to_connect(host: &Host) -> String {
    format!(
        "Connect to {host} over SSH?\n\n\
         Valkyrie starts its web app there if it isn't running, and opens it in \
         a window of its own. It's added to your hosts (`valk remote ls`). Your \
         SSH key or agent must get in without a password."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_web_apps_own_address_loads_in_the_window() {
        let addr: SocketAddr = "127.0.0.1:8790".parse().unwrap();
        let at = |url: &str| {
            let (scheme, rest) = url.split_once("://").unwrap();
            let host = rest.split('/').next().unwrap();
            let (host, port) = host.split_once(':').unwrap_or((host, ""));
            goes(url, scheme, Some(host), port.parse().ok(), addr)
        };
        assert_eq!(at("http://127.0.0.1:8790/"), Goes::Here);
        assert_eq!(at("http://127.0.0.1:8790/#pair=abc"), Goes::Here);
        assert_eq!(at("http://127.0.0.1:8790/assets/index.js"), Goes::Here);
        // Another port, another spelling, another scheme, another machine: the
        // browser's, not the window's.
        for url in [
            "http://127.0.0.1:8791/",
            "http://localhost:8790/",
            "https://127.0.0.1:8790/",
            "http://127.0.0.1.example.com:8790/",
            "https://github.com/bjschnell/Valkyrie",
        ] {
            assert_eq!(at(url), Goes::Browser, "{url}");
        }
        // Nothing with no browser in between.
        for url in ["file:///etc/passwd", "smb://127.0.0.1:8790/x", "ssh://box"] {
            assert_eq!(at(url), Goes::Nowhere, "{url}");
        }
        assert_eq!(at("valk-desktop://pair"), Goes::Said(Some(Signal::Pair)));
        assert_eq!(at("valk-desktop://quit"), Goes::Said(None));
    }

    #[test]
    fn a_question_names_the_machine_it_is_about() {
        let host = Host::parse("me@box").unwrap();
        assert!(ask_to_pair(None).starts_with("Pair this app with Valkyrie on this computer?"));
        assert!(ask_to_pair(Some(&host)).starts_with("Pair this app with Valkyrie on me@box?"));
        let connect = ask_to_connect(&host);
        assert!(connect.starts_with("Connect to me@box over SSH?"));
        assert!(connect.contains("It's added to your hosts"));
    }
}
