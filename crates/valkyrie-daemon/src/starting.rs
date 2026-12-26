//! Sessions whose program runs but which aren't listed yet. A program has its
//! session's id from its first instruction, and an agent's first hook can reach
//! the daemon before `spawn` has listed the session: looked up then, the session
//! was unknown, and the hook dropped (backlog #440). A lookup waits it out here,
//! and the hooks that waited are heard in the order they were sent: a failure and
//! what got past it say something else the other way round.

use crate::lock::Locked;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use valkyrie_proto::SessionId;

#[derive(Default)]
pub(crate) struct Starting {
    ids: Mutex<Ids>,
    changed: Condvar,
}

#[derive(Default)]
struct Ids {
    starting: HashSet<SessionId>,
    /// The hooks being heard or waiting to be, by when each was sent; the number
    /// tells apart two sent at once.
    hooks: HashMap<SessionId, BTreeSet<(u64, u64)>>,
    next: u64,
}

/// Session `id` is starting, until this is dropped: listed, or failed.
pub(crate) struct Start<'a> {
    of: &'a Starting,
    id: SessionId,
}

/// A hook's turn to be heard, over when this is dropped.
pub(crate) struct Turn<'a> {
    of: &'a Starting,
    id: SessionId,
    at: (u64, u64),
}

impl Starting {
    pub(crate) fn begin(&self, id: SessionId) -> Start<'_> {
        self.ids.locked().starting.insert(id);
        Start { of: self, id }
    }

    /// Waits while `id` is starting. Blocks, for the moment a spawn takes past
    /// the fork.
    pub(crate) fn wait(&self, id: SessionId) {
        self.until(self.ids.locked(), |ids| !ids.starting.contains(&id));
    }

    /// Waits while `id` is starting, and for the hooks of its that were sent
    /// before `sent_us` and are waiting too. Never held across an await: it
    /// blocks the session's later hooks.
    pub(crate) fn turn(&self, id: SessionId, sent_us: u64) -> Turn<'_> {
        let mut ids = self.ids.locked();
        ids.next += 1;
        let at = (sent_us, ids.next);
        ids.hooks.entry(id).or_default().insert(at);
        self.until(ids, |ids| {
            let first = ids.hooks.get(&id).and_then(|h| h.first());
            !ids.starting.contains(&id) && first == Some(&at)
        });
        Turn { of: self, id, at }
    }

    fn until(&self, mut ids: MutexGuard<'_, Ids>, ready: impl Fn(&Ids) -> bool) {
        while !ready(&ids) {
            ids = self
                .changed
                .wait(ids)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

impl Drop for Start<'_> {
    fn drop(&mut self) {
        self.of.ids.locked().starting.remove(&self.id);
        self.of.changed.notify_all();
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut ids = self.of.ids.locked();
        if let Some(hooks) = ids.hooks.get_mut(&self.id) {
            hooks.remove(&self.at);
            if hooks.is_empty() {
                ids.hooks.remove(&self.id);
            }
        }
        drop(ids);
        self.of.changed.notify_all();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use crate::session::Session;
    use std::path::Path;
    use std::time::Duration;
    use valkyrie_proto::{Size, SpawnSpec};

    #[test]
    fn a_session_that_is_starting_is_found_once_its_listed() {
        let dir = std::env::temp_dir().join(format!("valk-starting-{}", std::process::id()));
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
        assert!(registry.get(5).is_err(), "unknown, and nothing to wait for");
        std::thread::scope(|threads| {
            let start = registry.starting.begin(5);
            let hook = threads.spawn(|| registry.get(5).map(|s| s.id));
            let other = threads.spawn(|| registry.get(6).is_err());
            assert!(other.join().unwrap(), "only its own id is waited for");
            // As `spawn` does: its program runs, then it's listed.
            let spec = SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                cwd: Some(dir.clone()),
                size: Size { cols: 40, rows: 10 },
                ..Default::default()
            };
            let session = Session::spawn(5, spec, &registry.host).unwrap();
            std::thread::sleep(Duration::from_millis(100));
            assert!(!hook.is_finished(), "answered before it was listed");
            crate::lock::Locked::locked(&registry.sessions).insert(5, session);
            drop(start);
            assert_eq!(hook.join().unwrap().unwrap(), 5);

            // One whose program never started is unknown again.
            let start = registry.starting.begin(7);
            let hook = threads.spawn(|| registry.get(7).is_err());
            std::thread::sleep(Duration::from_millis(50));
            assert!(!hook.is_finished());
            drop(start);
            assert!(hook.join().unwrap());
        });
        registry.get(5).unwrap().kill();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Hooks held up by a start are heard in the order they were sent, however
    /// they got here, and hold up no other session's.
    #[test]
    fn hooks_that_waited_are_heard_in_the_order_they_were_sent() {
        let starting = super::Starting::default();
        let heard = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|threads| {
            let start = starting.begin(1);
            for sent in [30, 10, 40, 20] {
                let (starting, heard) = (&starting, &heard);
                threads.spawn(move || {
                    let _turn = starting.turn(1, sent);
                    std::thread::sleep(Duration::from_millis(5));
                    heard.lock().unwrap().push(sent);
                });
            }
            while starting.ids.lock().unwrap().hooks.get(&1).map(|h| h.len()) != Some(4) {
                std::thread::yield_now();
            }
            drop(starting.turn(2, 50));
            assert!(heard.lock().unwrap().is_empty(), "none before it's listed");
            drop(start);
        });
        assert_eq!(heard.into_inner().unwrap(), [10, 20, 30, 40]);
        assert!(starting.ids.lock().unwrap().hooks.is_empty(), "none kept");
    }
}
