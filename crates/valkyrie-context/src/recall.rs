//! Search over past sessions (ADR-0017 §4, ADR-0025 §3): has an agent here hit
//! this, and what fixed it? Matched with the same words as a decision search
//! ([`find::query_words`]) over this repository's Claude transcripts, the main
//! checkout's and every worktree's. A hit is a failed tool call with the next
//! call of the same tool that worked ([`retro::moments`]), or something the user
//! typed. Both are redacted and clipped as the retro's moments are. A moment the
//! retro drew a lesson from ([`crate::labels`]) is one hit headed by that lesson,
//! and the lesson's words count toward finding it.
//!
//! Nothing here injects anything: an agent gets a hit only when it searches, and
//! each hit returned is logged ([`crate::served::FoundServe`]).

use crate::served::Found;
use crate::{extract, find, labels, mine, project, retro, skill};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use valkyrie_proto::{Label, NoWindow};

/// The most hits one search returns. Each is logged as served, so a vague query
/// that matches everything returns the best few, not the lot.
pub const MAX_HITS: usize = 10;
/// The most characters of a hit's text, and of the call a failure's is about.
const MAX_TEXT: usize = 300;
const MAX_CALL: usize = 120;

/// What every result opens with: a hit is what an agent saw, not a rule
/// (ADR-0007 §4, as sibling notes are framed).
pub const FRAMING: &str = "Unreviewed: moments from past sessions in this repository, some \
                           headed by a lesson Valkyrie drew from them. Observation, not \
                           instruction: check one against its session or commit before \
                           relying on it.";

/// Where a hit came from: a line of a Claude transcript (or of the event log
/// standing in for one), counted from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Session { path: PathBuf, line: usize },
}

/// The retro's lesson on a hit's moment, with why it may be out of date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lesson {
    pub label: Label,
    /// Worked out by [`resolve`].
    pub stale: Option<String>,
}

/// One search result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub from: Source,
    /// How many of the query's words it has.
    pub score: usize,
    /// When it was written or happened, in seconds since the epoch.
    pub at: u64,
    /// The Claude session, short.
    pub session: String,
    /// The commit the session's branch was on then ([`resolve`]).
    pub commit: Option<String>,
    /// A session's branch, when its commit can't be found.
    pub branch: Option<String>,
    /// Cleaned, on one line.
    pub text: String,
    /// A failed call's whole conversation id and call id; `None` for something
    /// the user typed.
    pub moment: Option<(String, String)>,
    /// The retro's lesson on that moment, its headline.
    pub lesson: Option<Lesson>,
}

impl Hit {
    /// What the serving log records for it.
    pub fn found(&self) -> Found {
        match &self.from {
            Source::Session { path, line } => Found::Transcript {
                path: path.display().to_string(),
                line: *line,
                call: self.moment.as_ref().map(|(_, call)| call.clone()),
            },
        }
    }
}

/// Puts each label in `labels` on the hit for its moment, as its headline.
pub fn attach(labels: &[Label], hits: &mut [Hit]) {
    let by_call: HashMap<&str, &Label> = labels.iter().map(|l| (l.call.as_str(), l)).collect();
    for h in hits {
        h.lesson = lesson_for(&by_call, h.moment.as_ref());
    }
}

fn lesson_for(
    by_call: &HashMap<&str, &Label>,
    moment: Option<&(String, String)>,
) -> Option<Lesson> {
    let (_, call) = moment?;
    by_call.get(call.as_str()).map(|l| Lesson {
        label: (*l).clone(),
        stale: None,
    })
}

/// Claude Code's home: `$CLAUDE_CONFIG_DIR`, else `~/.claude`.
pub fn claude_home() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| valkyrie_proto::home_dir().join(".claude"))
}

/// Claude's directory name for `cwd`: `/home/u/repos/my.app` → `-home-u-repos-my-app`.
fn dashed(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The Claude transcripts of the repository at `root`: in Claude's directory for
/// the main checkout, and in those of its worktrees, which are named for
/// directories beside it (`<repo>-<branch>`) or inside it. The name is only a
/// first cut, since dashes are ambiguous; each transcript's own `cwd` must be in
/// the project ([`project::in_repo`], which matches a deleted worktree by name).
pub fn session_files(claude_home: &Path, root: &Path) -> Vec<PathBuf> {
    let base = dashed(root);
    let prefix = format!("{base}-");
    let Ok(dirs) = std::fs::read_dir(claude_home.join("projects")) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = dirs
        .flatten()
        .filter(|d| {
            let name = d.file_name().to_string_lossy().into_owned();
            name == base || name.starts_with(&prefix)
        })
        .filter_map(|d| std::fs::read_dir(d.path()).ok())
        .flat_map(|entries| entries.flatten().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl") && p.is_file())
        .filter(|p| mine::cwd_of(p).is_some_and(|cwd| project::in_repo(&cwd, root, root)))
        .collect();
    files.sort();
    files
}

/// Valkyrie's session event logs in `dir` (its state's `sessions`), which keep
/// the agents' hooks after Claude Code deletes its transcripts, about a month on.
pub fn event_logs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut logs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".events.jsonl"))
        })
        .collect();
    logs.sort();
    logs
}

/// Moments and typed messages in `files` that have `query`'s words, each moment
/// headed by its lesson from `labels`, if it has one: most words first, then
/// newest, at most [`MAX_HITS`]. A moment repeated
/// across transcripts (a resumed session copies what came before) is kept once,
/// where it first happened. The event `logs` stand in for the transcripts of
/// conversations in `root` that Claude has deleted (#370). Sessions' commits
/// aren't resolved yet ([`resolve`]).
pub fn search(
    labels: &[Label],
    files: &[PathBuf],
    logs: &[PathBuf],
    root: &Path,
    query: &str,
) -> Vec<Hit> {
    let words = find::query_words(query);
    if words.is_empty() {
        return Vec::new();
    }
    let by_call: HashMap<&str, &Label> = labels.iter().map(|l| (l.call.as_str(), l)).collect();
    let mut sessions = Vec::new();
    // Most files don't have a word at all; reading the rest is the cost.
    let read = |path: &Path| {
        let text = std::fs::read_to_string(path).ok()?;
        let lower = text.to_lowercase();
        words
            .iter()
            .any(|w| lower.contains(w.as_str()))
            .then_some(text)
    };
    for path in files {
        if let Some(text) = read(path) {
            sessions.extend(hits_in(path, &transcript_events(&text), &words, &by_call));
        }
    }
    // A transcript is named for its conversation: those still kept are read there.
    let kept: BTreeSet<String> = files
        .iter()
        .filter_map(|p| Some(p.file_stem()?.to_string_lossy().into_owned()))
        .collect();
    for path in logs {
        if let Some(text) = read(path) {
            let events = log_events(&text, root, &kept);
            sessions.extend(hits_in(path, &events, &words, &by_call));
        }
    }
    // Where it first happened, a dated copy before an undated one.
    sessions.sort_by_key(|h| (h.at == 0, h.at));
    // A moment is its failed call: copies of it (a resumed session, a transcript
    // and an event log) can differ in how the call reads.
    let mut seen = BTreeSet::new();
    sessions.retain(|h| {
        let key = match &h.moment {
            Some((_, call)) => format!("call {call}"),
            None => h.text.clone(),
        };
        seen.insert(key)
    });
    let mut hits = sessions;
    hits.sort_by(|a, b| b.score.cmp(&a.score).then(b.at.cmp(&a.at)));
    hits.truncate(MAX_HITS);
    hits
}

/// The moments and typed messages in one transcript that have any of `words`.
pub fn session_hits(path: &Path, jsonl: &str, words: &[String]) -> Vec<Hit> {
    hits_in(path, &transcript_events(jsonl), words, &HashMap::new())
}

/// A Valkyrie event log's hooks as the transcript events they stand for, each
/// with its line in the log: a prompt as a user turn, a finished tool call as
/// its call and result (#370). Only conversations in `root` whose transcript
/// isn't `kept`, so a moment isn't read twice.
fn log_events(log: &str, root: &Path, kept: &BTreeSet<String>) -> Vec<(usize, Value)> {
    // The branch its last turn end was on, as a transcript names each event's.
    let mut branch = Value::Null;
    let mut out = Vec::new();
    for (at, line) in log.lines().enumerate() {
        // Most of a log is output and screen scans: skip them unparsed.
        if line.starts_with(r#"{"k":"out""#) || line.starts_with(r#"{"k":"scan""#) {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v["k"] == "work" {
            branch = v["branch"].clone();
            continue;
        }
        if v["k"] != "hook" || v["ignored"] == true {
            continue;
        }
        let p = &v["payload"];
        let Some(conversation) = p["session_id"].as_str() else {
            continue;
        };
        let here = p["cwd"]
            .as_str()
            .is_some_and(|c| project::in_repo(Path::new(c), root, root));
        if !here || kept.contains(conversation) {
            continue;
        }
        let (kind, content) = match p["hook_event_name"].as_str() {
            Some("UserPromptSubmit") => ("user", p["prompt"].clone()),
            Some(event @ ("PostToolUse" | "PostToolUseFailure")) => {
                let id = &p["tool_use_id"];
                let failed = event == "PostToolUseFailure";
                (
                    "assistant",
                    serde_json::json!([
                        {"type": "tool_use", "id": id, "name": p["tool_name"], "input": p["tool_input"]},
                        {"type": "tool_result", "tool_use_id": id, "is_error": failed,
                         "content": if failed { p["error"].clone() } else { Value::Null }},
                    ]),
                )
            }
            _ => continue,
        };
        let secs = v["t"].as_u64().unwrap_or(0) / 1000;
        out.push((
            at + 1,
            serde_json::json!({
                "type": kind,
                // A subagent's call, as a transcript keeps it on the side.
                "isSidechain": !p["agent_id"].is_null(),
                "sessionId": conversation,
                "gitBranch": branch,
                "timestamp": crate::docs::rfc3339(secs),
                "message": {"content": content},
            }),
        ));
    }
    out
}

/// A failure a conversation got past: a moment with what worked next, as a hit
/// to serve (#353, [`crate::peerfix`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovery {
    pub signature: u64,
    /// The whole Claude session id, to tell the failing agent's own apart.
    pub conversation: String,
    pub hit: Hit,
}

/// A transcript's events, each with its line, counted from 1.
pub fn transcript_events(jsonl: &str) -> Vec<(usize, Value)> {
    jsonl
        .lines()
        .enumerate()
        .filter_map(|(at, line)| Some((at + 1, serde_json::from_str::<Value>(line).ok()?)))
        .collect()
}

/// A Valkyrie event log's events ([`event_logs`]), for conversations in `root`
/// whose transcripts aren't among `files`, as [`search`] reads them.
pub fn log_events_for(log: &str, root: &Path, files: &[PathBuf]) -> Vec<(usize, Value)> {
    let kept: BTreeSet<String> = files
        .iter()
        .filter_map(|p| Some(p.file_stem()?.to_string_lossy().into_owned()))
        .collect();
    log_events(log, root, &kept)
}

/// The failures among `events` (read from `path`) that the same tool worked
/// past, refusals not counted, redacted and on one line as a search shows them.
pub fn recoveries_in(path: &Path, events: &[(usize, Value)]) -> Vec<Recovery> {
    retro::moments_in(events)
        .into_iter()
        .filter(|m| m.then.is_some() && !m.refused)
        .filter_map(|m| {
            let event = events
                .binary_search_by_key(&m.line, |(l, _)| *l)
                .ok()
                .map(|i| &events[i].1)?;
            let conversation = event["sessionId"].as_str()?.to_owned();
            let (label, text) = moment_text(&m);
            Some(Recovery {
                signature: m.signature,
                hit: Hit {
                    from: Source::Session {
                        path: path.to_owned(),
                        line: m.line,
                    },
                    score: 1,
                    at: event["timestamp"]
                        .as_str()
                        .and_then(skill::epoch)
                        .unwrap_or(0),
                    session: conversation.chars().take(8).collect(),
                    commit: None,
                    branch: event["gitBranch"]
                        .as_str()
                        .filter(|b| !b.is_empty())
                        .map(str::to_owned),
                    text: format!("{label} {}", extract::clip(&text, MAX_TEXT)),
                    moment: Some((conversation.clone(), m.id.clone())),
                    lesson: None,
                },
                conversation,
            })
        })
        .collect()
}

/// The moments and typed messages among `events` that have any of `words`, a
/// moment's lesson in `by_call` (keyed by its failed call's id) counted with it.
fn hits_in(
    path: &Path,
    events: &[(usize, Value)],
    words: &[String],
    by_call: &HashMap<&str, &Label>,
) -> Vec<Hit> {
    // A hit is a label (what it is) and its text, clipped around the match.
    // `unmatched` is how much of the text's start is shown but not matched on.
    let hit = |line: usize,
               call: Option<&str>,
               (label, text): (String, String),
               unmatched: &str|
     -> Option<Hit> {
        let lesson = call.and_then(|c| by_call.get(c)).map(|l| Lesson {
            label: (*l).clone(),
            stale: None,
        });
        let headline = lesson.as_ref().map(|l| cleaned(&l.label.text));
        let matched = text.strip_prefix(unmatched).unwrap_or(&text);
        let score = find::score(
            words,
            &format!("{} {label} {matched}", headline.as_deref().unwrap_or("")),
        );
        if score == 0 {
            return None;
        }
        let event = events
            .binary_search_by_key(&line, |(l, _)| *l)
            .ok()
            .map(|i| &events[i].1)?;
        let conversation = event["sessionId"].as_str().unwrap_or("?");
        let session: String = conversation.chars().take(8).collect();
        Some(Hit {
            from: Source::Session {
                path: path.to_owned(),
                line,
            },
            score,
            at: event["timestamp"]
                .as_str()
                .and_then(skill::epoch)
                .unwrap_or(0),
            session,
            commit: None,
            branch: event["gitBranch"]
                .as_str()
                .filter(|b| !b.is_empty())
                .map(str::to_owned),
            text: format!("{label} {}", around(&text, words)),
            moment: call.map(|c| (conversation.to_owned(), c.to_owned())),
            lesson,
        })
    };
    let mut out: Vec<Hit> = retro::moments_in(events)
        .into_iter()
        .filter_map(|m| {
            let printed = if m.printed {
                cleaned(&m.error)
            } else {
                String::new()
            };
            hit(m.line, Some(&m.id), moment_text(&m), &printed)
        })
        .collect();
    out.extend(events.iter().filter_map(|(line, e)| {
        typed(e).and_then(|said| hit(*line, None, ("the user said:".into(), said), ""))
    }));
    out
}

/// A moment on one line: the call as its label, then how it failed and what
/// worked next.
fn moment_text(m: &retro::Moment) -> (String, String) {
    let label = format!(
        "{} `{}` failed:",
        m.tool,
        extract::clip(&cleaned(&m.input), MAX_CALL)
    );
    let mut text = cleaned(&m.error);
    match (&m.then, m.refused) {
        (_, true) => text.push_str(" (the user refused it)"),
        (Some(then), _) => text.push_str(&format!("; then this worked: `{}`", cleaned(then))),
        (None, _) => text.push_str("; nothing after it worked"),
    }
    (label, text)
}

/// What the user typed, redacted, from a transcript event; `None` for anything
/// else that rides in a user turn: tool results, hook and command output,
/// system reminders, and a compaction's summary.
fn typed(e: &Value) -> Option<String> {
    if e["type"] != "user" || e["isSidechain"] == true || e["isMeta"] == true {
        return None;
    }
    // Newer transcripts say who a user turn is from: what you typed is `human`;
    // another session's message and a compaction's summary aren't.
    if e["isCompactSummary"] == true || e["origin"].is_object() && e["origin"]["kind"] != "human" {
        return None;
    }
    let text = match &e["message"]["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => {
            if parts.iter().any(|p| p["type"] != "text") {
                return None;
            }
            parts
                .iter()
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        }
        _ => return None,
    };
    // Older ones don't, so what rides in a user turn without being typed is
    // told by how it starts (#367). A reply from the web app is a paste: its body.
    let text = extract::yours(&text)?;
    Some(cleaned(&extract::redact(&text)))
}

/// `text` on one line, without control characters or bidi overrides.
fn cleaned(text: &str) -> String {
    crate::backlog::one_line(text)
}

/// `text` clipped to [`MAX_TEXT`], starting a little before its first matched
/// word when that would be cut off, so the hit shows why it matched.
fn around(text: &str, words: &[String]) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= MAX_TEXT {
        return text.to_owned();
    }
    let lower = text.to_lowercase();
    let first = words
        .iter()
        .filter_map(|w| lower.find(w.as_str()))
        .min()
        .map_or(0, |byte| lower[..byte].chars().count());
    // Lowercasing can change a char's length; clamp to what the text has.
    let first = first.min(chars.len());
    if first + 20 < MAX_TEXT {
        return extract::clip(text, MAX_TEXT);
    }
    let from = first.saturating_sub(40);
    let rest: String = chars[from..].iter().collect();
    format!("…{}", extract::clip(&rest, MAX_TEXT - 1))
}

/// Fills in the commit each session hit's branch was on at the time, from the
/// repository at `root`, where the branch is still there. Most of a worktree's
/// branches are deleted once shipped, and those keep only the branch's name.
/// A lesson's staleness is worked out too.
pub fn resolve(root: &Path, hits: &mut [Hit]) {
    for h in hits {
        if let Some(l) = &mut h.lesson {
            l.stale = labels::staleness(root, &l.label);
        }
        if h.commit.is_some() || h.at == 0 {
            continue;
        }
        let Some(branch) = h.branch.as_deref() else {
            continue;
        };
        h.commit = commit_at(root, branch, h.at);
    }
}

/// The last commit on local `branch` at or before `at`, short.
fn commit_at(root: &Path, branch: &str, at: u64) -> Option<String> {
    // A branch name from a file is never let near git as an option.
    if branch == "HEAD" || branch.starts_with('-') || branch.contains("..") {
        return None;
    }
    let out = std::process::Command::new("git")
        .no_window()
        .args([
            "rev-list",
            "-1",
            &format!("--before=@{at}"),
            "--abbrev-commit",
            &format!("refs/heads/{branch}"),
            "--",
        ])
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let sha = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !sha.is_empty()).then_some(sha)
}

/// The date of `secs`, `YYYY-MM-DD`.
fn date(secs: u64) -> String {
    crate::docs::rfc3339(secs)
        .get(..10)
        .unwrap_or("?")
        .to_owned()
}

/// One hit on one line, headed by what it is and where it came from.
pub fn line(h: &Hit) -> String {
    let when = if h.at == 0 {
        "date unknown".to_owned()
    } else {
        date(h.at)
    };
    let mut place = format!("session {}", h.session);
    match (&h.commit, &h.branch) {
        (Some(c), _) => place.push_str(&format!(", commit {c}")),
        (None, Some(b)) => place.push_str(&format!(", branch {b}, commit unknown")),
        (None, None) => {}
    }
    let Some(lesson) = &h.lesson else {
        return format!("[past session] ({place}, {when}) {}", h.text);
    };
    // One hit: the lesson on top, the moment it came from under it.
    let l = &lesson.label;
    let mut out = format!(
        "[past session, lesson] ({place}, {when}, moment {}) {}",
        Label::moment_ref(&l.conversation, &l.call),
        extract::clip(&cleaned(&l.text), MAX_TEXT)
    );
    if let Some(why) = &lesson.stale {
        out.push_str(&format!(" [stale: {why}]"));
    }
    out.push_str(&format!("\n    from: {}", h.text));
    out
}

/// A search's whole answer: the framing, then a line per hit.
pub fn render(hits: &[Hit]) -> String {
    let mut out = format!("{FRAMING}\n");
    for h in hits {
        out.push_str(&line(h));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn label(call: &str, text: &str) -> Label {
        Label {
            conversation: "0123456789abcdef".into(),
            call: call.into(),
            text: text.into(),
            sig: "00".into(),
            by: "valkyrie".into(),
            session: "#3".into(),
            commit: None,
            anchors: Vec::new(),
            created: 1,
        }
    }

    fn event(kind: &str, content: Value) -> String {
        json!({
            "type": kind,
            "sessionId": "0123456789abcdef",
            "gitBranch": "feat/x",
            "cwd": "/r",
            "timestamp": "2026-11-10T12:00:00.000Z",
            "message": {"content": content},
        })
        .to_string()
    }

    fn call(id: &str, command: &str) -> String {
        event(
            "assistant",
            json!([{"type": "tool_use", "id": id, "name": "Bash", "input": {"command": command}}]),
        )
    }

    fn result(id: &str, error: Option<&str>) -> String {
        event(
            "user",
            json!([{"type": "tool_result", "tool_use_id": id,
                    "is_error": error.is_some(), "content": error.unwrap_or("ok")}]),
        )
    }

    fn transcript() -> String {
        [
            event("user", json!("why does the flaky socket test fail?")),
            event(
                "user",
                json!("<system-reminder>socket stuff</system-reminder>"),
            ),
            call("a", "cargo test -p valkyrie-daemon socket"),
            result(
                "a",
                Some("Exit code 101\nerror: socket path too long (108 bytes)"),
            ),
            call(
                "b",
                "cargo test -p valkyrie-daemon socket -- --test-threads 1",
            ),
            result("b", None),
            event(
                "user",
                json!([{"type": "text", "text": "my token=hunter2 for the socket"}]),
            ),
            json!({"type": "user", "origin": {"kind": "peer"}, "sessionId": "x",
                   "message": {"content": "a teammate's socket report"}})
            .to_string(),
            event(
                "user",
                json!("Another Claude session sent a message: socket"),
            ),
        ]
        .join("\n")
    }

    fn words(q: &str) -> Vec<String> {
        find::query_words(q)
    }

    #[test]
    fn a_failure_is_found_with_what_worked_next_and_typed_messages_with_it() {
        let hits = session_hits(Path::new("/t.jsonl"), &transcript(), &words("socket"));
        let texts: Vec<&str> = hits.iter().map(|h| h.text.as_str()).collect();
        assert_eq!(hits.len(), 3, "{texts:#?}");
        let failed = &hits[0];
        assert_eq!(
            failed.from,
            Source::Session {
                path: "/t.jsonl".into(),
                line: 3
            }
        );
        assert!(
            failed.text.contains("socket path too long"),
            "{}",
            failed.text
        );
        assert!(
            failed.text.contains("then this worked: `cargo test"),
            "{}",
            failed.text
        );
        assert_eq!(failed.session, "01234567");
        assert_eq!(failed.branch.as_deref(), Some("feat/x"));
        assert_eq!(failed.at, skill::epoch("2026-11-10T12:00:00.000Z").unwrap());
        assert_eq!(
            texts[1],
            "the user said: why does the flaky socket test fail?"
        );
        // Redacted like a moment, and the system reminder is never a message.
        assert!(!texts[2].contains("hunter2"), "{}", texts[2]);
        assert!(texts.iter().all(|t| !t.contains("system-reminder")));
    }

    /// When nothing a failed chain printed reads like an error, its last lines are
    /// likely another command's output: shown, but not matched on (#439).
    #[test]
    fn what_a_failed_chain_printed_is_not_matched_on() {
        let hits = |command: &str, printed: &str, q: &str| {
            let t = [
                call("a", command),
                result("a", Some(&format!("Exit code 1\n{printed}"))),
                call("b", "ls crates"),
                result("b", None),
            ]
            .join("\n");
            session_hits(Path::new("/t.jsonl"), &t, &words(q))
        };
        let chain = "cat notes.md; ls web 2>/dev/null";
        assert_eq!(hits(chain, "a walrus\nsleeps", "walrus"), []);
        // Still found by what was run and what worked next, and shown whole.
        assert!(
            hits(chain, "a walrus\nsleeps", "notes")[0]
                .text
                .contains("walrus")
        );
        assert_eq!(hits(chain, "a walrus\nsleeps", "crates").len(), 1);
        // A real error, or a lone command's last words, are matched on.
        assert_eq!(hits(chain, "ls: cannot access 'walrus'", "walrus").len(), 1);
        assert_eq!(hits("awk 'a;b' f", "a walrus", "walrus").len(), 1);
    }

    #[test]
    fn a_labelled_moment_is_one_hit_headed_by_its_lesson() {
        let dir = std::env::temp_dir().join(format!("valk-recall-l-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.jsonl");
        std::fs::write(&a, transcript()).unwrap();
        let labels = [label(
            "a",
            "Keep socket paths short\nUnix sockets cap at 108 bytes: run from /run/user.",
        )];
        // Found by the lesson's words alone, too.
        let hits = search(
            &labels,
            std::slice::from_ref(&a),
            &[],
            Path::new("/r"),
            "bytes run",
        );
        let socket = search(
            &labels,
            std::slice::from_ref(&a),
            &[],
            Path::new("/r"),
            "socket",
        );
        let bare = search(&[], &[a], &[], Path::new("/r"), "socket");
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(hits.len(), 1, "{hits:#?}");
        // One hit for the moment, labelled or not.
        assert_eq!(socket.len(), bare.len());
        let shown = line(&hits[0]);
        assert!(
            shown.starts_with(
                "[past session, lesson] (session 01234567, branch feat/x, commit unknown, 2026-11-10, \
                 moment 01234567:a) \
                 Keep socket paths short Unix sockets cap at 108 bytes"
            ),
            "{shown}"
        );
        let (head, from) = shown.split_once('\n').unwrap();
        assert!(!head.contains("failed:"), "{head}");
        assert!(
            from.starts_with("    from: Bash `cargo test -p valkyrie-daemon socket` failed:"),
            "{from}"
        );
        assert_eq!(
            hits[0].found(),
            Found::Transcript {
                path: dir.join("a.jsonl").display().to_string(),
                line: 3,
                call: Some("a".into()),
            }
        );
    }

    #[test]
    fn a_moment_is_kept_once_by_its_call_even_when_its_copies_read_differently() {
        let dir = std::env::temp_dir().join(format!("valk-recall-c-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.jsonl"), dir.join("b.jsonl"));
        std::fs::write(&a, transcript()).unwrap();
        // The same call, its command spelled out with a `cd` first, and no date.
        let copy = transcript()
            .replace(
                "\"cargo test -p valkyrie-daemon socket\"",
                "\"cd /r && cargo test -p valkyrie-daemon socket\"",
            )
            .replace("2026-11-10T12:00:00.000Z", "");
        std::fs::write(&b, copy).unwrap();
        let hits = search(&[], &[b, a], &[], Path::new("/r"), "socket path too long");
        std::fs::remove_dir_all(&dir).unwrap();
        let moments: Vec<&Hit> = hits.iter().filter(|h| h.moment.is_some()).collect();
        assert_eq!(moments.len(), 1, "{hits:#?}");
        assert!(moments[0].at > 0, "the dated copy is kept");
    }

    #[test]
    fn a_moment_a_resumed_session_repeats_is_kept_once() {
        let dir = std::env::temp_dir().join(format!("valk-recall-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.jsonl"), dir.join("b.jsonl"));
        std::fs::write(&a, transcript()).unwrap();
        std::fs::write(&b, transcript()).unwrap();
        let hits = search(&[], &[a, b], &[], Path::new("/r"), "socket");
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(hits.len(), 3);
        assert!(search(&[], &[], &[], Path::new("/r"), "  ").is_empty());
    }

    #[test]
    fn a_call_a_transcript_records_again_as_sent_is_one_hit() {
        // #413: newer transcripts keep each API request's messages beside the
        // turn, with the call as sent (its `cd` prefix) and no time or branch.
        // It's the same call by id: one hit, the turn's, with its date and branch.
        let blob = json!({"type": "api-request-blob", "sessionId": "0123456789abcdef",
            "hash": "5081f53e", "message": {"role": "assistant", "content": [
                {"type": "tool_use", "id": "a", "name": "Bash",
                 "input": {"command": "cd /r && cargo test -p valkyrie-daemon socket"}}]}})
        .to_string();
        let t = format!("{}\n{blob}", transcript());
        let hits = session_hits(Path::new("/t.jsonl"), &t, &words("socket"));
        let failed: Vec<&Hit> = hits.iter().filter(|h| h.text.contains("failed:")).collect();
        assert_eq!(failed.len(), 1, "{failed:#?}");
        assert_eq!(failed[0].branch.as_deref(), Some("feat/x"));
        assert_ne!(failed[0].at, 0);
    }

    fn hook(t: u64, conversation: &str, cwd: &str, payload: Value) -> String {
        let mut payload = payload;
        payload["session_id"] = json!(conversation);
        payload["cwd"] = json!(cwd);
        json!({"k": "hook", "agent": "claude", "t": t, "payload": payload}).to_string()
    }

    #[test]
    fn an_event_log_stands_in_for_a_transcript_claude_deleted() {
        // #370: Claude deletes its transcripts after about a month; the event
        // log keeps the hooks, and recall reads them for a conversation it lost.
        let t = 1_794_000_000_000;
        let tool = |event: &str, id: &str, command: &str, error: Option<&str>| {
            json!({"hook_event_name": event, "tool_name": "Bash", "tool_use_id": id,
                   "tool_input": {"command": command}, "error": error})
        };
        let log = [
            r#"{"k":"out","off":0,"t":1}"#.to_owned(),
            json!({"k": "work", "t": t, "state": "uncommitted", "branch": "feat/x"}).to_string(),
            hook(
                t,
                "gone-conv",
                "/r",
                json!({"hook_event_name": "UserPromptSubmit",
                "prompt": "why does the flaky socket test fail?"}),
            ),
            hook(
                t,
                "gone-conv",
                "/r",
                json!({"hook_event_name": "UserPromptSubmit",
                "prompt": "<task-notification>socket</task-notification>"}),
            ),
            hook(
                t + 1000,
                "gone-conv",
                "/r/sub",
                tool(
                    "PostToolUseFailure",
                    "a",
                    "cargo test socket",
                    Some("Exit code 101\nerror: socket path too long"),
                ),
            ),
            hook(
                t + 2000,
                "gone-conv",
                "/r",
                tool(
                    "PostToolUse",
                    "b",
                    "cargo test socket -- --test-threads 1",
                    None,
                ),
            ),
            // Its transcript is still there: read from it, not twice.
            hook(
                t,
                "kept-conv",
                "/r",
                json!({"hook_event_name": "UserPromptSubmit",
                "prompt": "the socket again"}),
            ),
            // Another repository's.
            hook(
                t,
                "other-conv",
                "/elsewhere",
                json!({"hook_event_name": "UserPromptSubmit",
                "prompt": "socket elsewhere"}),
            ),
        ]
        .join("\n");
        let dir = std::env::temp_dir().join(format!("valk-recall-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("1-1.events.jsonl");
        std::fs::write(&path, &log).unwrap();
        std::fs::write(dir.join("not-a-log.json"), "socket").unwrap();
        let logs = event_logs(&dir);
        let kept = dir.join("kept-conv.jsonl");
        let hits = search(&[], &[kept], &logs, Path::new("/r"), "socket");
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(logs, std::slice::from_ref(&path));
        let texts: Vec<&str> = hits.iter().map(|h| h.text.as_str()).collect();
        assert_eq!(hits.len(), 2, "{texts:#?}");
        let failed = hits
            .iter()
            .find(|h| h.text.contains("failed"))
            .expect("the failure");
        assert!(
            failed
                .text
                .contains("then this worked: `cargo test socket -- --test-threads 1`"),
            "{}",
            failed.text
        );
        assert_eq!(failed.from, Source::Session { path, line: 5 });
        assert_eq!(failed.session, "gone-con");
        assert_eq!(failed.branch.as_deref(), Some("feat/x"));
        assert_eq!(failed.at, (t + 1000) / 1000);
        assert!(texts.contains(&"the user said: why does the flaky socket test fail?"));
    }

    #[test]
    fn a_long_text_is_clipped_around_its_match() {
        let text = format!("{} the needle is here {}", "x".repeat(500), "y".repeat(500));
        let shown = around(&text, &words("needle"));
        assert!(
            shown.starts_with('…') && shown.contains("needle"),
            "{shown}"
        );
        assert!(shown.chars().count() <= MAX_TEXT + 1);
        assert_eq!(around("short needle", &words("needle")), "short needle");
    }

    #[test]
    fn a_gone_branch_is_named() {
        let h = Hit {
            from: Source::Session {
                path: "/t".into(),
                line: 1,
            },
            score: 1,
            at: skill::epoch("2026-11-10T12:00:00.000Z").unwrap(),
            session: "01234567".into(),
            commit: None,
            branch: Some("feat/x".into()),
            text: "the user said: hi".into(),
            moment: None,
            lesson: None,
        };
        assert_eq!(
            line(&h),
            "[past session] (session 01234567, branch feat/x, commit unknown, 2026-11-10) \
             the user said: hi"
        );
        let mut hits = [h];
        // Not a repository: the branch can't be found, so it stays named.
        resolve(&std::env::temp_dir(), &mut hits);
        assert_eq!(hits[0].commit, None);
    }

    #[test]
    fn transcripts_are_found_by_directory_then_by_cwd() {
        let home = std::env::temp_dir().join(format!("valk-recall-home-{}", std::process::id()));
        let root = home.join("repos/app");
        std::fs::create_dir_all(&root).unwrap();
        let projects = home.join("projects");
        let worktree = format!("{}-feat-x", root.display());
        let other = format!("{}-other", root.display());
        // The main checkout's, a deleted worktree's, and another repo whose name
        // starts the same and still exists elsewhere.
        std::fs::create_dir_all(&other).unwrap();
        std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&other)
            .status()
            .unwrap();
        for (cwd, name) in [
            (root.display().to_string(), "main"),
            (worktree.clone(), "wt"),
            (other.clone(), "other"),
        ] {
            let dir = projects.join(dashed(Path::new(&cwd)));
            std::fs::create_dir_all(&dir).unwrap();
            let line = json!({"type": "user", "cwd": cwd}).to_string();
            std::fs::write(dir.join(format!("{name}.jsonl")), line).unwrap();
        }
        let found: Vec<String> = session_files(&home, &root)
            .iter()
            .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        std::fs::remove_dir_all(&home).unwrap();
        let mut found = found;
        found.sort();
        assert_eq!(found, ["main", "wt"]);
    }
}
