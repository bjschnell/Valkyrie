//! The live work classifier's triggers (backlog #355): each session's work is
//! classified again (`valkyrie_context::lifecycle`) when its turn end's git read
//! comes in, after each PR poll pass, when the backlog changes, and when a doc is
//! written or commented on. The facts are kept on the session; this gathers its
//! backlog item and plan docs and hands them over.

use crate::Registry;
use crate::lock::Locked;
use crate::session::{Chain, Session};
use crate::work::Pr;
use std::path::Path;
use std::sync::Arc;
use valkyrie_context::docs::Writer;
use valkyrie_context::lifecycle::{Plan, PrSeen};
use valkyrie_context::project;
use valkyrie_proto::{DocKind, Item, PieceReview, flow, session_work};

/// A PR poll read as the classifier takes it; `None` when `gh` couldn't say.
pub(crate) fn seen(pr: &Pr) -> Option<PrSeen> {
    Some(match pr {
        Pr::None => PrSeen::None,
        Pr::Open {
            url,
            failed,
            conflicts,
            settled,
            ..
        } => PrSeen::Open {
            url: url.clone(),
            red: !failed.is_empty(),
            conflicts: conflicts.is_some(),
            green: *settled && failed.is_empty() && conflicts.is_none(),
        },
        Pr::Merged { url, .. } => PrSeen::Merged { url: url.clone() },
        Pr::Closed { url } => PrSeen::Closed { url: url.clone() },
        Pr::Unknown => return None,
    })
}

impl Registry {
    /// The caller's session's current turn (`ClientMsg::MyTurn`, backlog #357),
    /// for its Stop hook.
    pub(crate) fn my_turn(
        &self,
        peer: Option<crate::context::Peer>,
    ) -> anyhow::Result<valkyrie_proto::Reply> {
        let Some(session) = self.caller(peer).session else {
            anyhow::bail!("not in a valk session");
        };
        let turn = session.turn();
        Ok(valkyrie_proto::Reply::Turn {
            wrapped: turn.wrapped,
            worked: turn.worked,
            asking: turn.asking,
        })
    }

    /// The plan docs `session` wrote, each with whether a comment approves it.
    pub(crate) fn plans_of(&self, session: &Session) -> Vec<Plan> {
        let info = session.info();
        let writer = Writer {
            name: info.name,
            conversation: session.conversation(),
            since: info.created_unix,
        };
        let mut docs = self.docs.locked();
        let Ok(written) = docs.written_by(&writer) else {
            return Vec::new();
        };
        written
            .into_iter()
            .filter(|d| d.kind == DocKind::Plan && d.id > 0)
            .map(|d| Plan {
                id: d.id,
                at_ms: valkyrie_context::docs::revised_at(&d) * 1000,
                approved: docs.approved(d.id),
                item: d.item,
            })
            .collect()
    }

    /// Classifies one session's work again.
    pub(crate) fn reclassify(&self, session: &Session) {
        let items = self.backlog.locked().load();
        self.reclassify_in(session, &items);
    }

    /// Classifies one session's work again, its backlog items read as `items`.
    /// The item is the one it joined last whatever its status, not just an open
    /// one, so a shipped item still reads `#N shipped` (backlog #405).
    fn reclassify_in(&self, session: &Session, items: &[Item]) {
        let id = session.info().id;
        let plans = self.plans_of(session);
        let chain = Chain {
            work: session_work(items, self.boot, id),
            items,
            boot: self.boot,
        };
        let cwd = session.info().cwd;
        let mut reviews = self.reviews_around(&cwd);
        reviews.extend(self.refused_around(&cwd));
        session.saw_reviews(reviews);
        session.saw_unchecked(self.unchecked_around(&cwd, items));
        if session.reclassify(chain.work.item, &plans, &chain) {
            self.host.changed.notify_one();
        }
    }

    /// The pull requests of the repository `cwd` is in that nobody is asked to merge
    /// until their checks are done (backlog #592), by number.
    fn unchecked_around(&self, cwd: &Path, items: &[Item]) -> Vec<u32> {
        let prs = self.watching.locked().all();
        let mut all = flow::unchecked(items, &prs).peekable();
        if all.peek().is_none() {
            return Vec::new();
        }
        let root = project::root(cwd);
        all.filter(|(p, _)| p.is_some_and(|p| p == root || project::root(p) == root))
            .filter_map(|(_, url)| flow::pr_number(url))
            .collect()
    }

    /// The pull requests of the repository `cwd` is in that GitHub won't merge yet, a
    /// draft or a required review not given (backlog #816), by number.
    fn refused_around(&self, cwd: &Path) -> Vec<(u32, PieceReview)> {
        let mut prs = self.watching.locked().all();
        prs.retain(|p| p.approval.is_some());
        let refused: Vec<_> = prs
            .iter()
            .filter_map(|p| {
                let n = flow::pr_number(&p.url)?;
                let note = p.approval.as_ref()?.holds(&format!("PR #{n}"))?;
                Some((&p.project, n, note))
            })
            .collect();
        if refused.is_empty() {
            return Vec::new();
        }
        let root = project::root(cwd);
        let here = |p: &Path| p == root || project::root(p) == root;
        let holds = |note| PieceReview {
            holds: true,
            note,
            since_ms: 0,
        };
        refused
            .into_iter()
            .filter(|(p, ..)| here(p))
            .map(|(_, n, note)| (n, holds(note)))
            .collect()
    }

    /// Classifies every live agent session's work again.
    pub(crate) fn reclassify_all(&self) {
        let items = self.backlog.locked().load();
        for s in self.listed() {
            if !s.exited() && s.agent_behind().is_some() {
                self.reclassify_in(&s, &items);
            }
        }
    }

    /// The PR poll read `pr` for `item`. A session on it takes it as its own PR;
    /// one that has gone on to another piece while it waits on review (backlog
    /// #366) keeps it apart, so its row follows the piece it's on and the PR stays
    /// a merge in the user's moves.
    pub(crate) fn saw_item_pr(&self, item: &valkyrie_proto::Item, pr: &Pr) {
        let Some(seen) = seen(pr) else {
            return;
        };
        let items = self.backlog.locked().load();
        for id in &item.sessions {
            let Ok(s) = self.get(*id) else {
                continue;
            };
            let on = self.item_of_in(&items, *id).map(|i| i.id);
            if on.is_some_and(|on| on != item.id) {
                s.saw_waiting_pr(seen.clone());
            } else {
                s.saw_pr(seen.clone());
            }
        }
    }

    /// The PR poll read `pr` for these sessions' work.
    pub(crate) fn saw_pr_for(&self, sessions: &[valkyrie_proto::SessionId], pr: &Pr) {
        let Some(seen) = seen(pr) else {
            return;
        };
        for id in sessions {
            if let Ok(s) = self.get(*id) {
                s.saw_pr(seen.clone());
            }
        }
    }
}

/// Classifies every session again whenever the backlog changes: an item shipped,
/// a PR recorded or merged. The moves are read again too, since an item accepted
/// or shipped takes its move away whether or not a session's work changed (#359).
pub(crate) async fn on_backlog(registry: Arc<Registry>) {
    let mut items = registry.items.subscribe();
    while items.changed().await.is_ok() {
        let registry = registry.clone();
        let _ = tokio::task::spawn_blocking(move || {
            registry.reclassify_all();
            registry.host.changed.notify_one();
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_poll_read_maps_to_what_the_classifier_takes() {
        let open = |failed: bool, conflicts: bool, settled: bool| Pr::Open {
            url: "u".into(),
            failed: if failed {
                vec![valkyrie_context::policy::Check {
                    name: "lint".into(),
                    url: String::new(),
                    run: None,
                    cancelled: false,
                }]
            } else {
                Vec::new()
            },
            conflicts: conflicts.then(|| "main".into()),
            head: String::new(),
            settled,
            author: String::new(),
        };
        let green = |pr: &Pr| matches!(seen(pr), Some(PrSeen::Open { green: true, .. }));
        assert!(green(&open(false, false, true)));
        assert!(!green(&open(false, false, false)), "checks still running");
        assert!(!green(&open(true, false, true)));
        assert!(!green(&open(false, true, true)));
        assert!(matches!(
            seen(&open(true, false, true)),
            Some(PrSeen::Open { red: true, .. })
        ));
        assert_eq!(seen(&Pr::None), Some(PrSeen::None));
        assert_eq!(seen(&Pr::Unknown), None);
    }

    /// Backlog #405: a session's item shipped with no PR still reads
    /// `#N shipped`, so the classifier gets the item whatever its status.
    #[test]
    fn a_shipped_item_reads_shipped_on_its_sessions_row() {
        use valkyrie_proto::{ItemChange, ItemStatus, NewItem};
        let dir = std::env::temp_dir().join(format!("valkyrie-405-{}", std::process::id()));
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
        let spec = valkyrie_proto::SpawnSpec {
            command: vec!["sh".into(), "-c".into(), "sleep 30".into()],
            cwd: Some(std::env::temp_dir()),
            name: None,
            size: valkyrie_proto::Size { cols: 40, rows: 10 },
            env: Vec::new(),
            worktree: None,
            hidden: false,
            ..Default::default()
        };
        let session = Session::spawn(5, spec, &registry.host).unwrap();
        let item = {
            let backlog = registry.backlog.locked();
            let new = NewItem {
                title: "Fix it".into(),
                ..Default::default()
            };
            let id = backlog.add(&new, "human", 1).unwrap().id;
            backlog
                .taken(id, 5, registry.boot, &[], Some("fix/a"), None, None, 10)
                .unwrap();
            backlog
                .change(
                    id,
                    &ItemChange::Status {
                        status: ItemStatus::Shipped,
                    },
                    20,
                )
                .unwrap()
        };
        registry.reclassify(&session);
        let work = session.info().work.expect("classified");
        assert_eq!(work.stage, Some(valkyrie_proto::Stage::Shipped), "{work:?}");
        assert!(
            work.line.contains(&format!("#{} shipped", item.number)),
            "{}",
            work.line
        );
        session.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
