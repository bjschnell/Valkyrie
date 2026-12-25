//! What a row on the connections screen says of a host that didn't say hello.

use super::*;
use serde_json::json;

fn status() -> serde_json::Value {
    json!({
        "Self": {"UserID": 1, "TailscaleIPs": ["100.64.0.1"]},
        "User": {"1": {"LoginName": "me@example.com"}, "2": {"LoginName": "them@example.com"}},
        "Peer": {"k": {"DNSName": "theirs.tail1.ts.net.", "UserID": 2, "TailscaleIPs": ["100.64.0.6"]}},
    })
}

fn why(probe: &HostProbe) -> &str {
    match &probe.answer {
        HostAnswer::Unreachable(why) => why,
        other => panic!("{other:?}"),
    }
}

/// None of these is asked anything: the refusal comes from the list and from
/// what Tailscale says.
#[test]
fn a_host_that_isnt_yours_is_never_asked() {
    let entries = ["theirs", "nobody:7900", "not a name"].map(String::from);
    let rows = probe(&entries, Some(status()), &["nobody".into()]);
    let named: Vec<_> = rows.iter().map(|r| (&*r.entry, r.pushes)).collect();
    assert_eq!(
        named,
        [
            ("theirs", false),
            ("nobody:7900", true),
            ("not a name", false)
        ]
    );
    assert!(why(&rows[0]).contains("owned by another login"));
    assert!(why(&rows[1]).contains("doesn't list nobody"));
    assert!(why(&rows[2]).contains("isn't a machine name"));
}

#[test]
fn without_tailscale_every_row_says_so() {
    let rows = probe(&["box".into(), "den".into()], None, &[]);
    assert_eq!(rows.len(), 2);
    for row in &rows {
        assert!(why(row).contains("Tailscale is missing or logged out"));
    }
}

/// A server that reads the request and answers with `reply`.
fn answers(reply: &'static str) -> SocketAddr {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let (mut tcp, _) = listener.accept().unwrap();
        if reply.is_empty() {
            // As the gate does: hangs up with the request unread.
            let _ = tcp.peek(&mut [0]);
            return;
        }
        let _ = tcp.read(&mut [0; 1024]);
        let _ = tcp.write_all(reply.as_bytes());
    });
    at
}

#[test]
fn a_gate_that_hangs_up_reads_as_a_refusal() {
    let HostAnswer::Unreachable(why) = hello(answers(""), "box") else {
        panic!("reached");
    };
    assert!(why.contains("gate refused this machine"), "{why}");
}

#[test]
fn an_answer_without_a_version_is_an_older_host() {
    let at = answers("HTTP/1.1 200 OK\r\n\r\n<html>");
    assert_eq!(hello(at, "box"), HostAnswer::Older);
}
