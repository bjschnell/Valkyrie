//! Corrections that restate an active decision (backlog #549): the user told an
//! agent again what a decision already says, so the decision isn't landing. The
//! correction reader records each one here instead of dropping it, and `health`
//! flags a decision restated in [`RESTATED`] sessions since it was accepted. A
//! match to a decision that isn't active (a rejected proposal, say) is never
//! recorded. Kept per project, in `restated.jsonl` beside its other logs; the
//! user's habits (#551) have theirs in the user scope, from every project.

use crate::stale;
use std::collections::BTreeSet;
use std::path::Path;
use valkyrie_proto::{Decision, DecisionKind, DecisionStatus};

/// The file in a project's context dir.
pub const FILE: &str = "restated.jsonl";
/// How long a restatement counts.
pub const DAYS: u64 = 90;
/// In how many sessions a decision is restated, since it was accepted, before
/// health says it isn't landing.
pub const RESTATED: usize = 2;
/// How many quotes health shows under a flagged decision.
pub const HEALTH_QUOTED: usize = 3;
/// Past this many bytes, what no longer counts is dropped before the next write.
const COMPACT: u64 = 256 * 1024;

/// One correction that restated decision `decision`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restated {
    pub decision: u32,
    /// The session's name, as the user sees it.
    pub session: String,
    pub at: u64,
    /// What the user said, redacted and clipped.
    pub said: String,
    /// A habit's: the repository the session worked in, since its log holds
    /// every project's sessions and their names may repeat.
    pub project: Option<String>,
}

impl Restated {
    pub fn to_json(&self) -> serde_json::Value {
        let mut v = serde_json::json!({
            "decision": self.decision, "session": self.session,
            "at": self.at, "said": self.said,
        });
        if let Some(project) = &self.project {
            v["project"] = project.as_str().into();
        }
        v
    }

    pub fn from_json(v: &serde_json::Value) -> Option<Restated> {
        Some(Restated {
            decision: u32::try_from(v["decision"].as_u64()?).ok()?,
            session: v["session"].as_str()?.to_owned(),
            at: v["at"].as_u64()?,
            said: v["said"].as_str().unwrap_or_default().to_owned(),
            project: v["project"].as_str().map(str::to_owned),
        })
    }
}

/// Every restatement recorded in the project context dir `dir`, oldest first.
pub fn load(dir: &Path) -> Vec<Restated> {
    std::fs::read_to_string(dir.join(FILE))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter_map(|v| Restated::from_json(&v))
        .collect()
}

/// Appends `r` to `dir`'s log. Past [`COMPACT`] bytes, restatements older than
/// [`DAYS`] are dropped first.
pub fn append(dir: &Path, r: &Restated, now: u64) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::io::Write;
    let path = dir.join(FILE);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > COMPACT) {
        let kept: String = load(dir)
            .iter()
            .filter(|r| counts(r, now))
            .map(|r| format!("{}\n", r.to_json()))
            .collect();
        crate::write_atomic(&path, &kept)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("open {}", path.display()))?;
    writeln!(file, "{}", r.to_json())?;
    Ok(())
}

/// Whether `r` still counts at `now`.
pub fn counts(r: &Restated, now: u64) -> bool {
    now.saturating_sub(r.at) <= DAYS * 86_400
}

/// Decision `id`'s restatements after `since` (when it was accepted or last
/// confirmed), newest first.
pub fn for_decision(records: &[Restated], id: u32, since: u64) -> Vec<&Restated> {
    let mut out: Vec<&Restated> = records
        .iter()
        .filter(|r| r.decision == id && r.at > since)
        .collect();
    out.sort_by_key(|r| std::cmp::Reverse(r.at));
    out
}

/// In how many sessions decision `id` was restated after `since`.
pub fn sessions(records: &[Restated], id: u32, since: u64) -> usize {
    for_decision(records, id, since)
        .iter()
        .map(|r| (r.project.as_deref(), r.session.as_str()))
        .collect::<BTreeSet<_>>()
        .len()
}

/// Whether a correction matching `d` is recorded: only an active decision, and
/// not a skill (a procedure, which corrections don't restate).
pub fn recordable(d: &Decision) -> bool {
    d.status == DecisionStatus::Active && d.kind != DecisionKind::Skill
}

/// The active decisions restated in at least [`RESTATED`] sessions since they
/// were accepted, with that count, most restated first.
pub fn flagged(records: &[Restated], decisions: &[Decision]) -> Vec<(u32, usize)> {
    let mut out: Vec<(u32, usize)> = decisions
        .iter()
        .filter(|d| recordable(d))
        .map(|d| (d.id, sessions(records, d.id, stale::confirmed(d))))
        .filter(|(_, n)| *n >= RESTATED)
        .collect();
    out.sort_by_key(|(id, n)| (std::cmp::Reverse(*n), *id));
    out
}

/// Health's line for decision `id`, restated in `times` sessions.
pub fn says(id: u32, times: usize) -> String {
    format!(
        "#{id} isn't landing: you said it again in {times} sessions since you accepted it; \
         reword it, pin it, or narrow its scope"
    )
}

/// Health's line for the user's habit `id`: [`says`], without the scope and pin a
/// habit doesn't have.
pub fn says_habit(id: u32, times: usize) -> String {
    format!(
        "your habit #{id} isn't landing: you said it again in {times} sessions since you \
         accepted it; reword it or retire it (`valk decisions --user`)"
    )
}

/// The `most` latest restatements of `id` after `since`, a line each with the
/// date and session (a habit's with its repository), then one line counting older ones.
pub fn quotes(
    records: &[Restated],
    id: u32,
    since: u64,
    most: usize,
    tz: &jiff::tz::TimeZone,
) -> Vec<String> {
    let all = for_decision(records, id, since);
    let mut out: Vec<String> = all
        .iter()
        .take(most)
        .map(|r| {
            let date = i64::try_from(r.at)
                .ok()
                .and_then(|s| jiff::Timestamp::from_second(s).ok())
                .map_or_else(
                    || "?".into(),
                    |t| {
                        t.to_zoned_datetime(tz.clone())
                            .strftime("%Y-%m-%d")
                            .to_string()
                    },
                );
            let repo = r
                .project
                .as_deref()
                .and_then(|p| Path::new(p).file_name())
                .map_or_else(String::new, |n| format!("{}, ", n.to_string_lossy()));
            format!("{date} · {repo}session {}: \"{}\"", r.session, r.said)
        })
        .collect();
    let older = all.len().saturating_sub(most);
    if older > 0 {
        out.push(format!("… and {older} older"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use valkyrie_proto::Provenance;

    fn decision(id: u32, status: DecisionStatus, updated: u64) -> Decision {
        Decision {
            id,
            project: PathBuf::from("/r"),
            title: format!("Decision {id}"),
            body: String::new(),
            kind: DecisionKind::Gotcha,
            status,
            created: 0,
            updated,
            supersedes: None,
            superseded_by: None,
            pinned: false,
            scope: Vec::new(),
            proposed_scope: None,
            scope_asked: false,
            provenance: Provenance::default(),
            fresh: Default::default(),
        }
    }

    fn said(decision: u32, session: &str, at: u64) -> Restated {
        Restated {
            decision,
            session: session.into(),
            at,
            said: format!("said at {at}"),
            project: None,
        }
    }

    /// Backlog #551: a habit's log holds every project's sessions.
    #[test]
    fn two_projects_sessions_with_one_name_are_two() {
        let list = [decision(1, DecisionStatus::Active, 100)];
        let at = |project: &str, at| Restated {
            project: Some(project.into()),
            ..said(1, "main", at)
        };
        assert!(flagged(&[at("/r/a", 150), at("/r/a", 160)], &list).is_empty());
        let log = [at("/r/a", 150), at("/r/b", 160)];
        assert_eq!(flagged(&log, &list), [(1, 2)]);
        assert_eq!(
            Restated::from_json(&log[0].to_json()).as_ref(),
            Some(&log[0])
        );
        assert_eq!(
            quotes(&log, 1, 0, 1, &jiff::tz::TimeZone::UTC)[0],
            "1970-01-01 · b, session main: \"said at 160\""
        );
    }

    #[test]
    fn a_decision_restated_in_two_sessions_since_it_was_accepted_is_flagged() {
        let list = [decision(1, DecisionStatus::Active, 100)];
        // Before it was accepted, and twice in one session: one session counts.
        let log = [said(1, "a", 50), said(1, "b", 150), said(1, "b", 160)];
        assert!(flagged(&log, &list).is_empty());
        let log = [said(1, "a", 50), said(1, "b", 150), said(1, "c", 170)];
        assert_eq!(flagged(&log, &list), [(1, 2)]);
    }

    #[test]
    fn only_active_decisions_are_flagged() {
        let list = [
            decision(1, DecisionStatus::Rejected, 0),
            decision(2, DecisionStatus::Retired, 0),
        ];
        let log = [
            said(1, "a", 10),
            said(1, "b", 20),
            said(2, "a", 10),
            said(2, "b", 20),
        ];
        assert!(flagged(&log, &list).is_empty());
        assert!(!recordable(&list[0]));
    }

    #[test]
    fn rewording_a_decision_starts_its_count_over() {
        let mut d = decision(1, DecisionStatus::Active, 100);
        let log = [said(1, "a", 150), said(1, "b", 160)];
        assert_eq!(flagged(&log, std::slice::from_ref(&d)), [(1, 2)]);
        d.updated = 155;
        assert!(flagged(&log, &[d]).is_empty());
    }

    #[test]
    fn quotes_are_newest_first_and_count_the_rest() {
        let log = [
            said(1, "a", 10),
            said(1, "b", 20),
            said(1, "c", 30),
            said(2, "a", 40),
        ];
        let tz = jiff::tz::TimeZone::UTC;
        let q = quotes(&log, 1, 0, 2, &tz);
        assert_eq!(
            q,
            [
                "1970-01-01 · session c: \"said at 30\"",
                "1970-01-01 · session b: \"said at 20\"",
                "… and 1 older"
            ]
        );
        assert_eq!(for_decision(&log, 1, 15).len(), 2);
    }

    #[test]
    fn the_log_round_trips_and_compacts_what_no_longer_counts() {
        let dir = std::env::temp_dir().join(format!("valk-restated-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = said(1, "a", 0);
        append(&dir, &old, 0).unwrap();
        assert_eq!(load(&dir), std::slice::from_ref(&old));
        // Past the size limit, the next write drops what's older than DAYS.
        let big = "x".repeat(usize::try_from(COMPACT).unwrap());
        std::fs::write(dir.join(FILE), format!("{}\n{big}\n", old.to_json())).unwrap();
        let now = (DAYS + 1) * 86_400;
        let new = said(1, "b", now);
        append(&dir, &new, now).unwrap();
        assert_eq!(load(&dir), [new]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
