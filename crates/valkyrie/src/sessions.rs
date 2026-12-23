//! `valk sessions`: past agent sessions, to resume one or search them for what
//! failed and what fixed it, each moment headed by the retro's lesson
//! (ADR-0025). `valk notes search` is its old name, kept for a release (#419).

use anyhow::{Context, Result};
use clap::Subcommand;
use std::path::Path;
use valkyrie_context::recall;
use valkyrie_context::served::{FoundServe, Layer};
use valkyrie_proto::PastSession;

/// What's left of `valk notes`: its search, the same as `valk sessions search`.
/// Hidden, and gone after a release (ADR-0025 §3).
#[derive(Subcommand)]
pub enum NotesCmd {
    /// The same as `valk sessions search`.
    Search {
        #[arg(required = true)]
        words: Vec<String>,
    },
}

#[derive(Subcommand)]
pub enum SessionsCmd {
    /// Agent sessions of the last 31 days that have ended, newest first, numbered
    /// for `valk sessions resume` (the default).
    Recent {
        /// Only this many.
        #[arg(short = 'n', long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Start a past agent session again on its own conversation, in a new tab:
    /// by its number in `valk sessions recent`, or its key. A worktree since
    /// taken away is added back on its branch first.
    Resume {
        which: String,
        /// Attach right after.
        #[arg(short, long)]
        attach: bool,
    },
    /// Search this repository's past Claude sessions (main checkout and
    /// worktrees) for words: failed tool calls with what worked next, each
    /// headed by the lesson Valkyrie drew from it if it did, and what the user
    /// typed.
    Search {
        #[arg(required = true)]
        words: Vec<String>,
    },
    /// Remove the lesson on a past-session moment, as a search hit names it
    /// (`moment 3a345b16:toolu_013HPCR7`). It leaves a tombstone, so the retro
    /// doesn't write that lesson again; the moment itself stays searchable.
    Forget { moment: String },
}

/// `valk sessions search`: reads Claude's transcripts directly, no daemon needed.
pub fn search_sessions(words: &[String]) -> Result<()> {
    let cwd = std::env::current_dir()?;
    print!("{}", search(&cwd, &words.join(" ")));
    Ok(())
}

/// `valk sessions recent`, as text: two lines a session, a third when it
/// can't come back as it was.
pub fn recent_text(sessions: &[PastSession], tz: &jiff::tz::TimeZone) -> String {
    use valkyrie_context::digest::when;
    if sessions.is_empty() {
        return "No agent sessions have ended in the last 31 days.\n".into();
    }
    let mut out = String::new();
    for (i, p) in sessions.iter().enumerate() {
        let e = &p.entry;
        let at = when(e.ended_ms.unwrap_or(e.last_ms), tz);
        out.push_str(&format!(
            "{:>3}  {at}  {} · {}  {}\n",
            i + 1,
            e.repo,
            e.agent,
            e.what
        ));
        let mut sub = vec![format!("{}: {}", e.outcome.label(), e.detail)];
        if let Some(branch) = &e.branch {
            sub.push(branch.clone());
        }
        out.push_str(&format!("     {}\n", sub.join(" · ")));
        if let Some(why) = &p.cannot {
            out.push_str(&format!("     can't resume: {why}\n"));
        } else if let Some(branch) = &p.regrow {
            out.push_str(&format!(
                "     resumes in its worktree, added back on {branch}\n"
            ));
        }
    }
    out
}

/// The key `which` names: a number in the list, else a key as it is.
pub fn pick<'a>(sessions: &'a [PastSession], which: &'a str) -> Result<&'a str> {
    match which.parse::<usize>() {
        Ok(n) if !which.contains('-') => sessions
            .get(n.wrapping_sub(1))
            .map(|p| p.entry.key.as_str())
            .with_context(|| format!("no session {n}: `valk sessions` lists {}", sessions.len())),
        _ => Ok(which),
    }
}

/// Searches this repository's past sessions for `query`, each moment headed by
/// its lesson (ADR-0025 §3), and logs each hit returned as served to the asking
/// session (ADR-0017 rule 3). Outside a Valkyrie session it's you reading, not
/// an agent, so nothing is logged, as for a decision search (ADR-0014 §5).
pub(crate) fn search(cwd: &Path, query: &str) -> String {
    let root = valkyrie_context::project::root(cwd);
    let store = valkyrie_context::Store::new(crate::context::store_base());
    let files = recall::session_files(&recall::claude_home(), &root);
    let logs = recall::event_logs(&valkyrie_proto::state_dir().join("sessions"));
    let mut hits = recall::search(&store.labels(&root), &files, &logs, &root, query);
    if hits.is_empty() {
        return "Nothing in this repository's past sessions has those words.\n".into();
    }
    recall::resolve(&root, &mut hits);
    if let Some(session) = crate::context::reader() {
        let at = now();
        let found: Vec<FoundServe> = hits
            .iter()
            .map(|h| FoundServe {
                session: session.clone(),
                found: h.found(),
                layer: Layer::Search,
                at,
            })
            .collect();
        // A log that can't be written never costs the agent its answer.
        let _ = store.record_found(&root, &found, at);
    }
    let mut out = recall::render(&hits);
    if hits.iter().any(|h| h.lesson.is_some()) {
        out.push_str(
            "A lesson is wrong? `valk sessions forget <moment>` (MCP `forget_lesson`) removes it.\n",
        );
    }
    out
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    fn past(key: &str, cannot: Option<&str>, regrow: Option<&str>) -> PastSession {
        PastSession {
            entry: valkyrie_proto::DigestEntry {
                key: key.into(),
                session: None,
                repo: "app".into(),
                cwd: None,
                agent: "claude".into(),
                what: format!("work {key}"),
                item: None,
                branch: Some("feat-x".into()),
                pr: None,
                outcome: valkyrie_proto::Outcome::Abandoned,
                detail: "ended with commits not pushed".into(),
                summary: None,
                prompts: 1,
                first_ms: 0,
                last_ms: 0,
                ended_ms: Some(0),
                work: None,
                chat: false,
                job: None,
                lane: valkyrie_proto::Lane::InFlight,
            },
            started_ms: 0,
            cannot: cannot.map(Into::into),
            regrow: regrow.map(Into::into),
            unread: false,
            idled: false,
            moved_to: Vec::new(),
        }
    }

    #[test]
    fn recent_sessions_are_numbered_and_picked_by_number_or_key() {
        let list = [
            past("9-1", None, Some("feat-x")),
            past("9-2", Some("gone"), None),
        ];
        let text = recent_text(&list, &jiff::tz::TimeZone::UTC);
        assert!(
            text.contains("  1  Thu 1 Jan 00:00  app · claude  work 9-1"),
            "{text}"
        );
        assert!(text.contains("added back on feat-x"), "{text}");
        assert!(text.contains("can't resume: gone"), "{text}");
        assert_eq!(pick(&list, "2").unwrap(), "9-2");
        assert_eq!(pick(&list, "9-1").unwrap(), "9-1");
        assert!(pick(&list, "3").is_err());
        assert!(pick(&list, "0").is_err());
        assert!(recent_text(&[], &jiff::tz::TimeZone::UTC).starts_with("No agent"));
    }

    use super::*;
}
