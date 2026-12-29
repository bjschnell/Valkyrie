//! The proof for the checks of a pull request's item (backlog #736), read from the
//! backlog for the review run and for a reviewer's brief. What it says is
//! `PrProof::of`'s to judge.

use crate::Registry;
use crate::lock::Locked;
use crate::work_steps::trim_output;
use valkyrie_proto::PrProof;

impl Registry {
    /// For the pull request `url` at `head`, whose item is `item` when the poll
    /// knows it. `None` when it has no item, or that has no checks.
    pub(crate) fn pr_proof(
        &self,
        url: &str,
        item: Option<u32>,
        head: Option<&str>,
    ) -> Option<PrProof> {
        let backlog = self.backlog.locked();
        let item = match item {
            Some(id) => backlog.get(id).ok()?,
            None => {
                let mut items = backlog.load().into_iter();
                items.find(|i| i.pr.as_deref() == Some(url))?
            }
        };
        let steps = backlog.steps(item.id).map(|r| r.steps);
        drop(backlog);
        let mut proof = PrProof::of(&item, steps.map_err(|e| format!("{e:#}")), head)?;
        trim_output(&mut proof.steps);
        Some(proof)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use crate::lock::Locked;
    use std::path::Path;
    use valkyrie_proto::{CheckState, NewItem, NewStep, StepKind, StepProof};

    const URL: &str = "https://github.com/o/r/pull/12";
    const HEAD: &str = "9d03fa1c0000000000000000000000000000000a";

    #[test]
    fn it_reads_the_items_steps_and_nothing_without_checks() {
        let dir = std::env::temp_dir().join(format!("valk-proof-{}", std::process::id()));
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
        let add = |body: &str| {
            let new = NewItem {
                title: "work".into(),
                body: body.into(),
                ..Default::default()
            };
            let b = registry.backlog.locked();
            b.add(&new, "human", 1).unwrap().id
        };
        let id = add("Done when:\n- it saves");
        let step = NewStep {
            kind: StepKind::Tests,
            proof: vec![StepProof::Run {
                command: "true".into(),
                exit: Some(0),
                output: "ok".into(),
                ms: 1,
            }],
            proves: vec!["it saves".into()],
            commit: Some(HEAD.into()),
            ..Default::default()
        };
        {
            let b = registry.backlog.locked();
            b.record_step(id, &step, "claude", None, 2).unwrap();
            b.taken(id, 999, 0, &[], Some("feat"), Some(URL), None, 3)
                .unwrap();
        }
        // By its item, and by its address when the poll found it another way.
        for item in [Some(id), None] {
            let p = registry.pr_proof(URL, item, Some(HEAD)).unwrap();
            assert_eq!((p.item, p.checks[0].state), (id, CheckState::Holds));
        }
        let moved = registry.pr_proof(URL, Some(id), Some("aaaaaaaa")).unwrap();
        assert_eq!(moved.checks[0].state, CheckState::Stale);
        assert_eq!(registry.pr_proof("other", None, Some(HEAD)), None);
        assert_eq!(registry.pr_proof(URL, Some(add("words")), Some(HEAD)), None);
        drop(registry);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
