//! `valk doctor` (backlog #373): what's wrong with the install itself. Old
//! builds still running, leftover sockets and daemons, worktrees nobody owns
//! and disk quietly filling each showed up only once something broke. Every
//! hour the daemon looks, and pushes what it finds to queue watchers as `Doctor`
//! for one quiet row on Home; `valk doctor` asks for the same at once.
//!
//! The sweep (`sweep.rs`), the recordings' expiry and the low-disk row already
//! clean up or warn, so this says only what they leave behind.
//!
//! `--fix` does what loses nothing: it runs the worktree sweep now, by its own
//! rules, repoints Claude Code's hooks, and deletes sockets nothing answers. The
//! rest is said with the command for it. It never stops a daemon: one that looks
//! stray may be another agent's test run, or hold live sessions.
//!
//! The checks that need no running daemon are plain functions (`machine`), for
//! `valk doctor` to run itself when none answers.

use crate::Registry;
use crate::context::Peer;
use crate::foreground;
use crate::lock::Locked;
use crate::sweep::{self, Seen, Verdict};
use crate::worktree::{self, Linked};
use anyhow::Result;
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::watch;
use valkyrie_proto::disk::bytes;
use valkyrie_proto::{Finding, Item, ItemStatus, Reply};

/// Between looks: each runs `git status` in every worktree and sizes every
/// `target/`.
const EVERY: Duration = Duration::from_secs(60 * 60);
/// Before the first, for the TUI and the web server to follow an upgrade. Debug
/// builds take `VALK_DOCTOR_FIRST_MS`, for trying it out.
const FIRST: Duration = Duration::from_secs(5 * 60);
/// A new build waits for agents to finish; past this it's worth a look.
const UPDATE_WAITS: Duration = Duration::from_secs(24 * 60 * 60);
/// A daemon or a socket younger than this may be a test's, or starting.
const YOUNG: Duration = Duration::from_secs(60 * 60);
/// Recordings expire after 30 days; more than this by then is a lot.
const RECORDINGS_MAX: u64 = 5_000_000_000;
/// Every repository's `target/` folders together.
const BUILDS_MAX: u64 = 50_000_000_000;

/// What Home shows: the problems the user hasn't hidden.
pub(crate) type Held = Arc<Vec<Finding>>;

/// What the binary checks that this crate can't reach (the agents' hooks and
/// whether the web server answers): with `fix`, puts right what it can first and
/// says what. Given the `valk` that should be in use.
pub type Outside = fn(fix: bool, exe: &Path) -> (Vec<Finding>, Vec<String>);

static OUTSIDE: OnceLock<Outside> = OnceLock::new();

/// Sets the binary's own checks.
pub fn outside(f: Outside) {
    let _ = OUTSIDE.set(f);
}

/// The daemon's side of it: what was found last, and what the user hid.
pub(crate) struct Doctor {
    pub shown: watch::Sender<Held>,
    file: PathBuf,
    state: Mutex<State>,
    /// One look at a time: two `--fix`es would race for the same worktrees.
    looking: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct State {
    problems: Vec<Finding>,
    /// The `Finding::ids` the user hid.
    hidden: BTreeSet<String>,
    /// `hidden` as the file has it.
    saved: BTreeSet<String>,
    /// When another build was first seen where this daemon's was.
    update_seen: Option<Instant>,
}

impl State {
    /// The problems with something in them that isn't hidden. What's gone is no
    /// longer hidden either, so it shows again if it comes back.
    fn shown(&mut self) -> Vec<Finding> {
        let there: HashSet<&String> = self.problems.iter().flat_map(|f| &f.ids).collect();
        self.hidden.retain(|id| there.contains(id));
        let seen = |f: &&Finding| f.ids.iter().any(|id| !self.hidden.contains(id));
        self.problems.iter().filter(seen).cloned().collect()
    }
}

impl Doctor {
    /// With what the user hid, as `file` keeps it.
    pub fn load(file: PathBuf) -> Doctor {
        let hidden: BTreeSet<String> = std::fs::read_to_string(&file)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Doctor {
            shown: watch::Sender::new(Held::default()),
            file,
            state: Mutex::new(State {
                saved: hidden.clone(),
                hidden,
                ..State::default()
            }),
            looking: tokio::sync::Mutex::default(),
        }
    }

    /// Keeps the problems among `findings` and pushes those to show.
    fn found(&self, findings: &[Finding]) {
        let mut state = self.state.locked();
        state.problems = findings.iter().filter(|f| f.problem).cloned().collect();
        self.push(&mut state);
    }

    /// Hides every problem there is now.
    fn hide(&self) {
        let mut state = self.state.locked();
        state.hidden = state.problems.iter().flat_map(|f| f.ids.clone()).collect();
        self.push(&mut state);
    }

    fn push(&self, state: &mut State) {
        let now = state.shown();
        if state.hidden != state.saved {
            let text = serde_json::to_string(&state.hidden).unwrap_or_default();
            match std::fs::write(&self.file, text) {
                Ok(()) => state.saved = state.hidden.clone(),
                Err(e) => tracing::warn!("couldn't write {}: {e}", self.file.display()),
            }
        }
        self.shown.send_if_modified(|held| {
            let changed = **held != now;
            if changed {
                *held = Arc::new(now);
            }
            changed
        });
    }
}

fn first() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("VALK_DOCTOR_FIRST_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
    {
        return Duration::from_millis(ms);
    }
    FIRST
}

/// Looks every `EVERY`, from `FIRST` after the daemon starts.
pub(crate) async fn run(registry: Arc<Registry>) {
    tokio::time::sleep(first()).await;
    let mut interval = tokio::time::interval(EVERY);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        let found = registry.look(false).await;
        for f in found.0.iter().filter(|f| f.problem) {
            tracing::info!("doctor: {}", f.title);
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `1 dead socket`, `2 dead sockets`.
fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// `3 hours`, `16 days`.
fn span(d: Duration) -> String {
    let hours = d.as_secs() / 3600;
    if hours < 48 {
        count(hours as usize, "hour")
    } else {
        count((hours / 24) as usize, "day")
    }
}

impl Registry {
    /// `ClientMsg::Doctor`. Anyone may look; `fix` deletes things, so it's the
    /// user's, as pruning worktrees is.
    pub(crate) async fn examine(&self, fix: bool, peer: Option<Peer>) -> Result<Reply> {
        if fix {
            self.vouch(peer, "fixing the install")?;
        }
        let (findings, fixed) = self.look(fix).await;
        Ok(Reply::Doctor { findings, fixed })
    }

    pub(crate) fn hide_findings(&self, peer: Option<Peer>) -> Result<Reply> {
        self.vouch(peer, "hiding what `valk doctor` found")?;
        self.doctor.hide();
        Ok(Reply::Done)
    }

    /// Runs every check, after putting right what's safe to with `fix`; what it
    /// found, and what it fixed.
    async fn look(&self, fix: bool) -> (Vec<Finding>, Vec<String>) {
        let _one = self.doctor.looking.lock().await;
        let mut fixed = match fix {
            true => self.sweep_worktrees(now_secs()).await,
            false => Vec::new(),
        };
        let mut findings = self.old_builds();
        findings.extend(self.worktrees_and_builds().await);
        let state_dir = self.state_dir.clone();
        let socket = self.host.socket.clone();
        let exe = self.host.hook_exe.clone();
        let rest = tokio::task::spawn_blocking(move || {
            let mut fixed = match fix {
                true => delete_dead_sockets(&state_dir, &socket),
                false => Vec::new(),
            };
            let mut found = machine(&state_dir, &socket, false);
            if let Some(outside) = OUTSIDE.get() {
                let (more, did) = outside(fix, &exe);
                found.extend(more);
                fixed.extend(did);
            }
            (found, fixed)
        })
        .await;
        if let Ok((found, did)) = rest {
            findings.extend(found);
            fixed.extend(did);
        }
        for line in &fixed {
            tracing::info!("doctor: {line}");
        }
        self.doctor.found(&findings);
        (findings, fixed)
    }

    /// Whether the daemon, the TUIs and the web server run the `valk` on disk.
    fn old_builds(&self) -> Vec<Finding> {
        let exe = &self.host.hook_exe;
        let mut findings = Vec::new();
        if let Some(ours) = valkyrie_proto::binary_id() {
            let on_disk = file_id(exe);
            let mut state = self.doctor.state.locked();
            let waited = match on_disk {
                Some(id) if id != ours => {
                    state.update_seen.get_or_insert_with(Instant::now).elapsed()
                }
                _ => {
                    state.update_seen = None;
                    Duration::ZERO
                }
            };
            findings.extend(update(exe, ours, on_disk, waited, crate::follow::on()));
        }
        let local = self.local_clients.locked().clone();
        let theirs = valkyrie_proto::binary_id();
        let old: Vec<(String, u32)> = self
            .clients
            .locked()
            .iter()
            .filter(|(conn, c)| {
                local.contains(conn)
                    && (c.protocol != valkyrie_proto::PROTOCOL
                        || (c.binary.is_some() && theirs.is_some() && c.binary != theirs))
            })
            .map(|(_, c)| (c.kind.clone(), c.pid))
            .collect();
        findings.extend(old_clients(old));
        findings
    }

    /// Worktrees nobody owns, and what every `target/` adds up to.
    async fn worktrees_and_builds(&self) -> Vec<Finding> {
        let now = now_secs();
        let repos = self.known_repos();
        let surveyed = tokio::task::spawn_blocking(move || {
            let (mut linked, mut builds) = (Vec::new(), Vec::new());
            for repo in repos {
                let trees = worktree::survey(&repo, true).map_or(Vec::new(), |s| s.linked);
                for path in std::iter::once(&repo).chain(trees.iter().map(|w| &w.path)) {
                    if let Some(target) = crate::trim::cargo_target(path) {
                        builds.push((used(&target), target));
                    }
                }
                linked.extend(trees);
            }
            (linked, builds)
        })
        .await;
        let Ok((linked, builds)) = surveyed else {
            return Vec::new();
        };
        let items = self.backlog.locked().load();
        let sessions = self.seen(now);
        let left: Vec<(PathBuf, String)> = linked
            .iter()
            .filter_map(|wt| {
                let mine: Vec<&Item> = items
                    .iter()
                    .filter(|i| {
                        i.checkout.as_deref().is_some_and(|c| {
                            valkyrie_proto::canonical(c).is_ok_and(|c| c == wt.path)
                        })
                    })
                    .collect();
                let why = left_behind(wt, &mine, &sessions, sweep::on(), now)?;
                Some((wt.path.clone(), why))
            })
            .collect();
        old_worktrees(left)
            .into_iter()
            .chain(big_builds(builds))
            .collect()
    }
}

fn update(
    exe: &Path,
    ours: (u64, u64),
    on_disk: Option<(u64, u64)>,
    waited: Duration,
    follows: bool,
) -> Option<Finding> {
    let shown = exe.display();
    match on_disk {
        Some(id) if id == ours => None,
        Some(_) => {
            let old = waited >= UPDATE_WAITS;
            Some(Finding {
                title: match old {
                    true => format!("an update has waited {}", span(waited)),
                    false => "an update is waiting".into(),
                },
                lines: vec![format!("the daemon runs an older build than {shown}")],
                todo: Some(match follows {
                    true => "it switches by itself once no agent is mid-turn; \
                             `valk upgrade --local` switches now"
                        .into(),
                    false => "`valk upgrade --local` switches it".into(),
                }),
                problem: old,
                ids: vec!["update".into()],
                ..Finding::default()
            })
        }
        None => Some(Finding {
            title: "the daemon's valk is gone".into(),
            lines: vec![format!("nothing at {shown}, which the agents' hooks run")],
            todo: Some("install valk again, then run `valk upgrade --local`".into()),
            problem: true,
            ids: vec!["gone".into()],
            ..Finding::default()
        }),
    }
}

/// The clients on this machine that run another build than the daemon, by kind
/// and pid.
fn old_clients(mut old: Vec<(String, u32)>) -> Option<Finding> {
    if old.is_empty() {
        return None;
    }
    old.sort();
    let (web, tuis): (Vec<_>, Vec<_>) = old.iter().partition(|(kind, _)| kind == "web");
    let title = match (web.is_empty(), tuis.len()) {
        (false, 0) => "web runs an older build".to_owned(),
        (true, n) => format!(
            "{} run{} an older build",
            count(n, "TUI"),
            if n == 1 { "s" } else { "" }
        ),
        (false, n) => format!("web and {} run an older build", count(n, "TUI")),
    };
    let mut todo = Vec::new();
    if !tuis.is_empty() {
        todo.push("close the TUI and run `valk` again");
    }
    if !web.is_empty() {
        todo.push("`valk web server off`, then `valk web server on`");
    }
    Some(Finding {
        title,
        lines: old
            .iter()
            .map(|(kind, pid)| match kind.as_str() {
                "web" => format!("the web server, pid {pid}"),
                _ => format!("a TUI, pid {pid}"),
            })
            .collect(),
        todo: Some(todo.join("; ")),
        problem: true,
        ids: old
            .iter()
            .map(|(kind, pid)| format!("{kind}:{pid}"))
            .collect(),
        ..Finding::default()
    })
}

/// Why `wt` is left lying around, if it is: no session in it, no open item on
/// it, and nothing moved there for the sweep's two weeks. One the sweep takes by
/// itself (`sweeps`) isn't news.
fn left_behind(
    wt: &Linked,
    items: &[&Item],
    sessions: &[Seen],
    sweeps: bool,
    now: u64,
) -> Option<String> {
    let held = items
        .iter()
        .any(|i| matches!(i.status, ItemStatus::Open | ItemStatus::Proposed));
    let used = sessions
        .iter()
        .any(|s| s.cwd.starts_with(&wt.path) || s.started_in.starts_with(&wt.path));
    // One the user locked stays on purpose.
    if held || used || wt.missing || wt.locked {
        return None;
    }
    let idle = now.saturating_sub(wt.moved?);
    if idle < sweep::STALE_SECS {
        return None;
    }
    let why = match sweep::judge(wt, items, sessions, now) {
        Verdict::Go { .. } if sweeps => return None,
        Verdict::Go { why, .. } => format!("{why}, and worktree_sweep is off"),
        // Two weeks old and still not done: `finished` wants it all on `origin`.
        Verdict::Keep(why) if why == "not done" => "has commits that aren't pushed".into(),
        Verdict::Keep(why) => why,
    };
    Some(format!(
        "{why}, untouched for {}",
        span(Duration::from_secs(idle))
    ))
}

fn old_worktrees(left: Vec<(PathBuf, String)>) -> Option<Finding> {
    (!left.is_empty()).then(|| Finding {
        title: count(left.len(), "old worktree"),
        lines: left
            .iter()
            .map(|(path, why)| format!("{}: {why}", path.display()))
            .collect(),
        todo: Some("look in each, then `git worktree remove <path>`".into()),
        problem: true,
        fixable: left
            .iter()
            .any(|(_, why)| why.contains("worktree_sweep is off")),
        ids: left
            .iter()
            .map(|(path, _)| format!("worktree:{}", path.display()))
            .collect(),
    })
}

/// The build folders, each with its size, when together they're past
/// `BUILDS_MAX`: the biggest few.
fn big_builds(mut builds: Vec<(u64, PathBuf)>) -> Option<Finding> {
    let total: u64 = builds.iter().map(|(n, _)| n).sum();
    if total <= BUILDS_MAX {
        return None;
    }
    builds.sort_by(|a, b| b.cmp(a));
    let mut lines: Vec<String> = builds
        .iter()
        .take(5)
        .map(|(n, path)| format!("{}: {}", path.display(), bytes(*n)))
        .collect();
    if builds.len() > 5 {
        lines.push(format!("and {} more", builds.len() - 5));
    }
    Some(Finding {
        title: format!("build folders use {}", bytes(total)),
        lines,
        todo: Some("`cargo clean` in the ones you're not building in".into()),
        problem: true,
        ids: vec!["builds".into()],
        ..Finding::default()
    })
}

/// The checks that need no running daemon, for the daemon on `socket` with its
/// state in `state_dir`. `answers`: asked from outside of a daemon that serves
/// there, which is then no stray; the daemon itself knows its own process.
pub fn machine(state_dir: &Path, socket: &Path, answers: bool) -> Vec<Finding> {
    let mut others = daemons();
    others.retain(|r| !(answers && r.serves(socket, state_dir)));
    [
        long_socket(socket),
        dead_sockets(&dead(state_dir, socket)),
        strays(others, state_dir),
        big_recordings(used(&state_dir.join("sessions"))),
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(unix)]
fn long_socket(socket: &Path) -> Option<Finding> {
    let max = valkyrie_proto::MAX_SOCKET_PATH;
    let len = socket.as_os_str().len();
    (len > max).then(|| Finding {
        title: "the socket path is too long".into(),
        lines: vec![format!(
            "{} is {len} bytes, and a unix socket allows {max}",
            socket.display()
        )],
        todo: Some("pick a shorter one with `VALK_SOCKET`".into()),
        problem: true,
        ids: vec!["socket-path".into()],
        ..Finding::default()
    })
}

/// Windows names its pipe after a hash of the path, so any length does.
#[cfg(not(unix))]
fn long_socket(_: &Path) -> Option<Finding> {
    None
}

/// The sockets in `state_dir` and where older versions kept theirs that nothing
/// has answered for an hour, but for `own`. None on a network home, where one may
/// belong to a daemon on another machine: it looks just as dead from here.
#[cfg(unix)]
fn dead(state_dir: &Path, own: &Path) -> Vec<PathBuf> {
    let run = state_dir.join("run");
    let mut sockets: Vec<PathBuf> = std::fs::read_dir(&run)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "sock"))
        .collect();
    // The folders older versions used belong to this state folder only when it's
    // the user's own, not a test's.
    if run.join(own.file_name().unwrap_or_default()) == own
        && state_dir == valkyrie_proto::state_dir()
    {
        sockets.extend(valkyrie_proto::legacy_socket_paths());
    }
    sockets.retain(|p| p != own && refuses(p) && !on_network(p));
    sockets.sort();
    sockets
}

#[cfg(not(unix))]
fn dead(_: &Path, _: &Path) -> Vec<PathBuf> {
    Vec::new()
}

/// Whether `path` is a socket made over an hour ago that nobody listens on.
#[cfg(unix)]
fn refuses(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    let old = std::fs::symlink_metadata(path).is_ok_and(|m| {
        m.file_type().is_socket()
            && m.modified()
                .ok()
                .and_then(|at| at.elapsed().ok())
                .is_some_and(|age| age >= YOUNG)
    });
    old && std::os::unix::net::UnixStream::connect(path)
        .is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused)
}

/// Whether `path` is on a disk other machines may share (NFS, SMB, sshfs…).
#[cfg(target_os = "linux")]
fn on_network(path: &Path) -> bool {
    const SHARED: [u32; 9] = [
        0x6969,      // NFS
        0x517b,      // SMB
        0xfe53_4d42, // SMB2
        0xff53_4d42, // CIFS
        0x6573_5546, // FUSE: sshfs and others, which it can't tell apart
        0x5346_414f, // AFS
        0x0102_1997, // 9P
        0x00c3_6400, // Ceph
        0x0bd0_0bd0, // Lustre
    ];
    statfs(path).is_none_or(|st| SHARED.contains(&(st.f_type as u32)))
}

/// Whether `path` is on a disk other machines may share.
#[cfg(target_os = "macos")]
fn on_network(path: &Path) -> bool {
    statfs(path).is_none_or(|st| st.f_flags & (libc::MNT_LOCAL as u32) == 0)
}

/// Not known here, so nothing is called dead.
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn on_network(_: &Path) -> bool {
    true
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn statfs(path: &Path) -> Option<libc::statfs> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.parent()?.as_os_str().as_bytes()).ok()?;
    // SAFETY: zeroes are a valid `statfs`.
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `st` a valid out-pointer.
    (unsafe { libc::statfs(c.as_ptr(), &mut st) } == 0).then_some(st)
}

fn dead_sockets(dead: &[PathBuf]) -> Option<Finding> {
    (!dead.is_empty()).then(|| Finding {
        title: count(dead.len(), "dead socket"),
        lines: dead.iter().map(|p| p.display().to_string()).collect(),
        fixable: true,
        problem: true,
        ids: dead
            .iter()
            .map(|p| format!("socket:{}", p.display()))
            .collect(),
        ..Finding::default()
    })
}

/// Deletes the sockets nothing answers; what it did, a line each.
pub fn delete_dead_sockets(state_dir: &Path, own: &Path) -> Vec<String> {
    dead(state_dir, own)
        .iter()
        .map(|p| match std::fs::remove_file(p) {
            Ok(()) => format!("deleted the dead socket {}", p.display()),
            Err(e) => format!("couldn't delete {}: {e}", p.display()),
        })
        .collect()
}

/// A running `valk daemon` that isn't this process.
struct Running {
    pid: i32,
    age: Duration,
    /// The socket it was told to use.
    socket: Option<PathBuf>,
    /// The state folder its environment gives it.
    state_dir: Option<PathBuf>,
    /// That one is its home's usual, not one `XDG_STATE_HOME` names.
    usual: bool,
}

impl Running {
    /// Whether it was told to serve on `socket`, or left to pick its default in
    /// `state_dir`, where that is.
    fn serves(&self, socket: &Path, state_dir: &Path) -> bool {
        match &self.socket {
            Some(s) => s == socket,
            None => {
                self.state_dir.as_deref() == Some(state_dir)
                    && socket.parent() == Some(state_dir.join("run").as_path())
            }
        }
    }

    /// Whether it's the daemon a home has for everyday use, on that home's
    /// default socket.
    fn everyday(&self) -> bool {
        let default =
            |s: &PathBuf| s.parent() == self.state_dir.as_ref().map(|d| d.join("run")).as_deref();
        self.usual && self.socket.as_ref().is_none_or(default)
    }
}

/// Every other `valk daemon` this user runs.
fn daemons() -> Vec<Running> {
    foreground::pids()
        .into_iter()
        .filter(|&pid| u32::try_from(pid) != Ok(std::process::id()) && foreground::ours(pid))
        .filter_map(|pid| {
            let said = daemon_argv(&foreground::cmdline_n(pid, 16)?)?;
            let env = foreground::environ(pid).unwrap_or_default();
            let var = |key: &str| {
                env.iter()
                    .find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            };
            Some(Running {
                usual: var("XDG_STATE_HOME").is_none(),
                pid,
                age: foreground::age(pid)?,
                socket: said.or_else(|| var("VALK_SOCKET")),
                state_dir: var("XDG_STATE_HOME")
                    .or_else(|| Some(var("HOME")?.join(".local/state")))
                    .map(|d| d.join("valkyrie")),
            })
        })
        .collect()
}

/// For the command line of a `valk daemon`, the `--socket` it names, if any.
fn daemon_argv(argv: &[String]) -> Option<Option<PathBuf>> {
    let program = Path::new(argv.first()?).file_name()?;
    if program != "valk" {
        return None;
    }
    let mut socket = None;
    let mut args = argv[1..].iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "daemon" => break,
            a => socket = Some(PathBuf::from(a.strip_prefix("--socket=")?)),
        }
    }
    // It's a global option, so it may follow the command too.
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--handoff-check" => return None,
            "--socket" => socket = args.next().map(PathBuf::from),
            a => {
                if let Some(s) = a.strip_prefix("--socket=") {
                    socket = Some(PathBuf::from(s));
                }
            }
        }
    }
    argv.iter().any(|a| a == "daemon").then_some(socket)
}

/// The daemons besides the one for `state_dir`, once they're an hour old. The
/// everyday one of another state folder is no stray: seen from a test's daemon,
/// that's the one the user works in, and this would say how to kill it.
fn strays(mut running: Vec<Running>, state_dir: &Path) -> Option<Finding> {
    running.retain(|r| {
        let elsewhere = r.state_dir.as_deref().is_some_and(|d| d != state_dir);
        r.age >= YOUNG && !(elsewhere && r.everyday())
    });
    running.sort_by_key(|r| std::cmp::Reverse(r.age));
    let pids: Vec<String> = running.iter().map(|r| r.pid.to_string()).collect();
    (!running.is_empty()).then(|| Finding {
        title: format!("{} running", count(running.len(), "other daemon")),
        lines: running
            .iter()
            .map(|r| {
                let on = match &r.socket {
                    Some(s) => s.display().to_string(),
                    None => "the default socket".into(),
                };
                format!("pid {}, up {}, on {on}", r.pid, span(r.age))
            })
            .collect(),
        todo: Some(format!(
            "`kill {}` stops {it}, and ends any sessions in {it}; check first that \
             nobody is testing with {it}",
            pids.join(" "),
            it = if pids.len() == 1 { "it" } else { "them" },
        )),
        problem: true,
        ids: running
            .iter()
            .map(|r| format!("daemon:{}", r.pid))
            .collect(),
        ..Finding::default()
    })
}

fn big_recordings(total: u64) -> Option<Finding> {
    (total > RECORDINGS_MAX).then(|| Finding {
        title: format!("recordings use {}", bytes(total)),
        lines: vec!["what each session printed, kept 30 days unless you say otherwise".into()],
        todo: Some("set `recording_days` lower in settings.toml".into()),
        problem: true,
        ids: vec!["recordings".into()],
        ..Finding::default()
    })
}

/// The file at `path` as `binary_id` names one.
#[cfg(unix)]
fn file_id(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
}

#[cfg(not(unix))]
fn file_id(_: &Path) -> Option<(u64, u64)> {
    None
}

/// The bytes the files under `dir` take, links not followed and a file cargo
/// hard-links counted once.
fn used(dir: &Path) -> u64 {
    #[cfg(unix)]
    let mut linked = HashSet::new();
    let mut total = 0;
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                dirs.push(entry.path());
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.nlink() > 1 && !linked.insert((meta.dev(), meta.ino())) {
                    continue;
                }
            }
            total += meta.len();
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(ids: &[&str]) -> Finding {
        Finding {
            title: ids.join(" "),
            problem: true,
            ids: ids.iter().map(|i| i.to_string()).collect(),
            ..Finding::default()
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vdoc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn hidden_findings_stay_hidden_until_there_is_another() {
        let dir = scratch("hide");
        let file = dir.join("doctor.json");
        let doctor = Doctor::load(file.clone());
        let shown = |d: &Doctor| {
            d.shown
                .borrow()
                .iter()
                .map(|f| f.title.clone())
                .collect::<Vec<_>>()
        };
        let note = Finding {
            title: "a note".into(),
            ..Finding::default()
        };
        // Only problems reach Home.
        doctor.found(&[finding(&["a", "b"]), note]);
        assert_eq!(shown(&doctor), ["a b"]);
        doctor.hide();
        assert!(shown(&doctor).is_empty());
        // One of them went, and a restart: still hidden.
        doctor.found(&[finding(&["b"])]);
        let doctor = Doctor::load(file);
        doctor.found(&[finding(&["b"])]);
        assert!(shown(&doctor).is_empty());
        // A new one beside it brings the row back, and so does one that left and returned.
        doctor.found(&[finding(&["b", "c"])]);
        assert_eq!(shown(&doctor), ["b c"]);
        doctor.found(&[]);
        doctor.found(&[finding(&["b"])]);
        assert_eq!(shown(&doctor), ["b"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_waiting_update_is_a_problem_after_a_day() {
        let exe = Path::new("/x/valk");
        let hour = Duration::from_secs(3600);
        assert_eq!(
            update(exe, (1, 2), Some((1, 2)), Duration::ZERO, true),
            None
        );
        let new = update(exe, (1, 2), Some((1, 3)), hour, true).unwrap();
        assert!(!new.problem && new.todo.unwrap().contains("by itself"));
        let old = update(exe, (1, 2), Some((1, 3)), 72 * hour, false).unwrap();
        assert!(
            old.problem && old.title == "an update has waited 3 days",
            "{old:?}"
        );
        assert!(
            update(exe, (1, 2), None, Duration::ZERO, true)
                .unwrap()
                .problem
        );
    }

    #[test]
    fn old_clients_are_named_by_kind() {
        assert_eq!(old_clients(Vec::new()), None);
        let web = old_clients(vec![("web".into(), 7)]).unwrap();
        assert_eq!(web.title, "web runs an older build");
        let both = old_clients(vec![
            ("web".into(), 7),
            ("tui".into(), 9),
            ("tui".into(), 8),
        ]);
        let both = both.unwrap();
        assert_eq!(both.title, "web and 2 TUIs run an older build");
        assert_eq!(both.ids, ["tui:8", "tui:9", "web:7"]);
    }

    #[test]
    fn a_worktree_is_left_behind_once_nobody_owns_it() {
        let now = sweep::STALE_SECS * 2;
        let wt = || Linked {
            path: "/r/app-b".into(),
            branch: Some("b".into()),
            head: "h".into(),
            merged: false,
            no_commits: false,
            squashed: false,
            upstream_gone: false,
            locked: false,
            pushed: false,
            moved: Some(0),
            missing: false,
            dirty: 0,
            ignored: Vec::new(),
        };
        let why =
            |wt: &Linked, sessions: &[Seen], sweeps| left_behind(wt, &[], sessions, sweeps, now);
        assert_eq!(
            why(&wt(), &[], true).unwrap(),
            "has commits that aren't pushed, untouched for 28 days"
        );
        let dirty = Linked { dirty: 2, ..wt() };
        assert!(
            why(&dirty, &[], true)
                .unwrap()
                .starts_with("has changes (2 files)")
        );
        // Touched lately, locked by the user, or a session in it: someone's.
        let fresh = Linked {
            moved: Some(now - 60),
            ..wt()
        };
        assert_eq!(why(&fresh, &[], true), None);
        assert_eq!(
            why(
                &Linked {
                    locked: true,
                    ..wt()
                },
                &[],
                true
            ),
            None
        );
        let there = Seen {
            id: 1,
            cwd: "/r/app-b/src".into(),
            started_in: "/r".into(),
            idle_shell: true,
        };
        assert_eq!(why(&wt(), &[there], true), None);
        // The sweep takes this one by itself, unless it's off.
        let merged = Linked {
            merged: true,
            ..wt()
        };
        assert_eq!(why(&merged, &[], true), None);
        let line = why(&merged, &[], false).unwrap();
        let found = old_worktrees(vec![("/r/app-b".into(), line)]).unwrap();
        assert!(found.fixable, "{found:?}");
    }

    #[test]
    fn disk_use_is_said_past_a_limit() {
        assert_eq!(big_recordings(RECORDINGS_MAX), None);
        let found = big_recordings(6_100_000_000).unwrap();
        assert_eq!(found.title, "recordings use 6.1 GB");
        let builds = |n: u64| {
            (0..7)
                .map(|i| (n + i, PathBuf::from(format!("/r{i}/target"))))
                .collect()
        };
        assert_eq!(big_builds(builds(1_000_000_000)), None);
        let found = big_builds(builds(10_000_000_000)).unwrap();
        assert_eq!(found.title, "build folders use 70.0 GB");
        assert_eq!(found.lines.len(), 6);
        assert!(found.lines[0].starts_with("/r6/target"));
    }

    #[test]
    fn strays_are_an_hour_old_and_not_another_homes_own() {
        let one = |pid, mins: u64, socket: Option<&str>, state: &str| Running {
            pid,
            age: Duration::from_secs(mins * 60),
            socket: socket.map(Into::into),
            state_dir: Some(state.into()),
            usual: state.starts_with("/home"),
        };
        let found = strays(
            vec![
                one(1, 30, Some("/t/young.sock"), "/t/valkyrie"),
                one(2, 600, Some("/t/v.sock"), "/t/valkyrie"),
                one(3, 6000, None, "/home/me/.local/state/valkyrie"),
                one(4, 6000, None, "/s/valkyrie"),
                // Also the user's, told its socket by the shell that started it.
                one(
                    5,
                    6000,
                    Some("/home/me/.local/state/valkyrie/run/box.sock"),
                    "/home/me/.local/state/valkyrie",
                ),
            ],
            Path::new("/s/valkyrie"),
        )
        .unwrap();
        assert_eq!(found.title, "2 other daemons running");
        assert_eq!(found.lines[0], "pid 4, up 4 days, on the default socket");
        assert_eq!(found.lines[1], "pid 2, up 10 hours, on /t/v.sock");
        // Only said: `--fix` never stops one.
        assert!(!found.fixable && found.todo.unwrap().starts_with("`kill 4 2`"));
    }

    #[test]
    fn the_daemon_that_answers_is_told_from_the_others() {
        let on = |socket: Option<&str>| Running {
            pid: 1,
            age: YOUNG,
            socket: socket.map(Into::into),
            state_dir: Some("/s/valkyrie".into()),
            usual: false,
        };
        let (own, state) = (
            Path::new("/s/valkyrie/run/box.sock"),
            Path::new("/s/valkyrie"),
        );
        assert!(on(Some("/s/valkyrie/run/box.sock")).serves(own, state));
        assert!(on(None).serves(own, state));
        assert!(!on(Some("/t/v.sock")).serves(own, state));
        assert!(!on(None).serves(Path::new("/t/v.sock"), state));
    }

    #[test]
    fn a_daemon_is_told_by_its_command_line() {
        let argv = |line: &str| {
            let args: Vec<String> = line.split(' ').map(str::to_owned).collect();
            daemon_argv(&args)
        };
        let on = |s: &str| Some(Some(PathBuf::from(s)));
        assert_eq!(argv("/x/valk daemon"), Some(None));
        assert_eq!(
            argv("valk --socket /t/v.sock daemon --dev"),
            on("/t/v.sock")
        );
        assert_eq!(
            argv("valk daemon --web 127.0.0.1:1 --socket=/t/v.sock"),
            on("/t/v.sock")
        );
        assert_eq!(argv("valk --socket /t/v.sock web --managed"), None);
        assert_eq!(argv("valk daemon --handoff-check"), None);
        assert_eq!(argv("vim daemon"), None);
        assert_eq!(argv("valk"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn knows_every_process_and_how_long_it_ran() {
        let me = std::process::id() as i32;
        assert!(foreground::pids().contains(&me) && foreground::ours(me));
        assert!(foreground::age(me).unwrap() < YOUNG);
        assert!(foreground::age(1).unwrap() >= foreground::age(me).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn only_an_old_socket_nobody_answers_is_deleted() {
        use std::os::unix::net::UnixListener;
        let dir = scratch("sock");
        let run = dir.join("run");
        std::fs::create_dir_all(&run).unwrap();
        let at = |name: &str| run.join(name);
        let age = |name: &str| {
            let two_hours_ago = SystemTime::now() - 2 * YOUNG;
            let c = std::ffi::CString::new(at(name).to_str().unwrap()).unwrap();
            let secs = two_hours_ago
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_secs();
            let tv = libc::timeval {
                tv_sec: secs as _,
                tv_usec: 0,
            };
            // SAFETY: a valid path and two valid times.
            assert_eq!(unsafe { libc::utimes(c.as_ptr(), [tv, tv].as_ptr()) }, 0);
        };
        for name in ["own.sock", "dead.sock", "new.sock"] {
            drop(UnixListener::bind(at(name)).unwrap());
        }
        let live = UnixListener::bind(at("live.sock")).unwrap();
        std::fs::write(at("file.sock"), "").unwrap();
        for name in ["own.sock", "dead.sock", "live.sock", "file.sock"] {
            age(name);
        }
        let own = at("own.sock");
        assert_eq!(dead(&dir, &own), [at("dead.sock")]);
        let found = dead_sockets(&dead(&dir, &own)).unwrap();
        assert!(found.fixable && found.title == "1 dead socket", "{found:?}");
        assert_eq!(delete_dead_sockets(&dir, &own).len(), 1);
        assert!(!at("dead.sock").exists());
        for name in ["own.sock", "new.sock", "live.sock", "file.sock"] {
            assert!(at(name).exists(), "{name}");
        }
        assert_eq!(delete_dead_sockets(&dir, &own), Vec::<String>::new());
        drop(live);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_long_socket_path_is_said() {
        assert_eq!(long_socket(Path::new("/run/v.sock")), None);
        let long = format!("/{}/v.sock", "x".repeat(120));
        assert!(long_socket(Path::new(&long)).unwrap().problem);
    }

    #[cfg(unix)]
    #[test]
    fn hard_links_count_once() {
        let dir = scratch("used");
        std::fs::write(dir.join("a"), vec![0u8; 1000]).unwrap();
        std::fs::hard_link(dir.join("a"), dir.join("b")).unwrap();
        std::fs::write(dir.join("c"), vec![0u8; 10]).unwrap();
        assert_eq!(used(&dir), 1010);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
