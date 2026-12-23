//! Reports (backlog #450): what an unattended run left when it ended. A
//! scheduled or other unattended session never waits on the user. Its end, or
//! a question nobody is there to answer, files a report instead. The inbox
//! lists the report apart from Needs you, and the tray, the badge and the
//! queue never count it, except a failed one that `waiting` (backlog #527).
//! A push goes out only if the job asked for one.

use crate::SessionId;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// When an unattended run's report buzzes the phone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum PushPolicy {
    /// Every report.
    Always,
    /// Only a failed run's.
    #[default]
    OnFailure,
    /// None: the report waits in the inbox.
    Never,
    /// A policy from a newer build that this one doesn't know: never pushes.
    #[serde(other)]
    Unknown,
}

impl PushPolicy {
    pub const ALL: [PushPolicy; 3] = [PushPolicy::Always, PushPolicy::OnFailure, PushPolicy::Never];

    /// Its name, as the CLI spells it.
    pub fn as_str(self) -> &'static str {
        match self {
            PushPolicy::Always => "always",
            PushPolicy::OnFailure => "failure",
            PushPolicy::Never => "never",
            PushPolicy::Unknown => "unknown",
        }
    }

    /// `always`, `failure` (or `on-failure`), `never`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "always" => Some(PushPolicy::Always),
            "failure" | "on-failure" | "on_failure" => Some(PushPolicy::OnFailure),
            "never" => Some(PushPolicy::Never),
            _ => None,
        }
    }

    /// Whether a report of a run that went `ok` pushes.
    pub fn pushes(self, ok: bool) -> bool {
        match self {
            PushPolicy::Always => true,
            PushPolicy::OnFailure => !ok,
            PushPolicy::Never | PushPolicy::Unknown => false,
        }
    }
}

/// Which half of the app a report belongs to (backlog #526, decision #107): a
/// project's reports stay in the Inbox, personal ones live in Chat. The daemon
/// that owns the run decides when it starts the run, and the report keeps it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// Work in a repository: the Inbox's Reports.
    #[default]
    Project,
    /// The assistant's: Chat's Reports.
    Personal,
}

impl Place {
    /// How a job's `--reports` spells it: `inbox` or `chat`.
    pub fn as_reports(self) -> &'static str {
        match self {
            Place::Project => "inbox",
            Place::Personal => "chat",
        }
    }

    /// `chat` or `inbox` (also `personal`, `project`).
    pub fn parse_reports(s: &str) -> Option<Self> {
        match s {
            "inbox" | "project" => Some(Place::Project),
            "chat" | "personal" => Some(Place::Personal),
            _ => None,
        }
    }
}

/// A session started with nobody watching it (`SpawnSpec::unattended`): a
/// scheduled job's run (#451), or one started by hand to test with.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Unattended {
    /// The job it's a run of, as its report names it.
    pub job: String,
    /// The scheduled job's name, when it's one's run (backlog #528): `job`
    /// may say more ("mail (fallback haiku)"). None for a run started by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_name: Option<String>,
    #[serde(default)]
    pub push: PushPolicy,
    /// An ok end with nothing to say files no report (backlog #514).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    /// The job's `--reports` override, if it has one (backlog #526).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reports: Option<Place>,
    /// Where its report goes. The daemon sets it as the run starts, from
    /// `reports` or the folder; a client's value is ignored.
    #[serde(default)]
    pub place: Place,
}

/// A report's `why` when the run failed because its model server couldn't be
/// reached (backlog #454): a local model's box is down or off the tailnet.
pub const UNREACHABLE: &str = "model server unreachable";

/// What one unattended run left: one per run, filed at its first turn end,
/// question, failure or exit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct RunReport {
    /// Unique and increasing, never reused.
    pub id: u64,
    pub job: String,
    /// The scheduled job it's a run of, by name, as the daemon that ran it
    /// knows it (backlog #528): a report's page opens it and runs it again.
    /// None for a run started by hand, and on a report filed before it was set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_name: Option<String>,
    /// The session the run was. It may be gone by the time the report is read,
    /// and after a daemon restart another session may have its id: it's that
    /// session only if its `created_unix` is `started`.
    pub session: SessionId,
    #[serde(default)]
    pub started: u64,
    pub cwd: PathBuf,
    /// The agent's adapter name (`claude`, `codex`, `pi`, `generic`).
    pub agent: String,
    /// The run finished. False: it failed, or it stopped on a question or a
    /// permission that nobody was there to answer.
    pub ok: bool,
    /// Why it isn't ok, in a few words ("asked a question", "exited 1").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The run's final message: the agent's last reply, its question, or a
    /// plain command's last lines.
    pub message: String,
    /// When it was filed (ms since the epoch).
    pub at_ms: u64,
    /// Opened by someone. Read reports leave the inbox and stay in history.
    #[serde(default)]
    pub read: bool,
    /// The job's push policy at the time of the run.
    #[serde(default)]
    pub push: PushPolicy,
    /// Inbox (project) or Chat (personal), decided by the daemon that ran it
    /// (backlog #526). Reports from before it are project ones.
    #[serde(default)]
    pub place: Place,
    /// A failed run that waits in Needs you and counts on the badge (backlog
    /// #527): its job's latest failure, until it's read or a later run of
    /// the job ends. Set by the daemon that owns the job.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waiting: bool,
}

impl RunReport {
    /// The message's first non-empty line, for a row or a push.
    pub fn headline(&self) -> &str {
        self.message
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_policy_reads_and_decides() {
        for p in PushPolicy::ALL {
            assert_eq!(PushPolicy::parse(p.as_str()), Some(p));
        }
        assert_eq!(PushPolicy::parse("on-failure"), Some(PushPolicy::OnFailure));
        assert!(PushPolicy::Always.pushes(true));
        assert!(!PushPolicy::OnFailure.pushes(true));
        assert!(PushPolicy::OnFailure.pushes(false));
        assert!(!PushPolicy::Never.pushes(false));
        let later: PushPolicy = serde_json::from_str("\"hourly\"").unwrap();
        assert!(!later.pushes(false));
    }

    #[test]
    fn place_reads_as_reports_spells_it_and_old_reports_are_project() {
        for p in [Place::Project, Place::Personal] {
            assert_eq!(Place::parse_reports(p.as_reports()), Some(p));
        }
        assert_eq!(Place::parse_reports("auto"), None);
        let old = r#"{"id":1,"job":"j","session":2,"cwd":"/","agent":"pi","ok":true,"message":"m","at_ms":3}"#;
        let r: RunReport = serde_json::from_str(old).unwrap();
        assert_eq!(r.place, Place::Project);
    }

    #[test]
    fn unattended_defaults_to_pushing_failures() {
        let u: Unattended = serde_json::from_str(r#"{"job":"mail"}"#).unwrap();
        assert_eq!(u.push, PushPolicy::OnFailure);
    }
}
