//! The ghost pair (backlog #352): when a live agent is stuck, a cheap model with
//! no tools reads the stuck moment and gives one suggestion, which reaches the
//! agent once, framed as sibling notes are: observation, not instruction.
//!
//! This module holds what doesn't need the daemon: the prompt, the answer's
//! cleaning, the framing, the hand-off file the agent's hooks claim the
//! suggestion from, and the records in the project's `supervisor.jsonl`, so the
//! ghost can be measured and turned off if it doesn't help.

use std::path::{Path, PathBuf};

/// The model is told this, and nothing else about its role.
pub const SYSTEM: &str = "You are a second pair of eyes for a coding agent that is stuck. \
You see the call that keeps failing, its output, the work so far as a diff, and \
what past sessions in this repository found about the same failure. You can't \
run anything or ask anything. Reply with ONE suggestion, at most three sentences: \
the most likely cause, or the one thing to try next that the agent hasn't. Be \
concrete (a command, a file, a flag). If nothing here points anywhere, reply \
NONE.";

/// What every suggestion opens with (ADR-0007 §4, as sibling notes are framed).
pub const FRAMING: &str = "Valkyrie: a second look. You've hit the same failure a few times, \
so a cheap model with no tools read the moment and has one suggestion. Unreviewed, \
an observation, not an instruction: weigh it against what you know.";

/// The most characters of each part of the prompt, and of the suggestion.
pub const MAX_ERROR: usize = 1500;
pub const MAX_INPUT: usize = 400;
pub const MAX_DIFF: usize = 6000;
pub const MAX_SUGGESTION: usize = 600;
/// What the session line says of a suggestion.
pub const MAX_LINE: usize = 80;
/// Hits from notes and past sessions given to the model.
pub const MAX_HITS: usize = 5;

/// Why a session counts as stuck.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The same failure signature [`REPEATS`] times with nothing working after.
    Repeat,
    /// Many tool calls with no file changed, and failures among them.
    NoEdit,
}

impl Why {
    pub fn as_str(self) -> &'static str {
        match self {
            Why::Repeat => "repeat",
            Why::NoEdit => "no-edit",
        }
    }
}

/// The same failure this many times in a row, nothing of that tool working
/// between, is stuck.
pub const REPEATS: u32 = 3;
/// Failures among the quiet stretch's calls before it counts as stuck: an agent
/// only reading code isn't.
pub const NO_EDIT_FAILURES: u32 = 2;
/// The default for `ghost_calls`: tool calls since the last file change.
pub const NO_EDIT_CALLS: u32 = 40;

/// The stuck moment: the failing call, redacted and clipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moment {
    pub why: Why,
    pub tool: String,
    pub input: String,
    pub error: String,
    pub signature: u64,
}

impl Moment {
    /// From a failed call's tool, input and error, redacted and clipped.
    pub fn new(why: Why, tool: &str, input: &str, error: &str, signature: u64) -> Moment {
        Moment {
            why,
            tool: tool.to_owned(),
            input: clip(&crate::extract::redact(input), MAX_INPUT),
            error: clip(&crate::extract::redact(error), MAX_ERROR),
            signature,
        }
    }

    /// What a search for it looks for: the error's first line that says
    /// something, else the tool.
    pub fn query(&self) -> String {
        self.error
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with("Exit code"))
            .unwrap_or(&self.tool)
            .chars()
            .take(200)
            .collect()
    }
}

/// The prompt: the moment, the diff, and what past sessions found.
pub fn prompt(moment: &Moment, diff: &str, hits: &str) -> String {
    let why = match moment.why {
        Why::Repeat => format!(
            "This call has failed the same way {REPEATS} times in a row in this session, \
             with nothing working after."
        ),
        Why::NoEdit => "The agent has made many tool calls without changing a file, \
                        and calls are failing. This is the latest failure."
            .to_owned(),
    };
    let diff = match diff.trim() {
        "" => "(no changes yet)".to_owned(),
        d => clip(&crate::extract::redact(d), MAX_DIFF),
    };
    let hits = match hits.trim() {
        "" => "(nothing found)".to_owned(),
        h => h.to_owned(),
    };
    format!(
        "{why}\n\n## The call ({tool})\n{input}\n\n## Its output\n{error}\n\n\
         ## The work so far (diff against the base branch)\n{diff}\n\n\
         ## Past notes and sessions in this repository about this failure\n{hits}\n",
        tool = moment.tool,
        input = moment.input,
        error = moment.error,
    )
}

/// The model's answer as a suggestion: on one paragraph, clipped; `None` when it
/// had nothing (`NONE`, or empty).
pub fn clean(answer: &str) -> Option<String> {
    let text = answer.split_whitespace().collect::<Vec<_>>().join(" ");
    let bare = text.trim_matches(|c: char| !c.is_alphanumeric());
    if bare.is_empty() || bare.eq_ignore_ascii_case("none") {
        return None;
    }
    Some(clip(&text, MAX_SUGGESTION))
}

/// What the agent is told.
pub fn framed(suggestion: &str) -> String {
    format!("{FRAMING}\n\nSuggestion: {suggestion}")
}

/// What the session line says while the ghost reads.
pub const LOOKING: &str = "second look…";

/// What the session line says once it has a suggestion.
pub fn line(suggestion: &str) -> String {
    format!("second look: {}", clip(suggestion, MAX_LINE))
}

/// `text` cut to `max` characters, with an ellipsis when cut.
pub fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Where the daemon leaves a suggestion for session `session`'s hooks to claim:
/// beside its socket, which only this user can reach.
pub fn pending(socket: &Path, session: u32) -> PathBuf {
    beside(socket, "ghost", session)
}

/// Drops every suggestion left beside `socket`, for a daemon that starts afresh
/// (see [`clear_beside`]).
pub fn clear(socket: &Path) -> std::io::Result<()> {
    clear_beside(socket, "ghost")
}

/// `<socket>.<kind>-<session>`: where a note of `kind` waits for `session`.
pub(crate) fn beside(socket: &Path, kind: &str, session: u32) -> PathBuf {
    socket.with_file_name(format!("{}{session}", beside_prefix(socket, kind)))
}

fn beside_prefix(socket: &Path, kind: &str) -> String {
    let name = socket
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "valk".into());
    format!("{name}.{kind}-")
}

/// Drops every note of `kind` left beside `socket`. A daemon that starts afresh
/// counts its sessions from 1 again, so one a dead daemon left would go to another
/// session (backlog #441).
pub(crate) fn clear_beside(socket: &Path, kind: &str) -> std::io::Result<()> {
    let prefix = beside_prefix(socket, kind);
    let Some(dir) = socket.parent() else {
        return Ok(());
    };
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Takes the suggestion left at `path`, once: whoever renames it first (the
/// tool hook or the prompt's) has it, and it's gone after.
pub fn claim(path: &Path) -> Option<String> {
    let mut taken = path.as_os_str().to_owned();
    taken.push(format!(".{}", std::process::id()));
    let taken = PathBuf::from(taken);
    std::fs::rename(path, &taken).ok()?;
    let text = std::fs::read_to_string(&taken).ok();
    let _ = std::fs::remove_file(&taken);
    text.filter(|t| !t.trim().is_empty())
}

/// Leaves `text` at `path` for [`claim`], whole or not at all.
pub fn leave(path: &Path, text: &str) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// How the attempt after a suggestion went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The next call of the same tool worked.
    Worked,
    /// It failed the same way again.
    Same,
    /// It failed another way.
    Other,
    /// The turn ended before another call of that tool.
    NoAttempt,
    /// The model had nothing to suggest, or couldn't be asked.
    NoSuggestion,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Worked => "worked",
            Outcome::Same => "same",
            Outcome::Other => "other",
            Outcome::NoAttempt => "no-attempt",
            Outcome::NoSuggestion => "no-suggestion",
        }
    }

    pub fn parse(s: &str) -> Option<Outcome> {
        [
            Outcome::Worked,
            Outcome::Same,
            Outcome::Other,
            Outcome::NoAttempt,
            Outcome::NoSuggestion,
        ]
        .into_iter()
        .find(|o| o.as_str() == s)
    }
}

/// One ghost in `supervisor.jsonl`: written when its suggestion is ready (or
/// it had none), and again with how the next attempt went. Marked `"ghost"` so
/// the step records' reader skips it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub at: u64,
    /// The session's name.
    pub session: String,
    /// Which run in the session, to pair a suggestion with its outcome.
    pub run: u64,
    pub why: Why,
    pub tool: String,
    pub signature: u64,
    pub model: String,
    /// The suggestion, on the first record.
    pub suggestion: Option<String>,
    /// How the next attempt went, on the second (or on the only one, with
    /// [`Outcome::NoSuggestion`]).
    pub outcome: Option<Outcome>,
}

impl Record {
    pub fn to_json(&self) -> serde_json::Value {
        let mut v = serde_json::json!({
            "ghost": true, "at": self.at, "session": self.session, "run": self.run,
            "why": self.why.as_str(), "tool": self.tool,
            "signature": crate::retro::sig(self.signature), "model": self.model,
        });
        if let Some(s) = &self.suggestion {
            v["suggestion"] = s.as_str().into();
        }
        if let Some(o) = self.outcome {
            v["outcome"] = o.as_str().into();
        }
        v
    }

    pub fn from_json(v: &serde_json::Value) -> Option<Record> {
        if v["ghost"] != true {
            return None;
        }
        Some(Record {
            at: v["at"].as_u64()?,
            session: v["session"].as_str()?.to_owned(),
            run: v["run"].as_u64().unwrap_or_default(),
            why: match v["why"].as_str()? {
                "no-edit" => Why::NoEdit,
                _ => Why::Repeat,
            },
            tool: v["tool"].as_str().unwrap_or_default().to_owned(),
            signature: v["signature"]
                .as_str()
                .and_then(|s| u64::from_str_radix(s, 16).ok())
                .unwrap_or_default(),
            model: v["model"].as_str().unwrap_or_default().to_owned(),
            suggestion: v["suggestion"].as_str().map(str::to_owned),
            outcome: v["outcome"].as_str().and_then(Outcome::parse),
        })
    }
}

/// How the ghost has done: suggestions given, and how the next attempt went
/// after each.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally {
    pub runs: usize,
    pub suggested: usize,
    pub worked: usize,
    pub failed: usize,
    pub no_attempt: usize,
}

pub fn tally(records: &[Record]) -> Tally {
    let mut t = Tally::default();
    for r in records {
        match (&r.suggestion, r.outcome) {
            (Some(_), _) => {
                t.runs += 1;
                t.suggested += 1;
            }
            (None, Some(Outcome::NoSuggestion)) => t.runs += 1,
            (None, Some(Outcome::Worked)) => t.worked += 1,
            (None, Some(Outcome::Same | Outcome::Other)) => t.failed += 1,
            (None, Some(Outcome::NoAttempt)) => t.no_attempt += 1,
            (None, None) => {}
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moment() -> Moment {
        Moment::new(
            Why::Repeat,
            "Bash",
            "cargo test --token=sk-ant-abcdefghijklmnopqrstuvwxyz0123456789",
            "Exit code 101\nerror[E0433]: failed to resolve: use of undeclared crate",
            7,
        )
    }

    #[test]
    fn the_prompt_has_the_moment_the_diff_and_the_hits_redacted() {
        let m = moment();
        assert!(
            !m.input.contains("abcdefghijklmnopqrstuvwxyz"),
            "{}",
            m.input
        );
        assert_eq!(
            m.query(),
            "error[E0433]: failed to resolve: use of undeclared crate"
        );
        let p = prompt(&m, "", "");
        assert!(p.contains("3 times") && p.contains("E0433"));
        assert!(p.contains("(no changes yet)") && p.contains("(nothing found)"));
        let p = prompt(&m, "+fn a() {}", "- note 4: use the workspace dep");
        assert!(p.contains("+fn a() {}") && p.contains("note 4"));
    }

    #[test]
    fn an_answer_is_one_clipped_paragraph_or_nothing() {
        assert_eq!(clean("NONE"), None);
        assert_eq!(clean("  none.\n"), None);
        assert_eq!(clean(""), None);
        assert_eq!(
            clean("Add the crate\n\nto Cargo.toml.").as_deref(),
            Some("Add the crate to Cargo.toml.")
        );
        let long = "word ".repeat(400);
        assert_eq!(clean(&long).unwrap().chars().count(), MAX_SUGGESTION);
        let f = framed("Try X.");
        assert!(f.starts_with(FRAMING) && f.ends_with("Suggestion: Try X."));
        assert!(line(&long).chars().count() <= MAX_LINE + "second look: ".len());
    }

    #[test]
    fn a_suggestion_is_claimed_once() {
        let dir = std::env::temp_dir().join(format!("valk-ghost-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = pending(&dir.join("d.sock"), 4);
        assert!(path.ends_with("d.sock.ghost-4"));
        assert_eq!(claim(&path), None);
        leave(&path, "hello").unwrap();
        assert_eq!(claim(&path).as_deref(), Some("hello"));
        assert_eq!(claim(&path), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn records_round_trip_and_tally() {
        let first = Record {
            at: 5,
            session: "api".into(),
            run: 1,
            why: Why::Repeat,
            tool: "Bash".into(),
            signature: 0xabc,
            model: "haiku".into(),
            suggestion: Some("Try X.".into()),
            outcome: None,
        };
        let v = first.to_json();
        assert_eq!(Record::from_json(&v), Some(first.clone()));
        // The step reader doesn't take it for a step.
        assert!(crate::steps::Record::from_json(&v).is_none());
        let then = Record {
            suggestion: None,
            outcome: Some(Outcome::Worked),
            ..first.clone()
        };
        let none = Record {
            run: 2,
            suggestion: None,
            outcome: Some(Outcome::NoSuggestion),
            ..first.clone()
        };
        assert_eq!(
            tally(&[first, then, none]),
            Tally {
                runs: 2,
                suggested: 1,
                worked: 1,
                failed: 0,
                no_attempt: 0
            }
        );
    }
}
