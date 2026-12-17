//! The plan's quota (protocol 30): the latest reading `valk statusline` sent, or a
//! pi session on a Claude plan (backlog #446), pushed to queue watchers and kept on
//! disk, so a restarted daemon still has one before the next comes.

use crate::Registry;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use valkyrie_proto::Quota;

/// The reading pushed to queue watchers.
pub(crate) type Held = Option<Arc<Quota>>;

/// A reading that says the same as the one held pushes again only this much later,
/// for its age: a status line redraws every few seconds.
const SAME_AGAIN_SECS: u64 = 60;
/// Racing status lines are seconds apart; a held reading further ahead than this
/// came from a clock that has since moved back.
const SKEW_SECS: u64 = 300;

pub(crate) fn file(state_dir: &Path) -> PathBuf {
    state_dir.join("quota.json")
}

pub(crate) fn load(path: &Path) -> Held {
    let text = std::fs::read(path).ok()?;
    serde_json::from_slice(&text).ok().map(Arc::new)
}

/// Whether `new` replaces `held`: newer, and saying something else or a minute on.
fn replaces(held: Option<&Quota>, new: &Quota) -> bool {
    match held {
        None => true,
        // Far ahead of any new one, the clock moved back: it would hold forever.
        Some(held) if held.at > new.at + SKEW_SECS => true,
        Some(held) => {
            new.at >= held.at && (new.limits != held.limits || new.at >= held.at + SAME_AGAIN_SECS)
        }
    }
}

impl Registry {
    pub(crate) fn set_quota(&self, quota: Quota) {
        let mut wrote = None;
        self.quota.send_if_modified(|held| {
            if !replaces(held.as_deref(), &quota) {
                return false;
            }
            let quota = Arc::new(quota);
            wrote = Some(quota.clone());
            *held = Some(quota);
            true
        });
        if let Some(quota) = wrote
            && let Err(e) = save(&self.quota_file, &quota)
        {
            tracing::debug!("quota not saved: {e:#}");
        }
    }
}

/// When the window a rate-limited turn hit resets, for its `StopFailure`
/// payload: the reading's time for the window Claude named, else the soonest
/// reset among the full windows. `None` for any other failure, or when the
/// reading has no reset still ahead.
pub(crate) fn resets_at(held: Option<&Quota>, payload: &serde_json::Value) -> Option<u64> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    reset_of(held?, valkyrie_agents::rate_limit_window(payload)?, now)
}

fn reset_of(quota: &Quota, window: &str, now: u64) -> Option<u64> {
    let ahead = |at: &u64| *at > now;
    let named = valkyrie_agents::quota_window(window);
    // The window it hit, when the reading has it: a reset already past means the
    // reading is stale, not that another window applies.
    if let Some(limit) = named.and_then(|n| quota.limits.iter().find(|l| l.name == n)) {
        return limit.resets_at.filter(ahead);
    }
    quota
        .limits
        .iter()
        .filter(|l| l.used >= 100)
        .filter_map(|l| l.resets_at)
        .filter(ahead)
        .min()
}

/// The default for `quota_hold`: the share of the seven-day window past which
/// work Valkyrie would start on its own waits (backlog #306).
pub(crate) const HOLD: u8 = 95;

/// `quota_hold` from `settings.toml`, a percent of the seven-day window, else
/// [`HOLD`].
pub(crate) fn hold() -> u8 {
    valkyrie_proto::setting("quota_hold")
        .and_then(|v| v.trim_end_matches('%').trim().parse::<u8>().ok())
        .filter(|n| *n <= 100)
        .unwrap_or(HOLD)
}

/// Why work Valkyrie starts on its own should wait at `now`: the week's window
/// at or past `hold` percent, as of a reading whose window hasn't reset yet.
/// `None` without a reading: nothing says to wait.
pub(crate) fn held_back(held: Option<&Quota>, hold: u8, now: u64) -> Option<String> {
    let week = held?.limits.iter().find(|l| l.name == "seven_day")?;
    // Past its reset, the reading says nothing of this week.
    if week.resets_at.is_some_and(|at| at <= now) || week.used < hold {
        return None;
    }
    Some(format!(
        "the week's quota is at {}% (hold at {hold}%)",
        week.used
    ))
}

fn save(path: &Path, quota: &Quota) -> anyhow::Result<()> {
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec(quota)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use valkyrie_proto::QuotaLimit;

    fn reading(at: u64, used: u8) -> Quota {
        Quota {
            at,
            limits: vec![QuotaLimit {
                name: "five_hour".into(),
                used,
                resets_at: Some(9),
            }],
        }
    }

    #[test]
    fn a_reading_replaces_when_it_says_more_or_a_minute_on() {
        let held = reading(1000, 20);
        assert!(replaces(None, &held));
        assert!(replaces(Some(&held), &reading(1001, 21)));
        assert!(!replaces(Some(&held), &reading(1030, 20)));
        assert!(replaces(Some(&held), &reading(1060, 20)));
        // Status lines race: an older one never wins.
        assert!(!replaces(Some(&held), &reading(999, 50)));
        // But not one from a clock that moved back.
        assert!(replaces(Some(&held), &reading(600, 20)));
    }

    #[test]
    fn a_saved_reading_loads_back() {
        let dir = std::env::temp_dir().join(format!("valk-quota-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = file(&dir);
        assert!(load(&path).is_none());
        save(&path, &reading(5, 42)).unwrap();
        assert_eq!(load(&path).as_deref(), Some(&reading(5, 42)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn work_waits_past_the_hold_until_the_week_resets() {
        let week = |used, resets_at| Quota {
            at: 100,
            limits: vec![QuotaLimit {
                name: "seven_day".into(),
                used,
                resets_at: Some(resets_at),
            }],
        };
        assert_eq!(held_back(None, 95, 200), None);
        assert_eq!(held_back(Some(&week(94, 900)), 95, 200), None);
        assert!(
            held_back(Some(&week(95, 900)), 95, 200)
                .unwrap()
                .contains("95%")
        );
        // Reset since the reading.
        assert_eq!(held_back(Some(&week(99, 900)), 95, 1000), None);
        // The five-hour window doesn't hold it.
        assert_eq!(held_back(Some(&reading(100, 99)), 95, 5), None);
    }

    #[test]
    fn a_rate_limit_resets_with_the_window_it_hit() {
        let limit = |name: &str, used, resets_at| QuotaLimit {
            name: name.into(),
            used,
            resets_at: Some(resets_at),
        };
        let quota = Quota {
            at: 100,
            limits: vec![limit("five_hour", 100, 500), limit("seven_day", 100, 900)],
        };
        assert_eq!(reset_of(&quota, "5-hour limit", 200), Some(500));
        assert_eq!(reset_of(&quota, "weekly limit", 200), Some(900));
        // A window the reading doesn't name: the soonest full one.
        assert_eq!(reset_of(&quota, "Opus weekly limit", 200), Some(500));
        // Its window reset already: a stale reading, not the week's reset.
        assert_eq!(reset_of(&quota, "5-hour limit", 600), None);
        assert_eq!(reset_of(&quota, "weekly limit", 1000), None);
        let payload = serde_json::json!({"hook_event_name": "StopFailure",
            "error": "rate_limit", "last_assistant_message": "You're out of usage credits."});
        assert_eq!(resets_at(Some(&quota), &payload), None);
    }
}
