//! Agents held back while the machine is low on memory (backlog #593): eight
//! set to work at once ran one out and took the daemon with it, so the daemon
//! checks what's available before it starts or wakes one, and pushes what waits
//! and why to queue watchers.

use crate::SessionId;
use serde::{Deserialize, Serialize};

/// What the machine had when the daemon last held something back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct LowMemory {
    /// Bytes the kernel says programs can still take, and the machine's memory.
    pub available: u64,
    pub total: u64,
    /// Agents wait while less than this would be left (`memory_hold`).
    pub hold: u64,
    /// Bytes set aside for agents started or woken in the last few minutes, whose
    /// builds haven't taken them yet.
    #[serde(default)]
    pub reserved: u64,
    /// What waits, oldest first; never empty.
    pub held: Vec<HeldStart>,
}

/// A start or a wake-up held back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct HeldStart {
    /// For a person: `#12 Fix login`, `a prompt to api`.
    pub what: String,
    /// The session whose typed keys wait, pressed once there's room.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    pub since_ms: u64,
}

impl LowMemory {
    /// Why they wait, in a line: `3.1 GB of memory free, 4.0 GB of it set aside
    /// for agents just started; agents wait under 4.1 GB`.
    pub fn why(&self) -> String {
        let shown = crate::disk::bytes;
        let aside = match self.reserved {
            0 => String::new(),
            n => format!(", {} set aside for agents just started", shown(n)),
        };
        format!(
            "{} of memory free{aside}; agents wait under {}",
            shown(self.available),
            shown(self.hold)
        )
    }
}
