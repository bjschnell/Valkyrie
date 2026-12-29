//! What `valk doctor` finds wrong with the install (backlog #373), and the
//! daemon pushes to queue watchers for one quiet row on Home.

use serde::{Deserialize, Serialize};

/// One thing a check found.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Finding {
    /// In a few words, for the row: `2 dead sockets`.
    pub title: String,
    /// Each thing it's about, a line each: a path, a pid.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<String>,
    /// What to do about it, when `valk doctor --fix` doesn't: a command, or a
    /// sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo: Option<String>,
    /// `valk doctor --fix` puts it right.
    #[serde(default)]
    pub fixable: bool,
    /// Worth the user's time. Else only said by the command (an update that
    /// waits for the agents to finish), never on Home nor in its exit code.
    #[serde(default)]
    pub problem: bool,
    /// What it's about, stable while its numbers move: hiding the row holds
    /// until one turns up that wasn't there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<String>,
}

/// The findings in one line, for the row: `2 dead sockets · recordings use 6.1 GB`.
pub fn summary(findings: &[Finding]) -> String {
    let titles: Vec<&str> = findings.iter().map(|f| f.title.as_str()).collect();
    titles.join(" · ")
}
