//! How much of the agent's plan is used up (protocol 30), as Claude Code tells its
//! status line: read by `valk statusline`, held by the daemon, pushed to queue
//! watchers so a home screen can say whether there's room for another session.

use serde::{Deserialize, Serialize};

/// The latest reading, from whichever Claude session last drew its status line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Quota {
    /// When it was read (seconds since the epoch): readings only come while a
    /// Claude session, or a pi one on a Claude plan, runs, so a client shows how
    /// old it is.
    pub at: u64,
    /// The plan's windows, shortest first.
    pub limits: Vec<QuotaLimit>,
}

/// Another agent's plan, apart from Claude's (backlog #468): `copilot` for the
/// Copilot plan, read from GitHub while a Copilot session runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PlanQuota {
    /// The agent whose plan it is.
    pub plan: String,
    pub quota: Quota,
}

/// Work Valkyrie would start by itself that waits for the plan's quota to reset
/// (backlog #306). The user can still start it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct QuotaHeld {
    /// One line: "the week's quota is at 100%".
    pub why: String,
    /// When the window resets (seconds since the epoch), if said: a client shows
    /// it in its own time zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<u64>,
}

/// One rate-limit window, e.g. the five-hour one or the week.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct QuotaLimit {
    /// Claude Code's own name for it: `five_hour`, `seven_day`, `seven_day_opus`, …;
    /// for Copilot, GitHub's: `premium_interactions`, `chat`.
    pub name: String,
    /// Share of the window used, 0 to 100.
    pub used: u8,
    /// When the window resets (seconds since the epoch), if said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<u64>,
}
