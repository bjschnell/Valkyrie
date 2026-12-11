//! Chain-continue (backlog #363, doc 15 G2): what a session is told comes next
//! when its item ships. With no `continue` policy, the wrap-up names the next
//! ready piece of its chain, and the session stops. A short "next" or "keep
//! going" from the user then counts toward the policy (ADR-0019 §3, decision
//! #23). With the policy accepted, the session takes the piece itself, unless the
//! week's quota is past `quota_hold`. Every [`chain::PER_SESSION`]th item goes to
//! a fresh session with its brief and the last wrap.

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
    /// The item that shipped, by number.
    pub shipped: u32,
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
        let launching = self.launching.locked().clone();
        let continuing = self.continuing();
        let busy: HashSet<u32> = items
            .iter()
            .filter(|i| {
                launching.contains(&i.id)
                    || continuing.contains(&i.id)
                    || !self.holders(i, None).is_empty()
            })
            .map(|i| i.id)
            .collect();
        let next = match chain::next(shipped, &items, &busy) {
            Next::End => return backlog::merged_own(url, Some(shipped), &After::Stop),
            Next::Waits(piece, on) => {
                return backlog::merged_own(url, Some(shipped), &After::Waits(piece, on));
            }
            Next::Ready(next) => next,
        };
        let id = session.info().id;
        let decisions = self.context.locked().load(root);
        let policy = policy::step_policy(&decisions, StepAction::Continue, Trigger::Shipped)
            .filter(|_| typing);
        let Some(policy) = policy else {
            session.name_next(Named {
                shipped: shipped.number,
                pr: url.to_owned(),
                root: root.to_owned(),
            });
            return backlog::merged_own(url, Some(shipped), &After::Named(next));
        };
        let now = crate::session::now_ms() / 1000;
        let held =
            crate::quota::held_back(self.quota.borrow().as_deref(), crate::quota::hold(), now);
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
            self.record_continue(root, &session.key(), shipped.number, url, Some(policy));
            return backlog::merged_own(url, Some(shipped), &After::Fresh(next));
        }
        self.continuing.locked().insert(next.id, Instant::now());
        session.log_step(fields);
        self.record_continue(root, &session.key(), shipped.number, url, Some(policy));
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

    /// The user said to go on after a wrap-up that named the next piece: a
    /// `continue` taken, toward a policy (ADR-0019 §3).
    pub(crate) fn user_continued(&self, session: &Session, named: Named) {
        tracing::info!(
            session = session.info().id,
            shipped = named.shipped,
            "user went on"
        );
        session.log_step(json!({
            "trigger": Trigger::Shipped.as_str(),
            "reason": format!("#{} shipped", named.shipped),
            "action": StepAction::Continue.as_str(),
            "offered": StepAction::Continue.as_str(),
            "auto": false,
        }));
        self.record_continue(&named.root, &session.key(), named.shipped, &named.pr, None);
    }

    /// Records a continue in the project's `supervisor.jsonl`, by the item that
    /// shipped, so two ships in one long session are two answers. The user's
    /// may make a policy worth proposing.
    fn record_continue(&self, root: &Path, key: &str, shipped: u32, pr: &str, by: Option<u32>) {
        let root = valkyrie_context::project::root(root);
        let now = crate::session::now_ms() / 1000;
        let record = steps::Record {
            at: now,
            session: format!("after #{shipped}"),
            trigger: Trigger::Shipped,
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
            };
            let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
                panic!("no session");
            };
            let s = registry.get(info.id).unwrap();
            s.driven_by("claude");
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
}
