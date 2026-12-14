//! A peer's verified fix (backlog #353, ADR-0024): a live Claude agent's tool
//! call failed with a signature another conversation in the repository got past
//! in the last day, so the call that worked for it is left for this session's
//! hooks to claim on the agent's next tool call or prompt, once per signature,
//! and logged as served.

use crate::Registry;
use crate::lock::Locked;
use crate::session::Session;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;
use valkyrie_context::peerfix;
use valkyrie_context::recall::{self, Recovery};
use valkyrie_context::served::{Found, FoundServe, Layer};

/// A main-thread tool call that failed, as a hook told it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failed {
    pub signature: u64,
    /// The agent's own session id, which its serves are logged under.
    pub conversation: String,
}

/// The failure a hook reports, if it's one a peer's fix could answer: a
/// main-thread call (a subagent's are its own) that wasn't interrupted, with
/// more to its error than an exit code.
pub(crate) fn failed(payload: &Value) -> Option<Failed> {
    if payload["hook_event_name"] != "PostToolUseFailure"
        || payload["is_interrupt"] == true
        || !payload["agent_id"].is_null()
    {
        return None;
    }
    let tool = payload["tool_name"].as_str()?;
    let error = payload["error"].as_str()?;
    Some(Failed {
        signature: peerfix::signature(tool, error)?,
        conversation: payload["session_id"].as_str()?.to_owned(),
    })
}

/// Whether peers' fixes are told: Context on, and `peer_fixes` not off
/// (`$VALK_PEER_FIXES` over it).
fn enabled() -> bool {
    crate::supervise::context_on() && valkyrie_proto::setting_on("VALK_PEER_FIXES", "peer_fixes")
}

/// Each file's recoveries as last read, by its size and time, so a failure
/// re-reads only what changed since.
type Cached = (u64, SystemTime, Vec<Recovery>);
static READ: LazyLock<Mutex<HashMap<PathBuf, Cached>>> = LazyLock::new(Default::default);

/// The recoveries in `path`, from the cache while it hasn't changed. `parse`
/// turns its text into events.
fn recoveries(
    path: &Path,
    parse: impl FnOnce(&str) -> Vec<(usize, Value)>,
) -> Option<Vec<Recovery>> {
    let meta = std::fs::metadata(path).ok()?;
    let (len, modified) = (meta.len(), meta.modified().ok()?);
    if let Some((l, m, found)) = READ.locked().get(path)
        && *l == len
        && *m == modified
    {
        return Some(found.clone());
    }
    let text = std::fs::read_to_string(path).ok()?;
    let found = recall::recoveries_in(path, &parse(&text));
    READ.locked()
        .insert(path.to_owned(), (len, modified, found.clone()));
    Some(found)
}

/// Whether `path` changed within the window: an older file can't hold a
/// recovery recent enough.
fn recent(path: &Path, now: SystemTime) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|m| now.duration_since(m).ok())
        .is_none_or(|age| age.as_secs() <= peerfix::WINDOW_SECS)
}

impl Registry {
    /// Looks for a peer's fix for `failed` in session `s`, off the hook path.
    pub(crate) fn peer_fix(self: &Arc<Self>, s: &Arc<Session>, failed: Failed) {
        if !enabled() || s.agent_behind().as_deref() != Some("claude") {
            return;
        }
        let registry = self.clone();
        let s = s.clone();
        tokio::task::spawn_blocking(move || registry.find_peer_fix(&s, &failed));
    }

    fn find_peer_fix(&self, s: &Session, failed: &Failed) {
        // Two failures in a row with the same signature: the first one tells.
        if s.fix_was_told(failed.signature) {
            return;
        }
        let root = valkyrie_context::project::root(&s.info().cwd);
        let now = crate::context::now_secs();
        let clock = SystemTime::now();
        let files = recall::session_files(&recall::claude_home(), &root);
        let logs = recall::event_logs(&self.host.transcript_dir);
        let mut found: Vec<Recovery> = Vec::new();
        for path in files.iter().filter(|p| recent(p, clock)) {
            found.extend(recoveries(path, recall::transcript_events).unwrap_or_default());
        }
        for path in logs.iter().filter(|p| recent(p, clock)) {
            let parse = |text: &str| recall::log_events_for(text, &root, &files);
            found.extend(recoveries(path, parse).unwrap_or_default());
        }
        // What this conversation was told before, across restarts too.
        let told: Vec<Found> = self
            .context
            .locked()
            .found_served(&root, now)
            .into_iter()
            .filter(|f| f.layer == Layer::Failure && f.session == failed.conversation)
            .map(|f| f.found)
            .collect();
        let Some(fix) = peerfix::pick(&found, failed.signature, &failed.conversation, now, &told)
        else {
            return;
        };
        let mut fix = fix.clone();
        // The moment's lesson, if the retro drew one, heads it (ADR-0025 §7).
        let labels = self.context.locked().labels(&root);
        recall::attach(&labels, std::slice::from_mut(&mut fix.hit));
        recall::resolve(&root, std::slice::from_mut(&mut fix.hit));
        let serve = FoundServe {
            session: failed.conversation.clone(),
            found: fix.hit.found(),
            layer: Layer::Failure,
            at: now,
        };
        // Another failure's lookup may have got here first.
        if !s.fix_told(failed.signature, &serve.found) {
            return;
        }
        let path = peerfix::pending(&self.host.socket, s.id);
        if let Err(e) = valkyrie_context::ghost::leave(&path, &peerfix::framed(&fix)) {
            tracing::debug!("peer's fix not left: {e:#}");
            return;
        }
        if let Err(e) = self.context.locked().record_found(&root, &[serve], now) {
            tracing::debug!("peer's fix not logged as served: {e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_main_thread_failure_with_an_error_counts() {
        let base = json!({"hook_event_name": "PostToolUseFailure", "tool_name": "Bash",
                          "session_id": "conv-b", "error": "Exit code 1\nerror: boom"});
        let got = failed(&base).unwrap();
        assert_eq!(got.conversation, "conv-b");
        assert_eq!(
            Some(got.signature),
            peerfix::signature("Bash", "error: boom")
        );
        let with = |k: &str, v: Value| {
            let mut p = base.clone();
            p[k] = v;
            failed(&p)
        };
        assert_eq!(with("agent_id", json!("sub")), None);
        assert_eq!(with("is_interrupt", json!(true)), None);
        assert_eq!(with("error", json!("Exit code 1")), None);
        assert_eq!(with("hook_event_name", json!("PostToolUse")), None);
    }
}
