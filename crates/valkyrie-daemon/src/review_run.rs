//! Review run (backlog #365, doc 15 G4): the user steps through the merge-ready
//! pull requests in the merge order (`merge_order`), each with its diff, its
//! session's wrap-up, CI state and collisions, and merges, comments or skips.
//!
//! Merging stays the user's (ADR-0015): `MergePr` is refused to agents, one PR
//! per request, and the merge guard on agents' own `gh pr merge` is untouched.
//! Only a PR the poll watches can be read or merged here, so the repository it's
//! in is one the daemon already knows.

use crate::Registry;
use crate::context::Peer;
use crate::lock::Locked;
use crate::session::Session;
use crate::supervise::gh;
use anyhow::{Context, Result, anyhow, bail};
use std::sync::Arc;
use std::time::Duration;
use valkyrie_context::digest::pr_label;
use valkyrie_context::review;
use valkyrie_proto::{PrReview, Reply, Size, WatchedPr};

/// Longest `gh` may take to read a PR's title or diff.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Longest `gh pr merge` may take.
const MERGE_TIMEOUT: Duration = Duration::from_secs(60);
/// Longest a merge waits on the poll's pass that reads the other PRs again.
const REREAD_WAIT: Duration = Duration::from_secs(90);
/// Longest a resumed session gets to come up before its comment is saved for
/// its next prompt instead of typed in.
const RESUME_WAIT: Duration = Duration::from_secs(120);
/// A resumed session waits at least this long before it's typed into, so the
/// agent has drawn its prompt.
const RESUME_SETTLE: Duration = Duration::from_secs(3);
/// The size a session resumed for a comment starts at; attaching resizes it.
const RESUME_SIZE: Size = Size {
    cols: 120,
    rows: 40,
};

/// What a review comment reads like to the session it goes to.
pub(crate) fn comment_prompt(url: &str, text: &str) -> String {
    format!(
        "The user reviewed {} ({url}) and commented: {text}",
        pr_label(url)
    )
}

/// A pull request's title, empty when `gh` didn't say, and the commit it's at now,
/// which the poll may not have read yet.
fn title_and_head(view: &str) -> (String, Option<String>) {
    let v: serde_json::Value = serde_json::from_str(view).unwrap_or_default();
    let text = |k: &str| v[k].as_str().unwrap_or_default().trim().to_owned();
    (
        text("title"),
        Some(text("headRefOid")).filter(|h| !h.is_empty()),
    )
}

impl Registry {
    /// `url`, while the PR poll watches it.
    fn watched_pr(&self, url: &str) -> Result<WatchedPr> {
        self.watching
            .locked()
            .get(url)
            .ok_or_else(|| anyhow!("{} isn't a pull request the PR poll watches", pr_label(url)))
    }

    /// The running agent session whose pull request `url` is, the most recently active.
    fn pr_session(&self, url: &str) -> Option<Arc<Session>> {
        self.listed()
            .into_iter()
            .filter(|s| !s.exited() && s.runs_agent() && s.pr_url().as_deref() == Some(url))
            .max_by_key(|s| s.info().status.since_ms)
    }

    /// `ClientMsg::ReviewPr`.
    pub(crate) async fn review_pr(&self, url: String) -> Result<Reply> {
        let watched = self.watched_pr(&url)?;
        let session = self.pr_session(&url);
        let handoff = session.as_ref().and_then(|s| s.info().wrap);
        let dir = watched.project.clone();
        let u = url.clone();
        let read = self.watching.locked().at(&url).map(|(_, h)| h.to_owned());
        let (title, head, diff) = tokio::task::spawn_blocking(move || {
            let view = ["pr", "view", &u, "--json", "title,headRefOid"];
            let view = gh(&dir, &view, READ_TIMEOUT).unwrap_or_default();
            let (title, head) = title_and_head(&view);
            let diff = gh(&dir, &["pr", "diff", &u, "--color", "never"], READ_TIMEOUT);
            (title, head.or(read), diff)
        })
        .await?;
        let (files, omitted, diff_error) = match diff {
            Ok(patch) => {
                let mut files = review::parse(&patch);
                let omitted = review::budget(&mut files);
                (files, omitted, None)
            }
            Err(e) => (
                Vec::new(),
                0,
                Some(format!("couldn't read its diff: {e:#}")),
            ),
        };
        let proof = self.pr_proof(&url, watched.item, head.as_deref());
        Ok(Reply::PrReview {
            review: Box::new(PrReview {
                url,
                title,
                watched,
                handoff,
                session: session.map(|s| s.info().id),
                files,
                omitted,
                diff_error,
                proof,
            }),
        })
    }

    /// `ClientMsg::MergePr`: the user only. Merges with a merge commit and keeps
    /// the branch (`ship --merged` reads it), then waits on a pass of the poll, so
    /// the next PR in the run is shown with what this merge did to it.
    pub(crate) async fn merge_pr(
        self: &Arc<Self>,
        url: String,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        self.caller(peer).vouch("merging a pull request")?;
        let watched = self.watched_pr(&url)?;
        let label = pr_label(&url);
        let dir = watched.project.clone();
        let u = url.clone();
        tokio::task::spawn_blocking(move || {
            gh(&dir, &["pr", "merge", &u, "--merge"], MERGE_TIMEOUT)
        })
        .await?
        .with_context(|| format!("couldn't merge {label}"))?;
        tracing::info!("the user merged {url} from a review run");
        let text = if self.reread_prs(REREAD_WAIT).await {
            format!("merged {label}")
        } else {
            format!("merged {label}; the other PRs haven't been read again yet")
        };
        Ok(Reply::Text { text })
    }

    /// Asks the PR poll for a pass now and waits, up to `wait`, for one that began
    /// after this to end. Whether one did.
    async fn reread_prs(&self, wait: Duration) -> bool {
        let (begun, _) = {
            let mut w = self.watching.locked();
            w.mine.forget_views();
            w.passes()
        };
        self.poll_now.notify_one();
        let started = tokio::time::Instant::now();
        while started.elapsed() < wait {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if self.watching.locked().passes().1 > begun {
                return true;
            }
        }
        false
    }

    /// `ClientMsg::CommentPr`: the user only. Typed into the PR's session when
    /// it's between turns, saved for its next prompt when it's at work, and an
    /// ended session is resumed and told once it's up.
    pub(crate) async fn comment_pr(
        self: &Arc<Self>,
        url: String,
        text: String,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        self.caller(peer).vouch("a review comment")?;
        let text = text.trim();
        if text.is_empty() {
            bail!("the comment is empty");
        }
        let label = pr_label(&url);
        let prompt = comment_prompt(&url, text);
        if let Some(session) = self.pr_session(&url) {
            let name = session.info().name;
            let text = if session.resting() {
                session.prompt(&prompt);
                format!("sent to {name}")
            } else {
                session.merged_news(prompt);
                format!("{name} is busy: it hears it at its next prompt")
            };
            return Ok(Reply::Text { text });
        }
        let key = match self.history().await? {
            Reply::History { sessions } => sessions
                .into_iter()
                .filter(|p| p.entry.pr.as_deref() == Some(url.as_str()) && p.cannot.is_none())
                .max_by_key(|p| p.started_ms)
                .map(|p| p.entry.key),
            _ => None,
        };
        let Some(key) = key else {
            bail!("no session of {label} is running, and none can be resumed");
        };
        let (reply, _) = self.resume(&key, RESUME_SIZE, Vec::new(), "", None).await?;
        let Reply::Session { info } = reply else {
            bail!("couldn't resume its session");
        };
        let session = self.get(info.id)?;
        tokio::spawn(async move {
            tokio::time::sleep(RESUME_SETTLE).await;
            let started = tokio::time::Instant::now();
            while started.elapsed() < RESUME_WAIT {
                if session.exited() {
                    return;
                }
                let agent = session.agent_behind().is_some() && session.runs_agent();
                if agent && session.resting() {
                    session.prompt(&prompt);
                    return;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            session.merged_news(prompt);
        });
        Ok(Reply::Text {
            text: format!("resumed {}; it gets the comment once it's up", info.name),
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::context::{AS_CALLER, Caller};
    use std::path::{Path, PathBuf};

    /// A daemon's registry in a scratch folder, removed when it's dropped.
    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn registry(name: &str) -> (Arc<Registry>, Scratch) {
        let dir = std::env::temp_dir().join(format!("valk-{name}-{}", std::process::id()));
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
        (registry, Scratch(dir))
    }

    fn as_caller(agent: Option<&'static str>) {
        AS_CALLER.with(|c| {
            *c.borrow_mut() = Some(Box::new(move || Caller {
                agent: agent.map(str::to_owned),
                session: None,
                bridge: false,
                desktop: false,
            }))
        });
    }

    #[test]
    fn a_comment_names_the_pr_and_keeps_the_users_words() {
        let got = comment_prompt("https://github.com/o/r/pull/12", "split the test");
        assert_eq!(
            got,
            "The user reviewed PR #12 (https://github.com/o/r/pull/12) and commented: split the test"
        );
    }

    #[test]
    fn a_title_and_head_are_read_or_missing() {
        let got = title_and_head(r#"{"headRefOid":"9d03fa1","title":" Fix it "}"#);
        assert_eq!(got, ("Fix it".into(), Some("9d03fa1".into())));
        assert_eq!(title_and_head(""), (String::new(), None));
    }

    /// An agent can't merge or comment through the daemon: merging stays the
    /// user's keypress (ADR-0015), whatever the merge guard sees.
    #[tokio::test]
    async fn an_agent_can_neither_merge_nor_comment() {
        let (registry, _dir) = registry("review-run");
        as_caller(Some("claude"));
        let url = "https://github.com/o/r/pull/12".to_owned();
        let merged = registry.merge_pr(url.clone(), None).await.unwrap_err();
        assert!(
            format!("{merged:#}").contains("is for the user, not claude"),
            "{merged:#}"
        );
        let told = registry
            .comment_pr(url, "lgtm".into(), None)
            .await
            .unwrap_err();
        assert!(format!("{told:#}").contains("is for the user"), "{told:#}");
        AS_CALLER.with(|c| *c.borrow_mut() = None);
    }

    /// A comment goes to the PR's agent, not to a shell it opened there since
    /// (backlog #645).
    #[tokio::test]
    async fn a_comment_goes_to_the_agent_not_its_shell() {
        let (registry, dir) = registry("review-shell");
        as_caller(None);
        let url = "https://github.com/o/r/pull/12".to_owned();
        let spawn = |name: &str| {
            let spec = valkyrie_proto::SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                cwd: Some(dir.0.clone()),
                name: Some(name.into()),
                size: RESUME_SIZE,
                ..Default::default()
            };
            let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
                panic!("no session");
            };
            let s = registry.get(info.id).unwrap();
            s.driven_by("claude");
            s.saw_pr(valkyrie_context::lifecycle::PrSeen::Open {
                url: url.clone(),
                red: false,
                conflicts: false,
                green: true,
            });
            s
        };
        let agent = spawn("author");
        agent.as_agent("claude");
        std::thread::sleep(Duration::from_millis(5));
        let shell = spawn("shell");
        assert!(shell.info().status.since_ms > agent.info().status.since_ms);
        let said = registry
            .comment_pr(url.clone(), "split it".into(), None)
            .await
            .unwrap();
        assert!(matches!(&said, Reply::Text { text } if text == "sent to author"));
        // With the agent gone, the shell still isn't who hears it.
        registry.kill_session(agent.id).unwrap();
        for _ in 0..500 {
            if registry.pr_session(&url).is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(registry.pr_session(&url).is_none());
        shell.kill();
        AS_CALLER.with(|c| *c.borrow_mut() = None);
    }

    /// A PR the poll doesn't watch can't be read or merged: the daemon only acts
    /// in repositories it already knows.
    #[tokio::test]
    async fn only_a_watched_pr_is_read_or_merged() {
        let (registry, _dir) = registry("review-unwatched");
        as_caller(None);
        let url = "https://github.com/o/r/pull/7".to_owned();
        let read = registry.review_pr(url.clone()).await.unwrap_err();
        assert!(format!("{read:#}").contains("isn't a pull request the PR poll watches"));
        let merged = registry.merge_pr(url, None).await.unwrap_err();
        assert!(format!("{merged:#}").contains("PR #7 isn't"), "{merged:#}");
        AS_CALLER.with(|c| *c.borrow_mut() = None);
    }
}
