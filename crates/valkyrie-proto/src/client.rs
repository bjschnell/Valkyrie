//! Async daemon client: request/response matching plus a stream of server pushes.

use crate::codec::{Frame, read_message, write_frame};
use crate::{
    ClientBuild, ClientMsg, ConnectedClient, NoticeSound, Reply, ReqId, ServerMsg, SessionId,
    SessionInfo, Size, SpawnSpec, TermColors,
};
use anyhow::{Result, anyhow, bail};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot};

type Pending = Arc<Mutex<HashMap<ReqId, oneshot::Sender<ServerMsg>>>>;

#[derive(Clone)]
pub struct Client {
    out: mpsc::UnboundedSender<ClientMsg>,
    pending: Pending,
    closed: Arc<AtomicBool>,
    next: Arc<AtomicU64>,
    /// The daemon runs as this user, so the binary its `Hello` names may be run.
    same_user: bool,
}

/// Screen and image pushes held for a consumer that isn't reading (a TUI whose
/// terminal stalled, e.g. over SSH from a sleeping laptop). Past this, newer ones are
/// dropped and `Pushes::take_lagged` says to fetch a fresh snapshot instead. The
/// connection keeps being read either way, so replies still arrive.
const SCREEN_BACKLOG: usize = 1024;

/// Server-pushed messages (`Screen`, `Exited`, `Queue`). Closes when the connection drops.
pub struct Pushes {
    rx: mpsc::UnboundedReceiver<ServerMsg>,
    lag: Arc<Lag>,
}

#[derive(Default)]
struct Lag {
    /// Screen and image pushes sent but not yet received.
    held: AtomicUsize,
    dropped: AtomicBool,
}

/// Pushes that only make sense in order on top of the screen before them.
fn is_screen(msg: &ServerMsg) -> bool {
    matches!(msg, ServerMsg::Screen { .. } | ServerMsg::Graphics { .. })
}

impl Pushes {
    pub async fn recv(&mut self) -> Option<ServerMsg> {
        let msg = self.rx.recv().await?;
        Some(self.received(msg))
    }

    pub fn try_recv(&mut self) -> Result<ServerMsg, mpsc::error::TryRecvError> {
        self.rx.try_recv().map(|msg| self.received(msg))
    }

    /// Whether screen pushes were dropped since the last call: the attached screen is
    /// stale until re-attached (which sends a fresh snapshot).
    pub fn take_lagged(&self) -> bool {
        self.lag.dropped.swap(false, Ordering::SeqCst)
    }

    fn received(&self, msg: ServerMsg) -> ServerMsg {
        if is_screen(&msg) {
            self.lag.held.fetch_sub(1, Ordering::SeqCst);
        }
        msg
    }
}

/// What `Hello` tells about the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonInfo {
    pub protocol: u32,
    /// Upgrade handoffs so far.
    pub generation: u32,
    /// Same across handoffs, different after a restart.
    pub boot: u64,
    /// A development daemon (`valk daemon --dev`).
    pub dev: bool,
    /// The binary it runs as, when it says.
    pub exe: Option<PathBuf>,
    /// That binary's `binary_id`, when it says.
    pub binary: Option<(u64, u64)>,
    /// Its release (`CARGO_PKG_VERSION`), when it says.
    pub version: Option<String>,
}

impl DaemonInfo {
    /// Whether this is the daemon `before` was, handed off to a new binary since:
    /// the same `boot` on a later `generation`. A client started from the old
    /// binary is then out of date, even on the same protocol.
    pub fn upgraded_from(&self, before: &DaemonInfo) -> bool {
        self.boot == before.boot && self.generation > before.generation
    }

    /// Whether the daemon runs another build than this process, as far as both
    /// know their binary. The protocol can match across builds.
    pub fn other_build(&self) -> bool {
        self.binary
            .zip(crate::binary_id())
            .is_some_and(|(theirs, ours)| theirs != ours)
    }

    /// What a client following the daemon restarts as: the daemon's binary when it
    /// names one that is there, else `own`, the binary the client started from.
    pub fn follow(&self, own: Option<PathBuf>) -> Option<PathBuf> {
        self.exe
            .clone()
            .filter(|exe| exe.is_absolute() && exe.is_file())
            .or(own)
    }
}

/// What a `Reply::Bytes` holds.
fn bytes(reply: Reply) -> Result<Vec<u8>> {
    use base64::Engine;
    match reply {
        Reply::Bytes { data } => Ok(base64::engine::general_purpose::STANDARD.decode(data)?),
        other => bail!("unexpected reply: {other:?}"),
    }
}

impl Client {
    pub async fn connect(path: &Path) -> Result<(Client, Pushes)> {
        if let Some(dir) = path.parent() {
            crate::ensure_private_dir(dir)?;
        }
        let stream = crate::ipc::connect(path).await?;
        let same_user = crate::ipc::peer_is_me(&stream);
        let (rd, wr) = tokio::io::split(stream);
        Ok(Client::over(rd, wr, same_user))
    }

    /// A client over any byte stream to a daemon: the other machine's, through
    /// `ssh HOST valk bridge` (`remote::bridge`). `same_user`: whether the other
    /// end is known to run as this user, as a socket's peer can be.
    pub fn over<R, W>(mut rd: R, mut wr: W, same_user: bool) -> (Client, Pushes)
    where
        R: tokio::io::AsyncRead + Unpin + Send + 'static,
        W: tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (out, mut out_rx) = mpsc::unbounded_channel::<ClientMsg>();
        let (push_tx, push_rx) = mpsc::unbounded_channel();
        let lag = Arc::new(Lag::default());
        let reader_lag = lag.clone();
        let pending: Pending = Arc::default();

        tokio::spawn(async move {
            while let Some(msg) = out_rx.recv().await {
                if write_frame(&mut wr, &msg).await.is_err() {
                    break;
                }
            }
        });

        let closed = Arc::new(AtomicBool::new(false));
        let reader_pending = pending.clone();
        let reader_closed = closed.clone();
        tokio::spawn(async move {
            while let Ok(Some(frame)) = read_message::<_, ServerMsg>(&mut rd).await {
                let msg = match frame {
                    Frame::Known(msg) => msg,
                    // A newer daemon's reply this build can't read fails just
                    // that request; a push it doesn't know is skipped.
                    Frame::Unknown {
                        req: Some(req),
                        error,
                        ..
                    } => ServerMsg::Err {
                        req,
                        message: format!(
                            "couldn't read the daemon's answer ({error}); if the daemon \
                             is newer than this valk, run `valk upgrade`"
                        ),
                    },
                    Frame::Unknown { req: None, .. } => continue,
                };
                let req = match &msg {
                    ServerMsg::Ok { req, .. } | ServerMsg::Err { req, .. } => Some(*req),
                    _ => None,
                };
                match req {
                    Some(req) => {
                        if let Some(tx) = reader_pending.lock().unwrap().remove(&req) {
                            let _ = tx.send(msg);
                        }
                    }
                    None if is_screen(&msg) => {
                        // Counted before sending, so the receiver never counts it first.
                        if reader_lag.held.fetch_add(1, Ordering::SeqCst) >= SCREEN_BACKLOG
                            || push_tx.send(msg).is_err()
                        {
                            reader_lag.held.fetch_sub(1, Ordering::SeqCst);
                            reader_lag.dropped.store(true, Ordering::SeqCst);
                        }
                    }
                    // Nobody listening for pushes must not stop replies from arriving.
                    None => {
                        let _ = push_tx.send(msg);
                    }
                }
            }
            // Dropping the pending senders wakes every waiter with an error.
            let mut pending = reader_pending.lock().unwrap();
            reader_closed.store(true, Ordering::SeqCst);
            pending.clear();
        });

        (
            Client {
                out,
                pending,
                closed,
                next: Arc::new(AtomicU64::new(1)),
                same_user,
            },
            Pushes { rx: push_rx, lag },
        )
    }

    async fn request(&self, build: impl FnOnce(ReqId) -> ClientMsg) -> Result<Reply> {
        let req = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            // Checked under the lock the reader clears on exit, so no waiter is stranded.
            let mut pending = self.pending.lock().unwrap();
            if self.closed.load(Ordering::SeqCst) {
                bail!("daemon connection closed");
            }
            pending.insert(req, tx);
        }
        self.out
            .send(build(req))
            .map_err(|_| anyhow!("daemon connection closed"))?;
        match rx.await.map_err(|_| anyhow!("daemon connection closed"))? {
            ServerMsg::Ok { reply, .. } => Ok(reply),
            ServerMsg::Err { message, .. } => bail!(message),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The daemon's protocol version.
    pub async fn hello(&self) -> Result<u32> {
        self.hello_info().await.map(|info| info.protocol)
    }

    pub async fn hello_info(&self) -> Result<DaemonInfo> {
        self.hello_from(None).await
    }

    /// `hello_info` from a client that stays connected, saying which build it is.
    pub async fn hello_as(&self, me: ClientBuild) -> Result<DaemonInfo> {
        self.hello_from(Some(me)).await
    }

    async fn hello_from(&self, client: Option<ClientBuild>) -> Result<DaemonInfo> {
        match self.request(|req| ClientMsg::Hello { req, client }).await? {
            Reply::Hello {
                protocol,
                generation,
                boot,
                dev,
                exe,
                binary,
                version,
            } => Ok(DaemonInfo {
                protocol,
                generation,
                boot,
                dev,
                // A socket another user listens on mustn't pick what this one runs.
                exe: exe.filter(|_| self.same_user),
                // Another machine's (device, inode) says nothing about this one.
                binary: binary.filter(|_| self.same_user),
                version,
            }),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The connected clients that said who they are, and whether each is on the
    /// daemon's build.
    pub async fn clients(&self) -> Result<Vec<ConnectedClient>> {
        match self.request(|req| ClientMsg::Clients { req }).await? {
            Reply::Clients { clients } => Ok(clients),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Your last keystroke the daemon knows of, ms since the epoch (0: none).
    pub async fn presence(&self) -> Result<u64> {
        match self.request(|req| ClientMsg::Presence { req }).await? {
            Reply::Presence { last_ms } => Ok(last_ms),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Asks the daemon to re-exec as `exe`. `Ok` means the daemon accepted and closed
    /// the connection to hand off; confirm with a fresh connection's generation.
    pub async fn upgrade(&self, exe: PathBuf) -> Result<()> {
        match self.request(|req| ClientMsg::Upgrade { req, exe }).await {
            Ok(other) => bail!("unexpected reply: {other:?}"),
            Err(_) if self.closed.load(Ordering::SeqCst) => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub async fn spawn(&self, spec: SpawnSpec) -> Result<SessionInfo> {
        match self.request(|req| ClientMsg::Spawn { req, spec }).await? {
            Reply::Session { info } => Ok(*info),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    pub async fn list(&self) -> Result<Vec<SessionInfo>> {
        self.list_tabs().await.map(|(sessions, _)| sessions)
    }

    /// The sessions, and the split layouts of tabs with more than one pane.
    pub async fn list_tabs(&self) -> Result<(Vec<SessionInfo>, Vec<crate::Pane>)> {
        match self.request(|req| ClientMsg::List { req }).await? {
            Reply::Sessions { sessions, layouts } => Ok((sessions, layouts)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Starts `spec` as a new pane beside `session` (`ClientMsg::Split`).
    pub async fn split(
        &self,
        session: SessionId,
        side: crate::Side,
        spec: SpawnSpec,
    ) -> Result<SessionInfo> {
        match self
            .request(|req| ClientMsg::Split {
                req,
                session,
                side,
                spec,
            })
            .await?
        {
            Reply::Session { info } => Ok(*info),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    pub async fn ratio(&self, a: SessionId, b: SessionId, ratio: u16) -> Result<()> {
        self.request(|req| ClientMsg::Ratio { req, a, b, ratio })
            .await
            .map(drop)
    }

    pub async fn kill(&self, session: SessionId) -> Result<()> {
        self.request(|req| ClientMsg::Kill { req, session })
            .await
            .map(drop)
    }

    /// Types `text` into the agent in `session` and says whether a turn began on
    /// it, which takes some seconds to say when none does.
    pub async fn prompt(&self, session: SessionId, text: String) -> Result<crate::PromptSent> {
        match self
            .request(|req| ClientMsg::Prompt { req, session, text })
            .await?
        {
            Reply::Prompted { sent } => Ok(sent),
            other => Err(anyhow!("unexpected reply: {other:?}")),
        }
    }

    /// Acts on `session`'s close-out (backlog #362); says what happened.
    pub async fn close_out(&self, session: SessionId, act: crate::CloseAct) -> Result<String> {
        match self
            .request(|req| ClientMsg::CloseOut { req, session, act })
            .await?
        {
            Reply::Text { text } => Ok(text),
            other => Err(anyhow!("unexpected reply: {other:?}")),
        }
    }

    /// A watched pull request, for a review run (backlog #365).
    pub async fn review_pr(&self, url: String) -> Result<crate::PrReview> {
        match self.request(|req| ClientMsg::ReviewPr { req, url }).await? {
            Reply::PrReview { review } => Ok(*review),
            other => Err(anyhow!("unexpected reply: {other:?}")),
        }
    }

    /// Merges a watched pull request as the user (backlog #365); says what happened.
    pub async fn merge_pr(&self, url: String) -> Result<String> {
        match self.request(|req| ClientMsg::MergePr { req, url }).await? {
            Reply::Text { text } => Ok(text),
            other => Err(anyhow!("unexpected reply: {other:?}")),
        }
    }

    /// The user's comment on a pull request, to its session (backlog #365); says
    /// where it went.
    pub async fn comment_pr(&self, url: String, text: String) -> Result<String> {
        match self
            .request(|req| ClientMsg::CommentPr { req, url, text })
            .await?
        {
            Reply::Text { text } => Ok(text),
            other => Err(anyhow!("unexpected reply: {other:?}")),
        }
    }

    pub async fn attach(&self, session: SessionId, size: Size) -> Result<()> {
        let size = Some(size);
        self.request(|req| ClientMsg::Attach { req, session, size })
            .await
            .map(drop)
    }

    /// Watches exactly these panes (`ClientMsg::AttachPanes`).
    pub async fn attach_panes(&self, panes: Vec<(SessionId, Size)>) -> Result<()> {
        self.request(|req| ClientMsg::AttachPanes { req, panes })
            .await
            .map(drop)
    }

    pub async fn detach(&self) -> Result<()> {
        self.request(|req| ClientMsg::Detach { req })
            .await
            .map(drop)
    }

    pub async fn dump(&self, session: SessionId) -> Result<String> {
        match self.request(|req| ClientMsg::Dump { req, session }).await? {
            Reply::Text { text } => Ok(text),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// A screenful of scrollback: `(from_top, history, rows)` (see `Reply::Scrollback`).
    pub async fn scrollback(
        &self,
        session: SessionId,
        anchor: crate::ScrollAnchor,
    ) -> Result<(u32, u32, Vec<crate::Row>)> {
        match self
            .request(|req| ClientMsg::Scrollback {
                req,
                session,
                anchor,
            })
            .await?
        {
            Reply::Scrollback {
                from_top,
                history,
                rows,
            } => Ok((from_top, history, rows)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Start receiving `Queue` pushes (the current queue first).
    pub async fn watch_queue(&self) -> Result<()> {
        self.request(|req| ClientMsg::WatchQueue { req })
            .await
            .map(drop)
    }

    /// Start receiving `Notice` pushes; `shows` if this client puts them in front of
    /// someone, so `notify` counts it.
    pub async fn watch_notices(&self, shows: bool) -> Result<()> {
        self.request(|req| ClientMsg::WatchNotices { req, shows })
            .await
            .map(drop)
    }

    /// Raises `text` as a toast on every client watching notices; how many it reached.
    pub async fn notify(&self, text: &str, sound: Option<NoticeSound>) -> Result<u32> {
        let text = text.to_owned();
        match self
            .request(|req| ClientMsg::Notify { req, text, sound })
            .await?
        {
            Reply::Notified { watchers } => Ok(watchers),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    pub async fn move_session(&self, session: SessionId, to: usize) -> Result<()> {
        self.request(|req| ClientMsg::Move { req, session, to })
            .await
            .map(drop)
    }

    /// Puts a session on the board, or with `on` false takes it off.
    pub async fn board(&self, session: SessionId, on: bool) -> Result<()> {
        self.request(|req| ClientMsg::Board { req, session, on })
            .await
            .map(drop)
    }

    pub async fn rename(&self, session: SessionId, name: Option<String>) -> Result<()> {
        self.request(|req| ClientMsg::Rename { req, session, name })
            .await
            .map(drop)
    }

    /// Sets (or with `None`, takes down) a session's wrap-up.
    pub async fn wrap(&self, session: SessionId, wrap: Option<crate::Wrap>) -> Result<()> {
        self.request(|req| ClientMsg::Wrap { req, session, wrap })
            .await
            .map(drop)
    }

    /// Says session `session`'s agent can't work around lines another live agent
    /// owns (backlog #350). Returns what it's told.
    pub async fn untangle(&self, session: SessionId, why: String) -> Result<String> {
        match self
            .request(|req| ClientMsg::Untangle { req, session, why })
            .await?
        {
            Reply::Text { text } => Ok(text),
            other => anyhow::bail!("unexpected reply: {other:?}"),
        }
    }

    pub async fn report(
        &self,
        session: SessionId,
        text: Option<String>,
        ttl_secs: u64,
    ) -> Result<()> {
        self.request(|req| ClientMsg::Report {
            req,
            session,
            text,
            ttl_secs,
        })
        .await
        .map(drop)
    }

    pub async fn mark_seen(&self, session: SessionId, seq: u64) -> Result<()> {
        self.request(|req| ClientMsg::MarkSeen { req, session, seq })
            .await
            .map(drop)
    }

    /// Marks an unattended run's report read (backlog #450).
    pub async fn mark_report_read(&self, id: u64) -> Result<()> {
        self.request(|req| ClientMsg::MarkReportRead { req, id })
            .await
            .map(drop)
    }

    /// The chat settings (backlog #452), after saving `set` if given; only the
    /// user may save them.
    pub async fn chat_settings(
        &self,
        set: Option<crate::ChatSettings>,
    ) -> Result<crate::ChatSettings> {
        match self
            .request(|req| ClientMsg::ChatSettings { req, set })
            .await?
        {
            Reply::ChatSettings { settings } => Ok(settings),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Starts a chat in the chat folder (backlog #452), `text` its first
    /// message, on `model` or the settings' own.
    pub async fn start_chat(
        &self,
        text: String,
        model: Option<String>,
        size: Size,
    ) -> Result<SessionInfo> {
        let env = crate::login_env();
        match self
            .request(|req| ClientMsg::StartChat {
                req,
                text,
                model,
                size,
                env,
            })
            .await?
        {
            Reply::Session { info } => Ok(*info),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The summary a move of chat `session` would take (backlog #497), and
    /// why it's the last reply when the chat's own agent couldn't write one.
    pub async fn draft_move(&self, session: SessionId) -> Result<(String, Option<String>)> {
        match self
            .request(|req| ClientMsg::DraftMove { req, session })
            .await?
        {
            Reply::MoveDraft { summary, fallback } => Ok((summary, fallback)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Moves chat `session` to a project (backlog #497); the session started.
    pub async fn move_chat(
        &self,
        session: SessionId,
        to: crate::ChatMoveTo,
    ) -> Result<SessionInfo> {
        let env = crate::login_env();
        match self
            .request(|req| ClientMsg::MoveChat {
                req,
                session,
                cwd: to.cwd,
                agent: to.agent,
                model: to.model,
                profile: to.profile,
                summary: to.summary,
                transcript: to.transcript,
                size: to.size,
                env,
            })
            .await?
        {
            Reply::Session { info } => Ok(*info),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Scheduled jobs (backlog #451): the jobs after `action`, or its runs.
    pub async fn jobs(&self, action: crate::JobAction) -> Result<Reply> {
        self.request(|req| ClientMsg::Jobs { req, action }).await
    }

    pub async fn decide(&self, decision: crate::NewDecision) -> Result<crate::Decision> {
        match self
            .request(|req| ClientMsg::Decide { req, decision })
            .await?
        {
            Reply::Decision { decision } => Ok(*decision),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Forgets the lesson on a past-session moment.
    pub async fn forget_label(
        &self,
        cwd: PathBuf,
        moment: String,
    ) -> Result<crate::LabelTombstone> {
        match self
            .request(|req| ClientMsg::ForgetLabel { req, cwd, moment })
            .await?
        {
            Reply::LabelForgotten { tombstone } => Ok(tombstone),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The retro's lessons in every project, newest first (#425).
    pub async fn lessons(&self) -> Result<Vec<crate::Lesson>> {
        match self
            .request(|req| ClientMsg::Lessons { req, cwd: None })
            .await?
        {
            Reply::Lessons { lessons } => Ok(lessons),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The repositories pickers offer (backlog #240).
    pub async fn repos(&self) -> Result<crate::RepoList> {
        match self.request(|req| ClientMsg::Repos { req }).await? {
            Reply::Repos { list } => Ok(list),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Changes which repositories pickers offer; the list as it is after.
    pub async fn repo_edit(&self, edit: crate::RepoEdit) -> Result<crate::RepoList> {
        match self
            .request(|req| ClientMsg::RepoEdit { req, edit })
            .await?
        {
            Reply::Repos { list } => Ok(list),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    pub async fn wiki(&self, cwd: PathBuf) -> Result<crate::WikiListing> {
        match self.request(|req| ClientMsg::Wiki { req, cwd }).await? {
            Reply::Wiki { listing } => Ok(listing),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    pub async fn wiki_page(&self, cwd: PathBuf, page: String) -> Result<crate::WikiPage> {
        match self
            .request(|req| ClientMsg::WikiPage { req, cwd, page })
            .await?
        {
            Reply::WikiPage { page } => Ok(*page),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Starts the agent that writes the wiki of the repository holding `cwd`.
    pub async fn wiki_explore(
        &self,
        cwd: PathBuf,
        stale: bool,
        agent: String,
        size: crate::Size,
        env: Vec<(String, Option<String>)>,
    ) -> Result<crate::SessionInfo> {
        match self
            .request(|req| ClientMsg::WikiExplore {
                req,
                cwd,
                stale,
                agent,
                size,
                env,
            })
            .await?
        {
            Reply::Session { info } => Ok(*info),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Starts the tutor, or finds the one running.
    pub async fn tutor(
        &self,
        agent: String,
        size: crate::Size,
        env: Vec<(String, Option<String>)>,
    ) -> Result<crate::SessionInfo> {
        match self
            .request(|req| ClientMsg::Tutor {
                req,
                agent,
                size,
                env,
            })
            .await?
        {
            Reply::Session { info } => Ok(*info),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    pub async fn write_doc(&self, doc: crate::NewDoc) -> Result<crate::Doc> {
        match self.request(|req| ClientMsg::WriteDoc { req, doc }).await? {
            Reply::Doc { doc } => Ok(*doc),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    pub async fn read_doc(&self, which: String) -> Result<crate::Doc> {
        match self
            .request(|req| ClientMsg::ReadDoc { req, which })
            .await?
        {
            Reply::Doc { doc } => Ok(*doc),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    pub async fn edit_doc(&self, id: u32, base: String, body: String) -> Result<crate::Doc> {
        match self
            .request(|req| ClientMsg::EditDoc {
                req,
                id,
                base,
                body,
            })
            .await?
        {
            Reply::Doc { doc } => Ok(*doc),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Every doc, newest first, and the docs folder.
    pub async fn docs(&self) -> Result<(Vec<crate::Doc>, PathBuf)> {
        match self
            .request(|req| ClientMsg::Docs {
                req,
                count_only: false,
                session: None,
            })
            .await?
        {
            Reply::Docs { docs, root, .. } => Ok((docs, root)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Session `id`'s markdown and text files, and which of `check` (paths it
    /// mentioned) pass the same checks.
    pub async fn session_files(
        &self,
        id: crate::SessionId,
        check: Vec<String>,
    ) -> Result<(Vec<crate::SessionFile>, Vec<crate::FileMention>)> {
        match self
            .request(|req| ClientMsg::SessionFiles {
                req,
                session: id,
                check: check.clone(),
            })
            .await?
        {
            Reply::SessionFiles { files, passing } => Ok((files, passing)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// One of session `id`'s files, checked and cleaned.
    pub async fn read_session_file(
        &self,
        id: crate::SessionId,
        path: &str,
    ) -> Result<(crate::SessionFile, String)> {
        match self
            .request(|req| ClientMsg::ReadSessionFile {
                req,
                session: id,
                path: path.to_owned(),
            })
            .await?
        {
            Reply::SessionFileText { file, text } => Ok((file, text)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Shows `show` in session `id`; everything shown in it, newest first.
    pub async fn show_pictures(
        &self,
        id: crate::SessionId,
        show: Vec<crate::NewPicture>,
    ) -> Result<Vec<crate::Picture>> {
        match self
            .request(|req| ClientMsg::ShowPictures {
                req,
                session: id,
                show,
            })
            .await?
        {
            Reply::Pictures { pictures } => Ok(pictures),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// What was shown in session `id`, newest first.
    pub async fn pictures(&self, id: crate::SessionId) -> Result<Vec<crate::Picture>> {
        match self
            .request(|req| ClientMsg::Pictures { req, session: id })
            .await?
        {
            Reply::Pictures { pictures } => Ok(pictures),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The path of a picture's or page's copy, on the daemon's machine.
    pub async fn picture_file(
        &self,
        session: crate::SessionId,
        id: u32,
    ) -> Result<std::path::PathBuf> {
        match self
            .request(|req| ClientMsg::PictureFile { req, session, id })
            .await?
        {
            Reply::Text { text } => Ok(text.into()),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Picture `id` of `session` itself, wherever the daemon runs (backlog #771).
    pub async fn read_picture(&self, session: crate::SessionId, id: u32) -> Result<Vec<u8>> {
        bytes(
            self.request(|req| ClientMsg::ReadPicture { req, session, id })
                .await?,
        )
    }

    /// The docs session `id` wrote, newest first (backlog #311). Listing them
    /// marks nothing read.
    pub async fn session_docs(&self, id: crate::SessionId) -> Result<crate::DocsListing> {
        match self
            .request(|req| ClientMsg::Docs {
                req,
                count_only: false,
                session: Some(id),
            })
            .await?
        {
            Reply::Docs {
                docs,
                root,
                unread,
                at,
            } => Ok(crate::DocsListing {
                docs,
                root,
                unread,
                at,
            }),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Every doc, newest first, with how many are unread and when it was listed
    /// (for `docs_seen`).
    pub async fn docs_listing(&self) -> Result<crate::DocsListing> {
        match self
            .request(|req| ClientMsg::Docs {
                req,
                count_only: false,
                session: None,
            })
            .await?
        {
            Reply::Docs {
                docs,
                root,
                unread,
                at,
            } => Ok(crate::DocsListing {
                docs,
                root,
                unread,
                at,
            }),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// A doc by the key a list gave it, never writing to the file.
    pub async fn open_doc(&self, key: String) -> Result<crate::Doc> {
        match self.request(|req| ClientMsg::OpenDoc { req, key }).await? {
            Reply::Doc { doc } => Ok(*doc),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The comments on the doc with this key.
    pub async fn doc_comments(&self, key: String) -> Result<Vec<crate::DocComment>> {
        match self
            .request(|req| ClientMsg::DocComments { req, key })
            .await?
        {
            Reply::DocComments { comments, .. } => Ok(comments),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The user comments on a doc, on the block `quote` reads or the whole doc:
    /// its comments now, and the session that will hear it, if one is running.
    pub async fn comment_doc(
        &self,
        key: String,
        quote: Option<String>,
        text: String,
    ) -> Result<(Vec<crate::DocComment>, Option<String>)> {
        match self
            .request(|req| ClientMsg::CommentDoc {
                req,
                key,
                quote,
                text,
            })
            .await?
        {
            Reply::DocComments { comments, to } => Ok((comments, to)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The user's save: the doc with this key gets `body`, if `base` is still the
    /// hash on disk. The doc as written, or with `true`, as it is on disk now
    /// (someone saved in between, and this save didn't happen).
    pub async fn save_doc(
        &self,
        key: String,
        base: String,
        body: String,
    ) -> Result<(crate::Doc, bool)> {
        match self
            .request(|req| ClientMsg::SaveDoc {
                req,
                key,
                base,
                body,
            })
            .await?
        {
            Reply::DocSaved { doc, conflict } => Ok((*doc, conflict)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// A doc's past versions, newest first; with `version`, that one's text too.
    pub async fn doc_history(
        &self,
        key: String,
        version: Option<String>,
    ) -> Result<(Vec<crate::DocVersion>, Option<String>)> {
        match self
            .request(|req| ClientMsg::DocHistory { req, key, version })
            .await?
        {
            Reply::DocHistory { versions, text } => Ok((versions, text)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The user puts a past version back, if `base` is still the hash on disk:
    /// the doc as written, or with `true`, as it is on disk now.
    pub async fn restore_doc(
        &self,
        key: String,
        base: String,
        version: String,
    ) -> Result<(crate::Doc, bool)> {
        match self
            .request(|req| ClientMsg::RestoreDoc {
                req,
                key,
                base,
                version,
            })
            .await?
        {
            Reply::DocSaved { doc, conflict } => Ok((*doc, conflict)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The user deletes a doc, if `base` is still the hash on disk: the token
    /// that puts it back, or the doc as it is now if it changed.
    pub async fn delete_doc(
        &self,
        key: String,
        base: String,
    ) -> Result<Result<String, crate::Doc>> {
        match self
            .request(|req| ClientMsg::DeleteDoc { req, key, base })
            .await?
        {
            Reply::DocDeleted { token } => Ok(Ok(token)),
            Reply::DocSaved { doc, .. } => Ok(Err(*doc)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Puts a doc the user deleted back.
    pub async fn undelete_doc(&self, token: String) -> Result<crate::Doc> {
        match self
            .request(|req| ClientMsg::UndeleteDoc { req, token })
            .await?
        {
            Reply::Doc { doc } => Ok(*doc),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Docs the user deleted that can still be put back, newest first.
    pub async fn deleted_docs(&self) -> Result<Vec<crate::DeletedDoc>> {
        match self.request(|req| ClientMsg::DeletedDocs { req }).await? {
            Reply::DeletedDocs { docs } => Ok(docs),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The user closes a comment on a doc.
    pub async fn resolve_comment(
        &self,
        key: String,
        comment: u32,
    ) -> Result<Vec<crate::DocComment>> {
        match self
            .request(|req| ClientMsg::ResolveComment { req, key, comment })
            .await?
        {
            Reply::DocComments { comments, .. } => Ok(comments),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The user opened the list stamped `at`: what agents wrote until then is read.
    pub async fn docs_seen(&self, at: u64) -> Result<()> {
        match self.request(|req| ClientMsg::DocsSeen { req, at }).await? {
            Reply::Done => Ok(()),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// What every agent did since `since_ms`, or since you were last gone.
    pub async fn digest(
        &self,
        since_ms: Option<u64>,
        by: crate::DigestGroup,
    ) -> Result<crate::Digest> {
        match self
            .request(|req| ClientMsg::Digest { req, since_ms, by })
            .await?
        {
            Reply::Digest { digest } => Ok(*digest),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Agent sessions that have ended, newest first (backlog #150).
    pub async fn history(&self) -> Result<Vec<crate::PastSession>> {
        match self.request(|req| ClientMsg::History { req }).await? {
            Reply::History { sessions } => Ok(sessions),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Starts the past session `key` again on its own conversation.
    pub async fn resume(&self, key: &str, size: Size) -> Result<SessionInfo> {
        self.resume_with(key, size, String::new()).await
    }

    /// Resumes an ended chat on a reply (backlog #498).
    pub async fn resume_with(&self, key: &str, size: Size, text: String) -> Result<SessionInfo> {
        let key = key.to_owned();
        let env = crate::login_env();
        match self
            .request(|req| ClientMsg::Resume {
                req,
                key,
                size,
                env,
                text,
            })
            .await?
        {
            Reply::Session { info } => Ok(*info),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// An ended chat's transcript and folder (backlog #498).
    pub async fn past_chat(&self, key: &str) -> Result<(Option<PathBuf>, Option<PathBuf>)> {
        let key = key.to_owned();
        match self.request(|req| ClientMsg::PastChat { req, key }).await? {
            Reply::PastChat { transcript, cwd } => Ok((transcript, cwd)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Sessions whose history holds every word of `query`, newest first.
    pub async fn search(
        &self,
        query: String,
        since_ms: Option<u64>,
        repo: Option<String>,
        limit: Option<u32>,
    ) -> Result<crate::SearchResults> {
        match self
            .request(|req| ClientMsg::Search {
                req,
                query,
                since_ms,
                repo,
                limit,
            })
            .await?
        {
            Reply::Search { results } => Ok(*results),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The docs folder; with `root`, sets it first (`""` for the default).
    pub async fn docs_root(&self, root: Option<PathBuf>) -> Result<String> {
        match self
            .request(|req| ClientMsg::DocsRoot { req, root })
            .await?
        {
            Reply::Text { text } => Ok(text),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    pub async fn review(
        &self,
        project: PathBuf,
        id: u32,
        action: crate::ReviewAction,
        seen: Option<u64>,
    ) -> Result<crate::Decision> {
        match self
            .request(|req| ClientMsg::Review {
                req,
                project,
                id,
                action,
                seen,
            })
            .await?
        {
            Reply::Decision { decision } => Ok(*decision),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Which sessions' corrections are read; with `mode`, sets it first.
    pub async fn auto(&self, mode: Option<crate::AutoMode>) -> Result<String> {
        match self.request(|req| ClientMsg::Auto { req, mode }).await? {
            Reply::Text { text } => Ok(text),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Deletes the idle cargo build output of every worktree (`FreeDisk`); says
    /// what it freed.
    pub async fn free_disk(&self) -> Result<String> {
        match self.request(|req| ClientMsg::FreeDisk { req }).await? {
            Reply::Text { text } => Ok(text),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Checks the install (`ClientMsg::Doctor`): what it found, and what `fix` did.
    pub async fn doctor(&self, fix: bool) -> Result<(Vec<crate::Finding>, Vec<String>)> {
        match self.request(|req| ClientMsg::Doctor { req, fix }).await? {
            Reply::Doctor { findings, fixed } => Ok((findings, fixed)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Takes the findings shown off Home until there's another.
    pub async fn hide_findings(&self) -> Result<()> {
        match self.request(|req| ClientMsg::HideFindings { req }).await? {
            Reply::Done => Ok(()),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Whether the supervisor runs; with `on`, sets it first.
    /// What the supervisor did, newest first, and whether it's on.
    pub async fn supervisor_log(&self) -> Result<(Vec<crate::SupervisorEntry>, bool)> {
        match self.request(|req| ClientMsg::SupervisorLog { req }).await? {
            Reply::SupervisorLog { entries, on } => Ok((entries, on)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The pull requests the supervisor watches, when it last read them and reads
    /// them next, and whether it's on.
    /// `fresh`: once it has read them from GitHub again, which can take seconds.
    pub async fn supervisor_watch(&self, fresh: bool) -> Result<crate::supervisor::Watch> {
        match self
            .request(|req| ClientMsg::SupervisorWatch { req, fresh })
            .await?
        {
            Reply::SupervisorWatch {
                prs,
                polled_at,
                next_at,
                on,
            } => Ok(crate::supervisor::Watch {
                prs,
                polled_at,
                next_at,
                on,
            }),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    pub async fn supervise(&self, on: Option<bool>) -> Result<String> {
        match self.request(|req| ClientMsg::Supervise { req, on }).await? {
            Reply::Text { text } => Ok(text),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Whether the daemon keeps `valk web` running here; `Some` sets it (see
    /// `ClientMsg::WebServer`). `on` or `off`.
    /// Whether Context is on, on the daemon's machine: sets it when `on` is
    /// `Some` (see `ClientMsg::Context`).
    pub async fn context(&self, on: Option<bool>) -> Result<bool> {
        match self.request(|req| ClientMsg::Context { req, on }).await? {
            Reply::Text { text } => Ok(text == "on"),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    pub async fn web_server(&self, on: Option<bool>) -> Result<String> {
        match self.request(|req| ClientMsg::WebServer { req, on }).await? {
            Reply::Text { text } => Ok(text),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Whether pieces' pull requests are reviewed, after setting it when `on` is
    /// `Some` (see `ClientMsg::PieceReviews`).
    pub async fn piece_reviews(&self, on: Option<bool>) -> Result<bool> {
        match self
            .request(|req| ClientMsg::PieceReviews { req, on })
            .await?
        {
            Reply::Text { text } => Ok(text == "on"),
            other => bail!("unexpected reply to PieceReviews: {other:?}"),
        }
    }

    /// A reviewer's answer (see `ClientMsg::ReviewVerdict`).
    pub async fn review_verdict(&self, pass: bool, text: String) -> Result<String> {
        match self
            .request(|req| ClientMsg::ReviewVerdict { req, pass, text })
            .await?
        {
            Reply::Text { text } => Ok(text),
            other => bail!("unexpected reply to ReviewVerdict: {other:?}"),
        }
    }

    /// Whether the daemon follows main, after setting it when `on` is `Some`
    /// (see `ClientMsg::FollowMain`).
    pub async fn follow_main(&self, on: Option<bool>) -> Result<crate::FollowMainState> {
        match self
            .request(|req| ClientMsg::FollowMain { req, on })
            .await?
        {
            Reply::FollowMain { state } => Ok(state),
            other => bail!("unexpected reply to FollowMain: {other:?}"),
        }
    }

    /// The daemon's web server: sets what's `Some`, then says what it's doing
    /// (see `ClientMsg::WebServerConfig`).
    /// Turns the host listener on or off, then says what the web
    /// server is doing. For the user only.
    pub async fn web_server_host(&self, on: bool) -> Result<crate::WebServerState> {
        let msg = |req| ClientMsg::WebServerConfig {
            req,
            on: None,
            listen: None,
            url: None,
            host_listen: Some(on),
            host_port: None,
        };
        match self.request(msg).await? {
            Reply::WebServerState { state } => Ok(state),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Tells the daemon where this server's host listener bound (see
    /// `ClientMsg::WebHostBound`).
    pub async fn web_host_bound(&self, addrs: Vec<String>, note: Option<String>) -> Result<()> {
        match self
            .request(|req| ClientMsg::WebHostBound { req, addrs, note })
            .await?
        {
            Reply::Done => Ok(()),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// `hosts` in the daemon's `settings.toml`; `set` replaces it.
    pub async fn hosts(&self, set: Option<Vec<String>>) -> Result<Vec<String>> {
        match self.request(|req| ClientMsg::Hosts { req, set }).await? {
            Reply::Hosts { hosts, .. } => Ok(hosts),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// `hosts`, and the one new chats start on (backlog #530; none: this
    /// machine). `set` changes that one; an empty name is this machine.
    pub async fn chat_host(&self, set: Option<String>) -> Result<(Vec<String>, Option<String>)> {
        match self.request(|req| ClientMsg::ChatHost { req, set }).await? {
            Reply::Hosts { hosts, chat_host } => Ok((hosts, chat_host)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    pub async fn web_server_config(
        &self,
        on: Option<bool>,
        listen: Option<String>,
        url: Option<String>,
    ) -> Result<crate::WebServerState> {
        let msg = |req| ClientMsg::WebServerConfig {
            req,
            on,
            listen,
            url,
            host_listen: None,
            host_port: None,
        };
        match self.request(msg).await? {
            Reply::WebServerState { state } => Ok(state),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Starts the supervisor session, or finds the one already running (see
    /// `ClientMsg::SupervisorSession`).
    pub async fn supervisor_session(
        &self,
        cwd: PathBuf,
        size: crate::Size,
        env: Vec<(String, Option<String>)>,
    ) -> Result<SessionInfo> {
        match self
            .request(|req| ClientMsg::SupervisorSession {
                req,
                cwd,
                size,
                env,
            })
            .await?
        {
            Reply::Session { info } => Ok(*info),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Fails unless this process is a human's (see `ClientMsg::Vouch`).
    pub async fn vouch(&self, what: &str) -> Result<()> {
        let what = what.to_owned();
        self.request(|req| ClientMsg::Vouch { req, what })
            .await
            .map(drop)
    }

    /// The decisions of the project holding `cwd`, or of every project.
    pub async fn decisions(&self, cwd: Option<PathBuf>) -> Result<Vec<crate::Decision>> {
        match self
            .request(|req| ClientMsg::Decisions { req, cwd })
            .await?
        {
            Reply::Decisions { decisions } => Ok(decisions),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Every active policy and habit that kept going lately, with its overrides
    /// (backlog #309).
    pub async fn overrides(&self) -> Result<Vec<crate::PolicyOverrides>> {
        match self.request(|req| ClientMsg::Overrides { req }).await? {
            Reply::Overrides { policies } => Ok(policies),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The review queue (backlog #550): a card per active decision of the
    /// project holding `cwd`, or of every project, what needs a look first.
    pub async fn decision_cards(
        &self,
        cwd: Option<std::path::PathBuf>,
    ) -> Result<Vec<crate::DecisionCard>> {
        match self
            .request(|req| ClientMsg::DecisionCards { req, cwd })
            .await?
        {
            Reply::DecisionCards { cards } => Ok(cards),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Writes down a backlog item (DESIGN §8.12).
    pub async fn add_item(&self, item: crate::NewItem) -> Result<crate::Item> {
        self.add(item, false, None, None).await
    }

    /// Writes an item down and takes it for the session this process runs in, with
    /// its branch and pull request if given.
    pub async fn add_and_take(
        &self,
        item: crate::NewItem,
        branch: Option<String>,
        pr: Option<String>,
    ) -> Result<crate::Item> {
        self.add(item, true, branch, pr).await
    }

    async fn add(
        &self,
        item: crate::NewItem,
        take: bool,
        branch: Option<String>,
        pr: Option<String>,
    ) -> Result<crate::Item> {
        let msg = |req| ClientMsg::AddItem {
            req,
            item,
            take,
            branch,
            pr,
        };
        match self.request(msg).await? {
            Reply::Item { item, .. } => Ok(*item),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    pub async fn items(&self) -> Result<Vec<crate::Item>> {
        match self.request(|req| ClientMsg::Items { req }).await? {
            Reply::Items { items, .. } => Ok(items),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The agents held back for want of memory, if any are.
    pub async fn low_memory(&self) -> Result<Option<crate::LowMemory>> {
        match self.request(|req| ClientMsg::Memory { req }).await? {
            Reply::Memory { low } => Ok(low),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The ready items the supervisor offers to start.
    pub async fn launch_offers(&self) -> Result<Vec<crate::LaunchOffer>> {
        match self.request(|req| ClientMsg::Items { req }).await? {
            Reply::Items { launches, .. } => Ok(launches),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Starts (`launch`) or leaves a repository's ready item
    /// (`ClientMsg::AnswerLaunch`). Started, the new session; left, `None`.
    pub async fn answer_launch(
        &self,
        project: std::path::PathBuf,
        id: u64,
        launch: bool,
    ) -> Result<Option<crate::SessionInfo>> {
        match self
            .request(|req| ClientMsg::AnswerLaunch {
                req,
                project,
                id,
                launch,
            })
            .await?
        {
            Reply::Session { info } => Ok(Some(*info)),
            Reply::Text { .. } => Ok(None),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Takes a step on a flagged session; says what it did.
    pub async fn take_step(
        &self,
        session: crate::SessionId,
        seq: u64,
        action: crate::StepAction,
    ) -> Result<String> {
        match self
            .request(|req| ClientMsg::TakeStep {
                req,
                session,
                seq,
                action,
            })
            .await?
        {
            Reply::StepTaken { said } => Ok(said),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Changes an item; also returns what else happened (a worktree taken away).
    pub async fn change_item(
        &self,
        id: u32,
        change: crate::ItemChange,
    ) -> Result<(crate::Item, Option<String>)> {
        match self
            .request(|req| ClientMsg::ChangeItem { req, id, change })
            .await?
        {
            Reply::Item { item, note } => Ok((*item, note)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Deletes an item; also returns what else happened (a worktree taken away).
    pub async fn delete_item(&self, id: u32) -> Result<(crate::Item, Option<String>)> {
        match self
            .request(|req| ClientMsg::DeleteItem { req, id })
            .await?
        {
            Reply::Item { item, note } => Ok((*item, note)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Leaves a handoff note on an item.
    pub async fn note_item(&self, id: u32, text: String) -> Result<crate::Item> {
        match self
            .request(|req| ClientMsg::NoteItem { req, id, text })
            .await?
        {
            Reply::Item { item, .. } => Ok(*item),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// What an item's checkout holds now, if it has one.
    pub async fn item_facts(&self, id: u32) -> Result<Option<crate::ItemFacts>> {
        match self.request(|req| ClientMsg::ItemFacts { req, id }).await? {
            Reply::ItemFacts { facts } => Ok(facts),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Records a step on an item, with its proof.
    pub async fn record_step(&self, id: u32, step: crate::NewStep) -> Result<crate::Item> {
        let step = Box::new(step);
        match self
            .request(|req| ClientMsg::RecordStep { req, id, step })
            .await?
        {
            Reply::Item { item, .. } => Ok(*item),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// An item's steps, the user's answers to them, and the ids of those done on a
    /// commit its branch has moved on from.
    pub async fn item_steps(
        &self,
        id: u32,
    ) -> Result<(Vec<crate::WorkStep>, Vec<crate::StepApproval>, Vec<u32>)> {
        match self.request(|req| ClientMsg::ItemSteps { req, id }).await? {
            Reply::ItemSteps {
                steps,
                answers,
                moved,
            } => Ok((steps, answers, moved)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The user's answer to a step on an item, and how its agent hears of it.
    pub async fn answer_step(
        &self,
        id: u32,
        step: u32,
        approved: bool,
        comment: String,
    ) -> Result<(crate::Item, Option<String>)> {
        match self
            .request(|req| ClientMsg::AnswerStep {
                req,
                id,
                step,
                approved,
                comment,
            })
            .await?
        {
            Reply::Item { item, note } => Ok((*item, note)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Asks the user to accept something, for the agent in this session.
    pub async fn ask_user(&self, of: crate::AskOf) -> Result<String> {
        match self.request(|req| ClientMsg::AskUser { req, of }).await? {
            Reply::Text { text } => Ok(text),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// What an ask would have accepted.
    pub async fn read_ask(&self, of: crate::AskOf) -> Result<crate::AskShown> {
        match self.request(|req| ClientMsg::ReadAsk { req, of }).await? {
            Reply::Ask { shown } => Ok(*shown),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The user's answer to the ask they read as `mark`: how its agent hears of it,
    /// or the ask as it is now, where that changed and so nothing was answered.
    pub async fn answer_ask(
        &self,
        of: crate::AskOf,
        mark: String,
        accept: bool,
        comment: String,
    ) -> Result<(Option<String>, Option<Box<crate::AskShown>>)> {
        match self
            .request(|req| ClientMsg::AnswerAsk {
                req,
                of,
                mark,
                accept,
                comment,
            })
            .await?
        {
            Reply::AskAnswered { note, changed } => Ok((note, changed)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The path of an image a step on an item kept, on the daemon's machine.
    pub async fn step_image(&self, id: u32, name: String) -> Result<std::path::PathBuf> {
        match self
            .request(|req| ClientMsg::StepImage { req, id, name })
            .await?
        {
            Reply::Text { text } => Ok(text.into()),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The image `step_image` names, itself, wherever the daemon runs (backlog #771).
    pub async fn read_step_image(&self, id: u32, name: String) -> Result<Vec<u8>> {
        bytes(
            self.request(|req| ClientMsg::ReadStepImage { req, id, name })
                .await?,
        )
    }

    /// Claims an item for the session this process runs in, with its branch, pull
    /// request and checkout if given; `steal` takes it from another session (the
    /// user's).
    pub async fn take_item(
        &self,
        id: u32,
        branch: Option<String>,
        pr: Option<String>,
        checkout: Option<std::path::PathBuf>,
        steal: bool,
    ) -> Result<crate::Item> {
        match self
            .request(|req| ClientMsg::TakeItem {
                req,
                id,
                branch,
                pr,
                steal,
                checkout,
            })
            .await?
        {
            Reply::Item { item, .. } => Ok(*item),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Writes an item down for a live agent session and links it there (see
    /// `ClientMsg::AdoptSession`); the user only.
    pub async fn adopt_session(
        &self,
        session: SessionId,
        title: Option<String>,
        kind: crate::ItemKind,
    ) -> Result<crate::Item> {
        match self
            .request(|req| ClientMsg::AdoptSession {
                req,
                session,
                title,
                kind,
            })
            .await?
        {
            Reply::Item { item, .. } => Ok(*item),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// The item the session this process runs in is on.
    pub async fn my_item(&self) -> Result<crate::Item> {
        match self.request(|req| ClientMsg::MyItem { req }).await? {
            Reply::Item { item, .. } => Ok(*item),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Ships every open item whose branch is merged (see `ClientMsg::ShipMerged`);
    /// returns those shipped, or that would be, and those kept, with why.
    pub async fn ship_merged(
        &self,
        dry_run: bool,
        only: Option<Vec<u32>>,
    ) -> Result<(Vec<crate::ShippedItem>, Vec<crate::KeptItem>)> {
        match self
            .request(|req| ClientMsg::ShipMerged { req, dry_run, only })
            .await?
        {
            Reply::Shipped { shipped, kept } => Ok((shipped, kept)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Judges `cwd`'s repository's worktrees, and with `remove` takes away those
    /// that may go (see `ClientMsg::PruneWorktrees`). Returns what merged was
    /// judged against, and each worktree.
    pub async fn prune_worktrees(
        &self,
        cwd: PathBuf,
        remote: bool,
        remove: bool,
    ) -> Result<(Vec<String>, Vec<crate::Worktree>)> {
        match self
            .request(|req| ClientMsg::PruneWorktrees {
                req,
                cwd,
                remote,
                remove,
            })
            .await?
        {
            Reply::Worktrees { against, worktrees } => Ok((against, worktrees)),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Starts `agent` on an item (see `ClientMsg::LaunchItem`).
    pub async fn launch_item(
        &self,
        id: u32,
        agent: &str,
        worktree: bool,
        size: Size,
        model: Option<String>,
    ) -> Result<SessionInfo> {
        let agent = agent.to_owned();
        let env = crate::login_env();
        match self
            .request(|req| ClientMsg::LaunchItem {
                req,
                id,
                agent,
                worktree,
                size,
                env,
                model,
            })
            .await?
        {
            Reply::Session { info } => Ok(*info),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Has `agent` refine an item (see `ClientMsg::RefineItem`).
    pub async fn refine_item(
        &self,
        id: u32,
        agent: &str,
        size: Size,
        model: Option<String>,
    ) -> Result<SessionInfo> {
        let agent = agent.to_owned();
        let env = crate::login_env();
        match self
            .request(|req| ClientMsg::RefineItem {
                req,
                id,
                agent,
                size,
                env,
                model,
            })
            .await?
        {
            Reply::Session { info } => Ok(*info),
            other => bail!("unexpected reply: {other:?}"),
        }
    }

    /// Fire-and-forget: whether a message is half written (see `ClientMsg::HalfWritten`).
    pub fn half_written(&self, session: SessionId, from: &str, on: bool) -> Result<()> {
        let from = from.to_owned();
        self.out
            .send(ClientMsg::HalfWritten { session, from, on })
            .map_err(|_| anyhow!("daemon connection closed"))
    }

    /// Fire-and-forget: the terminal's cell size in pixels (see `ClientMsg::CellPixels`).
    pub fn cell_pixels(&self, session: Option<SessionId>, width: u16, height: u16) -> Result<()> {
        self.out
            .send(ClientMsg::CellPixels {
                session,
                width,
                height,
            })
            .map_err(|_| anyhow!("daemon connection closed"))
    }

    /// Fire-and-forget: whether this terminal draws images (see `ClientMsg::TermImages`).
    pub fn term_images(&self, draws: bool) -> Result<()> {
        self.out
            .send(ClientMsg::TermImages { draws })
            .map_err(|_| anyhow!("daemon connection closed"))
    }

    /// Fire-and-forget: the colors sessions draw with (see `ClientMsg::TermColors`).
    pub fn term_colors(
        &self,
        session: Option<SessionId>,
        colors: Option<TermColors>,
    ) -> Result<()> {
        self.out
            .send(ClientMsg::TermColors { session, colors })
            .map_err(|_| anyhow!("daemon connection closed"))
    }

    /// Fire-and-forget, like `valk hook`.
    pub fn hook(
        &self,
        session: SessionId,
        agent: &str,
        sent_us: u64,
        payload: serde_json::Value,
    ) -> Result<()> {
        self.out
            .send(ClientMsg::Hook {
                session,
                agent: agent.to_owned(),
                sent_us,
                payload,
            })
            .map_err(|_| anyhow!("daemon connection closed"))
    }

    /// `input`, waiting to hear that it was typed; an error says why it wasn't.
    pub async fn type_keys(&self, session: SessionId, data: Vec<u8>) -> Result<()> {
        self.request(|req| ClientMsg::Type { req, session, data })
            .await
            .map(drop)
    }

    /// Fire-and-forget; input has no reply so keystrokes never wait on a round trip.
    /// The daemon may refuse an agent's and only log it: a command uses `type_keys`.
    pub fn input(&self, session: SessionId, data: Vec<u8>) -> Result<()> {
        self.out
            .send(ClientMsg::Input { session, data })
            .map_err(|_| anyhow!("daemon connection closed"))
    }

    /// Tells the daemon you're at the keyboard (`ClientMsg::Here`).
    pub fn here(&self) -> Result<()> {
        self.out
            .send(ClientMsg::Here)
            .map_err(|_| anyhow!("daemon connection closed"))
    }

    pub fn resize(&self, session: SessionId, size: Size) -> Result<()> {
        self.out
            .send(ClientMsg::Resize { session, size })
            .map_err(|_| anyhow!("daemon connection closed"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A handoff to a new binary is an upgrade; a reconnect to the same daemon, or
    /// to a restarted one, isn't.
    #[test]
    fn an_upgrade_is_a_later_generation_of_the_same_daemon() {
        let at = |boot, generation| DaemonInfo {
            protocol: crate::PROTOCOL,
            generation,
            boot,
            dev: false,
            exe: None,
            binary: None,
            version: None,
        };
        assert!(at(7, 1).upgraded_from(&at(7, 0)));
        assert!(!at(7, 1).upgraded_from(&at(7, 1)));
        assert!(!at(8, 0).upgraded_from(&at(7, 1)));
    }

    /// Another binary is another build; an unknown one on either side isn't.
    #[cfg(unix)]
    #[test]
    fn another_binary_is_another_build() {
        let daemon = |binary| DaemonInfo {
            protocol: crate::PROTOCOL,
            generation: 0,
            boot: 0,
            dev: false,
            exe: None,
            binary,
            version: None,
        };
        assert!(!daemon(crate::binary_id()).other_build());
        assert!(daemon(Some((0, 0))).other_build());
        assert!(!daemon(None).other_build());
    }

    /// A client follows the daemon's binary when it is there, else its own.
    #[test]
    fn a_client_follows_the_daemons_binary_when_there_is_one() {
        let own = Some(PathBuf::from("/own/valk"));
        let daemon = |exe: Option<PathBuf>| DaemonInfo {
            protocol: crate::PROTOCOL,
            generation: 0,
            boot: 0,
            dev: false,
            exe,
            binary: None,
            version: None,
        };
        let here = std::env::current_exe().unwrap();
        assert_eq!(daemon(Some(here.clone())).follow(own.clone()), Some(here));
        let gone = PathBuf::from("/no/such/valk");
        assert_eq!(daemon(Some(gone)).follow(own.clone()), own);
        assert_eq!(daemon(Some("valk".into())).follow(own.clone()), own);
        assert_eq!(daemon(None).follow(own.clone()), own);
        assert_eq!(daemon(None).follow(None), None);
    }

    /// A newer daemon's push this build doesn't know is skipped, and its reply
    /// in a shape it can't read fails only that request: the connection, and
    /// what comes after on it, still work.
    #[tokio::test]
    async fn a_newer_daemons_frames_fail_alone() {
        use crate::codec::{read_frame, write_frame};
        use crate::{AgentState, ClientMsg, ServerMsg};
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let (rd, wr) = tokio::io::split(ours);
        let (client, mut pushes) = Client::over(rd, wr, true);
        let daemon = tokio::spawn(async move {
            let (mut rd, mut wr) = tokio::io::split(theirs);
            // `list` #1: a session in a state from the future, then a push this
            // build doesn't know, then a reply it can't read.
            let Some(ClientMsg::List { req }) = read_frame(&mut rd).await.unwrap() else {
                panic!("expected List");
            };
            let session = serde_json::json!({
                "id": 1, "name": "a", "command": ["sh"], "cwd": "/", "pid": null,
                "created_unix": 0, "title": null, "clients": 0, "exited": null,
                "status": {"agent": "claude", "state": "dreaming", "ask": "telepathy",
                           "summary": null, "since_ms": 0, "seq": 0, "seen": false,
                           "hooked": false},
            });
            let reply = serde_json::json!({"t": "ok", "req": req,
                "reply": {"t": "sessions", "sessions": [session]}});
            write_frame(&mut wr, &reply).await.unwrap();
            write_frame(&mut wr, &serde_json::json!({"t": "hologram", "x": 1}))
                .await
                .unwrap();
            let Some(ClientMsg::List { req }) = read_frame(&mut rd).await.unwrap() else {
                panic!("expected List");
            };
            let unreadable = serde_json::json!({"t": "ok", "req": req,
                "reply": {"t": "from_the_future"}});
            write_frame(&mut wr, &unreadable).await.unwrap();
            let Some(ClientMsg::List { req }) = read_frame(&mut rd).await.unwrap() else {
                panic!("expected List");
            };
            let empty = serde_json::json!({"t": "ok", "req": req,
                "reply": {"t": "sessions", "sessions": []}});
            write_frame(&mut wr, &empty).await.unwrap();
            write_frame(
                &mut wr,
                &ServerMsg::Exited {
                    session: 1,
                    code: None,
                },
            )
            .await
            .unwrap();
        });
        let sessions = client.list().await.unwrap();
        assert_eq!(sessions[0].status.state, AgentState::Unknown);
        assert_eq!(sessions[0].status.ask, Some(crate::AskKind::Unknown));
        let err = client.list().await.unwrap_err().to_string();
        assert!(err.contains("valk upgrade"), "{err}");
        assert!(client.list().await.unwrap().is_empty());
        // The unknown push never arrives; the known one after it does.
        assert!(matches!(
            pushes.recv().await,
            Some(ServerMsg::Exited { session: 1, .. })
        ));
        daemon.await.unwrap();
    }
}
