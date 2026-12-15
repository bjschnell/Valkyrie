//! The retro's lessons as labels on past-session moments (ADR-0025): a moment is
//! a failed tool call in a transcript, and its label is the plain-language "do X
//! instead" the retro drafted for it. Kept in `<state dir>/context/<project>/
//! labels.json`, keyed by the failed call's id, never exported to the repository.
//! Search shows a label as its moment's headline ([`crate::recall`]); forgetting
//! one leaves a tombstone so the retro doesn't write it again.

use crate::{Store, extract, project, shown, stale, write_atomic};
use anyhow::{Context, Result, bail};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use valkyrie_proto::{Label, LabelTombstone};

/// Longest lesson kept (ADR-0025 §2).
pub const MAX_LABEL: usize = 1000;

const LABELS: &str = "labels.json";
const FORGOTTEN: &str = "labels-forgotten.jsonl";
/// Written once the project's notes were moved onto their moments (#417).
const MIGRATED: &str = "labels-migrated";

/// A lesson as a label's text: the title on the first line, then the body,
/// within [`MAX_LABEL`].
pub fn lesson_text(found: &extract::Found) -> String {
    let head = match found.body.trim() {
        "" => found.title.trim().to_owned(),
        body => format!("{}\n{body}", found.title.trim()),
    };
    // The clip adds an ellipsis.
    extract::clip(&head, MAX_LABEL - 1)
}

/// Hashes of the words that carry `text`'s meaning: what a tombstone keeps instead
/// of the text, enough for [`extract::similar`]'s test.
pub fn word_hashes(text: &str) -> BTreeSet<String> {
    extract::words(text)
        .iter()
        .map(|w| format!("{:016x}", project::fnv1a(w.as_bytes())))
        .collect()
}

/// The tombstone a lesson matches, if any: one on the same moment, or one with
/// most of the same words on any moment. A signature alone isn't enough: unrelated
/// traps share one (ADR-0025, notes #5 and #6).
pub fn buried<'a>(
    text: &str,
    call: &str,
    forgotten: &'a [LabelTombstone],
) -> Option<&'a LabelTombstone> {
    let words = word_hashes(text);
    forgotten.iter().find(|t| {
        t.call == call
            || (!words.is_empty() && extract::similar(&words, &t.words.iter().cloned().collect()))
    })
}

/// Why a label may be out of date (ADR-0025 §5): a file it names was deleted, or
/// changed a lot since the commit it was written at. Runs `git` in `root`.
pub fn staleness(root: &Path, l: &Label) -> Option<String> {
    match stale::changed(root, &l.anchors, l.commit.as_deref())? {
        stale::Change::Gone(gone) => Some(format!("{gone} no longer exists")),
        stale::Change::Churn { added, removed } => Some(format!(
            "{} changed a lot since it was written (+{added}/-{removed})",
            l.anchors.join(", ")
        )),
    }
}

/// The one label `moment` names: a ref as a hit prints it (`conv:call`), or the
/// prefix of a call id alone.
pub fn find<'a>(labels: &'a [Label], moment: &str) -> Result<&'a Label> {
    let moment = moment.trim();
    let (conv, call) = match moment.split_once(':') {
        Some((c, k)) => (c, k),
        None => ("", moment),
    };
    if call.is_empty() {
        bail!("name a moment as a search hit prints it, like 3a345b16:toolu_013HPCR7");
    }
    let found: Vec<&Label> = labels
        .iter()
        .filter(|l| l.conversation.starts_with(conv) && l.call.starts_with(call))
        .collect();
    match found.as_slice() {
        [one] => Ok(one),
        [] => bail!("no lesson on moment {moment}"),
        many => bail!(
            "{moment} names {} lessons; give more of it: {}",
            many.len(),
            many.iter()
                .map(|l| Label::moment_ref(&l.conversation, &l.call))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// A new lesson for a moment, before [`Store::label`] cleans and checks it.
pub struct NewLabel {
    pub conversation: String,
    pub call: String,
    pub text: String,
    pub sig: String,
    pub by: String,
    pub session: Option<String>,
    pub commit: Option<String>,
    /// Where it was written, to find the files its text names.
    pub cwd: PathBuf,
}

impl Store {
    fn labels_file(&self, root: &Path) -> PathBuf {
        self.base.join(project::key(root)).join(LABELS)
    }

    fn forgotten_file(&self, root: &Path) -> PathBuf {
        self.base.join(project::key(root)).join(FORGOTTEN)
    }

    /// A project's labels, oldest first. A file that doesn't parse reads as none.
    pub fn labels(&self, root: &Path) -> Vec<Label> {
        std::fs::read_to_string(self.labels_file(root))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// A project's tombstones, oldest first.
    pub fn forgotten_labels(&self, root: &Path) -> Vec<LabelTombstone> {
        std::fs::read_to_string(self.forgotten_file(root))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    fn write_labels(&self, root: &Path, labels: &[Label]) -> Result<()> {
        self.mark_project(root)?;
        let path = self.labels_file(root);
        valkyrie_proto::ensure_private_dir(path.parent().context("no parent")?)?;
        write_atomic(&path, &serde_json::to_string_pretty(labels)?)
    }

    /// Labels `new`'s moment with its lesson, replacing any lesson it had. Refused
    /// when it's empty, too long, or matches a forgotten one ([`buried`]).
    pub fn label(&self, root: &Path, new: NewLabel, now: u64) -> Result<Label> {
        let text = shown(&new.text, true).trim().to_owned();
        if text.is_empty() {
            bail!("a lesson needs some text");
        }
        let len = text.chars().count();
        if len > MAX_LABEL {
            bail!("the lesson is {len} characters, over {MAX_LABEL}");
        }
        if let Some(t) = buried(&text, &new.call, &self.forgotten_labels(root)) {
            bail!(
                "it matches a lesson {} forgot on {}, and a forgotten lesson isn't written again",
                match t.by.as_str() {
                    "user" => "the user",
                    _ => "an agent",
                },
                crate::docs::rfc3339(t.at).get(..10).unwrap_or("?"),
            );
        }
        let label = Label {
            anchors: stale::anchors(root, &new.cwd, &text),
            conversation: new.conversation,
            call: new.call,
            text,
            sig: new.sig,
            by: new.by,
            session: new.session.unwrap_or_else(|| "none".into()),
            commit: new.commit.filter(|c| stale::valid_commit(c)),
            created: now,
        };
        let mut labels = self.labels(root);
        labels.retain(|l| l.call != label.call);
        labels.push(label.clone());
        self.write_labels(root, &labels)?;
        Ok(label)
    }

    /// Removes the lesson on `moment` ([`find`]) and records a tombstone first, so
    /// nothing writes it again. `by` is `agent` or `user`, as the daemon found the
    /// caller.
    pub fn forget_label(
        &self,
        root: &Path,
        moment: &str,
        by: &str,
        session: Option<String>,
        now: u64,
    ) -> Result<LabelTombstone> {
        let mut labels = self.labels(root);
        let label = find(&labels, moment)?.clone();
        let tombstone = LabelTombstone {
            conversation: label.conversation.clone(),
            call: label.call.clone(),
            sig: label.sig.clone(),
            words: word_hashes(&label.text).into_iter().collect(),
            by: by.to_owned(),
            session: session.unwrap_or_else(|| "none".into()),
            at: now,
        };
        {
            use std::io::Write;
            let path = self.forgotten_file(root);
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .with_context(|| format!("open {}", path.display()))?;
            f.write_all((serde_json::to_string(&tombstone)? + "\n").as_bytes())?;
            f.sync_all()?;
        }
        labels.retain(|l| l.call != label.call);
        self.write_labels(root, &labels)?;
        Ok(tombstone)
    }

    /// Moves the retro's live notes onto the moments they came from, once a
    /// project (#417, ADR-0025 §2). A note names its conversation and failure
    /// signature; `failures.jsonl` gives the call that failed with it there, the
    /// one recorded nearest before the note. A note that can't be placed is
    /// dropped. Nothing else reads the note files since `valk note` went (#419);
    /// they're left where they are. Returns how many it labelled.
    pub fn migrate_notes(&self, root: &Path) -> Result<usize> {
        let marker = self.base.join(project::key(root)).join(MIGRATED);
        if marker.exists() {
            return Ok(0);
        }
        // Every failure ever recorded, not only lately's: the notes are older.
        let mut calls: HashMap<(String, String), Vec<(u64, String)>> = HashMap::new();
        for line in std::fs::read_to_string(self.failures_file(root))
            .unwrap_or_default()
            .lines()
        {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            let (Some(session), Some(sig), Some(call)) =
                (v["session"].as_str(), v["sig"].as_str(), v["call"].as_str())
            else {
                continue;
            };
            calls
                .entry((session.to_owned(), sig.to_owned()))
                .or_default()
                .push((v["at"].as_u64().unwrap_or(0), call.to_owned()));
        }
        let mut moved = 0;
        for n in self.legacy_notes(root) {
            if n.by != "valkyrie" {
                continue;
            }
            let (Some(conversation), Some(sig)) = (&n.conversation, &n.sig) else {
                continue;
            };
            let Some(call) = calls
                .get(&(conversation.clone(), sig.clone()))
                .and_then(|seen| {
                    seen.iter()
                        .filter(|(at, _)| *at <= n.created)
                        .max_by_key(|(at, _)| *at)
                        .or_else(|| seen.first())
                })
                .map(|(_, call)| call.clone())
            else {
                continue;
            };
            // The text without the failure it came from: the moment shows that.
            let text = n
                .text
                .split("\n\nFrom ")
                .next()
                .unwrap_or(&n.text)
                .to_owned();
            let new = NewLabel {
                conversation: conversation.clone(),
                call,
                text,
                sig: sig.clone(),
                by: n.by.clone(),
                session: Some(n.session.clone()),
                commit: n.commit.clone(),
                cwd: n.cwd.clone().unwrap_or_else(|| root.to_owned()),
            };
            if self.label(root, new, n.created).is_ok() {
                moved += 1;
            }
        }
        self.mark_project(root)?;
        std::fs::write(&marker, "")?;
        Ok(moved)
    }

    /// The live notes left in `notes/NNNN.md` by builds before #419, for
    /// [`Self::migrate_notes`] only. A note another one replaced isn't live,
    /// whatever its own file says.
    fn legacy_notes(&self, root: &Path) -> Vec<LegacyNote> {
        let dir = self.base.join(project::key(root)).join("notes");
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let notes: Vec<LegacyNote> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "md"))
            .filter_map(|p| LegacyNote::parse(&std::fs::read_to_string(p).ok()?))
            .collect();
        let replaced: HashSet<u32> = notes.iter().filter_map(|n| n.replaces).collect();
        notes
            .into_iter()
            .filter(|n| n.live && !replaced.contains(&n.id))
            .collect()
    }
}

/// What [`Store::migrate_notes`] reads of an old note file: `key: value` front
/// matter between `---` lines, then the text.
struct LegacyNote {
    id: u32,
    live: bool,
    text: String,
    created: u64,
    by: String,
    session: String,
    conversation: Option<String>,
    commit: Option<String>,
    cwd: Option<PathBuf>,
    sig: Option<String>,
    replaces: Option<u32>,
}

impl LegacyNote {
    fn parse(file: &str) -> Option<Self> {
        let (front, body) = file.strip_prefix("---\n")?.split_once("\n---\n")?;
        let mut n = LegacyNote {
            id: 0,
            live: true,
            text: body.trim().to_owned(),
            created: 0,
            by: String::new(),
            session: "none".into(),
            conversation: None,
            commit: None,
            cwd: None,
            sig: None,
            replaces: None,
        };
        for line in front.lines() {
            let Some((k, v)) = line.split_once(':') else {
                continue;
            };
            let v = v.trim();
            let some = || (!v.is_empty()).then(|| v.to_owned());
            match k.trim() {
                "id" => n.id = v.parse().ok()?,
                "status" => n.live = v == "live",
                "created" => n.created = v.parse().unwrap_or(0),
                "by" => n.by = v.to_owned(),
                "session" => n.session = some().unwrap_or_else(|| "none".into()),
                "conversation" => n.conversation = some(),
                "commit" => n.commit = some(),
                "cwd" => n.cwd = some().map(PathBuf::from),
                "sig" => n.sig = some(),
                "replaces" => n.replaces = v.parse().ok(),
                _ => {}
            }
        }
        (n.id > 0).then_some(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn store() -> (Tmp, Store, PathBuf) {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = Tmp(std::env::temp_dir().join(format!(
            "valk-labels-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        )));
        let _ = std::fs::remove_dir_all(&dir.0);
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let store = Store::new(dir.0.join("context"));
        let repo = project::root(&repo);
        (dir, store, repo)
    }

    fn new(root: &Path, call: &str, text: &str) -> NewLabel {
        NewLabel {
            conversation: "3a345b16-fa32-47d6-a719-4c92e9bf3954".into(),
            call: call.into(),
            text: text.into(),
            sig: "d51a2d6a955ae9cc".into(),
            by: "valkyrie".into(),
            session: Some("#271".into()),
            commit: None,
            cwd: root.to_owned(),
        }
    }

    #[test]
    fn a_lesson_leads_with_its_title_and_fits() {
        let f = extract::Found {
            kind: valkyrie_proto::DecisionKind::Gotcha,
            title: "Kill exact pids".into(),
            body: "pkill -f matches the agent shell.".into(),
            scope: Vec::new(),
        };
        assert_eq!(
            lesson_text(&f),
            "Kill exact pids\npkill -f matches the agent shell."
        );
        let long = extract::Found {
            body: "x".repeat(5000),
            ..f
        };
        assert!(lesson_text(&long).chars().count() <= MAX_LABEL);
    }

    #[test]
    fn relabelling_a_moment_replaces_its_lesson() {
        let (_t, s, root) = store();
        s.label(&root, new(&root, "toolu_01A", "Use gh api --jq"), 1)
            .unwrap();
        s.label(
            &root,
            new(&root, "toolu_01B", "Talk over the raw socket"),
            2,
        )
        .unwrap();
        s.label(
            &root,
            new(&root, "toolu_01A", "Use gh api --jq, not python"),
            3,
        )
        .unwrap();
        let labels = s.labels(&root);
        assert_eq!(labels.len(), 2, "{labels:?}");
        let a = labels.iter().find(|l| l.call == "toolu_01A").unwrap();
        assert_eq!(a.text, "Use gh api --jq, not python");
        assert_eq!(a.created, 3);
    }

    #[test]
    fn a_forgotten_lesson_is_not_written_again_on_any_moment() {
        let (_t, s, root) = store();
        let text =
            "Query GitHub Actions run status with gh api --jq, not gh run view piped into python";
        s.label(&root, new(&root, "toolu_013HPCR7pdLa8", text), 1)
            .unwrap();
        // The same signature, another lesson: not touched by forgetting the first.
        s.label(
            &root,
            new(
                &root,
                "toolu_01Other",
                "Talk to the daemon over its raw socket",
            ),
            1,
        )
        .unwrap();
        let t = s
            .forget_label(&root, "3a345b16:toolu_013HPCR7", "user", None, 5)
            .unwrap();
        assert_eq!(t.call, "toolu_013HPCR7pdLa8");
        assert_eq!(s.labels(&root).len(), 1);
        // Not on the same moment, in any words...
        assert!(
            s.label(
                &root,
                new(&root, "toolu_013HPCR7pdLa8", "Something else entirely"),
                6
            )
            .is_err()
        );
        // ...and not the same words on another moment.
        assert!(s.label(&root, new(&root, "toolu_01New", text), 6).is_err());
        // A different lesson with the same signature still may.
        s.label(
            &root,
            new(&root, "toolu_01New", "Read cargo's stderr, not its stdout"),
            6,
        )
        .unwrap();
    }

    #[test]
    fn forgetting_needs_a_moment_that_names_one_lesson() {
        let (_t, s, root) = store();
        s.label(&root, new(&root, "toolu_01AAA", "one lesson"), 1)
            .unwrap();
        s.label(&root, new(&root, "toolu_01AAB", "another lesson"), 1)
            .unwrap();
        let e = s
            .forget_label(&root, "toolu_01AA", "user", None, 2)
            .unwrap_err();
        assert!(e.to_string().contains("names 2 lessons"), "{e}");
        assert!(
            s.forget_label(&root, "nope:toolu_01AAA", "user", None, 2)
                .is_err()
        );
        s.forget_label(&root, "toolu_01AAB", "agent", None, 2)
            .unwrap();
        assert_eq!(s.labels(&root).len(), 1);
    }

    #[test]
    fn the_retros_notes_move_onto_their_moments_once() {
        let (_t, s, root) = store();
        s.mark_project(&root).unwrap();
        let dir = s.base.join(project::key(&root));
        std::fs::create_dir_all(dir.join("notes")).unwrap();
        std::fs::write(
            dir.join("failures.jsonl"),
            concat!(
                r#"{"at":90,"call":"toolu_old","session":"conv-a","sig":"d51a2d6a955ae9cc"}"#,
                "\n",
                r#"{"at":100,"call":"toolu_right","session":"conv-a","sig":"d51a2d6a955ae9cc"}"#,
                "\n",
                r#"{"at":200,"call":"toolu_later","session":"conv-a","sig":"d51a2d6a955ae9cc"}"#,
                "\n",
            ),
        )
        .unwrap();
        let note = |id: u32, by: &str, conv: &str| {
            format!(
                "---\nid: {id}\nstatus: live\ncreated: 100\nby: {by}\nsession: #9\n\
                 conversation: {conv}\ncommit: abc1234\nsig: d51a2d6a955ae9cc\n---\n\
                 Use gh api --jq\nnot python.\n\nFrom a failure: `gh run view` → Traceback\n"
            )
        };
        std::fs::write(dir.join("notes/0001.md"), note(1, "valkyrie", "conv-a")).unwrap();
        // An agent's note, and one whose failure was never recorded: dropped.
        std::fs::write(dir.join("notes/0002.md"), note(2, "agent", "conv-a")).unwrap();
        std::fs::write(dir.join("notes/0003.md"), note(3, "valkyrie", "conv-z")).unwrap();
        assert_eq!(s.migrate_notes(&root).unwrap(), 1);
        let labels = s.labels(&root);
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0].call, "toolu_right");
        assert_eq!(labels[0].text, "Use gh api --jq\nnot python.");
        assert_eq!(labels[0].commit.as_deref(), Some("abc1234"));
        // Forgotten after the move: running again doesn't bring it back.
        s.forget_label(&root, "toolu_right", "user", None, 300)
            .unwrap();
        assert_eq!(s.migrate_notes(&root).unwrap(), 0);
        assert!(s.labels(&root).is_empty());
    }
}
