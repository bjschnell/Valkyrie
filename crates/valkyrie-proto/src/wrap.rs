//! An agent's wrap-up (backlog #354; doc 14 calls it a handoff): where its work
//! got to at the end of a turn, in its own words. Unlike `valk status` it doesn't time out: the next one
//! replaces it, and a new turn marks it `was`. Clients show it on a finished
//! session's row in place of the guessed summary line, your move first.

use serde::{Deserialize, Serialize};

/// Where a piece of work is in its life (doc 14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Exploring or asking scoping questions.
    Shaping,
    /// A plan written, waiting on the user's approval.
    Planning,
    Building,
    /// Running tests or checking the change at its real surface.
    Verifying,
    /// A pull request open: CI running, or red and being fixed.
    InPr,
    /// A green pull request, the user's to merge.
    YourReview,
    /// Merged, not shipped yet.
    Merged,
    Shipped,
}

impl Stage {
    pub const ALL: [Stage; 8] = [
        Self::Shaping,
        Self::Planning,
        Self::Building,
        Self::Verifying,
        Self::InPr,
        Self::YourReview,
        Self::Merged,
        Self::Shipped,
    ];

    /// The word typed and shown: `in-pr`, `your-review`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Shaping => "shaping",
            Self::Planning => "planning",
            Self::Building => "building",
            Self::Verifying => "verifying",
            Self::InPr => "in-pr",
            Self::YourReview => "your-review",
            Self::Merged => "merged",
            Self::Shipped => "shipped",
        }
    }

    pub fn parse_str(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase().replace('_', "-");
        Self::ALL.into_iter().find(|stage| stage.name() == s)
    }
}

/// What an agent said at the end of a turn.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Wrap {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<Stage>,
    /// What this turn or session got done, one line.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub done: String,
    /// What's left: item numbers or short phrases.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<String>,
    /// What only the user can do now, each a verb and its object: "merge PR #381".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub you: Vec<String>,
    /// What the agent does next when told to go.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub next: String,
    /// When the daemon took it (ms since the epoch).
    #[serde(default)]
    pub at_ms: u64,
    /// A turn began after it, so it says where things were, not where they are.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub was: bool,
}

impl Wrap {
    /// Nothing worth showing.
    pub fn is_empty(&self) -> bool {
        self.stage.is_none()
            && self.done.is_empty()
            && self.left.is_empty()
            && self.you.is_empty()
            && self.next.is_empty()
    }

    /// The row's text, your move first: "you: merge PR #381 · 2 left · phase 1
    /// done", or "all clear · rewrote phone.md". The web app mirrors it
    /// (`wrapLine` in web/src/lib/wrap.ts).
    pub fn line(&self) -> String {
        let mut parts = Vec::new();
        if !self.you.is_empty() {
            parts.push(format!("you: {}", self.you.join(", ")));
        }
        if !self.left.is_empty() {
            parts.push(format!("{} left", self.left.len()));
        }
        if parts.is_empty() {
            parts.push("all clear".to_owned());
        }
        if !self.done.is_empty() {
            parts.push(self.done.clone());
        }
        let mut line = parts.join(" · ");
        if !self.next.is_empty() {
            line.push_str(&format!(" (next: {})", self.next));
        }
        line
    }
}

/// A state on top of any stage (doc 14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum WorkSide {
    /// Its last turn ended on a question for the user.
    AskedYou,
    /// Stopped short (uncommitted, unpushed, pushed with no PR).
    Stalled,
    /// Its pull request closed without merging.
    Parked,
}

/// Where a session's work is, as the daemon reads it from git, the pull request,
/// the backlog and its plan docs, set against its wrap-up (backlog #355). The
/// facts set the stage; where the wrap-up says otherwise, `marks` say so
/// ("⚠ no PR found") and the wrap-up's own words stay.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Work {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<Stage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<WorkSide>,
    /// What only the user can do now: the wrap-up's, or the facts' without one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub you: Vec<String>,
    /// Where the facts contradict the wrap-up: "⚠ no PR found".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<String>,
    /// The row's text once the turn ended: the wrap-up's line with the marks, or
    /// the facts' own ("asked you: pnpm or npm?", "you: merge PR #12").
    pub line: String,
    /// What closing it would leave behind, once its work is clean and nothing is
    /// on the user (backlog #362). `None`: not offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close: Option<CloseOut>,
}

/// A session's close-out (backlog #362, doc 15 G3), offered once its git work
/// is clean, it has no open pull request and nothing is on the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CloseOut {
    /// Every item of its chain shipped or dropped: one key closes it and takes
    /// its clean worktree away.
    Clear,
    /// Items of its chain still open, by number: `2 left: #348 #349`.
    Left {
        left: Vec<u32>,
        /// The first of them ready to start, by number: what `continue` takes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<u32>,
        /// Its own item, by id, when that can go back to the backlog (open, no
        /// pull request): what `return` puts back.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        back: Option<u32>,
    },
}

/// What the user does with a close-out (`ClientMsg::CloseOut`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum CloseAct {
    /// Closes the session and takes away the clean worktree of each item of its
    /// that shipped, as `valk todo ship` would.
    Close,
    /// Types the next ready piece of its chain into it.
    Continue,
    /// Puts its own item back in the backlog (`valk todo return`), which stops it.
    Return,
}

/// The close-out a row offers now: only once its turn ended and no turn began
/// since. The web app mirrors it (`closeOut` in web/src/lib/wrap.ts).
pub fn close_out(state: crate::AgentState, work: Option<&Work>) -> Option<&CloseOut> {
    use crate::AgentState as S;
    if !matches!(state, S::ReviewReady | S::Idle) {
        return None;
    }
    work.and_then(|w| w.close.as_ref())
}

/// What a session's row says in place of its summary, once its turn ended
/// (finished or quiet) and no turn began since: the daemon's checked line, else
/// its wrap-up's (a daemon from before #355). The web app mirrors it
/// (`wrapShown` in web/src/lib/wrap.ts).
pub fn shown(state: crate::AgentState, wrap: Option<&Wrap>, work: Option<&Work>) -> Option<String> {
    use crate::AgentState as S;
    if !matches!(state, S::ReviewReady | S::Idle) {
        return None;
    }
    if let Some(work) = work.filter(|w| !w.line.is_empty()) {
        return Some(work.line.clone());
    }
    wrap.filter(|w| !w.was).map(Wrap::line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h() -> Wrap {
        Wrap {
            done: "phase 1: hunk detection".into(),
            ..Wrap::default()
        }
    }

    #[test]
    fn your_move_comes_first_then_whats_left_then_what_it_did() {
        let mut x = h();
        x.you = vec!["merge PR #381".into()];
        x.left = vec!["#348".into(), "#349".into()];
        assert_eq!(
            x.line(),
            "you: merge PR #381 · 2 left · phase 1: hunk detection"
        );
    }

    #[test]
    fn nothing_on_you_and_nothing_left_is_all_clear() {
        assert_eq!(h().line(), "all clear · phase 1: hunk detection");
        let mut x = h();
        x.left = vec!["#349".into()];
        x.next = "#349".into();
        assert_eq!(x.line(), "1 left · phase 1: hunk detection (next: #349)");
    }

    #[test]
    fn a_row_shows_it_only_once_the_turn_ended_and_until_the_next_began() {
        use crate::AgentState as S;
        let w = h();
        assert!(shown(S::ReviewReady, Some(&w), None).is_some());
        assert!(shown(S::Idle, Some(&w), None).is_some());
        for state in [S::Working, S::NeedsInput, S::Blocked] {
            assert_eq!(shown(state, Some(&w), None), None, "{state:?}");
        }
        let was = Wrap { was: true, ..h() };
        assert_eq!(shown(S::ReviewReady, Some(&was), None), None);
        assert_eq!(shown(S::ReviewReady, None, None), None);
        // The daemon's checked line wins over the wrap-up's own.
        let work = Work {
            line: "all clear · x · ⚠ uncommitted changes".into(),
            ..Work::default()
        };
        assert_eq!(
            shown(S::ReviewReady, Some(&w), Some(&work)).as_deref(),
            Some("all clear · x · ⚠ uncommitted changes")
        );
        assert_eq!(shown(S::Working, Some(&w), Some(&work)), None);
    }

    #[test]
    fn a_close_out_is_offered_only_between_turns() {
        use crate::AgentState as S;
        let work = Work {
            line: "all clear · close?".into(),
            close: Some(CloseOut::Clear),
            ..Work::default()
        };
        assert_eq!(close_out(S::Idle, Some(&work)), Some(&CloseOut::Clear));
        assert_eq!(
            close_out(S::ReviewReady, Some(&work)),
            Some(&CloseOut::Clear)
        );
        assert_eq!(close_out(S::Working, Some(&work)), None);
        assert_eq!(close_out(S::Idle, None), None);
        let left = CloseOut::Left {
            left: vec![348, 349],
            next: Some(348),
            back: None,
        };
        assert_eq!(
            serde_json::to_value(&left).unwrap(),
            serde_json::json!({"kind": "left", "left": [348, 349], "next": 348})
        );
        assert_eq!(
            serde_json::to_value(CloseOut::Clear).unwrap(),
            serde_json::json!({"kind": "clear"})
        );
    }

    #[test]
    fn stages_read_as_typed() {
        for stage in Stage::ALL {
            assert_eq!(Stage::parse_str(stage.name()), Some(stage));
        }
        assert_eq!(Stage::parse_str("In_PR"), Some(Stage::InPr));
        assert_eq!(Stage::parse_str("done"), None);
    }
}
