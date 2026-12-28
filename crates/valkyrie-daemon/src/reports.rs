//! The reports unattended runs leave (backlog #450). A session spawned with
//! `SpawnSpec::unattended` never waits on the user. Its first turn end,
//! question, failure or exit files one report here, kept in a file per daemon
//! so it outlives the session and a restart. Queue watchers get the list as
//! `Reports`. Reading one marks it read, and read ones drop off the inbox for
//! history.

use crate::lock::Locked;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
#[cfg(test)]
use valkyrie_proto::PushPolicy;
use valkyrie_proto::{AgentState, AgentStatus, AskKind, RunReport, SessionId, Unattended};

/// The most reports kept. Twelve runs a day is under three weeks of them.
const KEEP: usize = 200;
/// Read reports older than this are dropped.
const KEEP_READ_MS: u64 = 30 * 24 * 3600 * 1000;
/// The longest message kept, in characters: a run's report, not its transcript.
pub(crate) const MESSAGE_MAX: usize = 16_000;

/// What the list pushes: newest first.
pub(crate) type Held = Arc<Vec<RunReport>>;

#[derive(Default, Serialize, Deserialize)]
struct Book {
    next: u64,
    /// Oldest first.
    reports: Vec<RunReport>,
}

/// How an unattended run ended, as its session saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ending {
    pub ok: bool,
    pub why: Option<String>,
    pub message: String,
}

pub struct Reports {
    book: Mutex<Book>,
    path: PathBuf,
    tx: watch::Sender<Held>,
}

impl Reports {
    pub fn load(path: PathBuf) -> Self {
        let book: Book = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let tx = watch::Sender::new(Arc::new(newest_first(&book.reports)));
        Self {
            book: Mutex::new(book),
            path,
            tx,
        }
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<Held> {
        self.tx.subscribe()
    }

    /// Every kept report, newest first.
    #[cfg(test)]
    pub fn list(&self) -> Held {
        self.tx.borrow().clone()
    }

    /// Waits until `n` reports are filed and on disk. A run killed as a test ends
    /// files its report a moment later, which made the folder the test had just
    /// deleted again (backlog #640).
    #[cfg(all(test, unix))]
    pub(crate) fn wait_filed(&self, n: usize) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while self.list().len() < n {
            assert!(std::time::Instant::now() < deadline, "{:?}", self.list());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Files a run's report and pushes the list.
    pub(crate) fn file(
        &self,
        (session, started): (SessionId, u64),
        cwd: PathBuf,
        agent: &str,
        run: &Unattended,
        ending: Ending,
        now_ms: u64,
    ) -> RunReport {
        let mut book = self.book.locked();
        book.next += 1;
        // A job's newest failure is the one that waits (#527). By its name: a
        // fallback run's label says more (#539).
        let name = run.job_name.as_ref().unwrap_or(&run.job);
        for r in &mut book.reports {
            if r.job_name.as_ref().unwrap_or(&r.job) == name {
                r.waiting = false;
            }
        }
        let report = RunReport {
            id: book.next,
            job: run.job.clone(),
            job_name: run.job_name.clone(),
            session,
            started,
            cwd,
            agent: agent.to_owned(),
            ok: ending.ok,
            why: ending.why,
            message: cut(ending.message.trim()),
            at_ms: now_ms,
            read: false,
            push: run.push,
            place: run.place,
            waiting: !ending.ok,
        };
        tracing::info!(id = report.id, session, job = %report.job, ok = report.ok, "filed a report");
        book.reports.push(report.clone());
        prune(&mut book.reports, now_ms);
        self.publish(&book);
        report
    }

    /// Marks report `id` read: its session and when that started, to mark it
    /// seen too.
    pub(crate) fn read(&self, id: u64) -> Result<(SessionId, u64)> {
        let mut book = self.book.locked();
        let Some(r) = book.reports.iter_mut().find(|r| r.id == id) else {
            anyhow::bail!("no report {id}");
        };
        let session = (r.session, r.started);
        if !r.read || r.waiting {
            r.read = true;
            r.waiting = false;
            self.publish(&book);
        }
        Ok(session)
    }

    /// Stops reports `ids` waiting in Needs you (#527): a later run of their
    /// job ended, so its latest failure, if any, is the newer one.
    pub(crate) fn settle(&self, ids: &[u64]) {
        let mut book = self.book.locked();
        let mut changed = false;
        for r in book
            .reports
            .iter_mut()
            .filter(|r| r.waiting && ids.contains(&r.id))
        {
            r.waiting = false;
            changed = true;
        }
        if changed {
            self.publish(&book);
        }
    }

    fn publish(&self, book: &Book) {
        let write = || -> Result<()> {
            if let Some(dir) = self.path.parent() {
                valkyrie_proto::ensure_private_dir(dir)?;
            }
            let tmp = self.path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_string(book)?)?;
            std::fs::rename(&tmp, &self.path)?;
            Ok(())
        };
        if let Err(e) = write() {
            tracing::warn!("couldn't save reports: {e:#}");
        }
        self.tx.send_replace(Arc::new(newest_first(&book.reports)));
    }
}

/// Where an unattended run is, as its session tracks it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Run {
    /// A turn began (or a turn end said what it did): an idle prompt from now
    /// on is the run's end, not its start.
    #[serde(default)]
    pub turned: bool,
    /// The agent's last reply, from its Stop hook.
    #[serde(default)]
    pub last_message: Option<String>,
    /// Its report is filed: one per run.
    #[serde(default)]
    pub reported: bool,
    /// Killed for running too long (backlog #451): why, for its report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub killed: Option<String>,
    /// Ended ok with nothing to say on a quiet job (backlog #514): no report
    /// was filed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
}

/// How a run has ended, if it has: its program exited (`exited`), a turn
/// ended, or it stopped on a question, a permission or an error that nobody is
/// there to answer. `tail` is the screen's last lines, for a program that said
/// nothing else. A rate limit's pause isn't an end: the agent carries on.
pub(crate) fn ending<F: FnOnce() -> String>(
    status: &AgentStatus,
    exited: Option<Option<i32>>,
    run: &Run,
    tail: F,
) -> Option<Ending> {
    let reply = run.last_message.clone().filter(|m| !m.trim().is_empty());
    let mut tail = Some(tail);
    let mut screen =
        || Some(tail.take().map(|f| f()).unwrap_or_default()).filter(|t| !t.trim().is_empty());
    let (ok, why) = match exited {
        Some(_) if run.killed.is_some() => (false, run.killed.clone()),
        Some(Some(0)) => (true, None),
        Some(Some(code)) => (false, Some(format!("exited {code}"))),
        Some(None) => (false, Some("ended without an exit code".to_owned())),
        None => match status.state {
            AgentState::NeedsInput => {
                let why = match status.ask {
                    Some(AskKind::Permission) => "stopped for a permission",
                    Some(AskKind::Question) => "asked a question",
                    _ => "waits for input",
                };
                // What it asks says more than its last reply.
                let message = status.summary.clone().or_else(screen).unwrap_or_default();
                return Some(Ending {
                    ok: false,
                    why: Some(why.to_owned()),
                    message,
                });
            }
            AgentState::Blocked => (false, Some("stopped on an error".to_owned())),
            AgentState::ReviewReady | AgentState::Idle if run.turned => (true, None),
            _ => return None,
        },
    };
    // An exit quotes the screen over the tracker's "exited with code 3": a
    // plain command's output is its report.
    let message = if exited.is_some() {
        reply
            .or_else(&mut screen)
            .or_else(|| status.summary.clone())
    } else {
        reply.or_else(|| status.summary.clone()).or_else(screen)
    };
    Some(Ending {
        ok,
        why,
        message: message.unwrap_or_default(),
    })
}

/// Whether a quiet job's run that ended this way has nothing to say, and so
/// files no report (backlog #514): it ended ok and its output, trimmed, is
/// empty. An agent's output is its final reply; if no reply came, the report's
/// message stands in for it, so a missed hook reports rather than goes quiet.
pub(crate) fn says_nothing(ending: &Ending, run: &Run, agent: bool) -> bool {
    if !ending.ok || run.killed.is_some() {
        return false;
    }
    match (&run.last_message, agent) {
        (Some(reply), true) => reply.trim().is_empty(),
        _ => ending.message.trim().is_empty(),
    }
}

/// Words a failed run's error carries when it never reached its model server:
/// Node's socket errors and the OpenAI SDK's, as pi prints them ("Connection
/// error.: connect ECONNREFUSED 100.64.0.7:8080", "Request timed out.").
const UNREACHABLE_SIGNS: [&str; 9] = [
    "Connection error",
    "Request timed out",
    "ECONNREFUSED",
    "ETIMEDOUT",
    "EHOSTUNREACH",
    "ENETUNREACH",
    "ENOTFOUND",
    "EAI_AGAIN",
    "fetch failed",
];

/// A failed run that never reached its model server (backlog #454) says so,
/// naming the job and the model, whatever a fallback does next. A run killed
/// for its timeout, or one that got an answer, is left as it is.
pub(crate) fn unreachable(ending: Ending, run: &Run, job: &str, command: &[String]) -> Ending {
    if ending.ok
        || run.killed.is_some()
        || !UNREACHABLE_SIGNS.iter().any(|s| ending.message.contains(s))
    {
        return ending;
    }
    let model = model_of(command).map_or_else(String::new, |m| format!(" for {m}"));
    Ending {
        ok: false,
        why: Some(valkyrie_proto::report::UNREACHABLE.to_owned()),
        message: format!(
            "{job}: the model server{model} is unreachable.\n\n{}",
            ending.message.trim()
        ),
    }
}

/// The model an agent's command names: `--model M`, `--model=M` or `-m M`.
fn model_of(command: &[String]) -> Option<&str> {
    command
        .iter()
        .enumerate()
        .find_map(|(i, a)| match a.as_str() {
            "--model" | "-m" => command.get(i + 1).map(String::as_str),
            a => a.strip_prefix("--model="),
        })
}

fn newest_first(reports: &[RunReport]) -> Vec<RunReport> {
    reports.iter().rev().cloned().collect()
}

/// Drops read reports past `KEEP_READ_MS`, then the oldest past `KEEP`, read
/// ones before unread ones.
fn prune(reports: &mut Vec<RunReport>, now_ms: u64) {
    reports.retain(|r| !r.read || now_ms.saturating_sub(r.at_ms) < KEEP_READ_MS);
    while reports.len() > KEEP {
        let at = reports.iter().position(|r| r.read).unwrap_or(0);
        reports.remove(at);
    }
}

fn cut(text: &str) -> String {
    match text.char_indices().nth(MESSAGE_MAX) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run() -> Unattended {
        Unattended {
            job: "mail".into(),
            job_name: None,
            push: PushPolicy::Always,
            quiet: false,
            ..Default::default()
        }
    }

    fn ended(ok: bool, message: &str) -> Ending {
        Ending {
            ok,
            why: (!ok).then(|| "exited 1".into()),
            message: message.into(),
        }
    }

    fn status(state: AgentState, ask: Option<AskKind>, summary: Option<&str>) -> AgentStatus {
        AgentStatus {
            state,
            ask,
            summary: summary.map(str::to_owned),
            ..AgentStatus::new("claude", 0)
        }
    }

    /// A quiet job's run says nothing only when it ended ok with no output
    /// (backlog #514). An agent's output is its final reply; with none heard,
    /// the report's message stands in, so a missed hook still reports.
    #[test]
    fn only_an_ok_run_with_no_output_says_nothing() {
        let plain = Run::default();
        assert!(says_nothing(&ended(true, "  \n "), &plain, false));
        assert!(!says_nothing(
            &ended(true, "URGENT: from the bank"),
            &plain,
            false
        ));
        assert!(!says_nothing(&ended(false, ""), &plain, false));
        let killed = Run {
            killed: Some("timed out after 1 s".into()),
            ..Run::default()
        };
        assert!(!says_nothing(&ended(true, ""), &killed, false));
        let replied = |m: &str| Run {
            turned: true,
            last_message: Some(m.into()),
            ..Run::default()
        };
        // The agent's empty reply is quiet, whatever else the screen shows.
        assert!(says_nothing(
            &ended(true, "warning: deprecated flag"),
            &replied(" \n"),
            true
        ));
        assert!(!says_nothing(
            &ended(true, "x"),
            &replied("All clear."),
            true
        ));
        // No reply heard: the message decides.
        assert!(!says_nothing(&ended(true, "All clear."), &plain, true));
        assert!(says_nothing(&ended(true, ""), &plain, true));
    }

    /// A run the scheduler killed for its timeout (backlog #451) is a failure
    /// that says so, whatever its exit code.
    #[test]
    fn a_timed_out_run_reports_its_timeout() {
        let killed = Run {
            killed: Some("timed out after 30 min".into()),
            ..Run::default()
        };
        let end = ending(
            &status(AgentState::Exited, None, None),
            Some(Some(0)),
            &killed,
            || "partial output".to_owned(),
        )
        .unwrap();
        assert_eq!(
            (end.ok, end.why.as_deref(), end.message.as_str()),
            (false, Some("timed out after 30 min"), "partial output")
        );
    }

    #[test]
    fn a_run_ends_at_its_turn_end_question_failure_or_exit() {
        let fresh = Run::default();
        let turned = Run {
            turned: true,
            last_message: Some("Three new mails, none urgent.".into()),
            ..Run::default()
        };
        let tail = || "$ ".to_owned();
        // An idle prompt before any turn is its start.
        assert_eq!(
            ending(&status(AgentState::Idle, None, None), None, &fresh, tail),
            None
        );
        assert_eq!(
            ending(
                &status(AgentState::Working, None, None),
                None,
                &turned,
                tail
            ),
            None
        );
        assert_eq!(
            ending(&status(AgentState::Paused, None, None), None, &turned, tail),
            None
        );
        let done = ending(
            &status(AgentState::ReviewReady, None, Some("short")),
            None,
            &turned,
            tail,
        )
        .unwrap();
        assert!(done.ok);
        assert_eq!(done.message, "Three new mails, none urgent.");
        let asked = ending(
            &status(
                AgentState::NeedsInput,
                Some(AskKind::Question),
                Some("Which inbox?"),
            ),
            None,
            &turned,
            tail,
        )
        .unwrap();
        assert_eq!(
            (asked.ok, asked.why.as_deref(), asked.message.as_str()),
            (false, Some("asked a question"), "Which inbox?")
        );
        let perm = ending(
            &status(AgentState::NeedsInput, Some(AskKind::Permission), None),
            None,
            &fresh,
            tail,
        )
        .unwrap();
        assert_eq!(perm.why.as_deref(), Some("stopped for a permission"));
        let blocked = ending(
            &status(AgentState::Blocked, None, Some("API error")),
            None,
            &fresh,
            tail,
        )
        .unwrap();
        assert!(!blocked.ok);
        assert_eq!(blocked.message, "API error");
        // A plain command: its exit and the screen's last lines.
        let exited = ending(
            &status(AgentState::Exited, None, None),
            Some(Some(2)),
            &fresh,
            || "disk 91% full".into(),
        )
        .unwrap();
        assert_eq!(
            (exited.ok, exited.why.as_deref(), exited.message.as_str()),
            (false, Some("exited 2"), "disk 91% full")
        );
        assert!(
            ending(
                &status(AgentState::Exited, None, None),
                Some(Some(0)),
                &fresh,
                tail
            )
            .unwrap()
            .ok
        );
    }

    #[test]
    fn filed_reports_persist_newest_first_and_read_once() {
        let dir = std::env::temp_dir().join(format!("valkyrie-reports-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("reports.json");
        let store = Reports::load(path.clone());
        let rx = store.subscribe();
        let a = store.file(
            (1, 5),
            "/tmp".into(),
            "claude",
            &run(),
            ended(true, " Done.\n"),
            10,
        );
        let b = store.file(
            (2, 5),
            "/tmp".into(),
            "claude",
            &run(),
            ended(false, "oops"),
            20,
        );
        assert!(rx.has_changed().unwrap());
        assert_eq!(a.message, "Done.");
        assert_eq!((a.id, b.id), (1, 2));
        let list = store.list();
        assert_eq!(list.iter().map(|r| r.id).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(store.read(1).unwrap(), (1, 5));
        assert!(store.read(9).is_err());

        let again = Reports::load(path);
        let list = again.list();
        assert!(list.iter().find(|r| r.id == 1).unwrap().read);
        assert!(!list.iter().find(|r| r.id == 2).unwrap().read);
        // Ids carry on: never reused.
        assert_eq!(
            again
                .file((3, 5), "/".into(), "pi", &run(), ended(true, "x"), 30)
                .id,
            3
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A fallback run's report is labelled apart from its job's, but it's the
    /// same job: only the newest failure waits, and its success clears it
    /// (backlog #539).
    #[test]
    fn a_fallbacks_report_settles_its_jobs_failure() {
        let dir = std::env::temp_dir().join(format!("valk-reports-fb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let reports = Reports::load(dir.join("reports.json"));
        let file = |label: &str, name: Option<&str>, ok| {
            let run = Unattended {
                job: label.into(),
                job_name: name.map(str::to_owned),
                ..run()
            };
            let end = ended(ok, "x");
            reports.file((1, 1), "/r".into(), "pi", &run, end, 1_000).id
        };
        let waiting = || -> Vec<u64> {
            let list = reports.list();
            list.iter().filter(|r| r.waiting).map(|r| r.id).collect()
        };
        let fallback = "mail (fallback haiku)";
        file("mail", Some("mail"), false);
        let other = file("news", Some("news"), false);
        let second = file(fallback, Some("mail"), false);
        assert_eq!(waiting(), [second, other], "one per job");
        // The job's own next failure replaces its fallback's.
        let third = file("mail", Some("mail"), false);
        assert_eq!(waiting(), [third, other]);
        file(fallback, Some("mail"), true);
        assert_eq!(waiting(), [other], "a fallback's success clears it");
        // One filed without its job's name goes by its label.
        file("news", None, true);
        assert!(waiting().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pruning_drops_old_read_ones_first() {
        let mk = |id: u64, read: bool, at_ms: u64| RunReport {
            id,
            job: "j".into(),
            job_name: None,
            session: 1,
            started: 0,
            cwd: "/".into(),
            agent: "claude".into(),
            ok: true,
            why: None,
            message: String::new(),
            at_ms,
            read,
            push: PushPolicy::Never,
            place: Default::default(),
            waiting: false,
        };
        let now = KEEP_READ_MS + 100;
        let mut list = vec![mk(1, true, 0), mk(2, false, 0), mk(3, true, now)];
        prune(&mut list, now);
        assert_eq!(list.iter().map(|r| r.id).collect::<Vec<_>>(), [2, 3]);

        let mut many: Vec<_> = (0..KEEP as u64).map(|i| mk(i, false, now)).collect();
        many.insert(5, mk(999, true, now));
        prune(&mut many, now);
        assert_eq!(many.len(), KEEP);
        assert!(many.iter().all(|r| r.id != 999));
    }

    #[test]
    fn an_unreachable_model_server_says_so_with_the_job_and_model() {
        let cmd: Vec<String> = ["pi", "-p", "--model", "lan/qwen", "--no-tools", "hi"]
            .map(String::from)
            .into();
        let run = Run::default();
        let refused = ended(
            false,
            "Connection error.: connect ECONNREFUSED 100.64.0.7:8080",
        );
        let e = unreachable(refused, &run, "mail", &cmd);
        assert!(!e.ok);
        assert_eq!(e.why.as_deref(), Some(valkyrie_proto::report::UNREACHABLE));
        assert!(
            e.message
                .starts_with("mail: the model server for lan/qwen is unreachable.")
        );
        assert!(e.message.contains("ECONNREFUSED"));
        let timed = ended(false, "Request timed out.: This operation was aborted");
        assert!(
            unreachable(timed, &run, "mail", &cmd).why.as_deref()
                == Some(valkyrie_proto::report::UNREACHABLE)
        );
        // Another failure, a finished run, and our own timeout stay as they were.
        let other = ended(false, "400 model not found");
        assert_eq!(unreachable(other.clone(), &run, "mail", &cmd), other);
        let fine = ended(true, "Connection error handling is done.");
        assert_eq!(unreachable(fine.clone(), &run, "mail", &cmd), fine);
        let killed = Run {
            killed: Some("timed out after 30 min".into()),
            ..Run::default()
        };
        let refused = ended(false, "Connection error.");
        assert_eq!(unreachable(refused.clone(), &killed, "mail", &cmd), refused);
        assert_eq!(
            model_of(&["claude".into(), "--model=haiku".into()]),
            Some("haiku")
        );
    }

    #[test]
    fn a_long_message_is_cut() {
        let long = "x".repeat(MESSAGE_MAX + 10);
        assert_eq!(cut(&long).chars().count(), MESSAGE_MAX + 1);
    }
}
