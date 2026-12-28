//! Sessions come back after the daemon restarts, a reboot included (DESIGN §8.3).
//!
//! The daemon keeps `<state dir>/restore-<host>.json` in step with its sessions. A
//! freshly started daemon (not an upgrade, which keeps the sessions themselves) spawns
//! each restorable one again: agents resume their own conversation, interactive shells
//! start over in the same directory, and other programs are left alone, since running
//! an arbitrary command again could do harm.

use crate::lock::Locked;
use crate::session::RestoreEntry;
use crate::{Registry, spawn_with};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use valkyrie_proto::{Pane, Reply, SessionId, Size, SpawnSpec};

/// A program that exits stays on the list this long, so the deaths of a reboot, which
/// the daemon may reap before it dies itself, do not empty it.
pub const EXIT_GRACE_MS: u64 = 3_000;
/// How often the list is compared with the sessions (written only when it differs).
const KEEP_EVERY: Duration = Duration::from_secs(1);
/// Restored sessions start at this size; the first attach resizes them.
const SIZE: Size = Size {
    cols: 120,
    rows: 40,
};

#[derive(Debug, Default, Serialize, Deserialize)]
struct List {
    sessions: Vec<RestoreEntry>,
    /// Tabs split into panes, each pane numbered by its place in `sessions`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    layouts: Vec<Pane>,
}

/// Per host, so machines sharing an NFS home keep their own lists, and per socket, so
/// a second daemon on another socket (a test one, say) never restores this one's live
/// sessions.
pub fn path(state_dir: &Path, socket: &Path) -> PathBuf {
    let host = valkyrie_proto::hostname();
    per_daemon(state_dir, socket, &format!("restore-{host}"))
}

/// `<state dir>/<stem>.json` for the daemon on the default socket, and
/// `<stem>-<hash of the socket>.json` for any other: two daemons on one state dir
/// (an admin terminal's beside the user's, on Windows) each keep their own file
/// instead of saving over each other's.
pub(crate) fn per_daemon(state_dir: &Path, socket: &Path, stem: &str) -> PathBuf {
    if socket == valkyrie_proto::default_socket_path() {
        return state_dir.join(format!("{stem}.json"));
    }
    // FNV-1a: stable across builds, unlike the std hasher.
    let hash = socket
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf29ce484222325u64, |h, &b| {
            (h ^ b as u64).wrapping_mul(0x100000001b3)
        });
    state_dir.join(format!("{stem}-{hash:016x}.json"))
}

fn read(path: &Path) -> Result<List> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice::<List>(&bytes)
            .with_context(|| format!("parse {}", path.display()))?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(List::default()),
        Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
    }
}

/// Atomically, readable only by the user: it holds command lines.
fn write(path: &Path, json: &str) -> Result<()> {
    let dir = path.parent().context("restore list has no directory")?;
    valkyrie_proto::private_dir_all(dir)?;
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    let mut file = valkyrie_proto::private_file()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)?;
    file.write_all(json.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn render(registry: &Registry) -> Option<String> {
    let now = crate::session::now_ms();
    // Entries that failed to come back stay for the next restart to try again (a
    // `claude` missing from PATH, a cwd on a mount not up yet).
    let mut sessions: Vec<RestoreEntry> = registry.unrestored.locked().clone();
    let mut place = HashMap::new();
    for s in registry.all() {
        // A reviewer (#571) isn't resumed: its pull request takes its turn again.
        if registry.is_reviewer(s.id) {
            continue;
        }
        if let Some(mut entry) = s.restore_entry(now, EXIT_GRACE_MS) {
            entry.boot = Some(registry.boot);
            place.insert(s.id, sessions.len() as SessionId);
            sessions.push(entry);
        }
    }
    // The stored layouts, not the listed ones: a pane whose shell a reboot just
    // ended is still on this list, so it keeps its place in its split.
    let layouts = registry
        .layouts
        .locked()
        .clone()
        .into_iter()
        .filter_map(|p| renumber(p, &place))
        .collect();
    serde_json::to_string_pretty(&List { sessions, layouts }).ok()
}

/// `pane` with each session swapped for its number in `to`; those without one are
/// left out, and a tab left with one pane is no longer split.
fn renumber(pane: Pane, to: &HashMap<SessionId, SessionId>) -> Option<Pane> {
    let pane = pane.retain(&|id| to.contains_key(&id))?;
    matches!(pane, Pane::Split { .. }).then(|| renumber_all(pane, to))
}

fn renumber_all(pane: Pane, to: &HashMap<SessionId, SessionId>) -> Pane {
    match pane {
        Pane::Leaf { session } => Pane::leaf(to[&session]),
        Pane::Split { axis, ratio, a, b } => Pane::Split {
            axis,
            ratio,
            a: Box::new(renumber_all(*a, to)),
            b: Box::new(renumber_all(*b, to)),
        },
    }
}

/// Keeps the list in step with the sessions for as long as the daemon runs: checked
/// every second, and at once when a session is killed.
pub async fn keep(registry: Arc<Registry>, path: PathBuf) {
    let mut written = None;
    loop {
        if let Some(json) = render(&registry)
            && written.as_ref() != Some(&json)
        {
            match write(&path, &json) {
                Ok(()) => written = Some(json),
                Err(e) => tracing::warn!("restore list not written: {e:#}"),
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(KEEP_EVERY) => {}
            _ = registry.restore_now.notified() => {}
        }
    }
}

/// Writes the list now, for a daemon about to restart (Windows' upgrade).
#[cfg(any(windows, test))]
pub fn save_now(registry: &Registry) -> Result<()> {
    let json = render(registry).context("restore list not rendered")?;
    write(&registry.restore_file, &json)
}

/// A session as a list names it: its id, and the daemon boot that id is of. An
/// entry that failed to come back keeps both, so the id alone may be another
/// session's by the next restart (backlog #629). No boot in an older daemon's list.
type Was = (Option<u64>, SessionId);

/// A session that came back, by its id now, with the links its entry had and the
/// boot their ids are of.
type Links = (
    SessionId,
    Option<u64>,
    Option<valkyrie_proto::Origin>,
    Vec<valkyrie_proto::Moved>,
);

/// Renumbers the links between chats and the sessions moved out of them
/// (backlog #497) to the ids they came back as, each looked up in the boot of the
/// entry that had it. A move whose session didn't come back is kept as session 0
/// (#505); an origin whose chat didn't keeps its name, with an id no chat names
/// back, so it draws no link.
pub(crate) fn relink(registry: &Registry, was: &HashMap<Was, SessionId>, links: Vec<Links>) {
    for (id, boot, origin, moved_to) in links {
        let origin = origin.map(|mut o| {
            o.session = was.get(&(boot, o.session)).copied().unwrap_or(0);
            o
        });
        // A move whose session didn't come back keeps its repo as session 0,
        // "gone" (backlog #505): no live session is ever id 0.
        let moved_to = moved_to
            .into_iter()
            .map(|mut m| {
                m.session = was.get(&(boot, m.session)).copied().unwrap_or(0);
                m
            })
            .collect();
        if let Some(session) = registry.sessions.locked().get(&id) {
            session.relink(origin, moved_to);
        }
    }
}

/// Spawns what the last daemon left on the list. Returns how many came back.
/// `VALK_RESTORE=off` skips it (the list is then rewritten without them).
pub fn restore(registry: &Registry, path: &Path) -> usize {
    if std::env::var("VALK_RESTORE").is_ok_and(|v| v == "off") {
        return 0;
    }
    let list = match read(path) {
        Ok(list) => list,
        Err(e) => {
            // Set aside rather than overwritten by the next write.
            let bad = path.with_extension("json.bad");
            tracing::warn!("nothing restored, list kept as {}: {e:#}", bad.display());
            let _ = std::fs::rename(path, bad);
            return 0;
        }
    };
    let mut restored = 0;
    // Each entry's place in the list, to the session it came back as.
    let mut ids = HashMap::new();
    // The session each came back as was, and its links (backlog #497), to
    // renumber once every one is back.
    let mut was = HashMap::new();
    // The same for those whose boot is known: for the backlog items they were
    // on (#615).
    let mut of_boot = HashMap::new();
    let mut links = Vec::new();
    let mut started = Vec::new();
    for (place, entry) in list.sessions.into_iter().enumerate() {
        let adapter = valkyrie_agents::adapter_for(&entry.command);
        let Some(command) = adapter.restore(&entry.command, entry.conversation.as_deref()) else {
            tracing::info!(name = entry.name, command = ?entry.command, "not restored");
            continue;
        };
        // The daemon's own environment: per-spawn variables are not saved. A
        // chat's account is read again from its env file (backlog #452); one
        // that can't be read now, or isn't the account the chat started on,
        // keeps the chat down rather than bringing it back on another account.
        let chat_settings = registry.chats.get();
        let env = if entry.kind.is_chat() {
            match crate::chats::restore_env(entry.account.as_ref(), &chat_settings) {
                Ok(env) => env,
                Err(e) => {
                    tracing::warn!(name = entry.name, "chat not restored: {e:#}");
                    continue;
                }
            }
        } else {
            Vec::new()
        };
        let spec = SpawnSpec {
            command: command.clone(),
            cwd: Some(entry.cwd.clone()),
            name: Some(entry.name.clone()),
            size: SIZE,
            env,
            worktree: None,
            hidden: false,
            profile: Some(entry.profile),
            unattended: entry.unattended.clone(),
            kind: entry.kind,
            origin: entry.origin.clone(),
        };
        match spawn_with(registry, spec, entry.conversation.clone()) {
            Ok(Reply::Session { info }) => {
                tracing::info!(session = info.id, ?command, "restored");
                if let Some(session) = registry.sessions.locked().get(&info.id) {
                    session.set_topic(entry.topic.clone());
                    if entry.supervisor {
                        session.make_supervisor();
                    }
                    session.set_board(entry.board);
                    session.set_prompts(entry.prompts);
                    if entry.kind.is_chat() {
                        session.set_account(chat_settings.env.clone());
                    }
                }
                ids.insert(place as SessionId, info.id);
                if let Some(old) = entry.id {
                    was.insert((entry.boot, old), info.id);
                    if let Some(boot) = entry.boot {
                        of_boot.insert((boot, old), info.id);
                    }
                }
                if entry.origin.is_some() || !entry.moved_to.is_empty() {
                    links.push((
                        info.id,
                        entry.boot,
                        entry.origin.clone(),
                        entry.moved_to.clone(),
                    ));
                }
                if let (Some(by), Some(boot)) = (entry.started_by, entry.boot) {
                    started.push((info.id, (boot, by)));
                }
                restored += 1;
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(name = entry.name, ?command, "restore failed: {e:#}");
                registry.unrestored.locked().push(entry);
            }
        }
    }
    relink(registry, &was, links);
    // One whose starter didn't come back is listed on its own (backlog #668).
    for (id, by) in started {
        if let (Some(by), Ok(s)) = (of_boot.get(&by), registry.get(id)) {
            s.set_started_by(*by);
        }
    }
    // Before anything looks at the backlog: one look, and a feature whose
    // orchestrator isn't found is forgotten.
    let mut relinked = Vec::new();
    for (item, of) in registry.backlog.locked().restored(&of_boot, registry.boot) {
        match of {
            Ok(boot) => relinked.push((item, boot)),
            Err(e) => tracing::warn!(item, "not linked to its sessions again: {e:#}"),
        }
    }
    let mut told = registry.orchestrators.locked();
    told.restored(&relinked, &of_boot);
    drop(told);
    registry.refresh_items();
    // Splits whose panes came back; one pane left is a plain tab.
    let layouts: Vec<Pane> = list
        .layouts
        .into_iter()
        .filter_map(|p| renumber(p, &ids))
        .collect();
    *registry.layouts.locked() = layouts;
    restored
}
