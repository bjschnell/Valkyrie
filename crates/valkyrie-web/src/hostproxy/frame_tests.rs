//! A frame crosses the pipe as it was, both ways, but for the one close code
//! that would mean something else at home.

use super::*;
use tungstenite::Message as Far;

#[test]
fn frames_cross_unchanged() {
    for msg in [
        Message::Text("hi".into()),
        Message::Binary(vec![0, 159].into()),
    ] {
        assert_eq!(from_tungstenite(to_tungstenite(msg.clone())), Some(msg));
    }
    // Each side answers its own pings.
    assert_eq!(from_tungstenite(Far::Ping(vec![1].into())), None);
    assert_eq!(from_tungstenite(Far::Pong(vec![1].into())), None);
    let ping = to_tungstenite(Message::Ping(vec![1].into()));
    assert_eq!(ping, Far::Ping(vec![1].into()));
    let pong = to_tungstenite(Message::Pong(vec![1].into()));
    assert_eq!(pong, Far::Pong(vec![1].into()));
}

#[test]
fn only_the_far_hosts_unpaired_code_changes() {
    for (theirs, ours) in [(crate::CLOSE_UNPAIRED, CLOSE_FAR_UNPAIRED), (4000, 4000)] {
        let close = Message::Close(Some(CloseFrame {
            code: theirs,
            reason: "why".into(),
        }));
        let Some(Message::Close(Some(got))) = from_tungstenite(to_tungstenite(close)) else {
            panic!("no close")
        };
        assert_eq!((got.code, got.reason.as_str()), (ours, "why"));
    }
    assert_eq!(
        from_tungstenite(Far::Close(None)),
        Some(Message::Close(None))
    );
}
