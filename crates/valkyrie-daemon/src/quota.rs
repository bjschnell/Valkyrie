//! The plan's quota (protocol 30): the latest reading `valk statusline` sent, or a
//! pi session on a Claude plan (backlog #446), pushed to queue watchers and kept on
//! disk, so a restarted daemon still has one before the next comes.

use crate::Registry;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use valkyrie_proto::{PlanQuota, Quota, QuotaHeld, QuotaLimit};

/// The reading pushed to queue watchers.
pub(crate) type Held = Option<Arc<Quota>>;

/// Other agents' plans (backlog #468), by agent: each its latest reading.
pub(crate) type Plans = Arc<BTreeMap<String, Arc<Quota>>>;

/// Copilot's plan is read from GitHub at most this often, while its sessions run.
const COPILOT_EVERY_SECS: u64 = 5 * 60;
/// How long the read may take.
const COPILOT_TIMEOUT: Duration = Duration::from_secs(20);
/// When the Copilot plan was last asked for (seconds), so a failing read isn't
/// retried on every turn.
static COPILOT_ASKED: AtomicU64 = AtomicU64::new(0);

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

pub(crate) fn plans_file(state_dir: &Path) -> PathBuf {
    state_dir.join("quota-plans.json")
}

pub(crate) fn load_plans(path: &Path) -> Plans {
    let read = || -> Option<BTreeMap<String, Arc<Quota>>> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    };
    Arc::new(read().unwrap_or_default())
}

/// The plans as the wire carries them.
pub(crate) fn listed(plans: &Plans) -> Vec<PlanQuota> {
    plans
        .iter()
        .map(|(plan, quota)| PlanQuota {
            plan: plan.clone(),
            quota: (**quota).clone(),
        })
        .collect()
}

/// The Copilot plan as GitHub's `copilot_internal/user` says it, read at `at`:
/// a window per allowance that has a limit (`premium_interactions` on a paid
/// plan, `chat` on Copilot Free, which Copilot CLI's turns spend), resetting at
/// `quota_reset_date_utc`. Undocumented, so read defensively; `None` when it
/// says nothing usable.
pub(crate) fn copilot_reading(user: &serde_json::Value, at: u64) -> Option<Quota> {
    let resets_at = user["quota_reset_date_utc"]
        .as_str()
        .and_then(|t| t.parse::<jiff::Timestamp>().ok())
        .or_else(|| {
            let day = user["quota_reset_date"].as_str()?;
            let date = day.parse::<jiff::civil::Date>().ok()?;
            date.to_zoned_datetime(jiff::tz::TimeZone::UTC)
                .ok()
                .map(|z| z.timestamp())
        })
        .and_then(|t| u64::try_from(t.as_second()).ok());
    let snapshots = &user["quota_snapshots"];
    let limits: Vec<QuotaLimit> = ["premium_interactions", "chat"]
        .into_iter()
        .filter_map(|id| {
            let s = &snapshots[id];
            let limited = s["unlimited"] != true
                && s["has_quota"] != false
                && s["entitlement"].as_f64().is_some_and(|e| e > 0.0);
            let left = s["percent_remaining"].as_f64().filter(|_| limited)?;
            let used = (100.0 - left).clamp(0.0, 100.0).round() as u8;
            Some(QuotaLimit {
                name: id.to_owned(),
                used,
                resets_at,
            })
        })
        .collect();
    (!limits.is_empty()).then_some(Quota { at, limits })
}

/// Why work on a plan other than Claude's should wait at `now`: any of its
/// windows at or past `hold` percent and not reset since.
pub(crate) fn plan_held(plan: &str, held: Option<&Quota>, hold: u8, now: u64) -> Option<QuotaHeld> {
    let full = held?
        .limits
        .iter()
        .filter(|l| !l.resets_at.is_some_and(|at| at <= now))
        .find(|l| l.used >= hold)?;
    let what = format!("{plan}'s {} quota", full.name.replace('_', " "));
    Some(holding(&what, full, hold))
}

/// `what` is past `hold`; the hold itself is said only when it isn't the default.
fn holding(what: &str, limit: &QuotaLimit, hold: u8) -> QuotaHeld {
    let set = match hold {
        HOLD => String::new(),
        n => format!(" (quota_hold is {n}%)"),
    };
    QuotaHeld {
        why: format!("{what} is at {}%{set}", limit.used),
        resets_at: limit.resets_at,
    }
}

/// `held` in a line for an agent or a log: the reset in this machine's time, the
/// day too when it's a day or more off.
fn said(held: &QuotaHeld, now: u64, tz: &jiff::tz::TimeZone) -> String {
    let when = held.resets_at.and_then(|at| {
        let ts = jiff::Timestamp::from_second(i64::try_from(at).ok()?).ok()?;
        let format = match at.saturating_sub(now) {
            86_400.. => "%a %H:%M",
            _ => "%H:%M",
        };
        Some(
            ts.to_zoned_datetime(tz.clone())
                .strftime(format)
                .to_string(),
        )
    });
    match when {
        Some(when) => format!("{}, resets {when}", held.why),
        None => held.why.clone(),
    }
}

impl Registry {
    /// Why work Valkyrie would start on its own in a session of `agent` should
    /// wait: Copilot's on its own plan (backlog #468), the rest on Claude's week.
    /// Never Codex's: it spends neither, and its own isn't read yet (backlog #307).
    pub(crate) fn quota_held(&self, agent: &str, now: u64) -> Option<QuotaHeld> {
        match agent {
            "codex" => None,
            "copilot" => plan_held(
                "Copilot",
                self.plans.borrow().get("copilot").map(|q| &**q),
                hold(),
                now,
            ),
            _ => held_back(self.quota.borrow().as_deref(), hold(), now),
        }
    }

    /// `quota_held` in a line, with when it resets.
    pub(crate) fn quota_why(&self, agent: &str, now: u64) -> Option<String> {
        self.quota_held(agent, now)
            .map(|held| said(&held, now, &jiff::tz::TimeZone::system()))
    }

    /// Whether the five-hour window `agent` works in is at or past `most` percent and
    /// hasn't reset since. Copilot's plan has none.
    pub(crate) fn five_hour_past(&self, agent: &str, most: u8, now: u64) -> bool {
        agent != "copilot"
            && self.quota.borrow().as_deref().is_some_and(|q| {
                q.limits.iter().any(|l| {
                    l.name == "five_hour"
                        && l.used >= most
                        && !l.resets_at.is_some_and(|at| at <= now)
                })
            })
    }

    /// Keeps `quota` as `plan`'s reading when it replaces the one held.
    pub(crate) fn set_plan_quota(&self, plan: &str, quota: Quota) {
        let mut wrote = None;
        self.plans.send_if_modified(|plans| {
            if !replaces(plans.get(plan).map(|q| &**q), &quota) {
                return false;
            }
            let mut next = (**plans).clone();
            next.insert(plan.to_owned(), Arc::new(quota));
            *plans = Arc::new(next);
            wrote = Some(plans.clone());
            true
        });
        if let Some(plans) = wrote
            && let Err(e) = save_json(&self.plans_file, &*plans)
        {
            tracing::debug!("plan quotas not saved: {e:#}");
        }
    }

    /// Reads the Copilot plan from GitHub with `gh`, in the background, unless it
    /// was asked for in the last [`COPILOT_EVERY_SECS`].
    pub(crate) fn read_copilot_quota(self: &Arc<Self>) {
        let now = crate::context::now_secs();
        let last = COPILOT_ASKED.load(Ordering::Relaxed);
        if now < last + COPILOT_EVERY_SECS
            || COPILOT_ASKED
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
        {
            return;
        }
        let registry = self.clone();
        std::thread::spawn(move || {
            let home = valkyrie_proto::home_dir();
            let read =
                crate::supervise::gh(&home, &["api", "/copilot_internal/user"], COPILOT_TIMEOUT)
                    .and_then(|out| Ok(serde_json::from_str::<serde_json::Value>(&out)?));
            match read {
                Ok(user) => match copilot_reading(&user, crate::context::now_secs()) {
                    Some(quota) => registry.set_plan_quota("copilot", quota),
                    None => tracing::debug!("the Copilot plan has no limited allowance"),
                },
                Err(e) => tracing::debug!("Copilot quota not read: {e:#}"),
            }
        });
    }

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
/// work Valkyrie would start on its own waits (backlog #306). All of it: the user
/// would rather use the whole week.
pub(crate) const HOLD: u8 = 100;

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
pub(crate) fn held_back(held: Option<&Quota>, hold: u8, now: u64) -> Option<QuotaHeld> {
    let week = held?.limits.iter().find(|l| l.name == "seven_day")?;
    // Past its reset, the reading says nothing of this week.
    if week.resets_at.is_some_and(|at| at <= now) || week.used < hold {
        return None;
    }
    Some(holding("the week's quota", week, hold))
}

fn save(path: &Path, quota: &Quota) -> anyhow::Result<()> {
    save_json(path, quota)
}

fn save_json(path: &Path, value: &impl serde::Serialize) -> anyhow::Result<()> {
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec(value)?)?;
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
                .why
                .contains("95%")
        );
        // Reset since the reading.
        assert_eq!(held_back(Some(&week(99, 900)), 95, 1000), None);
        // The five-hour window doesn't hold it.
        assert_eq!(held_back(Some(&reading(100, 99)), 95, 5), None);
    }

    /// As GitHub answered for a Copilot Free account (2026-12-17), trimmed.
    #[test]
    fn copilots_plan_is_read_from_its_limited_allowances() {
        let user = serde_json::json!({
            "copilot_plan": "individual",
            "quota_reset_date": "2027-01-01",
            "quota_reset_date_utc": "2027-01-01T00:00:00.000Z",
            "quota_snapshots": {
                "chat": {"entitlement": 200, "percent_remaining": 98.4, "has_quota": true,
                         "unlimited": false, "remaining": 196},
                "completions": {"entitlement": 2000, "percent_remaining": 100.0,
                                "has_quota": true, "unlimited": false},
                "premium_interactions": {"entitlement": 0, "percent_remaining": 0.0,
                                         "has_quota": false, "unlimited": false}
            }
        });
        let q = copilot_reading(&user, 7).unwrap();
        assert_eq!(q.at, 7);
        assert_eq!(
            q.limits,
            [QuotaLimit {
                name: "chat".into(),
                used: 2,
                resets_at: Some(1_798_761_600),
            }]
        );
        // A paid plan's premium requests, unlimited chat.
        let paid = serde_json::json!({"quota_reset_date": "2027-01-01", "quota_snapshots": {
            "chat": {"entitlement": 0, "percent_remaining": 100.0, "unlimited": true},
            "premium_interactions": {"entitlement": 300, "percent_remaining": 4.0,
                                     "has_quota": true, "unlimited": false}}});
        let q = copilot_reading(&paid, 7).unwrap();
        assert_eq!(q.limits.len(), 1);
        assert_eq!(
            (q.limits[0].name.as_str(), q.limits[0].used),
            ("premium_interactions", 96)
        );
        assert_eq!(q.limits[0].resets_at, Some(1_798_761_600));
        assert_eq!(copilot_reading(&serde_json::json!({}), 7), None);
    }

    #[test]
    fn a_plan_holds_on_any_window_past_the_hold_until_it_resets() {
        let plan = |used| Quota {
            at: 1,
            limits: vec![QuotaLimit {
                name: "premium_interactions".into(),
                used,
                resets_at: Some(900),
            }],
        };
        assert_eq!(plan_held("Copilot", None, 95, 5), None);
        assert_eq!(plan_held("Copilot", Some(&plan(94)), 95, 5), None);
        assert_eq!(
            plan_held("Copilot", Some(&plan(96)), 95, 5),
            Some(QuotaHeld {
                why: "Copilot's premium interactions quota is at 96% (quota_hold is 95%)".into(),
                resets_at: Some(900),
            })
        );
        assert_eq!(plan_held("Copilot", Some(&plan(100)), 95, 900), None);
    }

    #[test]
    fn a_hold_says_when_the_window_resets() {
        let held = |resets_at| QuotaHeld {
            why: "the week's quota is at 100%".into(),
            resets_at,
        };
        let utc = jiff::tz::TimeZone::UTC;
        // 1970-01-01 02:00, a Thursday.
        let at = 7_200;
        assert_eq!(
            said(&held(Some(at)), 0, &utc),
            "the week's quota is at 100%, resets 02:00"
        );
        assert_eq!(
            said(&held(Some(at + 86_400)), 0, &utc),
            "the week's quota is at 100%, resets Fri 02:00"
        );
        assert_eq!(said(&held(None), 0, &utc), "the week's quota is at 100%");
    }

    #[test]
    fn saved_plans_load_back() {
        let dir = std::env::temp_dir().join(format!("valk-plans-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = plans_file(&dir);
        assert!(load_plans(&path).is_empty());
        let mut plans = BTreeMap::new();
        plans.insert("copilot".to_owned(), Arc::new(reading(5, 42)));
        save_json(&path, &plans).unwrap();
        assert_eq!(*load_plans(&path), plans);
        std::fs::remove_dir_all(&dir).unwrap();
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
