//! Pushes a push service refused (backlog #622). Apple once refused every push
//! about jobs and decisions for weeks, and only the web server's log said so
//! (#613). `valk web` keeps them by device in its folder, and the daemon reads
//! them from there for Settings (`WebServerState::push_refused`).

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Where `valk web` keeps them, in its folder (`web` in the state folder).
pub const REFUSALS_FILE: &str = "refusals.json";
/// How long after the last one they're still shown. Time alone ends them: a push
/// that arrives doesn't, since a service can take some and refuse others, as
/// Apple took every test (#613).
pub const REFUSALS_KEPT_MS: u64 = 7 * 24 * 3_600_000;
/// Fewer than this may be a blip at the service.
const REPEATED: u64 = 2;

/// One device's pushes that its push service answered with a refusal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PushRefusals {
    /// The paired device's name.
    pub device: String,
    pub count: u64,
    /// When the first and the last were refused, in unix milliseconds.
    pub since_ms: u64,
    pub last_ms: u64,
    /// The service's answer to the last: `400 Bad Request: BadWebPushTopic`.
    pub why: String,
}

/// The repeated refusals `valk web` keeps in `web_dir`, those still recent at
/// `now_ms`, the latest first.
pub fn refusals(web_dir: &Path, now_ms: u64) -> Vec<PushRefusals> {
    let mut all: Vec<PushRefusals> = std::fs::read(web_dir.join(REFUSALS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    all.retain(|r| r.count >= REPEATED && now_ms.saturating_sub(r.last_ms) < REFUSALS_KEPT_MS);
    all.sort_by_key(|r| std::cmp::Reverse(r.last_ms));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_repeated_refusals_until_a_week_after_the_last() {
        let dir = std::env::temp_dir().join(format!("valk-refusals-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(refusals(&dir, 0), []);
        let of = |device: &str, count, last_ms| PushRefusals {
            device: device.into(),
            count,
            since_ms: 1,
            last_ms,
            why: "400 Bad Request".into(),
        };
        let kept = [of("once", 1, 50), of("phone", 2, 10), of("tablet", 9, 20)];
        std::fs::write(dir.join(REFUSALS_FILE), serde_json::to_vec(&kept).unwrap()).unwrap();
        let shown = |now| -> Vec<String> {
            let all = refusals(&dir, now);
            all.into_iter().map(|r| r.device).collect()
        };
        assert_eq!(shown(60), ["tablet", "phone"]);
        assert_eq!(shown(10 + REFUSALS_KEPT_MS), ["tablet"]);
        assert!(shown(20 + REFUSALS_KEPT_MS).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
