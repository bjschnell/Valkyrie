//! The TUI's connections screen (ADR-0026 §4, backlog #488): what each of the
//! user's other machines says without a token. The TUI holds no far token (an
//! agent here could read one), so it asks each host listener's `/api/hello`,
//! which the gate lets only the user's own machines reach, and opens a host
//! over `valk --remote` instead.

use crate::hostproxy::{self, CLOSE_NOT_LISTED};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;
use valkyrie_proto::{HostAnswer, HostProbe};

/// How long one host gets to answer: the screen asks again soon.
const WAIT: Duration = Duration::from_secs(3);
/// The most of an answer read: a version and a number.
const MOST: u64 = 4096;

/// Each entry of `hosts`, asked at once, in their order. Blocks for up to
/// `WAIT`, plus a `tailscale status`.
pub fn probe_hosts(entries: &[String]) -> Vec<HostProbe> {
    let status = hostproxy::tailscale_status();
    // Names only: the tokens stay in the file.
    let pushes: Vec<String> = crate::store()
        .map(|s| s.watch_tokens().into_keys().collect())
        .unwrap_or_default();
    probe(entries, status, &pushes)
}

fn probe(
    entries: &[String],
    status: Option<serde_json::Value>,
    pushes: &[String],
) -> Vec<HostProbe> {
    let hosts = hostproxy::parse_hosts(&valkyrie_proto::format_hosts(entries));
    std::thread::scope(|scope| {
        let asks: Vec<_> = entries
            .iter()
            .map(|entry| {
                let (hosts, status) = (&hosts, &status);
                scope.spawn(move || {
                    let name = entry.split(':').next().unwrap_or(entry);
                    let answer = match status {
                        None => HostAnswer::Unreachable(
                            "Tailscale is missing or logged out here".into(),
                        ),
                        Some(status) => match hostproxy::locate(hosts, status, name) {
                            Ok(at) => hello(at, name),
                            Err(r) if r.code == CLOSE_NOT_LISTED => {
                                HostAnswer::Unreachable(format!("{name} isn't a machine name"))
                            }
                            Err(r) => HostAnswer::Unreachable(r.why),
                        },
                    };
                    (entry.clone(), answer)
                })
            })
            .collect();
        asks.into_iter()
            .map(|ask| {
                let (entry, answer) = ask.join().unwrap_or_else(|_| {
                    (
                        String::new(),
                        HostAnswer::Unreachable("the check failed".into()),
                    )
                });
                let name = entry.split(':').next().unwrap_or(&entry).to_owned();
                HostProbe {
                    pushes: pushes.contains(&name),
                    entry,
                    answer,
                }
            })
            .collect()
    })
}

/// `GET /api/hello` at `at`, plain HTTP over the tailnet.
fn hello(at: SocketAddr, name: &str) -> HostAnswer {
    let port = at.port();
    let mut tcp = match TcpStream::connect_timeout(&at, WAIT) {
        Ok(tcp) => tcp,
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
            return HostAnswer::Unreachable(format!(
                "not listening on {port}: turn on its Web server › Other machines"
            ));
        }
        Err(_) => return HostAnswer::Unreachable(format!("{name} didn't answer on the tailnet")),
    };
    let _ = tcp.set_read_timeout(Some(WAIT));
    let _ = tcp.set_write_timeout(Some(WAIT));
    let ask = format!("GET /api/hello HTTP/1.1\r\nHost: {at}\r\nConnection: close\r\n\r\n");
    let mut got = Vec::new();
    let read = tcp
        .write_all(ask.as_bytes())
        .and_then(|()| tcp.take(MOST).read_to_end(&mut got));
    if read.is_err() && got.is_empty() {
        // The gate closes before HTTP on a caller it refuses.
        return HostAnswer::Unreachable(format!(
            "{name} closed the connection: its gate refused this machine"
        ));
    }
    parse(&got)
}

/// An HTTP answer to `/api/hello`, as a row's answer.
fn parse(got: &[u8]) -> HostAnswer {
    let text = String::from_utf8_lossy(got);
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        return HostAnswer::Unreachable("its answer wasn't HTTP".into());
    };
    let code = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .unwrap_or("");
    if code == "404" {
        return HostAnswer::Older;
    }
    if code != "200" {
        return HostAnswer::Unreachable(format!("it answered {code}"));
    }
    let json: serde_json::Value = serde_json::from_str(body.trim()).unwrap_or_default();
    match (json["version"].as_str(), json["protocol"].as_u64()) {
        (Some(version), Some(protocol)) => HostAnswer::Hello {
            version: version.to_owned(),
            protocol: protocol as u32,
        },
        _ => HostAnswer::Older,
    }
}

#[cfg(test)]
mod row_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_reads_as_a_row() {
        let ok = b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 34\r\n\r\n{\"version\":\"0.9.1\",\"protocol\":63}";
        assert_eq!(
            parse(ok),
            HostAnswer::Hello {
                version: "0.9.1".into(),
                protocol: 63
            }
        );
        assert_eq!(parse(b"HTTP/1.1 404 Not Found\r\n\r\n"), HostAnswer::Older);
        assert!(matches!(
            parse(b"HTTP/1.1 500 x\r\n\r\n"),
            HostAnswer::Unreachable(_)
        ));
        assert!(matches!(parse(b"garbage"), HostAnswer::Unreachable(_)));
    }

    /// The real route, over a real socket: what `hello` reads back.
    #[tokio::test]
    async fn hello_reads_the_host_listeners_answer() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let routes = axum::Router::new().route(
            "/api/hello",
            axum::routing::get(|| async { axum::Json(crate::hello()) }),
        );
        tokio::spawn(async move { axum::serve(listener, routes).await });
        let answer = tokio::task::spawn_blocking(move || hello(at, "box"))
            .await
            .unwrap();
        assert_eq!(
            answer,
            HostAnswer::Hello {
                version: env!("CARGO_PKG_VERSION").into(),
                protocol: valkyrie_proto::PROTOCOL
            }
        );
        // Nothing listening: refused, said plainly.
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let gone = free.local_addr().unwrap();
        drop(free);
        let answer = tokio::task::spawn_blocking(move || hello(gone, "box"))
            .await
            .unwrap();
        assert!(matches!(answer, HostAnswer::Unreachable(why) if why.contains("not listening")));
    }
}
