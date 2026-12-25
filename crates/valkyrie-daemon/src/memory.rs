//! Holding agents back while the machine is low on memory (backlog #593). On
//! 2026-12-24 about eight sessions were set to work at once, and minutes later
//! their builds had run odin out of memory and taken the daemon with it.
//!
//! So before the daemon starts or wakes an agent for anyone but the user, it
//! reads what programs can still take (`MemAvailable`) and waits while less than
//! `memory_hold` would be left. What's available says nothing of the builds an
//! agent is about to run, so each one started or woken in the last [`WARMING`]
//! has some set aside: without that a burst all passes on the same reading.
//!
//! What the daemon starts on its own it tries again by itself. An agent's
//! request is refused with the reason, except keys it types (`valk send`), which
//! have no answer: its Enter is kept, and pressed once there's room. The user's
//! own starts and prompts always go, and count. What waits is pushed to queue
//! watchers as `Memory`. Read on Linux only: elsewhere nothing is held.

use crate::Registry;
use crate::lock::Locked;
use anyhow::{Result, bail};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use valkyrie_proto::{AgentState, AgentStatus, HeldStart, LowMemory, SessionId, SpawnSpec};

/// How often what waits is looked at again.
const EVERY: Duration = Duration::from_secs(5);
/// How long an agent started or woken has memory set aside for it.
const WARMING: Duration = Duration::from_secs(5 * 60);
/// Set aside for each: this, or this share of the machine's memory if less.
const ASIDE: u64 = 2_000_000_000;
const ASIDE_SHARE: u64 = 16;
/// The default for `memory_hold`: this share of the machine's memory.
const HOLD_SHARE: u64 = 8;
/// A wait nobody has retried for this long is over.
const GIVE_UP: Duration = Duration::from_secs(10 * 60);
/// A free amount that moved less than this isn't pushed again.
const MOVED: u64 = 500_000_000;

/// What queue watchers are pushed.
pub(crate) type Held = Option<Arc<LowMemory>>;

/// Bytes programs can still take, and the machine's memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Reading {
    pub available: u64,
    pub total: u64,
}

struct Wait {
    key: String,
    start: HeldStart,
    /// When it was last tried.
    tried: Instant,
}

/// Keys an agent typed that would have woken another.
struct Keys {
    session: SessionId,
    data: Vec<u8>,
    by: String,
    /// The session's keys then: any since are someone else's.
    after: u64,
}

#[derive(Default)]
pub(crate) struct Book {
    /// The agents started or woken lately, and when.
    warming: HashMap<SessionId, Instant>,
    waits: Vec<Wait>,
    keys: Vec<Keys>,
    /// Tests put a reading and a hold here; unset, they hold nothing.
    #[cfg(test)]
    pub(crate) test: Option<(Reading, u64)>,
}

impl Book {
    /// The machine's memory now and how much of it to keep; `None` where it
    /// can't be read, or with the hold off.
    fn read(&self) -> Option<(Reading, u64)> {
        #[cfg(test)]
        return self.test;
        #[cfg(not(test))]
        {
            let now = read()?;
            Some((now, hold(now.total)?))
        }
    }
}

/// `MemAvailable` and `MemTotal`; in a debug build, of the file `$VALK_MEMINFO`
/// names, for trying it out.
#[cfg_attr(test, allow(dead_code))]
fn read() -> Option<Reading> {
    let path = std::env::var("VALK_MEMINFO")
        .ok()
        .filter(|_| cfg!(debug_assertions))
        .unwrap_or_else(|| "/proc/meminfo".to_owned());
    parse(&std::fs::read_to_string(path).ok()?)
}

fn parse(meminfo: &str) -> Option<Reading> {
    let bytes = |key: &str| {
        let line = meminfo.lines().find_map(|l| l.strip_prefix(key))?;
        let kb = line.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()?;
        kb.checked_mul(1024)
    };
    Some(Reading {
        available: bytes("MemAvailable:")?,
        total: bytes("MemTotal:")?,
    })
}

/// `memory_hold` from `$VALK_MEMORY_HOLD` or `settings.toml`; `None` when off.
#[cfg_attr(test, allow(dead_code))]
fn hold(total: u64) -> Option<u64> {
    let said = std::env::var("VALK_MEMORY_HOLD")
        .ok()
        .or_else(|| valkyrie_proto::setting("memory_hold"));
    hold_of(said.as_deref(), total)
}

/// Gigabytes, `off` or 0; anything else is the default.
fn hold_of(said: Option<&str>, total: u64) -> Option<u64> {
    let usual = total / HOLD_SHARE;
    let Some(said) = said.map(|v| v.trim().trim_matches('"').to_ascii_lowercase()) else {
        return Some(usual);
    };
    if matches!(said.as_str(), "off" | "false") {
        return None;
    }
    match said.trim_end_matches("gb").trim().parse::<f64>() {
        Ok(0.0) => None,
        Ok(gb) if gb > 0.0 && gb.is_finite() => Some((gb * 1e9) as u64),
        _ => Some(usual),
    }
}

/// What's short, with `warming` agents yet to take theirs; `None` with room.
fn short(now: Reading, hold: u64, warming: usize) -> Option<LowMemory> {
    let reserved = ASIDE.min(now.total / ASIDE_SHARE) * warming as u64;
    (now.available.saturating_sub(reserved) < hold).then_some(LowMemory {
        available: now.available,
        total: now.total,
        hold,
        reserved,
        held: Vec::new(),
    })
}

/// Whether `new` is worth pushing over `old`.
fn changed(old: Option<&LowMemory>, new: Option<&LowMemory>) -> bool {
    match (old, new) {
        (None, None) => false,
        (Some(a), Some(b)) => {
            a.held != b.held
                || (a.hold, a.total, a.reserved) != (b.hold, b.total, b.reserved)
                || a.available.abs_diff(b.available) >= MOVED
        }
        _ => true,
    }
}

pub(crate) async fn run(registry: Arc<Registry>) {
    let mut interval = tokio::time::interval(EVERY);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        registry.memory_tick();
    }
}

impl Registry {
    /// What's short for one more agent, `but` not counted among those warming
    /// up: it's the one asked about.
    fn memory_low(&self, but: Option<SessionId>) -> Option<LowMemory> {
        // Being started, their sessions not there yet.
        let starting = self.launching.locked().len();
        let live: Vec<SessionId> = self
            .all()
            .iter()
            .filter(|s| !s.exited())
            .map(|s| s.id)
            .collect();
        let mut book = self.memory.locked();
        let (now, hold) = book.read()?;
        book.warming
            .retain(|id, at| at.elapsed() < WARMING && live.contains(id));
        let warming = book.warming.keys().filter(|id| Some(**id) != but).count();
        short(now, hold, warming + starting)
    }

    /// Why an agent shouldn't start or wake now. For what isn't tried again.
    pub(crate) fn memory_short(&self, but: Option<SessionId>) -> Option<String> {
        self.memory_low(but).map(|low| low.why())
    }

    /// `session` started or was woken: memory is set aside for it a while.
    pub(crate) fn memory_taken(&self, session: SessionId) {
        self.memory.locked().warming.insert(session, Instant::now());
    }

    /// Why `what` should wait, listed under `key` for the user to see until it's
    /// let go, forgotten, or tried again with room. `session` is the one it wakes,
    /// which has memory set aside once let go.
    pub(crate) fn memory_held(
        &self,
        key: &str,
        what: &str,
        session: Option<SessionId>,
    ) -> Option<String> {
        let low = self.memory_low(session);
        {
            let mut book = self.memory.locked();
            let at = book.waits.iter().position(|w| w.key == key);
            match (&low, at) {
                (Some(_), Some(at)) => book.waits[at].tried = Instant::now(),
                (Some(low), None) => {
                    tracing::info!(what, why = low.why(), "held for want of memory");
                    book.waits.push(Wait {
                        key: key.to_owned(),
                        start: HeldStart {
                            what: what.to_owned(),
                            // Only typed keys get there on their own.
                            session: session.filter(|id| key == keys_key(*id)),
                            since_ms: crate::session::now_ms(),
                        },
                        tried: Instant::now(),
                    });
                }
                (None, at) => {
                    if let Some(at) = at {
                        book.waits.remove(at);
                    }
                    if let Some(id) = session {
                        book.warming.insert(id, Instant::now());
                    }
                }
            }
        }
        let why = low.as_ref().map(LowMemory::why);
        self.show_memory(low);
        why
    }

    /// `memory_held` for an agent's request, which is refused: it asks again.
    pub(crate) fn memory_room(&self, key: &str, what: &str) -> Result<()> {
        match self.memory_held(key, what, None) {
            Some(why) => bail!("held, the machine is low on memory: {why}. Ask again later"),
            None => Ok(()),
        }
    }

    /// `memory_room` for a prompt to `session`, called `name`.
    pub(crate) fn memory_wake(&self, session: SessionId, name: &str) -> Result<()> {
        let what = format!("a prompt to {name}");
        match self.memory_held(&format!("wake {session}"), &what, Some(session)) {
            Some(why) => bail!("held, the machine is low on memory: {why}. Ask again later"),
            None => Ok(()),
        }
    }

    /// `memory_room` for a session an agent starts (`by_agent`), when it runs one.
    pub(crate) fn spawn_room(&self, by_agent: bool, spec: &SpawnSpec) -> Result<()> {
        let Some(agent) = crate::foreground::agent_of(&spec.command).filter(|_| by_agent) else {
            return Ok(());
        };
        let what = spec.name.clone().unwrap_or_else(|| agent.to_owned());
        self.memory_room(&format!("spawn {what}"), &what)
    }

    /// `key` waits no more: the user started it.
    pub(crate) fn memory_let(&self, key: &str) {
        self.memory.locked().waits.retain(|w| w.key != key);
        self.show_memory(self.memory_low(None));
    }

    /// Keeps `data` that agent `by` typed into `session` if it would wake the agent
    /// resting there and memory is low, or if some before it still waits.
    pub(crate) fn hold_keys(&self, session: SessionId, by: &str, data: &[u8]) -> bool {
        let Ok(to) = self.get(session) else {
            return false;
        };
        {
            let mut book = self.memory.locked();
            if let Some(k) = book.keys.iter_mut().find(|k| k.session == session) {
                k.data.extend_from_slice(data);
                return true;
            }
        }
        if !data.contains(&b'\r') || !runs_agent(&to.info().status) || !to.resting() {
            return false;
        }
        let what = format!("a prompt to {}", to.info().name);
        if self
            .memory_held(&keys_key(session), &what, Some(session))
            .is_none()
        {
            return false;
        }
        self.memory.locked().keys.push(Keys {
            session,
            data: data.to_vec(),
            by: by.to_owned(),
            after: to.keys(),
        });
        true
    }

    /// Lets go what there's room for, and forgets what nobody waits on.
    pub(crate) fn memory_tick(&self) {
        let kept: Vec<(SessionId, u64)> = {
            let book = self.memory.locked();
            book.keys.iter().map(|k| (k.session, k.after)).collect()
        };
        for (id, after) in kept {
            let key = keys_key(id);
            let to = self.get(id).ok().filter(|s| !s.exited());
            // Someone else got there first, or it's asking something these keys
            // would answer.
            let to = to.filter(|s| s.keys() == after && s.resting());
            if let Some(to) = &to {
                let what = format!("a prompt to {}", to.info().name);
                if self.memory_held(&key, &what, Some(id)).is_some() {
                    continue;
                }
            }
            let kept = {
                let mut book = self.memory.locked();
                book.waits.retain(|w| w.key != key);
                let at = book.keys.iter().position(|k| k.session == id);
                at.map(|at| book.keys.remove(at))
            };
            match (to, kept) {
                (Some(to), Some(k)) => to.typed(k.data, Some(&k.by)),
                _ => tracing::info!(session = id, "held keys dropped: it moved on"),
            }
        }
        let low = self.memory_low(None);
        let waiting = {
            let mut book = self.memory.locked();
            let had = !book.waits.is_empty();
            // With room, what's retried goes on its next look and what was refused
            // is free to ask: nothing says memory is low any more.
            book.waits
                .retain(|w| low.is_some() && w.tried.elapsed() < GIVE_UP);
            had
        };
        if waiting && low.is_none() {
            self.dispatch_kick.notify_one();
        }
        self.show_memory(low);
    }

    /// Pushes what waits, if that changed. `low` as just read; with room again,
    /// what's left says so until it's tried.
    fn show_memory(&self, low: Option<LowMemory>) {
        let new = {
            let book = self.memory.locked();
            let held: Vec<HeldStart> = book.waits.iter().map(|w| w.start.clone()).collect();
            let low = low.or_else(|| {
                let (now, hold) = book.read()?;
                Some(LowMemory {
                    available: now.available,
                    total: now.total,
                    hold,
                    reserved: 0,
                    held: Vec::new(),
                })
            });
            low.filter(|_| !held.is_empty())
                .map(|low| LowMemory { held, ..low })
        };
        self.low_memory.send_if_modified(|old| {
            if !changed(old.as_deref(), new.as_ref()) {
                return false;
            }
            *old = new.map(Arc::new);
            true
        });
    }

    /// Whether a prompt to `session` would wake it: it's an agent's, not at work.
    pub(crate) fn wakes(&self, session: SessionId) -> bool {
        self.get(session).is_ok_and(|s| {
            let status = s.info().status;
            runs_agent(&status) && !matches!(status.state, AgentState::Working | AgentState::Stale)
        })
    }
}

/// Whether an agent runs there itself: `agent_behind` counts a shell one drives.
fn runs_agent(status: &AgentStatus) -> bool {
    status.hooked || status.agent != "generic"
}

fn keys_key(session: SessionId) -> String {
    format!("keys {session}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1_000_000_000;

    #[test]
    fn meminfo_is_read_in_bytes() {
        let text = "MemTotal:       31934464 kB\nMemFree:         100 kB\n\
                    MemAvailable:   24480768 kB\n";
        assert_eq!(
            parse(text),
            Some(Reading {
                available: 24_480_768 * 1024,
                total: 31_934_464 * 1024,
            })
        );
        // A kernel before 3.14 has no MemAvailable: nothing to go by.
        assert_eq!(parse("MemTotal: 5 kB\nMemFree: 5 kB\n"), None);
    }

    #[test]
    fn the_hold_is_gigabytes_off_or_an_eighth() {
        assert_eq!(hold_of(None, 32 * GB), Some(4 * GB));
        assert_eq!(hold_of(Some("6"), 32 * GB), Some(6 * GB));
        assert_eq!(hold_of(Some("2.5 GB"), 32 * GB), Some(2_500_000_000));
        assert_eq!(hold_of(Some("off"), 32 * GB), None);
        assert_eq!(hold_of(Some("0"), 32 * GB), None);
        for bad in ["-3", "lots", "NaN", "inf"] {
            assert_eq!(hold_of(Some(bad), 32 * GB), Some(4 * GB), "{bad}");
        }
    }

    #[test]
    fn a_burst_runs_out_of_room_before_any_build_shows() {
        let now = Reading {
            available: 15 * GB,
            total: 32 * GB,
        };
        // The same reading throughout: only what's set aside tells them apart.
        let passed = (0..8).filter(|n| short(now, 4 * GB, *n).is_none()).count();
        assert_eq!(passed, 6);
        let low = short(now, 4 * GB, 6).unwrap();
        assert_eq!(
            low.why(),
            "15.0 GB of memory free, 12.0 GB set aside for agents just started; \
             agents wait under 4.0 GB"
        );
        // A small machine sets less aside.
        let small = Reading {
            available: 5 * GB,
            total: 8 * GB,
        };
        assert!(short(small, GB, 4).is_none());
        assert!(short(small, GB, 0).is_none());
    }

    #[cfg(unix)]
    mod held {
        use super::*;
        use crate::session::Session;
        use serde_json::json;
        use valkyrie_proto::{ItemChange, ItemStatus, NewItem, Reply, Size, SpawnSpec};

        const LOW: Reading = Reading {
            available: 3 * GB,
            total: 32 * GB,
        };
        const ROOMY: Reading = Reading {
            available: 30 * GB,
            total: 32 * GB,
        };

        fn registry(tag: &str) -> (Arc<Registry>, std::path::PathBuf) {
            let dir = std::env::temp_dir().join(format!("valk-mem-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let (registry, _) = crate::new_registry(
                dir.join("v.sock"),
                &dir.join("state"),
                std::path::Path::new("/bin/true"),
                1,
                0,
                7,
                false,
            )
            .unwrap();
            (registry, dir)
        }

        fn set(registry: &Registry, now: Reading) {
            registry.memory.locked().test = Some((now, 4 * GB));
        }

        /// A session a hook says runs claude, at rest; `cat` shows what's typed.
        fn agent(registry: &Registry) -> Arc<Session> {
            let spec = SpawnSpec {
                command: vec!["cat".into()],
                name: Some("api".into()),
                size: Size { cols: 80, rows: 10 },
                ..Default::default()
            };
            let Reply::Session { info } = crate::spawn(registry, spec).unwrap() else {
                panic!("no session");
            };
            let s = registry.get(info.id).unwrap();
            for name in ["UserPromptSubmit", "Stop"] {
                let v = json!({"hook_event_name": name, "prompt": "go",
                               "last_assistant_message": "ok"});
                s.hook("claude", 1, v);
            }
            assert!(s.resting());
            s
        }

        fn waiting(registry: &Registry) -> Vec<String> {
            let low = registry.low_memory.borrow().clone();
            low.map_or(Vec::new(), |l| {
                l.held.iter().map(|h| h.what.clone()).collect()
            })
        }

        /// An agent's Enter waits with what it types next, and both go once there's
        /// room; if the user typed there first, they never do.
        #[tokio::test]
        async fn an_agents_enter_waits_for_room() {
            let (registry, dir) = registry("keys");
            let s = agent(&registry);
            set(&registry, LOW);
            // Text alone wakes nobody.
            assert!(!registry.hold_keys(s.id, "claude", b"go on"));
            assert!(registry.hold_keys(s.id, "claude", b"\r"));
            assert!(registry.hold_keys(s.id, "claude", b"more"));
            assert_eq!(waiting(&registry), ["a prompt to api"]);
            let low = registry.low_memory.borrow().clone().unwrap();
            assert_eq!(low.held[0].session, Some(s.id));

            registry.memory_tick();
            assert_eq!(s.keys(), 0, "typed while still low");
            set(&registry, ROOMY);
            registry.memory_tick();
            assert_eq!(s.keys(), 1, "not typed with room");
            assert!(waiting(&registry).is_empty());
            assert!(registry.memory.locked().warming.contains_key(&s.id));

            set(&registry, LOW);
            assert!(registry.hold_keys(s.id, "claude", b"\r"));
            s.typed(b"x".to_vec(), None);
            set(&registry, ROOMY);
            registry.memory_tick();
            assert_eq!(s.keys(), 2, "only the user's key");
            assert!(registry.memory.locked().keys.is_empty());
            s.kill();
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// `valk send` asks with `Type` (backlog #616), which waits as `Input` does.
        #[tokio::test]
        async fn typing_that_is_answered_waits_for_room_too() {
            let (registry, dir) = registry("type");
            let s = agent(&registry);
            set(&registry, LOW);
            let types = |by| registry.type_keys(s.id, b"go\r".to_vec(), None, by);
            types(Some("claude")).unwrap();
            assert_eq!(s.keys(), 0, "typed while low");
            assert_eq!(waiting(&registry), ["a prompt to api"]);
            set(&registry, ROOMY);
            registry.memory_tick();
            assert_eq!(s.keys(), 1, "not typed with room");

            // The user's always goes, and counts as an agent started.
            registry.memory.locked().warming.clear();
            set(&registry, LOW);
            types(None).unwrap();
            assert_eq!(s.keys(), 2);
            assert!(registry.memory.locked().warming.contains_key(&s.id));
            s.kill();
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// Woken one after another, agents take what's set aside for them, though
        /// the reading never moves.
        #[tokio::test]
        async fn a_burst_of_wake_ups_stops_at_the_room_there_is() {
            let (registry, dir) = registry("burst");
            let agents: Vec<_> = (0..4).map(|_| agent(&registry)).collect();
            let now = Reading {
                available: 7 * GB,
                ..ROOMY
            };
            set(&registry, now);
            let went = |s: &Arc<Session>| !registry.hold_keys(s.id, "claude", b"\r");
            assert_eq!(
                agents.iter().map(went).collect::<Vec<_>>(),
                [true, true, false, false]
            );
            // Its own share doesn't hold one already going.
            assert!(registry.memory_short(Some(agents[0].id)).is_none());
            // One gone gives its share back, to one of those waiting.
            agents[0].kill();
            for _ in 0..100 {
                if agents[0].exited() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            registry.memory_tick();
            assert_eq!(waiting(&registry).len(), 1);
            agents.iter().for_each(|s| s.kill());
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// An agent's launch is refused with the reason, and listed; its item stays
        /// free to start.
        #[tokio::test]
        async fn an_agents_launch_is_refused_with_the_reason() {
            let (registry, dir) = registry("launch");
            let git = std::process::Command::new("git")
                .args(["init", "-q"])
                .current_dir(&dir)
                .status();
            assert!(git.unwrap().success());
            let id = {
                let b = registry.backlog.locked();
                let new = NewItem {
                    title: "Fix login".into(),
                    cwd: Some(dir.clone()),
                    ..Default::default()
                };
                let id = b.add(&new, "human", 1).unwrap().id;
                let status = ItemStatus::Open;
                b.change(id, &ItemChange::Status { status }, 1).unwrap();
                id
            };
            set(&registry, LOW);
            // No peer: an agent, as far as the daemon can tell.
            let size = Size { cols: 80, rows: 10 };
            let refused = registry
                .launch_item(id, "claude", None, false, size, Vec::new(), None)
                .await
                .unwrap_err()
                .to_string();
            assert!(
                refused.contains("low on memory: 3.0 GB of memory free"),
                "{refused}"
            );
            assert_eq!(waiting(&registry), ["#1 Fix login"]);
            registry.memory_tick();
            assert_eq!(waiting(&registry), ["#1 Fix login"]);
            set(&registry, ROOMY);
            registry.memory_tick();
            assert!(waiting(&registry).is_empty(), "said low with room");
            set(&registry, LOW);
            assert!(registry.launching.locked().is_empty());
            assert!(registry.all().is_empty());

            // One the user keeps isn't waiting for memory: it's not to ask again.
            registry.memory_tick();
            registry.memory_let(&format!("item {id}"));
            let kept = {
                let b = registry.backlog.locked();
                let new = NewItem {
                    title: "Mine".into(),
                    cwd: Some(dir.clone()),
                    parent: Some(id),
                    ..Default::default()
                };
                let kept = b.add(&new, "human", 1).unwrap().id;
                let status = ItemStatus::Open;
                b.change(kept, &ItemChange::Status { status }, 1).unwrap();
                b.change(kept, &ItemChange::Mine { on: true }, 2).unwrap();
                kept
            };
            let refused = registry
                .launch_item(kept, "claude", None, false, size, Vec::new(), None)
                .await
                .unwrap_err()
                .to_string();
            assert!(!refused.contains("memory"), "{refused}");
            assert!(waiting(&registry).is_empty());
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
