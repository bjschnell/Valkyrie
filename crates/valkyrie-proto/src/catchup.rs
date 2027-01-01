//! The catch-up at the top of a session that waits on the user (backlog #761): what
//! it was about, from its wrap-up, Needs you and the backlog, so nobody has to
//! remember. `web/src/lib/catchUp.ts` mirrors it; both are tested on `catchup.json`.

use crate::{AgentState, AskKind, Item, Move, SessionInfo, Stand, chain_after};

/// How many of the items it frees up are named; the rest are a count.
const NAMED: usize = 3;

/// What a session waits on the user for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// Its agent's own question, or its moves in Needs you, in the words there.
    You(String),
    /// It can't go on by itself: why.
    Stopped(String),
}

/// Each part is `None` when nothing is known of it, never a guess.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatchUp {
    /// What its agent last said it got done.
    pub so_far: Option<String>,
    pub asked: Option<Asked>,
    /// The items that wait on its own; `None` without one.
    pub frees: Option<String>,
}

/// Whether `info` waits on the user, so it has a catch-up. Alt-n goes to the same ones,
/// and to a plain terminal's bell, which has nothing to catch up on.
pub fn waits(info: &SessionInfo) -> bool {
    info.exited.is_none()
        && info.unattended.is_none()
        && info.status.ask != Some(AskKind::Bell)
        && matches!(
            info.stands(),
            Stand::NeedsYou | Stand::Blocked | Stand::Stopped
        )
}

/// `item` is the one it's on, `flag` the supervisor's reason on it, if any.
pub fn catch_up(
    info: &SessionInfo,
    item: Option<&Item>,
    items: &[Item],
    moves: &[Move],
    flag: Option<&str>,
) -> CatchUp {
    let done = info.wrap.as_ref().map(|w| w.done.trim());
    CatchUp {
        so_far: done.filter(|d| !d.is_empty()).map(str::to_owned),
        asked: asked(info, moves, flag),
        frees: item
            .filter(|i| !i.closed())
            .map(|i| frees(i, &chain_after(i, items))),
    }
}

fn asked(info: &SessionInfo, moves: &[Move], flag: Option<&str>) -> Option<Asked> {
    let status = &info.status;
    let summary = || status.summary.clone().filter(|s| !s.is_empty());
    if status.state == AgentState::NeedsInput {
        return summary().map(Asked::You);
    }
    // Mid-turn or failed, what an earlier turn left isn't what it waits for.
    if matches!(status.state, AgentState::ReviewReady | AgentState::Idle) {
        let mut said: Vec<&str> = (moves.iter())
            .filter(|m| !m.quiet && m.sessions.contains(&info.id))
            .map(|m| m.text.as_str())
            .collect();
        if said.is_empty() {
            // The checked ones, though there be none.
            said = match (&info.work, &info.wrap) {
                (Some(w), _) => w.you.iter().map(String::as_str).collect(),
                (None, Some(w)) if !w.was => w.you.iter().map(String::as_str).collect(),
                _ => Vec::new(),
            };
        }
        if !said.is_empty() {
            // `answer: pnpm or npm?` in a list of moves; here the label says that much.
            let bare = said.iter().map(|s| s.strip_prefix("answer: ").unwrap_or(s));
            return Some(Asked::You(bare.collect::<Vec<_>>().join(", ")));
        }
    }
    let stand = info.stands();
    if !matches!(stand, Stand::Blocked | Stand::Stopped) {
        return None;
    }
    let failed = || summary().filter(|_| status.state == AgentState::Blocked);
    let why = (flag.map(str::to_owned)).or_else(failed);
    Some(Asked::Stopped(
        why.unwrap_or_else(|| stand.label(status.state).to_owned()),
    ))
}

/// `2 pieces: #25 Email settings, #26 Quiet hours`.
fn frees(item: &Item, behind: &[&Item]) -> String {
    if behind.is_empty() {
        return "Nothing else waits on this".into();
    }
    let named = behind.iter().take(NAMED).map(|i| {
        let repo = (i.project.as_ref())
            .filter(|_| i.project != item.project)
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        format!("{repo}#{} {}", i.number, i.title)
    });
    let named = named.collect::<Vec<_>>().join(", ");
    let more = match behind.len().saturating_sub(NAMED) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    let s = if behind.len() == 1 { "" } else { "s" };
    format!("{} piece{s}: {named}{more}", behind.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn merged(mut base: Value, more: &Value) -> Value {
        for (k, v) in more.as_object().unwrap() {
            base[k] = v.clone();
        }
        base
    }

    /// The cases the web app is tested on too (`catchUp.test.ts`).
    #[test]
    fn says_what_is_known_on_the_shared_cases() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../tests/fixtures/catchup.json")).unwrap();
        for c in cases {
            let name = &c["name"];
            let status = json!({"agent": "claude", "state": "idle", "ask": null,
                "summary": null, "since_ms": 1, "seq": 1, "seen": true, "hooked": true});
            let mut session = json!({"id": 1, "name": "s1", "command": [], "cwd": "/app",
                "pid": null, "created_unix": 1, "title": null, "clients": 0, "exited": null});
            session = merged(session, &c["session"]);
            session["status"] = merged(status, c.get("status").unwrap_or(&json!({})));
            let info: SessionInfo = serde_json::from_value(session).unwrap();
            let list = |key: &str| c[key].as_array().cloned().unwrap_or_default();
            let items: Vec<Item> = (list("items").iter())
                .map(|i| {
                    let base = json!({"number": i["id"], "status": "open", "project": "/app",
                        "created": 1, "updated": 1});
                    serde_json::from_value(merged(base, i)).unwrap()
                })
                .collect();
            let moves: Vec<Move> = (list("moves").iter())
                .map(|m| {
                    let base = json!({"kind": "other", "what": "", "from": [], "last_ms": 1,
                        "door": {"to": "session", "id": 1}});
                    serde_json::from_value(merged(base, m)).unwrap()
                })
                .collect();
            assert_eq!(json!(waits(&info)), c["waits"], "{name}");
            let item = items
                .iter()
                .find(|i| Some(i.id) == c["on"].as_u64().map(|n| n as u32));
            let got = catch_up(&info, item, &items, &moves, c["flag"].as_str());
            let (asks, stopped) = match got.asked {
                Some(Asked::You(s)) => (Some(s), None),
                Some(Asked::Stopped(s)) => (None, Some(s)),
                None => (None, None),
            };
            let got = json!({"so_far": got.so_far, "asks": asks, "stopped": stopped,
                "frees": got.frees});
            let none = json!({"so_far": null, "asks": null, "stopped": null, "frees": null});
            assert_eq!(got, merged(none, &c["want"]), "{name}");
        }
    }
}
