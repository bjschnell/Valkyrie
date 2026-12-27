//! Expiring old screen recordings (backlog #368). Every session writes the bytes
//! its program printed to `sessions/<ns>-<id>.raw`, and nothing took them away:
//! two months came to over a gigabyte. Every hour the daemon deletes those
//! nothing was written to for `recording_days` (`settings.toml`), except:
//!
//! - a live session's, however long it sat idle: an upgrade rebuilds its screen
//!   from the recording;
//! - one with hand labels next to it (`<ns>-<id>.labels.jsonl`), which
//!   `valk replay --labels` needs it for.
//!
//! The event log (`.events.jsonl`) stays: it's small, and holds the prompts.

use crate::Registry;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

/// Between looks, which only list one folder.
const EVERY: Duration = Duration::from_secs(60 * 60);
/// Before the first, to leave the daemon's start alone.
const FIRST: Duration = Duration::from_secs(60);
/// The default for `recording_days`.
const DAYS: u32 = 30;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// How long a recording is kept, from `$VALK_RECORDING_DAYS` or `settings.toml`;
/// `None` for good.
fn kept_for() -> Option<Duration> {
    let said = std::env::var("VALK_RECORDING_DAYS")
        .ok()
        .or_else(|| valkyrie_proto::setting("recording_days"));
    kept_for_of(said.as_deref())
}

/// Whole days; unset is the default. `off`, 0 and anything unreadable keep them
/// for good: a typo mustn't delete what the user meant to keep.
fn kept_for_of(said: Option<&str>) -> Option<Duration> {
    let Some(said) = said else {
        return Some(DAY * DAYS);
    };
    let days = said.trim().trim_matches('"').parse::<u32>().ok()?;
    (days > 0).then(|| DAY.saturating_mul(days))
}

/// Deletes old recordings every `EVERY`, from `FIRST` after the daemon starts.
pub(crate) async fn run(registry: Arc<Registry>) {
    tokio::time::sleep(FIRST).await;
    let mut interval = tokio::time::interval(EVERY);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        if let Some(keep) = kept_for() {
            registry.expire_recordings(keep, SystemTime::now()).await;
        }
    }
}

impl Registry {
    /// Deletes the recordings of ended sessions not written to for `keep` at `now`.
    async fn expire_recordings(&self, keep: Duration, now: SystemTime) {
        let live: HashSet<String> = self.all().iter().map(|s| s.key()).collect();
        let dir = self.host.transcript_dir.clone();
        let expired = tokio::task::spawn_blocking(move || expire(&dir, &live, keep, now)).await;
        if let Ok((count @ 1.., bytes)) = expired {
            let freed = crate::trim::shown(bytes);
            tracing::info!("deleted {count} old session recordings, {freed}");
        }
    }
}

/// Deletes the recordings in `dir` that expired; how many, and their bytes.
fn expire(dir: &Path, live: &HashSet<String>, keep: Duration, now: SystemTime) -> (usize, u64) {
    let (mut count, mut bytes) = (0, 0);
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (count, bytes);
    };
    for path in entries.flatten().map(|e| e.path()) {
        let Some(len) = expired(&path, live, keep, now) else {
            continue;
        };
        match std::fs::remove_file(&path) {
            Ok(()) => {
                count += 1;
                bytes += len;
            }
            Err(e) => tracing::warn!("couldn't delete {}: {e}", path.display()),
        }
    }
    (count, bytes)
}

/// The size of the recording at `path`, if it's one that may go.
fn expired(path: &Path, live: &HashSet<String>, keep: Duration, now: SystemTime) -> Option<u64> {
    let key = path.file_name()?.to_str()?.strip_suffix(".raw")?;
    // Named as the daemon names them: one the user copied or renamed is theirs.
    let (ns, id) = key.split_once('-')?;
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !number(ns) || !number(id) || live.contains(key) {
        return None;
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    // Written in the future (the clock moved): not old.
    let age = now.duration_since(meta.modified().ok()?).ok()?;
    let labels = path.with_extension("labels.jsonl");
    // One that can't be read about counts as there.
    let labeled = labels.try_exists().unwrap_or(true);
    (meta.is_file() && age >= keep && !labeled).then_some(meta.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_read_and_a_typo_deletes_nothing() {
        assert_eq!(kept_for_of(None), Some(DAY * 30));
        assert_eq!(kept_for_of(Some("7")), Some(DAY * 7));
        assert_eq!(kept_for_of(Some(" \"90\" ")), Some(DAY * 90));
        for forever in ["off", "0", "", "-1", "1 week"] {
            assert_eq!(kept_for_of(Some(forever)), None, "{forever}");
        }
    }

    /// Only an ended session's old, unlabeled recording goes; every event log stays.
    #[cfg(unix)]
    #[tokio::test]
    async fn expires_old_recordings_and_keeps_live_labeled_and_recent_ones() {
        use valkyrie_proto::{Reply, Size, SpawnSpec};

        let dir = std::env::temp_dir().join(format!("valkyrie-recordings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sessions = dir.join("state/sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        let spec = SpawnSpec {
            command: vec!["sleep".into(), "60".into()],
            cwd: Some(dir.clone()),
            size: Size { cols: 40, rows: 10 },
            ..Default::default()
        };
        let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
            panic!("no session");
        };
        let live = registry.get(info.id).unwrap().key();

        let now = SystemTime::now();
        let write = |name: &str, days: u32| {
            let file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(sessions.join(name))
                .unwrap();
            file.set_modified(now - DAY * days).unwrap();
        };
        for (key, days) in [("100-1", 31), ("200-2", 31), ("300-3", 29), (&live, 31)] {
            write(&format!("{key}.raw"), days);
            write(&format!("{key}.events.jsonl"), days);
        }
        write("200-2.labels.jsonl", 31);
        write("100-1 copy.raw", 31);
        let names = || {
            let mut names: Vec<String> = std::fs::read_dir(&sessions)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        let mut left = names();
        left.retain(|n| n != "100-1.raw");

        registry.expire_recordings(DAY * 30, now).await;
        assert_eq!(names(), left);

        registry.kill_session(info.id).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
