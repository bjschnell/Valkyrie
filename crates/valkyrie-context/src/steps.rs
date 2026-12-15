//! Learning which supervisor steps to take without asking (ADR-0019 §3). Each
//! answer to a step the supervisor offered is a line in the project's
//! `supervisor.jsonl`. Once the user has taken the same step on the same trigger
//! in two sessions, with no decline of it since, a `policy` for it is proposed
//! (`template: merge-base`, `on: conflicting`). This is the pure part; the daemon
//! records the answers and files the proposal.

use crate::flaketree::Features;
use crate::policy::{self, LEARNABLE, StepPolicy, Trigger};
use std::collections::HashSet;
use valkyrie_proto::{Decision, DecisionKind, DecisionStatus, StepAction};

/// How long an answer counts (ADR-0019 §3).
pub const STEP_DAYS: u64 = 90;
/// A rejected step policy isn't offered again for this long (ADR-0013 §4).
pub const REJECTED_DAYS: u64 = 30;
/// Sessions the same step must be taken in before it's offered as a policy.
pub const SESSIONS: usize = 2;
/// Sessions the user must have closed soon after they read all clear before an
/// auto-close policy is offered (backlog #404): more than [`SESSIONS`], since a
/// close ends the session.
pub const CLOSE_SESSIONS: usize = 3;
/// How soon after a session read all clear the user's close counts toward an
/// auto-close policy (backlog #404). A slower close isn't recorded.
pub const CLOSE_WITHIN_MS: u64 = 15 * 60 * 1000;

/// How the supervisor found a flagged pull request (ADR-0019 §7): recorded with
/// each step so `valk decisions health` can say whether watching branches with
/// no backlog item overreaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Via {
    /// Recorded on a backlog item (`Item.pr`), or a launch of one.
    #[default]
    Item,
    /// Looked up from the session's branch: no item had it.
    Branch,
}

impl Via {
    pub fn as_str(self) -> &'static str {
        match self {
            Via::Item => "item",
            Via::Branch => "branch",
        }
    }

    /// A record from before `via` was kept is an item's.
    pub fn parse(s: Option<&str>) -> Via {
        match s {
            Some("branch") => Via::Branch,
            _ => Via::Item,
        }
    }
}

/// One step offered and answered, or taken by a policy (`supervisor.jsonl`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub at: u64,
    /// The session's name, so two answers in one count once.
    pub session: String,
    pub trigger: Trigger,
    /// What the supervisor offered first.
    pub offered: StepAction,
    /// What was taken: the offer, its alternative, or `leave`.
    pub taken: StepAction,
    pub pr: String,
    /// The policy that took it without asking, if one did.
    pub policy: Option<u32>,
    /// What the flake call read, on a red pull request: with the answer, a
    /// labelled example for the fitted tree (`flaketree`).
    pub features: Option<Features>,
    pub via: Via,
}

impl Record {
    /// The user took what was offered.
    pub fn accepted(&self) -> bool {
        self.taken == self.offered
    }

    pub fn to_json(&self) -> serde_json::Value {
        let mut v = serde_json::json!({
            "at": self.at, "session": self.session, "trigger": self.trigger.as_str(),
            "offered": self.offered.as_str(), "taken": self.taken.as_str(),
            "accepted": self.accepted(), "pr": self.pr, "via": self.via.as_str(),
        });
        if let Some(id) = self.policy {
            v["policy"] = id.into();
        }
        if let Some(f) = &self.features {
            v["features"] = f.to_json();
        }
        v
    }

    pub fn from_json(v: &serde_json::Value) -> Option<Record> {
        let action = |k: &str| {
            let s = v[k].as_str()?;
            [
                StepAction::MergeBase,
                StepAction::CiFix,
                StepAction::Rerun,
                StepAction::Leave,
                StepAction::Launch,
                StepAction::Continue,
                StepAction::Close,
            ]
            .into_iter()
            .find(|a| a.as_str() == s)
        };
        Some(Record {
            at: v["at"].as_u64()?,
            session: v["session"].as_str()?.to_owned(),
            trigger: Trigger::parse(v["trigger"].as_str()?)?,
            offered: action("offered")?,
            taken: action("taken")?,
            pr: v["pr"].as_str().unwrap_or_default().to_owned(),
            policy: v["policy"].as_u64().and_then(|n| u32::try_from(n).ok()),
            features: Features::from_json(&v["features"]),
            via: Via::parse(v["via"].as_str()),
        })
    }
}

/// A prompt the supervisor session typed into another agent's session
/// (ADR-0019 §10), a line in the project's `supervisor-prompts.jsonl`. Kept apart
/// from `Record`: it's never learned into a policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub at: u64,
    /// The session it went to, by name.
    pub session: String,
    /// What it typed, on one line.
    pub text: String,
}

impl Prompt {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({"at": self.at, "session": self.session, "text": self.text})
    }

    pub fn from_json(v: &serde_json::Value) -> Option<Prompt> {
        Some(Prompt {
            at: v["at"].as_u64()?,
            session: v["session"].as_str()?.to_owned(),
            text: v["text"].as_str()?.to_owned(),
        })
    }

    /// One line for the supervisor page: `supervisor session to api: "merge main in"`.
    pub fn said(&self) -> String {
        const SHOWN: usize = 80;
        let text = match self.text.char_indices().nth(SHOWN) {
            Some((cut, _)) => format!("{}…", &self.text[..cut]),
            None => self.text.clone(),
        };
        format!("supervisor session to {}: \"{text}\"", self.session)
    }
}

/// One line for the supervisor page (backlog #180): who acted and what on.
/// `policy #12: fix CI on PR #101`, `you took: merge the base into PR #98`,
/// `you left: rerun failed jobs on PR #9`, `you took: start #45`.
pub fn said(r: &Record) -> String {
    let on = if r.pr.is_empty() {
        // A launch names its item as its session: "item #45".
        r.session.trim_start_matches("item ").to_owned()
    } else {
        crate::digest::pr_label(&r.pr)
    };
    let what = |a: StepAction| match a {
        StepAction::MergeBase => format!("merge the base into {on}"),
        StepAction::CiFix => format!("fix CI on {on}"),
        StepAction::Rerun => format!("rerun failed jobs on {on}"),
        StepAction::Launch => format!("start {on}"),
        StepAction::Leave => format!("leave {on}"),
        // A live conflict's answers aren't steps on a PR (backlog #350); never
        // recorded as one.
        StepAction::Reassign => format!("reassign {on}"),
        StepAction::Combine => format!("combine {on}"),
        StepAction::Continue if r.trigger == Trigger::Review => {
            format!("start the next piece while {on} waits on review")
        }
        StepAction::Continue => format!("carry on to the next piece after {on}"),
        StepAction::Close => format!("close {on}"),
    };
    match (r.policy, r.taken) {
        (Some(id), taken) => format!("policy #{id}: {}", what(taken)),
        (None, StepAction::Leave) => format!("you left: {}", what(r.offered)),
        (None, taken) if taken == r.offered => format!("you took: {}", what(taken)),
        (None, taken) => format!(
            "you chose: {} (offered: {})",
            what(taken),
            r.offered.label()
        ),
    }
}

/// How the supervisor fares on pull requests it found from a branch against
/// ones on backlog items (ADR-0019 §7): the user's answers and how often they
/// left the flag, and how policies' steps turned out. `None` until it has
/// flagged one by branch. Launch offers aren't about a pull request, so they
/// don't count.
pub fn reach(steps: &[Record], outcomes: &[crate::outcome::Record]) -> Option<String> {
    if !steps.iter().any(|r| r.via == Via::Branch) {
        return None;
    }
    let side = |via: Via| {
        let answers: Vec<&Record> = steps
            .iter()
            .filter(|r| r.via == via && r.policy.is_none() && r.trigger != Trigger::Ready)
            .collect();
        let left = answers
            .iter()
            .filter(|r| r.taken == StepAction::Leave)
            .count();
        let judged: Vec<&crate::outcome::Record> = outcomes
            .iter()
            .filter(|o| o.via.as_deref() == Some(via.as_str()))
            .collect();
        let overridden = judged.iter().filter(|o| o.overridden).count();
        let mut said = format!("{} answered, {left} left", answers.len());
        if !answers.is_empty() {
            said += &format!(" ({}%)", left * 100 / answers.len());
        }
        if !judged.is_empty() {
            said += &format!(
                "; policies {} handled, {overridden} overridden",
                judged.len() - overridden
            );
        }
        said
    };
    Some(format!(
        "supervisor on PRs found by branch: {}. On backlog items: {}",
        side(Via::Branch),
        side(Via::Item)
    ))
}

/// The flake call's labelled examples: each red pull request the user answered
/// with a rerun (a flake) or ci-fix (real), with what the call read. Policies'
/// steps aren't answers, and leaving it says nothing.
pub fn examples(records: &[Record]) -> Vec<(Features, bool)> {
    records
        .iter()
        .filter(|r| r.trigger == Trigger::Red && r.policy.is_none())
        .filter_map(|r| {
            let flake = match r.taken {
                StepAction::Rerun => true,
                StepAction::CiFix => false,
                _ => return None,
            };
            Some((r.features?, flake))
        })
        .collect()
}

/// A step policy to propose, and the answers it's learned from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub step: StepPolicy,
    pub taken: Vec<Record>,
}

/// The step policies the user's answers make worth offering, given every answer
/// recorded in the project and its decisions. A step counts where the user took
/// it, offered first or as the alternative; a decline of it (anything else taken
/// when it was offered first) starts the count over. Answers count from when a
/// policy for the step was last reviewed, so one just retired isn't offered back
/// at once; none is offered while one is active or waits on the user, or for
/// [`REJECTED_DAYS`] after one was rejected. A `continue` on `review` (backlog
/// #366) is offered only once the `continue` on `shipped` policy is active and has
/// taken [`crate::chain::RAN`] pieces itself.
pub fn offers(records: &[Record], project: &[Decision], now: u64) -> Vec<Offer> {
    let mut out = Vec::new();
    for &(action, on) in LEARNABLE {
        let step = StepPolicy { action, on };
        let mine: Vec<&Decision> = project
            .iter()
            .filter(|d| d.kind == DecisionKind::Policy)
            .filter(|d| policy::step(&d.body).and_then(Result::ok) == Some(step))
            .collect();
        let blocked = mine.iter().any(|d| match d.status {
            DecisionStatus::Active | DecisionStatus::Proposed => true,
            DecisionStatus::Rejected => now.saturating_sub(d.updated) < REJECTED_DAYS * 86_400,
            _ => false,
        });
        if blocked || (on == Trigger::Review && !continue_ran(records, project)) {
            continue;
        }
        let since = mine.iter().map(|d| d.updated).max().unwrap_or(0);
        let mut answers: Vec<&Record> = records
            .iter()
            .filter(|r| r.trigger == on && r.policy.is_none() && r.at > since)
            .filter(|r| now.saturating_sub(r.at) <= STEP_DAYS * 86_400)
            .collect();
        answers.sort_by_key(|r| r.at);
        let declined = answers
            .iter()
            .rposition(|r| r.offered == action && r.taken != action);
        let taken: Vec<&Record> = answers[declined.map_or(0, |i| i + 1)..]
            .iter()
            .copied()
            .filter(|r| r.taken == action)
            .collect();
        let sessions: HashSet<&str> = taken.iter().map(|r| r.session.as_str()).collect();
        let needed = if action == StepAction::Close {
            CLOSE_SESSIONS
        } else {
            SESSIONS
        };
        if sessions.len() >= needed {
            out.push(Offer {
                step,
                taken: taken.into_iter().cloned().collect(),
            });
        }
    }
    out
}

/// Whether chain-continue has run for a while (backlog #366): its `shipped`
/// policy is active and has taken [`crate::chain::RAN`] pieces itself.
fn continue_ran(records: &[Record], project: &[Decision]) -> bool {
    let Some(id) = policy::step_policy(project, StepAction::Continue, Trigger::Shipped) else {
        return false;
    };
    records
        .iter()
        .filter(|r| r.trigger == Trigger::Shipped && r.taken == StepAction::Continue)
        .filter(|r| r.policy == Some(id))
        .count()
        >= crate::chain::RAN
}

/// The proposal's title and body: the settings, then the answers quoted as
/// evidence, on `>` lines a policy's settings skip.
pub fn proposal(offer: &Offer) -> (String, String) {
    let title = match offer.step.action {
        StepAction::MergeBase => "Merge the base into a PR that conflicts with it, without asking",
        StepAction::CiFix => "Send the agent to fix a PR whose CI went red, without asking",
        StepAction::Launch => "Start the next ready backlog item when there's room, without asking",
        StepAction::Continue if offer.step.on == Trigger::Review => {
            "While a session's PR waits on your review, start the next piece of its chain \
             that doesn't wait on it, without asking"
        }
        StepAction::Continue => {
            "When a session's item ships, carry on to the next ready piece of its chain, \
             without asking"
        }
        StepAction::Close => {
            "Close a session that has read all clear for 10 minutes, without asking"
        }
        _ => "Rerun failed jobs the supervisor calls a flake, without asking",
    };
    let mut body = format!(
        "template: {}\non: {}\n\n",
        offer.step.action.as_str(),
        offer.step.on.as_str()
    );
    let launch = offer.step.action == StepAction::Launch;
    let carry = offer.step.action == StepAction::Continue;
    let review = carry && offer.step.on == Trigger::Review;
    let close = offer.step.action == StepAction::Close;
    body.push_str(&if close {
        "> Learned from sessions you closed soon after they read all clear:\n".to_owned()
    } else if launch {
        "> Learned from the supervisor's offers you took (launch on a ready item):\n".to_owned()
    } else if review {
        "> Learned, once chain-continue had run for a while, from your replies to a \
         session whose PR waited on review while a piece of its chain didn't wait on it \
         (\"next\", \"keep going\"):\n"
            .to_owned()
    } else if carry {
        "> Learned from your replies to a wrap-up that named the next piece of a chain \
         (\"next\", \"keep going\"):\n"
            .to_owned()
    } else {
        format!(
            "> Learned from the supervisor's offers you took ({} on a {} PR):\n",
            offer.step.action.as_str(),
            offer.step.on.as_str()
        )
    });
    for r in offer.taken.iter().rev().take(5) {
        if r.pr.is_empty() {
            body.push_str(&format!("> {}\n", r.session));
        } else {
            body.push_str(&format!("> {} ({})\n", r.pr, r.session));
        }
    }
    body.push_str(if close {
        "> Accepted, a session that has read all clear for 10 minutes (its chain shipped, \
         its work clean, no PR open, nothing on you) is closed, and its shipped items' clean \
         worktrees are taken away, as closing it from its row does. Its row says so first, \
         and the away digest keeps a line for it. Anything that ends all clear, such as a \
         prompt you type, starts the 10 minutes over; retiring it stops it.\n"
    } else if review {
        "> Accepted, while a session's PR waits on your review, the session starts the next \
         piece of its chain that has no after-link on it (a sibling under the same parent), \
         on a new branch in a new worktree, while the week's quota is under quota_hold. A \
         session holds one PR in review at a time, and stops at three items. Retiring it \
         stops it.\n"
    } else if launch {
        "> Accepted, it starts the next ready item while fewer than max_running agent \
         sessions run in the repository; retiring it stops it.\n"
    } else if carry {
        "> Accepted, a session whose item ships takes the next ready piece of its chain \
         (a sibling under the same parent, or an item that waited on it) in the same \
         session, while the week's quota is under quota_hold. Every third item goes to a \
         fresh session with its brief and the last wrap. The chain stops at a piece \
         waiting on anything outside it; retiring it stops it.\n"
    } else {
        "> Accepted, it runs without asking on an idle session; retiring it stops it.\n"
    });
    (title.into(), body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(at: u64, session: &str, offered: StepAction, taken: StepAction) -> Record {
        Record {
            via: Via::Item,
            at,
            session: session.into(),
            trigger: match offered {
                StepAction::MergeBase => Trigger::Conflicting,
                StepAction::Launch => Trigger::Ready,
                _ => Trigger::Red,
            },
            offered,
            taken,
            pr: format!("https://github.com/o/r/pull/{at}"),
            policy: None,
            features: None,
        }
    }

    fn policy(id: u32, status: DecisionStatus, updated: u64, body: &str) -> Decision {
        Decision {
            id,
            project: "/r".into(),
            title: "p".into(),
            body: body.into(),
            kind: DecisionKind::Policy,
            status,
            created: updated,
            updated,
            supersedes: None,
            superseded_by: None,
            pinned: false,
            scope: Vec::new(),
            proposed_scope: None,
            scope_asked: false,
            fresh: Default::default(),
            provenance: Default::default(),
        }
    }

    use StepAction::{CiFix, Continue, Launch, Leave, MergeBase, Rerun};
    const NOW: u64 = 100 * 86_400;

    fn learned(records: &[Record], decisions: &[Decision]) -> Vec<(StepAction, Trigger)> {
        offers(records, decisions, NOW)
            .into_iter()
            .map(|o| (o.step.action, o.step.on))
            .collect()
    }

    #[test]
    fn the_same_step_taken_in_two_sessions_is_offered() {
        let one = [rec(NOW - 10, "a", MergeBase, MergeBase)];
        assert!(learned(&one, &[]).is_empty());
        // Twice in one session is still one session.
        let same = [
            rec(NOW - 10, "a", MergeBase, MergeBase),
            rec(NOW - 5, "a", MergeBase, MergeBase),
        ];
        assert!(learned(&same, &[]).is_empty());
        let two = [
            rec(NOW - 10, "a", MergeBase, MergeBase),
            rec(NOW - 5, "b", MergeBase, MergeBase),
        ];
        assert_eq!(learned(&two, &[]), vec![(MergeBase, Trigger::Conflicting)]);
    }

    #[test]
    fn launches_taken_on_two_items_become_a_launch_policy() {
        let mut first = rec(NOW - 10, "item #4", Launch, Launch);
        first.pr = String::new();
        let mut left = rec(NOW - 8, "item #5", Launch, Leave);
        left.pr = String::new();
        let mut second = rec(NOW - 5, "item #6", Launch, Launch);
        second.pr = String::new();
        // A leave starts the count over.
        assert!(learned(&[first.clone(), left, second.clone()], &[]).is_empty());
        let mut third = rec(NOW - 2, "item #7", Launch, Launch);
        third.pr = String::new();
        let records = [first, second, third];
        assert_eq!(learned(&records, &[]), vec![(Launch, Trigger::Ready)]);
        let (title, body) = proposal(&offers(&records, &[], NOW).remove(0));
        assert!(title.starts_with("Start the next ready"), "{title}");
        assert!(body.starts_with("template: launch\non: ready\n"), "{body}");
        assert!(body.contains("> item #7\n"), "{body}");
        assert!(policy::check(&body, false).is_ok(), "{body}");
        // Each record survives the round trip through supervisor.jsonl.
        for r in &records {
            assert_eq!(Record::from_json(&r.to_json()).as_ref(), Some(r));
        }
    }

    /// "next" after two ships, by the item that shipped: a `continue` policy.
    #[test]
    fn going_on_after_two_ships_becomes_a_continue_policy() {
        let after = |at: u64, shipped: u32| {
            let mut r = rec(at, &format!("after #{shipped}"), Continue, Continue);
            r.trigger = Trigger::Shipped;
            r
        };
        let one = [after(NOW - 10, 4)];
        assert!(learned(&one, &[]).is_empty());
        let records = [after(NOW - 10, 4), after(NOW - 5, 5)];
        assert_eq!(learned(&records, &[]), vec![(Continue, Trigger::Shipped)]);
        let (title, body) = proposal(&offers(&records, &[], NOW).remove(0));
        assert!(
            title.starts_with("When a session's item ships, carry on"),
            "{title}"
        );
        assert!(
            body.starts_with("template: continue\non: shipped\n"),
            "{body}"
        );
        assert!(body.contains("(after #5)"), "{body}");
        assert!(
            body.contains("Every third item goes to a fresh session"),
            "{body}"
        );
        assert!(policy::check(&body, false).is_ok(), "{body}");
        // A habit is the user's everywhere; a continue is learned in a repository.
        assert!(policy::check(&body, true).is_err(), "{body}");
        for r in &records {
            assert_eq!(Record::from_json(&r.to_json()).as_ref(), Some(r));
        }
        assert_eq!(
            said(&records[1]),
            format!("you took: carry on to the next piece after PR #{}", NOW - 5)
        );
    }

    /// Closes soon after all clear in three sessions: an auto-close policy. Two
    /// aren't enough, and a session the user kept open starts the count over.
    #[test]
    fn closing_three_all_clear_sessions_becomes_an_auto_close_policy() {
        let close = |at: u64, name: &str, taken: StepAction| {
            let mut r = rec(
                at,
                &format!("{name}, 3m after all clear"),
                StepAction::Close,
                taken,
            );
            (r.trigger, r.pr) = (Trigger::Clear, String::new());
            r
        };
        let two = [
            close(NOW - 30, "a", StepAction::Close),
            close(NOW - 20, "b", StepAction::Close),
        ];
        assert!(learned(&two, &[]).is_empty(), "two closes aren't enough");
        let three = [
            close(NOW - 30, "a", StepAction::Close),
            close(NOW - 20, "b", StepAction::Close),
            close(NOW - 10, "c", StepAction::Close),
        ];
        assert_eq!(
            learned(&three, &[]),
            vec![(StepAction::Close, Trigger::Clear)]
        );
        let kept = [
            close(NOW - 40, "a", StepAction::Close),
            close(NOW - 30, "b", StepAction::Close),
            close(NOW - 25, "z", Leave),
            close(NOW - 20, "c", StepAction::Close),
            close(NOW - 10, "d", StepAction::Close),
        ];
        assert!(
            learned(&kept, &[]).is_empty(),
            "kept open: the count starts over"
        );
        let (title, body) = proposal(&offers(&three, &[], NOW).remove(0));
        assert!(
            title.starts_with("Close a session that has read all clear"),
            "{title}"
        );
        assert!(body.starts_with("template: close\non: clear\n"), "{body}");
        assert!(body.contains("> c, 3m after all clear\n"), "{body}");
        assert!(body.contains("away digest keeps a line"), "{body}");
        assert_eq!(
            policy::step(&body).unwrap(),
            Ok(StepPolicy {
                action: StepAction::Close,
                on: Trigger::Clear
            })
        );
        assert!(policy::check(&body, false).is_ok(), "{body}");
        let active = policy(9, DecisionStatus::Active, 1, &body);
        assert_eq!(
            policy::step_policy(
                std::slice::from_ref(&active),
                StepAction::Close,
                Trigger::Clear
            ),
            Some(9)
        );
        assert!(
            learned(&three, &[active]).is_empty(),
            "not offered while active"
        );
        for r in &three {
            assert_eq!(Record::from_json(&r.to_json()).as_ref(), Some(r));
        }
        assert_eq!(said(&three[2]), "you took: close c, 3m after all clear");
        // A close only answers clear.
        assert!(
            policy::step("template: close\non: shipped")
                .unwrap()
                .is_err()
        );
    }

    /// "next" to two sessions whose PR waited on review: a `continue` on
    /// `review`, but only once chain-continue's own policy took three pieces.
    #[test]
    fn going_on_while_in_review_is_offered_once_chain_continue_ran() {
        let shipped = policy(
            7,
            DecisionStatus::Active,
            1,
            "template: continue\non: shipped",
        );
        let ran = |n: u64| -> Vec<Record> {
            (0..n)
                .map(|i| {
                    let mut r = rec(NOW - 100 + i, &format!("after #{i}"), Continue, Continue);
                    r.trigger = Trigger::Shipped;
                    r.policy = Some(7);
                    r
                })
                .collect()
        };
        let waits = |at: u64, n: u32| {
            let mut r = rec(at, &format!("while #{n} waits"), Continue, Continue);
            r.trigger = Trigger::Review;
            r
        };
        let replies = [waits(NOW - 10, 4), waits(NOW - 5, 5)];
        let with = |ran: Vec<Record>| [ran, replies.to_vec()].concat();
        let review = |records: &[Record], decisions: &[Decision]| {
            learned(records, decisions).contains(&(Continue, Trigger::Review))
        };
        // No chain-continue policy, or one that hasn't run three times: nothing.
        assert!(!review(&with(ran(3)), &[]));
        assert!(!review(&with(ran(2)), std::slice::from_ref(&shipped)));
        let records = with(ran(3));
        assert!(review(&records, std::slice::from_ref(&shipped)));
        // One reply isn't a habit.
        assert!(!review(
            &[ran(3), vec![waits(NOW - 5, 5)]].concat(),
            std::slice::from_ref(&shipped)
        ));

        let offer = offers(&records, &[shipped], NOW)
            .into_iter()
            .find(|o| o.step.on == Trigger::Review)
            .unwrap();
        let (title, body) = proposal(&offer);
        assert!(title.starts_with("While a session's PR waits"), "{title}");
        assert!(
            body.starts_with("template: continue\non: review\n"),
            "{body}"
        );
        assert!(policy::check(&body, false).is_ok(), "{body}");
        assert_eq!(
            said(&records[4]),
            format!(
                "you took: start the next piece while PR #{} waits on review",
                NOW - 5
            )
        );
    }

    #[test]
    fn answered_red_prs_with_their_signals_are_the_trees_examples() {
        use crate::flaketree::Features;
        let read = Features {
            passed_before: true,
            ..Features::default()
        };
        let mut rerun = rec(NOW - 9, "a", Rerun, Rerun);
        rerun.features = Some(read);
        let mut fix = rec(NOW - 8, "b", Rerun, CiFix);
        fix.features = Some(Features::default());
        let mut left = rec(NOW - 7, "c", Rerun, Leave);
        left.features = Some(read);
        let mut auto = rec(NOW - 6, "d", Rerun, Rerun);
        auto.features = Some(read);
        auto.policy = Some(3);
        // From before the signals were kept.
        let old = rec(NOW - 5, "e", CiFix, CiFix);
        let all = [rerun.clone(), fix, left, auto, old];
        assert_eq!(
            examples(&all),
            vec![(read, true), (Features::default(), false)]
        );
        assert_eq!(Record::from_json(&rerun.to_json()), Some(rerun));
    }

    #[test]
    fn a_decline_starts_the_count_over() {
        let records = [
            rec(NOW - 30, "a", MergeBase, MergeBase),
            rec(NOW - 20, "b", MergeBase, MergeBase),
            rec(NOW - 15, "c", MergeBase, Leave),
            rec(NOW - 10, "d", MergeBase, MergeBase),
        ];
        assert!(learned(&records, &[]).is_empty());
        let mut more = records.to_vec();
        more.push(rec(NOW - 5, "e", MergeBase, MergeBase));
        assert_eq!(learned(&more, &[]), vec![(MergeBase, Trigger::Conflicting)]);
    }

    #[test]
    fn the_alternative_taken_counts_for_it_and_against_the_offer() {
        // Rerun offered, ci-fix taken, twice: ci-fix is learned, rerun isn't.
        let records = [
            rec(NOW - 20, "a", Rerun, Rerun),
            rec(NOW - 10, "b", Rerun, CiFix),
            rec(NOW - 5, "c", Rerun, CiFix),
        ];
        assert_eq!(learned(&records, &[]), vec![(CiFix, Trigger::Red)]);
    }

    #[test]
    fn steps_a_policy_took_and_old_answers_dont_count() {
        let mut auto = rec(NOW - 5, "b", MergeBase, MergeBase);
        auto.policy = Some(9);
        let records = [rec(NOW - 10, "a", MergeBase, MergeBase), auto];
        assert!(learned(&records, &[]).is_empty());
        let old = [
            rec(NOW - (STEP_DAYS + 1) * 86_400, "a", MergeBase, MergeBase),
            rec(NOW - 5, "b", MergeBase, MergeBase),
        ];
        assert!(learned(&old, &[]).is_empty());
    }

    #[test]
    fn a_policy_in_force_waiting_or_lately_rejected_blocks_the_offer() {
        let records = [
            rec(NOW - 10, "a", MergeBase, MergeBase),
            rec(NOW - 5, "b", MergeBase, MergeBase),
        ];
        let body = "template: merge-base\non: conflicting";
        for status in [DecisionStatus::Active, DecisionStatus::Proposed] {
            assert!(learned(&records, &[policy(1, status, 1, body)]).is_empty());
        }
        let rejected = policy(1, DecisionStatus::Rejected, NOW - 86_400, body);
        assert!(learned(&records, &[rejected]).is_empty());
        let long_ago = policy(1, DecisionStatus::Rejected, 1, body);
        assert_eq!(learned(&records, &[long_ago]).len(), 1);
        // Retired after these answers: they don't bring it straight back.
        let retired = policy(1, DecisionStatus::Retired, NOW - 1, body);
        assert!(learned(&records, &[retired]).is_empty());
        // Another step's policy is no matter.
        let other = policy(2, DecisionStatus::Active, 1, "template: rerun\non: red");
        assert_eq!(learned(&records, &[other]).len(), 1);
    }

    #[test]
    fn the_proposal_is_a_policy_the_project_accepts() {
        let offer = offers(
            &[
                rec(NOW - 10, "a", MergeBase, MergeBase),
                rec(NOW - 5, "b", MergeBase, MergeBase),
            ],
            &[],
            NOW,
        )
        .remove(0);
        let (title, body) = proposal(&offer);
        assert!(title.starts_with("Merge the base"));
        assert!(body.starts_with("template: merge-base\non: conflicting\n"));
        assert!(policy::check(&body, false).is_ok(), "{body}");
        assert!(policy::check(&body, true).is_err());
        assert_eq!(
            policy::step(&body),
            Some(Ok(StepPolicy {
                action: MergeBase,
                on: Trigger::Conflicting
            }))
        );
        // And a `ship` reading of it finds nothing.
        assert!(policy::parse(&body).is_err());
    }

    #[test]
    fn a_record_reads_back() {
        let mut r = rec(5, "a", Rerun, CiFix);
        r.policy = Some(3);
        let v = r.to_json();
        assert_eq!(v["accepted"], false);
        assert_eq!(Record::from_json(&v), Some(r));
    }

    #[test]
    fn health_compares_flags_found_by_branch_with_items_once_there_are_any() {
        let answer = |via, taken, policy: Option<u32>| Record {
            via,
            policy,
            ..rec(1, "s", StepAction::MergeBase, taken)
        };
        let items = [
            answer(Via::Item, StepAction::MergeBase, None),
            answer(Via::Item, StepAction::MergeBase, None),
            answer(Via::Item, StepAction::Leave, None),
        ];
        assert_eq!(reach(&items, &[]), None, "nothing found by branch yet");
        let mut all = items.to_vec();
        all.push(answer(Via::Branch, StepAction::Leave, None));
        // A policy's step isn't an answer.
        all.push(answer(Via::Branch, StepAction::MergeBase, Some(4)));
        let outcome = |via: &str, overridden| crate::outcome::Record {
            at: 1,
            session: "s".into(),
            policy: 4,
            scope: "project".into(),
            project: "/r".into(),
            overridden,
            how: "stop".into(),
            via: Some(via.into()),
            said: None,
            name: None,
        };
        let mut stop_policy = outcome("item", true);
        stop_policy.via = None;
        let outcomes = [outcome("branch", true), outcome("item", false), stop_policy];
        assert_eq!(
            reach(&all, &outcomes).unwrap(),
            "supervisor on PRs found by branch: 1 answered, 1 left (100%); policies 0 \
             handled, 1 overridden. On backlog items: 3 answered, 1 left (33%); policies 1 \
             handled, 0 overridden"
        );
        // Kept across a write and a read; a record from before is an item's.
        let r = &all[3];
        assert_eq!(Record::from_json(&r.to_json()).unwrap().via, Via::Branch);
        let mut old = all[0].to_json();
        old.as_object_mut().unwrap().remove("via");
        assert_eq!(Record::from_json(&old).unwrap().via, Via::Item);
    }

    #[test]
    fn a_step_says_who_acted_and_on_what() {
        let r = |taken, offered, policy: Option<u32>, pr: &str, session: &str| Record {
            at: 0,
            session: session.into(),
            trigger: Trigger::Red,
            offered,
            taken,
            pr: pr.into(),
            policy,
            features: None,
            via: Via::Item,
        };
        let pr = "https://github.com/o/r/pull/101";
        assert_eq!(
            said(&r(StepAction::CiFix, StepAction::CiFix, Some(12), pr, "s")),
            "policy #12: fix CI on PR #101"
        );
        assert_eq!(
            said(&r(StepAction::CiFix, StepAction::CiFix, None, pr, "s")),
            "you took: fix CI on PR #101"
        );
        assert_eq!(
            said(&r(StepAction::Leave, StepAction::Rerun, None, pr, "s")),
            "you left: rerun failed jobs on PR #101"
        );
        assert_eq!(
            said(&r(StepAction::CiFix, StepAction::Rerun, None, pr, "s")),
            "you chose: fix CI on PR #101 (offered: rerun failed jobs)"
        );
        assert_eq!(
            said(&r(
                StepAction::Launch,
                StepAction::Launch,
                None,
                "",
                "item #45"
            )),
            "you took: start #45"
        );
    }
}
