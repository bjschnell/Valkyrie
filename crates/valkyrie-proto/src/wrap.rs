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
    /// What only the user can do now: the wrap-up's and a plan it left out that
    /// waits on approval, or the facts' without one.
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

impl WorkSide {
    /// The words shown: `asked you`, `stalled`, `parked`.
    pub fn name(self) -> &'static str {
        match self {
            Self::AskedYou => "asked you",
            Self::Stalled => "stalled",
            Self::Parked => "parked",
        }
    }
}

/// A re-entry card (backlog #360, doc 14 §5): three lines over a session's
/// screen when you focus it for the first time since its turn ended, gone at
/// your first keystroke. Each line is `None` when there's nothing to say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reentry {
    /// Its backlog item (`#360 title`), else the first prompt you typed.
    pub goal: Option<String>,
    /// The stage and what it got done, with the fact-check's marks.
    pub got_to: Option<String>,
    /// What's on you, what it says is left, then the backlog's tally.
    pub needs: Option<String>,
}

impl Reentry {
    /// The lines with their labels, in order, the empty ones left out.
    pub fn lines(&self) -> Vec<(&'static str, &str)> {
        [
            ("Goal", &self.goal),
            ("Got to", &self.got_to),
            ("Needs", &self.needs),
        ]
        .into_iter()
        .filter_map(|(label, text)| text.as_deref().map(|t| (label, t)))
        .collect()
    }
}

/// The card to show as you focus `info`, if its turn ended since anyone looked
/// (`status.seen` still false) and no turn began since. `item` is the session's
/// backlog item as `(number, title)`, `tally` its work's (`2 left`, `all
/// clear`); both from [`crate::session_work`]. Without a wrap-up the card falls
/// back to the guessed summary line. The web app mirrors it (`reentry` in
/// web/src/lib/wrap.ts).
pub fn reentry(
    info: &crate::SessionInfo,
    item: Option<(u32, &str)>,
    tally: Option<&str>,
) -> Option<Reentry> {
    use crate::AgentState as S;
    let status = &info.status;
    if info.exited.is_some()
        || status.seen
        || !matches!(status.state, S::ReviewReady | S::Idle)
        || info.wrap.as_ref().is_some_and(|w| w.was)
    {
        return None;
    }
    let wrap = info.wrap.as_ref();
    let work = info.work.as_ref();
    let goal = match item {
        Some((n, title)) => Some(format!("#{n} {title}")),
        None => info.goal.clone().filter(|g| !g.is_empty()),
    };
    let mut got = Vec::new();
    if let Some(stage) = work.and_then(|w| w.stage).or(wrap.and_then(|w| w.stage)) {
        got.push(stage.name().to_owned());
    }
    if let Some(side) = work.and_then(|w| w.side) {
        got.push(side.name().to_owned());
    }
    match wrap.map(|w| w.done.as_str()).filter(|d| !d.is_empty()) {
        Some(done) => got.push(done.to_owned()),
        None if wrap.is_none() => got.extend(status.summary.clone().filter(|s| !s.is_empty())),
        None => {}
    }
    got.extend(work.into_iter().flat_map(|w| w.marks.iter().cloned()));
    // The checked moves, though there be none: a merge that waits is left out of them.
    let you: &[String] = match (work, wrap) {
        (Some(w), _) => &w.you,
        (None, Some(w)) => &w.you,
        (None, None) => &[],
    };
    let mut needs = Vec::new();
    if !you.is_empty() {
        needs.push(format!("you: {}", you.join(", ")));
    }
    if let Some(left) = wrap.map(|w| &w.left).filter(|l| !l.is_empty()) {
        needs.push(left.join(" "));
    }
    needs.extend(tally.map(str::to_owned));
    let card = Reentry {
        goal,
        got_to: (!got.is_empty()).then(|| got.join(" · ")),
        needs: (!needs.is_empty()).then(|| needs.join(" · ")),
    };
    (card != Reentry::default()).then_some(card)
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

    fn ended(wrap: Option<Wrap>) -> crate::SessionInfo {
        crate::SessionInfo {
            id: 3,
            name: "api".into(),
            auto_name: false,
            command: vec![],
            cwd: "/".into(),
            pid: None,
            created_unix: 0,
            title: None,
            clients: 0,
            exited: None,
            status: crate::AgentStatus {
                state: crate::AgentState::ReviewReady,
                summary: Some("Done: tests pass".into()),
                seen: false,
                ..crate::AgentStatus::default()
            },
            last_input_ms: 0,
            chat: None,
            overlap: None,
            report: None,
            ghost: None,
            wrap,
            work: None,
            goal: Some("add a re-entry card".into()),
            supervisor: false,
            board: None,
            profile: Default::default(),
            unattended: None,
            kind: Default::default(),
            origin: None,
            moved_to: Vec::new(),
            started_by: None,
            stand: None,
            shown: None,
            merge_confirm: None,
        }
    }

    #[test]
    fn reentry_reads_goal_got_to_and_needs() {
        let mut w = h();
        w.stage = Some(Stage::InPr);
        w.you = vec!["merge PR #381".into()];
        w.left = vec!["#348".into(), "#349".into()];
        let info = ended(Some(w));
        let card = reentry(&info, Some((360, "Re-entry card")), Some("2 left")).unwrap();
        assert_eq!(
            card.lines(),
            vec![
                ("Goal", "#360 Re-entry card"),
                ("Got to", "in-pr · phase 1: hunk detection"),
                ("Needs", "you: merge PR #381 · #348 #349 · 2 left"),
            ]
        );
        // No item: the first prompt is the goal.
        let card = reentry(&info, None, None).unwrap();
        assert_eq!(card.goal.as_deref(), Some("add a re-entry card"));
        assert_eq!(
            card.needs.as_deref(),
            Some("you: merge PR #381 · #348 #349")
        );
    }

    #[test]
    fn reentry_checks_the_stage_and_falls_back_without_a_wrap() {
        let mut info = ended(Some(h()));
        info.work = Some(Work {
            stage: Some(Stage::Building),
            side: Some(WorkSide::Stalled),
            you: vec!["push the branch".into()],
            marks: vec!["⚠ uncommitted changes".into()],
            line: String::new(),
            close: None,
        });
        let card = reentry(&info, None, None).unwrap();
        assert_eq!(
            card.got_to.as_deref(),
            Some("building · stalled · phase 1: hunk detection · ⚠ uncommitted changes")
        );
        assert_eq!(card.needs.as_deref(), Some("you: push the branch"));
        // A merge that waits isn't in the checked moves, so it's not asked for here
        // either (backlog #623).
        let mut info = ended(Some(Wrap {
            you: vec!["merge PR #381".into()],
            ..h()
        }));
        info.work = Some(Work::default());
        let card = reentry(&info, None, None).unwrap();
        assert_eq!(card.needs, None);
        // No wrap-up: the guessed summary says where it got to.
        let info = ended(None);
        let card = reentry(&info, None, Some("all clear")).unwrap();
        assert_eq!(card.got_to.as_deref(), Some("Done: tests pass"));
        assert_eq!(card.needs.as_deref(), Some("all clear"));
    }

    #[test]
    fn reentry_only_for_a_turn_ended_unseen() {
        let fresh = ended(Some(h()));
        assert!(reentry(&fresh, None, None).is_some());
        let mut seen = fresh.clone();
        seen.status.seen = true;
        assert_eq!(reentry(&seen, None, None), None);
        let mut working = fresh.clone();
        working.status.state = crate::AgentState::Working;
        assert_eq!(reentry(&working, None, None), None);
        let mut was = fresh.clone();
        was.wrap.as_mut().unwrap().was = true;
        assert_eq!(reentry(&was, None, None), None);
        let mut gone = fresh.clone();
        gone.exited = Some(Some(0));
        assert_eq!(reentry(&gone, None, None), None);
        let mut empty = ended(None);
        empty.goal = None;
        empty.status.summary = None;
        assert_eq!(reentry(&empty, None, None), None);
    }
}
