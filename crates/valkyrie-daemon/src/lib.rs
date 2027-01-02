//! The daemon: the only stateful component (DESIGN §4). Hosts sessions and serves the
//! protocol over a unix socket.

mod activity;
mod asks;
mod backlog;
mod branches;
mod chain;
mod chat;
mod chat_life;
mod chats;
mod check_proof;
mod closeout;
mod context;
mod contract;
mod cron;
mod digest;
mod disk;
mod dispatch;
mod docs;
pub mod doctor;
mod extract;
mod facts;
mod files;
pub mod follow;
mod foreground;
mod ghost;
mod guard;
mod habit;
mod history;
mod jobs;
mod lifecycle;
mod lock;
mod memory;
mod merge_order;
mod merged;
mod mine;
mod mockups;
mod move_chat;
mod orchestrate;
mod overlap;
mod overseer;
mod pairing;
mod peerfix;
mod pictures;
pub mod piece_review;
mod promote;
mod pty;
mod quota;
mod recordings;
pub mod refine;
mod reports;
mod repos;
mod restore;
mod review_run;
mod session;
mod starting;
mod supervise;
mod support;
pub use supervise::on_context_change;
mod sweep;
mod trim;
mod tutor;
mod usage;
mod watching;
pub mod web;
mod wiki;
pub mod work;
mod work_steps;
mod worktree;

pub use jobs::service_warnings;
pub use restore::path as restore_path;
pub use usage::agent_above;

use crate::lock::Locked;
use anyhow::{Context, Result};
use pty::StopPipe;
use serde::{Deserialize, Serialize};
use session::{Host, SavedSession, Session};
use std::collections::{BTreeMap, HashMap, HashSet};
#[cfg(unix)]
use std::ffi::CString;
#[cfg(unix)]
use std::io::{Read, Seek, Write};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Notify, broadcast, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use valkyrie_proto::codec::{Frame, read_message, write_frame};
use valkyrie_proto::ipc::{Listener, Stream};
use valkyrie_proto::{
    ClientBuild, ClientMsg, ConnectedClient, Decision, Pane, QueueItem, Reply, ReqId, ServerMsg,
    SessionId, Side,
};

/// Format of the state handed across an upgrade exec (ADR-0006). An upgrade is only
/// attempted when the new binary reports the same number.
pub const HANDOFF_VERSION: u32 = 1;
/// How long the new binary gets to answer `daemon --handoff-check`.
const PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(5);
/// Before freezing, connections already accepted get this long to have their frames
/// handled (a hook writes one frame right after connecting, then closes). Newer ones
/// wait in the listen backlog for the next image.
const ACCEPTED_GRACE: Duration = Duration::from_millis(50);
/// How long a handoff waits for killed sessions to die after SIGKILL.
#[cfg(unix)]
const KILL_WAIT: Duration = Duration::from_millis(500);

/// Everything the next daemon image needs, written to a memfd it inherits.
#[derive(Serialize, Deserialize)]
struct Handoff {
    version: u32,
    generation: u32,
    /// Identifies this daemon across handoffs (`Hello::boot`).
    boot: u64,
    next_id: u32,
    socket: PathBuf,
    listener: i32,
    sessions: Vec<SavedSession>,
    /// Killed programs not reaped yet; the next image reaps them.
    orphans: Vec<u32>,
    /// Tabs split into panes; older images had none.
    #[serde(default)]
    layouts: Vec<Pane>,
    /// A development daemon stays one, and only one stays one: the mode comes from
    /// the image handing off, never from whoever asked for the upgrade.
    #[serde(default)]
    dev: bool,
    /// The `--web ADDR` it was started with (backlog #653). In here and not on the
    /// next image's command line, which an older one might refuse after the exec.
    #[serde(default)]
    web: Option<std::net::SocketAddr>,
    /// The state-dir claim's fd, kept open across the exec so the lock is never let
    /// go (backlog #509); older images had none and the next one claims again.
    #[serde(default)]
    claim: Option<i32>,
    /// Conflicts between live agents still open (backlog #627); older images had
    /// none and the next poll opens them anew.
    #[serde(default)]
    tangles: Vec<overlap::SavedTangle>,
    /// The supervisor's steps, offered and taken, and the items policies started.
    #[serde(flatten)]
    steps: supervise::SavedSteps,
}

/// Run by the new binary on `daemon --handoff-check` with a sample handoff on stdin:
/// it must parse, or the upgrade is refused before anything is frozen.
pub fn check_handoff(json: &[u8]) -> Result<()> {
    let handoff: Handoff = serde_json::from_slice(json).context("parse handoff")?;
    anyhow::ensure!(
        handoff.version == HANDOFF_VERSION,
        "handoff format {} is not {HANDOFF_VERSION}",
        handoff.version
    );
    Ok(())
}

/// This machine's claim on a state directory, held for as long as the value lives:
/// one daemon per machine serves a backlog. Two on one state dir both ship merged
/// PRs, and the one without the PR's sessions tells nobody (backlog #297).
#[cfg(unix)]
pub struct Claim {
    file: std::fs::File,
}

/// The fd of the claim this process holds, or -1: an upgrade hands it to the next
/// image (`exec_successor`).
#[cfg(unix)]
static CLAIM_FD: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

#[cfg(unix)]
impl Claim {
    fn held(file: std::fs::File) -> Claim {
        CLAIM_FD.store(file.as_raw_fd(), Ordering::SeqCst);
        Claim { file }
    }
}

#[cfg(unix)]
impl Drop for Claim {
    fn drop(&mut self) {
        let fd = self.file.as_raw_fd();
        let _ = CLAIM_FD.compare_exchange(fd, -1, Ordering::SeqCst, Ordering::SeqCst);
    }
}

/// How long an upgrade's new image keeps trying to claim when the old one didn't
/// hand its claim over: a child forked just before the exec holds it until it
/// execs too.
#[cfg(unix)]
const CLAIM_RETRY: Duration = Duration::from_secs(2);

/// `claim` refused: another daemon holds the state dir. A daemon started as a
/// boot service exits cleanly on it, so the service manager doesn't restart it
/// over and over beside the one already serving (backlog #523).
#[derive(Debug)]
pub struct Claimed(String);

impl std::fmt::Display for Claimed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Claimed {}

/// Claims `state_dir` on this machine for the daemon on `socket`, and records the
/// socket for clients to follow (`valkyrie_proto::claimed_socket`). Refused while
/// another daemon holds it. The lock is close-on-exec, except across an upgrade's
/// exec, which hands it to the new image (`resume_claim`).
#[cfg(unix)]
pub fn claim(state_dir: &Path, socket: &Path) -> Result<Claim> {
    use std::os::unix::fs::OpenOptionsExt;
    let path = valkyrie_proto::claim_path(state_dir);
    let dir = path.parent().context("claim path has no parent")?;
    valkyrie_proto::ensure_private_dir(dir)?;
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&path)
        .with_context(|| format!("open {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            let mut held = String::new();
            let _ = file.read_to_string(&mut held);
            return Err(Claimed(format!(
                "a daemon already serves {} on this machine, on {}; use that one, or stop it first",
                state_dir.display(),
                held.trim_end()
            ))
            .into());
        }
        Err(std::fs::TryLockError::Error(e)) => {
            return Err(e).with_context(|| format!("lock {}", path.display()));
        }
    }
    let socket = std::path::absolute(socket)?;
    file.set_len(0)?;
    file.write_all(socket.as_os_str().as_bytes())?;
    Ok(Claim::held(file))
}

/// An upgrade's new image takes the claim the old one handed over in the handoff on
/// `handoff_fd`, setting close-on-exec on it again before anything is spawned.
/// Without one (an old image handing off) it claims again, waiting out a child
/// forked just before the exec. Call it before anything that may spawn a process.
/// `None`, logged, when neither works: the daemon serves its sessions anyway.
#[cfg(unix)]
pub fn resume_claim(handoff_fd: RawFd, state_dir: &Path, socket: &Path) -> Option<Claim> {
    if let Some(fd) = handed(handoff_fd).claim {
        set_cloexec(fd, true);
        match adopt_claim(fd, state_dir) {
            Ok(claim) => return Some(claim),
            Err(e) => tracing::warn!("claiming again: {e:#}"),
        }
    }
    let deadline = std::time::Instant::now() + CLAIM_RETRY;
    loop {
        match claim(state_dir, socket) {
            Ok(claim) => return Some(claim),
            Err(e) if std::time::Instant::now() >= deadline => {
                tracing::warn!("serving without this machine's claim: {e:#}");
                return None;
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// The `--dev` and `--web ADDR` the image that wrote the handoff on `handoff_fd`
/// was started with, for the new one to keep the same web server, or none
/// (backlog #653, #715).
#[cfg(unix)]
pub fn resume_flags(handoff_fd: RawFd) -> (bool, Option<std::net::SocketAddr>) {
    let handed = handed(handoff_fd);
    (handed.dev, handed.web)
}

/// What the new image needs of the handoff before `resume`.
#[cfg(unix)]
#[derive(Default, Deserialize)]
#[serde(default)]
struct Handed {
    claim: Option<RawFd>,
    dev: bool,
    web: Option<std::net::SocketAddr>,
}

/// Read without moving the memfd's offset (`resume` reads it all later). Nothing,
/// when it can't be.
#[cfg(unix)]
fn handed(handoff_fd: RawFd) -> Handed {
    use std::os::unix::fs::FileExt;
    // SAFETY: borrowed for the read only; `resume` takes ownership later.
    let memfd = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(handoff_fd) });
    let mut json = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match memfd.read_at(&mut buf, json.len() as u64) {
            Ok(0) => break,
            Ok(n) => json.extend_from_slice(&buf[..n]),
            Err(_) => return Handed::default(),
        }
    }
    serde_json::from_slice(&json).unwrap_or_default()
}

/// Takes `fd` as this process's claim on `state_dir`, once it's that file (an fd
/// that's anything else is left alone) and its lock is ours.
#[cfg(unix)]
fn adopt_claim(fd: RawFd, state_dir: &Path) -> Result<Claim> {
    use std::os::unix::fs::MetadataExt;
    let path = valkyrie_proto::claim_path(state_dir);
    // SAFETY: borrowed until it's known to be the claim file, which nothing else owns.
    let file = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(fd) });
    let handed = file
        .metadata()
        .with_context(|| format!("handed claim fd {fd}"))?;
    let on_disk = std::fs::metadata(&path).with_context(|| format!("stat {}", path.display()))?;
    anyhow::ensure!(
        (handed.dev(), handed.ino()) == (on_disk.dev(), on_disk.ino()),
        "handed claim fd {fd} is not {}",
        path.display()
    );
    let file = std::mem::ManuallyDrop::into_inner(file);
    // Ours already, so this only confirms it; refused if someone else holds it.
    file.try_lock()
        .with_context(|| format!("lock {}", path.display()))?;
    Ok(Claim::held(file))
}

/// An accepted `Upgrade`, carried out by the accept loop so nothing is accepted
/// meanwhile. `done` only ever receives the error of an exec that failed.
struct UpgradeRequest {
    exe: PathBuf,
    done: oneshot::Sender<Result<()>>,
}

/// The queue and the moves it pushes together (backlog #359).
/// With them go chats' unread replies (backlog #530).
type Queue = Arc<(
    Vec<QueueItem>,
    Vec<valkyrie_proto::Move>,
    Vec<valkyrie_proto::ChatReply>,
)>;
type Proposals = Arc<Vec<Decision>>;

struct Registry {
    sessions: Mutex<BTreeMap<SessionId, Arc<Session>>>,
    next_id: AtomicU32,
    host: Host,
    /// The current ranked queue; recomputed when `host.changed` is poked.
    queue: watch::Sender<Queue>,
    /// Upgrade handoffs these sessions have been through.
    generation: u32,
    /// When the first image of this daemon started (ns); survives handoffs.
    boot: u64,
    /// Started with `--dev` (`Hello::dev`); survives handoffs.
    dev: bool,
    /// Set while a handoff is under way: no new sessions.
    frozen: AtomicBool,
    /// Scheduled jobs and their runs (backlog #451).
    jobs: Arc<jobs::Jobs>,
    /// Where chats run and on what (backlog #452).
    chats: chats::Chats,
    /// Spawns hold it shared from the `frozen` check to the insert; a handoff takes
    /// it exclusively, so no child is forked that the snapshot would miss.
    gate: std::sync::RwLock<()>,
    /// Killed sessions, until reaped: a handoff must not strand them. Weak, so a
    /// reaped session still drops (and frees its PTY and threads) as before.
    dying: Mutex<Vec<std::sync::Weak<Session>>>,
    upgrades: mpsc::Sender<UpgradeRequest>,
    /// Kept in step with the sessions, to bring them back after a restart.
    restore_file: PathBuf,
    /// Restore-list entries that failed to come back; kept for the next restart.
    unrestored: Mutex<Vec<session::RestoreEntry>>,
    /// Write the restore list now (a session was killed).
    restore_now: Notify,
    /// Tabs split into panes (DESIGN §8.9). Panes whose session left the lists are
    /// pruned by `layouts`.
    layouts: Mutex<Vec<Pane>>,
    /// Docs: the lock keeps their ids from colliding.
    docs: Mutex<valkyrie_context::docs::Docs>,
    /// Project decisions (ADR-0007). The lock makes the daemon their only writer,
    /// one change at a time, so ids can't collide.
    context: Mutex<valkyrie_context::Store>,
    /// Every project's decisions waiting on review, pushed with the queue.
    proposals: watch::Sender<Proposals>,
    /// Active decisions that may be out of date, and why (DESIGN §6.4), by project
    /// root and id; from `check_stale`.
    stale: Mutex<HashMap<(PathBuf, u32), (String, u64)>>,
    /// When each project was last checked, and the lock that keeps checks one at
    /// a time.
    stale_checked: Mutex<HashMap<PathBuf, (Instant, Option<String>)>>,
    stale_check: tokio::sync::Mutex<()>,
    /// Held while the supervisor session is looked for and started, so there's
    /// only ever one.
    overseer_start: Mutex<()>,
    /// Sessions whose agent just ended a turn, for `extract` to look at.
    turns: mpsc::UnboundedSender<SessionId>,
    /// Toasts raised with `valk notify`, for the clients watching notices.
    notices: broadcast::Sender<Arc<ServerMsg>>,
    /// How many of its watchers show notices to someone (`WatchNotices::shows`).
    notice_viewers: AtomicU32,
    turns_rx: Mutex<Option<mpsc::UnboundedReceiver<SessionId>>>,
    /// Projects the retro just labelled a moment in, for `promote` to check
    /// for a recurring failure.
    labels_written: mpsc::UnboundedSender<PathBuf>,
    labels_written_rx: Mutex<Option<mpsc::UnboundedReceiver<PathBuf>>>,
    /// Replies to stops short of shipping, for `habit` to learn from.
    answers: mpsc::UnboundedSender<(SessionId, session::Answered)>,
    answers_rx: Mutex<Option<mpsc::UnboundedReceiver<(SessionId, session::Answered)>>>,
    /// What agents ran, for `facts` to learn repositories' checks and CI from.
    seen: mpsc::UnboundedSender<(SessionId, PathBuf, valkyrie_context::facts::Seen)>,
    seen_rx: SeenRx,
    /// The backlog (DESIGN §8.12); the lock keeps ids from colliding.
    backlog: Mutex<valkyrie_context::backlog::Backlog>,
    /// Every backlog item, pushed with the queue.
    items: watch::Sender<backlog::Items>,
    /// What the PR poll read on its last pass (backlog #181).
    watching: Mutex<watching::Watching>,
    /// Asks the PR poll for a pass now: a review run's merge (backlog #365).
    poll_now: tokio::sync::Notify,
    /// Live agents' conflicts and who owns each, kept between overlap polls
    /// (backlog #349).
    untangling: Mutex<overlap::Untangling>,
    /// Ready items the supervisor offers to start, pushed
    /// with the items.
    launches: watch::Sender<dispatch::Launches>,
    dispatch: Mutex<dispatch::Book>,
    /// Wakes the dispatch watcher: an item changed, or a blocker call came back.
    dispatch_kick: Notify,
    /// What each feature's orchestrator was last told of its pieces (#427).
    orchestrators: Mutex<orchestrate::Book>,
    /// The answers to mockups and intent changes typed into an agent, until they're
    /// heard (#734, #746).
    mockups: mockups::Book,
    /// What agents asked the user to accept (#745). Never locked with the backlog or
    /// the docs held.
    asks: Mutex<valkyrie_context::asks::Asks>,
    /// The review of each piece's pull request (#571).
    piece_reviews: Mutex<piece_review::Book>,
    refines: refine::Refines,
    /// The steps offered on flagged sessions.
    supervisor: Mutex<supervise::Supervisor>,
    /// Items a launch is starting a session on, not yet recorded on the item: a
    /// second launch or a take meanwhile would put two sessions on one.
    launching: Mutex<HashSet<u32>>,
    /// Sessions whose program runs and which aren't in `sessions` yet.
    starting: starting::Starting,
    /// Items chain-continue handed to a session that hasn't taken them yet
    /// (backlog #363), kept off the ready watcher meanwhile.
    continuing: Mutex<HashMap<u32, std::time::Instant>>,
    /// Pieces chain-continue hands to a fresh session, for the dispatch watcher.
    chain_fresh: Mutex<Vec<chain::Fresh>>,
    /// Pull requests whose wait on review chain-continue has looked at (backlog
    /// #366), so a green PR's sessions are told of a piece once, not every poll.
    in_review: Mutex<HashSet<String>>,
    /// The connected clients that said who they are in their `Hello`, by
    /// connection, for `valk upgrade` to name the ones left on an old build.
    clients: Mutex<HashMap<u64, ClientBuild>>,
    /// Those of `clients` that run on this machine, by connection: one that came
    /// over `valk bridge` names a pid and a binary of its own machine's.
    local_clients: Mutex<HashSet<u64>>,
    next_conn: AtomicU64,
    /// The plan's quota as Claude Code's status line last said it (protocol 30),
    /// pushed with the queue, and where it's kept.
    quota: watch::Sender<quota::Held>,
    quota_file: PathBuf,
    /// Other agents' plans (backlog #468), pushed with the queue, and where
    /// they're kept.
    plans: watch::Sender<quota::Plans>,
    plans_file: PathBuf,
    /// The disks running low on space (backlog #300), pushed with the queue, and
    /// the state folder, whose disk is one of those read.
    disk: watch::Sender<disk::Held>,
    /// What's wrong with the install (backlog #373), pushed with the queue.
    doctor: doctor::Doctor,
    /// The agents held back for want of memory (backlog #593), pushed with the
    /// queue, and what's kept to hold them.
    low_memory: watch::Sender<memory::Held>,
    memory: Mutex<memory::Book>,
    state_dir: PathBuf,
    /// When you last typed and when you were last gone, for the away digest
    /// (backlog #105), and where it's kept.
    presence: Mutex<valkyrie_context::digest::Presence>,
    presence_file: PathBuf,
}

impl Registry {
    /// Stops a session and forgets it, as `Kill` does.
    pub(crate) fn kill_session(&self, session: SessionId) -> Result<()> {
        // Moved to `dying` under the sessions lock, so a handoff sees the
        // session in one list or the other.
        let removed = {
            let mut sessions = self.sessions.locked();
            let removed = sessions.remove(&session);
            self.prune_layouts(&sessions);
            if let Some(s) = &removed
                && !s.exited()
            {
                let mut dying = self.dying.locked();
                dying.retain(|d| d.upgrade().is_some_and(|d| !d.exited()));
                dying.push(Arc::downgrade(s));
            }
            removed
        };
        let Some(s) = removed else {
            anyhow::bail!("no session {session}");
        };
        // Before the hangup, which its agent may answer with one last hook.
        self.note_end(&s);
        s.kill();
        self.host.changed.notify_one();
        // A kill just before a reboot must not come back.
        self.restore_now.notify_one();
        Ok(())
    }

    /// `Reply::Clients`: a client is current on this daemon's protocol and binary.
    fn clients(&self) -> Reply {
        let ours = valkyrie_proto::binary_id();
        let clients = self
            .clients
            .locked()
            .values()
            .map(|client| ConnectedClient {
                current: client.protocol == valkyrie_proto::PROTOCOL
                    && (client.binary.is_none() || ours.is_none() || client.binary == ours),
                client: client.clone(),
            })
            .collect();
        Reply::Clients { clients }
    }

    /// Every session, in tab order.
    fn all(&self) -> Vec<Arc<Session>> {
        let mut all: Vec<_> = self.sessions.locked().values().cloned().collect();
        all.sort_by_key(|s| (s.rank(), s.id));
        all
    }

    /// The sessions lists show: not the ones that exited with nothing to show, nor
    /// the hidden ones.
    fn listed(&self) -> Vec<Arc<Session>> {
        self.all()
            .into_iter()
            .filter(|s| !s.gone() && !s.hidden())
            .collect()
    }

    /// The split layouts as clients see them: without panes whose session left the
    /// lists. A tab down to one pane has none.
    fn layouts(&self) -> Vec<Pane> {
        let listed: HashSet<SessionId> = self.listed().iter().map(|s| s.id).collect();
        split_only(self.layouts.locked().clone(), &listed)
    }

    /// Takes sessions the daemon no longer holds out of the stored layouts. Not those
    /// that only left the lists: a shell that a reboot ends keeps its place in its
    /// split for the restore list, as it keeps its entry. Called with `sessions`
    /// held, which is taken before `layouts` (as in a handoff), so a split being
    /// made can't be pruned before its session is in.
    fn prune_layouts(&self, sessions: &BTreeMap<SessionId, Arc<Session>>) {
        let held: HashSet<SessionId> = sessions.keys().copied().collect();
        let mut layouts = self.layouts.locked();
        *layouts = split_only(std::mem::take(&mut *layouts), &held);
    }

    /// The listed sessions grouped by tab, in tab order: a tab is where its first
    /// pane is, and its panes follow in tab order.
    fn tabs(&self) -> Vec<Vec<Arc<Session>>> {
        let layouts = self.layouts();
        let listed = self.listed();
        let mut placed = HashSet::new();
        let mut tabs = Vec::new();
        for s in &listed {
            if placed.contains(&s.id) {
                continue;
            }
            let tab: Vec<Arc<Session>> = match layouts.iter().find(|p| p.contains(s.id)) {
                Some(p) => listed
                    .iter()
                    .filter(|o| p.contains(o.id))
                    .cloned()
                    .collect(),
                None => vec![s.clone()],
            };
            placed.extend(tab.iter().map(|o| o.id));
            tabs.push(tab);
        }
        tabs
    }

    /// Renumbers the ranks to `tabs`' order, keeping each tab's panes together.
    fn set_order(&self, tabs: &[Vec<Arc<Session>>]) {
        for (rank, s) in tabs.iter().flatten().enumerate() {
            s.set_rank(rank as u64);
        }
        self.host.changed.notify_one();
    }

    /// Moves the tab holding `id` to place `to` among the tabs.
    fn move_session(&self, id: SessionId, to: usize) -> Result<Reply> {
        let mut tabs = self.tabs();
        let from = tabs
            .iter()
            .position(|t| t.iter().any(|s| s.id == id))
            .with_context(|| format!("no session {id}"))?;
        let tab = tabs.remove(from);
        tabs.insert(to.min(tabs.len()), tab);
        self.set_order(&tabs);
        Ok(Reply::Done)
    }

    /// Drops sessions that are gone, once a reboot could no longer need them on the
    /// restore list. A job's run stays until the scheduler settles it: a quiet
    /// run that ended ok files no report, so its session is what says how it
    /// ended, and without it the run reads as lost (#527).
    fn sweep(&self, now: u64) {
        let running = self.jobs.open_sessions();
        let mut sessions = self.sessions.locked();
        let before = sessions.len();
        sessions.retain(|_, s| {
            running.contains(&(s.id, s.created_unix())) || !s.removable(now, restore::EXIT_GRACE_MS)
        });
        if sessions.len() != before {
            self.prune_layouts(&sessions);
            self.host.changed.notify_one();
        }
    }

    fn compute_queue(&self) -> Vec<QueueItem> {
        use valkyrie_proto::AgentState as S;
        let backlog = self.backlog.locked().load();
        // Only when a session stopped partway.
        let led = std::cell::LazyCell::new(|| self.led(&backlog));
        let mut items: Vec<QueueItem> = self
            .listed()
            .iter()
            // Nobody is there for an unattended run: it files a report instead
            // (backlog #450).
            .filter(|s| !s.unattended())
            .map(|s| (s.info(), s))
            // A chat's ended turn is a reply to read in Chat, not something
            // that needs you: only a question or a prompt does (backlog #452).
            .filter(|(info, s)| !s.is_chat() || chat_waits(&info.status))
            // Nor is a reviewer's (backlog #571): its answer goes to the piece.
            .filter(|(info, _)| !self.is_reviewer(info.id) || chat_waits(&info.status))
            .filter_map(|(info, s)| {
                let flag = self.flag_of(s, info.id);
                // A supervisor step waits on the user's answer, not their look:
                // opening the session (as a wide web app does with the top
                // waiting one, #248) leaves it in Needs you until a step is taken
                // or left, or the agent moves on (backlog #396).
                let offered = info.status.state == S::Blocked
                    && flag.as_ref().is_some_and(|f| f.step.is_some());
                (valkyrie_agents::queued(&info.status) || offered).then_some((info, s, flag))
            })
            // A piece stopped partway is its orchestrator's to pick up, as Flow says
            // (backlog #765). A failed turn stays: Flow says blocked.
            .filter(|(info, ..)| {
                !matches!(info.status.state, S::Interrupted | S::Stale) || !led.contains(&info.id)
            })
            .map(|(info, _, flag)| QueueItem {
                holds: self
                    .item_of_in(&backlog, info.id)
                    .map_or(0, |i| valkyrie_proto::held_up(&[&i], &backlog)),
                flag,
                session: info.id,
                name: info.name,
                auto_name: info.auto_name,
                cwd: info.cwd,
                status: info.status,
                report: info.report,
                wrap: info.wrap,
                work: info.work,
            })
            .collect();
        valkyrie_agents::sort_queue(&mut items);
        items
    }

    /// What the running sessions' work leaves on the user (backlog #359).
    fn compute_moves(&self) -> Vec<valkyrie_proto::Move> {
        use valkyrie_context::moves::{Live, Running};
        use valkyrie_proto::{AgentState as S, StepAction};
        let items = self.backlog.locked().load();
        let led = self.led(&items);
        let running: Vec<Running> = self
            .listed()
            .iter()
            .filter(|s| !s.exited() && !s.unattended() && !s.is_chat())
            .filter(|s| !self.is_reviewer(s.id))
            .map(|s| {
                let info = s.info();
                let item = self.item_of(info.id);
                let fix_ci = self
                    .flag_of(s, info.id)
                    .and_then(|f| f.step)
                    .is_some_and(|st| st.action == StepAction::CiFix);
                Running {
                    id: info.id,
                    key: s.key(),
                    what: item.as_ref().map_or(info.name, |i| i.title.clone()),
                    busy: !matches!(info.status.state, S::ReviewReady | S::Idle),
                    pr: s.pr_url(),
                    item,
                    repo: valkyrie_context::project::in_git(&info.cwd)
                        .then(|| valkyrie_context::project::root(&info.cwd)),
                    live: Live {
                        work: info.work,
                        fix_ci,
                        waiting: self.unheld(s.waiting_prs()),
                        led: led.contains(&info.id),
                    },
                    last_ms: info.status.since_ms,
                }
            })
            .collect();
        let mut moves = valkyrie_context::moves::live(&running, &items);
        // Merged with pieces open, it ships by itself after them.
        moves.retain(|m| match m.door {
            valkyrie_proto::Door::Item { id } if m.kind == valkyrie_proto::MoveKind::Ship => {
                !items.iter().any(|i| i.parent == Some(id) && !i.closed())
            }
            _ => true,
        });
        let now = session::now_ms() / 1000;
        moves.extend(valkyrie_context::meant::waiting(&items, now));
        moves.extend(valkyrie_context::moves::drafts(&items));
        valkyrie_context::refine::add(&mut moves, &items, &running, self.boot);
        valkyrie_context::unreproduced::add(&mut moves, &items, &running);
        valkyrie_context::mockups::add(&mut moves, &items, &running);
        self.add_asks(&mut moves, &items, &running);
        valkyrie_context::moves::rank(&mut moves, &items, |key| {
            let on = running.iter().find(|r| r.key == key)?.item.as_ref()?;
            items.iter().find(|i| i.id == on.id)
        });
        valkyrie_context::moves::name_sessions(&mut moves, &running);
        moves
    }

    /// The listed sessions, each with whose move it is (backlog #757): what Flow's
    /// tiles say, and the user's once a move in Needs you comes from it. Not mid-turn:
    /// a move left from earlier work doesn't stop the agent.
    fn standing(&self) -> Vec<valkyrie_proto::SessionInfo> {
        use valkyrie_proto::{Door, SessionInfo, Stand, flow, tiles};
        let listed = self.listed();
        let mut sessions: Vec<SessionInfo> = listed.iter().map(|s| s.info()).collect();
        let items = Arc::clone(&self.items.borrow());
        let flags: HashMap<SessionId, String> = listed
            .iter()
            .filter_map(|s| Some((s.id, self.flag_of(s, s.id)?.reason)))
            .collect();
        let prs = self.watching.locked().all();
        let seen = flow::Seen {
            items: &items,
            sessions: &sessions,
            boot: self.boot,
            flags: &flags,
            prs: &prs,
            now_ms: session::now_ms(),
        };
        let stands = tiles::stands(&tiles::tiles(seen, &flow::flow(seen)), &seen);
        let queue = Arc::clone(&self.queue.borrow());
        let moves = &queue.1;
        let asks = |s: &Session, id: SessionId| {
            let on = valkyrie_proto::session_work(&items, self.boot, id).item;
            let key = s.key();
            // A quiet one is on you, but not something the session waits for.
            moves.iter().filter(|m| !m.quiet).any(|m| {
                let its = matches!(m.door, Door::Item { id } if on.is_some_and(|i| i.id == id));
                m.from.contains(&key) || (m.from.is_empty() && its)
            })
        };
        let of: Vec<Option<Stand>> = listed
            .iter()
            .zip(&sessions)
            .map(|(s, info)| {
                if info.exited.is_some() || s.is_chat() {
                    return None;
                }
                let rests = matches!(
                    info.status.state,
                    valkyrie_proto::AgentState::ReviewReady | valkyrie_proto::AgentState::Idle
                );
                // One on no tile (a shell, the supervisor): green is a finished item's.
                let own = || match Stand::of(info.status.state) {
                    Stand::Done => Stand::Resting,
                    own => own,
                };
                let stand = stands.get(&info.id).copied().unwrap_or_else(own);
                let quiet = !matches!(stand, Stand::Blocked | Stand::NeedsYou);
                Some(match rests && quiet && asks(s, info.id) {
                    true => Stand::NeedsYou,
                    false => stand,
                })
            })
            .collect();
        for (info, stand) in sessions.iter_mut().zip(of) {
            info.stand = stand;
        }
        sessions
    }

    /// Session `id`. One just starting is waited for: its own program, a hook of
    /// an agent's first, may ask before it's listed (backlog #440).
    fn get(&self, id: SessionId) -> Result<Arc<Session>> {
        let listed = || self.sessions.locked().get(&id).cloned();
        listed()
            .or_else(|| {
                self.starting.wait(id);
                // Whether or not it waited: it may have been listed since.
                listed()
            })
            .with_context(|| format!("no session {id}"))
    }

    /// Puts session `id` on the board, or takes it off (backlog #378). The board
    /// holds `BOARD_MAX`: one more is refused, rather than another quietly
    /// dropping off it.
    fn set_board(&self, id: SessionId, on: bool) -> Result<Reply> {
        let sessions = self.sessions.locked();
        let session = sessions
            .get(&id)
            .with_context(|| format!("no session {id}"))?;
        if !on {
            session.set_board(None);
            return Ok(Reply::Done);
        }
        if session.board().is_some() {
            return Ok(Reply::Done);
        }
        let on_board = sessions.values().filter(|s| s.board().is_some()).count();
        if on_board >= valkyrie_proto::BOARD_MAX {
            anyhow::bail!(
                "Watch holds {} sessions: stop watching one first",
                valkyrie_proto::BOARD_MAX
            );
        }
        session.set_board(Some(session::now_ms()));
        Ok(Reply::Done)
    }
}

/// Per-connection queue of outgoing frames. When a slow client fills it, its screen
/// stream is dropped and resynced from a fresh snapshot instead of growing memory.
const OUT_CAPACITY: usize = 256;

type Out = mpsc::Sender<Arc<ServerMsg>>;

/// How often sessions run screen heuristics and state timers.
const TICK: Duration = Duration::from_millis(250);

/// Serve forever. Transcripts go to `<state_dir>/sessions/<ns>-<id>.raw`, event logs
/// next to them. Agent hooks registered by adapters run `hook_exe`. A `dev` daemon
/// is a throwaway one for development (`Hello::dev`).
pub async fn run(socket: &Path, state_dir: &Path, hook_exe: &Path, dev: bool) -> Result<()> {
    let socket = &std::path::absolute(socket)?;
    let dir = socket.parent().context("socket path has no parent")?;
    valkyrie_proto::ensure_private_dir(dir)?;
    // The per-daemon stores save through ensure_private_dir(state_dir).
    valkyrie_proto::tighten_private_dir(state_dir)
        .with_context(|| format!("make {} private", state_dir.display()))?;
    let listener = bind(socket).await?;
    tracing::info!("listening on {}", socket.display());
    let boot = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    let (registry, upgrades) = new_registry(socket.clone(), state_dir, hook_exe, 1, 0, boot, dev)?;
    // Before any session has an id. An upgrade (`resume`) keeps the ids, and so
    // what waits for them.
    if let Err(e) = valkyrie_context::ghost::clear(socket) {
        tracing::warn!("second looks left by the last daemon not dropped: {e:#}");
    }
    if let Err(e) = valkyrie_context::peerfix::clear(socket) {
        tracing::warn!("peers' fixes left by the last daemon not dropped: {e:#}");
    }
    // A fresh start; an upgrade (`resume`) has the sessions themselves.
    let restored = restore::restore(&registry, &registry.restore_file);
    if restored > 0 {
        tracing::info!("restored {restored} sessions");
    }
    serve_forever(listener, registry, upgrades).await
}

#[cfg(unix)]
async fn bind(socket: &Path) -> Result<Listener> {
    if socket.exists() {
        if valkyrie_proto::ipc::connect(socket).await.is_ok() {
            anyhow::bail!("a daemon is already listening on {}", socket.display());
        }
        std::fs::remove_file(socket)?;
    }
    Listener::bind(socket).with_context(|| format!("bind {}", socket.display()))
}

/// A pipe name stays taken until its last handle closes, so after an upgrade
/// (`restart`) the new daemon waits for the old one to be gone.
#[cfg(windows)]
async fn bind(socket: &Path) -> Result<Listener> {
    let deadline = Instant::now() + RESTART_WAIT;
    loop {
        match Listener::bind(socket) {
            Ok(listener) => return Ok(listener),
            Err(_) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(e) => {
                if valkyrie_proto::ipc::connect(socket).await.is_ok() {
                    anyhow::bail!("a daemon is already listening on {}", socket.display());
                }
                return Err(e).with_context(|| format!("bind {}", socket.display()));
            }
        }
    }
}

/// How long a new daemon waits for the pipe an old one is giving up.
#[cfg(windows)]
const RESTART_WAIT: Duration = Duration::from_secs(5);

/// The new image after an upgrade exec: adopt the listener and every session from
/// the handoff memfd `fd`, then serve as usual.
#[cfg(unix)]
pub async fn resume(fd: RawFd, state_dir: &Path, hook_exe: &Path) -> Result<()> {
    // SAFETY: the previous image passed this memfd to us and nothing else owns it.
    let mut memfd = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    let mut json = Vec::new();
    memfd.read_to_end(&mut json)?;
    check_handoff(&json)?;
    let handoff: Handoff = serde_json::from_slice(&json)?;
    // Before any thread runs: nothing we start may inherit these.
    for saved in &handoff.sessions {
        set_cloexec(saved.fd, true);
    }
    // SAFETY: as above, for the listening socket.
    let listener = unsafe { std::os::unix::net::UnixListener::from_raw_fd(handoff.listener) };
    set_cloexec(listener.as_raw_fd(), true);
    listener.set_nonblocking(true)?;
    let listener = Listener::from_std(listener)?;
    let generation = handoff.generation + 1;
    let (registry, upgrades) = new_registry(
        handoff.socket.clone(),
        state_dir,
        hook_exe,
        handoff.next_id,
        generation,
        handoff.boot,
        handoff.dev,
    )?;
    for pid in handoff.orphans {
        session::reap_orphan(pid);
    }
    let total = handoff.sessions.len();
    for saved in handoff.sessions {
        let (id, pid) = (saved.id, saved.pid);
        match Session::adopt(saved, &registry.host, generation) {
            Ok(session) => {
                registry.sessions.locked().insert(id, session);
            }
            Err(e) => {
                tracing::error!(session = id, "could not adopt session: {e:#}");
                if let Some(pid) = pid {
                    session::reap_orphan(pid);
                }
            }
        }
    }
    *registry.layouts.locked() = handoff.layouts;
    registry.untangling.locked().restore(handoff.tangles);
    registry.restore_steps(handoff.steps);
    let kept = registry.sessions.locked().len();
    tracing::info!(
        generation,
        "resumed on {} with {kept}/{total} sessions",
        handoff.socket.display()
    );
    registry.host.changed.notify_one();
    serve_forever(listener, registry, upgrades).await
}

fn new_registry(
    socket: PathBuf,
    state_dir: &Path,
    hook_exe: &Path,
    next_id: u32,
    generation: u32,
    boot: u64,
    dev: bool,
) -> Result<(Arc<Registry>, mpsc::Receiver<UpgradeRequest>)> {
    let (upgrades, rx) = mpsc::channel(1);
    let (turns, turns_rx) = mpsc::unbounded_channel();
    let (labels_written, labels_written_rx) = mpsc::unbounded_channel();
    let (answers, answers_rx) = mpsc::unbounded_channel();
    let (seen, seen_rx) = mpsc::unbounded_channel();
    let own_socket = socket.clone();
    let registry = Arc::new(Registry {
        sessions: Mutex::default(),
        next_id: AtomicU32::new(next_id),
        host: Host {
            transcript_dir: state_dir.join("sessions"),
            hook_exe: hook_exe.to_path_buf(),
            socket,
            changed: Arc::new(Notify::new()),
            stop: Mutex::new(Arc::new(StopPipe::new()?)),
            cell_px: Mutex::default(),
            no_images: Default::default(),
            colors: Mutex::default(),
            context_dir: state_dir.join("context"),
            agents_dir: state_dir.join("agents"),
            reports: Arc::new(reports::Reports::load(restore::per_daemon(
                state_dir,
                &own_socket,
                "reports",
            ))),
        },
        queue: watch::Sender::new(Arc::default()),
        generation,
        boot,
        dev,
        frozen: AtomicBool::new(false),
        jobs: Arc::new(jobs::Jobs::load(restore::per_daemon(
            state_dir,
            &own_socket,
            "jobs",
        ))),
        chats: chats::Chats::load(restore::per_daemon(state_dir, &own_socket, "chat")),
        gate: std::sync::RwLock::new(()),
        dying: Mutex::default(),
        upgrades,
        restore_file: restore::path(state_dir, &own_socket),
        unrestored: Mutex::default(),
        restore_now: Notify::new(),
        layouts: Mutex::default(),
        docs: Mutex::new(valkyrie_context::docs::Docs::new(state_dir.to_path_buf())),
        context: Mutex::new(valkyrie_context::Store::new(state_dir.join("context"))),
        proposals: watch::Sender::new(Arc::default()),
        stale: Mutex::default(),
        stale_checked: Mutex::default(),
        stale_check: tokio::sync::Mutex::new(()),
        overseer_start: Mutex::new(()),
        turns,
        turns_rx: Mutex::new(Some(turns_rx)),
        labels_written,
        labels_written_rx: Mutex::new(Some(labels_written_rx)),
        answers,
        answers_rx: Mutex::new(Some(answers_rx)),
        seen,
        seen_rx: Mutex::new(Some(seen_rx)),
        backlog: Mutex::new(valkyrie_context::backlog::Backlog::new(
            state_dir.join("backlog"),
        )),
        items: watch::Sender::new(Arc::default()),
        watching: Mutex::default(),
        poll_now: tokio::sync::Notify::new(),
        untangling: Mutex::default(),
        launches: watch::Sender::new(Arc::default()),
        notices: broadcast::channel(16).0,
        notice_viewers: AtomicU32::new(0),
        dispatch: Mutex::new(dispatch::Book::load(restore::per_daemon(
            state_dir,
            &own_socket,
            "dispatch",
        ))),
        dispatch_kick: Notify::new(),
        mockups: Mutex::default(),
        asks: Mutex::new(asks::load(restore::per_daemon(
            state_dir,
            &own_socket,
            "asks",
        ))),
        orchestrators: Mutex::new(orchestrate::Book::load(restore::per_daemon(
            state_dir,
            &own_socket,
            "orchestrate",
        ))),
        refines: Default::default(),
        piece_reviews: Mutex::new(piece_review::Book::load(restore::per_daemon(
            state_dir,
            &own_socket,
            "piece-reviews",
        ))),
        quota: watch::Sender::new(quota::load(&quota::file(state_dir))),
        quota_file: quota::file(state_dir),
        plans: watch::Sender::new(quota::load_plans(&quota::plans_file(state_dir))),
        plans_file: quota::plans_file(state_dir),
        disk: watch::Sender::new(disk::Held::default()),
        doctor: doctor::Doctor::load(restore::per_daemon(state_dir, &own_socket, "doctor")),
        low_memory: watch::Sender::new(None),
        memory: Mutex::default(),
        state_dir: state_dir.to_path_buf(),
        presence: Mutex::new(digest::load(&digest::file(state_dir))),
        presence_file: digest::file(state_dir),
        supervisor: Mutex::new(supervise::Supervisor::load(restore::per_daemon(
            state_dir,
            &own_socket,
            "reruns",
        ))),
        launching: Mutex::default(),
        starting: Default::default(),
        continuing: Mutex::default(),
        chain_fresh: Mutex::default(),
        in_review: Mutex::default(),
        clients: Mutex::default(),
        local_clients: Mutex::default(),
        next_conn: AtomicU64::new(0),
    });
    // Now, before an upgrade can rename a new binary over this one's path.
    valkyrie_proto::binary_id();
    registry.refresh_proposals();
    registry.refresh_items();
    registry.refresh_launches();
    Ok((registry, rx))
}

/// The receiving end of `Registry::seen`, taken once by `facts::run`.
type SeenRx =
    Mutex<Option<mpsc::UnboundedReceiver<(SessionId, PathBuf, valkyrie_context::facts::Seen)>>>;

async fn serve_forever(
    #[cfg_attr(unix, allow(unused_mut))] mut listener: Listener,
    registry: Arc<Registry>,
    mut upgrades: mpsc::Receiver<UpgradeRequest>,
) -> Result<()> {
    tokio::spawn(publish_queue(registry.clone()));
    if let Some(turns) = registry.turns_rx.locked().take() {
        tokio::spawn(extract::run(registry.clone(), turns));
    }
    if let Some(written) = registry.labels_written_rx.locked().take() {
        tokio::spawn(promote::run(registry.clone(), written));
    }
    // The retro's notes become labels on their moments, once (#417).
    let migrating = registry.clone();
    tokio::task::spawn_blocking(move || {
        let store = migrating.context.locked();
        for root in store.projects() {
            match store.migrate_notes(&root) {
                Ok(0) => {}
                Ok(n) => {
                    tracing::info!(project = %root.display(), n, "notes moved onto their moments");
                    let _ = migrating.labels_written.send(root);
                }
                Err(e) => tracing::warn!(project = %root.display(), "notes not moved: {e:#}"),
            }
        }
    });
    if let Some(answers) = registry.answers_rx.locked().take() {
        tokio::spawn(habit::run(registry.clone(), answers));
    }
    if let Some(seen) = registry.seen_rx.locked().take() {
        tokio::spawn(facts::run(registry.clone(), seen));
    }
    tokio::spawn(watch_stale(registry.clone()));
    tokio::spawn(watch_prs(registry.clone()));
    tokio::spawn(lifecycle::on_backlog(registry.clone()));
    tokio::spawn(watch_overlaps(registry.clone()));
    tokio::spawn(watch_closes(registry.clone()));
    tokio::spawn(chat_life::watch_idle_chats(registry.clone()));
    tokio::spawn(sweep::run(registry.clone()));
    tokio::spawn(disk::run(registry.clone()));
    tokio::spawn(doctor::run(registry.clone()));
    tokio::spawn(recordings::run(registry.clone()));
    tokio::spawn(memory::run(registry.clone()));
    tokio::spawn(dispatch::run(registry.clone()));
    tokio::spawn(orchestrate::run(registry.clone()));
    tokio::spawn(mockups::run(registry.clone()));
    tokio::spawn(piece_review::run(registry.clone()));
    tokio::spawn(refine::run(registry.clone()));
    tokio::spawn(tick(registry.clone()));
    tokio::spawn(jobs::run(registry.clone()));
    #[cfg(unix)]
    tokio::spawn(watch_socket(registry.host.socket.clone()));
    tokio::spawn(restore::keep(
        registry.clone(),
        registry.restore_file.clone(),
    ));
    loop {
        let stream = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                Err(e) => {
                    // Usually fd exhaustion; exiting would SIGHUP every hosted agent.
                    tracing::warn!("accept failed: {e}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
            // Handled here, so nothing is accepted while it runs: connections wait in
            // the listen backlog for whichever image comes out of it.
            Some(request) = upgrades.recv() => {
                tokio::time::sleep(ACCEPTED_GRACE).await;
                #[cfg(unix)]
                let error = hand_off(&registry, &listener, &request.exe);
                #[cfg(windows)]
                let error = restart(&registry, &request.exe);
                tracing::error!("upgrade failed, carrying on: {error:#}");
                let _ = request.done.send(Err(error));
                continue;
            }
        };
        let registry = registry.clone();
        tokio::spawn(async move {
            if let Err(e) = serve(stream, registry).await {
                tracing::debug!("client error: {e:#}");
            }
        });
    }
}

/// Freezes every session, saves it to a memfd and execs `exe` with the PTYs and the
/// listener inherited. Only returns if that failed, after unfreezing.
#[cfg(unix)]
fn hand_off(registry: &Registry, listener: &Listener, exe: &Path) -> anyhow::Error {
    registry.frozen.store(true, Ordering::SeqCst);
    let gate = registry
        .gate
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Held until the exec, so no conflict raises or lowers a flag under the snapshot.
    // Before `sessions`, the order `raise_tangles` takes them in.
    let untangling = registry.untangling.locked();
    // Before `sessions` too: `offer_step` looks sessions up under the supervisor.
    let steps = registry.save_steps();
    // Held until the exec, so no session is added or removed under the snapshot.
    let sessions_guard = registry.sessions.locked();
    let sessions: Vec<Arc<Session>> = sessions_guard.values().cloned().collect();
    let orphans = finish_kills(registry);
    let stop = registry.host.stop.locked().clone();
    stop.set();
    for session in &sessions {
        session.stop_io();
    }
    let error = match exec_successor(
        registry,
        listener,
        exe,
        &sessions,
        orphans,
        untangling.save(),
        steps,
    ) {
        Err(e) => e,
        Ok(never) => match never {},
    };
    // Still here: the exec failed. Restart I/O on a fresh stop pipe.
    match StopPipe::new() {
        Ok(stop) => {
            let stop = Arc::new(stop);
            *registry.host.stop.locked() = stop.clone();
            for session in &sessions {
                if let Err(e) = session.resume_io(stop.clone()) {
                    tracing::error!(session = session.id, "I/O not restarted: {e:#}");
                }
            }
        }
        Err(e) => tracing::error!("I/O not restarted: {e}"),
    }
    drop(sessions_guard);
    drop(untangling);
    drop(gate);
    registry.frozen.store(false, Ordering::SeqCst);
    error
}

/// Killed sessions get their SIGKILL now instead of after the grace period (that
/// timer would die with this image). Returns the pids still unreaped after a short
/// wait, for the next image to reap.
#[cfg(unix)]
fn finish_kills(registry: &Registry) -> Vec<u32> {
    let dying: Vec<Arc<Session>> = registry
        .dying
        .locked()
        .drain(..)
        .filter_map(|s| s.upgrade())
        .filter(|s| !s.exited())
        .collect();
    for session in &dying {
        session.force_kill();
    }
    let deadline = Instant::now() + KILL_WAIT;
    while dying.iter().any(|s| !s.exited()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    dying
        .iter()
        .filter(|s| !s.exited())
        .filter_map(|s| s.pid())
        .collect()
}

/// An anonymous file the next image inherits across the exec: a memfd on Linux,
/// elsewhere a private file unlinked as soon as it is open.
#[cfg(target_os = "linux")]
fn handoff_file(_dir: &Path) -> Result<std::fs::File> {
    let name = CString::new("valkyrie-handoff")?;
    // No MFD_CLOEXEC: the next image reads it.
    // SAFETY: valid NUL-terminated name.
    let fd = unsafe { libc::memfd_create(name.as_ptr(), 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error()).context("memfd_create");
    }
    // SAFETY: memfd_create just returned it.
    Ok(std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) }))
}

#[cfg(all(unix, not(target_os = "linux")))]
fn handoff_file(dir: &Path) -> Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    // Made with the first session's transcript; a daemon that has run none yet
    // upgrades too.
    valkyrie_proto::private_dir_all(dir)?;
    let path = dir.join(format!("handoff-{}", std::process::id()));
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .with_context(|| format!("create {}", path.display()))?;
    std::fs::remove_file(&path)?;
    // std opens close-on-exec; the next image must inherit it.
    // SAFETY: clears a flag on a descriptor we own.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFD, 0) } != 0 {
        return Err(std::io::Error::last_os_error()).context("handoff fd");
    }
    Ok(file)
}

#[cfg(unix)]
fn exec_successor(
    registry: &Registry,
    listener: &Listener,
    exe: &Path,
    sessions: &[Arc<Session>],
    orphans: Vec<u32>,
    tangles: Vec<overlap::SavedTangle>,
    steps: supervise::SavedSteps,
) -> Result<std::convert::Infallible> {
    let mut handoff = snapshot(registry, listener.as_raw_fd(), sessions, orphans, tangles);
    handoff.steps = steps;
    let mut memfd = handoff_file(&registry.host.transcript_dir)?;
    let fd = memfd.as_raw_fd();
    memfd.write_all(&serde_json::to_vec(&handoff)?)?;
    memfd.rewind()?;

    let arg = |s: &std::ffi::OsStr| CString::new(s.as_bytes());
    let argv = [
        arg(exe.as_os_str())?,
        CString::new("--socket")?,
        arg(registry.host.socket.as_os_str())?,
        CString::new("daemon")?,
        CString::new("--resume-fd")?,
        CString::new(fd.to_string())?,
    ];
    let mut ptrs: Vec<*const libc::c_char> = argv.iter().map(|a| a.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    // Last, with nothing fallible left before the exec.
    let mut inherit: Vec<RawFd> = sessions.iter().map(|s| s.pty_fd()).collect();
    inherit.push(listener.as_raw_fd());
    inherit.extend(handoff.claim);
    for &fd in &inherit {
        set_cloexec(fd, false);
    }
    tracing::info!(
        generation = registry.generation + 1,
        sessions = sessions.len(),
        "handing off to {}",
        exe.display()
    );
    // SAFETY: argv is a NULL-terminated array of valid C strings that outlive the call.
    unsafe { libc::execv(argv[0].as_ptr(), ptrs.as_ptr()) };
    let error = std::io::Error::last_os_error();
    for &fd in &inherit {
        set_cloexec(fd, true);
    }
    Err(error).with_context(|| format!("exec {}", exe.display()))
}

#[cfg(unix)]
fn snapshot(
    registry: &Registry,
    listener: RawFd,
    sessions: &[Arc<Session>],
    orphans: Vec<u32>,
    tangles: Vec<overlap::SavedTangle>,
) -> Handoff {
    Handoff {
        version: HANDOFF_VERSION,
        generation: registry.generation,
        boot: registry.boot,
        next_id: registry.next_id.load(Ordering::SeqCst),
        socket: registry.host.socket.clone(),
        listener,
        sessions: sessions.iter().map(|s| s.save()).collect(),
        orphans,
        layouts: registry.layouts.locked().clone(),
        dev: registry.dev,
        web: web::pinned(),
        claim: Some(CLAIM_FD.load(Ordering::SeqCst)).filter(|&fd| fd >= 0),
        tangles,
        steps: Default::default(),
    }
}

#[cfg(unix)]
fn set_cloexec(fd: RawFd, on: bool) {
    let flag = if on { libc::FD_CLOEXEC } else { 0 };
    // SAFETY: plain fcntl on an fd this process owns.
    unsafe { libc::fcntl(fd, libc::F_SETFD, flag) };
}

/// Checks `exe` before anything is frozen: it must be an absolute path that runs and
/// parses a handoff of the live sessions (not just claim the same format number).
async fn preflight(registry: &Registry, exe: &Path) -> Result<()> {
    anyhow::ensure!(
        exe.is_absolute(),
        "{} is not an absolute path",
        exe.display()
    );
    #[cfg(unix)]
    let sample = {
        let tangles = registry.untangling.locked().save();
        let mut sample = snapshot(registry, -1, &registry.all(), Vec::new(), tangles);
        sample.steps = registry.save_steps();
        // Only the format matters; queued keystrokes (maybe a pasted secret) stay put.
        for saved in &mut sample.sessions {
            saved.input.clear();
        }
        sample
    };
    // Sessions don't cross a restart: only whether it runs and answers matters.
    #[cfg(windows)]
    let sample = Handoff {
        version: HANDOFF_VERSION,
        generation: registry.generation,
        boot: registry.boot,
        next_id: registry.next_id.load(Ordering::SeqCst),
        socket: registry.host.socket.clone(),
        listener: -1,
        sessions: Vec::new(),
        orphans: Vec::new(),
        layouts: Vec::new(),
        dev: registry.dev,
        web: web::pinned(),
        claim: None,
        tangles: Vec::new(),
        steps: Default::default(),
    };
    let sample = serde_json::to_vec(&sample)?;
    let mut child = tokio::process::Command::new(exe)
        .args(["daemon", "--handoff-check"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("run {}", exe.display()))?;
    let mut stdin = child.stdin.take().context("probe stdin")?;
    let probe = async move {
        use tokio::io::AsyncWriteExt;
        // A binary that ignores stdin may close it early; its answer still decides.
        let _ = stdin.write_all(&sample).await;
        drop(stdin);
        child.wait_with_output().await
    };
    let out = tokio::time::timeout(PREFLIGHT_TIMEOUT, probe)
        .await
        .context("new binary did not answer --handoff-check")?
        .with_context(|| format!("run {}", exe.display()))?;
    let version = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    anyhow::ensure!(
        out.status.success() && version == HANDOFF_VERSION.to_string(),
        "{} speaks handoff format {:?}, this daemon {HANDOFF_VERSION}; restart the daemon instead (this ends its sessions)",
        exe.display(),
        if version.is_empty() { "none" } else { &version }
    );
    Ok(())
}

/// `valk daemon`'s flags for a daemon that carries on as this one was started: a
/// restart has no handoff to say them in (backlog #715).
#[cfg(any(windows, test))]
fn flags(dev: bool, web: Option<std::net::SocketAddr>) -> Vec<String> {
    let mut flags = Vec::new();
    if dev {
        flags.push("--dev".into());
    }
    if let Some(addr) = web {
        flags.extend(["--web".into(), addr.to_string()]);
    }
    flags
}

/// Windows' upgrade (it has no exec to hand the sessions across): saves the restore
/// list, starts `exe` as the next daemon and exits, which ends every session's job.
/// The new daemon brings them back from the list, agents in their conversations
/// (DESIGN §8.3). Only returns if `exe` could not be started, after unfreezing.
#[cfg(windows)]
fn restart(registry: &Registry, exe: &Path) -> anyhow::Error {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::{
        CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, DETACHED_PROCESS,
    };
    registry.frozen.store(true, Ordering::SeqCst);
    let gate = registry
        .gate
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let started = (|| -> Result<()> {
        restore::save_now(registry)?;
        let state = registry
            .host
            .transcript_dir
            .parent()
            .context("no state dir")?;
        let log = valkyrie_proto::private_file()
            .create(true)
            .append(true)
            .open(state.join("daemon.log"))?;
        std::process::Command::new(exe)
            .arg("--socket")
            .arg(&registry.host.socket)
            .arg("daemon")
            .args(flags(registry.dev, web::pinned()))
            .stdin(std::process::Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
            .spawn()
            .with_context(|| format!("start {}", exe.display()))?;
        Ok(())
    })();
    match started {
        Ok(()) => {
            tracing::info!("restarting as {}", exe.display());
            std::process::exit(0);
        }
        Err(error) => {
            drop(gate);
            registry.frozen.store(false, Ordering::SeqCst);
            error
        }
    }
}

async fn upgrade(registry: &Registry, exe: PathBuf) -> Result<Reply> {
    preflight(registry, &exe).await?;
    let (done, result) = oneshot::channel();
    registry
        .upgrades
        .send(UpgradeRequest { exe, done })
        .await
        .map_err(|_| anyhow::anyhow!("daemon is shutting down"))?;
    // On success the process is replaced before this resolves; the client sees EOF.
    result.await?.map(|()| Reply::Done)
}

async fn publish_queue(registry: Arc<Registry>) {
    loop {
        registry.host.changed.notified().await;
        for s in registry.all().iter().filter(|s| s.exited()) {
            registry.note_end(s);
        }
        let both = (
            registry.compute_queue(),
            registry.compute_moves(),
            registry.chat_replies(),
        );
        registry.queue.send_if_modified(|queue| {
            let changed = **queue != both;
            if changed {
                *queue = Arc::new(both);
            }
            changed
        });
    }
}

/// How often decisions are checked for staleness: their files change with commits,
/// not by the second.
const STALE_EVERY: Duration = Duration::from_secs(600);

async fn watch_stale(registry: Arc<Registry>) {
    let mut interval = tokio::time::interval(STALE_EVERY);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        registry.check_stale(None, Duration::ZERO).await;
    }
}

/// How often backlog items' pull requests are read for a merge.
const PRS_EVERY: Duration = Duration::from_secs(300);
/// How often they're read while checks run on one of the user's, from the start of
/// one read to the next: inside 30 s, with room for a slow one (backlog #800). Also
/// how often local git is looked at for a push, which brings new checks.
const PRS_QUICK: Duration = Duration::from_secs(25);

/// Notes agents that changed the same files (`overlap`), then ships items whose
/// PRs merged. Only items with a PR are asked about, so with none open this costs
/// nothing. Then the supervisor's watch on the branches of sessions no item covers
/// (`branches`), once `gh` says who the user is, and the order to merge the open
/// ones in (`merge_order`).
/// How often live agents' worktrees are compared (`overlap`): local git only,
/// and often, since an agent is warned before an edit from the last one
/// (backlog #348).
const OVERLAPS_EVERY: Duration = Duration::from_secs(60);

/// Compares live agents' worktrees for conflicting work every `OVERLAPS_EVERY`
/// (in a debug build, `$VALK_OVERLAPS_EVERY_MS`).
async fn watch_overlaps(registry: Arc<Registry>) {
    let every = std::env::var("VALK_OVERLAPS_EVERY_MS")
        .ok()
        .filter(|_| cfg!(debug_assertions))
        .and_then(|ms| ms.parse().ok())
        .map_or(OVERLAPS_EVERY, Duration::from_millis);
    let mut interval = tokio::time::interval(every);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        registry.watch_overlaps().await;
    }
}

/// How often all-clear sessions are checked for an auto-close (backlog #404).
const CLOSES_EVERY: Duration = Duration::from_secs(60);

/// Closes all-clear sessions by an auto-close policy every `CLOSES_EVERY` (in a
/// debug build, `$VALK_CLOSES_EVERY_MS`).
async fn watch_closes(registry: Arc<Registry>) {
    let every = std::env::var("VALK_CLOSES_EVERY_MS")
        .ok()
        .filter(|_| cfg!(debug_assertions))
        .and_then(|ms| ms.parse().ok())
        .map_or(CLOSES_EVERY, Duration::from_millis);
    let mut interval = tokio::time::interval(every);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        registry.watch_closes().await;
    }
}

async fn watch_prs(registry: Arc<Registry>) {
    // In a debug build, `$VALK_PRS_EVERY_MS` for trying the watchers out, and
    // `$VALK_PRS_QUICK_MS` for the pace while checks run.
    let ms = |name: &str| {
        std::env::var(name)
            .ok()
            .filter(|_| cfg!(debug_assertions))
            .and_then(|ms| ms.parse().ok())
            .map(Duration::from_millis)
    };
    let set = ms("VALK_PRS_EVERY_MS");
    let every = set.unwrap_or(PRS_EVERY);
    let quick = ms("VALK_PRS_QUICK_MS").unwrap_or(set.unwrap_or(PRS_QUICK));
    let lookup = registry.pr_lookup(every);
    let mut me: Option<String> = None;
    loop {
        let started = tokio::time::Instant::now();
        // From before the read, so a push during it counts.
        let signs = registry.pr_signs().await;
        let mut next = every;
        // A merge that leaves another PR conflicting reads them all again at once,
        // so its agent hears now rather than a pass later (backlog #215).
        for _ in 0..2 {
            next = read_prs(&registry, &lookup, &mut me, (quick, every)).await;
            if !registry.watching.locked().take_rerun() {
                break;
            }
        }
        // On time, or at once: the user merged one from a review run, a view of them
        // opened, or a branch was pushed from here.
        let due = started + next;
        loop {
            let look = tokio::time::Instant::now() + quick;
            tokio::select! {
                () = tokio::time::sleep_until(due) => break,
                () = registry.poll_now.notified() => break,
                () = tokio::time::sleep_until(look), if look < due => {
                    if registry.pr_signs().await != signs {
                        break;
                    }
                }
            }
        }
    }
}

/// One pass of `watch_prs` over the pull requests, then the merge order. Returns how
/// long after its start the next is due: the first of `pace` while checks run, else
/// the second.
async fn read_prs(
    registry: &Arc<Registry>,
    lookup: &work::PrLookup,
    me: &mut Option<String>,
    pace: (Duration, Duration),
) -> Duration {
    registry.watching.locked().begin();
    registry.search_mine(pace.1).await;
    registry.ship_merged_prs(lookup.clone()).await;
    registry.land().await;
    if me.is_none() {
        *me = tokio::task::spawn_blocking(branches::me)
            .await
            .ok()
            .flatten();
    }
    if let Some(me) = me.as_deref() {
        registry.watch_branches(lookup.clone(), me).await;
    }
    registry.read_mine(lookup.clone()).await;
    registry.read_blocked_prs(lookup.clone()).await;
    let now = session::now_ms() / 1000;
    let next = {
        let mut watching = registry.watching.locked();
        let next = match watching.running(now) {
            true => pace.0.min(pace.1),
            false => pace.1,
        };
        watching.end(now, next);
        next
    };
    registry.plan_merges().await;
    // What the pass read, set against each session's wrap-up (backlog #355).
    let again = registry.clone();
    let _ = tokio::task::spawn_blocking(move || again.reclassify_all()).await;
    next
}

async fn tick(registry: Arc<Registry>) {
    let mut interval = tokio::time::interval(TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        let now = session::now_ms();
        for session in registry.all() {
            session.tick(now);
        }
        registry.sweep(now);
    }
}

/// How often a daemon checks that its socket is still the one it bound.
#[cfg(unix)]
const SOCKET_CHECK: Duration = Duration::from_secs(2);

/// Exits once `socket` is gone, or another file has taken its path, on two checks
/// in a row. No client can reach this daemon again then, so it would only hold its
/// sessions, memory and binary for good: test and scratch daemons outliving their
/// removed directories (backlog #231, #246). An upgrade hands the same listener
/// across, so the file stays the same; an error other than not-found (a hung or
/// flaky filesystem) proves nothing and never counts.
#[cfg(unix)]
async fn watch_socket(socket: PathBuf) {
    use std::os::unix::fs::MetadataExt;
    let id = |meta: &std::fs::Metadata| (meta.dev(), meta.ino());
    let bound = match std::fs::metadata(&socket) {
        Ok(meta) => id(&meta),
        Err(e) => {
            tracing::warn!("not watching {}: {e}", socket.display());
            return;
        }
    };
    let mut interval = tokio::time::interval(SOCKET_CHECK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut gone = 0;
    loop {
        interval.tick().await;
        let path = socket.clone();
        let Ok(seen) = tokio::task::spawn_blocking(move || std::fs::metadata(path)).await else {
            continue;
        };
        gone = match seen {
            Ok(meta) if id(&meta) == bound => 0,
            Ok(_) => gone + 1,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => gone + 1,
            Err(_) => gone,
        };
        if gone >= 2 {
            tracing::warn!(
                "{} is gone; no client can reach us, exiting",
                socket.display()
            );
            std::process::exit(0);
        }
    }
}

struct Attachment {
    session: Arc<Session>,
    task: JoinHandle<()>,
}

impl Attachment {
    /// Stops forwarding and waits until the task is gone, so none of its frames can
    /// land after whatever this connection sends next.
    async fn end(self) {
        self.task.abort();
        let _ = self.task.await;
        self.session.detach();
    }
}

async fn serve(stream: Stream, registry: Arc<Registry>) -> Result<()> {
    // Who is asking, for requests an agent may not make (ADR-0007 §4).
    let peer = context::Peer::of(&stream);
    let conn = registry.next_conn.fetch_add(1, Ordering::Relaxed);
    // Whose actions this connection carries, for the usage log: `tui`, `web`, or
    // `None` for the CLI's (which records its own). Worked out at its first.
    let mut surface: Option<Option<String>> = None;
    // Whether this connection is an agent's (`Some(Some(agent))`), worked out the
    // first time it starts or types into a session: those sessions then count as
    // the agent's doing, so it can't launder a decision through them.
    let mut driver: Option<Option<String>> = None;
    // The session this connection comes from: what the supervisor's, a reviewer's
    // or any agent's types into other sessions is checked (`let_type`). Worked out
    // the first time it types.
    let mut typist: Option<Option<Arc<session::Session>>> = None;
    let (mut rd, mut wr) = tokio::io::split(stream);
    let (out, mut out_rx) = mpsc::channel::<Arc<ServerMsg>>(OUT_CAPACITY);
    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            if write_frame(&mut wr, &*msg).await.is_err() {
                break;
            }
        }
    });

    // Every pane of the attached tab; one session for a tab that isn't split.
    let mut attachments: Vec<Attachment> = Vec::new();
    let mut queue_watch: Option<JoinHandle<()>> = None;
    let mut notice_watch: Option<JoinHandle<()>> = None;
    // This connection is one of `notice_viewers`.
    let mut notice_viewer = false;
    // Hidden sessions this connection spawned: nobody else can find them, so they
    // go with it.
    let mut owned_hidden: Vec<SessionId> = Vec::new();
    // Cleanup below must run however the connection ends: a client that dies with
    // unread frames shows up as a read error (ECONNRESET), not EOF.
    let ended = loop {
        let msg = match read_message::<_, ClientMsg>(&mut rd).await {
            Ok(Some(Frame::Known(msg))) => msg,
            // A newer client's request: refuse it and keep the connection, so
            // the rest of what it does still works (`PROTOCOL` moves only on
            // breaking changes).
            Ok(Some(Frame::Unknown { req, t, error })) => {
                tracing::warn!(?t, %error, "a request this daemon can't read");
                if let Some(req) = req {
                    let what = t.as_deref().unwrap_or("that request");
                    let why = anyhow::anyhow!(
                        "the daemon couldn't read `{what}` ({error}); if this valk is newer \
                         than the daemon, run `valk upgrade` (keeps every session)"
                    );
                    reply(&out, req, Err(why)).await;
                }
                continue;
            }
            Ok(None) => break Ok(()),
            Err(e) => break Err(e),
        };
        if usage::feature(&msg).is_some() {
            let surface = surface.get_or_insert_with(|| {
                let kind = registry.clients.locked().get(&conn).map(|c| c.kind.clone());
                usage::surface(kind, peer.as_ref().map(context::Peer::pid))
            });
            if let Some(surface) = surface {
                usage::record(surface, &msg);
            }
        }
        let (req, result) = match msg {
            ClientMsg::Hello { req, client } => {
                // Only the kinds `valk upgrade` names; anything else is ignored.
                if let Some(client) = client
                    && matches!(client.kind.as_str(), "tui" | "web")
                {
                    if peer.is_some_and(|p| u32::try_from(p.pid()) == Ok(client.pid)) {
                        registry.local_clients.locked().insert(conn);
                    }
                    registry.clients.locked().insert(conn, client);
                }
                (
                    req,
                    Ok(Reply::Hello {
                        protocol: valkyrie_proto::PROTOCOL,
                        generation: registry.generation,
                        boot: registry.boot,
                        dev: registry.dev,
                        exe: Some(registry.host.hook_exe.clone()),
                        binary: valkyrie_proto::binary_id(),
                        version: Some(env!("CARGO_PKG_VERSION").to_string()),
                    }),
                )
            }
            ClientMsg::Clients { req } => (req, Ok(registry.clients())),
            ClientMsg::Presence { req } => (
                req,
                Ok(Reply::Presence {
                    last_ms: registry.presence.locked().last_ms,
                }),
            ),
            ClientMsg::Input { session, data } => {
                if let Ok(s) = registry.get(session) {
                    let from = typist.get_or_insert_with(|| registry.caller(peer).session);
                    let by = driver
                        .get_or_insert_with(|| registry.caller(peer).agent)
                        .clone();
                    if let Err(why) = registry.type_into(&s, data, from.as_deref(), by.as_deref()) {
                        tracing::warn!(session, %why, "input dropped");
                    }
                }
                continue;
            }
            ClientMsg::Here => {
                // A TUI an agent drives isn't you at the keyboard.
                if driver
                    .get_or_insert_with(|| registry.caller(peer).agent)
                    .is_none()
                {
                    registry.you_typed();
                }
                continue;
            }
            ClientMsg::Resize { session, size } => {
                if let Ok(s) = registry.get(session) {
                    s.resize(size);
                }
                continue;
            }
            ClientMsg::HalfWritten { session, from, on } => {
                registry.half_written(session, from, on);
                continue;
            }
            ClientMsg::CellPixels {
                session,
                width,
                height,
            } => {
                if width > 0 && height > 0 {
                    *registry.host.cell_px.locked() = Some((width, height));
                    if let Some(s) = session.and_then(|id| registry.get(id).ok()) {
                        s.set_cell_pixels((width, height));
                    }
                }
                continue;
            }
            ClientMsg::Quota { quota } => {
                registry.set_quota(quota);
                continue;
            }
            ClientMsg::TermImages { draws } => {
                let none = &registry.host.no_images;
                none.store(!draws, std::sync::atomic::Ordering::Relaxed);
                for s in registry.all() {
                    s.set_draws(draws);
                }
                continue;
            }
            ClientMsg::TermColors { session, colors } => {
                // One session's colors don't become the default: a phone's palette
                // must not recolor what the desktop spawns next.
                match session {
                    Some(id) => {
                        if let Ok(s) = registry.get(id) {
                            s.set_colors(colors);
                        }
                    }
                    None => *registry.host.colors.locked() = colors,
                }
                continue;
            }
            ClientMsg::Hook {
                session,
                agent,
                sent_us,
                payload,
            } => {
                // A Stop a policy kept going isn't the end of a turn: the
                // agent is still at it, and nothing should say it finished.
                let turn_ended =
                    payload["hook_event_name"] == "Stop" && payload["valk_continued"].is_null();
                // Copilot's plan, as its sessions start and end turns (backlog #468).
                if agent == "copilot"
                    && matches!(
                        payload["hook_event_name"].as_str(),
                        Some("SessionStart" | "Stop")
                    )
                {
                    registry.read_copilot_quota();
                }
                let mut payload = payload;
                if payload["hook_event_name"] == "StopFailure"
                    && let Some(at) = quota::resets_at(registry.quota.borrow().as_deref(), &payload)
                {
                    payload["valk_resets_at"] = at.into();
                }
                let turn = registry.starting.turn(session, sent_us);
                match registry.get(session) {
                    Ok(s) => {
                        let heard = s.hook(&agent, sent_us, payload);
                        drop(turn);
                        if let Some((cwd, seen)) = heard.seen {
                            let _ = registry.seen.send((session, cwd, seen));
                        }
                        if let Some(failed) = heard.failed {
                            registry.peer_fix(&s, failed);
                        }
                        match heard.ghost {
                            Some(ghost::Heard::Stuck(moment)) => registry.start_ghost(&s, moment),
                            Some(ghost::Heard::Outcome(record)) => {
                                let registry = registry.clone();
                                let s = s.clone();
                                tokio::task::spawn_blocking(move || {
                                    registry.ghost_outcome(&s, record)
                                });
                            }
                            None => {}
                        }
                        if let Some(named) = heard.chain {
                            registry.user_continued(&s, named);
                        }
                        if let Some(after) = heard.kept_open {
                            registry.kept_open(&s, after);
                        }
                        habit::record_outcomes(&registry, &s);
                        // Git and `gh` take a while; the record can wait, the hook can't.
                        // Numbered by the hook, so a reply typed meanwhile waits for it.
                        if let Some((n, cwd)) = heard.read {
                            let answers = registry.answers.clone();
                            let registry = registry.clone();
                            tokio::task::spawn_blocking(move || {
                                let item = registry.item_of(session);
                                let answered = s.log_work(
                                    n,
                                    work::at(&cwd, item.as_ref(), Some(s.started_in())),
                                );
                                habit::record_outcomes(&registry, &s);
                                registry.reclassify(&s);
                                if let Some(answered) = answered {
                                    let _ = answers.send((session, answered));
                                }
                            });
                        }
                    }
                    Err(_) => tracing::debug!(session, "hook for unknown session"),
                }
                if turn_ended {
                    let _ = registry.turns.send(session);
                }
                continue;
            }
            ClientMsg::WatchQueue { req } => {
                reply(&out, req, Ok(Reply::Done)).await;
                if queue_watch.is_none() {
                    // Proposals as `Decisions` gives them: an agent sees their titles.
                    let caller = registry.caller(peer);
                    let agent = caller
                        .agent
                        .is_some()
                        .then(|| caller.session.as_ref().map(|s| s.id));
                    queue_watch = Some(tokio::spawn(forward_queue(
                        registry.clone(),
                        agent,
                        out.clone(),
                    )));
                }
                continue;
            }
            ClientMsg::WatchNotices { req, shows } => {
                reply(&out, req, Ok(Reply::Done)).await;
                // Counted once, however often it asks.
                if shows && !notice_viewer {
                    notice_viewer = true;
                    registry.notice_viewers.fetch_add(1, Ordering::Relaxed);
                }
                if notice_watch.is_none() {
                    notice_watch = Some(tokio::spawn(forward_notices(
                        registry.notices.subscribe(),
                        out.clone(),
                    )));
                }
                continue;
            }
            ClientMsg::Notify { req, text, sound } => (req, registry.notify(&text, sound)),
            ClientMsg::Decide { req, decision } => (req, registry.decide(decision, peer)),
            ClientMsg::ForgetLabel { req, cwd, moment } => {
                (req, registry.forget_label(&cwd, &moment, peer))
            }
            ClientMsg::Lessons { req, cwd } => {
                // Staleness runs `git`: off the connection's thread.
                let registry = registry.clone();
                let listed =
                    tokio::task::spawn_blocking(move || registry.lessons(cwd.as_deref())).await;
                (
                    req,
                    listed.map_err(|e| anyhow::anyhow!("listing the lessons: {e}")),
                )
            }
            ClientMsg::Wiki { req, cwd } => {
                // Staleness runs `git`: off the connection's thread.
                let registry = registry.clone();
                let listed = tokio::task::spawn_blocking(move || registry.wiki(&cwd)).await;
                (
                    req,
                    listed.map_err(|e| anyhow::anyhow!("listing the wiki: {e}")),
                )
            }
            ClientMsg::ServedTo { req, project, id } => {
                (req, registry.served_to(project, id).await)
            }
            ClientMsg::Repos { req } => {
                // Scans folders and resolves checkouts: off the connection's thread.
                let registry = registry.clone();
                let listed = tokio::task::spawn_blocking(move || registry.repos()).await;
                (
                    req,
                    listed.map_err(|e| anyhow::anyhow!("listing repositories: {e}")),
                )
            }
            ClientMsg::RepoEdit { req, edit } => {
                let registry = registry.clone();
                let edited = tokio::task::spawn_blocking(move || registry.repo_edit(&edit)).await;
                (
                    req,
                    edited.unwrap_or_else(|e| Err(anyhow::anyhow!("changing repositories: {e}"))),
                )
            }
            ClientMsg::WikiPage { req, cwd, page } => {
                let registry = registry.clone();
                let read =
                    tokio::task::spawn_blocking(move || registry.wiki_page(&cwd, &page)).await;
                (
                    req,
                    read.unwrap_or_else(|e| Err(anyhow::anyhow!("reading the wiki: {e}"))),
                )
            }
            ClientMsg::WikiExplore {
                req,
                cwd,
                stale,
                agent,
                size,
                env,
            } => {
                let result = match registry.wiki_explore(&cwd, stale, &agent, size, env).await {
                    Ok((reply, started)) => {
                        let reply = Ok(reply);
                        if started {
                            mark_driven(&registry, &reply, &mut driver, peer);
                        }
                        reply
                    }
                    Err(e) => Err(e),
                };
                (req, result)
            }
            ClientMsg::Tutor {
                req,
                agent,
                size,
                env,
            } => {
                let result = match registry.tutor(&agent, size, env).await {
                    Ok((reply, started)) => {
                        let reply = Ok(reply);
                        if started {
                            mark_driven(&registry, &reply, &mut driver, peer);
                        }
                        reply
                    }
                    Err(e) => Err(e),
                };
                (req, result)
            }
            ClientMsg::Review {
                req,
                project,
                id,
                action,
                seen,
            } => (req, registry.review(&project, id, &action, seen, peer)),
            ClientMsg::Overrides { req } => (req, Ok(registry.overrides())),
            ClientMsg::DecisionCards { req, cwd } => (req, registry.decision_cards(cwd).await),
            ClientMsg::Decisions { req, cwd } => {
                // Fresh flags for whoever asks; the background check is only every
                // few minutes.
                let root = cwd.as_deref().map(valkyrie_context::project::root);
                registry.check_stale(root, Duration::from_secs(30)).await;
                (req, Ok(registry.decisions(cwd, peer)))
            }
            ClientMsg::MarkReportRead { req, id } => (req, registry.read_report(id)),
            ClientMsg::Jobs { req, action } => {
                let r = registry.clone();
                let result = tokio::task::spawn_blocking(move || r.jobs_request(action, peer))
                    .await
                    .unwrap_or_else(|e| Err(anyhow::anyhow!("jobs: {e}")));
                (req, result)
            }
            ClientMsg::ChatSettings { req, set } => {
                let r = registry.clone();
                let result = tokio::task::spawn_blocking(move || r.chat_settings(set, peer))
                    .await
                    .unwrap_or_else(|e| Err(anyhow::anyhow!("chat settings: {e}")));
                (req, result)
            }
            ClientMsg::StartChat {
                req,
                text,
                model,
                size,
                env,
            } => {
                let result = registry.start_chat(&text, model.as_deref(), size, env, peer);
                mark_driven(&registry, &result, &mut driver, peer);
                (req, result)
            }
            ClientMsg::DraftMove { req, session } => {
                let r = registry.clone();
                let result = tokio::task::spawn_blocking(move || r.draft_move(session, peer))
                    .await
                    .unwrap_or_else(|e| Err(anyhow::anyhow!("move: {e}")));
                (req, result)
            }
            ClientMsg::MoveChat {
                req,
                session,
                cwd,
                agent,
                model,
                profile,
                summary,
                transcript,
                size,
                env,
            } => {
                let r = registry.clone();
                let to = move_chat::MoveTo {
                    cwd,
                    agent,
                    model,
                    profile,
                    summary,
                    transcript,
                    size,
                    env,
                };
                let result = tokio::task::spawn_blocking(move || r.move_chat(session, to, peer))
                    .await
                    .unwrap_or_else(|e| Err(anyhow::anyhow!("move: {e}")));
                (req, result)
            }
            ClientMsg::MarkSeen { req, session, seq } => (
                req,
                registry.get(session).map(|s| {
                    s.mark_seen(seq);
                    Reply::Done
                }),
            ),
            ClientMsg::Move { req, session, to } => (req, registry.move_session(session, to)),
            ClientMsg::Split {
                req,
                session,
                side,
                spec,
            } => {
                // Checked first too, so a bad target never costs a checkout.
                let by = driver.get_or_insert_with(|| registry.caller(peer).agent);
                let room = registry.spawn_room(by.is_some(), &spec);
                let result = match registry.listed().iter().any(|s| s.id == session) {
                    true if room.is_err() => room.map(|()| Reply::Done),
                    true => in_worktree(spec, |spec| split(&registry, session, side, spec)).await,
                    false => Err(anyhow::anyhow!("no session {session}")),
                };
                mark_driven(&registry, &result, &mut driver, peer);
                (req, result)
            }
            ClientMsg::Ratio { req, a, b, ratio } => {
                let set = registry
                    .layouts
                    .locked()
                    .iter_mut()
                    .any(|p| p.set_ratio(a, b, ratio));
                let result = if set {
                    Ok(Reply::Done)
                } else {
                    Err(anyhow::anyhow!("sessions {a} and {b} are not split"))
                };
                (req, result)
            }
            ClientMsg::Report {
                req,
                session,
                text,
                ttl_secs,
            } => (
                req,
                registry.get(session).map(|s| {
                    s.report(text, ttl_secs);
                    Reply::Done
                }),
            ),
            ClientMsg::Wrap { req, session, wrap } => (
                req,
                registry.get(session).map(|s| {
                    s.set_wrap(wrap);
                    registry.reclassify(&s);
                    Reply::Done
                }),
            ),
            ClientMsg::Board { req, session, on } => (req, registry.set_board(session, on)),
            ClientMsg::Rename { req, session, name } => (
                req,
                registry.get(session).map(|s| {
                    s.rename(name);
                    Reply::Done
                }),
            ),
            ClientMsg::Spawn { req, spec } => {
                let hidden = spec.hidden;
                let by = driver.get_or_insert_with(|| registry.caller(peer).agent);
                let result = match registry.spawn_room(by.is_some(), &spec) {
                    Ok(()) => in_worktree(spec, |spec| spawn(&registry, spec)).await,
                    Err(why) => Err(why),
                };
                if hidden && let Ok(Reply::Session { info }) = &result {
                    owned_hidden.push(info.id);
                }
                mark_driven(&registry, &result, &mut driver, peer);
                (req, result)
            }
            ClientMsg::AddItem {
                req,
                item,
                take,
                branch,
                pr,
            } => {
                let take = take.then_some((branch.as_deref(), pr.as_deref()));
                (req, registry.add_item(&item, take, peer))
            }
            ClientMsg::Items { req } => (req, Ok(registry.items())),
            ClientMsg::ChangeItem { req, id, change } => {
                (req, registry.change_item(id, change, peer).await)
            }
            ClientMsg::DeleteItem { req, id } => (req, registry.delete_item(id, peer).await),
            ClientMsg::NoteItem { req, id, text } => (req, registry.note_item(id, &text, peer)),
            ClientMsg::RecordStep { req, id, step } => (req, registry.record_step(id, &step, peer)),
            ClientMsg::ItemSteps { req, id } => (req, registry.item_steps(id).await),
            ClientMsg::AnswerStep {
                req,
                id,
                step,
                approved,
                comment,
            } => (
                req,
                registry.answer_step(id, step, approved, &comment, peer),
            ),
            ClientMsg::AskUser { req, of } => (req, registry.ask_user(of, peer)),
            ClientMsg::ReadAsk { req, of } => (req, registry.read_ask(of, peer)),
            ClientMsg::AnswerAsk {
                req,
                of,
                mark,
                accept,
                comment,
            } => (
                req,
                registry.answer_ask(of, &mark, accept, &comment, peer).await,
            ),
            ClientMsg::AnswerTold { req, of } => {
                let (registry, out) = (Arc::clone(&registry), out.clone());
                // Without holding up the connection, as for `Prompt`.
                tokio::spawn(async move {
                    let told = registry.answer_told(of).await;
                    reply(&out, req, Ok(told)).await;
                });
                continue;
            }
            ClientMsg::StepImage { req, id, name } => (req, registry.step_image(id, &name)),
            ClientMsg::ReadStepImage { req, id, name } => {
                (req, pictures::read(registry.step_image(id, &name)).await)
            }
            ClientMsg::ItemFacts { req, id } => (req, registry.item_facts(id).await),
            ClientMsg::TakeStep {
                req,
                session,
                seq,
                action,
            } => (req, registry.take_step(session, seq, action, peer).await),
            ClientMsg::AnswerLaunch {
                req,
                project,
                id,
                launch,
            } => (req, registry.answer_launch(project, id, launch, peer).await),
            ClientMsg::TakeItem {
                req,
                id,
                branch,
                pr,
                steal,
                checkout,
            } => {
                let taken =
                    registry.take_item(id, branch.as_deref(), pr.as_deref(), checkout, steal, peer);
                (req, taken.await)
            }
            ClientMsg::AdoptSession {
                req,
                session,
                title,
                kind,
            } => (
                req,
                registry.adopt_session(session, title, kind, peer).await,
            ),
            ClientMsg::MyItem { req } => (req, registry.my_item(peer)),
            ClientMsg::MyTurn { req } => (req, registry.my_turn(peer)),
            ClientMsg::CloseOut { req, session, act } => {
                (req, registry.close_out(session, act, peer).await)
            }
            ClientMsg::ReviewPr { req, url } => (req, registry.review_pr(url).await),
            ClientMsg::MergePr { req, url } => (req, registry.merge_pr(url, peer).await),
            ClientMsg::Type { req, session, data } => {
                let caller = registry.caller(peer);
                let by = caller.agent.as_deref();
                (
                    req,
                    registry.type_keys(session, data, caller.session.as_deref(), by),
                )
            }
            ClientMsg::Prompt { req, session, text } => {
                let caller = registry.caller(peer);
                let by = caller.agent.as_deref();
                match registry.type_prompt(session, &text, caller.session.as_deref(), by) {
                    // Answered when it's known, without holding up the connection.
                    Ok(typed) => {
                        let out = out.clone();
                        tokio::spawn(async move {
                            let sent = typed.sent().await;
                            reply(&out, req, Ok(Reply::Prompted { sent })).await;
                        });
                        continue;
                    }
                    Err(e) => (req, Err(e)),
                }
            }
            ClientMsg::CommentPr { req, url, text } => {
                (req, registry.comment_pr(url, text, peer).await)
            }
            ClientMsg::ShipMerged { req, dry_run, only } => {
                (req, registry.ship_merged(dry_run, only, peer).await)
            }
            ClientMsg::FreeDisk { req } => (req, Ok(registry.free_disk().await)),
            ClientMsg::Doctor { req, fix } => (req, registry.examine(fix, peer).await),
            ClientMsg::HideFindings { req } => (req, registry.hide_findings(peer)),
            ClientMsg::PruneWorktrees {
                req,
                cwd,
                remote,
                remove,
            } => (
                req,
                registry.prune_worktrees(cwd, remote, remove, peer).await,
            ),
            ClientMsg::LaunchItem {
                req,
                id,
                agent,
                worktree,
                size,
                env,
                model,
            } => {
                let result = registry
                    .launch_item(id, &agent, model, worktree, size, env, peer)
                    .await;
                mark_driven(&registry, &result, &mut driver, peer);
                (req, result)
            }
            ClientMsg::RefineItem {
                req,
                id,
                agent,
                size,
                env,
                model,
            } => {
                let result = registry
                    .refine_item(id, &agent, model, size, env, peer)
                    .await;
                mark_driven(&registry, &result, &mut driver, peer);
                (req, result)
            }
            ClientMsg::Siblings { req, session } => (req, registry.siblings(session)),
            ClientMsg::Untangle { req, session, why } => (req, registry.untangle(session, &why)),
            ClientMsg::EditCheck {
                req,
                session,
                file,
                lines,
            } => (req, registry.edit_check(session, &file, lines)),
            ClientMsg::Auto { req, mode } => (req, registry.auto(mode, peer)),
            ClientMsg::Supervise { req, on } => (req, registry.supervise(on, peer)),
            ClientMsg::WebServer { req, on } => (req, registry.web_server(on, peer)),
            ClientMsg::Context { req, on } => (req, registry.context(on, peer)),
            ClientMsg::Hosts { req, set } => (req, registry.hosts(set, peer)),
            ClientMsg::ChatHost { req, set } => (req, registry.chat_host(set, peer)),
            ClientMsg::WebHostBound { req, addrs, note } => (
                req,
                registry.web_host_bound(web::HostBound { addrs, note }, peer),
            ),
            ClientMsg::PieceReviews { req, on } => (req, registry.piece_reviews(on, peer)),
            ClientMsg::ReviewVerdict { req, pass, text } => {
                (req, registry.review_verdict(pass, &text, peer))
            }
            ClientMsg::FollowMain { req, on } => (req, registry.follow_main(on, peer)),
            ClientMsg::WebServerConfig {
                req,
                on,
                listen,
                url,
                host_listen,
                host_port,
            } => (
                req,
                registry.web_server_config(
                    web::WebChange {
                        on,
                        listen,
                        url,
                        host_on: host_listen,
                        host_port,
                    },
                    peer,
                ),
            ),
            ClientMsg::SupervisorSession {
                req,
                cwd,
                size,
                env,
            } => (req, registry.supervisor_session(cwd, size, env, peer)),
            ClientMsg::WriteDoc { req, doc } => (req, registry.write_doc(doc, peer)),
            ClientMsg::SavePlan {
                req,
                path,
                cwd,
                conversation,
                body,
                stop,
            } => {
                let draft = valkyrie_context::docs::PlanDraft { path, cwd, body };
                let said = registry.save_plan(&draft, conversation.as_deref(), stop, peer);
                (req, said)
            }
            ClientMsg::ReadDoc { req, which } => (req, registry.read_doc(&which, peer)),
            ClientMsg::EditDoc {
                req,
                id,
                base,
                body,
            } => (req, registry.edit_doc(id, &base, &body, peer)),
            ClientMsg::Docs {
                req,
                count_only,
                session,
            } => (req, registry.docs(count_only, session)),
            ClientMsg::SessionFiles {
                req,
                session,
                check,
            } => (req, registry.session_files(session, check, peer).await),
            ClientMsg::ReadSessionFile { req, session, path } => {
                (req, registry.read_session_file(session, path, peer).await)
            }
            ClientMsg::ShowPictures { req, session, show } => {
                (req, registry.show_pictures(session, show, peer).await)
            }
            ClientMsg::Pictures { req, session } => (req, registry.pictures(session, peer).await),
            ClientMsg::ReadPicture { req, session, id } => {
                let path = registry.picture_file(session, id, peer).await;
                (req, pictures::read(path).await)
            }
            ClientMsg::PictureFile { req, session, id } => {
                (req, registry.picture_file(session, id, peer).await)
            }
            ClientMsg::Digest { req, since_ms, by } => (req, registry.digest(since_ms, by).await),
            ClientMsg::SupervisorLog { req } => (req, registry.supervisor_log()),
            ClientMsg::SupervisorWatch { req, fresh: false } => (req, registry.supervisor_watch()),
            // Answered when it's read, without holding up the connection.
            ClientMsg::SupervisorWatch { req, fresh: true } => {
                let (out, registry) = (out.clone(), registry.clone());
                tokio::spawn(async move {
                    reply(&out, req, registry.supervisor_watch_fresh().await).await;
                });
                continue;
            }
            ClientMsg::Memory { req } => {
                let low = registry.low_memory.borrow().as_deref().cloned();
                (req, Ok(Reply::Memory { low }))
            }
            ClientMsg::History { req } => (req, registry.history().await),
            ClientMsg::PastChat { req, key } => (req, registry.past_chat(&key).await),
            ClientMsg::Resume {
                req,
                key,
                size,
                env,
                text,
            } => {
                let caller = registry.caller(peer);
                let room = match caller.agent {
                    Some(_) => {
                        registry.memory_room(&format!("resume {key}"), "a session to resume")
                    }
                    None => Ok(()),
                };
                let resumed = match room {
                    Ok(()) => registry.resume(&key, size, env, &text, Some(&caller)).await,
                    Err(why) => Err(why),
                };
                let result = match resumed {
                    Ok((reply, started)) => {
                        let reply = Ok(reply);
                        if started {
                            mark_driven(&registry, &reply, &mut driver, peer);
                        }
                        reply
                    }
                    Err(e) => Err(e),
                };
                (req, result)
            }
            ClientMsg::Search {
                req,
                query,
                since_ms,
                repo,
                limit,
            } => (req, registry.search(query, since_ms, repo, limit).await),
            ClientMsg::OpenDoc { req, key } => (req, registry.open_doc(&key)),
            ClientMsg::DocComments { req, key } => (req, registry.doc_comments(&key)),
            ClientMsg::CommentDoc {
                req,
                key,
                quote,
                text,
            } => (
                req,
                registry.comment_doc(&key, quote.as_deref(), &text, peer),
            ),
            ClientMsg::ResolveComment { req, key, comment } => {
                (req, registry.resolve_comment(&key, comment, peer))
            }
            ClientMsg::SaveDoc {
                req,
                key,
                base,
                body,
            } => (req, registry.save_doc(&key, &base, &body, peer)),
            ClientMsg::DocHistory { req, key, version } => {
                (req, registry.doc_history(&key, version.as_deref()))
            }
            ClientMsg::RestoreDoc {
                req,
                key,
                base,
                version,
            } => (req, registry.restore_doc(&key, &base, &version, peer)),
            ClientMsg::DeleteDoc { req, key, base } => {
                (req, registry.delete_doc(&key, &base, peer))
            }
            ClientMsg::UndeleteDoc { req, token } => (req, registry.undelete_doc(&token, peer)),
            ClientMsg::DeletedDocs { req } => (req, registry.deleted_docs()),
            ClientMsg::DocsSeen { req, at } => (req, registry.docs_seen(at, peer)),
            ClientMsg::DocsRoot { req, root } => (req, registry.docs_root(root, peer)),
            ClientMsg::Vouch { req, what } => (
                req,
                registry.vouch_in_person(peer, &what).map(|()| Reply::Done),
            ),
            ClientMsg::Upgrade { req, exe } => (req, upgrade(&registry, exe).await),
            ClientMsg::List { req } => {
                let sessions = registry.standing();
                let layouts = registry.layouts();
                (req, Ok(Reply::Sessions { sessions, layouts }))
            }
            ClientMsg::Kill { req, session } => {
                (req, registry.kill_session(session).map(|()| Reply::Done))
            }
            ClientMsg::Dump { req, session } => (
                req,
                registry
                    .get(session)
                    .map(|s| Reply::Text { text: s.text() }),
            ),
            ClientMsg::Scrollback {
                req,
                session,
                anchor,
            } => (req, registry.get(session).map(|s| s.scrollback(anchor))),
            ClientMsg::Detach { req } => {
                for a in attachments.drain(..) {
                    a.end().await;
                }
                (req, Ok(Reply::Done))
            }
            ClientMsg::Attach { req, session, size } => match registry.get(session) {
                Ok(s) => {
                    for a in attachments.drain(..) {
                        a.end().await;
                    }
                    if let Some(size) = size {
                        s.resize(size);
                    }
                    s.attach();
                    reply(&out, req, Ok(Reply::Done)).await;
                    let task = tokio::spawn(forward(s.clone(), out.clone()));
                    attachments.push(Attachment { session: s, task });
                    continue;
                }
                Err(e) => (req, Err(e)),
            },
            ClientMsg::AttachPanes { req, panes } => {
                // A pane killed since the client listed is left out, not the tab.
                let found: Vec<_> = panes
                    .iter()
                    .filter_map(|&(id, size)| registry.get(id).ok().map(|s| (s, size)))
                    .collect();
                if found.is_empty() && !panes.is_empty() {
                    reply(
                        &out,
                        req,
                        Err(anyhow::anyhow!("none of these sessions exist")),
                    )
                    .await;
                    continue;
                }
                let (kept, ended): (Vec<_>, Vec<_>) = attachments
                    .drain(..)
                    .partition(|a| found.iter().any(|(s, _)| s.id == a.session.id));
                for a in ended {
                    a.end().await;
                }
                attachments = kept;
                let mut new = Vec::new();
                for (s, size) in found {
                    s.resize(size);
                    if !attachments.iter().any(|a| a.session.id == s.id) {
                        s.attach();
                        new.push(s);
                    }
                }
                // Snapshots follow the reply, as for `Attach`.
                reply(&out, req, Ok(Reply::Done)).await;
                for s in new {
                    let task = tokio::spawn(forward(s.clone(), out.clone()));
                    attachments.push(Attachment { session: s, task });
                }
                continue;
            }
        };
        let result = result.map(|r| registry.hide_drafts(r, peer));
        reply(&out, req, result).await;
    };
    for a in attachments {
        a.end().await;
    }
    for id in owned_hidden {
        if let Some(s) = registry.sessions.locked().remove(&id) {
            s.kill();
        }
    }
    if let Some(task) = queue_watch {
        task.abort();
    }
    if let Some(task) = notice_watch {
        task.abort();
    }
    if notice_viewer {
        registry.notice_viewers.fetch_sub(1, Ordering::Relaxed);
    }
    registry.clients.locked().remove(&conn);
    registry.local_clients.locked().remove(&conn);
    writer.abort();
    ended
}

/// `layouts` without the sessions `keep` lacks, and without trees left with one pane.
fn split_only(layouts: Vec<Pane>, keep: &HashSet<SessionId>) -> Vec<Pane> {
    layouts
        .into_iter()
        .filter_map(|p| p.retain(&|id| keep.contains(&id)))
        .filter(|p| matches!(p, Pane::Split { .. }))
        .collect()
}

async fn reply(out: &Out, req: ReqId, result: Result<Reply>) {
    let msg = match result {
        Ok(reply) => ServerMsg::Ok { req, reply },
        Err(e) => ServerMsg::Err {
            req,
            message: format!("{e:#}"),
        },
    };
    let _ = out.send(Arc::new(msg)).await;
}

/// Starts `spec` with `start`, in the git worktree it asks for (DESIGN §4.3), made
/// first and taken away again if the session fails to start.
async fn in_worktree(
    mut spec: valkyrie_proto::SpawnSpec,
    start: impl FnOnce(valkyrie_proto::SpawnSpec) -> Result<Reply>,
) -> Result<Reply> {
    let Some(branch) = spec.worktree.take() else {
        return start(spec);
    };
    let dir = spec
        .cwd
        .clone()
        .context("a worktree needs the folder of its repository")?;
    let name = spec.name.clone();
    // `git worktree add` checks out the whole tree: off the connection's thread.
    let made =
        tokio::task::spawn_blocking(move || worktree::create(&dir, &branch, name.as_deref()))
            .await??;
    tracing::info!(cwd = %made.start.display(), "made a worktree");
    spec.cwd = Some(made.start.clone());
    let reply = start(spec);
    if reply.is_err() {
        tokio::task::spawn_blocking(move || made.undo());
    }
    reply
}

/// A chat waits on the user only with a question or a permission prompt.
fn chat_waits(status: &valkyrie_proto::AgentStatus) -> bool {
    matches!(
        status.state,
        valkyrie_proto::AgentState::NeedsInput | valkyrie_proto::AgentState::Blocked
    )
}

fn spawn(registry: &Registry, spec: valkyrie_proto::SpawnSpec) -> Result<Reply> {
    spawn_with(registry, spec, None)
}

/// Starts `spec` as a new pane on `side` of `at`, in `at`'s tab, right after it in
/// the tab order so the tab's panes stay together.
/// Marks a session a connection just started as its agent's doing, if it is one,
/// and names that agent's session (backlog #668).
fn mark_driven(
    registry: &Registry,
    result: &Result<Reply>,
    driver: &mut Option<Option<String>>,
    peer: Option<context::Peer>,
) {
    if let Ok(Reply::Session { info }) = result
        && let Some(agent) = driver.get_or_insert_with(|| registry.caller(peer).agent)
        && let Ok(s) = registry.get(info.id)
    {
        s.driven_by(agent);
        if let Some(by) = registry.caller(peer).session {
            s.set_started_by(by.id);
        }
    }
}

fn split(
    registry: &Registry,
    at: SessionId,
    side: Side,
    spec: valkyrie_proto::SpawnSpec,
) -> Result<Reply> {
    anyhow::ensure!(
        registry.listed().iter().any(|s| s.id == at),
        "no session {at}"
    );
    let reply = spawn(registry, spec)?;
    let Reply::Session { info } = &reply else {
        return Ok(reply);
    };
    {
        let mut layouts = registry.layouts.locked();
        if !layouts.iter_mut().any(|p| p.split(at, info.id, side)) {
            let mut pane = Pane::leaf(at);
            pane.split(at, info.id, side);
            layouts.push(pane);
        }
    }
    let mut tabs = registry.tabs();
    if let Some(tab) = tabs.iter_mut().find(|t| t.iter().any(|s| s.id == at)) {
        // `tabs` orders panes by rank, and the new session's is the highest.
        let new = tab.iter().position(|s| s.id == info.id);
        let after = tab.iter().position(|s| s.id == at);
        if let (Some(new), Some(after)) = (new, after) {
            let s = tab.remove(new);
            tab.insert(after + 1, s);
        }
    }
    registry.set_order(&tabs);
    Ok(reply)
}

/// `spawn`, starting the session off with the agent conversation it resumes (set
/// before it is listed, so its own first hook is never overwritten).
fn spawn_with(
    registry: &Registry,
    spec: valkyrie_proto::SpawnSpec,
    conversation: Option<String>,
) -> Result<Reply> {
    let mut spec = spec;
    // An unattended run's report goes where its job says, else by its folder,
    // decided here on the owning daemon (backlog #526). Reads the disk.
    if let Some(run) = spec.unattended.as_mut() {
        let folder = spec.cwd.clone().unwrap_or_else(valkyrie_proto::home_dir);
        run.place = registry.place_for(run.reports, &folder);
    }
    let _gate = registry
        .gate
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    anyhow::ensure!(
        !registry.frozen.load(Ordering::SeqCst),
        "the daemon is upgrading; try again in a moment"
    );
    let id = registry.next_id.fetch_add(1, Ordering::Relaxed);
    let agent = foreground::agent_of(&spec.command).is_some();
    let starting = registry.starting.begin(id);
    let session = Session::spawn(id, spec, &registry.host)?;
    if conversation.is_some() {
        session.set_conversation(conversation);
    }
    let info = session.info();
    registry.sessions.locked().insert(id, session);
    drop(starting);
    if agent {
        registry.memory_taken(id);
    }
    registry.host.changed.notify_one();
    tracing::info!(session = id, command = ?info.command, "spawned");
    Ok(Reply::Session {
        info: Box::new(info),
    })
}

/// Pushes the queue to one connection: the current one, then every change, and the
/// decisions waiting on review likewise. Only the latest of each matters, so a slow
/// client simply skips intermediate ones.
///
/// `agent` is set when an agent is watching, to its session: it reads no proposal's
/// text, and no draft intent but its own (ADR-0007).
async fn forward_queue(registry: Arc<Registry>, agent: Option<Option<SessionId>>, out: Out) {
    let boot = registry.boot;
    let mut rx = registry.queue.subscribe();
    let mut proposals = registry.proposals.subscribe();
    let mut backlog = registry.items.subscribe();
    let mut launches = registry.launches.subscribe();
    let mut quota = registry.quota.subscribe();
    let mut plans = registry.plans.subscribe();
    let mut disk = registry.disk.subscribe();
    let mut doctor = registry.doctor.shown.subscribe();
    let mut memory = registry.low_memory.subscribe();
    let mut reports = registry.host.reports.subscribe();
    let mut jobs = registry.jobs.subscribe();
    drop(registry);
    let send = async |msg| out.send(Arc::new(msg)).await.is_ok();
    let held = |mut items: Vec<valkyrie_proto::Decision>| {
        if agent.is_some() {
            items.iter_mut().for_each(context::withhold);
        }
        items
    };
    let queued = |rx: &mut watch::Receiver<Queue>| {
        let (items, moves, replies) = (**rx.borrow_and_update()).clone();
        ServerMsg::Queue {
            items,
            moves,
            replies,
        }
    };
    if !send(queued(&mut rx)).await {
        return;
    }
    let items = held((**proposals.borrow_and_update()).clone());
    if !send(ServerMsg::Proposals { items }).await {
        return;
    }
    // Items and launch offers go together: an offer names its item.
    let both = |backlog: &mut watch::Receiver<backlog::Items>,
                launches: &mut watch::Receiver<dispatch::Launches>| {
        let mut items = (**backlog.borrow_and_update()).clone();
        if let Some(reader) = agent {
            for i in &mut items {
                valkyrie_context::intent::withhold(i, reader, boot);
            }
        }
        ServerMsg::Items {
            items,
            launches: (**launches.borrow_and_update()).clone(),
        }
    };
    if !send(both(&mut backlog, &mut launches)).await {
        return;
    }
    let reading = |quota: &mut watch::Receiver<quota::Held>,
                   plans: &mut watch::Receiver<quota::Plans>| ServerMsg::Quota {
        quota: quota.borrow_and_update().as_deref().cloned(),
        plans: quota::listed(&plans.borrow_and_update()),
    };
    if !send(reading(&mut quota, &mut plans)).await {
        return;
    }
    let disks = |disk: &mut watch::Receiver<disk::Held>| ServerMsg::Disk {
        low: (**disk.borrow_and_update()).clone(),
    };
    if !send(disks(&mut disk)).await {
        return;
    }
    let found = |doctor: &mut watch::Receiver<doctor::Held>| ServerMsg::Doctor {
        findings: (**doctor.borrow_and_update()).clone(),
    };
    if !send(found(&mut doctor)).await {
        return;
    }
    let short = |memory: &mut watch::Receiver<memory::Held>| ServerMsg::Memory {
        low: memory.borrow_and_update().as_deref().cloned(),
    };
    if !send(short(&mut memory)).await {
        return;
    }
    let filed = |reports: &mut watch::Receiver<reports::Held>| ServerMsg::Reports {
        items: (**reports.borrow_and_update()).clone(),
    };
    if !send(filed(&mut reports)).await {
        return;
    }
    let scheduled = |jobs: &mut watch::Receiver<jobs::Held>| {
        let (jobs, proposals) = (**jobs.borrow_and_update()).clone();
        ServerMsg::Jobs { jobs, proposals }
    };
    if !send(scheduled(&mut jobs)).await {
        return;
    }
    loop {
        let msg = tokio::select! {
            changed = rx.changed() => match changed {
                Ok(()) => queued(&mut rx),
                Err(_) => return,
            },
            changed = proposals.changed() => match changed {
                Ok(()) => ServerMsg::Proposals { items: held((**proposals.borrow_and_update()).clone()) },
                Err(_) => return,
            },
            changed = backlog.changed() => match changed {
                Ok(()) => both(&mut backlog, &mut launches),
                Err(_) => return,
            },
            changed = launches.changed() => match changed {
                Ok(()) => both(&mut backlog, &mut launches),
                Err(_) => return,
            },
            changed = quota.changed() => match changed {
                Ok(()) => reading(&mut quota, &mut plans),
                Err(_) => return,
            },
            changed = plans.changed() => match changed {
                Ok(()) => reading(&mut quota, &mut plans),
                Err(_) => return,
            },
            changed = memory.changed() => match changed {
                Ok(()) => short(&mut memory),
                Err(_) => return,
            },
            changed = disk.changed() => match changed {
                Ok(()) => disks(&mut disk),
                Err(_) => return,
            },
            changed = doctor.changed() => match changed {
                Ok(()) => found(&mut doctor),
                Err(_) => return,
            },
            changed = reports.changed() => match changed {
                Ok(()) => filed(&mut reports),
                Err(_) => return,
            },
            changed = jobs.changed() => match changed {
                Ok(()) => scheduled(&mut jobs),
                Err(_) => return,
            },
        };
        if !send(msg).await {
            return;
        }
    }
}

/// The longest toast `valk notify` raises, in characters.
const NOTICE_MAX: usize = 200;

impl Registry {
    /// Whether a client may type `data` into `to`, noted either way: the supervisor
    /// session (`from`) only where it may, a reviewer only in its own tab (it answers
    /// with its verdict), and an agent (`by`) never at a merge
    /// guard's confirm, which is the user's to answer (ADR-0015 §1), nor into a
    /// piece the user keeps (`keep_out`).
    fn let_type(
        &self,
        to: &Session,
        from: Option<&Session>,
        by: Option<&str>,
        data: &[u8],
    ) -> Result<()> {
        if by.is_some() {
            self.keep_out(from.map(|f| f.id), to.id)?;
        }
        let from = from.filter(|f| f.id != to.id);
        if let Some(reviewer) = from.filter(|f| self.is_reviewer(f.id)) {
            anyhow::ensure!(
                self.same_tab(reviewer.id, to.id),
                "a reviewer can't type into other sessions: answer with `valk verdict`"
            );
        }
        let from = from.filter(|f| f.is_supervisor());
        if let Some(from) = from
            && let Err(why) = self.overseer_may_type(from, to)
        {
            to.log_refused_supervisor(&why);
            anyhow::bail!("the orchestrator can't type there: {why}");
        }
        if from.is_some() {
            self.log_overseer_input(to, data);
        }
        if let Some(agent) = by {
            if to.at_guard_confirm() {
                to.log_refused_input(agent);
                anyhow::bail!("it's at a merge confirm, which is the user's to answer");
            }
            to.driven_by(agent);
        } else if !session::focus_report(data) {
            self.you_typed();
        }
        Ok(())
    }

    /// `ClientMsg::Type`: `ClientMsg::Input`, with an answer.
    fn type_keys(
        &self,
        id: SessionId,
        data: Vec<u8>,
        from: Option<&Session>,
        by: Option<&str>,
    ) -> Result<Reply> {
        let to = self.get(id)?;
        anyhow::ensure!(!to.exited(), "session {id} has exited");
        self.type_into(&to, data, from, by)?;
        Ok(Reply::Done)
    }

    /// Types `data` into `to`, for `Input` and `Type` alike, where `let_type` lets
    /// it. The user's Enter always goes; an agent's may wait for memory.
    fn type_into(
        &self,
        to: &Session,
        data: Vec<u8>,
        from: Option<&Session>,
        by: Option<&str>,
    ) -> Result<()> {
        self.let_type(to, from, by, &data)?;
        let held = match by {
            Some(by) => self.hold_keys(to.id, by, &data),
            None => {
                if data.contains(&b'\r') && self.wakes(to.id) {
                    self.memory_taken(to.id);
                }
                false
            }
        };
        if !held {
            to.typed(data, by);
        }
        Ok(())
    }

    /// `ClientMsg::Prompt`: refused while the agent waits on the user, whose
    /// question or dialog it would answer.
    fn type_prompt(
        &self,
        id: SessionId,
        text: &str,
        from: Option<&Session>,
        by: Option<&str>,
    ) -> Result<session::Typed> {
        let to = self.get(id)?;
        anyhow::ensure!(!to.exited(), "session {id} has exited");
        anyhow::ensure!(
            to.info().status.state != valkyrie_proto::AgentState::NeedsInput,
            "session {id} needs input: it needs a human first"
        );
        self.let_type(&to, from, by, text.as_bytes())?;
        if self.wakes(id) {
            match by {
                Some(_) => self.memory_wake(id, &to.info().name)?,
                None => self.memory_taken(id),
            }
        }
        Ok(to.prompt_from(text, by))
    }

    /// Marks a report read (backlog #450), and its session's state seen while
    /// it's still there: reading the report is looking at the run.
    fn read_report(&self, id: u64) -> Result<Reply> {
        let (session, started) = self.host.reports.read(id)?;
        if let Ok(s) = self.get(session) {
            let info = s.info();
            if info.created_unix == started {
                s.mark_seen(info.status.seq);
            }
        }
        Ok(Reply::Done)
    }

    /// Raises a toast on every watching client. Control characters become spaces,
    /// since the text reaches terminals and desktop notifications.
    fn notify(&self, text: &str, sound: Option<valkyrie_proto::NoticeSound>) -> Result<Reply> {
        self.raise(text, sound, false)
    }

    /// `notify`, saying whether it's the daemon's own low-disk toast.
    fn raise(
        &self,
        text: &str,
        sound: Option<valkyrie_proto::NoticeSound>,
        disk: bool,
    ) -> Result<Reply> {
        let text: String = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(NOTICE_MAX)
            .collect();
        let text = text.trim();
        anyhow::ensure!(!text.is_empty(), "nothing to notify");
        let msg = Arc::new(ServerMsg::Notice {
            text: text.to_owned(),
            sound,
            disk,
        });
        // No receivers is an error to `send`; relays get it either way, but only the
        // ones that show it to someone count.
        let _ = self.notices.send(msg);
        let watchers = self.notice_viewers.load(Ordering::Relaxed);
        Ok(Reply::Notified { watchers })
    }
}

/// Pushes each toast to one connection. A client too slow to take them misses some.
async fn forward_notices(mut rx: broadcast::Receiver<Arc<ServerMsg>>, out: Out) {
    loop {
        match rx.recv().await {
            Ok(msg) => {
                if out.send(msg).await.is_err() {
                    return;
                }
            }
            Err(RecvError::Lagged(_)) => continue,
            Err(RecvError::Closed) => return,
        }
    }
}

/// Streams one session to one connection: a snapshot (plus `Exited` if already
/// over), then diffs. Falling behind, on the broadcast or on this connection's own
/// queue, restarts from a fresh snapshot.
async fn forward(session: Arc<Session>, out: Out) {
    'resync: loop {
        let (mut feed, snapshot, exited, graphics) = session.subscribe();
        // Waiting for room here is what makes the dropped diffs safe to skip. The
        // images follow the screen whose placeholder cells show them.
        for msg in std::iter::once(snapshot).chain(exited).chain(graphics) {
            if out.send(Arc::new(msg)).await.is_err() {
                return;
            }
        }
        loop {
            let msg = match feed.recv().await {
                Ok(msg) => msg,
                Err(RecvError::Lagged(_)) => continue 'resync,
                Err(RecvError::Closed) => return,
            };
            match out.try_send(msg) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(_)) => continue 'resync,
                Err(mpsc::error::TrySendError::Closed(_)) => return,
            }
        }
    }
}

#[cfg(all(test, unix))]
mod requests_tests;

#[cfg(all(test, unix))]
mod claim_tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("valkyrie-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A handoff file naming `claim` as the handed claim fd, as `exec_successor`
    /// writes it.
    fn handoff(dir: &Path, claim: RawFd) -> std::fs::File {
        let path = dir.join("handoff.json");
        std::fs::write(&path, format!(r#"{{"version":1,"claim":{claim}}}"#)).unwrap();
        std::fs::File::open(path).unwrap()
    }

    fn cloexec(fd: RawFd) -> bool {
        // SAFETY: plain fcntl on an fd this test owns.
        unsafe { libc::fcntl(fd, libc::F_GETFD) & libc::FD_CLOEXEC != 0 }
    }

    /// Backlog #509: the new image takes the claim fd it inherited, with the lock
    /// still held, and makes it close-on-exec again so what it spawns doesn't hold it.
    #[test]
    fn an_upgrade_takes_the_handed_claim_and_closes_it_on_exec() {
        let dir = scratch("handed-claim");
        let (state, socket) = (dir.join("state"), dir.join("run/o.sock"));
        let old = claim(&state, &socket).unwrap();
        let fd = old.file.as_raw_fd();
        // What the exec leaves: the fd open, inheritable, and nobody's value.
        set_cloexec(fd, false);
        std::mem::forget(old);
        let memfd = handoff(&dir, fd);
        let new = resume_claim(memfd.as_raw_fd(), &state, &socket).expect("the handed claim");
        assert_eq!(new.file.as_raw_fd(), fd);
        assert!(cloexec(fd), "the handed claim stays inheritable");
        assert_eq!(
            valkyrie_proto::claimed_socket(&state),
            Some(std::path::absolute(&socket).unwrap())
        );
        drop(new);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A handoff fd that isn't the claim file is left open, and the image claims anew.
    #[test]
    fn a_handed_fd_that_is_not_the_claim_is_left_alone() {
        let dir = scratch("handed-other");
        let (state, socket) = (dir.join("state"), dir.join("run/o.sock"));
        let other = std::fs::File::create(dir.join("other")).unwrap();
        let memfd = handoff(&dir, other.as_raw_fd());
        let claim = resume_claim(memfd.as_raw_fd(), &state, &socket).expect("a fresh claim");
        assert_ne!(claim.file.as_raw_fd(), other.as_raw_fd());
        // SAFETY: plain fcntl; -1 would mean the fd was closed.
        assert_ne!(unsafe { libc::fcntl(other.as_raw_fd(), libc::F_GETFD) }, -1);
        drop(claim);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod restart_tests {
    /// Backlog #715: a Windows upgrade starts the next daemon as this one was.
    #[test]
    fn a_restarted_daemon_keeps_its_flags() {
        let addr = "127.0.0.1:8841".parse().unwrap();
        assert!(super::flags(false, None).is_empty());
        assert_eq!(super::flags(true, None), ["--dev"]);
        assert_eq!(
            super::flags(true, Some(addr)),
            ["--dev", "--web", "127.0.0.1:8841"]
        );
    }
}
