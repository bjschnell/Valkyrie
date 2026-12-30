//! Chain-continue (backlog #363, doc 15 G2): what a session is told comes next
//! when its item ships. With no `continue` policy, the wrap-up names the next
//! ready piece of its chain, and the session stops. A short "next" or "keep
//! going" from the user then counts toward the policy (ADR-0019 §3, decision
//! #23). With the policy accepted, the session takes the piece itself, unless the
//! week's quota is past `quota_hold`. Every [`chain::PER_SESSION`]th item goes to
//! a fresh session with its brief and the last wrap.
//!
//! Phase 2 (backlog #366): while a session's PR waits on the user's review, the
//! next piece of its chain that doesn't wait on it ([`chain::independent`]). With
//! a `continue` policy on `review`, the resting session is told to start it in a
//! new worktree. Without one, once chain-continue's own policy is active, the
//! piece is named on the user's next prompt there, and a "next" counts toward
//! the `review` policy.

use crate::Registry;
use crate::lock::Locked;
use crate::session::Session;
use serde_json::json;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use valkyrie_context::backlog::{self, After};
use valkyrie_context::chain::{self, Next};
use valkyrie_context::policy::{self, Trigger};
use valkyrie_context::steps;
use valkyrie_proto::{Item, ItemStatus, Reply, StepAction};

/// How long a piece handed to a session (or a fresh one) stays off the ready
/// watcher while nobody has taken it yet.
const RESERVED: Duration = Duration::from_secs(15 * 60);

/// The next piece a wrap-up named to a session, kept until the user's next
/// prompt there: a "next" then counts toward a `continue` policy.
#[derive(Debug, Clone)]
pub(crate) struct Named {
    /// The item that shipped, or (on `review`) the one whose PR waits, by number.
    pub shipped: u32,
    /// What named it: a ship (#363) or a PR in review (#366).
    pub trigger: Trigger,
    pub pr: String,
    pub root: PathBuf,
}

/// A piece a fresh session starts on, for the dispatch watcher to launch.
#[derive(Debug, Clone)]
pub(crate) struct Fresh {
    pub item: u32,
    pub agent: String,
    /// The model the shipped item was launched with, on the same agent
    /// (decision #46); `None`: the piece's own, or the agent's default.
    pub model: Option<String>,
    pub policy: u32,
    /// The session it carries on from, by key, and what it says to the new one.
    pub from: String,
    pub note: String,
}

impl Registry {
    /// Items handed on to a session that hasn't taken them yet, the expired let go.
    pub(crate) fn continuing(&self) -> HashSet<u32> {
        let mut held = self.continuing.locked();
        held.retain(|_, at| at.elapsed() < RESERVED);
        held.keys().copied().collect()
    }

    /// The wrap-up for `session`, whose PR `url` merged into `base` and shipped
    /// `item`, and what it does next in its chain. `typing`: the supervisor may
    /// type into it, and it's resting, so a policy's take is seen at once.
    pub(crate) fn merged_wrap_up(
        &self,
        session: &Session,
        url: &str,
        base: &str,
        item: Option<&Item>,
        root: &Path,
        typing: bool,
    ) -> String {
        let Some(shipped) = item else {
            return backlog::merged_own(url, None, &After::Stop);
        };
        let items = self.backlog.locked().load();
        let id = session.info().id;
        // On the next piece already, taken while this PR waited on review (#366):
        // one it joined after this one, not an older item it left.
        let since = shipped.joined_at(id).unwrap_or(0);
        if let Some(on) = items.iter().find(|i| {
            i.id != shipped.id
                && i.boot == self.boot
                && i.sessions.contains(&id)
                && i.status == ItemStatus::Open
                && i.joined_at(id).unwrap_or(0) > since
        }) {
            return backlog::merged_own(url, Some(shipped), &After::Holding(on));
        }
        // Another agent drives the feature: what's next is its call (#427).
        if self
            .driven(&items)
            .get(&shipped.id)
            .is_some_and(|by| *by != id)
        {
            return backlog::merged_own(url, Some(shipped), &After::Stop);
        }
        let busy = self.busy_items(&items);
        let next = match chain::next(shipped, &items, &busy) {
            Next::End => return backlog::merged_own(url, Some(shipped), &After::Stop),
            Next::Waits(piece, on) => {
                return backlog::merged_own(url, Some(shipped), &After::Waits(piece, on));
            }
            Next::Ready(next) => next,
        };
        let decisions = self.context.locked().load(root);
        let policy = policy::step_policy(&decisions, StepAction::Continue, Trigger::Shipped)
            .filter(|_| typing);
        let Some(policy) = policy else {
            session.name_next(Named {
                shipped: shipped.number,
                trigger: Trigger::Shipped,
                pr: url.to_owned(),
                root: root.to_owned(),
            });
            return backlog::merged_own(url, Some(shipped), &After::Named(next));
        };
        let now = crate::session::now_ms() / 1000;
        let held = self
            .quota_why(&session.agent_behind().unwrap_or_default(), now)
            .or_else(|| self.memory_short(Some(id)));
        if let Some(why) = held {
            tracing::info!(session = id, item = next.id, why, "chain continue held");
            return backlog::merged_own(url, Some(shipped), &After::Held(next, why));
        }
        // This session's items, the one that just shipped among them.
        let done = items
            .iter()
            .filter(|i| i.boot == self.boot && i.sessions.contains(&id))
            .filter(|i| i.status == ItemStatus::Shipped)
            .count();
        let fields = json!({
            "trigger": Trigger::Shipped.as_str(),
            "reason": format!("#{} shipped", shipped.number),
            "action": StepAction::Continue.as_str(),
            "offered": StepAction::Continue.as_str(),
            "item": next.id,
            "auto": true,
            "policy": policy,
            "fresh": done >= chain::PER_SESSION,
        });
        if done >= chain::PER_SESSION {
            let running = self
                .running(&items)
                .get(&valkyrie_context::project::root(root))
                .copied()
                .unwrap_or(0);
            let max = self
                .dispatch
                .locked()
                .max
                .unwrap_or_else(crate::dispatch::max_running);
            // This session stays until it stops, so the new one counts on top.
            if running >= max {
                let why = format!(
                    "{running} of {max} agent sessions already run here, and this one has \
                     done {done} items, so the next goes to a fresh session once there's room"
                );
                return backlog::merged_own(url, Some(shipped), &After::Held(next, why));
            }
            let agent = session.agent_behind().unwrap_or_else(|| "claude".into());
            let model = shipped
                .launch
                .as_ref()
                .filter(|l| l.agent == agent)
                .map(|l| l.model.clone());
            let note = fresh_note(session, shipped, done);
            self.continuing.locked().insert(next.id, Instant::now());
            self.chain_fresh.locked().push(Fresh {
                item: next.id,
                agent,
                model,
                policy,
                from: session.key(),
                note,
            });
            self.dispatch_kick.notify_one();
            session.log_step(fields);
            self.record_continue(
                root,
                &session.key(),
                Trigger::Shipped,
                shipped.number,
                url,
                Some(policy),
            );
            return backlog::merged_own(url, Some(shipped), &After::Fresh(next));
        }
        self.continuing.locked().insert(next.id, Instant::now());
        session.log_step(fields);
        self.record_continue(
            root,
            &session.key(),
            Trigger::Shipped,
            shipped.number,
            url,
            Some(policy),
        );
        tracing::info!(session = id, item = next.id, policy, "chain continues");
        backlog::merged_own(
            url,
            Some(shipped),
            &After::Take {
                item: next,
                brief: backlog::brief(next, &items),
                policy,
                base: if base.is_empty() { "main" } else { base }.to_owned(),
            },
        )
    }

    /// Items someone's on or about to be: launching, handed on by chain-continue,
    /// or held by a live session.
    fn busy_items(&self, items: &[Item]) -> HashSet<u32> {
        let launching = self.launching.locked().clone();
        let continuing = self.continuing();
        items
            .iter()
            .filter(|i| {
                launching.contains(&i.id)
                    || continuing.contains(&i.id)
                    || i.kept()
                    || i.held().is_some()
                    || !self.holders(i, None).is_empty()
            })
            .map(|i| i.id)
            .collect()
    }

    /// `waiting`'s pull request `url` is green and waits on the user's review
    /// (backlog #366). Its session, resting and on nothing else, may start the
    /// next piece of its chain that doesn't wait on it: with a `continue` policy
    /// on `review`, it's typed in; without one, once chain-continue's own policy
    /// is active, it's named on the user's next prompt there. Looked at once per
    /// PR, or again once what held it back (a turn, the quota) may have passed.
    pub(crate) fn in_review(&self, waiting: &Item, url: &str) {
        if waiting.boot != self.boot || !self.in_review.locked().insert(url.to_owned()) {
            return;
        }
        let Some(root) = Self::root_of(waiting) else {
            return;
        };
        let items = self.backlog.locked().load();
        // Its first live agent session, on this item and nothing else.
        let Some(session) = waiting
            .sessions
            .iter()
            .filter_map(|id| self.get(*id).ok())
            .find(|s| !s.exited() && s.agent_behind().is_some() && s.runs_agent())
        else {
            return;
        };
        let id = session.info().id;
        if self
            .driven(&items)
            .get(&waiting.id)
            .is_some_and(|by| *by != id)
        {
            return;
        }
        let mine: Vec<&Item> = items
            .iter()
            .filter(|i| i.boot == self.boot && i.sessions.contains(&id))
            .collect();
        let open = mine.iter().filter(|i| i.status == ItemStatus::Open).count();
        if open > 1 || mine.len() >= chain::PER_SESSION {
            return;
        }
        let busy = self.busy_items(&items);
        let Some(next) = chain::independent(waiting, &items, &busy) else {
            return;
        };
        let decisions = self.context.locked().load(&root);
        let here = session.info().cwd;
        let base = crate::work::default_branch_at(&root).unwrap_or_else(|| "main".into());
        let base = base.as_str();
        let Some(policy) = policy::step_policy(&decisions, StepAction::Continue, Trigger::Review)
        else {
            // Named only once chain-continue runs here, so it's quiet until then.
            if policy::step_policy(&decisions, StepAction::Continue, Trigger::Shipped).is_some() {
                session.name_next(Named {
                    shipped: waiting.number,
                    trigger: Trigger::Review,
                    pr: url.to_owned(),
                    root: root.clone(),
                });
                session.merged_news(backlog::review_named(url, waiting, next, base, &here));
                tracing::info!(
                    session = id,
                    item = next.id,
                    "named a piece while in review"
                );
            }
            return;
        };
        let typing = {
            let sup = self.supervisor.locked();
            sup.on() && sup.context_on.unwrap_or(crate::supervise::context_on)()
        };
        if !typing || !session.resting() {
            // Not now: the next green read looks again.
            self.in_review.locked().remove(url);
            return;
        }
        let now = crate::session::now_ms() / 1000;
        let what = format!("#{} {}", next.number, next.title);
        let held = self
            .quota_why(&session.agent_behind().unwrap_or_default(), now)
            .or_else(|| self.memory_held(&format!("item {}", next.id), &what, Some(id)));
        if let Some(why) = held {
            // Looked at again on the next green read, once the week's quota or the
            // machine's memory allows.
            tracing::info!(session = id, item = next.id, why, "continue in review held");
            self.in_review.locked().remove(url);
            return;
        }
        let fields = json!({
            "trigger": Trigger::Review.as_str(),
            "reason": reason(Trigger::Review, waiting.number),
            "action": StepAction::Continue.as_str(),
            "offered": StepAction::Continue.as_str(),
            "item": next.id,
            "auto": true,
            "policy": policy,
        });
        self.continuing.locked().insert(next.id, Instant::now());
        session.log_step(fields);
        self.record_continue(
            &root,
            &session.key(),
            Trigger::Review,
            waiting.number,
            url,
            Some(policy),
        );
        tracing::info!(
            session = id,
            item = next.id,
            policy,
            "chain goes on while in review"
        );
        // A step offered for its CI or a conflict is moot: it's green.
        self.drop_offer(id);
        session.prompt(&backlog::review_take(
            url,
            waiting,
            next,
            &backlog::brief(next, &items),
            policy,
            base,
            &here,
        ));
    }

    /// The user said to go on after a wrap-up that named the next piece: a
    /// `continue` taken, toward a policy.
    pub(crate) fn user_continued(&self, session: &Session, named: Named) {
        tracing::info!(
            session = session.info().id,
            from = named.shipped,
            on = named.trigger.as_str(),
            "user went on"
        );
        session.log_step(json!({
            "trigger": named.trigger.as_str(),
            "reason": reason(named.trigger, named.shipped),
            "action": StepAction::Continue.as_str(),
            "offered": StepAction::Continue.as_str(),
            "auto": false,
        }));
        self.record_continue(
            &named.root,
            &session.key(),
            named.trigger,
            named.shipped,
            &named.pr,
            None,
        );
    }

    /// Records a continue in the project's `supervisor.jsonl`, by the item that
    /// shipped (or waits on review), so two in one long session are two answers.
    /// The user's may make a policy worth proposing.
    fn record_continue(
        &self,
        root: &Path,
        key: &str,
        trigger: Trigger,
        from: u32,
        pr: &str,
        by: Option<u32>,
    ) {
        let root = valkyrie_context::project::root(root);
        let now = crate::session::now_ms() / 1000;
        let record = steps::Record {
            at: now,
            session: match trigger {
                Trigger::Review => format!("while #{from} waits"),
                _ => format!("after #{from}"),
            },
            trigger,
            offered: StepAction::Continue,
            taken: StepAction::Continue,
            pr: pr.to_owned(),
            policy: by,
            features: None,
            via: steps::Via::Item,
        };
        if let Err(e) = self.context.locked().record_step(&root, &record, now) {
            tracing::warn!("couldn't record a continue: {e:#}");
        }
        if by.is_none() {
            self.learn(&root, key, now);
        }
    }

    /// Starts the fresh sessions chain-continue handed pieces to.
    pub(crate) async fn start_fresh(self: &Arc<Self>) {
        let fresh: Vec<Fresh> = std::mem::take(&mut *self.chain_fresh.locked());
        for f in fresh {
            let what = match self.backlog.locked().get(f.item) {
                Ok(i) => format!("#{} {}", i.number, i.title),
                Err(_) => "a chain's next piece".to_owned(),
            };
            // The quota ran out since it was handed on (backlog #306), maybe for
            // days: the piece keeps its brief and goes back to the ready items,
            // where it shows as held.
            let quota = self.quota_why(&f.agent, crate::session::now_ms() / 1000);
            // Looked at again on the next tick, its item kept for it meanwhile.
            if quota.is_none()
                && (self.memory_held(&format!("item {}", f.item), &what, None)).is_some()
            {
                self.continuing.locked().insert(f.item, Instant::now());
                self.chain_fresh.locked().push(f);
                continue;
            }
            if let Err(e) = self.backlog.locked().note(
                f.item,
                "valkyrie",
                &f.note,
                valkyrie_context::backlog::NoteOrigin::Brief,
                crate::session::now_ms() / 1000,
            ) {
                tracing::warn!(
                    item = f.item,
                    "couldn't note the handoff on its card: {e:#}"
                );
            }
            if let Some(why) = quota {
                tracing::info!(item = f.item, why, "a chain's fresh session held");
                self.continuing.locked().remove(&f.item);
                continue;
            }
            let started = self
                .launch_item(
                    f.item,
                    &f.agent,
                    f.model.clone(),
                    true,
                    crate::dispatch::SIZE,
                    Vec::new(),
                    None,
                )
                .await;
            self.continuing.locked().remove(&f.item);
            match started {
                Ok(Reply::Session { info }) => {
                    if let Ok(s) = self.get(info.id) {
                        s.log_step(json!({
                            "trigger": Trigger::Shipped.as_str(),
                            "reason": format!("carried on from {}", f.from),
                            "action": StepAction::Continue.as_str(),
                            "offered": StepAction::Continue.as_str(),
                            "item": f.item,
                            "auto": true,
                            "policy": f.policy,
                        }));
                    }
                    tracing::info!(
                        item = f.item,
                        session = info.id,
                        "chain went to a fresh session"
                    );
                }
                Ok(_) => tracing::warn!(item = f.item, "a fresh chain session gave no session"),
                Err(e) => {
                    tracing::warn!(item = f.item, "couldn't start a fresh chain session: {e:#}")
                }
            }
        }
    }
}

/// Why a continue happened, for the session's event log.
fn reason(trigger: Trigger, from: u32) -> String {
    match trigger {
        Trigger::Review => format!("#{from} waits on review"),
        _ => format!("#{from} shipped"),
    }
}

/// What the fresh session's brief carries from the one it takes over from: the
/// items it did and its last wrap (#354).
fn fresh_note(session: &Session, shipped: &Item, done: usize) -> String {
    let info = session.info();
    let mut text = format!(
        "Carried on from session “{}”, which did {done} items of this chain, the last \
         #{} “{}”, and handed this one to a fresh session to keep context small.",
        info.name,
        shipped.number,
        backlog::one_line(&shipped.title)
    );
    if let Some(w) = info.wrap.filter(|w| !w.is_empty()) {
        text.push_str(&format!("\nIts last wrap: {}", w.line()));
        if !w.left.is_empty() {
            text.push_str(&format!("\nLeft: {}", w.left.join(", ")));
        }
    }
    text
}

#[cfg(all(test, unix))]
mod tests {
    use crate::context::{AS_CALLER, Caller};
    use crate::lock::Locked;
    use crate::work::{Pr, PrLookup};
    use std::path::Path;
    use std::process::Command;
    use std::sync::Arc;
    use valkyrie_context::project;
    use valkyrie_proto::{
        DecisionKind, DecisionStatus, ItemChange, ItemStatus, NewItem, Reply, ReviewAction, Size,
        SpawnSpec, StepAction,
    };

    /// A chain of pieces under one parent. Twice the user says "next" after a
    /// piece ships, and a `continue` policy is proposed. Accepted, the third
    /// item in one session goes to a fresh session with a handoff note, and a
    /// second session carries on to its next piece itself, kept off the ready
    /// watcher meanwhile.
    #[tokio::test]
    async fn going_on_twice_learns_a_continue_that_takes_the_next_piece() {
        let dir = std::env::temp_dir().join(format!("valkyrie-chain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let ok = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "start"]);
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        crate::extract::set_mode(&registry.host.context_dir, valkyrie_proto::AutoMode::Off)
            .unwrap();
        registry.supervisor.locked().context_on = Some(|| true);
        registry.dispatch.locked().max = Some(3);
        *crate::backlog::AGENT_STANDIN.locked() = Some(vec!["sleep".into(), "30".into()]);
        AS_CALLER.with(|cell| {
            *cell.borrow_mut() = Some(Box::new(|| Caller {
                agent: None,
                session: None,
                bridge: false,
                desktop: false,
            }))
        });
        let add = |title: &str, parent: Option<u32>| {
            let b = registry.backlog.locked();
            let new = NewItem {
                title: title.into(),
                cwd: Some(repo.clone()),
                parent,
                ..Default::default()
            };
            let item = b.add(&new, "human", 1).unwrap();
            let open = ItemChange::Status {
                status: ItemStatus::Open,
            };
            b.change(item.id, &open, 1).unwrap();
            item.id
        };
        let parent = add("the plan", None);
        let pieces: Vec<u32> = (1..=6)
            .map(|n| add(&format!("piece {n}"), Some(parent)))
            .collect();
        let agent = || {
            let spec = SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                cwd: Some(repo.clone()),
                name: None,
                size: Size { cols: 40, rows: 10 },
                env: Vec::new(),
                worktree: None,
                hidden: false,
                ..Default::default()
            };
            let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
                panic!("no session");
            };
            let s = registry.get(info.id).unwrap();
            s.as_agent("claude");
            s
        };
        let lookup: PrLookup = Arc::new(|_, pr| Pr::merged(pr));
        // `s` takes `piece` with a PR, which merges: the item ships.
        let ship = |s: &crate::session::Session, piece: u32| {
            let url = format!("https://github.com/o/r/pull/{piece}");
            registry
                .backlog
                .locked()
                .taken(
                    piece,
                    s.info().id,
                    registry.boot,
                    &[],
                    None,
                    Some(&url),
                    None,
                    1,
                )
                .unwrap();
        };
        let mut sent = 10;
        let mut hook = |s: &Arc<crate::session::Session>, event: &str, prompt: &str| {
            sent += 1;
            s.hook(
                "claude",
                sent,
                serde_json::json!({"hook_event_name": event, "prompt": prompt}),
            )
        };
        let root = project::root(&repo);
        let policies = || {
            registry
                .context
                .locked()
                .load(&root)
                .into_iter()
                .filter(|d| d.kind == DecisionKind::Policy)
                .collect::<Vec<_>>()
        };

        let one = agent();
        for (n, &piece) in pieces[..2].iter().enumerate() {
            assert!(one.resting());
            ship(&one, piece);
            assert_eq!(registry.ship_merged_prs(lookup.clone()).await, 1);
            // No policy: the wrap-up named the next piece; "next" counts.
            let heard = hook(&one, "UserPromptSubmit", "next");
            let named = heard.chain.expect("the wrap-up named no next piece");
            registry.user_continued(&one, named);
            hook(&one, "Stop", "");
            assert_eq!(policies().len(), n, "proposed after {} ships", n + 1);
        }
        // Said again with nothing named since, it counts for nothing.
        assert!(hook(&one, "UserPromptSubmit", "next").chain.is_none());
        hook(&one, "Stop", "");

        let proposed = policies();
        assert_eq!(proposed[0].status, DecisionStatus::Proposed);
        assert!(
            proposed[0]
                .body
                .starts_with("template: continue\non: shipped")
        );
        let now = crate::session::now_ms() / 1000;
        registry
            .context
            .locked()
            .review(
                &root,
                proposed[0].id,
                &ReviewAction::Accept,
                None,
                None,
                now,
            )
            .unwrap();

        // Its third item: the next piece goes to a fresh session.
        ship(&one, pieces[2]);
        assert_eq!(registry.ship_merged_prs(lookup.clone()).await, 1);
        assert!(registry.continuing().contains(&pieces[3]));
        registry.dispatch_tick().await;
        let fourth = registry.backlog.locked().get(pieces[3]).unwrap();
        assert!(
            !fourth.sessions.is_empty(),
            "no fresh session on the fourth piece"
        );
        assert!(
            fourth
                .notes
                .iter()
                .any(|n| n.text.starts_with("Carried on from session")),
            "{:?}",
            fourth.notes
        );
        assert!(!registry.continuing().contains(&pieces[3]));

        // Another session's first item: it carries on to the next piece itself,
        // which the ready watcher leaves to it.
        let two = agent();
        ship(&two, pieces[4]);
        assert_eq!(registry.ship_merged_prs(lookup.clone()).await, 1);
        assert!(registry.continuing().contains(&pieces[5]));
        registry.dispatch_tick().await;
        let offered = registry.dispatch.locked().pending();
        assert!(offered.iter().all(|o| o.item != pieces[5]), "{offered:?}");
        let answers = registry.context.locked().steps(&root, now + 1);
        let continues: Vec<_> = answers
            .iter()
            .filter(|r| r.taken == StepAction::Continue)
            .map(|r| r.policy.is_some())
            .collect();
        assert_eq!(continues, [false, false, true, true]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Phase 2 (#366). Quiet until chain-continue's own policy runs here. Then a
    /// session whose PR goes green is told on its next prompt of the sibling that
    /// doesn't wait on it, not the one after it, and "next" from two such
    /// sessions proposes the `review` policy, once that policy has taken three
    /// pieces. Accepted, a resting session is told to start the piece, which the
    /// ready watcher leaves to it. A PR left in review stays the session's merge
    /// move until it merges.
    #[tokio::test]
    async fn going_on_while_in_review_learns_a_policy_that_takes_an_independent_piece() {
        use crate::work::Pr;
        use std::collections::HashSet;
        use std::sync::Mutex;
        use valkyrie_context::policy::Trigger;
        use valkyrie_context::steps;
        use valkyrie_proto::NewDecision;

        let dir = std::env::temp_dir().join(format!("valkyrie-chain2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let ok = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "start"]);
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        crate::extract::set_mode(&registry.host.context_dir, valkyrie_proto::AutoMode::Off)
            .unwrap();
        registry.supervisor.locked().context_on = Some(|| true);
        registry.dispatch.locked().max = Some(3);
        AS_CALLER.with(|cell| {
            *cell.borrow_mut() = Some(Box::new(|| Caller {
                agent: None,
                session: None,
                bridge: false,
                desktop: false,
            }))
        });
        let add = |title: &str, parent: Option<u32>, after: &[u32]| {
            let b = registry.backlog.locked();
            let new = NewItem {
                title: title.into(),
                cwd: Some(repo.clone()),
                parent,
                blocked_by: after.to_vec(),
                ..Default::default()
            };
            let item = b.add(&new, "human", 1).unwrap();
            let open = ItemChange::Status {
                status: ItemStatus::Open,
            };
            b.change(item.id, &open, 1).unwrap();
            item.id
        };
        let parent = add("the plan", None, &[]);
        let a = add("piece a", Some(parent), &[]);
        // #after waits on a: never started while a's PR is in review.
        let after = add("after a", Some(parent), &[a]);
        let b = add("piece b", Some(parent), &[]);
        let spawn = || {
            let spec = SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                cwd: Some(repo.clone()),
                name: None,
                size: Size { cols: 40, rows: 10 },
                env: Vec::new(),
                worktree: None,
                hidden: false,
                ..Default::default()
            };
            let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
                panic!("no session");
            };
            registry.get(info.id).unwrap()
        };
        let agent = || {
            let s = spawn();
            s.as_agent("claude");
            s
        };
        let url = |piece: u32| format!("https://github.com/o/r/pull/{piece}");
        let merged: Arc<Mutex<HashSet<String>>> = Arc::default();
        let lookup: PrLookup = {
            let merged = merged.clone();
            Arc::new(move |_, pr| {
                if merged.lock().unwrap().contains(pr) {
                    return Pr::merged(pr);
                }
                Pr::Open {
                    url: pr.into(),
                    failed: Vec::new(),
                    conflicts: None,
                    head: String::new(),
                    settled: true,
                    author: String::new(),
                }
            })
        };
        // `s` takes `piece`, with a PR open on it, each take a second later.
        let clock = std::cell::Cell::new(1);
        let take = |s: &crate::session::Session, piece: u32, pr: bool| {
            clock.set(clock.get() + 1);
            registry
                .backlog
                .locked()
                .taken(
                    piece,
                    s.info().id,
                    registry.boot,
                    &[],
                    None,
                    pr.then(|| url(piece)).as_deref(),
                    None,
                    clock.get(),
                )
                .unwrap();
        };
        let mut sent = 10;
        let mut hook = |s: &Arc<crate::session::Session>, event: &str, prompt: &str| {
            sent += 1;
            s.hook(
                "claude",
                sent,
                serde_json::json!({"hook_event_name": event, "prompt": prompt}),
            )
        };
        let root = project::root(&repo);
        let review_policies = || {
            registry
                .context
                .locked()
                .load(&root)
                .into_iter()
                .filter(|d| d.kind == DecisionKind::Policy && d.body.contains("on: review"))
                .collect::<Vec<_>>()
        };
        let now = crate::session::now_ms() / 1000;
        let accept = |id: u32| {
            registry
                .context
                .locked()
                .review(&root, id, &ReviewAction::Accept, None, None, now)
                .unwrap();
        };

        // No chain-continue policy here: a green PR names nothing.
        let one = agent();
        take(&one, a, true);
        registry.ship_merged_prs(lookup.clone()).await;
        assert!(one.take_merged().is_empty());
        registry.in_review.locked().clear();

        // Chain-continue's policy, which has taken three pieces itself.
        let shipped = registry
            .context
            .locked()
            .decide(
                &NewDecision {
                    cwd: root.clone(),
                    title: "continue".into(),
                    body: "template: continue\non: shipped".into(),
                    kind: DecisionKind::Policy,
                    propose: true,
                    supersedes: None,
                    review_every: None,
                    session: None,
                    scope: None,
                },
                Default::default(),
                now,
            )
            .unwrap()
            .id;
        accept(shipped);
        for n in 0..3 {
            let record = steps::Record {
                at: now - 10 + n,
                session: format!("after #{}", 90 + n),
                trigger: Trigger::Shipped,
                offered: StepAction::Continue,
                taken: StepAction::Continue,
                pr: url(90 + n as u32),
                policy: Some(shipped),
                features: None,
                via: steps::Via::Item,
            };
            registry
                .context
                .locked()
                .record_step(&root, &record, now)
                .unwrap();
        }

        // Green: b is named on the next prompt, not the piece after a; and once.
        registry.ship_merged_prs(lookup.clone()).await;
        let news = one.take_merged();
        assert_eq!(news.len(), 1, "{news:?}");
        let b_number = registry.backlog.locked().get(b).unwrap().number;
        assert!(
            news[0].contains(&format!("#{b_number} “piece b”, doesn't wait on it")),
            "{news:?}"
        );
        registry.ship_merged_prs(lookup.clone()).await;
        assert!(one.take_merged().is_empty(), "named twice");
        let heard = hook(&one, "UserPromptSubmit", "next");
        registry.user_continued(&one, heard.chain.expect("nothing named"));
        hook(&one, "Stop", "");
        assert!(review_policies().is_empty(), "proposed after one");

        // It takes b; a's PR stays its merge, apart from the row's own PR.
        take(&one, b, false);
        registry.ship_merged_prs(lookup.clone()).await;
        assert_eq!(one.waiting_prs(), [url(a)]);
        assert_eq!(one.pr_url(), None);

        // A second session's green PR, the same answer: proposed.
        let c = add("piece c", Some(parent), &[]);
        let d = add("piece d", Some(parent), &[]);
        let two = agent();
        take(&two, c, true);
        registry.ship_merged_prs(lookup.clone()).await;
        assert!(two.take_merged()[0].contains("“piece d”"));
        let heard = hook(&two, "UserPromptSubmit", "keep going");
        registry.user_continued(&two, heard.chain.expect("nothing named"));
        hook(&two, "Stop", "");
        let proposed = review_policies();
        assert_eq!(proposed.len(), 1);
        assert!(
            proposed[0]
                .body
                .starts_with("template: continue\non: review"),
            "{}",
            proposed[0].body
        );
        accept(proposed[0].id);

        // Accepted: a resting session on a green PR is told to start the piece,
        // which the ready watcher leaves to it.
        let e = add("piece e", Some(parent), &[]);
        let three = agent();
        // A shell it opened, first on the item, is passed over (backlog #645).
        let shell = spawn();
        shell.driven_by("claude");
        take(&shell, d, true);
        take(&three, d, true);
        assert!(three.resting());
        registry.ship_merged_prs(lookup.clone()).await;
        assert!(registry.continuing().contains(&e), "e not handed on");
        assert!(three.take_merged().is_empty(), "typed, not saved");
        let steps = |s: &crate::session::Session| {
            let log = dir.join(format!("state/sessions/{}.events.jsonl", s.key()));
            let log = std::fs::read_to_string(log).unwrap_or_default();
            log.contains("\"trigger\":\"review\"")
        };
        assert!(steps(&three) && !steps(&shell), "handed to the shell");
        registry.dispatch_tick().await;
        let offered = registry.dispatch.locked().pending();
        assert!(offered.iter().all(|o| o.item != e), "{offered:?}");
        let answers = registry.context.locked().steps(&root, now + 1);
        let review: Vec<bool> = answers
            .iter()
            .filter(|r| r.trigger == Trigger::Review)
            .map(|r| r.policy.is_some())
            .collect();
        assert_eq!(review, [false, false, true]);

        // a merges: its move goes, and the session carries on with b, not on to
        // the piece a's ship freed.
        merged.lock().unwrap().insert(url(a));
        registry.ship_merged_prs(lookup.clone()).await;
        assert!(one.waiting_prs().is_empty());
        assert!(!registry.continuing().contains(&after), "went on past b");
        let _ = &two;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
