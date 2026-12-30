//! The decisions review queue (backlog #550): a card per active decision with
//! the evidence on whether it works, sorted by what needs a look. The pure
//! part is [`cards`]; [`Store::decision_cards`] reads a project's logs for it.
//!
//! Evidence it reads: where the decision came from (the quote it was learned
//! from), its reach (sessions it was served to, reads on request), a policy's
//! overrides, the failure it came from coming back, its files changing under
//! it, the user saying it again in a correction (#549), its review date
//! (#534), and no session getting it.

use crate::outcome::{self, Record};
use crate::restated::{self, Restated};
use crate::served::{Layer, Serve};
use crate::{Store, stale};
use std::collections::BTreeSet;
use std::path::Path;
use valkyrie_proto::{
    CardGroup, Decision, DecisionCard, DecisionKind, DecisionStatus, Restatement,
};

/// How many overrides a card quotes.
pub const QUOTED: usize = 3;

/// What [`cards`] reads besides the decisions, all of one project.
#[derive(Debug, Default)]
pub struct Logs {
    pub serves: Vec<Serve>,
    pub outcomes: Vec<Record>,
    /// `Store::restated`: corrections that said a decision again.
    pub restated: Vec<Restated>,
    /// `Store::recurred`: a decision's failure, in how many sessions since.
    pub recurred: Vec<(u32, usize)>,
    /// `Store::unserved`: days no session got it.
    pub unserved: Vec<(u32, u64)>,
}

/// The cards for `decisions`' active ones, sorted: those that need a look
/// first, the most evidence first; then those due only by date; then the
/// working; the quiet last, oldest first. `churn` says how a decision's files changed since (it runs git).
pub fn cards(
    decisions: &[Decision],
    logs: &Logs,
    churn: impl Fn(&Decision) -> Option<String>,
    now: u64,
) -> Vec<DecisionCard> {
    let mut out: Vec<DecisionCard> = decisions
        .iter()
        .filter(|d| d.status == DecisionStatus::Active)
        .map(|d| card(d, logs, churn(d), now))
        .collect();
    sort(&mut out);
    out
}

/// Puts cards in the queue's order, as [`cards`] does: also to merge
/// several projects' queues into one.
pub fn sort(cards: &mut [DecisionCard]) {
    cards.sort_by(|a, b| {
        a.group
            .cmp(&b.group)
            .then(weight(b).cmp(&weight(a)))
            .then(a.accepted.cmp(&b.accepted))
            .then_with(|| a.decision.project.cmp(&b.decision.project))
            .then(a.decision.id.cmp(&b.decision.id))
    });
}

fn card(d: &Decision, logs: &Logs, churn: Option<String>, now: u64) -> DecisionCard {
    let mine: Vec<&Serve> = logs.serves.iter().filter(|s| s.id == d.id).collect();
    // The read commands log a run again under its `valk:` id: counted once,
    // by the agent's own id, unless that's all there is.
    let sessions = mine
        .iter()
        .filter(|s| !s.session.starts_with("valk:"))
        .map(|s| s.session.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    let reads = mine
        .iter()
        .filter(|s| s.layer == Layer::Show)
        .map(|s| s.session.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    let overridden = match d.kind {
        DecisionKind::Policy => outcome::summary(&logs.outcomes, d, QUOTED),
        _ => None,
    };
    let restated: Vec<Restatement> =
        restated::for_decision(&logs.restated, d.id, stale::confirmed(d))
            .into_iter()
            .map(|r| Restatement {
                at: r.at,
                session: r.session.clone(),
                said: r.said.clone(),
            })
            .collect();
    let recurred = logs
        .recurred
        .iter()
        .find(|(id, _)| *id == d.id)
        .map_or(0, |(_, n)| *n);
    let past_review = stale::due(d, now).or_else(|| {
        stale::past_review(d, now).then(|| {
            format!(
                "past its review date: last confirmed {}",
                stale::accepted_on(d).unwrap_or_else(|| "?".to_owned())
            )
        })
    });
    let unserved = logs
        .unserved
        .iter()
        .find(|(id, _)| *id == d.id)
        .map(|(_, days)| *days);
    let flagged = overridden.as_ref().is_some_and(|o| o.flagged);
    // As health flags it: one fuzzy match from the reader isn't enough.
    let restated_flagged =
        restated::sessions(&logs.restated, d.id, stale::confirmed(d)) >= restated::RESTATED;
    let look = flagged || restated_flagged || recurred > 0 || churn.is_some() || unserved.is_some();
    // Age alone isn't evidence it fails: its own group, kept all at once.
    let group = match (look, past_review.is_some(), overridden.is_some()) {
        (true, _, _) => CardGroup::Look,
        (false, true, _) => CardGroup::Due,
        (false, false, true) => CardGroup::Working,
        (false, false, false) => CardGroup::Quiet,
    };
    DecisionCard {
        decision: d.clone(),
        group,
        accepted: stale::confirmed(d),
        quote: quote(&d.body),
        sessions,
        reads,
        overridden,
        restated,
        restated_flagged,
        recurred,
        churn,
        past_review,
        unserved,
    }
}

/// How much a card needs a look: the signals that it isn't working count
/// most, then that it may be out of date, then that nobody gets it.
fn weight(c: &DecisionCard) -> u32 {
    let n = |x: usize| u32::try_from(x).unwrap_or(u32::MAX);
    let mut w = 0u32;
    w = w.saturating_add(n(c.recurred).saturating_mul(10));
    if c.restated_flagged {
        w = w.saturating_add(n(c.restated.len()).saturating_mul(10));
    }
    if let Some(o) = c.overridden.as_ref().filter(|o| o.flagged) {
        w = w.saturating_add(n(o.overridden).saturating_mul(10));
    }
    if c.churn.is_some() {
        w = w.saturating_add(5);
    }
    if c.past_review.is_some() {
        w = w.saturating_add(3);
    }
    if c.unserved.is_some() {
        w = w.saturating_add(2);
    }
    w
}

/// What the user said that a decision was learned from: the quote its body
/// ends with when the correction reader or a failure wrote it.
pub fn quote(body: &str) -> Option<String> {
    const MARKS: [(&str, char); 3] = [
        ("From your message: “", '”'),
        ("after you said “", '”'),
        ("From a failure: `", '`'),
    ];
    MARKS
        .iter()
        .filter_map(|(mark, end)| {
            let at = body.rfind(mark)?;
            let rest = &body[at + mark.len()..];
            let said = &rest[..rest.find(*end).unwrap_or(rest.len())];
            Some((at, said.trim().to_owned()))
        })
        .filter(|(_, said)| !said.is_empty())
        .max_by_key(|(at, _)| *at)
        .map(|(_, said)| said)
}

impl Store {
    /// What `root`'s review queue reads (backlog #550). `decisions` are
    /// `root`'s.
    pub fn review_logs(&self, root: &Path, decisions: &[Decision], now: u64) -> Logs {
        let serves = self.served(root, now);
        Logs {
            outcomes: self.outcomes(root, now),
            restated: self.restated(root, now),
            recurred: self.recurred(root, decisions),
            unserved: crate::served::unserved(decisions, &serves, now),
            serves,
        }
    }
}

/// `root`'s review queue: [`cards`] with the files' churn read from git
/// (none for habits, which have no files of their own).
pub fn project_cards(
    root: &Path,
    decisions: &[Decision],
    logs: &Logs,
    now: u64,
) -> Vec<DecisionCard> {
    let user = crate::project::user();
    cards(
        decisions,
        logs,
        |d| (root != user).then(|| stale::churn(root, d)).flatten(),
        now,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use valkyrie_proto::{Freshness, Provenance};

    const DAY: u64 = 86_400;

    fn decision(id: u32, kind: DecisionKind, confirmed: u64) -> Decision {
        Decision {
            id,
            project: "/r".into(),
            title: format!("d{id}"),
            body: String::new(),
            kind,
            status: DecisionStatus::Active,
            created: confirmed,
            updated: confirmed,
            supersedes: None,
            superseded_by: None,
            pinned: false,
            scope: Vec::new(),
            proposed_scope: None,
            scope_asked: false,
            provenance: Provenance::default(),
            fresh: Freshness {
                confirmed,
                ..Freshness::default()
            },
        }
    }

    fn serve(session: &str, id: u32, layer: Layer, at: u64) -> Serve {
        Serve {
            session: session.into(),
            id,
            layer,
            at,
        }
    }

    fn record(session: &str, policy: u32, overridden: bool, at: u64) -> Record {
        Record {
            at,
            session: session.into(),
            policy,
            scope: "/r".into(),
            project: "/r".into(),
            overridden,
            how: "reply".into(),
            via: None,
            said: overridden.then(|| "do it anyway".into()),
            name: None,
        }
    }

    fn ids(cards: &[DecisionCard]) -> Vec<(u32, CardGroup)> {
        cards.iter().map(|c| (c.decision.id, c.group)).collect()
    }

    #[test]
    fn what_needs_a_look_comes_first_then_what_works_then_the_quiet_oldest_first() {
        // Before the undated ones' 60 days are up (#2, the oldest, at day 70).
        let now = 69 * DAY;
        let mut retired = decision(9, DecisionKind::Decision, DAY);
        retired.status = DecisionStatus::Retired;
        let mut dated = decision(4, DecisionKind::Decision, DAY);
        dated.fresh.review_every = Some(30);
        let decisions = vec![
            decision(1, DecisionKind::Gotcha, 50 * DAY),
            decision(2, DecisionKind::Fix, 10 * DAY),
            decision(3, DecisionKind::Policy, 10 * DAY),
            dated,
            decision(5, DecisionKind::Policy, 10 * DAY),
            decision(6, DecisionKind::Decision, 20 * DAY),
            decision(7, DecisionKind::Gotcha, 30 * DAY),
            retired,
        ];
        // #3 overridden in three sessions of three: flagged. #5 kept going once
        // and wasn't overridden: working.
        let outcomes = vec![
            record("a", 3, true, 60 * DAY),
            record("b", 3, true, 61 * DAY),
            record("c", 3, true, 62 * DAY),
            record("a", 5, false, 60 * DAY),
        ];
        let logs = Logs {
            outcomes,
            recurred: vec![(2, 2)],
            ..Logs::default()
        };
        let churned = |d: &Decision| (d.id == 7).then(|| "a.rs changed a lot".to_owned());
        let got = cards(&decisions, &logs, churned, now);
        assert_eq!(
            ids(&got),
            [
                (3, CardGroup::Look),
                (2, CardGroup::Look),
                (7, CardGroup::Look),
                (4, CardGroup::Due),
                (5, CardGroup::Working),
                (6, CardGroup::Quiet),
                (1, CardGroup::Quiet),
            ]
        );
        assert_eq!(got[0].overridden.as_ref().map(|o| o.said.len()), Some(3));
        assert_eq!(got[1].recurred, 2);
        assert!(got[3].past_review.is_some());
        assert_eq!(got[5].accepted, 20 * DAY);
    }

    #[test]
    fn said_again_in_two_sessions_needs_a_look_and_age_alone_is_due() {
        let now = 100 * DAY;
        let decisions = vec![
            decision(1, DecisionKind::Gotcha, 50 * DAY),
            decision(2, DecisionKind::Decision, 30 * DAY),
            decision(3, DecisionKind::Constraint, DAY),
            decision(4, DecisionKind::Gotcha, 50 * DAY),
        ];
        let said = |id: u32, session: &str, at: u64| Restated {
            decision: id,
            session: session.into(),
            at,
            said: format!("said in {session}"),
            project: None,
        };
        let logs = Logs {
            // The one before it was confirmed doesn't count.
            // #4 said again once: shown, but one match isn't enough to flag.
            restated: vec![
                said(1, "old", 40 * DAY),
                said(1, "a", 60 * DAY),
                said(1, "b", 70 * DAY),
                said(4, "c", 70 * DAY),
            ],
            ..Logs::default()
        };
        let got = cards(&decisions, &logs, |_| None, now);
        assert_eq!(
            ids(&got),
            [
                (1, CardGroup::Look),
                (2, CardGroup::Due),
                (3, CardGroup::Quiet),
                (4, CardGroup::Quiet),
            ]
        );
        assert!(got[0].restated_flagged);
        assert!(!got[3].restated_flagged);
        assert_eq!(got[3].restated.len(), 1);
        let sessions: Vec<&str> = got[0].restated.iter().map(|r| r.session.as_str()).collect();
        assert_eq!(sessions, ["b", "a"]);
        assert!(got[0].past_review.is_none());
        // Accepted day 30, reviewed every 60 days: due at 90.
        assert!(
            got[1]
                .past_review
                .as_deref()
                .is_some_and(|p| p.starts_with("past its review date"))
        );
    }

    #[test]
    fn reach_counts_each_session_once_and_reads_on_request() {
        let decisions = vec![decision(1, DecisionKind::Decision, 0)];
        let serves = vec![
            serve("s1", 1, Layer::Block, 10),
            serve("s1", 1, Layer::Prompt, 20),
            serve("s2", 1, Layer::Title, 30),
            serve("valk:7", 1, Layer::Show, 40),
            serve("s3", 1, Layer::Show, 50),
            serve("s3", 2, Layer::Block, 50),
        ];
        let logs = Logs {
            serves,
            ..Logs::default()
        };
        let got = cards(&decisions, &logs, |_| None, 100);
        assert_eq!((got[0].sessions, got[0].reads), (3, 2));
    }

    #[test]
    fn a_quote_is_what_it_was_learned_from() {
        assert_eq!(
            quote("Do X.\n\nFrom your message: “stop doing Y”").as_deref(),
            Some("stop doing Y")
        );
        assert_eq!(
            quote("Steps.\n\nLearned from the session s after you said “again?”.").as_deref(),
            Some("again?")
        );
        assert_eq!(
            quote("It broke.\n\nFrom a failure: `cargo test` → error").as_deref(),
            Some("cargo test")
        );
        // The agent's words aren't yours (#462).
        let agents = "Do X.\n\nFrom the agent's message: “X is done”";
        assert_eq!(quote(agents), None);
        assert_eq!(quote("Written by hand."), None);
    }

    /// What the queue's keys do to a decision in use: keep confirms it as of
    /// now, so a card past its review date leaves "Due for a check"; pin and unpin
    /// leave it in use; retire takes it out of the queue.
    #[test]
    fn keep_starts_the_review_date_over_and_retire_takes_it_out() {
        use valkyrie_proto::{NewDecision, ReviewAction};
        let dir = std::env::temp_dir().join(format!("valk-evidence-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let store = Store::new(dir.join("context"));
        let new = NewDecision {
            cwd: repo.clone(),
            title: "Pin serde to 1.0".into(),
            body: "Until the derive bug is fixed.".into(),
            kind: DecisionKind::Decision,
            propose: false,
            supersedes: None,
            review_every: Some(30),
            session: None,
            scope: None,
        };
        let by = Provenance {
            by: "human".into(),
            ..Provenance::default()
        };
        let d = store.decide(&new, by, DAY).unwrap();
        assert_eq!(d.status, DecisionStatus::Active);
        let root = d.project.clone();
        let now = 100 * DAY;
        let queue = |store: &Store, now: u64| {
            let decisions = store.load(&root);
            cards(&decisions, &Logs::default(), |_| None, now)
        };
        assert_eq!(ids(&queue(&store, now)), [(d.id, CardGroup::Due)]);

        let act = |a: ReviewAction, at: u64| {
            let seen = store.load(&root)[0].updated;
            store.review(&root, d.id, &a, Some(seen), None, at).unwrap()
        };
        let kept = act(ReviewAction::Confirm, now);
        assert_eq!(kept.fresh.confirmed, now);
        assert_eq!(ids(&queue(&store, now + DAY)), [(d.id, CardGroup::Quiet)]);
        assert!(act(ReviewAction::Pin, now).pinned);
        assert!(!act(ReviewAction::Unpin, now).pinned);
        assert_eq!(
            act(ReviewAction::Retire, now).status,
            DecisionStatus::Retired
        );
        assert!(queue(&store, now).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
