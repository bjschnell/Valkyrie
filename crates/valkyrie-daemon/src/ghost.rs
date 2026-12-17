//! The ghost pair (backlog #352): a session's stuck detector, and the run of a
//! cheap, tool-less model on the stuck moment.
//!
//! Stuck is the same failure signature (ADR-0011) [`ghost::REPEATS`] times with
//! nothing of that tool working after, or `ghost_calls` tool calls with no file
//! changed and failures among them. At most one ghost a session an hour, only with
//! the supervisor and Context on, `ghost` not off, and the week's quota under
//! `quota_hold`. Its one suggestion is left for the agent's hooks to claim on its
//! next tool call or prompt, and how the next call of that tool went is recorded
//! beside it in `supervisor.jsonl`.

use crate::Registry;
use crate::lock::Locked;
use crate::session::Session;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use valkyrie_context::ghost::{self, Moment, Outcome, Why};

/// One ghost a session per this long.
const COOLDOWN_MS: u64 = 60 * 60 * 1000;
/// Longest the model gets.
const ASK_TIMEOUT: Duration = Duration::from_secs(90);
/// The default model: the cheapest Claude.
pub(crate) const MODEL: &str = "haiku";

/// A session's stuck detector and its ghost's progress.
#[derive(Debug, Default)]
pub(crate) struct Ghost {
    /// Failures since that tool last worked, by signature: the tool, and how many.
    fails: HashMap<u64, (String, u32)>,
    /// Tool calls since a file last changed, and how many of them failed.
    calls: u32,
    failed: u32,
    /// When the last ghost started (ms), and whether it's still reading.
    started: Option<u64>,
    running: bool,
    /// Runs so far in the session.
    run: u64,
    /// What the session line says.
    line: Option<String>,
    /// The suggestion out: what the next call of its tool will tell.
    out: Option<Out>,
}

#[derive(Debug, Clone)]
struct Out {
    run: u64,
    why: Why,
    tool: String,
    signature: u64,
    model: String,
    /// The agent has it: the next call of `tool` is the attempt.
    delivered: bool,
}

/// What a hook told the detector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Heard {
    /// Stuck, and no ghost in the last hour: the moment to read.
    Stuck(Moment),
    /// How the attempt after a suggestion went, for the record.
    Outcome(ghost::Record),
}

impl Ghost {
    /// Takes a hook of the session's own agent at `now` (ms); `calls` is the
    /// no-change stretch that counts as stuck.
    pub(crate) fn note(&mut self, payload: &Value, now: u64, calls: u32) -> Option<Heard> {
        // A subagent's calls are its own conversation's.
        if !payload["agent_id"].is_null() {
            return None;
        }
        let event = payload["hook_event_name"].as_str()?;
        let tool = payload["tool_name"].as_str().unwrap_or_default();
        // The call whose hook handed the suggestion over isn't the attempt.
        let handing = payload["valk_ghost_delivered"] == true;
        let heard = match event {
            "PostToolUseFailure" if payload["is_interrupt"] != true => {
                let error = payload["error"].as_str().unwrap_or_default();
                let signature = valkyrie_context::retro::signature(tool, error);
                let outcome = self.attempted(tool, |out| match out.signature == signature {
                    true => Outcome::Same,
                    false => Outcome::Other,
                });
                let count = {
                    let entry = self
                        .fails
                        .entry(signature)
                        .or_insert_with(|| (tool.to_owned(), 0));
                    entry.1 += 1;
                    entry.1
                };
                self.calls += 1;
                self.failed += 1;
                let why = if count >= ghost::REPEATS {
                    Some(Why::Repeat)
                } else if self.calls >= calls && self.failed >= ghost::NO_EDIT_FAILURES {
                    Some(Why::NoEdit)
                } else {
                    None
                };
                outcome.or_else(|| {
                    let why = why.filter(|_| self.free(now))?;
                    let input = brief(&payload["tool_input"]);
                    Some(Heard::Stuck(Moment::new(
                        why, tool, &input, error, signature,
                    )))
                })
            }
            "PostToolUse" => {
                let outcome = self.attempted(tool, |_| Outcome::Worked);
                self.fails.retain(|_, (t, _)| t != tool);
                self.calls += 1;
                if !crate::activity::edited(tool, &payload["tool_input"]).is_empty() {
                    self.calls = 0;
                    self.failed = 0;
                }
                outcome
            }
            // A turn's end: an attempt that never came. One a policy kept going
            // isn't an end.
            "Stop" if payload["valk_continued"].is_null() => self
                .out
                .take_if(|o| o.delivered)
                .map(|o| Heard::Outcome(self.record(o, Outcome::NoAttempt))),
            _ => None,
        };
        if handing {
            self.delivered();
        }
        heard
    }

    /// The outcome of a delivered suggestion, if `tool` is its tool.
    fn attempted(&mut self, tool: &str, how: impl Fn(&Out) -> Outcome) -> Option<Heard> {
        let out = self.out.take_if(|o| o.delivered && o.tool == tool)?;
        let outcome = how(&out);
        Some(Heard::Outcome(self.record(out, outcome)))
    }

    fn record(&mut self, out: Out, outcome: Outcome) -> ghost::Record {
        self.line = None;
        ghost::Record {
            at: 0,
            session: String::new(),
            run: out.run,
            why: out.why,
            tool: out.tool,
            signature: out.signature,
            model: out.model,
            suggestion: None,
            outcome: Some(outcome),
        }
    }

    /// No ghost reading, none out, and none in the last hour.
    fn free(&self, now: u64) -> bool {
        !self.running
            && self.out.is_none()
            && self
                .started
                .is_none_or(|at| now.saturating_sub(at) >= COOLDOWN_MS)
    }

    /// Starts a ghost at `now`, if one may: its run number.
    pub(crate) fn start(&mut self, now: u64) -> Option<u64> {
        if !self.free(now) {
            return None;
        }
        self.running = true;
        self.started = Some(now);
        self.run += 1;
        self.line = Some(ghost::LOOKING.to_owned());
        self.fails.clear();
        self.calls = 0;
        self.failed = 0;
        Some(self.run)
    }

    /// The ghost of `moment` came back with `suggestion` (or nothing).
    pub(crate) fn ready(
        &mut self,
        run: u64,
        moment: &Moment,
        model: &str,
        suggestion: Option<&str>,
    ) {
        if run != self.run {
            return;
        }
        self.running = false;
        self.line = suggestion.map(ghost::line);
        self.out = suggestion.map(|_| Out {
            run,
            why: moment.why,
            tool: moment.tool.clone(),
            signature: moment.signature,
            model: model.to_owned(),
            delivered: false,
        });
    }

    /// The agent has the suggestion: its next call of the tool is the attempt.
    pub(crate) fn delivered(&mut self) {
        if let Some(out) = &mut self.out {
            out.delivered = true;
        }
    }

    pub(crate) fn line(&self) -> Option<String> {
        self.line.clone()
    }
}

/// A tool input in brief: the command, the file, else the JSON.
fn brief(input: &Value) -> String {
    ["command", "file_path", "notebook_path", "pattern", "url"]
        .iter()
        .find_map(|k| input[k].as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| input.to_string())
}

/// The no-change stretch that counts as stuck: `ghost_calls`, else
/// [`ghost::NO_EDIT_CALLS`].
pub(crate) fn calls() -> u32 {
    valkyrie_proto::setting("ghost_calls")
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(ghost::NO_EDIT_CALLS)
}

/// Whether the ghost may run: `ghost` not off (`$VALK_GHOST` over it).
fn enabled() -> bool {
    valkyrie_proto::setting_on("VALK_GHOST", "ghost")
}

/// What runs a ghost: the agent, and its model (`None`: the agent's own default).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Runner {
    agent: String,
    model: Option<String>,
}

impl Runner {
    /// For a session of `session_agent`: `ghost_agent` if set, else the session's
    /// own agent (backlog #395). Claude's model is `ghost_model`, else
    /// [`MODEL`]; Codex's is `ghost_codex_model`, else Codex's default; pi's is
    /// `ghost_pi_model`, else pi's default (backlog #432); Copilot's is
    /// `ghost_copilot_model`, else its auto choice (backlog #461).
    fn for_session(session_agent: &str) -> Self {
        let set = |key: &str| valkyrie_proto::setting(key).filter(|v| !v.trim().is_empty());
        Self::pick(session_agent, set("ghost_agent"), |agent| match agent {
            "codex" => set("ghost_codex_model"),
            "pi" => set("ghost_pi_model"),
            "copilot" => set("ghost_copilot_model"),
            _ => set("ghost_model"),
        })
    }

    fn pick(
        session_agent: &str,
        agent: Option<String>,
        model: impl Fn(&str) -> Option<String>,
    ) -> Self {
        let agent = agent.unwrap_or_else(|| session_agent.to_owned());
        let model = match agent.as_str() {
            "claude" => Some(model("claude").unwrap_or_else(|| MODEL.into())),
            other => model(other),
        };
        Self { agent, model }
    }

    /// Why it can't run, if it can't.
    fn unsupported(&self) -> Option<String> {
        (!matches!(self.agent.as_str(), "claude" | "codex" | "pi" | "copilot"))
            .then(|| format!("ghost_agent = {} isn't supported", self.agent))
    }

    fn command(&self) -> Vec<String> {
        use valkyrie_context::model;
        match self.agent.as_str() {
            "codex" => model::codex_command(self.model.as_deref(), ghost::SYSTEM),
            "pi" => model::pi_command(self.model.as_deref(), ghost::SYSTEM),
            "copilot" => model::copilot_command(self.model.as_deref(), ghost::SYSTEM),
            _ => model::command_with(self.model.as_deref().unwrap_or(MODEL), ghost::SYSTEM),
        }
    }

    /// The runner's answer to `prompt`, run in `dir` (Copilot's in a private
    /// folder of its own, where its prompt file is).
    fn ask(&self, prompt: &str, dir: &Path) -> anyhow::Result<String> {
        let command = self.command();
        match self.agent.as_str() {
            "copilot" => valkyrie_context::model::ask_copilot(&command, prompt, ASK_TIMEOUT),
            _ => valkyrie_context::model::ask(&command, prompt, dir, ASK_TIMEOUT),
        }
    }

    /// What the record names: the model, else the agent's default.
    fn label(&self) -> String {
        self.model.clone().unwrap_or_else(|| self.agent.clone())
    }
}

/// What the agent's checkout changed against its base branch, at most
/// [`ghost::MAX_DIFF`] characters (the prompt clips it again).
fn diff(dir: &Path) -> String {
    let git = |args: &[&str]| -> Option<String> {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let base = crate::work::default_branch_at(dir)
        .and_then(|b| {
            git(&["merge-base", "HEAD", &format!("origin/{b}")])
                .or_else(|| git(&["merge-base", "HEAD", &b]))
        })
        .map(|s| s.trim().to_owned());
    let range = base.as_deref().unwrap_or("HEAD");
    let text = git(&["diff", "--no-color", "--no-ext-diff", range]).unwrap_or_default();
    ghost::clip(&text, ghost::MAX_DIFF * 2)
}

impl Registry {
    /// Whether a ghost may start now, and why not when it may not.
    fn ghost_held(&self, s: &Session) -> Option<String> {
        if !enabled() {
            return Some("ghost is off".into());
        }
        if !self.supervisor.locked().on() || !crate::supervise::context_on() {
            return Some("supervisor or context is off".into());
        }
        // Only their hooks hand a suggestion over.
        let agent = s.agent_behind().unwrap_or_default();
        if !matches!(agent.as_str(), "claude" | "codex" | "pi" | "copilot") {
            return Some("not a Claude, Codex, pi or Copilot session".into());
        }
        if let Some(why) = Runner::for_session(&agent).unsupported() {
            return Some(why);
        }
        crate::quota::held_back(
            self.quota.borrow().as_deref(),
            crate::quota::hold(),
            crate::context::now_secs(),
        )
    }

    /// Starts a ghost on `moment` in session `s`, unless one is held back.
    pub(crate) fn start_ghost(self: &Arc<Self>, s: &Arc<Session>, moment: Moment) {
        if let Some(why) = self.ghost_held(s) {
            tracing::debug!(session = s.id, "no ghost: {why}");
            return;
        }
        let Some(run) = s.ghost_start() else {
            return;
        };
        let registry = self.clone();
        let s = s.clone();
        tokio::task::spawn_blocking(move || registry.run_ghost(&s, run, moment));
    }

    fn run_ghost(&self, s: &Arc<Session>, run: u64, moment: Moment) {
        use valkyrie_context::{recall, served};
        let runner = Runner::for_session(&s.agent_behind().unwrap_or_default());
        let model = runner.label();
        let info = s.info();
        let root = valkyrie_context::project::root(&info.cwd);
        let now = crate::context::now_secs();
        // What past sessions say about it, logged as served to the session.
        let labels = self.context.locked().labels(&root);
        let files = recall::session_files(&recall::claude_home(), &root);
        let logs = recall::event_logs(&self.host.transcript_dir);
        let mut hits = recall::search(&labels, &files, &logs, &root, &moment.query());
        hits.truncate(ghost::MAX_HITS);
        recall::resolve(&root, &mut hits);
        let found: Vec<_> = hits
            .iter()
            .map(|h| served::FoundServe {
                session: format!("valk:{}", s.id),
                found: h.found(),
                layer: served::Layer::Ghost,
                at: now,
            })
            .collect();
        if let Err(e) = self.context.locked().record_found(&root, &found, now) {
            tracing::debug!("ghost's hits not logged: {e:#}");
        }
        let hits = match hits.is_empty() {
            true => String::new(),
            false => recall::render(&hits),
        };
        let prompt = ghost::prompt(&moment, &diff(&info.cwd), &hits);
        let answer = runner
            .ask(&prompt, &info.cwd)
            .inspect_err(|e| tracing::debug!(session = s.id, "ghost failed: {e:#}"))
            .ok();
        let suggestion = answer.as_deref().and_then(ghost::clean);
        if let Some(text) = &suggestion {
            let path = ghost::pending(&self.host.socket, s.id);
            if let Err(e) = ghost::leave(&path, &ghost::framed(text)) {
                tracing::debug!("ghost's suggestion not left: {e:#}");
                s.ghost_ready(run, &moment, &model, None);
                return;
            }
        }
        s.ghost_ready(run, &moment, &model, suggestion.as_deref());
        let record = ghost::Record {
            at: crate::context::now_secs(),
            session: info.name.clone(),
            run,
            why: moment.why,
            tool: moment.tool.clone(),
            signature: moment.signature,
            model,
            outcome: suggestion.is_none().then_some(Outcome::NoSuggestion),
            suggestion,
        };
        if let Err(e) = self
            .context
            .locked()
            .record_ghost(&root, &record, record.at)
        {
            tracing::debug!("ghost not recorded: {e:#}");
        }
    }

    /// Records how the attempt after a ghost's suggestion went.
    pub(crate) fn ghost_outcome(&self, s: &Session, mut record: ghost::Record) {
        let info = s.info();
        let root = valkyrie_context::project::root(&info.cwd);
        record.at = crate::context::now_secs();
        record.session = info.name;
        let _ = std::fs::remove_file(ghost::pending(&self.host.socket, s.id));
        if let Err(e) = self
            .context
            .locked()
            .record_ghost(&root, &record, record.at)
        {
            tracing::debug!("ghost outcome not recorded: {e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fail(tool: &str, error: &str) -> Value {
        json!({"hook_event_name": "PostToolUseFailure", "tool_name": tool,
               "tool_input": {"command": "cargo build"}, "error": error})
    }

    fn ok(tool: &str) -> Value {
        json!({"hook_event_name": "PostToolUse", "tool_name": tool,
               "tool_input": {"command": "ls"}})
    }

    fn stuck(h: Option<Heard>) -> Moment {
        match h {
            Some(Heard::Stuck(m)) => m,
            other => panic!("not stuck: {other:?}"),
        }
    }

    fn outcome(h: Option<Heard>) -> Outcome {
        match h {
            Some(Heard::Outcome(r)) => r.outcome.unwrap(),
            other => panic!("no outcome: {other:?}"),
        }
    }

    #[test]
    fn the_ghost_runs_on_the_sessions_own_agent_unless_ghost_agent_says() {
        let models = |agent: &str| match agent {
            "codex" => None,
            _ => Some("sonnet".to_owned()),
        };
        let r = Runner::pick("codex", None, models);
        assert_eq!((r.agent.as_str(), r.model.as_deref()), ("codex", None));
        assert_eq!(r.label(), "codex");
        assert_eq!(r.unsupported(), None);
        let r = Runner::pick("codex", Some("claude".into()), models);
        assert_eq!(
            (r.agent.as_str(), r.model.as_deref()),
            ("claude", Some("sonnet"))
        );
        // Claude's default is Haiku.
        let r = Runner::pick("claude", None, |_| None);
        assert_eq!(r.model.as_deref(), Some(MODEL));
        assert!(
            Runner::pick("claude", Some("gemini".into()), |_| None)
                .unsupported()
                .is_some()
        );
        // Copilot's ghost is Copilot, on its auto choice unless
        // ghost_copilot_model says (backlog #461).
        let r = Runner::pick("copilot", None, |_| None);
        assert_eq!((r.agent.as_str(), r.model.as_deref()), ("copilot", None));
        assert_eq!(r.unsupported(), None);
        // pi's ghost is pi, on pi's default model unless ghost_pi_model says.
        let r = Runner::pick("pi", None, |_| None);
        assert_eq!((r.agent.as_str(), r.model.as_deref()), ("pi", None));
        assert_eq!(r.unsupported(), None);
    }

    #[test]
    fn a_codex_failure_counts_like_claudes() {
        // What `valk hook codex` sends for a call its rollout says failed.
        let codex = |e: &str| {
            let mut p = fail("Bash", e);
            p["valk_codex_failed"] = true.into();
            p
        };
        let mut g = Ghost::default();
        let e = "Exit code 101\nerror[E0425]";
        assert_eq!(g.note(&codex(e), 0, 40), None);
        assert_eq!(g.note(&codex(e), 0, 40), None);
        assert_eq!(stuck(g.note(&codex(e), 0, 40)).why, Why::Repeat);
    }

    #[test]
    fn the_same_failure_three_times_is_stuck_unless_the_tool_worked_between() {
        let mut g = Ghost::default();
        let e = "Exit code 1\nerror: linker `cc` not found";
        assert_eq!(g.note(&fail("Bash", e), 0, 40), None);
        assert_eq!(g.note(&fail("Bash", e), 0, 40), None);
        // The tool worked: it starts over.
        assert_eq!(g.note(&ok("Bash"), 0, 40), None);
        assert_eq!(g.note(&fail("Bash", e), 0, 40), None);
        assert_eq!(g.note(&fail("Bash", e), 0, 40), None);
        // Another tool working says nothing about this one.
        assert_eq!(g.note(&ok("Read"), 0, 40), None);
        let m = stuck(g.note(&fail("Bash", e), 0, 40));
        assert_eq!((m.why, m.tool.as_str()), (Why::Repeat, "Bash"));
        assert_eq!(m.input, "cargo build");
        // A subagent's and an interrupted call's don't count.
        let mut g = Ghost::default();
        for _ in 0..3 {
            let mut sub = fail("Bash", e);
            sub["agent_id"] = "a1".into();
            assert_eq!(g.note(&sub, 0, 40), None);
            let mut stop = fail("Bash", e);
            stop["is_interrupt"] = true.into();
            assert_eq!(g.note(&stop, 0, 40), None);
        }
    }

    #[test]
    fn many_calls_without_an_edit_and_with_failures_is_stuck() {
        let mut g = Ghost::default();
        for _ in 0..8 {
            assert_eq!(g.note(&ok("Read"), 0, 10), None);
        }
        assert_eq!(g.note(&fail("Bash", "a"), 0, 10), None);
        // Ten calls, but one failure only.
        assert_eq!(g.note(&ok("Grep"), 0, 10), None);
        let m = stuck(g.note(&fail("Grep", "b"), 0, 10));
        assert_eq!(m.why, Why::NoEdit);
        // An edit starts the stretch over.
        let edit = json!({"hook_event_name": "PostToolUse", "tool_name": "Edit",
                          "tool_input": {"file_path": "/r/a.rs"}});
        let mut g = Ghost::default();
        for _ in 0..9 {
            g.note(&ok("Read"), 0, 10);
        }
        g.note(&fail("Bash", "a"), 0, 10);
        g.note(&edit, 0, 10);
        assert_eq!(g.note(&fail("Bash", "b"), 0, 10), None);
    }

    #[test]
    fn one_ghost_an_hour_and_the_next_attempt_is_its_outcome() {
        let mut g = Ghost::default();
        let e = "boom";
        g.note(&fail("Bash", e), 0, 40);
        g.note(&fail("Bash", e), 0, 40);
        let m = stuck(g.note(&fail("Bash", e), 1000, 40));
        let run = g.start(1000).unwrap();
        assert_eq!(g.line().as_deref(), Some(ghost::LOOKING));
        // Reading: no second one.
        assert_eq!(g.start(1000), None);
        g.ready(run, &m, "haiku", Some("Install cc."));
        assert_eq!(g.line().as_deref(), Some("second look: Install cc."));
        // Not handed over yet: a call of the tool isn't the attempt.
        assert_eq!(g.note(&ok("Bash"), 2000, 40), None);
        // The call whose hook hands it over isn't either.
        let mut handing = fail("Bash", e);
        handing["valk_ghost_delivered"] = true.into();
        assert_eq!(g.note(&handing, 3000, 40), None);
        // Another tool's call isn't.
        assert_eq!(g.note(&ok("Read"), 3000, 40), None);
        assert_eq!(outcome(g.note(&ok("Bash"), 4000, 40)), Outcome::Worked);
        assert_eq!(g.line(), None);
        // Stuck again within the hour: no ghost.
        for _ in 0..5 {
            assert_eq!(g.note(&fail("Bash", e), 5000, 40), None);
        }
        assert_eq!(g.start(5000), None);
        // An hour after the last one started, there may be another.
        stuck(g.note(&fail("Bash", e), 1000 + COOLDOWN_MS, 40));
    }

    #[test]
    fn a_failed_attempt_or_a_turn_end_is_the_outcome_too() {
        let setup = || {
            let mut g = Ghost::default();
            let m = Moment::new(
                Why::Repeat,
                "Bash",
                "x",
                "boom",
                valkyrie_context::retro::signature("Bash", "boom"),
            );
            let run = g.start(0).unwrap();
            g.ready(run, &m, "haiku", Some("Try y."));
            g.delivered();
            g
        };
        let mut g = setup();
        assert_eq!(outcome(g.note(&fail("Bash", "boom"), 1, 40)), Outcome::Same);
        let mut g = setup();
        assert_eq!(
            outcome(g.note(&fail("Bash", "other"), 1, 40)),
            Outcome::Other
        );
        let mut g = setup();
        let stop = json!({"hook_event_name": "Stop"});
        assert_eq!(outcome(g.note(&stop, 1, 40)), Outcome::NoAttempt);
        // No suggestion: nothing out, the line goes.
        let mut g = Ghost::default();
        let m = Moment::new(Why::Repeat, "Bash", "x", "boom", 1);
        let run = g.start(0).unwrap();
        g.ready(run, &m, "haiku", None);
        assert_eq!(g.line(), None);
        assert_eq!(g.note(&stop, 1, 40), None);
    }
}
