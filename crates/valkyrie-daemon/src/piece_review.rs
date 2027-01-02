//! The review of a piece's pull request (backlog #571): when the PR of a
//! feature's piece reads green, a fresh agent that didn't write it checks it
//! against the piece in a worktree of its own, one per head, one at a time in a
//! repository. It answers with `valk verdict`. What it finds is typed to the
//! piece's agent, whose next green head is reviewed again; after two rounds with
//! findings, an agent that stops without a fix, or a reviewer that ends without
//! an answer, it's the orchestrator's to settle, or the user's with none.
//!
//! Until then nobody is asked to merge it (`PieceReview::holds`), for `HOLD` from
//! the green read at most, the wait for a turn included. A head that only merges
//! its base in keeps its verdict. Each feature says whether its pieces are
//! reviewed (`Item::reviews`), else `piece_reviews` does, off by default since a
//! review costs quota (backlog #634). Off, past `quota_hold` or `FIVE_HOUR_HOLD`,
//! after `MOST` reviews of a pull request, or with the supervisor or Context off,
//! no review starts and none is waited for.

use crate::Registry;
use crate::context::Peer;
use crate::lock::Locked;
use crate::work::Pr;
use crate::worktree;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use valkyrie_context::backlog::{self, NoteOrigin};
use valkyrie_context::digest::pr_label;
use valkyrie_context::lifecycle::PrSeen;
use valkyrie_context::project;
use valkyrie_proto::NoWindow;
use valkyrie_proto::flow::{self, pr_number};
use valkyrie_proto::{
    AgentState, ContextProfile, Item, ItemStatus, PieceReview, Reply, SessionId, SpawnSpec,
};

/// The setting, and the environment variable that overrides it for one run.
pub(crate) const KEY: &str = "piece_reviews";
const ENV: &str = "VALK_PIECE_REVIEWS";
/// Set in a reviewer's session: the merge guard refuses its pushes and merges.
pub const REVIEWER_ENV: &str = "VALK_REVIEWER";

const EVERY: Duration = Duration::from_secs(5);
const MINUTE: u64 = 60_000;
/// How long a head's review holds the merge back, from its green read.
const HOLD: u64 = 45 * MINUTE;
/// A review under way is given up this long after it started.
const GIVE_UP: u64 = 90 * MINUTE;
/// How long a reviewer may rest without an answer: a build may run behind it.
const SILENT: u64 = 5 * MINUTE;
/// How long the piece's agent, told what was found, may be doing nothing.
const IDLE: u64 = 10 * MINUTE;
/// After a key in the piece's session, its composer may hold a draft.
const TYPING: u64 = MINUTE;
/// Rounds with findings before it's someone else's to settle.
const ROUNDS: u32 = 2;
/// Reviews started on one pull request, whatever they found: each costs about as much
/// as an agent's turn on the piece (backlog #635).
const MOST: u32 = 2;
/// The share of the five-hour window past which none starts: a review can take a good
/// part of what's left, and that's the user's own work first.
const FIVE_HOUR_HOLD: u8 = 70;
/// The model a Claude reviewer runs on, in place of the piece's own.
const MODEL_KEY: &str = "review_model";
/// Longest answer: it becomes a note on the item.
const MAX_ANSWER: usize = 3500;
const FETCH_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    /// Not read green yet.
    #[default]
    New,
    /// Waits its turn.
    Queued,
    Running {
        session: SessionId,
        started_ms: u64,
    },
    /// What it checked.
    Passed(String),
    /// Its piece's agent has what was found, or is about to.
    Found {
        #[serde(default)]
        told: Option<Told>,
    },
    /// Not settled by the review: why.
    Unsettled(String),
    /// No review in time.
    Late,
    /// Green while reviews were off.
    Skipped,
}

/// When the piece's agent was told, and how many prompts it had had by then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Told {
    prompts: u64,
    at_ms: u64,
    /// When it was seen at rest after that.
    rested_ms: Option<u64>,
}

/// One pull request's review.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
struct Track {
    item: u32,
    project: PathBuf,
    branch: Option<String>,
    head: String,
    /// The patch id of its own change at `head`; empty when git couldn't say.
    patch: String,
    state: State,
    /// Since when it's in `state`.
    since_ms: u64,
    green_ms: u64,
    /// Reviews that found something.
    rounds: u32,
    /// Reviews started on it.
    #[serde(default)]
    started: u32,
    /// What the last of them found.
    found: Option<String>,
    /// `HOLD` was over when it answered.
    late: bool,
    /// The daemon boot its sessions are from.
    boot: u64,
    /// The worktree reviews of it run in, kept from one round to the next.
    checkout: Option<PathBuf>,
}

impl Track {
    fn to(&mut self, state: State, now: u64) {
        (self.state, self.since_ms) = (state, now);
    }

    fn overdue(&self, now: u64) -> bool {
        now.saturating_sub(self.green_ms) >= HOLD
    }

    /// What there is to say of it when you'd be asked to merge `url`.
    fn shown(&self, url: &str, now: u64) -> Option<PieceReview> {
        let under_way = matches!(self.state, State::Queued | State::Running { .. });
        let overdue = under_way && self.overdue(now);
        let (holds, note) = match &self.state {
            State::New | State::Skipped => return None,
            State::Running { .. } if overdue => {
                (false, "not reviewed in time, still under way".to_owned())
            }
            State::Queued | State::Running { .. } if !overdue => {
                (true, format!("review of {}", pr_label(url)))
            }
            State::Queued | State::Running { .. } | State::Late => {
                (false, "not reviewed in time".into())
            }
            State::Passed(_) => (false, "reviewed".into()),
            State::Found { .. } if self.late => {
                (false, "its late review found something to fix".into())
            }
            State::Found { .. } => (true, format!("fixes to {} from its review", pr_label(url))),
            State::Unsettled(why) => (false, why.clone()),
        };
        let since_ms = match overdue {
            true => self.green_ms + HOLD,
            false => self.since_ms,
        };
        Some(PieceReview {
            holds,
            note,
            since_ms,
        })
    }
}

/// Kept in `<state>/piece-reviews.json`, so a restart reviews no head twice.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Book {
    prs: BTreeMap<String, Track>,
    /// Reviewers that are done, with when that was and their daemon's boot.
    done: Vec<(SessionId, u64, u64)>,
    /// What was last published of each pull request.
    #[serde(skip)]
    shown: HashMap<String, PieceReview>,
    /// Tests set this instead of the setting.
    #[serde(skip)]
    on: Option<bool>,
    #[serde(skip)]
    path: PathBuf,
}

impl Book {
    pub(crate) fn load(path: PathBuf) -> Self {
        let mut book: Book = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        book.path = path;
        book
    }

    fn save(&self) {
        let write = || -> Result<()> {
            if let Some(dir) = self.path.parent() {
                valkyrie_proto::ensure_private_dir(dir)?;
            }
            let tmp = self.path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
            Ok(std::fs::rename(&tmp, &self.path)?)
        };
        if let Err(e) = write() {
            tracing::warn!("couldn't save the pieces' reviews: {e:#}");
        }
    }

    /// Whether `piece`'s pull request is reviewed: as its feature says, else
    /// as the setting does.
    fn enabled(&self, piece: &Item, items: &[Item]) -> bool {
        chosen(piece, items).unwrap_or_else(|| self.on.unwrap_or_else(on))
    }

    /// Lets `url`'s reviewer go, if one is at work.
    fn drop_reviewer(&mut self, url: &str, now: u64) {
        if let Some(t) = self.prs.get(url)
            && let State::Running { session, .. } = t.state
        {
            self.done.push((session, now, t.boot));
        }
    }
}

/// Whether pieces are reviewed. Off unless the file (or `$VALK_PIECE_REVIEWS`)
/// says `on` or `true`: each review costs quota, so it's asked for.
pub(crate) fn on() -> bool {
    let yes = |v: &str| matches!(v.trim().trim_matches('"'), "true" | "on");
    match std::env::var(ENV) {
        Ok(v) => yes(&v),
        Err(_) => valkyrie_proto::setting(KEY).is_some_and(|v| yes(&v)),
    }
}

/// What the feature `piece` is under says of reviews, if it does.
fn chosen(piece: &Item, items: &[Item]) -> Option<bool> {
    items.iter().find(|i| Some(i.id) == piece.parent)?.reviews
}

/// The agent and model a piece's reviewer runs on: the piece's own, but for the
/// model `review_model` names for Claude's.
fn reviewer_for(item: &Item, claude_model: Option<String>) -> (String, String) {
    let (agent, model) = item.launch.as_ref().map_or_else(
        || ("claude".into(), String::new()),
        |l| (l.agent.clone(), l.model.clone()),
    );
    match claude_model.filter(|m| agent == "claude" && !m.is_empty()) {
        Some(cheaper) => (agent, cheaper),
        None => (agent, model),
    }
}

/// `review_model` from `settings.toml`.
fn review_model() -> Option<String> {
    valkyrie_proto::setting(MODEL_KEY).map(|v| v.trim().trim_matches('"').to_owned())
}

/// Runs `git args` in `dir` with the user's own config, so a fetch finds their
/// credentials; it never asks for one.
pub(crate) fn git(dir: &Path, args: &[&str], timeout: Duration) -> Result<()> {
    let mut child = Command::new("git")
        .no_window()
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("couldn't run git")?;
    let started = std::time::Instant::now();
    loop {
        match child.try_wait()? {
            Some(status) if status.success() => return Ok(()),
            Some(_) => bail!("git {} failed", args.first().unwrap_or(&"")),
            None if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(50)),
            None => {
                let _ = child.kill();
                let _ = child.wait();
                bail!("git {} took too long", args.first().unwrap_or(&""));
            }
        }
    }
}

/// The patch id of what `head` changes against the default branch; empty when git
/// can't say. A head made on GitHub is fetched first.
fn own_change(repo: &Path, branch: Option<&str>, head: &str) -> String {
    let commit = format!("{head}^{{commit}}");
    let here = || worktree::git_out(repo, &["rev-parse", "--verify", "--quiet", &commit]).is_ok();
    if !here()
        && let Some(branch) = branch.filter(|b| worktree::valid(b).is_ok())
    {
        let _ = git(repo, &["fetch", "--quiet", "origin", branch], FETCH_TIMEOUT);
    }
    let Some(default) = worktree::default_branch(repo).filter(|_| here()) else {
        return String::new();
    };
    let remote = format!("refs/remotes/origin/{default}");
    let base = match worktree::git_out(repo, &["rev-parse", "--verify", "--quiet", &remote]) {
        Ok(_) => remote,
        Err(_) => default,
    };
    let range = format!("{base}...{head}");
    worktree::patch_ids(repo, &["diff", &range])
        .pop()
        .unwrap_or_default()
}

/// `head` checked out, on no branch, in the folder `url`'s reviews run in:
/// `<repo>-review-pr-12`, beside the repository. What an earlier reviewer changed
/// in tracked files there is dropped.
fn check_out(repo: &Path, url: &str, head: &str) -> Result<PathBuf> {
    let n = pr_number(url).context("not a pull request's address")?;
    let root = valkyrie_proto::canonical(&project::root(repo))?;
    let name = root.file_name().context("the repository has no name")?;
    let mut leaf = name.to_os_string();
    leaf.push(format!("-review-pr-{n}"));
    let dir = root.with_file_name(leaf);
    if dir.is_dir() {
        // Only a worktree of this repository, never a folder that happens to be there.
        if project::root(&dir) != project::root(&root) || project::checkout(&dir) != dir {
            bail!("{} is in the way", dir.display());
        }
        git(
            &dir,
            &["checkout", "--quiet", "--force", "--detach", head],
            worktree::GIT_TIMEOUT,
        )?;
    } else {
        let to = dir.to_string_lossy();
        git(
            &root,
            &["worktree", "add", "--quiet", "--detach", &to, head],
            worktree::GIT_TIMEOUT,
        )?;
    }
    Ok(dir)
}

impl Registry {
    /// `ClientMsg::PieceReviews`.
    pub(crate) fn piece_reviews(&self, set: Option<bool>, peer: Option<Peer>) -> Result<Reply> {
        if let Some(on) = set {
            self.caller(peer)
                .vouch("turning reviews of pieces on or off")?;
            valkyrie_proto::set_setting(KEY, if on { "on" } else { "off" })
                .context("couldn't save the setting in settings.toml")?;
        }
        Ok(Reply::Text {
            text: if on() { "on" } else { "off" }.into(),
        })
    }

    /// Whether session `id` is a reviewer's: it isn't work of the user's to see
    /// to, nor one of the sessions `max_running` counts.
    pub(crate) fn is_reviewer(&self, id: SessionId) -> bool {
        let book = self.piece_reviews.locked();
        book.done
            .iter()
            .any(|(s, _, boot)| *s == id && *boot == self.boot)
            || book.prs.values().any(|t| {
                t.boot == self.boot
                    && matches!(t.state, State::Running { session, .. } if session == id)
            })
    }

    /// What was last published of `url`'s review.
    pub(crate) fn review_shown(&self, url: &str) -> Option<PieceReview> {
        self.piece_reviews.locked().shown.get(url).cloned()
    }

    /// The pull requests nobody is asked to merge yet: their piece's review isn't
    /// over, or GitHub refuses the merge (`flow::held`).
    pub(crate) fn held_merges(&self) -> Vec<String> {
        let mut held: Vec<String> = {
            let book = self.piece_reviews.locked();
            let held = book.shown.iter().filter(|(_, r)| r.holds);
            held.map(|(url, _)| url.clone()).collect()
        };
        let prs = self.watching.locked().all();
        let refused = prs.into_iter().filter(|p| flow::held(p).is_some());
        held.extend(refused.map(|p| p.url));
        held
    }

    /// `prs` less those.
    pub(crate) fn unheld(&self, mut prs: Vec<String>) -> Vec<String> {
        let held = self.held_merges();
        prs.retain(|url| !held.contains(url));
        prs
    }

    /// The reviews of the pull requests of the repository `cwd` is in, by number.
    pub(crate) fn reviews_around(&self, cwd: &Path) -> Vec<(u32, PieceReview)> {
        let all: Vec<(PathBuf, u32, PieceReview)> = {
            let book = self.piece_reviews.locked();
            book.shown
                .iter()
                .filter_map(|(url, r)| {
                    let t = book.prs.get(url)?;
                    Some((t.project.clone(), pr_number(url)?, r.clone()))
                })
                .collect()
        };
        if all.is_empty() {
            return Vec::new();
        }
        let root = project::root(cwd);
        all.into_iter()
            .filter(|(p, ..)| project::root(p) == root)
            .map(|(_, n, r)| (n, r))
            .collect()
    }

    /// What `item`'s review says beyond a word, for its orchestrator.
    pub(crate) fn review_said(&self, item: &Item) -> Option<String> {
        let book = self.piece_reviews.locked();
        let t = book.prs.get(item.pr.as_deref()?)?;
        let cut = |s: &str| -> String { backlog::one_line(s).chars().take(600).collect() };
        match (&t.state, &t.found) {
            (State::Passed(checked), _) => Some(format!("its reviewer checked: {}", cut(checked))),
            (State::Unsettled(_), Some(found)) => Some(format!(
                "it found: {} (whole: `valk todo show {}`)",
                cut(found),
                item.number
            )),
            _ => None,
        }
    }

    /// Whether Valkyrie may start or type a review for `item` now: never for a
    /// piece the user keeps for themselves (backlog #572).
    fn may_review(&self, item: &Item, items: &[Item], now: u64) -> bool {
        let (agent, _) = reviewer_for(item, None);
        let on = self.piece_reviews.locked().enabled(item, items);
        on && !item.kept()
            && self.may_type()
            && self.quota_held(&agent, now / 1000).is_none()
            && !self.five_hour_past(&agent, FIVE_HOUR_HOLD, now / 1000)
    }

    /// The PR poll read `pr` at `url` for `item`, asked at `asked_ms`: a new green
    /// head queues a review, one that only merged its base in keeps the last.
    pub(crate) async fn review_seen(
        &self,
        item: &Item,
        items: &[Item],
        url: &str,
        pr: &Pr,
        asked_ms: u64,
    ) {
        let head = match pr {
            Pr::Open { head, .. } if !head.is_empty() => head,
            Pr::Merged { .. } | Pr::Closed { .. } => return self.review_over(url).await,
            _ => return,
        };
        let piece = item
            .parent
            .is_some_and(|p| items.iter().any(|i| i.id == p && i.id != item.id));
        // An agent's text the user hasn't accepted never reaches a prompt (ADR-0007).
        let (true, ItemStatus::Open, false) = (piece, item.status, item.unaccepted) else {
            return;
        };
        let Some(project) = item.project.clone() else {
            return;
        };
        let known = self.piece_reviews.locked().prs.get(url).cloned();
        let patch = match &known {
            Some(t) if t.head == *head => t.patch.clone(),
            _ => {
                let (dir, branch, head) = (project.clone(), item.branch.clone(), head.clone());
                tokio::task::spawn_blocking(move || own_change(&dir, branch.as_deref(), &head))
                    .await
                    .unwrap_or_default()
            }
        };
        let green = matches!(
            crate::lifecycle::seen(pr),
            Some(PrSeen::Open { green: true, .. })
        );
        let now = crate::session::now_ms();
        let may = self.may_review(item, items, now);
        {
            let mut book = self.piece_reviews.locked();
            let same = book
                .prs
                .get(url)
                .is_some_and(|t| t.head == *head || (!patch.is_empty() && t.patch == patch));
            if !same {
                book.drop_reviewer(url, now);
            }
            let boot = self.boot;
            let t = book.prs.entry(url.to_owned()).or_default();
            (t.item, t.project, t.branch) = (item.id, project, item.branch.clone());
            let before = t.clone();
            (t.head, t.patch) = (head.clone(), patch);
            if !same {
                (t.boot, t.late) = (boot, false);
                t.to(State::New, now);
            }
            match &t.state {
                State::New if green => {
                    t.green_ms = now;
                    t.to(
                        if !may {
                            State::Skipped
                        } else if t.rounds >= ROUNDS || t.started >= MOST {
                            State::Unsettled("changed since its last review".into())
                        } else {
                            State::Queued
                        },
                        now,
                    );
                }
                State::Found {
                    told:
                        Some(Told {
                            rested_ms: Some(rested),
                            ..
                        }),
                } if asked_ms > *rested => {
                    t.to(State::Unsettled(UNFIXED.into()), now);
                }
                _ => {}
            }
            if *t != before {
                book.save();
            }
        }
        self.show_reviews(now);
    }

    /// `url` merged or closed: its reviews are over.
    async fn review_over(&self, url: &str) {
        let now = crate::session::now_ms();
        let gone = {
            let mut book = self.piece_reviews.locked();
            book.drop_reviewer(url, now);
            let Some(t) = book.prs.remove(url) else {
                return;
            };
            book.save();
            t
        };
        self.show_reviews(now);
        if let Some(dir) = gone.checkout {
            // After its reviewer, if one was still there, has let go of it.
            tokio::spawn(async move {
                tokio::time::sleep(EVERY * 3).await;
                let _ = tokio::task::spawn_blocking(move || {
                    if !dir.is_dir() {
                        return;
                    }
                    let _ = git(
                        &dir,
                        &["checkout", "--quiet", "--force"],
                        worktree::GIT_TIMEOUT,
                    );
                    let (_, said) = worktree::remove(&gone.project, &dir, None, None);
                    tracing::info!(said, "a review's worktree");
                })
                .await;
            });
        }
    }

    /// `ClientMsg::ReviewVerdict`: from the reviewer's own session, once.
    pub(crate) fn review_verdict(
        &self,
        pass: bool,
        text: &str,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        let Some(session) = self.caller(peer).session else {
            bail!("only a reviewer Valkyrie started answers with a verdict");
        };
        let id = session.info().id;
        let text = text.trim();
        if text.is_empty() {
            bail!("say what you {}", if pass { "checked" } else { "found" });
        }
        if text.chars().count() > MAX_ANSWER {
            bail!("at most {MAX_ANSWER} characters: each problem and how to see it");
        }
        let now = crate::session::now_ms();
        let (url, item, round) = {
            let mut book = self.piece_reviews.locked();
            let boot = self.boot;
            let found = book.prs.iter_mut().find(|(_, t)| {
                t.boot == boot && matches!(t.state, State::Running { session, .. } if session == id)
            });
            let Some((url, t)) = found else {
                bail!(
                    "you aren't reviewing a pull request now: you've answered, or it changed; stop here"
                );
            };
            t.late = t.overdue(now);
            if pass {
                t.found = None;
                t.to(State::Passed(text.to_owned()), now);
            } else {
                t.rounds += 1;
                t.found = Some(text.to_owned());
                if t.rounds >= ROUNDS {
                    t.to(
                        State::Unsettled("its second review still found problems".into()),
                        now,
                    );
                } else {
                    t.to(State::Found { told: None }, now);
                }
            }
            let out = (url.clone(), t.item, t.rounds);
            book.done.push((id, now, boot));
            book.save();
            out
        };
        tracing::info!(session = id, url, pass, "a piece was reviewed");
        if !pass {
            let note = format!("Review {round} of {} found:\n{text}", pr_label(&url));
            let by = session.agent_behind().unwrap_or_else(|| "claude".into());
            let noted =
                self.backlog
                    .locked()
                    .note(item, &by, &note, NoteOrigin::Aside(None), now / 1000);
            if let Err(e) = noted {
                tracing::warn!(item, "couldn't note a review: {e:#}");
            }
            self.refresh_items();
        }
        self.show_reviews(now);
        Ok(Reply::Text {
            text: "Noted. You're done: stop here.".into(),
        })
    }

    /// One look at every review: gives up what's overdue, tells agents what was
    /// found, and starts the next in each repository.
    pub(crate) async fn review_tick(self: &Arc<Self>, now: u64) {
        let items = self.backlog.locked().load();
        let urls: Vec<String> = self.piece_reviews.locked().prs.keys().cloned().collect();
        for url in &urls {
            let on = self.piece_reviews.locked().prs.get(url).map(|t| t.item);
            let open = items
                .iter()
                .any(|i| Some(i.id) == on && !i.closed() && i.pr.as_deref() == Some(url.as_str()));
            if open {
                self.review_step(url, &items, now);
            } else {
                // Shipped or dropped by hand, or its item has another now.
                self.review_over(url).await;
            }
        }
        self.close_reviewers(now);
        let next: Vec<String> = {
            let book = self.piece_reviews.locked();
            let busy: BTreeSet<&PathBuf> = book
                .prs
                .values()
                .filter(|t| matches!(t.state, State::Running { .. }))
                .map(|t| &t.project)
                .collect();
            let mut queued: BTreeMap<&PathBuf, (u64, &String)> = BTreeMap::new();
            for (url, t) in &book.prs {
                if t.state != State::Queued || busy.contains(&t.project) {
                    continue;
                }
                let first = queued.entry(&t.project).or_insert((t.green_ms, url));
                *first = (*first).min((t.green_ms, url));
            }
            queued.into_values().map(|(_, url)| url.clone()).collect()
        };
        for url in next {
            let what = format!("a review of {}", pr_label(&url));
            if (self.memory_held(&format!("review {url}"), &what, None)).is_some() {
                continue;
            }
            if let Err(e) = self.start_review(&url, &items, now).await {
                tracing::warn!(url, "couldn't start a review: {e:#}");
                let mut book = self.piece_reviews.locked();
                if let Some(t) = book.prs.get_mut(&url).filter(|t| t.state == State::Queued) {
                    t.to(State::Unsettled("its review couldn't start".into()), now);
                    book.save();
                }
            }
        }
        self.show_reviews(now);
    }

    fn review_step(&self, url: &str, items: &[Item], now: u64) {
        let Some(was) = self.piece_reviews.locked().prs.get(url).cloned() else {
            return;
        };
        let Some(item) = items.iter().find(|i| i.id == was.item) else {
            return;
        };
        let mut t = was.clone();
        match &was.state {
            State::Queued if !self.may_review(item, items, now) => t.to(State::Skipped, now),
            State::Queued if was.overdue(now) => t.to(State::Late, now),
            State::Running {
                session,
                started_ms,
            } => {
                let ended = |t: &mut Track, why: &str| t.to(State::Unsettled(why.into()), now);
                let info = self
                    .get(*session)
                    .ok()
                    .filter(|s| !s.exited())
                    .map(|s| (s.resting(), s.info().status.since_ms));
                if item.kept() || !self.piece_reviews.locked().enabled(item, items) {
                    t.to(State::Skipped, now);
                } else if was.boot != self.boot {
                    // It went with the daemon, unanswered: it takes its turn again.
                    t.boot = self.boot;
                    t.to(State::Queued, now);
                } else if now.saturating_sub(*started_ms) >= GIVE_UP {
                    ended(&mut t, "its review never finished");
                } else {
                    match info {
                        None => ended(&mut t, "its reviewer went away without an answer"),
                        Some((true, since))
                            if now.saturating_sub(since.max(*started_ms)) >= SILENT =>
                        {
                            ended(&mut t, "its reviewer stopped without an answer")
                        }
                        Some(_) => {}
                    }
                }
            }
            // Turned off, or past the quota: no fix would be reviewed, so none is
            // waited for.
            State::Found { .. } if !self.may_review(item, items, now) => {
                t.to(State::Unsettled("its review found problems".into()), now)
            }
            State::Found { told } => self.tell_found(url, item, &mut t, told.clone(), now),
            _ => {}
        }
        if t == was {
            return;
        }
        let mut book = self.piece_reviews.locked();
        // A verdict or a new head came in between: the next look takes it from there.
        if book.prs.get(url) != Some(&was) {
            return;
        }
        if !matches!(t.state, State::Running { .. }) && was.boot == self.boot {
            book.drop_reviewer(url, now);
        }
        book.prs.insert(url.to_owned(), t);
        book.save();
    }

    /// Types what a review found to the piece's agent once it rests, and sees that
    /// it does something about it.
    fn tell_found(&self, url: &str, item: &Item, t: &mut Track, told: Option<Told>, now: u64) {
        let unsettled = |t: &mut Track, why: &str| t.to(State::Unsettled(why.into()), now);
        let agent = item
            .sessions
            .iter()
            .rev()
            .filter(|_| item.boot == self.boot)
            .filter_map(|id| self.get(*id).ok())
            .find(|s| !s.exited() && s.agent_behind().is_some() && s.runs_agent());
        let Some(agent) = agent.filter(|_| self.may_type()) else {
            return unsettled(t, "its review found problems and no agent is on it");
        };
        let info = agent.info();
        let still = now.saturating_sub(info.status.since_ms.max(t.since_ms));
        let working = info.status.state == AgentState::Working;
        let Some(mut told) = told else {
            if agent.resting() && now.saturating_sub(info.last_input_ms) >= TYPING {
                let what = format!("what a review of {} found", pr_label(url));
                if (self.memory_held(&format!("found {url}"), &what, Some(agent.id))).is_some() {
                    return;
                }
                let found = t.found.clone().unwrap_or_default();
                let prompts = agent.prompts();
                agent.prompt(&backlog::review_found(url, &found));
                agent.log_step(json!({
                    "trigger": "review",
                    "reason": format!("a review of {} found something", pr_label(url)),
                    "action": "prompt",
                    "auto": true,
                }));
                t.state = State::Found {
                    told: Some(Told {
                        prompts,
                        at_ms: now,
                        rested_ms: None,
                    }),
                };
            } else if !working && still >= IDLE {
                unsettled(t, "its review found problems its agent hasn't taken");
            }
            return;
        };
        if working {
            told.rested_ms = None;
        } else if now.saturating_sub(info.status.since_ms.max(told.at_ms)) >= IDLE {
            return unsettled(t, UNFIXED);
        } else if agent.resting() && agent.prompts() > told.prompts && told.rested_ms.is_none() {
            // It may have pushed a fix: read the pull request before judging.
            told.rested_ms = Some(crate::session::now_ms());
            self.poll_now.notify_one();
        }
        t.state = State::Found { told: Some(told) };
    }

    /// Starts the reviewer of `url`.
    async fn start_review(self: &Arc<Self>, url: &str, items: &[Item], now: u64) -> Result<()> {
        let Some(t) = self.piece_reviews.locked().prs.get(url).cloned() else {
            return Ok(());
        };
        let item = items
            .iter()
            .find(|i| i.id == t.item)
            .context("its item is gone")?;
        let (agent, model) = reviewer_for(item, review_model());
        let (repo, at, head) = (t.project.clone(), url.to_owned(), t.head.clone());
        let dir = tokio::task::spawn_blocking(move || check_out(&repo, &at, &head)).await??;
        let proof = self.pr_proof(url, Some(item.id), Some(&t.head));
        let brief = backlog::review_brief(item, url, t.found.as_deref(), proof.as_ref());
        let spec = SpawnSpec {
            command: crate::backlog::agent_command(&agent, &model, brief),
            cwd: Some(dir.clone()),
            name: Some(format!("review {}", pr_label(url))),
            size: crate::dispatch::SIZE,
            env: vec![(REVIEWER_ENV.into(), Some("1".into()))],
            profile: Some(ContextProfile::Lean),
            ..Default::default()
        };
        let Reply::Session { info } = crate::spawn(self, spec)? else {
            bail!("no session came of it");
        };
        let mut book = self.piece_reviews.locked();
        let boot = self.boot;
        match book.prs.get_mut(url) {
            Some(now_at) if now_at.state == State::Queued && now_at.head == t.head => {
                (now_at.boot, now_at.checkout) = (boot, Some(dir));
                now_at.started += 1;
                now_at.to(
                    State::Running {
                        session: info.id,
                        started_ms: now,
                    },
                    now,
                );
            }
            _ => book.done.push((info.id, now, boot)),
        }
        book.save();
        tracing::info!(session = info.id, url, "started a review");
        Ok(())
    }

    /// Closes the reviewers that are done, once their turn is over and nobody is
    /// looking at them.
    fn close_reviewers(&self, now: u64) {
        let done = self.piece_reviews.locked().done.clone();
        let mut gone = Vec::new();
        for (id, since, boot) in done {
            let live = self.get(id).ok().filter(|_| boot == self.boot);
            match live {
                None => gone.push(id),
                Some(s) if s.exited() || s.resting() || now.saturating_sub(since) >= MINUTE => {
                    if s.info().clients == 0 {
                        let _ = self.kill_session(id);
                        gone.push(id);
                    }
                }
                Some(_) => {}
            }
        }
        if !gone.is_empty() {
            let mut book = self.piece_reviews.locked();
            book.done.retain(|(id, ..)| !gone.contains(id));
            book.save();
        }
    }

    /// Publishes where each review is, if that changed: to Flow, by the PRs the
    /// poll watches, and to the sessions' rows and the Inbox.
    fn show_reviews(&self, now: u64) {
        let (shown, changed) = {
            let mut book = self.piece_reviews.locked();
            let shown: HashMap<String, PieceReview> = book
                .prs
                .iter()
                .filter_map(|(url, t)| Some((url.clone(), t.shown(url, now)?)))
                .collect();
            let changed = book.shown != shown;
            book.shown = shown.clone();
            (shown, changed)
        };
        self.watching.locked().set_reviews(&shown);
        if changed {
            self.reclassify_all();
            self.host.changed.notify_one();
        }
    }
}

const UNFIXED: &str = "its agent stopped without fixing what its review found";

pub(crate) async fn run(registry: Arc<Registry>) {
    let mut interval = tokio::time::interval(EVERY);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        registry.review_tick(crate::session::now_ms()).await;
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::context::{AS_CALLER, Caller};
    use crate::session::Session;
    use valkyrie_proto::{ItemChange, NewItem, Size};

    const URL: &str = "https://github.com/o/r/pull/12";

    struct World {
        dir: PathBuf,
        repo: PathBuf,
        registry: Arc<Registry>,
        piece: u32,
    }

    fn run_git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    impl World {
        /// A repository with a feature of one piece, its pull request on `feat`.
        fn new(tag: &str) -> World {
            *crate::backlog::AGENT_STANDIN.locked() = Some(vec!["sleep".into(), "30".into()]);
            let dir = std::env::temp_dir().join(format!("valk-rev-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("app")).unwrap();
            let dir = valkyrie_proto::canonical(&dir).unwrap();
            let repo = dir.join("app");
            run_git(&repo, &["init", "-q", "-b", "main"]);
            run_git(&repo, &["commit", "-q", "--allow-empty", "-m", "init"]);
            run_git(&repo, &["checkout", "-q", "-b", "feat"]);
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
            registry.piece_reviews.locked().on = Some(true);
            let mut w = World {
                dir,
                repo,
                registry,
                piece: 0,
            };
            let root = w.item(None);
            w.piece = w.item(Some(root));
            let b = w.registry.backlog.locked();
            let (pr, at) = (Some(URL), Some(w.repo.clone()));
            b.taken(w.piece, 999, 0, &[], Some("feat"), pr, at, 1)
                .unwrap();
            drop(b);
            w
        }

        fn item(&self, parent: Option<u32>) -> u32 {
            let b = self.registry.backlog.locked();
            let new = NewItem {
                title: "work".into(),
                cwd: Some(self.repo.clone()),
                parent,
                ..Default::default()
            };
            let id = b.add(&new, "human", 1).unwrap().id;
            let status = ItemStatus::Open;
            b.change(id, &ItemChange::Status { status }, 1).unwrap();
            id
        }

        fn commit(&self, file: &str, text: &str) -> String {
            std::fs::write(self.repo.join(file), text).unwrap();
            run_git(&self.repo, &["add", "."]);
            run_git(&self.repo, &["commit", "-q", "-m", file]);
            run_git(&self.repo, &["rev-parse", "HEAD"])
        }

        /// A stand-in agent at rest, on the piece when `on`.
        fn agent(&self, on: bool) -> Arc<Session> {
            let spec = SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                cwd: Some(self.repo.clone()),
                size: Size { cols: 80, rows: 10 },
                ..Default::default()
            };
            let Reply::Session { info } = crate::spawn(&self.registry, spec).unwrap() else {
                panic!("no session");
            };
            if on {
                let b = self.registry.backlog.locked();
                b.launched(self.piece, info.id, self.registry.boot, &[], None, 1)
                    .unwrap();
            }
            let s = self.registry.get(info.id).unwrap();
            s.driven_by("claude");
            turn(&s);
            s
        }

        /// A plain program an agent opened, on the piece.
        fn shell(&self) -> Arc<Session> {
            let spec = SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                cwd: Some(self.repo.clone()),
                size: Size { cols: 80, rows: 10 },
                ..Default::default()
            };
            let Reply::Session { info } = crate::spawn(&self.registry, spec).unwrap() else {
                panic!("no session");
            };
            let b = self.registry.backlog.locked();
            b.launched(self.piece, info.id, self.registry.boot, &[], None, 1)
                .unwrap();
            drop(b);
            let s = self.registry.get(info.id).unwrap();
            s.driven_by("claude");
            s
        }

        /// The poll reads the pull request at `head`.
        async fn read(&self, head: &str, green: bool) {
            let pr = Pr::Open {
                url: URL.into(),
                failed: Vec::new(),
                conflicts: None,
                head: head.into(),
                settled: green,
                author: String::new(),
            };
            self.see(&pr).await;
        }

        async fn see(&self, pr: &Pr) {
            let items = self.registry.backlog.locked().load();
            let item = items.iter().find(|i| i.id == self.piece).unwrap().clone();
            let asked = crate::session::now_ms() + 1;
            self.registry
                .review_seen(&item, &items, URL, pr, asked)
                .await;
        }

        async fn tick(&self, later: u64) {
            let now = crate::session::now_ms() + later;
            self.registry.review_tick(now).await;
        }

        fn shown(&self) -> (bool, String) {
            let r = self.registry.review_shown(URL).expect("no review");
            (r.holds, r.note)
        }

        fn track(&self) -> Track {
            self.registry.piece_reviews.locked().prs[URL].clone()
        }

        fn reviewer(&self) -> Option<Arc<Session>> {
            match self.track().state {
                State::Running { session, .. } => self.registry.get(session).ok(),
                _ => None,
            }
        }

        fn answer(&self, s: &Arc<Session>, pass: bool, text: &str) -> Result<Reply> {
            let session = Some(Arc::clone(s));
            AS_CALLER.with(|c| {
                *c.borrow_mut() = Some(Box::new(move || Caller {
                    agent: Some("claude".into()),
                    session: session.clone(),
                    bridge: false,
                    desktop: false,
                }))
            });
            let out = self.registry.review_verdict(pass, text, None);
            AS_CALLER.with(|c| *c.borrow_mut() = None);
            out
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn event(s: &Arc<Session>, name: &str) {
        let v = json!({"hook_event_name": name, "prompt": "go", "last_assistant_message": "ok"});
        s.hook("claude", 1, v);
    }

    fn turn(s: &Arc<Session>) {
        event(s, "UserPromptSubmit");
        event(s, "Stop");
    }

    /// One review a head: a restart, another read and a merge of the base don't ask
    /// again, a change does. Its reviewer isn't counted, queued or resumed.
    #[tokio::test]
    async fn a_green_head_is_reviewed_once() {
        let w = World::new("once");
        let one = w.commit("a", "1\n");
        w.read(&one, false).await;
        w.tick(0).await;
        assert!(w.registry.review_shown(URL).is_none(), "not green yet");
        w.read(&one, true).await;
        assert_eq!(w.shown(), (true, "review of PR #12".into()));
        w.tick(0).await;
        let reviewer = w.reviewer().expect("no reviewer");
        let at = run_git(&reviewer.info().cwd, &["rev-parse", "HEAD"]);
        assert_eq!(at, one, "at the head, in {:?}", reviewer.info().cwd);
        reviewer.driven_by("claude");
        turn(&reviewer);
        assert!(w.registry.compute_queue().is_empty());
        let items = w.registry.backlog.locked().load();
        assert!(w.registry.running(&items).is_empty());
        w.tick(0).await;
        assert_eq!(w.reviewer().unwrap().id, reviewer.id);

        // It types into no other session, by keys or by prompt.
        let other = w.agent(false);
        let (from, by) = (Some(&*reviewer), Some("claude"));
        assert!(w.registry.let_type(&other, from, by, b"x").is_err());
        assert!(w.registry.type_prompt(other.id, "x", from, by).is_err());
        assert!(w.registry.let_type(&reviewer, from, by, b"x").is_ok());

        // Only its own session answers, and once.
        assert!(w.answer(&other, true, "fine").is_err());
        w.answer(&reviewer, true, "ran it").unwrap();
        assert!(w.answer(&reviewer, false, "wait").is_err());
        assert_eq!(w.shown(), (false, "reviewed".into()));
        w.tick(0).await;
        assert!(w.registry.get(reviewer.id).is_err(), "still open");

        let path = w.registry.piece_reviews.locked().path.clone();
        let kept = Book::load(path);
        assert_eq!(kept.prs[URL].state, State::Passed("ran it".into()));

        // Main merged in, its own change the same: reviewed as it was.
        run_git(&w.repo, &["checkout", "-q", "main"]);
        w.commit("b", "main moved\n");
        run_git(&w.repo, &["checkout", "-q", "feat"]);
        run_git(&w.repo, &["merge", "-q", "--no-edit", "main"]);
        let merged = run_git(&w.repo, &["rev-parse", "HEAD"]);
        w.read(&merged, false).await;
        w.read(&merged, true).await;
        assert_eq!(w.shown(), (false, "reviewed".into()));
        // A change is another review.
        let two = w.commit("a", "2\n");
        w.read(&two, true).await;
        assert!(w.shown().0);
        w.tick(0).await;
        assert!(w.reviewer().is_some());

        w.see(&Pr::merged(URL)).await;
        assert!(w.registry.review_shown(URL).is_none());
    }

    /// Backlog #572: a piece the user keeps is never reviewed, one under way stops,
    /// and findings aren't typed to its agent.
    #[tokio::test]
    async fn a_kept_piece_is_not_reviewed() {
        let w = World::new("kept");
        let keep = |on| {
            let b = w.registry.backlog.locked();
            b.change(w.piece, &ItemChange::Mine { on }, 2).unwrap();
        };
        let one = w.commit("a", "1\n");
        w.read(&one, true).await;
        w.tick(0).await;
        assert!(w.reviewer().is_some() && w.shown().0);
        keep(true);
        w.tick(0).await;
        assert_eq!(w.track().state, State::Skipped);
        assert!(w.registry.held_merges().is_empty());
        let two = w.commit("a", "2\n");
        w.read(&two, true).await;
        assert_eq!(w.track().state, State::Skipped);

        // Handed back, the next head is reviewed; kept with findings, they stay
        // on the card.
        keep(false);
        let three = w.commit("a", "3\n");
        w.read(&three, true).await;
        w.tick(0).await;
        let agent = w.agent(true);
        let prompts = agent.prompts();
        w.answer(&w.reviewer().unwrap(), false, "broken").unwrap();
        keep(true);
        w.tick(TYPING * 2).await;
        assert_eq!(agent.prompts(), prompts);
        assert!(matches!(w.track().state, State::Unsettled(_)));
        assert!(w.registry.held_merges().is_empty());
    }

    /// Findings go to the piece's agent once; its fix is reviewed again, and a
    /// second round with findings is for someone else.
    #[tokio::test]
    async fn findings_go_to_the_pieces_agent_and_end_after_two_rounds() {
        let w = World::new("rounds");
        let agent = w.agent(true);
        // A shell the agent opened, last on the item, isn't told (backlog #645).
        let shell = w.shell();
        let one = w.commit("a", "1\n");
        w.read(&one, true).await;
        w.tick(0).await;
        let reviewer = w.reviewer().unwrap();
        w.answer(&reviewer, false, "the button is dead").unwrap();
        assert_eq!(w.shown(), (true, "fixes to PR #12 from its review".into()));
        let told = |w: &World| matches!(w.track().state, State::Found { told: Some(_) });
        w.tick(2 * MINUTE).await;
        assert!(told(&w), "{:?}", w.track());
        let prompted = |s: &Session| {
            let log = format!("state/sessions/{}.events.jsonl", s.key());
            let log = std::fs::read_to_string(w.dir.join(log)).unwrap_or_default();
            log.contains("a review of PR #12 found something")
        };
        assert!(prompted(&agent) && !prompted(&shell));
        let note = w.registry.backlog.locked().get(w.piece).unwrap().notes;
        assert!(note[0].text.contains("the button is dead") && !note[0].in_brief());
        // At rest, but the pull request may have a fix: read first.
        turn(&agent);
        w.tick(0).await;
        assert!(w.shown().0);
        let two = w.commit("a", "2\n");
        w.read(&two, true).await;
        assert_eq!(w.shown(), (true, "review of PR #12".into()));
        w.tick(0).await;
        let second = w.reviewer().unwrap();
        assert_ne!(second.id, reviewer.id);
        w.answer(&second, false, "still dead").unwrap();
        let end = (false, "its second review still found problems".to_owned());
        assert_eq!(w.shown(), end);
        let item = w.registry.backlog.locked().get(w.piece).unwrap();
        let said = w.registry.review_said(&item).unwrap();
        assert!(said.contains("still dead"), "{said}");
        // Not round again.
        let three = w.commit("a", "3\n");
        w.read(&three, true).await;
        w.tick(0).await;
        assert!(w.reviewer().is_none());
        assert!(!w.shown().0);
    }

    /// An agent that stops with the same head, and a reviewer that dies, leave it
    /// to whoever merges.
    #[tokio::test]
    async fn a_review_that_goes_nowhere_ends() {
        let w = World::new("ends");
        let agent = w.agent(true);
        let one = w.commit("a", "1\n");
        w.read(&one, true).await;
        w.tick(0).await;
        w.answer(&w.reviewer().unwrap(), false, "dead").unwrap();
        w.tick(2 * MINUTE).await;
        turn(&agent);
        w.tick(0).await;
        tokio::time::sleep(Duration::from_millis(5)).await;
        w.read(&one, true).await;
        assert_eq!(w.shown(), (false, UNFIXED.into()));

        let two = w.commit("a", "2\n");
        w.read(&two, true).await;
        w.tick(0).await;
        w.registry.kill_session(w.reviewer().unwrap().id).unwrap();
        w.tick(0).await;
        let gone = "its reviewer went away without an answer";
        assert_eq!(w.shown(), (false, gone.into()));
    }

    /// A merge is held 45 minutes at most, the wait for a turn included; a review
    /// under way still answers.
    #[tokio::test]
    async fn an_overdue_review_stops_holding_the_merge() {
        let w = World::new("late");
        let one = w.commit("a", "1\n");
        w.read(&one, true).await;
        w.tick(0).await;
        let reviewer = w.reviewer().unwrap();
        event(&reviewer, "UserPromptSubmit");
        w.tick(HOLD + MINUTE).await;
        let late = (false, "not reviewed in time, still under way".to_owned());
        assert_eq!(w.shown(), late);
        w.registry
            .piece_reviews
            .locked()
            .prs
            .get_mut(URL)
            .unwrap()
            .green_ms -= HOLD;
        w.answer(&reviewer, false, "dead").unwrap();
        let found = "its late review found something to fix";
        assert_eq!(w.shown(), (false, found.into()));

        // One that never got its turn isn't started then.
        let two = w.commit("a", "2\n");
        w.read(&two, true).await;
        w.tick(HOLD + MINUTE).await;
        assert_eq!(w.shown(), (false, "not reviewed in time".into()));
        assert!(w.reviewer().is_none());
    }

    /// Off, or past the week's quota, nothing is reviewed and nothing held;
    /// turned off, a review under way ends.
    #[tokio::test]
    async fn off_or_past_the_quota_nothing_is_reviewed_or_held() {
        let w = World::new("off");
        let set = |on| w.registry.piece_reviews.locked().on = Some(on);
        let one = w.commit("a", "1\n");
        w.read(&one, true).await;
        w.tick(0).await;
        let reviewer = w.reviewer().unwrap();
        set(false);
        w.tick(0).await;
        assert!(w.registry.review_shown(URL).is_none());
        w.tick(2 * MINUTE).await;
        assert!(w.registry.get(reviewer.id).is_err(), "still open");

        // Findings already in are still told of, but hold nothing.
        set(true);
        let fixed = w.commit("a", "1.5\n");
        w.read(&fixed, true).await;
        w.tick(0).await;
        w.answer(&w.reviewer().unwrap(), false, "dead").unwrap();
        assert!(w.shown().0);
        set(false);
        w.tick(0).await;
        assert_eq!(w.shown(), (false, "its review found problems".into()));

        let two = w.commit("a", "2\n");
        w.read(&two, true).await;
        assert!(w.registry.review_shown(URL).is_none());
        set(true);
        let full = serde_json::json!({"at": crate::session::now_ms() / 1000,
            "limits": [{"name": "seven_day", "used": 100}]});
        let full = serde_json::from_value(full).unwrap();
        w.registry.quota.send_replace(Some(Arc::new(full)));
        let three = w.commit("a", "3\n");
        w.read(&three, true).await;
        w.tick(0).await;
        assert!(w.registry.review_shown(URL).is_none());
        assert!(w.reviewer().is_none());
    }

    /// Backlog #635: a feature's own choice goes over the setting, either way, and
    /// one turned off ends its review under way.
    #[tokio::test]
    async fn a_feature_says_whether_its_pieces_are_reviewed() {
        let w = World::new("chosen");
        w.registry.piece_reviews.locked().on = Some(false);
        let feature = {
            let b = w.registry.backlog.locked();
            b.get(w.piece).unwrap().parent.unwrap()
        };
        let choose = |on| {
            let b = w.registry.backlog.locked();
            b.change(feature, &ItemChange::Reviews { on }, 2).unwrap();
        };
        let one = w.commit("a", "1\n");
        w.read(&one, true).await;
        w.tick(0).await;
        assert!(w.reviewer().is_none(), "off by the setting");

        choose(true);
        let two = w.commit("a", "2\n");
        w.read(&two, true).await;
        w.tick(0).await;
        assert!(w.reviewer().is_some() && w.shown().0);

        w.registry.piece_reviews.locked().on = Some(true);
        choose(false);
        w.tick(0).await;
        assert_eq!(w.track().state, State::Skipped);
        assert!(w.registry.held_merges().is_empty());
    }

    /// Backlog #635: near the five-hour limit none starts and no merge waits; once
    /// the window resets the next head is reviewed.
    #[tokio::test]
    async fn none_starts_near_the_five_hour_limit() {
        let w = World::new("five-hours");
        let now = crate::session::now_ms() / 1000;
        let window = |used: u8, resets: u64| {
            let q = serde_json::json!({"at": now,
                "limits": [{"name": "five_hour", "used": used, "resets_at": resets}]});
            let q = serde_json::from_value(q).unwrap();
            w.registry.quota.send_replace(Some(Arc::new(q)));
        };
        let mut n = 0;
        for (used, resets, starts) in [
            (FIVE_HOUR_HOLD, now + 900, false),
            (FIVE_HOUR_HOLD - 1, now + 900, true),
            (99, now - 1, true),
        ] {
            n += 1;
            window(used, resets);
            let head = w.commit("a", &format!("{n}\n"));
            w.read(&head, true).await;
            w.tick(0).await;
            assert_eq!(w.reviewer().is_some(), starts, "{used}% until {resets}");
            assert_eq!(!w.registry.held_merges().is_empty(), starts);
        }
        assert!(!w.registry.five_hour_past("copilot", 0, now));
    }

    /// Backlog #635: a pull request gets `MOST` reviews, passed or not.
    #[tokio::test]
    async fn a_pull_request_is_reviewed_so_often_and_no_more() {
        let w = World::new("most");
        for n in 0..MOST {
            let head = w.commit("a", &format!("{n}\n"));
            w.read(&head, true).await;
            w.tick(0).await;
            w.answer(&w.reviewer().unwrap(), true, "all of it").unwrap();
        }
        let more = w.commit("a", "more\n");
        w.read(&more, true).await;
        w.tick(0).await;
        assert!(w.reviewer().is_none());
        assert_eq!(
            w.shown(),
            (false, "changed since its last review".to_owned())
        );
    }

    #[test]
    fn a_reviewers_model_is_the_pieces_unless_set() {
        let mut item: Item = serde_json::from_value(serde_json::json!({
            "id": 1, "number": 1, "title": "x", "status": "open", "by": "human",
            "created": 1, "updated": 1,
        }))
        .unwrap();
        let on = |item: &Item, m: &str| reviewer_for(item, Some(m.to_owned()));
        assert_eq!(on(&item, "sonnet"), ("claude".into(), "sonnet".into()));
        let ran = |agent: &str, model: &str| valkyrie_proto::ItemLaunch {
            agent: agent.into(),
            model: model.into(),
        };
        item.launch = Some(ran("claude", "opus"));
        assert_eq!(on(&item, ""), ("claude".into(), "opus".into()));
        assert_eq!(on(&item, "sonnet"), ("claude".into(), "sonnet".into()));
        item.launch = Some(ran("codex", "gpt-5.5"));
        assert_eq!(on(&item, "sonnet"), ("codex".into(), "gpt-5.5".into()));
    }

    /// Backlog #634: reviews cost quota, so with no setting none starts and no
    /// merge is held; the file or the environment turns them on.
    #[cfg(unix)]
    #[tokio::test]
    async fn nothing_is_reviewed_or_held_unless_its_turned_on() {
        const CHILD: &str = "VALK_TEST_REVIEWS_CHILD";
        let name = "piece_review::tests::nothing_is_reviewed_or_held_unless_its_turned_on";
        let Ok(want) = std::env::var(CHILD) else {
            // The config dir and the environment are the process's: run alone.
            let base = std::env::temp_dir().join(format!("valk-634-{}", std::process::id()));
            for (i, (file, env, want)) in [
                ("", None, "off"),
                ("piece_reviews = maybe\n", None, "off"),
                ("piece_reviews = off\n", None, "off"),
                ("piece_reviews = on\n", None, "on"),
                ("piece_reviews = \"true\"\n", None, "on"),
                ("", Some("on"), "on"),
                ("piece_reviews = on\n", Some("off"), "off"),
            ]
            .into_iter()
            .enumerate()
            {
                let dir = base.join(i.to_string());
                std::fs::create_dir_all(dir.join("valkyrie")).unwrap();
                std::fs::write(dir.join("valkyrie/settings.toml"), file).unwrap();
                let mut child = Command::new(std::env::current_exe().unwrap());
                child
                    .args([name, "--exact", "--nocapture"])
                    .env(CHILD, want)
                    .env("XDG_CONFIG_HOME", &dir)
                    .env_remove(ENV);
                if let Some(v) = env {
                    child.env(ENV, v);
                }
                let out = child.output().unwrap();
                let said = String::from_utf8_lossy(&out.stdout);
                assert!(
                    out.status.success() && said.contains("1 passed"),
                    "{file:?} with {env:?} should be {want}: {said}{}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            let _ = std::fs::remove_dir_all(&base);
            return;
        };
        let w = World::new("unset");
        w.registry.piece_reviews.locked().on = None;
        let Reply::Text { text } = w.registry.piece_reviews(None, None).unwrap() else {
            panic!("not a text");
        };
        assert_eq!(text, want);
        let one = w.commit("a", "1\n");
        w.read(&one, true).await;
        w.tick(0).await;
        let on = want == "on";
        assert_eq!(w.reviewer().is_some(), on, "a reviewer started");
        assert_eq!(!w.registry.held_merges().is_empty(), on, "a merge is held");
    }

    #[test]
    fn only_the_user_turns_it_off() {
        let w = World::new("vouch");
        AS_CALLER.with(|c| {
            *c.borrow_mut() = Some(Box::new(|| Caller {
                agent: Some("claude".into()),
                session: None,
                bridge: false,
                desktop: false,
            }))
        });
        let refused = w.registry.piece_reviews(Some(false), None).unwrap_err();
        AS_CALLER.with(|c| *c.borrow_mut() = None);
        assert!(format!("{refused:#}").contains("is for the user"));
    }
}
