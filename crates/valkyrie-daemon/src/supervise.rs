//! Supervisor proposals (ADR-0019 §2): for each flag the PR poll raises on an idle
//! session, one step from a fixed list, offered on the session's queue row until
//! the user takes it or the session moves on. A conflicting pull request gets
//! `merge-base`; a red one gets `rerun` when every failed check is a known flake,
//! else `ci-fix` (the flake call: `valkyrie_context::flake`'s rules, then the
//! model for what they can't place, never with `valk decisions auto off`). `leave`
//! drops the offer and keeps the flag.
//!
//! Each answer is recorded in the project's `supervisor.jsonl` (ADR-0019 §3).
//! Once the user has taken the same step on the same trigger in two sessions, a
//! `policy` for it is proposed; accepted, the step runs without asking, unless the
//! Context setting is off, and its outcome is measured for `valk decisions
//! health`. Past `quota_hold` no policy wakes an agent: the step is shown as held
//! until the quota resets (backlog #306). `valk supervise off` stops all of it. Nothing reaches an agent but a
//! fixed template.

use crate::Registry;
use crate::context::Peer;
use crate::lock::Locked;
use crate::work::{Check, GH_TIMEOUT, Pr};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use valkyrie_context::flake::{self, Bug, Failure, Verdict};
use valkyrie_context::flaketree::{self, Features};
use valkyrie_context::policy::{self, Trigger};
use valkyrie_context::{outcome, project, steps};
use valkyrie_proto::{
    AutoMode, DecisionKind, Flag, Item, ItemKind, ItemStatus, NewDecision, NoWindow, PrState,
    Provenance, QuotaHeld, Reply, SessionId, Step, StepAction, SupervisorEntry,
};

/// Flake calls asked of the model per hour, at most.
const PER_HOUR: usize = 6;
const MODEL_TIMEOUT: Duration = Duration::from_secs(90);
/// Longest a failed job's log is read for (it can be large).
const LOG_TIMEOUT: Duration = Duration::from_secs(30);
/// The tail of a failed log that's kept: panics and failed tests are at the end.
const LOG_KEEP: usize = 20_000;

/// The work a flagged pull request belongs to: a backlog item's, or a session's
/// branch with no item behind it (backlog #80).
#[derive(Debug, Clone)]
pub(crate) struct Watched {
    /// The item, when the PR was read from one.
    pub(crate) item: Option<u32>,
    /// Where git and `gh` run for its steps: the checkout.
    pub(crate) dir: PathBuf,
    pub(crate) branch: String,
    /// The repository, for its open bugs.
    pub(crate) project: Option<PathBuf>,
}

impl Watched {
    pub(crate) fn of_item(item: &Item) -> Self {
        let dir = item
            .checkout
            .clone()
            .filter(|p| p.is_dir())
            .or_else(|| item.project.clone())
            .unwrap_or_else(std::env::temp_dir);
        Self {
            item: Some(item.id),
            branch: item
                .branch
                .clone()
                .or_else(|| crate::work::current_branch(&dir))
                .unwrap_or_default(),
            dir,
            project: item.project.clone(),
        }
    }

    /// How its pull request was found, for `supervisor.jsonl`.
    fn via(&self) -> steps::Via {
        match self.item {
            Some(_) => steps::Via::Item,
            None => steps::Via::Branch,
        }
    }
}

/// What the supervisor offers on one flagged session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Offer {
    /// The transition the flag raised; anything newer means it moved on.
    seq: u64,
    reason: String,
    pr: String,
    step: Option<Step>,
    /// What taking the step needs.
    project: PathBuf,
    branch: String,
    base: Option<String>,
    failed: Vec<Check>,
    head: String,
    /// What the flake call read, kept with the answer as a labelled example.
    features: Option<Features>,
    /// How the pull request was found: from an item, or the session's branch.
    via: steps::Via,
}

impl Offer {
    /// The watcher's flag it answers: a conflict, when there's one, comes first.
    fn trigger(&self) -> Trigger {
        if self.base.is_some() {
            Trigger::Conflicting
        } else {
            Trigger::Red
        }
    }
}

/// A step a policy took, until the PR poll can say how it turned out.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Taken {
    policy: u32,
    trigger: Trigger,
    pr: String,
    root: PathBuf,
    /// The session's key, for the outcome.
    session: String,
    via: steps::Via,
    /// The session's prompts before the step, and whether the step typed one.
    prompts: u64,
    typed: bool,
    /// When, in ms since the epoch: it outlives an upgrade.
    at: u64,
}

impl Taken {
    /// The number of the step's own prompt, or of the last before it when it
    /// typed none: one the user typed after it overrides the step.
    fn own(&self) -> u64 {
        self.prompts + u64::from(self.typed)
    }
}

/// How long a policy's step waits for the poll to judge it before it's let go.
const JUDGE_WITHIN: Duration = Duration::from_secs(24 * 3600);

/// What the next daemon image is told of the supervisor's steps. Older images sent
/// fewer of these.
#[cfg_attr(windows, allow(dead_code))]
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct SavedSteps {
    /// The steps offered on flagged sessions (backlog #693).
    offers: Vec<(SessionId, Offer)>,
    /// What policies did, so none does it again (backlog #704).
    automatic: Vec<(String, StepAction, String)>,
    /// Policies' steps the poll hasn't judged yet (backlog #704).
    taken: Vec<(SessionId, Taken)>,
    /// Items a launch policy started, so none starts one again (backlog #708).
    launched: Vec<u32>,
    /// The failed checks steps dealt with (backlog #800).
    answered: HashMap<String, Answered>,
}

/// The failed checks of a pull request steps dealt with on its newest commit, by
/// their links. A check that runs again gets a new link, so until then a read that
/// shows one of these shows the failure a step already answered (backlog #800).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Answered {
    head: String,
    /// By any step.
    checks: HashSet<String>,
    /// By a rerun: a new result is on its way.
    reran: HashSet<String>,
}

#[cfg(unix)]
impl crate::Registry {
    /// What policies did and what's offered, for the next daemon image. Takes the
    /// dispatch and supervisor locks, one after the other: call it before
    /// `sessions` is locked.
    pub(crate) fn save_steps(&self) -> SavedSteps {
        let launched = self.dispatch.locked().launched();
        SavedSteps {
            launched,
            ..self.supervisor.locked().save_steps()
        }
    }

    pub(crate) fn restore_steps(&self, mut saved: SavedSteps) {
        let launched = std::mem::take(&mut saved.launched);
        self.dispatch.locked().restore_launched(launched);
        self.supervisor.locked().restore_steps(saved);
    }
}

/// What the poll's read says about a step a policy took.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Judged {
    /// Not yet: the agent is still at it, or CI or mergeability isn't settled.
    Wait,
    /// The outcome, and how it was seen.
    Outcome { overridden: bool, how: &'static str },
    /// Nothing to measure: the session's gone, the problem's still there, or it
    /// took too long.
    Drop,
}

/// Judges a step a policy took from the session's prompts and state and the PR
/// as the poll read it. Handled: the next settled read is clean (or the PR merged
/// or closed). Overridden: the user prompted the session before that.
/// `typed`: whether the user typed a prompt after the step's own. One they
/// didn't (a task notification) is just another turn for the agent (#367).
pub(crate) fn judge(
    taken: &Taken,
    exited: bool,
    prompts: u64,
    typed: bool,
    resting: bool,
    pr: &Pr,
) -> Judged {
    let own = taken.own();
    let since = Duration::from_millis(crate::session::now_ms().saturating_sub(taken.at));
    if exited || since > JUDGE_WITHIN {
        return Judged::Drop;
    }
    if typed {
        return Judged::Outcome {
            overridden: true,
            how: "prompt",
        };
    }
    // The step's own prompt not heard yet, or the agent still on it.
    if prompts < own || !resting {
        return Judged::Wait;
    }
    match pr {
        Pr::Merged { .. } | Pr::Closed { .. } => Judged::Outcome {
            overridden: false,
            how: "merged or closed",
        },
        Pr::Open { settled: false, .. } | Pr::None | Pr::Unknown => Judged::Wait,
        Pr::Open {
            failed, conflicts, ..
        } => {
            let clean = match taken.trigger {
                Trigger::Conflicting => conflicts.is_none(),
                Trigger::Red => failed.is_empty(),
                // A launch or a continue isn't judged by a pull request.
                Trigger::Ready | Trigger::Shipped | Trigger::Review | Trigger::Clear => true,
            };
            if clean {
                Judged::Outcome {
                    overridden: false,
                    how: "watcher",
                }
            } else {
                Judged::Drop
            }
        }
    }
}

/// The offers, the reruns done and the model's budget.
#[derive(Default)]
pub(crate) struct Supervisor {
    offers: HashMap<SessionId, Offer>,
    /// Flags whose step an upgrade cut short, by session with the transition that
    /// raised them: the next poll works it out again (backlog #693).
    unfinished: HashMap<SessionId, u64>,
    /// The PR head each pull request was last rerun at: once per head.
    reruns: HashMap<String, String>,
    path: PathBuf,
    calls: VecDeque<Instant>,
    /// What policies did (pull request, step, head): once each, so a step that
    /// didn't fix it goes back to the user instead of running again.
    automatic: HashSet<(String, StepAction, String)>,
    /// Steps policies took, by session, until the poll judges them.
    taken: HashMap<SessionId, Taken>,
    /// By pull request.
    answered: HashMap<String, Answered>,
    /// Reads the Context setting; tests set their own.
    pub(crate) context_on: Option<fn() -> bool>,
    /// Reads a run's attempt number (`run_attempt`); tests set their own.
    pub(crate) attempt: Option<fn(&Path, u64) -> u32>,
    /// Branches `gh` found no pull request for, or only a merged or closed one,
    /// by repository and branch: the commit they were at and when, so an idle
    /// session's branch isn't asked about every poll (`branches`, backlog #115).
    pub(crate) quiet: HashMap<(PathBuf, String), (String, Instant)>,
    /// Pull requests the branch watch read open since this daemon started: one
    /// it then reads merged is news to tell its agents (backlog #121), once. One
    /// first read merged merged before anyone was watching.
    pub(crate) open_seen: HashSet<String>,
}

impl Supervisor {
    pub(crate) fn load(path: PathBuf) -> Self {
        let reruns = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self {
            reruns,
            path,
            ..Self::default()
        }
    }

    /// The steps offered and taken, for the next daemon image.
    #[cfg(unix)]
    fn save_steps(&self) -> SavedSteps {
        SavedSteps {
            offers: self.offers.iter().map(|(id, o)| (*id, o.clone())).collect(),
            automatic: self.automatic.iter().cloned().collect(),
            taken: self.taken.iter().map(|(id, t)| (*id, t.clone())).collect(),
            launched: Vec::new(),
            answered: self.answered.clone(),
        }
    }

    #[cfg(unix)]
    fn restore_steps(&mut self, saved: SavedSteps) {
        self.unfinished = saved
            .offers
            .iter()
            .filter(|(_, o)| o.step.is_none())
            .map(|(id, o)| (*id, o.seq))
            .collect();
        self.offers = saved.offers.into_iter().collect();
        self.automatic = saved.automatic.into_iter().collect();
        self.taken = saved.taken.into_iter().collect();
        self.answered = saved.answered;
    }

    fn save(&self) {
        let write = || -> Result<()> {
            let text = serde_json::to_vec_pretty(&self.reruns)?;
            let tmp = self.path.with_extension("tmp");
            std::fs::write(&tmp, text)?;
            std::fs::rename(&tmp, &self.path)?;
            Ok(())
        };
        if let Err(e) = write() {
            tracing::warn!("couldn't save the reruns: {e:#}");
        }
    }

    /// Whether the supervisor runs: `valk supervise off` leaves a file saying not.
    pub(crate) fn on(&self) -> bool {
        !self.off_file().exists()
    }

    fn off_file(&self) -> PathBuf {
        self.path.with_file_name("supervise-off")
    }

    pub(crate) fn set_on(&mut self, on: bool) -> Result<()> {
        let file = self.off_file();
        if on {
            match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(e).with_context(|| format!("remove {}", file.display()));
                }
                _ => {}
            }
        } else {
            std::fs::write(&file, "off\n").with_context(|| format!("write {}", file.display()))?;
            self.offers.clear();
        }
        Ok(())
    }

    fn rerun_spent(&self, pr: &str, head: &str) -> bool {
        !head.is_empty() && self.reruns.get(pr).is_some_and(|h| h == head)
    }

    /// `action` was taken on these failures of `pr` at `head`.
    fn answer(&mut self, pr: &str, head: &str, failed: &[Check], action: StepAction) {
        let a = self.answered.entry(pr.to_owned()).or_default();
        if a.head != head {
            *a = Answered {
                head: head.to_owned(),
                ..Answered::default()
            };
        }
        let links = || {
            failed
                .iter()
                .map(|c| c.url.clone())
                .filter(|u| !u.is_empty())
        };
        a.checks.extend(links());
        if action == StepAction::Rerun {
            a.reran.extend(links());
        }
    }

    /// Whether a step already dealt with every one of these failures; `reran`: with a
    /// rerun, whose new result isn't in yet.
    fn answered(&self, pr: &str, head: &str, failed: &[Check], reran: bool) -> bool {
        let Some(a) = self.answered.get(pr).filter(|a| a.head == head) else {
            return false;
        };
        let links = if reran { &a.reran } else { &a.checks };
        !failed.is_empty() && failed.iter().all(|c| links.contains(&c.url))
    }

    /// Room for one more model call this hour; takes it.
    pub(crate) fn room(&mut self) -> bool {
        let hour = Duration::from_secs(3600);
        while self.calls.front().is_some_and(|t| t.elapsed() > hour) {
            self.calls.pop_front();
        }
        let room = self.calls.len() < PER_HOUR;
        if room {
            self.calls.push_back(Instant::now());
        }
        room
    }
}

/// What the flake call reads about a red pull request (gathered by `gather`).
#[derive(Debug, Default)]
pub(crate) struct Signals {
    pub failures: Vec<Failure>,
    /// The files the pull request changes.
    pub changed: Vec<String>,
}

/// The step for a flag, apart from the model: conflicting merges the base in
/// (CI on a conflicting branch says little); red reruns when the rules call every
/// failure a flake, unless this head was rerun already, and fixes CI when one is
/// real. `None`: the rules can't say.
pub(crate) fn pick(conflicts: bool, verdict: &Verdict, rerun_spent: bool) -> Option<Step> {
    if conflicts {
        return Some(Step {
            action: StepAction::MergeBase,
            why: "the branch conflicts with its base".into(),
            alt: None,
            held: None,
        });
    }
    Some(match verdict {
        Verdict::Rerun(why) if rerun_spent => Step {
            action: StepAction::CiFix,
            why: format!("{why}, but this commit was rerun once already"),
            alt: None,
            held: None,
        },
        Verdict::Rerun(why) => Step {
            action: StepAction::Rerun,
            why: why.clone(),
            alt: Some(StepAction::CiFix),
            held: None,
        },
        Verdict::CiFix(why) => Step {
            action: StepAction::CiFix,
            why: why.clone(),
            alt: None,
            held: None,
        },
        Verdict::Unsure => return None,
    })
}

/// The step for a red pull request whose failures are all checks cancelled before
/// they ran (#465), `reruns` of them asked for on this push: another rerun, or,
/// past [`policy::CI_RERUN_LIMIT`], ci-fix for the user to take or leave.
pub(crate) fn cancelled_step(reruns: u32) -> Step {
    if reruns >= policy::CI_RERUN_LIMIT {
        return Step {
            action: StepAction::CiFix,
            why: format!(
                "every failed check was cancelled before it ran, and they were rerun {reruns} \
                 times on this push"
            ),
            alt: None,
            held: None,
        };
    }
    Step {
        action: StepAction::Rerun,
        why: "every failed check was cancelled before it ran (no runner, say)".into(),
        alt: Some(StepAction::CiFix),
        held: None,
    }
}

/// Whether the repository's `ci: gh` takes `action` on `trigger` without asking:
/// ci-fix on a red pull request, and a rerun when its failures are all cancelled
/// checks (`cancelled`), whose ci-fix past the reruns is the user's (#465).
fn ci_gh_takes(action: StepAction, trigger: Trigger, cancelled: bool) -> bool {
    match (action, trigger) {
        (StepAction::CiFix, Trigger::Red) => !cancelled,
        (StepAction::Rerun, Trigger::Red) => cancelled,
        _ => false,
    }
}

/// Whether every failed check is a GitHub Actions run, so `rerun` could work.
fn rerunnable(failed: &[Check]) -> bool {
    !failed.is_empty() && failed.iter().all(|c| c.run.is_some())
}

impl Registry {
    /// Whether the failures `pr` shows aren't to be acted on yet: its other checks
    /// still run (`Watching::early`), or these were rerun and the new result isn't in
    /// (backlog #800). Never for a conflict.
    pub(crate) fn too_early(&self, url: &str, pr: &Pr) -> bool {
        let Pr::Open {
            failed,
            conflicts: None,
            head,
            ..
        } = pr
        else {
            return false;
        };
        if failed.is_empty() {
            return false;
        }
        let now = crate::context::now_secs();
        self.watching.locked().early(url, now)
            || (self.supervisor.locked()).answered(url, head, failed, true)
    }

    /// After the poll flagged `session` at `seq` about `work`'s pull request:
    /// works out the step to offer, and offers it.
    pub(crate) async fn offer_step(
        &self,
        work: &Watched,
        session: SessionId,
        seq: u64,
        reason: &str,
        pr: &Pr,
    ) {
        let Pr::Open {
            url,
            failed,
            conflicts,
            head,
            ..
        } = pr
        else {
            return;
        };
        if !self.supervisor.locked().on() {
            return;
        }
        let project = work.dir.clone();
        let mut offer = Offer {
            seq,
            reason: reason.to_owned(),
            pr: url.clone(),
            step: None,
            project: project.clone(),
            branch: work.branch.clone(),
            base: conflicts.clone(),
            failed: failed.clone(),
            head: head.clone(),
            features: None,
            via: work.via(),
        };
        // Offers on sessions that have moved on go; this one's shown at once, its
        // step to follow, since the flake call can take a while.
        let live: HashMap<SessionId, u64> = self
            .supervisor
            .locked()
            .offers
            .keys()
            .filter_map(|&id| Some((id, self.get(id).ok()?.flag()?.0)))
            .collect();
        {
            let mut sup = self.supervisor.locked();
            sup.offers.retain(|id, o| live.get(id) == Some(&o.seq));
            sup.offers.insert(session, offer.clone());
        }
        self.host.changed.notify_one();
        // Checks cancelled before they ran say nothing of the code: no logs to read,
        // no model to ask. They're rerun up to `CI_RERUN_LIMIT` times a push,
        // counted with the stop hook's (#465), then they're the user's.
        if conflicts.is_none() && policy::only_cancelled(failed, head) {
            let root = project::root(&project);
            let reruns = self.context.locked().ci_reruns(&root, url, head);
            let step = cancelled_step(reruns);
            self.take_or_offer(work, session, seq, offer, step).await;
            return;
        }
        let spent = self.rerun_used(url, head, &project, failed).await;
        let verdict = if conflicts.is_some() {
            Verdict::Unsure
        } else if !rerunnable(failed) {
            // Nothing to rerun outside Actions: no need to read anything.
            Verdict::CiFix("a failed check isn't GitHub Actions, so it can't be rerun".into())
        } else {
            let (verdict, features) = self.flake_call(work, url, head, failed, &project).await;
            offer.features = Some(features);
            verdict
        };
        let step = pick(conflicts.is_some(), &verdict, spent).unwrap_or_else(|| Step {
            action: StepAction::CiFix,
            why: "the rules couldn't place the failure".into(),
            alt: (!spent).then_some(StepAction::Rerun),
            held: None,
        });
        self.take_or_offer(work, session, seq, offer, step).await;
    }

    /// `step` for `offer`: taken at once when a policy covers it, else shown on the
    /// session's row for the user.
    async fn take_or_offer(
        &self,
        work: &Watched,
        session: SessionId,
        seq: u64,
        mut offer: Offer,
        step: Step,
    ) {
        tracing::info!(
            item = work.item,
            session,
            via = work.via().as_str(),
            action = step.action.as_str(),
            why = step.why,
            "supervisor offers a step"
        );
        let mut step = step;
        step.held = self.step_held(session, step.action);
        if step.held.is_none()
            && let Some(policy) = self.policy_for(&offer, &step)
        {
            let key = (offer.pr.clone(), step.action, offer.head.clone());
            match self
                .run_step(session, &offer, &step, step.action, seq, Some(policy))
                .await
            {
                Ok(said) => {
                    tracing::info!(
                        item = work.item,
                        session,
                        policy,
                        said,
                        "a policy took a step"
                    );
                    let mut sup = self.supervisor.locked();
                    sup.automatic.insert(key);
                    sup.offers.remove(&session);
                    drop(sup);
                    self.host.changed.notify_one();
                    return;
                }
                // Past a limit, say: it's the user's to take.
                Err(e) => tracing::info!(session, policy, "offering the step instead: {e:#}"),
            }
        }
        offer.step = Some(step);
        let mut sup = self.supervisor.locked();
        // Only if the flag is still the one this was worked out for.
        if sup.offers.get(&session).is_some_and(|o| o.seq == seq) {
            sup.offers.insert(session, offer);
        }
        drop(sup);
        self.host.changed.notify_one();
    }

    /// Why no policy should take `action` on `session` now: it wakes the agent, and
    /// the plan's quota is past `quota_hold` (backlog #306).
    fn step_held(&self, session: SessionId, action: StepAction) -> Option<QuotaHeld> {
        if !matches!(action, StepAction::MergeBase | StepAction::CiFix) {
            return None;
        }
        let agent = self.get(session).ok()?.agent_behind().unwrap_or_default();
        self.quota_held(&agent, crate::context::now_secs())
    }

    /// Looks at the quota again for the steps offered: past the hold they say so,
    /// and once it resets the policy that would have taken one does, if its pull
    /// request still is as it was then.
    pub(crate) async fn free_held_steps(&self) {
        let offers: Vec<(SessionId, Offer, Step)> = {
            let sup = self.supervisor.locked();
            sup.offers
                .iter()
                .filter_map(|(&id, o)| Some((id, o.clone(), o.step.clone()?)))
                .collect()
        };
        for (session, offer, mut step) in offers {
            let seq = offer.seq;
            if self
                .get(session)
                .ok()
                .and_then(|s| s.flag())
                .is_none_or(|f| f.0 != seq)
            {
                continue;
            }
            let held = self.step_held(session, step.action);
            if step.held == held {
                continue;
            }
            let freed = held.is_none();
            if freed {
                match self.as_offered(&offer) {
                    // Not read this time: the next look knows.
                    None => continue,
                    Some(true) => {}
                    Some(false) => {
                        step.held = None;
                        self.show_step(session, seq, step);
                        continue;
                    }
                }
            }
            step.held = held;
            let policy = self.policy_for(&offer, &step).filter(|_| freed);
            let Some(policy) = policy else {
                self.show_step(session, seq, step);
                continue;
            };
            // Taken out while it runs, so the user can't take it too.
            {
                let mut sup = self.supervisor.locked();
                match sup.offers.get_mut(&session).filter(|o| o.seq == seq) {
                    Some(o) if o.step.is_some() => o.step = None,
                    _ => continue,
                }
            }
            match self
                .run_step(session, &offer, &step, step.action, seq, Some(policy))
                .await
            {
                Ok(said) => {
                    tracing::info!(session, policy, said, "a policy took a held step");
                    let key = (offer.pr.clone(), step.action, offer.head.clone());
                    let mut sup = self.supervisor.locked();
                    sup.automatic.insert(key);
                    sup.offers.remove(&session);
                    drop(sup);
                    self.host.changed.notify_one();
                }
                Err(e) => {
                    tracing::info!(session, policy, "offering the held step instead: {e:#}");
                    self.show_step(session, seq, step);
                }
            }
        }
    }

    /// Whether `offer`'s pull request still has the trouble it had, on the same
    /// commit; `None` when the last poll couldn't read it.
    fn as_offered(&self, offer: &Offer) -> Option<bool> {
        let watching = self.watching.locked();
        let Some((state, head)) = watching.at(&offer.pr) else {
            return Some(false);
        };
        let trouble = match offer.trigger() {
            Trigger::Conflicting => PrState::Conflicting,
            _ => PrState::Red,
        };
        (state != PrState::Unknown).then_some(state == trouble && head == offer.head)
    }

    /// Shows `step` on `session`'s row, if its flag's offer is still the one raised
    /// at `seq`.
    fn show_step(&self, session: SessionId, seq: u64, step: Step) {
        let mut sup = self.supervisor.locked();
        if let Some(o) = sup.offers.get_mut(&session).filter(|o| o.seq == seq) {
            o.step = Some(step);
        }
        drop(sup);
        self.host.changed.notify_one();
    }

    /// The tree fitted to the user's answers once there are enough, else the
    /// rules over what can be read; then the model for what neither can place
    /// (not with auto off, nor past its hourly limit). With what it read.
    async fn flake_call(
        &self,
        work: &Watched,
        url: &str,
        head: &str,
        failed: &[Check],
        project: &Path,
    ) -> (Verdict, Features) {
        let bugs = self.open_bugs(work);
        let (url, head, failed, project) = (
            url.to_owned(),
            head.to_owned(),
            failed.to_vec(),
            project.to_owned(),
        );
        let gathered = {
            let (url, project) = (url.clone(), project.clone());
            tokio::task::spawn_blocking(move || gather(&project, &url, &head, &failed))
        };
        let signals = gathered.await.unwrap_or_default();
        let features = Features::of(&signals.failures, &signals.changed, &bugs);
        let root = project::root(&project);
        let now = crate::session::now_ms() / 1000;
        let answers = steps::examples(&self.context.locked().steps(&root, now));
        if let Some(tree) = flaketree::fit(&answers)
            && let Some((is_flake, why)) = tree.predict(&features)
        {
            let verdict = if is_flake {
                Verdict::Rerun(why)
            } else {
                Verdict::CiFix(why)
            };
            return (verdict, features);
        }
        let calls: Vec<_> = signals
            .failures
            .iter()
            .map(|f| flake::call(f, &signals.changed, &bugs))
            .collect();
        let verdict = flake::verdict(&calls);
        if verdict != Verdict::Unsure {
            return (verdict, features);
        }
        let mode = crate::extract::mode(&self.host.context_dir);
        if mode == AutoMode::Off || !self.supervisor.locked().room() {
            return (Verdict::Unsure, features);
        }
        let unsure: Vec<Failure> = signals
            .failures
            .iter()
            .zip(&calls)
            .filter(|(_, c)| **c == flake::Call::Unsure)
            .map(|(f, _)| f.clone())
            .collect();
        let dir = self.host.context_dir.clone();
        let asked = tokio::task::spawn_blocking(move || {
            let prompt = flake::prompt(
                &unsure,
                &signals.changed,
                &bugs,
                valkyrie_context::extract::redact,
            );
            valkyrie_proto::ensure_private_dir(&dir)?;
            let command = valkyrie_context::model::command(flake::SYSTEM);
            let reply = valkyrie_context::model::ask(&command, &prompt, &dir, MODEL_TIMEOUT)?;
            Ok::<_, anyhow::Error>(flake::parse_reply(&reply, &bugs))
        })
        .await;
        let verdict = match asked {
            Ok(Ok(Some((true, why)))) => Verdict::Rerun(why),
            Ok(Ok(Some((false, why)))) => Verdict::CiFix(why),
            Ok(Ok(None)) => Verdict::Unsure,
            Ok(Err(e)) => {
                tracing::warn!(pr = url, "the flake call failed: {e:#}");
                Verdict::Unsure
            }
            Err(_) => Verdict::Unsure,
        };
        (verdict, features)
    }

    /// The open bugs in `work`'s repository, title and body.
    fn open_bugs(&self, work: &Watched) -> Vec<Bug> {
        let items = self.backlog.locked().load();
        items
            .into_iter()
            .filter(|i| {
                i.kind == ItemKind::Bug
                    && matches!(i.status, ItemStatus::Open | ItemStatus::Proposed)
                    && i.project == work.project
            })
            .map(|i| (i.id, format!("{}\n{}", i.title, i.body)))
            .collect()
    }

    /// The transition that raised the flag `session` still shows for `reason`, when
    /// an upgrade cut its step short; once, for the caller to work it out.
    pub(crate) fn unfinished_offer(
        &self,
        session: &crate::session::Session,
        reason: &str,
    ) -> Option<u64> {
        let (seq, _) = session.flag().filter(|(_, r)| r == reason)?;
        let id = session.info().id;
        let mut sup = self.supervisor.locked();
        if sup.unfinished.get(&id) != Some(&seq) {
            return None;
        }
        sup.unfinished.remove(&id)
    }

    /// The flag `session` shows, with its offer, for its queue row.
    pub(crate) fn flag_of(&self, session: &crate::session::Session, id: SessionId) -> Option<Flag> {
        if let Some(flag) = self.conflict_flag(session, id) {
            return Some(flag);
        }
        let (seq, reason) = session.flag()?;
        let sup = self.supervisor.locked();
        let offer = sup.offers.get(&id).filter(|o| o.seq == seq);
        Some(Flag {
            reason,
            pr: offer.map(|o| o.pr.clone()).unwrap_or_default(),
            seq,
            step: offer.and_then(|o| o.step.clone()),
            working: offer.is_some_and(|o| o.step.is_none()),
            conflict: None,
        })
    }

    /// Whether `pr`'s rerun at `head` is spent: the supervisor reran
    /// it, or a failed check's run is past its first attempt, so someone already
    /// did (an agent following ci-fix's text, or the user). The latter is kept as
    /// spent too, so `gh` isn't asked again for this head.
    async fn rerun_used(&self, pr: &str, head: &str, dir: &Path, failed: &[Check]) -> bool {
        let attempt = {
            let sup = self.supervisor.locked();
            if sup.rerun_spent(pr, head) {
                return true;
            }
            sup.attempt.unwrap_or(run_attempt)
        };
        let mut runs: Vec<u64> = failed.iter().filter_map(|c| c.run).collect();
        runs.sort_unstable();
        runs.dedup();
        if runs.is_empty() || head.is_empty() {
            return false;
        }
        let dir = dir.to_owned();
        let rerun = tokio::task::spawn_blocking(move || runs.iter().any(|&r| attempt(&dir, r) > 1))
            .await
            .unwrap_or(false);
        if rerun {
            let mut sup = self.supervisor.locked();
            sup.reruns.insert(pr.to_owned(), head.to_owned());
            sup.save();
        }
        rerun
    }

    /// `ClientMsg::TakeStep`: the user only, on a session still showing the flag
    /// the step was offered for.
    pub(crate) async fn take_step(
        &self,
        id: SessionId,
        seq: u64,
        action: StepAction,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        self.caller(peer).vouch("taking a supervisor step")?;
        // A conflict between live agents that went to the user (backlog #350).
        if let Some(said) = self.untangle_step(id, seq, action)? {
            return Ok(Reply::StepTaken { said });
        }
        let session = self.get(id)?;
        let shown = session.flag().map(|(s, _)| s);
        let offer = {
            let mut sup = self.supervisor.locked();
            sup.offers.retain(|_, o| o.seq == seq || shown != Some(seq));
            sup.offers.get(&id).filter(|o| o.seq == seq).cloned()
        };
        let Some(offer) = offer.filter(|_| shown == Some(seq)) else {
            bail!("session {id} has moved on since: nothing to take");
        };
        let Some(step) = offer.step.clone() else {
            bail!("the supervisor is still working out its step for session {id}");
        };
        if action != step.action && Some(action) != step.alt && action != StepAction::Leave {
            bail!("{} isn't offered for session {id}", action.as_str());
        }
        let said = self.run_step(id, &offer, &step, action, seq, None).await?;
        self.drop_offer(id);
        tracing::info!(
            session = id,
            action = action.as_str(),
            pr = offer.pr,
            "took a supervisor step"
        );
        Ok(Reply::StepTaken { said })
    }

    /// The active policy that takes `step` on `offer`'s flag without asking:
    /// not with the Context setting off, and once per pull request head. Past a
    /// step policy, the repository's accepted `ci: gh` is one for `ci-fix` on red:
    /// it already keeps an agent on a red pull request at its stop, and CI that
    /// was still running then goes red only after it (backlog #170).
    fn policy_for(&self, offer: &Offer, step: &Step) -> Option<u32> {
        let key = (offer.pr.clone(), step.action, offer.head.clone());
        let cancelled = policy::only_cancelled(&offer.failed, &offer.head);
        {
            let sup = self.supervisor.locked();
            // A rerun of cancelled checks may come again on one head: its own
            // count, `CI_RERUN_LIMIT`, stops it, in `run_step`.
            let again =
                sup.automatic.contains(&key) && !(cancelled && step.action == StepAction::Rerun);
            let answered = offer.trigger() == Trigger::Red
                && sup.answered(&offer.pr, &offer.head, &offer.failed, false);
            if !sup.context_on.unwrap_or(context_on)() || again || answered {
                return None;
            }
        }
        let root = project::root(&offer.project);
        let decisions = self.context.locked().load(&root);
        let trigger = offer.trigger();
        policy::step_policy(&decisions, step.action, trigger).or_else(|| {
            // `ci: gh` fixes a red PR without asking, and reruns checks that never
            // ran; past their reruns those are the user's, not a fix to spend (#465).
            if !ci_gh_takes(step.action, trigger, cancelled) {
                return None;
            }
            match policy::ci(&decisions)? {
                (policy::Ci::Gh, policy::Source::Project(id)) => Some(id),
                _ => None,
            }
        })
    }

    /// Takes `action` on `offer`, for the user or for `policy`, on a session still
    /// showing the flag raised at `seq`; logs it in the session's event log and
    /// records it in the project's `supervisor.jsonl`. The user's answer may make a
    /// policy worth proposing; a policy's step waits to be judged.
    async fn run_step(
        &self,
        id: SessionId,
        offer: &Offer,
        step: &Step,
        action: StepAction,
        seq: u64,
        by: Option<u32>,
    ) -> Result<String> {
        let session = self.get(id)?;
        if session.flag().map(|(s, _)| s) != Some(seq) {
            bail!("session {id} has moved on since: nothing to take");
        }
        // A policy's step that wakes the agent is the user's to take while the
        // machine is low on memory (backlog #593).
        if by.is_some()
            && matches!(action, StepAction::MergeBase | StepAction::CiFix)
            && let Some(why) = self.memory_short(Some(id))
        {
            bail!("{why}");
        }
        // Both type a prompt, which a shell an agent opened would run.
        if matches!(action, StepAction::MergeBase | StepAction::CiFix) && !session.runs_agent() {
            bail!("no agent runs in session {id}");
        }
        let prompts = session.prompts();
        let said = match action {
            StepAction::Leave => format!("left session {id}'s flag for you"),
            StepAction::Launch => bail!("launch is offered on a ready item, not a flagged session"),
            StepAction::Continue => bail!("continue is learned from a shipped item, not offered"),
            StepAction::Close => bail!("close is learned from your close-outs, not offered"),
            StepAction::Reassign | StepAction::Combine => {
                bail!(
                    "{} is offered on a conflict between agents",
                    action.as_str()
                )
            }
            StepAction::MergeBase => {
                let base = offer.base.as_deref().unwrap_or("its base branch");
                let checks = self.checks_of(&offer.project);
                session.prompt(&flake::merge_base(&offer.pr, base, checks.as_deref()));
                format!("asked session {id} to merge {base} in")
            }
            StepAction::CiFix => {
                let root = project::root(&offer.project);
                let now = crate::session::now_ms() / 1000;
                let block = self
                    .context
                    .locked()
                    .record_ci_fix(&root, &offer.pr, now, policy::CI_FIX_LIMIT)
                    .context("couldn't count the ci-fix")?;
                let Some(block) = block else {
                    bail!(
                        "ci-fix has had its {} tries on this PR: it's yours now",
                        policy::CI_FIX_LIMIT
                    );
                };
                let checks = self.checks_of(&offer.project);
                session.prompt(&policy::ci_fix_step(
                    checks.as_deref(),
                    &offer.pr,
                    &offer.branch,
                    &offer.failed,
                    block,
                ));
                format!(
                    "asked session {id} to fix CI (try {block} of {})",
                    policy::CI_FIX_LIMIT
                )
            }
            StepAction::Rerun => {
                if !rerunnable(&offer.failed) {
                    bail!("a failed check isn't GitHub Actions, so it can't be rerun");
                }
                // Checks cancelled before they ran: `CI_RERUN_LIMIT` a push, counted
                // with the stop hook's (#465). Anything else: once a head.
                let counted = if policy::only_cancelled(&offer.failed, &offer.head) {
                    let root = project::root(&offer.project);
                    let now = crate::session::now_ms() / 1000;
                    let n = self
                        .context
                        .locked()
                        .record_ci_rerun(&root, &offer.pr, &offer.head, now, policy::CI_RERUN_LIMIT)
                        .context("couldn't count the rerun")?;
                    let Some(n) = n else {
                        bail!(
                            "the cancelled checks were rerun {} times on this push: they're yours now",
                            policy::CI_RERUN_LIMIT
                        );
                    };
                    Some(n)
                } else {
                    if self
                        .rerun_used(&offer.pr, &offer.head, &offer.project, &offer.failed)
                        .await
                    {
                        bail!("this commit was rerun once already");
                    }
                    None
                };
                let mut runs: Vec<u64> = offer.failed.iter().filter_map(|c| c.run).collect();
                runs.sort_unstable();
                runs.dedup();
                let dir = offer.project.clone();
                let rerun = runs.clone();
                tokio::task::spawn_blocking(move || {
                    for run in rerun {
                        gh(
                            &dir,
                            &["run", "rerun", &run.to_string(), "--failed"],
                            GH_TIMEOUT,
                        )
                        .with_context(|| format!("gh run rerun {run} failed"))?;
                    }
                    Ok::<_, anyhow::Error>(())
                })
                .await??;
                {
                    let mut sup = self.supervisor.locked();
                    sup.reruns.insert(offer.pr.clone(), offer.head.clone());
                    sup.save();
                }
                // Nothing for the agent to do: the flag's been dealt with.
                session.mark_seen(seq);
                let runs: Vec<String> = runs.iter().map(u64::to_string).collect();
                match counted {
                    Some(n) => format!(
                        "reran the cancelled jobs of run {} (rerun {n} of {})",
                        runs.join(", "),
                        policy::CI_RERUN_LIMIT
                    ),
                    None => format!("reran the failed jobs of run {}", runs.join(", ")),
                }
            }
        };
        let trigger = offer.trigger();
        if trigger == Trigger::Red && matches!(action, StepAction::CiFix | StepAction::Rerun) {
            let mut sup = self.supervisor.locked();
            sup.answer(&offer.pr, &offer.head, &offer.failed, action);
        }
        let mut fields = json!({
            "trigger": trigger.as_str(),
            "reason": offer.reason,
            "action": action.as_str(),
            "offered": step.action.as_str(),
            "why": step.why,
            "pr": offer.pr,
            "auto": by.is_some(),
        });
        if let Some(policy) = by {
            fields["policy"] = policy.into();
        }
        session.log_step(fields);
        let root = project::root(&offer.project);
        let now = crate::session::now_ms() / 1000;
        let record = steps::Record {
            at: now,
            session: session.key(),
            trigger,
            offered: step.action,
            taken: action,
            pr: offer.pr.clone(),
            policy: by,
            features: offer.features.filter(|_| trigger == Trigger::Red),
            via: offer.via,
        };
        if let Err(e) = self.context.locked().record_step(&root, &record, now) {
            tracing::warn!("couldn't record a supervisor step: {e:#}");
        }
        match by {
            Some(policy) => {
                let taken = Taken {
                    policy,
                    trigger,
                    pr: offer.pr.clone(),
                    root,
                    session: session.key(),
                    via: offer.via,
                    prompts,
                    typed: matches!(action, StepAction::MergeBase | StepAction::CiFix),
                    at: crate::session::now_ms(),
                };
                self.supervisor.locked().taken.insert(id, taken);
            }
            None => self.learn(&root, &session.key(), now),
        }
        Ok(said)
    }

    /// Proposes a policy for each step the user's answers in `root` say to take
    /// without asking.
    pub(crate) fn learn(&self, root: &Path, session: &str, now: u64) {
        let store = self.context.locked();
        let offers = steps::offers(&store.steps(root, now), &store.load(root), now);
        let mut proposed = false;
        for offer in &offers {
            let (title, body) = steps::proposal(offer);
            let new = NewDecision {
                cwd: root.to_owned(),
                title,
                body,
                kind: DecisionKind::Policy,
                propose: true,
                supersedes: None,
                review_every: None,
                session: None,
                scope: None,
            };
            let provenance = Provenance {
                by: "valkyrie".into(),
                session: Some(session.to_owned()),
                conversation: None,
                commit: None,
                cwd: Some(root.to_owned()),
            };
            match store.decide(&new, provenance, now) {
                Ok(d) => {
                    proposed = true;
                    tracing::info!(
                        id = d.id,
                        action = offer.step.action.as_str(),
                        on = offer.step.on.as_str(),
                        "supervisor step policy proposed"
                    );
                }
                Err(e) => tracing::warn!("couldn't propose a supervisor step policy: {e:#}"),
            }
        }
        drop(store);
        if proposed {
            self.refresh_proposals();
        }
    }

    /// Judges the steps policies took on `url`'s sessions by the poll's read of
    /// it, and records each outcome in the project's `policy.jsonl` for `valk
    /// decisions health`.
    pub(crate) fn judge_steps(&self, url: &str, pr: &Pr) {
        let taken: Vec<(SessionId, Taken)> = self
            .supervisor
            .locked()
            .taken
            .iter()
            .filter(|(_, t)| t.pr == url)
            .map(|(id, t)| (*id, t.clone()))
            .collect();
        for (id, t) in taken {
            let (judged, said, name) = match self.get(id) {
                Ok(s) => {
                    // The user's own prompt that came first overrode the step.
                    let said = s.typed_after(t.own());
                    let judged =
                        judge(&t, s.exited(), s.prompts(), said.is_some(), s.resting(), pr);
                    let said = said.filter(|_| {
                        matches!(
                            judged,
                            Judged::Outcome {
                                overridden: true,
                                ..
                            }
                        )
                    });
                    (judged, said, Some(s.info().name))
                }
                Err(_) => (Judged::Drop, None, None),
            };
            let (overridden, how) = match judged {
                Judged::Wait => continue,
                Judged::Drop => {
                    self.supervisor.locked().taken.remove(&id);
                    tracing::info!(
                        session = id,
                        policy = t.policy,
                        "a policy's step wasn't judged"
                    );
                    continue;
                }
                Judged::Outcome { overridden, how } => (overridden, how),
            };
            self.supervisor.locked().taken.remove(&id);
            let now = crate::session::now_ms() / 1000;
            let record = outcome::Record {
                at: now,
                session: t.session.clone(),
                policy: t.policy,
                scope: "project".into(),
                project: t.root.display().to_string(),
                overridden,
                how: how.to_owned(),
                via: Some(t.via.as_str().to_owned()),
                said,
                name,
            };
            tracing::info!(
                session = id,
                policy = t.policy,
                overridden,
                how,
                "judged a policy's step"
            );
            if let Err(e) = self.context.locked().record_outcome(&t.root, &record, now) {
                tracing::warn!("couldn't record a policy's outcome: {e:#}");
            }
        }
    }

    /// `ClientMsg::Supervise`: whether the supervisor runs; setting it is the
    /// user's.
    pub(crate) fn supervise(&self, on: Option<bool>, peer: Option<Peer>) -> Result<Reply> {
        if let Some(on) = on {
            self.caller(peer)
                .vouch("turning the supervisor on or off")?;
            self.supervisor.locked().set_on(on)?;
            self.host.changed.notify_one();
        }
        let on = self.supervisor.locked().on();
        Ok(Reply::Text {
            text: if on { "on" } else { "off" }.into(),
        })
    }

    /// `ClientMsg::WebServer`: whether this machine's daemon keeps `valk web`
    /// running (backlog #316). Kept in `settings.toml` as `web_server`; `valk
    /// daemon` reads it there every few seconds, so the change is all it takes.
    pub(crate) fn web_server(&self, on: Option<bool>, peer: Option<Peer>) -> Result<Reply> {
        if let Some(on) = on {
            self.caller(peer)
                .vouch("turning the web server on or off")?;
            valkyrie_proto::set_setting(WEB_SERVER, if on { "on" } else { "off" })
                .context("couldn't save the setting in settings.toml")?;
        }
        let on = valkyrie_proto::setting_on("VALK_WEB_SERVER", WEB_SERVER);
        Ok(Reply::Text {
            text: if on { "on" } else { "off" }.into(),
        })
    }

    /// `ClientMsg::Hosts`: asks or sets `hosts`, the user's other
    /// machines. Setting checks every entry before anything is written.
    pub(crate) fn hosts(&self, set: Option<Vec<String>>, peer: Option<Peer>) -> Result<Reply> {
        if let Some(set) = set {
            self.caller(peer).vouch("changing the hosts list")?;
            let mut hosts: Vec<String> = Vec::new();
            for entry in set {
                let entry = entry.trim().to_ascii_lowercase();
                if !valkyrie_proto::valid_host_entry(&entry) {
                    anyhow::bail!("{entry:?} isn't a machine name (with an optional :port)");
                }
                if !hosts.contains(&entry) {
                    hosts.push(entry);
                }
            }
            let listed = valkyrie_proto::format_hosts(&hosts);
            let mut pairs = vec![(valkyrie_proto::HOSTS_KEY, listed.as_str())];
            // The chat host off the list: chats start here again, and stay here
            // if it's listed again later (backlog #530).
            let chat = valkyrie_proto::setting(valkyrie_proto::CHAT_HOST_KEY);
            if chat.as_deref().is_some_and(|c| !c.is_empty())
                && valkyrie_proto::chat_host_in(&hosts, chat.as_deref()).is_none()
            {
                pairs.push((valkyrie_proto::CHAT_HOST_KEY, "\"\""));
            }
            valkyrie_proto::set_settings(&pairs)
                .context("couldn't save the setting in settings.toml")?;
        }
        Ok(hosts_reply())
    }

    /// `ClientMsg::ChatHost` (backlog #530): asks or sets the machine new chats
    /// start on. It names whose accounts chats run as: the user's to set.
    pub(crate) fn chat_host(&self, set: Option<String>, peer: Option<Peer>) -> Result<Reply> {
        if let Some(set) = set {
            self.caller(peer).vouch("changing the chat host")?;
            let name = set.trim().to_ascii_lowercase();
            let Reply::Hosts { hosts, .. } = hosts_reply() else {
                unreachable!("hosts_reply answers Hosts")
            };
            anyhow::ensure!(
                name.is_empty()
                    || valkyrie_proto::chat_host_in(&hosts, Some(&name)).as_deref()
                        == Some(name.as_str()),
                "{name:?} isn't one of your connections: add it there first"
            );
            valkyrie_proto::set_setting(valkyrie_proto::CHAT_HOST_KEY, &format!("\"{name}\""))
                .context("couldn't save the setting in settings.toml")?;
        }
        Ok(hosts_reply())
    }

    /// `ClientMsg::Context` (backlog #317): asks or sets Context on this machine,
    /// then keeps Claude Code's hook in step with it.
    pub(crate) fn context(&self, on: Option<bool>, peer: Option<Peer>) -> Result<Reply> {
        if let Some(on) = on {
            self.caller(peer).vouch("turning Context on or off")?;
            valkyrie_proto::set_setting("context", if on { "on" } else { "off" })
                .context("couldn't save the setting in settings.toml")?;
            if let Some(f) = ON_CONTEXT_CHANGE.get() {
                f(context_on());
            }
        }
        Ok(Reply::Text {
            text: if context_on() { "on" } else { "off" }.into(),
        })
    }

    /// `ClientMsg::SupervisorLog`: what the supervisor did in every repository
    /// the daemon knows, newest first (backlog #180).
    pub(crate) fn supervisor_log(&self) -> Result<Reply> {
        let now = crate::session::now_ms() / 1000;
        let roots = self.around().roots;
        let mut roots: Vec<PathBuf> = roots.iter().map(|r| project::root(r)).collect();
        roots.sort();
        roots.dedup();
        let mut entries: Vec<SupervisorEntry> = {
            let store = self.context.locked();
            roots
                .iter()
                .flat_map(|root| {
                    let prompts = store
                        .prompts(root, now)
                        .into_iter()
                        .map(|p| SupervisorEntry {
                            at: p.at,
                            project: root.clone(),
                            said: p.said(),
                            policy: None,
                            pr: None,
                        });
                    store
                        .steps(root, now)
                        .into_iter()
                        .map(|r| SupervisorEntry {
                            at: r.at,
                            project: root.clone(),
                            said: steps::said(&r),
                            policy: r.policy,
                            pr: (!r.pr.is_empty()).then(|| r.pr.clone()),
                        })
                        .chain(prompts)
                })
                .collect()
        };
        entries.sort_by_key(|e| std::cmp::Reverse(e.at));
        entries.truncate(LOG_SHOWN);
        let on = self.supervisor.locked().on();
        Ok(Reply::SupervisorLog { entries, on })
    }

    pub(crate) fn drop_offer(&self, id: SessionId) {
        self.supervisor.locked().offers.remove(&id);
        self.host.changed.notify_one();
    }

    /// The project's recorded checks command, for the templates.
    fn checks_of(&self, dir: &Path) -> Option<String> {
        let root = valkyrie_context::project::root(dir);
        let decisions = self.context.locked().load(&root);
        policy::checks(&decisions).map(|(c, _)| c)
    }
}

/// The `settings.toml` key for whether the daemon keeps `valk web` running.
const WEB_SERVER: &str = "web_server";

/// The most entries `SupervisorLog` answers with.
const LOG_SHOWN: usize = 300;

static ON_CONTEXT_CHANGE: std::sync::OnceLock<fn(bool)> = std::sync::OnceLock::new();

/// What to run once `ClientMsg::Context` changes the setting: the binary's
/// Claude Code hook sync, which this crate can't reach.
pub fn on_context_change(f: fn(bool)) {
    let _ = ON_CONTEXT_CHANGE.set(f);
}

/// Whether the Context setting is on: off, policies stop, the
/// supervisor's with them. It's kept in `settings.toml`, which the daemon reads as
/// the hooks do, at the moment it matters.
pub(crate) fn context_on() -> bool {
    valkyrie_proto::setting_on("VALK_PROJECT_CONTEXT", "context")
}

/// Runs `gh` in `dir`: its stdout, or an error. Killed past `timeout`.
pub(crate) fn gh(dir: &Path, args: &[&str], timeout: Duration) -> Result<String> {
    match run_gh(dir, args, timeout)? {
        (out, None) => Ok(out),
        (_, Some(err)) => bail!("{err}"),
    }
}

/// `gh`'s JSON. A query GitHub answers only in part (an organization the user isn't
/// signed in to) fails in `gh` too, with what it could read printed.
pub(crate) fn gh_json(dir: &Path, args: &[&str], timeout: Duration) -> Result<serde_json::Value> {
    let (out, err) = run_gh(dir, args, timeout)?;
    match (serde_json::from_str(&out), err) {
        (Ok(v), _) => Ok(v),
        (Err(_), Some(err)) => bail!("{err}"),
        (Err(e), None) => Err(e).context("gh didn't answer in JSON"),
    }
}

/// Runs `gh` in `dir`: its stdout, and its stderr when it failed.
fn run_gh(dir: &Path, args: &[&str], timeout: Duration) -> Result<(String, Option<String>)> {
    let mut child = Command::new("gh")
        .no_window()
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("couldn't run gh")?;
    let started = Instant::now();
    // Read as it comes, so a large log can't fill the pipe and stall it.
    let mut out = child.stdout.take().context("no stdout")?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = std::io::Read::read_to_end(&mut out, &mut buf);
        buf
    });
    loop {
        match child.try_wait()? {
            Some(status) => {
                let out = reader.join().unwrap_or_default();
                let out = String::from_utf8_lossy(&out).into_owned();
                if !status.success() {
                    let mut err = String::new();
                    if let Some(mut e) = child.stderr.take() {
                        let _ = std::io::Read::read_to_string(&mut e, &mut err);
                    }
                    return Ok((out, Some(err.trim().to_owned())));
                }
                return Ok((out, None));
            }
            None if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(50)),
            None => {
                let _ = child.kill();
                let _ = child.wait();
                bail!("gh took too long");
            }
        }
    }
}

/// `owner/repo` from a pull request's URL.
fn repo_of(url: &str) -> Option<String> {
    let path = url.split_once("://")?.1.split_once('/')?.1;
    let mut parts = path.split('/');
    Some(format!("{}/{}", parts.next()?, parts.next()?))
}

/// The job's own name in a check's "workflow / job".
fn job(check: &str) -> &str {
    check.rsplit_once(" / ").map_or(check, |(_, j)| j)
}

/// Run `run`'s attempt number (`gh run view --json attempt`); 1 when `gh` can't
/// say, so an unreadable run never blocks a rerun on its own.
fn run_attempt(dir: &Path, run: u64) -> u32 {
    gh(
        dir,
        &[
            "run",
            "view",
            &run.to_string(),
            "--json",
            "attempt",
            "--jq",
            ".attempt",
        ],
        GH_TIMEOUT,
    )
    .ok()
    .and_then(|s| s.trim().parse().ok())
    .unwrap_or(1)
}

/// Reads what the flake call needs about a red pull request from GitHub: the files
/// it changes, each failed job's log, and whether the same check passed on another
/// run of its head commit. What can't be read is left out.
pub(crate) fn gather(dir: &Path, url: &str, head: &str, failed: &[Check]) -> Signals {
    let changed = gh(
        dir,
        &[
            "pr",
            "view",
            url,
            "--json",
            "files",
            "--jq",
            ".files[].path",
        ],
        GH_TIMEOUT,
    )
    .map(|out| out.lines().map(str::to_owned).collect())
    .unwrap_or_default();
    // Every run of every check on the head commit, by job name.
    let passed: Vec<String> = match (repo_of(url), head.is_empty()) {
        (Some(repo), false) => gh(
            dir,
            &[
                "api",
                &format!("repos/{repo}/commits/{head}/check-runs?filter=all&per_page=100"),
                "--jq",
                ".check_runs[] | select(.conclusion == \"success\") | .name",
            ],
            GH_TIMEOUT,
        )
        .map(|out| out.lines().map(str::to_owned).collect())
        .unwrap_or_default(),
        _ => Vec::new(),
    };
    let mut logs: HashMap<u64, String> = HashMap::new();
    let failures = failed
        .iter()
        .map(|c| {
            let log = c.run.map_or_else(String::new, |run| {
                let whole = logs
                    .entry(run)
                    .or_insert_with(|| {
                        gh(
                            dir,
                            &["run", "view", &run.to_string(), "--log-failed"],
                            LOG_TIMEOUT,
                        )
                        .unwrap_or_default()
                    })
                    .clone();
                // `--log-failed` lines start with the job's name and a tab.
                let name = job(&c.name);
                let own: Vec<&str> = whole
                    .lines()
                    .filter(|l| l.split('\t').next() == Some(name))
                    .collect();
                let text = if own.is_empty() {
                    whole
                } else {
                    own.join("\n")
                };
                let skip = text.len().saturating_sub(LOG_KEEP);
                let skip = (skip..text.len())
                    .find(|i| text.is_char_boundary(*i))
                    .unwrap_or(0);
                text[skip..].to_owned()
            });
            Failure {
                check: c.name.clone(),
                run: c.run,
                passed_before: passed.iter().any(|p| p == job(&c.name)),
                log,
            }
        })
        .collect();
    Signals { failures, changed }
}

/// `hosts` and the chat host, as `settings.toml` has them now.
fn hosts_reply() -> Reply {
    let hosts = valkyrie_proto::setting(valkyrie_proto::HOSTS_KEY)
        .map(|v| valkyrie_proto::split_hosts(&v))
        .unwrap_or_default();
    let chat = valkyrie_proto::setting(valkyrie_proto::CHAT_HOST_KEY);
    let chat_host = valkyrie_proto::chat_host_in(&hosts, chat.as_deref());
    Reply::Hosts { hosts, chat_host }
}

#[cfg(all(test, unix))]
mod step_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// Two daemons on one state dir each keep the heads they reran at, so a
    /// restart doesn't rerun a pull request again because the other one saved.
    #[test]
    fn two_daemons_keep_their_own_reruns() {
        let dir = std::env::temp_dir().join(format!("valkyrie-reruns2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("state")).unwrap();
        let open = |socket: &str| {
            crate::new_registry(
                dir.join(socket),
                &dir.join("state"),
                Path::new("/bin/true"),
                1,
                0,
                7,
                false,
            )
            .unwrap()
            .0
        };
        let (user, admin) = (open("u.sock"), open("a.sock"));
        {
            let mut sup = user.supervisor.locked();
            sup.reruns.insert("pr/1".into(), "abc".into());
            sup.save();
        }
        {
            let mut sup = admin.supervisor.locked();
            sup.reruns.insert("pr/2".into(), "def".into());
            sup.save();
        }
        drop(user);
        assert!(
            open("u.sock")
                .supervisor
                .locked()
                .rerun_spent("pr/1", "abc"),
            "the other daemon's save forgot this one's rerun"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Checks cancelled before they ran are rerun without asking under `ci: gh`,
    /// three times a push, and then they're the user's: ci-fix offered, not taken,
    /// so no fix is spent on them (#465).
    #[test]
    fn cancelled_checks_are_rerun_three_times_a_push_then_offered() {
        for n in 0..policy::CI_RERUN_LIMIT {
            let step = cancelled_step(n);
            assert_eq!(step.action, StepAction::Rerun, "rerun {n}");
            assert!(ci_gh_takes(step.action, Trigger::Red, true));
        }
        let step = cancelled_step(policy::CI_RERUN_LIMIT);
        assert_eq!(step.action, StepAction::CiFix);
        assert!(step.why.contains("rerun 3 times"), "{}", step.why);
        assert!(!ci_gh_takes(step.action, Trigger::Red, true));
        // Real failures: ci-fix as before, and a rerun stays the user's call.
        assert!(ci_gh_takes(StepAction::CiFix, Trigger::Red, false));
        assert!(!ci_gh_takes(StepAction::Rerun, Trigger::Red, false));
        assert!(!ci_gh_takes(
            StepAction::MergeBase,
            Trigger::Conflicting,
            false
        ));
        let check = |cancelled| Check {
            name: "test / desktop (macos-latest)".into(),
            url: String::new(),
            run: Some(7),
            cancelled,
        };
        assert!(policy::only_cancelled(&[check(true)], "h"));
        assert!(!policy::only_cancelled(&[check(true), check(false)], "h"));
        assert!(
            !policy::only_cancelled(&[check(true)], ""),
            "no head to count against"
        );
        assert!(!policy::only_cancelled(&[], "h"));
    }

    #[test]
    fn conflicting_merges_the_base_first_and_red_follows_the_rules() {
        let step = |c, v: Verdict, spent| pick(c, &v, spent).map(|s| (s.action, s.alt));
        assert_eq!(
            step(true, Verdict::CiFix("x".into()), false),
            Some((StepAction::MergeBase, None))
        );
        assert_eq!(
            step(false, Verdict::Rerun("#17".into()), false),
            Some((StepAction::Rerun, Some(StepAction::CiFix)))
        );
        // Once per head: a flake on a commit already rerun is the agent's.
        assert_eq!(
            step(false, Verdict::Rerun("#17".into()), true),
            Some((StepAction::CiFix, None))
        );
        assert_eq!(
            step(false, Verdict::CiFix("real".into()), false),
            Some((StepAction::CiFix, None))
        );
        assert_eq!(step(false, Verdict::Unsure, false), None);
    }

    #[test]
    fn a_policys_step_is_handled_when_the_next_settled_read_is_clean() {
        let taken = |trigger, typed| Taken {
            policy: 7,
            trigger,
            pr: "u".into(),
            root: PathBuf::from("/r"),
            session: "s".into(),
            via: steps::Via::Item,
            prompts: 4,
            typed,
            at: crate::session::now_ms(),
        };
        let open = |conflicts: bool, red: bool, settled: bool| Pr::Open {
            url: "u".into(),
            failed: if red {
                vec![Check {
                    name: "ci".into(),
                    url: String::new(),
                    run: Some(1),
                    cancelled: false,
                }]
            } else {
                vec![]
            },
            conflicts: conflicts.then(|| "main".into()),
            head: "h".into(),
            settled,
            author: String::new(),
        };
        let handled = Judged::Outcome {
            overridden: false,
            how: "watcher",
        };
        let merge = taken(Trigger::Conflicting, true);
        // Its own prompt not heard yet, or the agent still at work: wait.
        assert_eq!(
            judge(&merge, false, 4, false, true, &open(false, false, true)),
            Judged::Wait
        );
        assert_eq!(
            judge(&merge, false, 5, false, false, &open(false, false, true)),
            Judged::Wait
        );
        // Back at rest: GitHub still working out mergeability, then clean.
        assert_eq!(
            judge(&merge, false, 5, false, true, &open(false, false, false)),
            Judged::Wait
        );
        assert_eq!(
            judge(&merge, false, 5, false, true, &open(false, true, true)),
            handled
        );
        // Still conflicting: not handled, nothing to record.
        assert_eq!(
            judge(&merge, false, 5, false, true, &open(true, false, true)),
            Judged::Drop
        );
        // A task notification after the step isn't the user (#367): the agent
        // takes the turn and the step is judged by the pull request as ever.
        assert_eq!(
            judge(&merge, false, 6, false, true, &open(false, true, true)),
            handled
        );
        // The user prompted it first.
        assert_eq!(
            judge(&merge, false, 6, true, false, &open(false, false, true)),
            Judged::Outcome {
                overridden: true,
                how: "prompt"
            }
        );
        assert_eq!(
            judge(&merge, true, 5, false, true, &open(false, false, true)),
            Judged::Drop
        );
        // A rerun types nothing: any prompt is the user's; red is judged once CI ran.
        let rerun = taken(Trigger::Red, false);
        assert_eq!(
            judge(&rerun, false, 4, false, true, &open(false, false, false)),
            Judged::Wait
        );
        assert_eq!(
            judge(&rerun, false, 4, false, true, &open(true, false, true)),
            handled
        );
        assert_eq!(
            judge(&rerun, false, 4, false, true, &open(false, true, true)),
            Judged::Drop
        );
        assert!(matches!(
            judge(&rerun, false, 5, true, true, &open(false, false, true)),
            Judged::Outcome {
                overridden: true,
                ..
            }
        ));
        assert!(matches!(
            judge(&rerun, false, 4, false, true, &Pr::merged("u")),
            Judged::Outcome {
                overridden: false,
                ..
            }
        ));
    }

    /// A rerun is spent once a failed run is past its first attempt, whoever
    /// reran it (an agent under ci-fix, say), and that's kept for the head; a
    /// check with no Actions run asks nothing.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_run_someone_already_reran_spends_the_rerun() {
        let dir = std::env::temp_dir().join(format!("valkyrie-attempt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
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
        let check = |run| Check {
            name: "test / rust".into(),
            url: String::new(),
            run,
            cancelled: false,
        };
        let pr = "https://github.com/o/r/pull/1";
        registry.supervisor.locked().attempt = Some(|_, run| if run == 7 { 2 } else { 1 });
        assert!(!registry.rerun_used(pr, "h1", &dir, &[check(Some(5))]).await);
        assert!(!registry.rerun_used(pr, "h1", &dir, &[check(None)]).await);
        assert!(
            registry
                .rerun_used(pr, "h1", &dir, &[check(Some(5)), check(Some(7))])
                .await
        );
        // Kept: asked again, `gh` isn't, and a new head starts fresh.
        registry.supervisor.locked().attempt = Some(|_, _| panic!("asked again"));
        assert!(registry.rerun_used(pr, "h1", &dir, &[check(Some(7))]).await);
        registry.supervisor.locked().attempt = Some(|_, _| 1);
        assert!(!registry.rerun_used(pr, "h2", &dir, &[check(Some(7))]).await);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Backlog #317: `ClientMsg::Context` sets Context in the daemon's own
    /// `settings.toml`, for the user only, and brings its machine's hook along.
    #[cfg(unix)]
    #[test]
    fn context_is_set_where_the_daemon_runs_and_its_hook_follows() {
        use crate::context::{AS_CALLER, Caller};
        use std::sync::atomic::{AtomicU8, Ordering};
        const CHILD: &str = "VALK_TEST_CONTEXT_CHILD";
        let name = "supervise::tests::context_is_set_where_the_daemon_runs_and_its_hook_follows";
        // The child finds the parent's dir through XDG_CONFIG_HOME.
        let dir = match std::env::var_os(CHILD) {
            Some(_) => PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap()),
            None => std::env::temp_dir().join(format!("valk-317-{}", std::process::id())),
        };
        if std::env::var_os(CHILD).is_none() {
            // The config dir comes from the environment, which the other tests
            // share: set it in a run of this test alone.
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("valkyrie")).unwrap();
            std::fs::write(dir.join("valkyrie/settings.toml"), "theme = \"nord\"\n").unwrap();
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([name, "--exact", "--nocapture"])
                .env(CHILD, "1")
                .env("XDG_CONFIG_HOME", &dir)
                .env_remove("VALK_PROJECT_CONTEXT")
                .output()
                .unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            let said = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success(),
                "{said}{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                said.contains("1 passed"),
                "the child didn't run the test: {said}"
            );
            return;
        }
        // 0: not called; 1: called with off; 2: with on.
        static HOOK: AtomicU8 = AtomicU8::new(0);
        on_context_change(|on| HOOK.store(1 + on as u8, Ordering::SeqCst));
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
        let text = |r: Result<Reply>| match r.unwrap() {
            Reply::Text { text } => text,
            other => panic!("{other:?}"),
        };
        let as_caller = |agent: Option<&str>| {
            let agent = agent.map(str::to_string);
            AS_CALLER.with(|c| {
                *c.borrow_mut() = Some(Box::new(move || Caller {
                    agent: agent.clone(),
                    session: None,
                    bridge: false,
                    desktop: false,
                }))
            });
        };
        let file = || std::fs::read_to_string(dir.join("valkyrie/settings.toml")).unwrap();

        as_caller(Some("claude"));
        assert_eq!(
            text(registry.context(None, None)),
            "on",
            "asking is for anyone"
        );
        let refused = registry.context(Some(false), None).unwrap_err();
        assert!(
            format!("{refused:#}").contains("for the user"),
            "{refused:#}"
        );
        assert_eq!(HOOK.load(Ordering::SeqCst), 0);

        as_caller(None);
        assert_eq!(text(registry.context(Some(false), None)), "off");
        assert!(
            file().contains("context = off") && file().contains("nord"),
            "{}",
            file()
        );
        assert_eq!(HOOK.load(Ordering::SeqCst), 1, "the hook comes out");
        assert_eq!(text(registry.context(Some(true), None)), "on");
        assert_eq!(HOOK.load(Ordering::SeqCst), 2, "and goes back in");
        AS_CALLER.with(|c| *c.borrow_mut() = None);
    }

    /// ADR-0026 §3: `ClientMsg::Hosts` reads `hosts` for anyone and writes it for
    /// the user only, refusing an entry that isn't a machine name.
    #[cfg(unix)]
    #[test]
    fn hosts_are_read_by_anyone_and_set_by_the_user() {
        use crate::context::{AS_CALLER, Caller};
        const CHILD: &str = "VALK_TEST_HOSTS_CHILD";
        let name = "supervise::tests::hosts_are_read_by_anyone_and_set_by_the_user";
        let dir = match std::env::var_os(CHILD) {
            Some(_) => PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap()),
            None => std::env::temp_dir().join(format!("valk-487-{}", std::process::id())),
        };
        if std::env::var_os(CHILD).is_none() {
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("valkyrie")).unwrap();
            std::fs::write(
                dir.join("valkyrie/settings.toml"),
                "theme = \"nord\"\nhosts = \"Box\"\n",
            )
            .unwrap();
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([name, "--exact", "--nocapture"])
                .env(CHILD, "1")
                .env("XDG_CONFIG_HOME", &dir)
                .output()
                .unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            let said = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success(),
                "{said}{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                said.contains("1 passed"),
                "the child didn't run the test: {said}"
            );
            return;
        }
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
        let hosts = |r: Result<Reply>| match r.unwrap() {
            Reply::Hosts { hosts, .. } => hosts,
            other => panic!("{other:?}"),
        };
        let as_caller = |agent: Option<&str>| {
            let agent = agent.map(str::to_string);
            AS_CALLER.with(|c| {
                *c.borrow_mut() = Some(Box::new(move || Caller {
                    agent: agent.clone(),
                    session: None,
                    bridge: false,
                    desktop: false,
                }))
            });
        };
        let file = || std::fs::read_to_string(dir.join("valkyrie/settings.toml")).unwrap();

        as_caller(Some("claude"));
        assert_eq!(
            hosts(registry.hosts(None, None)),
            ["box"],
            "asking is for anyone"
        );
        let refused = registry.hosts(Some(vec!["x".into()]), None).unwrap_err();
        assert!(
            format!("{refused:#}").contains("for the user"),
            "{refused:#}"
        );

        // The chat host (backlog #530) is one of them, the user's to pick.
        let chat = |set: Option<&str>| registry.chat_host(set.map(str::to_owned), None);
        let on = |r: Result<Reply>| match r.unwrap() {
            Reply::Hosts { chat_host, .. } => chat_host,
            other => panic!("{other:?}"),
        };
        assert_eq!(on(chat(None)), None);
        assert!(chat(Some("box")).is_err(), "an agent can't");
        as_caller(None);
        assert!(chat(Some("nas")).is_err(), "not a connection");
        assert_eq!(on(chat(Some("Box"))).as_deref(), Some("box"));
        assert_eq!(on(chat(None)).as_deref(), Some("box"));
        assert_eq!(on(chat(Some(""))), None);
        assert_eq!(on(chat(Some("box"))).as_deref(), Some("box"));
        // Off the list, chats are home's again, even once it's back.
        assert_eq!(on(registry.hosts(Some(vec!["nas".into()]), None)), None);
        assert_eq!(
            on(registry.hosts(Some(vec!["box:7900".into()]), None)),
            None
        );

        let set = vec!["box".into(), "Laptop:7900".into(), "box".into()];
        assert_eq!(
            hosts(registry.hosts(Some(set), None)),
            ["box", "laptop:7900"]
        );
        assert!(
            file().contains(r#"hosts = ["box", "laptop:7900"]"#),
            "{}",
            file()
        );
        assert!(file().contains("nord"), "{}", file());
        let bad = registry.hosts(Some(vec!["evil.example.com".into()]), None);
        assert!(bad.is_err(), "a dotted name isn't a machine name");
        assert_eq!(
            hosts(registry.hosts(None, None)),
            ["box", "laptop:7900"],
            "nothing written"
        );
        assert_eq!(
            hosts(registry.hosts(Some(vec![]), None)),
            Vec::<String>::new()
        );
        AS_CALLER.with(|c| *c.borrow_mut() = None);
    }

    /// Two sessions take merge-base; the policy proposed for it is accepted; the
    /// next conflict merges the base in without asking, and the poll judges it.
    #[cfg(unix)]
    #[tokio::test]
    async fn steps_taken_twice_become_a_policy_that_runs_and_is_measured() {
        use crate::context::{AS_CALLER, Caller};
        use crate::work::PrLookup;
        use std::sync::Arc;
        use valkyrie_proto::{DecisionStatus, ItemChange, NewItem, ReviewAction, Size, SpawnSpec};
        let dir = std::env::temp_dir().join(format!("valkyrie-learn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Steps are learned per repository.
        let git = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .status();
        assert!(git.unwrap().success());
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
        registry.supervisor.locked().context_on = Some(|| true);
        let spawn = || {
            let spec = SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                cwd: Some(dir.clone()),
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
        let url = |n: u32| format!("https://github.com/o/r/pull/{n}");
        let with_pr = |session: &Arc<crate::session::Session>, n: u32| {
            let b = registry.backlog.locked();
            let new = NewItem {
                title: format!("item {n}"),
                cwd: Some(dir.clone()),
                ..Default::default()
            };
            let item = b.add(&new, "human", 1).unwrap();
            let open = ItemChange::Status {
                status: ItemStatus::Open,
            };
            b.change(item.id, &open, 1).unwrap();
            let id = session.info().id;
            b.taken(
                item.id,
                id,
                registry.boot,
                &[],
                None,
                Some(&url(n)),
                None,
                1,
            )
            .unwrap();
        };
        let (a, b, c) = (spawn(), spawn(), spawn());
        with_pr(&a, 1);
        with_pr(&b, 2);
        let conflicting: PrLookup = Arc::new(|_, pr| Pr::Open {
            url: pr.to_owned(),
            failed: vec![],
            conflicts: Some("main".into()),
            head: "h1".into(),
            settled: true,
            author: String::new(),
        });
        AS_CALLER.with(|cell| {
            *cell.borrow_mut() = Some(Box::new(|| Caller {
                agent: None,
                session: None,
                bridge: false,
                desktop: false,
            }))
        });
        registry.ship_merged_prs(conflicting.clone()).await;
        let root = project::root(&dir);
        let policies = || {
            registry
                .context
                .locked()
                .load(&root)
                .into_iter()
                .filter(|d| d.kind == DecisionKind::Policy)
                .collect::<Vec<_>>()
        };
        for (i, s) in [&a, &b].into_iter().enumerate() {
            let flag = registry.flag_of(s, s.info().id).unwrap();
            assert_eq!(flag.step.as_ref().unwrap().action, StepAction::MergeBase);
            assert!(policies().is_empty(), "proposed after {i} answers");
            registry
                .take_step(s.info().id, flag.seq, StepAction::MergeBase, None)
                .await
                .unwrap();
        }
        let now = crate::session::now_ms() / 1000;
        let answers = registry.context.locked().steps(&root, now);
        assert_eq!(answers.len(), 2);
        assert!(answers.iter().all(|r| r.accepted() && r.policy.is_none()));
        // Two sessions: proposed, for the user to accept.
        let proposed = policies();
        assert_eq!(proposed.len(), 1);
        assert_eq!(proposed[0].status, DecisionStatus::Proposed);
        assert!(
            proposed[0]
                .body
                .starts_with("template: merge-base\non: conflicting")
        );
        let id = proposed[0].id;
        registry
            .context
            .locked()
            .review(&root, id, &ReviewAction::Accept, None, None, now)
            .unwrap();

        // The next conflict merges the base in on its own, and says so.
        with_pr(&c, 3);
        registry.ship_merged_prs(conflicting.clone()).await;
        let cid = c.info().id;
        let flag = registry.flag_of(&c, cid).unwrap();
        assert!(flag.step.is_none() && !flag.working, "{flag:?}");
        let answers = registry.context.locked().steps(&root, now + 1);
        let auto = answers.last().unwrap();
        assert_eq!(
            (auto.taken, auto.policy, auto.pr.as_str()),
            (StepAction::MergeBase, Some(id), url(3).as_str())
        );
        let log = std::fs::read_to_string(
            dir.join("state/sessions")
                .join(format!("{}.events.jsonl", c.key())),
        )
        .unwrap();
        let line = log
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .find(|v| v["k"] == "supervisor")
            .unwrap();
        assert_eq!(line["auto"], true);
        assert_eq!(line["policy"], id);
        assert_eq!(line["trigger"], "conflicting");
        // Once per head: the same conflict on the same commit isn't merged again.
        registry.ship_merged_prs(conflicting.clone()).await;
        assert_eq!(registry.context.locked().steps(&root, now + 1).len(), 3);

        // The agent takes the step's prompt and stops; the next settled read is
        // clean: handled.
        let hook = |event: &str| {
            c.hook(
                "claude",
                1,
                json!({"hook_event_name": event, "prompt": "merge main in"}),
            );
        };
        hook("UserPromptSubmit");
        let clean: PrLookup = Arc::new(|_, pr| Pr::Open {
            url: pr.to_owned(),
            failed: vec![],
            conflicts: None,
            head: "h2".into(),
            settled: true,
            author: String::new(),
        });
        registry.ship_merged_prs(clean.clone()).await;
        assert!(
            registry
                .context
                .locked()
                .outcomes(&root, now + 1)
                .is_empty()
        );
        hook("Stop");
        registry.ship_merged_prs(clean).await;
        let outcomes = registry.context.locked().outcomes(&root, now + 1);
        assert_eq!(outcomes.len(), 1);
        assert_eq!(
            (
                outcomes[0].policy,
                outcomes[0].overridden,
                outcomes[0].how.as_str()
            ),
            (id, false, "watcher")
        );

        // You prompt after the step's own prompt: overridden, and what you said
        // is kept with it (backlog #332).
        let e = spawn();
        with_pr(&e, 5);
        registry.ship_merged_prs(conflicting.clone()).await;
        for prompt in ["merge main in", "no wait,\n  rebase it instead"] {
            e.hook(
                "claude",
                1,
                json!({"hook_event_name": "UserPromptSubmit", "prompt": prompt}),
            );
        }
        registry.ship_merged_prs(conflicting.clone()).await;
        let outcomes = registry.context.locked().outcomes(&root, now + 1);
        assert_eq!(outcomes.len(), 2, "{outcomes:?}");
        let o = &outcomes[1];
        assert_eq!(
            (o.overridden, o.how.as_str(), o.said.as_deref()),
            (true, "prompt", Some("no wait, rebase it instead"))
        );
        assert_eq!(o.name.as_deref(), Some(e.info().name.as_str()));

        // Off, the supervisor offers nothing; flags still show.
        registry.supervise(Some(false), None).unwrap();
        let d = spawn();
        with_pr(&d, 4);
        registry.ship_merged_prs(conflicting).await;
        let flag = registry.flag_of(&d, d.info().id).unwrap();
        assert!(flag.step.is_none() && !flag.working);
        registry.supervise(Some(true), None).unwrap();
        AS_CALLER.with(|cell| *cell.borrow_mut() = None);

        for s in [a, b, c, d, e] {
            s.kill();
        }
        // Best effort: on Windows a just-killed child can still hold the dir.
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The repository's accepted `ci: gh` is the user's ci-fix: CI that goes red
    /// after the agent's last stop (still pending when it stopped, so the Stop
    /// hook let it through) wakes the agent with ci-fix's text without asking,
    /// within the limit the Stop hook shares; past it, the step is offered.
    #[cfg(unix)]
    #[tokio::test]
    async fn ci_gh_wakes_the_agent_when_ci_goes_red_after_its_stop() {
        use crate::context::{AS_CALLER, Caller};
        use crate::work::PrLookup;
        use std::sync::Arc;
        use valkyrie_proto::{ItemChange, NewItem, ReviewAction, Size, SpawnSpec};
        let dir = std::env::temp_dir().join(format!("valkyrie-cigh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .status();
        assert!(git.unwrap().success());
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
        registry.supervisor.locked().context_on = Some(|| true);
        let root = project::root(&dir);
        let now = crate::session::now_ms() / 1000;
        let ci = {
            let store = registry.context.locked();
            let new = NewDecision {
                cwd: root.clone(),
                title: "Checks to run before shipping".into(),
                body: "template: ship\nci: gh\nchecks: cargo test".into(),
                kind: DecisionKind::Policy,
                propose: true,
                supersedes: None,
                review_every: None,
                session: None,
                scope: None,
            };
            let d = store.decide(&new, Provenance::default(), now).unwrap();
            store
                .review(&root, d.id, &ReviewAction::Accept, None, None, now)
                .unwrap();
            d.id
        };
        let spawn = || {
            let spec = SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                cwd: Some(dir.clone()),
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
        let url = "https://github.com/o/r/pull/1";
        let s = spawn();
        {
            let b = registry.backlog.locked();
            let new = NewItem {
                title: "item".into(),
                cwd: Some(dir.clone()),
                ..Default::default()
            };
            let item = b.add(&new, "human", 1).unwrap();
            let open = ItemChange::Status {
                status: ItemStatus::Open,
            };
            b.change(item.id, &open, 1).unwrap();
            b.taken(
                item.id,
                s.info().id,
                registry.boot,
                &[],
                None,
                Some(url),
                None,
                1,
            )
            .unwrap();
        }
        AS_CALLER.with(|cell| {
            *cell.borrow_mut() = Some(Box::new(|| Caller {
                agent: None,
                session: None,
                bridge: false,
                desktop: false,
            }))
        });
        // A check outside GitHub Actions: nothing to rerun, so it's ci-fix.
        fn red(head: &'static str) -> PrLookup {
            Arc::new(move |_, pr| Pr::Open {
                url: pr.to_owned(),
                failed: vec![Check {
                    name: "bamboo".into(),
                    url: String::new(),
                    run: None,
                    cancelled: false,
                }],
                conflicts: None,
                head: head.into(),
                settled: true,
                author: String::new(),
            })
        }
        let id = s.info().id;
        registry.ship_merged_prs(red("h1")).await;
        let flag = registry.flag_of(&s, id).unwrap();
        assert!(
            flag.step.is_none() && !flag.working,
            "ci-fix waited for the user: {flag:?}"
        );
        let steps = registry.context.locked().steps(&root, now + 1);
        assert_eq!(
            steps
                .iter()
                .map(|r| (r.taken, r.policy))
                .collect::<Vec<_>>(),
            vec![(StepAction::CiFix, Some(ci))]
        );
        assert_eq!(
            registry.context.locked().ci_fix_blocks(&root, url, now + 1),
            1
        );
        let log = std::fs::read_to_string(
            dir.join("state/sessions")
                .join(format!("{}.events.jsonl", s.key())),
        )
        .unwrap();
        assert!(log.contains("\"policy\":") && log.contains("\"auto\":true"));

        // The agent pushes, stops, and CI's red again on the new head: the second
        // try, then it's the user's, offered.
        let stop = || {
            s.hook(
                "claude",
                1,
                json!({"hook_event_name": "UserPromptSubmit", "prompt": "fix"}),
            );
            s.hook("claude", 1, json!({"hook_event_name": "Stop"}));
        };
        stop();
        registry.ship_merged_prs(red("h2")).await;
        assert_eq!(
            registry.context.locked().ci_fix_blocks(&root, url, now + 1),
            2
        );
        stop();
        registry.ship_merged_prs(red("h3")).await;
        let flag = registry.flag_of(&s, id).unwrap();
        assert_eq!(
            flag.step.map(|s| s.action),
            Some(StepAction::CiFix),
            "past the limit the step is the user's"
        );
        AS_CALLER.with(|cell| *cell.borrow_mut() = None);
        s.kill();
        // Best effort: on Windows a just-killed child can still hold the dir.
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_the_repo_and_job_from_github_names() {
        assert_eq!(
            repo_of("https://github.com/bjschnell/Valkyrie/pull/115").as_deref(),
            Some("bjschnell/Valkyrie")
        );
        assert_eq!(repo_of("nope"), None);
        assert_eq!(job("ci / windows-latest"), "windows-latest");
        assert_eq!(job("lint"), "lint");
    }
}
