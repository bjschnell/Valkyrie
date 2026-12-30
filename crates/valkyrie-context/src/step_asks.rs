//! Which missing steps an item's agents were asked for (backlog #735), each once:
//! kept in the item's own folder, so a daemon restart keeps it and deleting the item
//! takes it. Written by the agent's Stop hook, not the daemon.

use crate::backlog::Backlog;
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use valkyrie_proto::StepKind;

impl Backlog {
    /// Those of `kinds` nobody was asked for yet on item `id`, now marked as asked.
    /// An error is a reason not to ask: uncounted, it could go on forever.
    pub fn ask_steps(&self, id: u32, kinds: &[StepKind], now: u64) -> Result<Vec<StepKind>> {
        let keys: Vec<&str> = kinds.iter().map(|k| k.as_str()).collect();
        let new = self.ask_once(id, &keys, now)?;
        let kinds = kinds.iter().copied();
        Ok(kinds.filter(|k| new.contains(&k.as_str())).collect())
    }

    /// Those of `keys` nobody was told yet on item `id`, now marked as told.
    pub(crate) fn ask_once<'a>(&self, id: u32, keys: &[&'a str], now: u64) -> Result<Vec<&'a str>> {
        self.get(id)?;
        let dir = self.steps_dir(id);
        let path = dir.join("asked.json");
        let mut asked: BTreeMap<String, u64> = match std::fs::read(&path) {
            // One that doesn't parse was asked something: an error, so not again.
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("read {}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
        };
        let new = |k: &&&str| !asked.contains_key(**k);
        let new: Vec<&str> = keys.iter().filter(new).copied().collect();
        if !new.is_empty() {
            asked.extend(new.iter().map(|k| ((*k).to_owned(), now)));
            valkyrie_proto::ensure_private_dir(&dir)?;
            crate::write_atomic(&path, &format!("{}\n", serde_json::to_string(&asked)?))?;
        }
        Ok(new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use StepKind::{FailingTest, Reproduce, Tests};

    #[test]
    fn each_step_is_asked_for_once_and_forgotten_with_the_item() {
        let dir = std::env::temp_dir().join(format!("valk-asks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let b = Backlog::new(dir.join("backlog"));
        let new = valkyrie_proto::NewItem {
            title: "t".into(),
            ..Default::default()
        };
        let id = b.add(&new, "human", 1).unwrap().id;
        let both = [Reproduce, FailingTest];
        assert_eq!(b.ask_steps(id, &both, 1).unwrap(), both);
        // Another process, later: only what's new.
        let again = Backlog::new(dir.join("backlog"));
        assert_eq!(
            again.ask_steps(id, &[FailingTest, Tests], 2).unwrap(),
            [Tests]
        );
        assert!(again.ask_steps(id, &[Tests], 3).unwrap().is_empty());
        assert_eq!(b.steps(id).unwrap().count, 0, "it's no step");

        let path = b.steps_dir(id).join("asked.json");
        std::fs::write(&path, "{").unwrap();
        assert!(b.ask_steps(id, &[Reproduce], 4).is_err());
        b.delete(id).unwrap();
        assert!(!path.exists());
        assert!(b.ask_steps(id, &both, 5).is_err(), "no such item");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
