//! The steps recorded on a backlog item (backlog #733): who asks is worked out
//! here, and the store is `valkyrie_context::work_steps`.

use crate::Registry;
use crate::context::{Peer, now_secs};
use crate::lock::Locked;
use crate::mockups::About;
use anyhow::Result;
use std::path::Path;
use std::time::Duration;
use valkyrie_context::git::Git;
use valkyrie_proto::{Item, NewStep, Reply, StepProof, StepSession, WorkStep};

/// The newest steps sent with their output; older ones go without, so an item with
/// thousands still fits in a frame.
const WITH_OUTPUT: usize = 200;

impl Registry {
    /// Records a step on item `id`. Any agent may, as with a note: the item says who.
    pub(crate) fn record_step(&self, id: u32, step: &NewStep, peer: Option<Peer>) -> Result<Reply> {
        let caller = self.caller(peer);
        let by = caller.agent.clone().unwrap_or_else(|| "human".into());
        let session = caller.session.as_ref().map(|s| StepSession {
            name: s.info().name,
            conversation: s.conversation(),
        });
        let backlog = self.backlog.locked();
        let item = backlog.record_step(id, step, &by, session, now_secs())?;
        drop(backlog);
        tracing::info!(id, by, kind = step.kind.as_str(), "step recorded");
        Ok(self.with_steps(item))
    }

    /// The user's answer to a step. Never an agent's, an orchestrator's included.
    pub(crate) fn answer_step(
        &self,
        id: u32,
        step: u32,
        approved: bool,
        comment: &str,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        self.vouch(peer, "answering a step")?;
        self.answered(id, step, approved, comment)
    }

    /// `answer_step` once it's known to be the user's.
    pub(crate) fn answered(
        &self,
        id: u32,
        step: u32,
        approved: bool,
        comment: &str,
    ) -> Result<Reply> {
        let backlog = self.backlog.locked();
        let item = backlog.answer_step(id, step, approved, comment, now_secs())?;
        drop(backlog);
        tracing::info!(id, step, approved, "step answered");
        let note = self.answer_note(About::Mockup, &item);
        let mut reply = self.with_steps(item);
        if let Reply::Item { note: said, .. } = &mut reply {
            *said = note;
        }
        self.tell_answers();
        Ok(reply)
    }

    fn with_steps(&self, item: Item) -> Reply {
        self.refresh_items();
        Reply::Item {
            item: Box::new(item),
            note: None,
        }
    }

    pub(crate) async fn item_steps(&self, id: u32) -> Result<Reply> {
        let (item, mut recorded) = {
            let backlog = self.backlog.locked();
            (backlog.get(id)?, backlog.steps(id)?)
        };
        trim_output(&mut recorded.steps);
        let moved = match (item.project, item.branch) {
            (Some(repo), Some(branch)) if recorded.steps.iter().any(|s| s.commit.is_some()) => {
                let tip = tokio::task::spawn_blocking(move || tip(&repo, &branch)).await?;
                tip.map_or_else(Vec::new, |tip| moved(&recorded.steps, &tip))
            }
            _ => Vec::new(),
        };
        Ok(Reply::ItemSteps {
            steps: recorded.steps,
            answers: recorded.answers,
            moved,
        })
    }

    pub(crate) fn step_image(&self, id: u32, name: &str) -> Result<Reply> {
        let path = self.backlog.locked().step_image(id, name)?;
        Ok(Reply::Text {
            text: path.display().to_string(),
        })
    }
}

/// Drops the output of all but the newest `WITH_OUTPUT` of `steps`.
pub(crate) fn trim_output(steps: &mut [WorkStep]) {
    let old = steps.len().saturating_sub(WITH_OUTPUT);
    for step in &mut steps[..old] {
        for p in &mut step.proof {
            if let StepProof::Run { output, .. } = p {
                output.clear();
            }
        }
    }
}

/// The commit `branch` is at in `repo`.
fn tip(repo: &Path, branch: &str) -> Option<String> {
    let git = Git::at(repo, Duration::from_secs(5));
    let name = format!("refs/heads/{branch}");
    let out = git.run(&["rev-parse", "--verify", "--quiet", &name]).ok()?;
    let sha = String::from_utf8(out).ok()?.trim().to_owned();
    (!sha.is_empty()).then_some(sha)
}

/// The steps done on a commit other than `tip`.
fn moved(steps: &[WorkStep], tip: &str) -> Vec<u32> {
    let left = |s: &&WorkStep| s.commit.as_ref().is_some_and(|c| !tip.starts_with(&**c));
    steps.iter().filter(left).map(|s| s.id).collect()
}
