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
    /// There's memory free, but it's set aside for agents that just started: what
    /// waits goes once they've settled, with nothing to close (backlog #724).
    pub fn only_set_aside(&self) -> bool {
        self.available >= self.hold
    }

    /// What it's about, for a row or a heading.
    pub fn title(&self) -> &'static str {
        if self.only_set_aside() {
            "starting shortly"
        } else {
            "memory low"
        }
    }

    /// Why something is held, after "held, ": what's short, then the numbers.
    pub fn reason(&self) -> String {
        if self.only_set_aside() {
            let shown = crate::disk::bytes;
            return format!(
                "memory is set aside for agents that just started: {} of the {} free",
                shown(self.reserved),
                shown(self.available)
            );
        }
        format!("the machine is low on memory: {}", self.why())
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    /// 15 GB free with 12 GB of it set aside isn't "memory low" (backlog #724).
    #[test]
    fn memory_set_aside_is_not_low_memory() {
        let gb = 1_000_000_000;
        let mut low = LowMemory {
            available: 15 * gb,
            total: 32 * gb,
            hold: 4 * gb,
            reserved: 12 * gb,
            held: Vec::new(),
        };
        assert!(low.only_set_aside());
        assert_eq!(low.title(), "starting shortly");
        assert!(low.reason().starts_with(
            "memory is set aside for agents that just started: 12.0 GB of the 15.0 GB"
        ));
        low.available = 3 * gb;
        assert_eq!(low.title(), "memory low");
        assert!(
            low.reason()
                .starts_with("the machine is low on memory: 3.0 GB")
        );
    }
}
