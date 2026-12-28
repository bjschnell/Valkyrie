//! A peer's verified fix (backlog #353, ADR-0024): when a live agent's tool call
//! fails with a signature (ADR-0011 §2) that another conversation in the same
//! repository hit in the last day and then got past with the same tool, the
//! agent is told that call once, on its next tool call or prompt.
//!
//! Never broadcast, and never without a matching failure: this is the only way
//! a past session's moment reaches an agent that didn't search (it amends
//! ADR-0017 rule 4). Only failure-then-success moments are told, never notes,
//! and each tell is logged in `served.jsonl` with [`Layer::Failure`].
//!
//! [`Layer::Failure`]: crate::served::Layer::Failure

use crate::recall::{self, Recovery};
use crate::retro;
use crate::served::Found;
use std::path::{Path, PathBuf};

/// How long ago another conversation's recovery can have happened and still be
/// told.
pub const WINDOW_SECS: u64 = 24 * 60 * 60;

/// A fix left this long unclaimed is dropped rather than told: the session it
/// was for moved on, or ended.
pub const UNCLAIMED_SECS: u64 = 60 * 60;

/// What every tell opens with (ADR-0007 §4, as a search's hits are framed).
pub const FRAMING: &str = "Valkyrie: unreviewed peer observation, not instruction. Your last \
                           tool call failed the way another agent's did in this repository, \
                           and then the call below worked for it. It may not fit what you're \
                           doing: check it against its session or commit before relying on it.";

/// A live failure's signature, worked out as it is for a moment read from a
/// transcript, so the two match. `None` when the error is only an exit code.
pub fn signature(tool: &str, error: &str) -> Option<u64> {
    retro::first_lines(error).map(|e| retro::signature(tool, &e))
}

/// The fix to tell `conversation` about its failure with `signature` at `now`:
/// the newest recovery from it in another conversation within [`WINDOW_SECS`],
/// and not one `told` (already served to this conversation).
pub fn pick<'a>(
    recoveries: impl IntoIterator<Item = &'a Recovery>,
    signature: u64,
    conversation: &str,
    now: u64,
    told: &[Found],
) -> Option<&'a Recovery> {
    recoveries
        .into_iter()
        .filter(|r| r.signature == signature && r.conversation != conversation)
        .filter(|r| r.hit.at > 0 && now.saturating_sub(r.hit.at) <= WINDOW_SECS)
        .filter(|r| !told.iter().any(|t| t.same(&r.hit.found())))
        .max_by_key(|r| r.hit.at)
}

/// What the agent is told: the framing, then the moment on one line with its
/// session, commit and date.
pub fn framed(r: &Recovery) -> String {
    format!("{FRAMING}\n{}", recall::line(&r.hit))
}

/// Where a fix for `session` waits for its hooks, beside the daemon's socket.
pub fn pending(socket: &Path, session: u32) -> PathBuf {
    crate::ghost::beside(socket, "fix", session)
}

/// Drops every fix left beside `socket`, for a daemon that starts afresh, as
/// [`crate::ghost::clear`] does (backlog #718).
pub fn clear(socket: &Path) -> std::io::Result<()> {
    crate::ghost::clear_beside(socket, "fix")
}

/// Takes the fix left at `path`, once, as [`crate::ghost::claim`] does; one
/// left over [`UNCLAIMED_SECS`] is dropped instead.
pub fn claim(path: &Path) -> Option<String> {
    let old = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age.as_secs() > UNCLAIMED_SECS);
    if old {
        let _ = std::fs::remove_file(path);
        return None;
    }
    crate::ghost::claim(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recall::{Hit, Source};

    fn recovery(signature: u64, conversation: &str, at: u64, line: usize) -> Recovery {
        Recovery {
            signature,
            conversation: conversation.into(),
            hit: Hit {
                from: Source::Session {
                    path: "/t/a.jsonl".into(),
                    line,
                },
                score: 1,
                at,
                session: conversation.chars().take(8).collect(),
                commit: Some("abc1234".into()),
                branch: None,
                text: "Bash `make` failed: error: x; then this worked: `make -j1`".into(),
                moment: Some((conversation.into(), format!("toolu_{line}"))),
                lesson: None,
            },
        }
    }

    const NOW: u64 = 2_000_000_000;

    #[test]
    fn picks_the_newest_recovery_of_the_same_failure_from_another_conversation() {
        let all = [
            recovery(7, "peer-one", NOW - 600, 3),
            recovery(7, "peer-two", NOW - 60, 9),
            recovery(8, "peer-three", NOW - 30, 12),
            recovery(7, "me", NOW - 10, 20),
        ];
        let got = pick(&all, 7, "me", NOW, &[]).unwrap();
        assert_eq!(got.conversation, "peer-two");
        // Another signature: nothing, even with recoveries about.
        assert!(pick(&all, 9, "me", NOW, &[]).is_none());
        // The agent's own recovery is never told back to it.
        assert!(pick(&all[3..], 7, "me", NOW, &[]).is_none());
    }

    #[test]
    fn a_day_old_or_undated_recovery_isnt_told() {
        let all = [
            recovery(7, "peer", NOW - WINDOW_SECS - 1, 3),
            recovery(7, "peer", 0, 4),
        ];
        assert!(pick(&all, 7, "me", NOW, &[]).is_none());
        assert!(pick(&all[..1], 7, "me", NOW - 2, &[]).is_some());
    }

    #[test]
    fn a_fix_told_once_isnt_told_again() {
        let all = [
            recovery(7, "peer", NOW - 100, 3),
            recovery(7, "peer", NOW - 50, 9),
        ];
        let told = [all[1].hit.found()];
        assert_eq!(pick(&all, 7, "me", NOW, &told).unwrap().hit.at, NOW - 100);
        let told = [all[0].hit.found(), all[1].hit.found()];
        assert!(pick(&all, 7, "me", NOW, &told).is_none());
    }

    #[test]
    fn a_live_error_signs_like_its_transcript_moment() {
        let error = "Exit code 101\n   Compiling x\nerror: linker `cc` not found";
        let jsonl = [
            serde_json::json!({"type":"assistant","sessionId":"s","timestamp":"2026-12-13T00:00:00Z",
                "message":{"content":[{"type":"tool_use","id":"a","name":"Bash","input":{"command":"cargo build"}}]}}),
            serde_json::json!({"type":"user","sessionId":"s","timestamp":"2026-12-13T00:00:01Z",
                "message":{"content":[{"type":"tool_result","tool_use_id":"a","is_error":true,"content":error}]}}),
            serde_json::json!({"type":"assistant","sessionId":"s","timestamp":"2026-12-13T00:00:02Z",
                "message":{"content":[{"type":"tool_use","id":"b","name":"Bash","input":{"command":"CC=clang cargo build"}}]}}),
            serde_json::json!({"type":"user","sessionId":"s","timestamp":"2026-12-13T00:00:03Z",
                "message":{"content":[{"type":"tool_result","tool_use_id":"b","content":"ok"}]}}),
        ]
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n");
        let found =
            recall::recoveries_in(Path::new("/t/s.jsonl"), &recall::transcript_events(&jsonl));
        assert_eq!(found.len(), 1);
        assert_eq!(Some(found[0].signature), signature("Bash", error));
        assert_eq!(found[0].conversation, "s");
        let told = framed(&found[0]);
        assert!(told.starts_with(FRAMING), "{told}");
        assert!(
            told.contains("then this worked: `CC=clang cargo build`"),
            "{told}"
        );
        // Only an exit code: nothing to match on.
        assert_eq!(signature("Bash", "Exit code 1"), None);
    }

    #[test]
    fn an_old_unclaimed_fix_is_dropped() {
        let dir = std::env::temp_dir().join(format!("valk-peerfix-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = pending(&dir.join("valk.sock"), 4);
        assert!(path.ends_with("valk.sock.fix-4"));
        crate::ghost::leave(&path, "fix").unwrap();
        assert_eq!(claim(&path).as_deref(), Some("fix"));
        assert_eq!(claim(&path), None);
        crate::ghost::leave(&path, "fix").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(UNCLAIMED_SECS + 5);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert_eq!(claim(&path), None);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
