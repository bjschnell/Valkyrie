//! The steps an item went through (backlog #733), kept beside the backlog in
//! `files/<id>/steps/`: `steps.jsonl`, a record a line, and the images. The file is
//! only ever added to. The item's own JSON says where each kind stands and how many
//! records there are, since a push of the backlog goes to every client on each
//! change. Deleting an item takes its folder, so this with it.

use crate::backlog::{Backlog, one_line};
use crate::{extract, shown};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use valkyrie_proto::work_step::standing;
use valkyrie_proto::{
    Item, ItemSteps, NewStep, StepApproval, StepKind, StepOutcome, StepProof, StepSession,
    Unreproduced, WorkStep,
};

/// The most of a command's output kept: its end, where a test run says how it went.
const MAX_OUTPUT: usize = 4000;
const MAX_LINES: usize = 60;
/// Longest pasted proof, and longest word on a step.
const MAX_TEXT: usize = 4000;
const MAX_NOTE: usize = 1000;
/// Of what was tried, on the item itself.
const MAX_TRIED: usize = 200;
const MAX_COMMAND: usize = 500;
const MAX_LABEL: usize = 40;
const MAX_CHECK: usize = 500;
/// Checks, proofs and images on one step.
const MAX_EACH: usize = 20;
/// Largest image kept: a screenshot, not a recording.
pub const MAX_IMAGE: u64 = 10 * 1024 * 1024;

/// A line of `steps.jsonl`.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Record {
    Step(WorkStep),
    Answer(StepApproval),
    /// An agent was told the user's answer to this step (backlog #734).
    Heard(u32),
}

/// What an item's file holds.
#[derive(Debug, Default, PartialEq)]
pub struct Recorded {
    pub steps: Vec<WorkStep>,
    pub answers: Vec<StepApproval>,
    pub heard: Vec<u32>,
    /// Every line, one this build can't read included.
    pub count: u32,
}

impl Backlog {
    pub(crate) fn steps_dir(&self, id: u32) -> PathBuf {
        let files = self.base.join("files");
        files.join(format!("{id:04}")).join("steps")
    }

    /// The steps recorded on item `id`, oldest first. A line that doesn't parse is
    /// counted and skipped.
    pub fn steps(&self, id: u32) -> Result<Recorded> {
        self.get(id)?;
        let path = self.steps_dir(id).join("steps.jsonl");
        let text = match std::fs::read(&path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Recorded::default()),
            Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
        };
        let mut out = Recorded::default();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            out.count += 1;
            match serde_json::from_str(line) {
                Ok(Record::Step(s)) => out.steps.push(s),
                Ok(Record::Answer(a)) => {
                    // A second answer to it is news again.
                    out.heard.retain(|s| *s != a.step);
                    out.answers.push(a);
                }
                Ok(Record::Heard(step)) => out.heard.push(step),
                Err(_) => {}
            }
        }
        Ok(out)
    }

    /// Adds `new` to item `id`'s steps, from `by` in `session`, both the daemon's
    /// to say.
    pub fn record_step(
        &self,
        id: u32,
        new: &NewStep,
        by: &str,
        session: Option<StepSession>,
        now: u64,
    ) -> Result<Item> {
        let mut step = checked(new)?;
        // Its line in the file, which nothing takes away.
        step.id = self.steps(id)?.count + 1;
        step.by = by.to_owned();
        step.session = session;
        step.at = now;
        // Every one read before any is written, so a bad one leaves nothing.
        let images = new.images.iter().map(|i| Ok((image(&i.path)?, i)));
        let images: Vec<_> = images.collect::<Result<_>>()?;
        let dir = self.steps_dir(id);
        for (n, ((bytes, ext), from)) in images.into_iter().enumerate() {
            private(&dir)?;
            let name = format!("{}-{}.{ext}", step.id, n + 1);
            let path = dir.join(&name);
            std::fs::write(&path, bytes).with_context(|| format!("write {}", path.display()))?;
            step.proof.push(StepProof::Image {
                name,
                label: clip(&one_line(&shown(&from.label, false)), MAX_LABEL),
            });
        }
        self.append(id, &Record::Step(step), now)
    }

    /// Adds the user's answer to step `step` of item `id`. Whether it's the user
    /// is the daemon's to judge.
    pub fn answer_step(
        &self,
        id: u32,
        step: u32,
        approved: bool,
        comment: &str,
        now: u64,
    ) -> Result<Item> {
        let steps = self.steps(id)?.steps;
        let Some(about) = steps.iter().find(|s| s.id == step) else {
            bail!("no step {step} on this item");
        };
        let comment = shown(comment, true).trim().to_owned();
        crate::mockups::answerable(about, &steps, approved, &comment)?;
        if comment.chars().count() > MAX_NOTE {
            bail!("a comment is at most {MAX_NOTE} characters");
        }
        let answer = StepApproval {
            step,
            approved,
            comment,
            at: now,
        };
        self.append(id, &Record::Answer(answer), now)
    }

    /// Notes that an agent was told the user's answer to step `step` of item `id`.
    pub fn answer_heard(&self, id: u32, step: u32, now: u64) -> Result<Item> {
        self.append(id, &Record::Heard(step), now)
    }

    /// Where the image a step on item `id` kept as `name` is.
    pub fn step_image(&self, id: u32, name: &str) -> Result<PathBuf> {
        let is = |p: &StepProof| matches!(p, StepProof::Image { name: n, .. } if n == name);
        let kept = self.steps(id)?.steps.iter().any(|s| s.proof.iter().any(is));
        // The names are ours, but the file is on disk where anything can write.
        let plain = Path::new(name).file_name().is_some_and(|n| n == name);
        if !kept || !plain {
            bail!("no image {name} on this item");
        }
        Ok(self.steps_dir(id).join(name))
    }

    /// Writes `record` as the file's last line, then where things stand on the item.
    fn append(&self, id: u32, record: &Record, now: u64) -> Result<Item> {
        let dir = self.steps_dir(id);
        private(&dir)?;
        let path = dir.join("steps.jsonl");
        let mut line = serde_json::to_string(record)?;
        line.push('\n');
        // A write cut short by a crash left half a line: start on a new one.
        if std::fs::read(&path).is_ok_and(|b| b.last().is_some_and(|&c| c != b'\n')) {
            line.insert(0, '\n');
        }
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&path)
            .with_context(|| format!("open {}", path.display()))?;
        file.write_all(line.as_bytes())
            .and_then(|()| file.sync_all())
            .with_context(|| format!("write {}", path.display()))?;
        let recorded = self.steps(id)?;
        let mut item = self.get(id)?;
        item.steps = Some(ItemSteps {
            count: recorded.count,
            stands: standing(&recorded.steps),
            unreproduced: unreproduced(&recorded, &item),
            mockup: valkyrie_proto::mockup::standing(
                &recorded.steps,
                &recorded.answers,
                &recorded.heard,
            ),
        });
        item.updated = now;
        self.write(&item)?;
        Ok(item)
    }
}

/// What the last record leaves with the user, if it's that the bug couldn't be
/// reproduced. Any step after it, or the user's answer to it, takes it off them.
fn unreproduced(recorded: &Recorded, item: &Item) -> Option<Unreproduced> {
    let last = recorded.steps.last()?;
    let ended = last.kind == StepKind::Reproduce && last.outcome == StepOutcome::Couldnt;
    let answered = recorded.answers.iter().any(|a| a.step == last.id);
    (ended && !answered).then(|| Unreproduced {
        step: last.id,
        at: last.at,
        tried: clip(&one_line(&last.note), MAX_TRIED),
        sessions: item.sessions.len() as u32,
        boot: item.boot,
    })
}

/// The step's folder, for this user only, as the attachments' are.
fn private(dir: &Path) -> Result<()> {
    valkyrie_proto::ensure_private_dir(dir)
}

/// `new` as it's kept, its text cleaned and cut, or why it's refused.
fn checked(new: &NewStep) -> Result<WorkStep> {
    let mut note = text(&new.note, MAX_NOTE);
    match new.outcome {
        StepOutcome::Skipped if note.is_empty() => bail!("say why it's skipped, in a line"),
        StepOutcome::Skipped => note = one_line(&note),
        StepOutcome::Couldnt if note.is_empty() => bail!("say what you tried"),
        StepOutcome::Unknown => bail!("a step is done, skipped, or couldn't be done"),
        _ => {}
    }
    if new.kind == StepKind::Mockup
        && new.outcome == StepOutcome::Done
        && new.proof.is_empty()
        && new.images.is_empty()
    {
        bail!("give the mockup itself to look at: an image or a link");
    }
    if new.kind == StepKind::Other && note.is_empty() {
        bail!("say what the step was");
    }
    if [new.proof.len(), new.images.len(), new.proves.len()]
        .iter()
        .any(|&n| n > MAX_EACH)
    {
        bail!("at most {MAX_EACH} proofs, images or checks on one step");
    }
    let mut proof = Vec::new();
    for p in &new.proof {
        proof.push(match p {
            StepProof::Run {
                command,
                exit,
                output: out,
                ms,
            } => StepProof::Run {
                command: clip(&one_line(&text(command, usize::MAX)), MAX_COMMAND),
                exit: *exit,
                output: output(out),
                ms: *ms,
            },
            StepProof::Text { text: t } => {
                let text = text(t, MAX_TEXT);
                if text.is_empty() {
                    bail!("the proof is empty");
                }
                StepProof::Text { text }
            }
            StepProof::Link { url } => {
                let url = extract::redact(&shown(url.trim(), false));
                let web = url.starts_with("https://") || url.starts_with("http://");
                if !web || url.contains(' ') || url.chars().count() > MAX_COMMAND {
                    bail!("a link is an http(s):// URL");
                }
                StepProof::Link { url }
            }
            // Its stored name is ours to give: never one a client sends.
            StepProof::Image { .. } => bail!("give an image by its path"),
            StepProof::Unknown => bail!("a kind of proof this daemon doesn't know"),
        });
    }
    let hex = |c: &String| (7..=64).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_hexdigit());
    let proves = new.proves.iter();
    Ok(WorkStep {
        kind: new.kind,
        outcome: new.outcome,
        note,
        proof,
        // Not redacted: it's matched against the check's own text.
        proves: proves
            .map(|c| clip(&one_line(&shown(c, false)), MAX_CHECK))
            .filter(|c| !c.is_empty())
            .collect(),
        dirty: new.dirty && new.commit.as_ref().is_some_and(hex),
        commit: new.commit.clone().filter(hex),
        ..Default::default()
    })
}

fn clip(text: &str, most: usize) -> String {
    match text.chars().count() > most {
        true => format!("{}…", text.chars().take(most).collect::<String>()),
        false => text.to_owned(),
    }
}

/// Words as they're kept: no control characters, nothing that looks like a secret.
fn text(text: &str, most: usize) -> String {
    let text = extract::redact(&shown(&plain(text), true));
    clip(text.trim(), most)
}

/// The end of a command's output.
fn output(out: &str) -> String {
    let text = extract::redact(&shown(&plain(out), true));
    let lines: Vec<&str> = text.trim_end().lines().collect();
    let kept = lines[lines.len().saturating_sub(MAX_LINES)..].join("\n");
    let over = kept.chars().count().saturating_sub(MAX_OUTPUT);
    match over > 0 || lines.len() > MAX_LINES {
        true => format!("…\n{}", kept.chars().skip(over).collect::<String>()),
        false => kept,
    }
}

/// `text` without terminal escapes, and each line as a carriage return left it.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.next() {
            // CSI: up to its final byte.
            Some('[') => {
                for c in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&c) {
                        break;
                    }
                }
            }
            // OSC: up to BEL or ST.
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    let line = |l: &str| {
        let l = l.trim_end_matches('\r');
        l.rsplit('\r').next().unwrap_or(l).to_owned()
    };
    out.split('\n').map(line).collect::<Vec<_>>().join("\n")
}

/// An image's bytes and what they are, by its content: a browser opens these, so
/// nothing that can hold a script (SVG, HTML) passes for one.
fn image(path: &Path) -> Result<(Vec<u8>, &'static str)> {
    let file =
        std::fs::File::open(path).with_context(|| format!("can't read {}", path.display()))?;
    if !file.metadata()?.is_file() {
        bail!("{} isn't a file", path.display());
    }
    let mut bytes = Vec::new();
    file.take(MAX_IMAGE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_IMAGE {
        bail!("{} is over {} MB", path.display(), MAX_IMAGE >> 20);
    }
    match image_type(&bytes) {
        Some(ext) => Ok((bytes, ext)),
        None => bail!("{} isn't a png, jpeg, webp or gif", path.display()),
    }
}

/// `png`, `jpeg`, `webp` or `gif`, by the first bytes.
pub fn image_type(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Some("png"),
        [0xff, 0xd8, 0xff, ..] => Some("jpeg"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("gif"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some("webp"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use valkyrie_proto::{NewImage, NewItem, StepState};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    fn backlog(name: &str) -> (Backlog, PathBuf, u32) {
        let dir = std::env::temp_dir().join(format!("valk-wsteps-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let backlog = Backlog::new(dir.join("backlog"));
        let new = NewItem {
            title: "t".into(),
            ..Default::default()
        };
        let id = backlog.add(&new, "human", 1).unwrap().id;
        (backlog, dir, id)
    }

    fn ran(exit: i32, output: &str) -> NewStep {
        NewStep {
            kind: StepKind::Tests,
            proof: vec![StepProof::Run {
                command: "cargo test".into(),
                exit: Some(exit),
                output: output.into(),
                ms: 5,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn steps_are_added_and_outlive_the_backlog_that_wrote_them() {
        let (b, dir, id) = backlog("kept");
        assert_eq!(b.get(id).unwrap().steps, Some(ItemSteps::default()));
        let session = StepSession {
            name: "fix".into(),
            conversation: Some("c1".into()),
        };
        b.record_step(id, &ran(1, "boom"), "codex", Some(session.clone()), 10)
            .unwrap();
        let item = b
            .record_step(id, &ran(0, "ok"), "claude", None, 20)
            .unwrap();
        let steps = item.steps.unwrap();
        assert_eq!((steps.count, steps.stands.len()), (2, 1));
        assert_eq!(steps.stands[0].state, StepState::Passed);
        assert_eq!((steps.stands[0].step, item.updated), (2, 20));

        // A daemon started later, from what's on disk.
        let again = Backlog::new(dir.join("backlog"));
        let got = again.steps(id).unwrap();
        assert_eq!(got.steps.len(), 2, "the failed run is still there");
        assert_eq!(got.steps[0].session, Some(session));
        assert_eq!(got.steps[0].state(), StepState::Failed);
        assert_eq!((&*got.steps[0].by, got.steps[0].at), ("codex", 10));

        // Changing the item keeps them, and deleting it takes them.
        again.stopped(id, Some("x")).unwrap();
        assert_eq!(again.get(id).unwrap().steps.unwrap().count, 2);
        let folder = again.steps_dir(id);
        assert!(folder.exists());
        again.delete(id).unwrap();
        assert!(!folder.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_line_cut_short_or_from_a_newer_build_costs_only_itself() {
        let (b, dir, id) = backlog("torn");
        b.record_step(id, &ran(0, "ok"), "claude", None, 1).unwrap();
        let path = b.steps_dir(id).join("steps.jsonl");
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str("{\"video\":{}}\n{\"step\":{\"id\":3,");
        std::fs::write(&path, text).unwrap();
        let item = b.record_step(id, &ran(1, "no"), "claude", None, 2).unwrap();
        assert_eq!(item.steps.unwrap().count, 4);
        let ids: Vec<u32> = b.steps(id).unwrap().steps.iter().map(|s| s.id).collect();
        assert_eq!(ids, [1, 4], "no id is given twice");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_step_says_why_when_it_wasnt_done() {
        let of = |outcome, note: &str| {
            checked(&NewStep {
                kind: StepKind::Mockup,
                outcome,
                note: note.into(),
                ..Default::default()
            })
        };
        assert!(of(StepOutcome::Skipped, " ").is_err());
        assert!(of(StepOutcome::Couldnt, "").is_err());
        assert!(of(StepOutcome::Unknown, "x").is_err());
        let link = "https://example.com/m".into();
        let mockup = NewStep {
            kind: StepKind::Mockup,
            proof: vec![StepProof::Link { url: link }],
            ..Default::default()
        };
        assert!(checked(&mockup).is_ok());
        assert!(of(StepOutcome::Done, "").is_err(), "nothing to look at");
        let step = of(StepOutcome::Skipped, "small\nfix").unwrap();
        assert_eq!(step.note, "small fix");
        assert!(checked(&NewStep::default()).is_err(), "other needs a word");
    }

    #[test]
    fn output_is_plain_cut_from_the_top_and_holds_no_secret() {
        let step = checked(&ran(
            0,
            "\u{1b}[32mgreen\u{1b}[0m \u{1b}]0;t\u{7}x\n10%\r100%\r\nAPI_KEY=hunter2hunter2\n",
        ))
        .unwrap();
        let StepProof::Run { output, .. } = &step.proof[0] else {
            panic!("a run");
        };
        assert_eq!(output, "green x\n100%\nAPI_KEY=[redacted]");

        let long: String = (0..500).map(|n| format!("line {n}\n")).collect();
        let step = checked(&ran(0, &long)).unwrap();
        let StepProof::Run { output, .. } = &step.proof[0] else {
            panic!("a run");
        };
        assert!(output.starts_with("…\n") && output.ends_with("line 499"));
        assert_eq!(output.lines().count(), MAX_LINES + 1);
    }

    #[test]
    fn an_image_is_known_by_its_content_and_kept_under_our_name() {
        let (b, dir, id) = backlog("image");
        let with = |file: &str, bytes: &[u8]| {
            let path = dir.join(file);
            std::fs::write(&path, bytes).unwrap();
            NewStep {
                kind: StepKind::Screenshots,
                images: vec![NewImage {
                    path,
                    label: "before".into(),
                }],
                ..Default::default()
            }
        };
        for (file, bytes) in [
            ("a.svg", &b"<svg onload=alert(1)>"[..]),
            ("a.png", b"<html>"),
        ] {
            let refused = b.record_step(id, &with(file, bytes), "claude", None, 1);
            assert!(refused.is_err(), "{file}");
        }
        assert_eq!(b.steps(id).unwrap().count, 0);
        b.record_step(id, &with("shot.txt", PNG), "claude", None, 1)
            .unwrap();
        std::fs::remove_file(dir.join("shot.txt")).unwrap();
        let kept = b.step_image(id, "1-1.png").unwrap();
        assert_eq!(std::fs::read(kept).unwrap(), PNG);
        for name in ["steps.jsonl", "../0001.json", "2-1.png", ""] {
            assert!(b.step_image(id, name).is_err(), "{name}");
        }
        // A client can't name a stored file itself.
        let planted = NewStep {
            kind: StepKind::Mockup,
            proof: vec![StepProof::Image {
                name: "../../0001.json".into(),
                label: String::new(),
            }],
            ..Default::default()
        };
        assert!(b.record_step(id, &planted, "claude", None, 1).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_answer_names_a_step_there_is() {
        let (b, dir, id) = backlog("answer");
        assert!(b.answer_step(id, 1, true, "", 1).is_err());
        b.record_step(id, &ran(0, "ok"), "claude", None, 1).unwrap();
        let item = b.answer_step(id, 1, false, "bigger", 2).unwrap();
        assert_eq!(item.steps.unwrap().count, 2);
        let got = b.steps(id).unwrap().answers;
        assert_eq!((got[0].approved, &*got[0].comment), (false, "bigger"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
