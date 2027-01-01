//! Docs (ADR-0021): the daemon writes and edits them for agents, with who and where
//! from worked out from the caller, and lets only the user move the folder.

use crate::Registry;
use crate::context::{Peer, now_secs};
use crate::lock::Locked;
use crate::session::Session;
use anyhow::{Result, bail};
use std::path::PathBuf;
use std::sync::Arc;
use valkyrie_context::docs::{Author, Deleted, Origin, PlanDraft, PlanSaved, Saved};
use valkyrie_proto::{DocKind, NewDoc, Reply, SessionId};

/// The user, writing from the web app. Vouched for, so not an agent; and not
/// the session `valk web` happens to run in, which would claim the edit.
fn you() -> Author {
    Author {
        by: "human".into(),
        ..Author::default()
    }
}

/// A save's reply, logged when it wrote.
fn saved_reply(saved: Saved, what: &str) -> Reply {
    match saved {
        Saved::Done(doc) => {
            tracing::info!(id = doc.id, path = doc.path, "{what}");
            Reply::DocSaved {
                doc: Box::new(doc),
                conflict: false,
            }
        }
        Saved::Conflict(doc) => Reply::DocSaved {
            doc: Box::new(doc),
            conflict: true,
        },
    }
}

impl Registry {
    /// Who is writing, from the connecting process: never from what it claims.
    fn author(&self, peer: Option<Peer>, cwd: Option<&std::path::Path>) -> Author {
        let caller = self.caller(peer);
        let session = caller.session.as_ref();
        Author {
            by: caller.agent.clone().unwrap_or_else(|| "human".into()),
            session: session.map(|s| s.info().name),
            conversation: session.and_then(|s| s.conversation()),
            commit: cwd.and_then(valkyrie_context::project::head),
            item: session
                .and_then(|s| self.item_of(s.info().id))
                .map(|i| i.id),
        }
    }

    pub(crate) fn write_doc(&self, new: NewDoc, peer: Option<Peer>) -> Result<Reply> {
        let author = self.author(peer, Some(&new.cwd));
        let doc = self.docs.locked().write(&new, &author, now_secs())?;
        tracing::info!(id = doc.id, path = doc.path, by = author.by, "doc written");
        // A plan waits on the user now (backlog #355).
        self.reclassify_all();
        Ok(Reply::Doc { doc: Box::new(doc) })
    }

    /// A plan the caller's agent wrote to its own plans folder, kept as a doc of
    /// its session (ADR-0021 item 11). Replies what the agent has to hear.
    pub(crate) fn save_plan(
        &self,
        draft: &PlanDraft,
        conversation: Option<&str>,
        stop: bool,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        let author = self.author(peer, Some(&draft.cwd));
        if author.by == "human" || author.session.is_none() {
            bail!("only a session's agent has plans to save: use `valk doc write`");
        }
        let said = |text: String| Ok(Reply::Text { text });
        // Another agent the session's one ran, a `claude -p` say.
        if let (Some(ours), Some(theirs)) = (&author.conversation, conversation)
            && ours != theirs
        {
            return said(String::new());
        }
        let saved = self.docs.locked().save_plan(draft, &author, now_secs())?;
        let (doc, text) = match saved {
            PlanSaved::Same => return said(String::new()),
            PlanSaved::Edited(id) => {
                tracing::info!(id, "plan not saved: its doc was edited");
                return said(format!(
                    "Not saved for the user: doc {id}, the copy of this plan they read, was edited \
                     since you last saw it. Run `valk doc read {id}`, fold those edits into {}, and \
                     write it again.",
                    draft.path
                ));
            }
            PlanSaved::Written(doc) => {
                let text = match stop {
                    true => String::new(),
                    false => format!(
                        "Valkyrie saved this plan as doc {}, where the user reads and comments on \
                         it. Writing the file again updates the doc, so don't also save it with \
                         `valk doc write`.",
                        doc.id
                    ),
                };
                (doc, text)
            }
            PlanSaved::Updated(doc) => {
                self.answers_comments(doc.id, &author);
                (doc, String::new())
            }
            PlanSaved::Superseded { approved, doc } => {
                let text = format!(
                    "The user approved this plan as doc {approved}, which stays as it was. What you \
                     wrote to {} since is saved as doc {}, which they haven't approved: tell them \
                     what changed, and don't build from it until they approve it.",
                    draft.path, doc.id
                );
                (doc, text)
            }
        };
        tracing::info!(id = doc.id, path = doc.path, by = author.by, "plan saved");
        // A plan waits on the user now (backlog #355).
        self.reclassify_all();
        said(text)
    }

    pub(crate) fn read_doc(&self, which: &str, peer: Option<Peer>) -> Result<Reply> {
        let conversation = self.caller(peer).session.and_then(|s| s.conversation());
        let mut docs = self.docs.locked();
        let doc = docs.read(which)?;
        if let Err(e) = docs.agent_knows(&doc, conversation.as_deref()) {
            tracing::warn!(id = doc.id, "doc read: {e:#}");
        }
        Ok(Reply::Doc { doc: Box::new(doc) })
    }

    pub(crate) fn edit_doc(
        &self,
        id: u32,
        base: &str,
        body: &str,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        let author = self.author(peer, None);
        let doc = self
            .docs
            .locked()
            .edit(id, base, body, &author, now_secs())?;
        tracing::info!(id, path = doc.path, by = author.by, "doc edited");
        self.answers_comments(id, &author);
        let known = author.conversation.as_deref();
        if let Err(e) = self.docs.locked().agent_knows(&doc, known) {
            tracing::warn!(id, "doc edit: {e:#}");
        }
        // A revised plan waits on the user again (backlog #774).
        self.reclassify_all();
        Ok(Reply::Doc { doc: Box::new(doc) })
    }

    /// An edit by the session a comment was told to answers it.
    fn answers_comments(&self, id: u32, author: &Author) {
        if author.session.is_none() && author.conversation.is_none() {
            return;
        }
        let docs = self.docs.locked();
        match docs.comments().edited_by(
            id,
            author.session.as_deref(),
            author.conversation.as_deref(),
            now_secs(),
        ) {
            Ok(0) => {}
            Ok(n) => tracing::info!(id, n, "doc comments answered"),
            Err(e) => tracing::warn!(id, "doc comments: {e:#}"),
        }
    }

    /// The user's save from the web app's editor. Only a human
    /// saves this way; agents edit by id with a base hash (`edit_doc`).
    pub(crate) fn save_doc(
        &self,
        key: &str,
        base: &str,
        body: &str,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        self.vouch(peer, "saving a doc")?;
        let author = you();
        let saved = self
            .docs
            .locked()
            .save_body(key, base, body, &author, now_secs())?;
        Ok(saved_reply(saved, "doc saved"))
    }

    /// A doc's past versions, and one's text when asked.
    pub(crate) fn doc_history(&self, key: &str, version: Option<&str>) -> Result<Reply> {
        let mut docs = self.docs.locked();
        let versions = docs.versions(key)?;
        let text = version.map(|v| docs.version_text(key, v)).transpose()?;
        Ok(Reply::DocHistory { versions, text })
    }

    /// The user puts a past version back.
    pub(crate) fn restore_doc(
        &self,
        key: &str,
        base: &str,
        version: &str,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        self.vouch(peer, "restoring a doc")?;
        let author = you();
        let saved = self
            .docs
            .locked()
            .restore(key, base, version, &author, now_secs())?;
        Ok(saved_reply(saved, "doc restored"))
    }

    /// The user deletes a doc; the daemon never does on its own (ADR-0021 §4).
    pub(crate) fn delete_doc(&self, key: &str, base: &str, peer: Option<Peer>) -> Result<Reply> {
        self.vouch(peer, "deleting a doc")?;
        match self.docs.locked().delete(key, base, now_secs())? {
            Deleted::Done(token) => {
                tracing::info!(key, token, "doc deleted");
                Ok(Reply::DocDeleted { token })
            }
            Deleted::Conflict(doc) => Ok(Reply::DocSaved {
                doc,
                conflict: true,
            }),
        }
    }

    /// The docs the user deleted that can still be put back.
    pub(crate) fn deleted_docs(&self) -> Result<Reply> {
        Ok(Reply::DeletedDocs {
            docs: self.docs.locked().deleted(),
        })
    }

    /// Puts a doc the user deleted back.
    pub(crate) fn undelete_doc(&self, token: &str, peer: Option<Peer>) -> Result<Reply> {
        self.vouch(peer, "putting back a deleted doc")?;
        let doc = self.docs.locked().undelete(token)?;
        tracing::info!(token, path = doc.path, "doc put back");
        Ok(Reply::Doc { doc: Box::new(doc) })
    }

    /// The comments on the doc with this key; none on one without a `valk-id`.
    pub(crate) fn doc_comments(&self, key: &str) -> Result<Reply> {
        let mut docs = self.docs.locked();
        let id = docs.open(key)?.id;
        let comments = match id {
            0 => Vec::new(),
            id => docs.comments().list(id),
        };
        Ok(Reply::DocComments { comments, to: None })
    }

    /// The user's comment on a doc. Only a human comments. If the
    /// session that wrote the doc is still running, it hears it at its next
    /// prompt; otherwise the comment stays open on the doc.
    pub(crate) fn comment_doc(
        &self,
        key: &str,
        quote: Option<&str>,
        text: &str,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        self.vouch(peer, "commenting on a doc")?;
        let (comments, to) = self.add_comment(key, quote, text, None)?;
        // An approving comment approves the plan (backlog #355), and so ends an ask.
        self.reclassify_all();
        let items = self.backlog.locked().load();
        self.settle_asks(&items);
        Ok(Reply::DocComments { comments, to })
    }

    /// `comment_doc`, from the user already. `seen`: the hash of the doc they read,
    /// refused where it's another by now; its agent then hears of it as the answer to
    /// what it asked (backlog #745), not as a comment.
    pub(crate) fn add_comment(
        &self,
        key: &str,
        quote: Option<&str>,
        text: &str,
        seen: Option<&str>,
    ) -> Result<(Vec<valkyrie_proto::DocComment>, Option<String>)> {
        let mut docs = self.docs.locked();
        if let Some(seen) = seen
            && docs.open(key)?.hash.as_deref() != Some(seen)
        {
            bail!("doc {key} changed since you read it: read it again");
        }
        let origin = docs.origin(key)?;
        let comment = docs.comments().add(origin.id, quote, text, now_secs())?;
        let to = self.author_session(&origin);
        match &to {
            Some(s) if seen.is_some() => {
                let (name, conversation) = (s.info().name, s.conversation());
                let conversation = conversation.as_deref();
                (docs.comments()).sent(origin.id, comment.id, &name, conversation, now_secs())?;
            }
            Some(s) => s.doc_commented(origin.id, comment.id),
            None => {}
        }
        let to = to.map(|s| s.info().name);
        tracing::info!(doc = origin.id, comment = comment.id, to, "doc commented");
        let comments = docs.comments().list(origin.id);
        Ok((comments, to))
    }

    /// The user closes a comment.
    pub(crate) fn resolve_comment(
        &self,
        key: &str,
        comment: u32,
        peer: Option<Peer>,
    ) -> Result<Reply> {
        self.vouch(peer, "closing a doc comment")?;
        let mut docs = self.docs.locked();
        let origin = docs.origin(key)?;
        docs.comments().resolve(origin.id, comment, now_secs())?;
        Ok(Reply::DocComments {
            comments: docs.comments().list(origin.id),
            to: None,
        })
    }

    /// The running session that wrote a doc: by its agent's conversation, or by
    /// the session's name when the doc has none. Only Claude's for now; Codex's
    /// prompt hook comes later (ADR-0021, Not now).
    fn author_session(&self, origin: &Origin) -> Option<Arc<Session>> {
        if origin.by == "human" {
            return None;
        }
        self.listed()
            .into_iter()
            .filter(|s| !s.exited() && s.agent_behind().as_deref() == Some("claude"))
            .find(|s| match (&origin.conversation, &origin.session) {
                (Some(conversation), _) => s.conversation().as_ref() == Some(conversation),
                (None, Some(name)) => s.info().name == *name,
                (None, None) => false,
            })
    }

    /// What `session`'s agent is told of comments the user left on its docs
    /// since its last prompt, one line each. Each is marked sent; one the user
    /// closed meanwhile is skipped.
    pub(crate) fn comments_for(&self, session: &Session) -> Vec<String> {
        let queued = session.take_comments();
        if queued.is_empty() {
            return Vec::new();
        }
        let name = session.info().name;
        let conversation = session.conversation();
        let mut docs = self.docs.locked();
        let comments = docs.comments();
        let now = now_secs();
        queued
            .into_iter()
            .filter_map(|(doc, id)| {
                let comment = comments.open_one(doc, id)?;
                let origin = docs.origin(&doc.to_string()).ok()?;
                let approved = origin.kind == DocKind::Plan && docs.approved(doc);
                if let Err(e) = comments.sent(doc, id, &name, conversation.as_deref(), now) {
                    tracing::warn!(doc, id, "doc comment: {e:#}");
                }
                Some(valkyrie_context::comments::told(
                    doc,
                    &origin.title,
                    &comment,
                    approved,
                    "valk",
                ))
            })
            .collect()
    }

    /// The web app's read: by the key a list gave out, writing nothing.
    pub(crate) fn open_doc(&self, key: &str) -> Result<Reply> {
        let doc = self.docs.locked().open(key)?;
        Ok(Reply::Doc { doc: Box::new(doc) })
    }

    pub(crate) fn docs(&self, count_only: bool, session: Option<SessionId>) -> Result<Reply> {
        let writer = match session {
            Some(id) => {
                let s = self.get(id)?;
                let info = s.info();
                Some(valkyrie_context::docs::Writer {
                    name: info.name,
                    conversation: s.conversation(),
                    since: info.created_unix,
                })
            }
            None => None,
        };
        let mut docs = self.docs.locked();
        let at = now_secs();
        if let Some(writer) = writer {
            let list = docs.written_by(&writer)?;
            return Ok(Reply::Docs {
                unread: valkyrie_context::docs::Docs::unread(&list),
                docs: list,
                root: docs.root(),
                at,
            });
        }
        if count_only {
            return Ok(Reply::Docs {
                unread: docs.unread_count()?,
                docs: Vec::new(),
                root: docs.root(),
                at,
            });
        }
        let list = docs.list()?;
        Ok(Reply::Docs {
            unread: valkyrie_context::docs::Docs::unread(&list),
            docs: list,
            root: docs.root(),
            at,
        })
    }

    /// The user opened the Docs list: what agents wrote until now counts as read.
    pub(crate) fn docs_seen(&self, at: u64, peer: Option<Peer>) -> Result<Reply> {
        self.vouch(peer, "marking docs read")?;
        self.docs.locked().seen(at, now_secs())?;
        Ok(Reply::Done)
    }

    /// Where docs go. Setting it is the user's (ADR-0021 §1): an agent that could
    /// aim it at `~/.ssh` would have the web app serve it.
    pub(crate) fn docs_root(&self, root: Option<PathBuf>, peer: Option<Peer>) -> Result<Reply> {
        let mut docs = self.docs.locked();
        let Some(root) = root else {
            let how = if docs.root_is_set() {
                ""
            } else {
                " (the default)"
            };
            return Ok(Reply::Text {
                text: format!("{}{how}", docs.root().display()),
            });
        };
        self.vouch(peer, "moving the docs folder")?;
        let root = (!root.as_os_str().is_empty()).then_some(root);
        let set = docs.set_root(root.as_deref())?;
        tracing::info!(root = %set.display(), "docs folder set");
        Ok(Reply::Text {
            text: set.display().to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{AS_CALLER, Caller};
    use valkyrie_proto::{CommentState, Size, SpawnSpec};

    fn as_caller(agent: Option<&str>, session: Option<Arc<Session>>) {
        let agent = agent.map(str::to_string);
        AS_CALLER.with(|c| {
            *c.borrow_mut() = Some(Box::new(move || Caller {
                agent: agent.clone(),
                session: session.clone(),
                bridge: false,
                desktop: false,
            }))
        });
    }

    fn states(reply: Result<Reply>) -> Vec<CommentState> {
        match reply.unwrap() {
            Reply::DocComments { comments, .. } => comments.iter().map(|c| c.state).collect(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_comment_reaches_the_session_that_wrote_the_doc_once_and_its_edit_answers_it() {
        let dir =
            std::env::temp_dir().join(format!("valkyrie-doc-comments-{}", std::process::id()));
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
        let spawn = |conversation: &str| {
            let spec = SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                cwd: Some(dir.clone()),
                name: None,
                size: Size { cols: 40, rows: 10 },
                env: Vec::new(),
                worktree: None,
                hidden: false,
                ..Default::default()
            };
            let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
                panic!("no session");
            };
            let session = registry.get(info.id).unwrap();
            session.driven_by("claude");
            session.set_conversation(Some(conversation.into()));
            session
        };
        let (author, other) = (spawn("conv-a"), spawn("conv-b"));

        as_caller(Some("claude"), Some(author.clone()));
        let new = NewDoc {
            cwd: dir.clone(),
            title: "Release plan".into(),
            kind: DocKind::Plan,
            global: true,
            body: "# Plan\n\nShip it Friday.\n".into(),
        };
        let Reply::Doc { doc } = registry.write_doc(new, None).unwrap() else {
            panic!("no doc");
        };
        let key = doc.id.to_string();

        // Only a human comments.
        let refused = registry.comment_doc(&key, None, "from an agent", None);
        assert!(
            refused.is_err_and(|e| e.to_string().contains("is for the user")),
            "an agent commented"
        );

        as_caller(None, None);
        let Reply::DocComments { comments, to } = registry
            .comment_doc(&key, Some("Ship it Friday."), "make it Monday", None)
            .unwrap()
        else {
            panic!("no comments");
        };
        assert_eq!(comments[0].state, CommentState::Open);
        assert_eq!(to, Some(author.info().name), "not queued to the author");
        assert!(
            registry.comments_for(&other).is_empty(),
            "told another session"
        );
        let told = registry.comments_for(&author);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(
            told[0].starts_with("The user commented on your doc “Release plan”")
                && told[0].contains("about “Ship it Friday.”: make it Monday")
                && told[0].contains(&format!("valk doc edit {key} --base")),
            "{}",
            told[0]
        );
        assert!(registry.comments_for(&author).is_empty(), "told twice");
        assert_eq!(states(registry.doc_comments(&key)), [CommentState::Sent]);

        // Another session's edit isn't the answer; the author's is.
        as_caller(Some("claude"), Some(other.clone()));
        let Reply::Doc { doc } = registry
            .edit_doc(
                doc.id,
                doc.hash.as_deref().unwrap(),
                "# Plan\n\nShip it Friday!\n",
                None,
            )
            .unwrap()
        else {
            panic!("no doc");
        };
        assert_eq!(states(registry.doc_comments(&key)), [CommentState::Sent]);
        as_caller(Some("claude"), Some(author.clone()));
        registry
            .edit_doc(
                doc.id,
                doc.hash.as_deref().unwrap(),
                "# Plan\n\nShip it Monday.\n",
                None,
            )
            .unwrap();
        assert_eq!(
            states(registry.doc_comments(&key)),
            [CommentState::Answered]
        );

        // With nobody running the conversation that wrote it, a comment stays open;
        // the user can close it.
        author.set_conversation(Some("conv-later".into()));
        as_caller(None, None);
        let said = states(registry.comment_doc(&key, None, "and the changelog?", None));
        assert_eq!(said, [CommentState::Answered, CommentState::Open]);
        assert!(registry.comments_for(&author).is_empty());
        as_caller(Some("claude"), Some(author.clone()));
        assert!(
            registry.resolve_comment(&key, 2, None).is_err(),
            "an agent closed it"
        );
        as_caller(None, None);
        let said = states(registry.resolve_comment(&key, 2, None));
        assert_eq!(said, [CommentState::Answered, CommentState::Resolved]);

        AS_CALLER.with(|c| *c.borrow_mut() = None);
        author.kill();
        other.kill();
        // On Windows a killed session can still hold its files a moment (#113).
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Backlog #714: a plan its agent wrote to its own folder is a doc of the
    /// session, and only that session's agent can save one.
    #[tokio::test]
    async fn a_plan_draft_is_a_doc_of_its_session() {
        let dir = std::env::temp_dir().join(format!("valkyrie-plan-draft-{}", std::process::id()));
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
        let spec = SpawnSpec {
            command: vec!["sleep".into(), "30".into()],
            cwd: Some(dir.clone()),
            size: Size { cols: 40, rows: 10 },
            ..Default::default()
        };
        let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
            panic!("no session");
        };
        let session = registry.get(info.id).unwrap();
        session.driven_by("claude");
        session.set_conversation(Some("conv-a".into()));
        let save = |body: &str, conversation: &str, stop: bool| {
            let draft = PlanDraft {
                path: "/plans/conv-a-drafts/plan-for-review.md".into(),
                cwd: dir.clone(),
                body: body.into(),
            };
            match registry.save_plan(&draft, Some(conversation), stop, None) {
                Ok(Reply::Text { text }) => text,
                other => panic!("{other:?}"),
            }
        };
        let listed = || match registry.docs(false, Some(info.id)).unwrap() {
            Reply::Docs { docs, .. } => docs,
            other => panic!("{other:?}"),
        };

        // The user has `valk doc write`.
        as_caller(None, Some(session.clone()));
        let draft = PlanDraft {
            path: "/p.md".into(),
            cwd: dir.clone(),
            body: "x".into(),
        };
        assert!(registry.save_plan(&draft, None, false, None).is_err());

        as_caller(Some("claude"), Some(session.clone()));
        // A `claude -p` the agent ran has another conversation.
        assert_eq!(save("# Nested\n", "conv-z", false), "");
        assert!(listed().is_empty());

        let said = save("# The plan\n\none\n", "conv-a", false);
        assert!(said.contains("saved this plan as doc 1"), "{said}");
        let docs = listed();
        assert_eq!(docs.len(), 1);
        assert_eq!(
            (docs[0].title.as_str(), docs[0].kind),
            ("The plan", DocKind::Plan)
        );

        // A rewrite answers the comment that asked for it.
        as_caller(None, None);
        registry.comment_doc("1", None, "add two", None).unwrap();
        registry.comments_for(&session);
        as_caller(Some("claude"), Some(session.clone()));
        assert_eq!(save("# The plan\n\ntwo\n", "conv-a", true), "");
        assert_eq!(states(registry.doc_comments("1")), [CommentState::Answered]);

        // The user's edit stands until the agent reads it.
        as_caller(None, None);
        let Reply::Doc { doc } = registry.open_doc("1").unwrap() else {
            panic!("no doc");
        };
        let base = doc.hash.unwrap();
        registry.save_doc("1", &base, "mine\n", None).unwrap();
        as_caller(Some("claude"), Some(session.clone()));
        let said = save("# The plan\n\nthree\n", "conv-a", true);
        assert!(said.contains("Run `valk doc read 1`"), "{said}");
        registry.read_doc("1", None).unwrap();
        assert_eq!(save("# The plan\n\nmine, three\n", "conv-a", false), "");

        // Approved: that doc stays, and the agent is told, as a turn ends too.
        as_caller(None, None);
        registry.comment_doc("1", None, "lgtm", None).unwrap();
        as_caller(Some("claude"), Some(session.clone()));
        let said = save("# Next\n", "conv-a", true);
        assert!(
            said.contains("as doc 1, which stays") && said.contains("as doc 2"),
            "{said}"
        );
        let plans = registry.plans_of(&session);
        let approved = |id| plans.iter().find(|p| p.id == id).unwrap().approved;
        assert!(approved(1) && !approved(2));

        AS_CALLER.with(|c| *c.borrow_mut() = None);
        session.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Backlog #774: a plan revised after the user's reply waits on them again, by
    /// either way an agent revises one; ticking its steps off doesn't ask.
    #[tokio::test]
    async fn a_revised_plan_asks_for_approval_again() {
        let dir =
            std::env::temp_dir().join(format!("valkyrie-plan-revised-{}", std::process::id()));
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
        let spec = SpawnSpec {
            command: vec!["sleep".into(), "30".into()],
            cwd: Some(dir.clone()),
            size: Size { cols: 40, rows: 10 },
            ..Default::default()
        };
        let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
            panic!("no session");
        };
        let session = registry.get(info.id).unwrap();
        session.driven_by("claude");
        session.set_conversation(Some("conv-a".into()));
        as_caller(Some("claude"), Some(session.clone()));
        let line = || session.info().work.map(|w| w.line);
        let asks = |id: u32| Some(format!("you: approve plan (doc {id})"));
        // The user replies in the chat. Docs are dated to the second, so what
        // comes after is in a later one.
        let mut sent = 0;
        let mut reply = || {
            sent += 1;
            let prompt = serde_json::json!({
                "hook_event_name": "UserPromptSubmit", "prompt": "change step two"
            });
            session.hook("claude", sent, prompt);
            let at = now_secs();
            while now_secs() == at {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            registry.reclassify_all();
        };
        let edit = |id: u32, body: &str| {
            let Reply::Doc { doc } = registry.read_doc(&id.to_string(), None).unwrap() else {
                panic!("no doc");
            };
            registry
                .edit_doc(id, &doc.hash.unwrap(), body, None)
                .unwrap();
        };
        let draft = |body: &str| {
            let draft = PlanDraft {
                path: "/plans/conv-a.md".into(),
                cwd: dir.clone(),
                body: body.into(),
            };
            registry
                .save_plan(&draft, Some("conv-a"), false, None)
                .unwrap();
        };

        // As a draft in the agent's own folder.
        draft("# Plan\n\n- [ ] one\n- [ ] two\n");
        assert_eq!(line(), asks(1));
        reply();
        assert_eq!(line(), None, "answered in the chat");
        draft("# Plan\n\n- [ ] one\n- [ ] two, smaller\n");
        assert_eq!(line(), asks(1), "revised as a draft");

        // Backlog #796: wrapped up without naming the plan, it still asks.
        session.set_wrap(Some(valkyrie_proto::Wrap {
            done: "Revised the plan".into(),
            ..Default::default()
        }));
        registry.reclassify(&session);
        let work = session.info().work.unwrap();
        assert_eq!(work.line, "you: approve plan (doc 1) · Revised the plan");
        assert_eq!(work.you, ["approve plan (doc 1)"]);
        session.set_wrap(None);

        // With `valk doc edit`.
        reply();
        assert_eq!(line(), None);
        edit(1, "# Plan\n\n- [ ] one\n- [ ] two, smaller still\n");
        assert_eq!(line(), asks(1), "revised with `valk doc edit`");

        // Told to go ahead, it ticks a step off: nothing new to approve.
        reply();
        edit(1, "# Plan\n\n- [x] one\n- [ ] two, smaller still\n");
        registry.reclassify_all();
        assert_eq!(line(), None, "only ticked off");
        // A revision after the tick still asks, and a tick after that doesn't
        // take the ask away.
        edit(1, "# Plan\n\n- [x] one\n- [ ] two\n- [ ] three\n");
        edit(1, "# Plan\n\n- [x] one\n- [x] two\n- [ ] three\n");
        assert_eq!(line(), asks(1));

        // The user's own edit asks them nothing.
        reply();
        as_caller(None, None);
        edit(1, "# Plan\n\nmine\n");
        registry.reclassify_all();
        assert_eq!(line(), None, "the user's edit");

        AS_CALLER.with(|c| *c.borrow_mut() = None);
        session.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Backlog #364: once the user approves a plan, the pieces its session files
    /// under the plan's item come in accepted, up to the cap; the rest of what
    /// agents file stays a proposal.
    #[tokio::test]
    async fn pieces_filed_under_an_approved_plan_come_in_accepted() {
        use valkyrie_context::lifecycle::PLAN_PIECES;
        use valkyrie_proto::{ItemStatus, NewItem};
        let dir = std::env::temp_dir().join(format!("valkyrie-plan-accept-{}", std::process::id()));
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
        let spawn = |conversation: &str| {
            let spec = SpawnSpec {
                command: vec!["sleep".into(), "30".into()],
                cwd: Some(dir.clone()),
                name: None,
                size: Size { cols: 40, rows: 10 },
                env: Vec::new(),
                worktree: None,
                hidden: false,
                ..Default::default()
            };
            let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
                panic!("no session");
            };
            let session = registry.get(info.id).unwrap();
            session.driven_by("claude");
            session.set_conversation(Some(conversation.into()));
            session
        };
        let (author, other) = (spawn("conv-a"), spawn("conv-b"));
        let add = |title: &str, parent: Option<u32>| {
            let new = NewItem {
                title: title.into(),
                parent,
                ..Default::default()
            };
            match registry.add_item(&new, None, None).unwrap() {
                Reply::Item { item, .. } => *item,
                other => panic!("{other:?}"),
            }
        };

        // The user's item, which the author takes and plans.
        as_caller(None, None);
        let umbrella = add("umbrella", None).id;
        let elsewhere = add("elsewhere", None).id;
        as_caller(Some("claude"), Some(author.clone()));
        registry
            .take_item(umbrella, None, None, None, false, None)
            .await
            .unwrap();
        let new = NewDoc {
            cwd: dir.clone(),
            title: "Umbrella plan".into(),
            kind: DocKind::Plan,
            global: true,
            body: "# Plan\n\nThree pieces.\n".into(),
        };
        let Reply::Doc { doc } = registry.write_doc(new, None).unwrap() else {
            panic!("no doc");
        };
        assert_eq!(doc.item, Some(umbrella));

        // Before the user approves it, a piece is a proposal.
        let early = add("early", Some(umbrella));
        assert_eq!((early.status, early.via_plan), (ItemStatus::Proposed, None));
        // Nor does feedback that opens like an approval approve it (#407).
        as_caller(None, None);
        registry
            .comment_doc(&doc.id.to_string(), None, "great, but split step 3", None)
            .unwrap();
        as_caller(Some("claude"), Some(author.clone()));
        let held = add("held", Some(umbrella));
        assert_eq!((held.status, held.via_plan), (ItemStatus::Proposed, None));
        as_caller(None, None);
        registry
            .comment_doc(&doc.id.to_string(), None, "lgtm", None)
            .unwrap();

        as_caller(Some("claude"), Some(author.clone()));
        let piece = add("piece", Some(umbrella));
        assert_eq!(
            (piece.status, piece.via_plan),
            (ItemStatus::Open, Some(doc.id))
        );
        // A side find, or a piece of another item, stays a proposal.
        assert_eq!(add("side find", None).status, ItemStatus::Proposed);
        assert_eq!(
            add("other piece", Some(elsewhere)).status,
            ItemStatus::Proposed
        );
        // So does another session's piece of the same item.
        as_caller(Some("claude"), Some(other.clone()));
        assert_eq!(add("not mine", Some(umbrella)).status, ItemStatus::Proposed);

        // Past the cap, pieces fall back to proposals.
        as_caller(Some("claude"), Some(author.clone()));
        for n in 1..PLAN_PIECES {
            assert_eq!(
                add(&format!("piece {n}"), Some(umbrella)).status,
                ItemStatus::Open
            );
        }
        let over = add("one too many", Some(umbrella));
        assert_eq!((over.status, over.via_plan), (ItemStatus::Proposed, None));

        AS_CALLER.with(|c| *c.borrow_mut() = None);
        author.kill();
        other.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Backlog #773: approval was for the text the user read, so no agent edits
    /// an approved plan; the user still can.
    #[test]
    fn an_agent_cant_edit_a_plan_the_user_approved() {
        let dir =
            std::env::temp_dir().join(format!("valkyrie-plan-approved-{}", std::process::id()));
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
        let write = |kind: DocKind| {
            let new = NewDoc {
                cwd: dir.clone(),
                title: format!("A {kind:?}"),
                kind,
                global: true,
                body: "one\n".into(),
            };
            match registry.write_doc(new, None).unwrap() {
                Reply::Doc { doc } => doc.id,
                other => panic!("{other:?}"),
            }
        };
        let read = |id: u32| match registry.read_doc(&id.to_string(), None).unwrap() {
            Reply::Doc { doc } => (doc.hash.unwrap(), doc.text.unwrap()),
            other => panic!("{other:?}"),
        };
        let edit = |id: u32, body: &str| registry.edit_doc(id, &read(id).0, body, None);
        let comment = |id: u32, text: &str| {
            as_caller(None, None);
            registry
                .comment_doc(&id.to_string(), None, text, None)
                .unwrap();
            as_caller(Some("claude"), None);
        };

        as_caller(Some("claude"), None);
        let (plan, note) = (write(DocKind::Plan), write(DocKind::Note));
        // Feedback asks for an edit.
        comment(plan, "great, but add two");
        edit(plan, "one, two\n").unwrap();

        comment(plan, "lgtm");
        let approved = read(plan);
        let refused = edit(plan, "three\n");
        assert!(
            refused.as_ref().is_err_and(|e| {
                let e = e.to_string();
                e.contains("approved") && e.contains("valk doc write")
            }),
            "{refused:?}"
        );
        assert_eq!(read(plan), approved);

        // Only a plan is approved: praise on a note doesn't lock it.
        comment(note, "great");
        edit(note, "two\n").unwrap();

        as_caller(None, None);
        edit(plan, "the user's\n").unwrap();

        AS_CALLER.with(|c| *c.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_comment_the_user_closed_before_the_prompt_isnt_told() {
        let dir = std::env::temp_dir().join(format!("valkyrie-doc-closed-{}", std::process::id()));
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
        let spec = SpawnSpec {
            command: vec!["sleep".into(), "30".into()],
            cwd: Some(dir.clone()),
            name: None,
            size: Size { cols: 40, rows: 10 },
            env: Vec::new(),
            worktree: None,
            hidden: false,
            ..Default::default()
        };
        let Reply::Session { info } = crate::spawn(&registry, spec).unwrap() else {
            panic!("no session");
        };
        let author = registry.get(info.id).unwrap();
        author.driven_by("claude");
        author.set_conversation(Some("conv-a".into()));
        as_caller(Some("claude"), Some(author.clone()));
        let new = NewDoc {
            cwd: dir.clone(),
            title: "Notes".into(),
            kind: DocKind::Note,
            global: true,
            body: "Some notes.\n".into(),
        };
        let Reply::Doc { doc } = registry.write_doc(new, None).unwrap() else {
            panic!("no doc");
        };
        let key = doc.id.to_string();
        as_caller(None, None);
        registry.comment_doc(&key, None, "oops", None).unwrap();
        registry.resolve_comment(&key, 1, None).unwrap();
        assert!(
            registry.comments_for(&author).is_empty(),
            "told a closed comment"
        );
        AS_CALLER.with(|c| *c.borrow_mut() = None);
        author.kill();
        // On Windows a killed session can still hold its files a moment (#113).
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_user_saves_restores_and_deletes_from_the_web_app() {
        let dir = std::env::temp_dir().join(format!("valkyrie-doc-edit-{}", std::process::id()));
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
        as_caller(Some("claude"), None);
        let new = NewDoc {
            cwd: dir.clone(),
            title: "Notes".into(),
            kind: DocKind::Note,
            global: true,
            body: "first\n".into(),
        };
        let Reply::Doc { doc } = registry.write_doc(new, None).unwrap() else {
            panic!("no doc");
        };
        let (key, base) = (doc.id.to_string(), doc.hash.clone().unwrap());
        for refused in [
            registry.save_doc(&key, &base, "agent\n", None),
            registry.restore_doc(&key, &base, "1", None),
            registry.delete_doc(&key, &base, None),
            registry.undelete_doc("1", None),
        ] {
            assert!(
                refused.is_err_and(|e| e.to_string().contains("is for the user")),
                "an agent got through"
            );
        }

        as_caller(None, None);
        let Reply::DocSaved { doc, conflict } =
            registry.save_doc(&key, &base, "mine\n", None).unwrap()
        else {
            panic!("no save");
        };
        assert!(!conflict);
        assert!(
            doc.edited.iter().any(|e| e.starts_with("human, ")),
            "{:?}",
            doc.edited
        );
        // The stale hash is now a conflict, with what's on disk.
        let Reply::DocSaved { doc: now, conflict } =
            registry.save_doc(&key, &base, "again\n", None).unwrap()
        else {
            panic!("no save");
        };
        assert!(conflict);
        assert_eq!(now.hash, doc.hash);

        let Reply::DocHistory { versions, text } = registry.doc_history(&key, None).unwrap() else {
            panic!("no history");
        };
        assert_eq!(versions.len(), 1);
        assert!(text.is_none());
        let Reply::DocSaved { doc, conflict } = registry
            .restore_doc(
                &key,
                doc.hash.as_deref().unwrap(),
                &versions[0].version,
                None,
            )
            .unwrap()
        else {
            panic!("no restore");
        };
        assert!(!conflict);
        assert!(doc.text.unwrap().ends_with("first\n"));

        let Reply::DocDeleted { token } = registry
            .delete_doc(&key, doc.hash.as_deref().unwrap(), None)
            .unwrap()
        else {
            panic!("no delete");
        };
        let Reply::Doc { doc: back } = registry.undelete_doc(&token, None).unwrap() else {
            panic!("not put back");
        };
        assert_eq!(back.key, key);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
