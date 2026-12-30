//! `valk todo step`: records a step on a backlog item with its proof (backlog
//! #733). Given a command, valk runs it itself and keeps how it ended, which is
//! the only thing that earns a tick.

use anyhow::{Context, Result, bail};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use valkyrie_context::git::Git;
use valkyrie_proto::client::Client;
use valkyrie_proto::{Item, NewImage, NewStep, StepKind, StepOutcome, StepProof, WorkStep};

/// The end of a command's output held for the daemon, which keeps less.
const TAIL: usize = 64 * 1024;

#[derive(clap::Args)]
pub struct StepArgs {
    /// mockup, reproduce, failing-test, build, tests, screenshots or other.
    #[arg(value_parser = parse_kind)]
    pub kind: StepKind,
    /// The item (default: the one this session is on).
    #[arg(short, long = "item", value_name = "N")]
    pub id: Option<crate::todo::Ref>,
    /// Left out: why, in a line.
    #[arg(long, value_name = "WHY", conflicts_with_all = ["couldnt", "command", "text", "link", "images"])]
    pub skip: Option<String>,
    /// Not possible: what you tried.
    #[arg(long, value_name = "TRIED")]
    pub couldnt: Option<String>,
    /// A word on it.
    #[arg(short, long, conflicts_with_all = ["skip", "couldnt"])]
    pub note: Option<String>,
    /// A png, jpeg, webp or gif, `before=shot.png` to label it; repeat for more.
    #[arg(long = "image", value_name = "[LABEL=]FILE")]
    pub images: Vec<String>,
    /// Words or output as proof, shown as reported; `-` reads it from stdin.
    #[arg(long)]
    pub text: Option<String>,
    /// A link as proof.
    #[arg(long, value_name = "URL")]
    pub link: Vec<String>,
    /// A "Done when" line it shows, as written; repeat for more.
    #[arg(long, value_name = "CHECK")]
    pub proves: Vec<String>,
    /// A command for valk to run as the proof. Its exit code is valk's too.
    #[arg(last = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

fn parse_kind(s: &str) -> Result<StepKind, String> {
    StepKind::parse(s).ok_or_else(|| {
        let all: Vec<_> = StepKind::ALL.iter().map(|k| k.as_str()).collect();
        format!("one of {}", all.join(", "))
    })
}

/// Refuses, before a long command is run for nothing, a daemon that keeps no steps.
async fn keeps_steps(client: &Client, id: u32) -> Result<()> {
    let items = client.items().await?;
    if items.iter().any(|i| i.id == id && i.steps.is_none()) {
        bail!("this daemon is older than valk and keeps no steps: run `valk upgrade` first");
    }
    Ok(())
}

/// Records the step on item `id`: the item, how the step stands in words, and the
/// exit code to leave with, a run's own.
pub async fn record(
    client: &Client,
    socket: &Path,
    id: u32,
    args: StepArgs,
) -> Result<(Item, String, i32)> {
    keeps_steps(client, id).await?;
    let here = std::env::current_dir()?;
    let (outcome, note) = match (args.skip, args.couldnt) {
        (Some(why), _) => (StepOutcome::Skipped, why),
        (_, Some(tried)) => (StepOutcome::Couldnt, tried),
        _ => (StepOutcome::Done, args.note.unwrap_or_default()),
    };
    let mut proof = Vec::new();
    if let Some(mut text) = args.text {
        if text == "-" {
            text.clear();
            std::io::stdin().read_to_string(&mut text)?;
        }
        proof.push(StepProof::Text { text });
    }
    proof.extend(args.link.into_iter().map(|url| StepProof::Link { url }));
    // Before the command, which may commit: this is what it ran on.
    let (commit, dirty) = checked_out(&here);
    let mut step = NewStep {
        kind: args.kind,
        outcome,
        note,
        proof,
        images: images(&args.images, &here)?,
        proves: args.proves,
        commit,
        dirty,
    };
    let mut code = 0;
    if !args.command.is_empty() {
        let command = args.command;
        let run = tokio::task::spawn_blocking(move || run(&command)).await?;
        if let StepProof::Run { exit, .. } = &run {
            code = exit.unwrap_or(1);
        }
        step.proof.push(run);
    }
    // The daemon names what it keeps; here they only count.
    let images = step.images.iter().map(|i| StepProof::Image {
        name: String::new(),
        label: i.label.clone(),
    });
    let says = WorkStep {
        kind: step.kind,
        outcome: step.outcome,
        proof: step.proof.iter().cloned().chain(images).collect(),
        ..Default::default()
    }
    .says();
    let says = match step.kind == StepKind::Mockup && step.outcome == StepOutcome::Done {
        true => format!("{says}, now with the user to approve"),
        false => says,
    };
    let item = match client.record_step(id, step.clone()).await {
        Ok(item) => item,
        // A long run may outlast the daemon it started under: an upgrade puts
        // another in its place. A daemon that still answers has refused it.
        Err(e) if client.items().await.is_ok() => return Err(e),
        Err(_) => {
            let (client, _pushes) = Client::connect(socket).await?;
            let recorded = client.record_step(id, step).await;
            recorded.context("the step wasn't recorded")?
        }
    };
    Ok((item, says, code))
}

/// The MCP tool `record_step`, as listed.
pub fn tool() -> serde_json::Value {
    let step_kinds: Vec<&str> = valkyrie_proto::StepKind::ALL
        .iter()
        .map(|k| k.as_str())
        .collect();
    serde_json::json!({
        "name": "record_step",
        "description": "Record a step this session's backlog item went through (a failing test, tests, screenshots), or why it was skipped. What you give here shows as reported. For a tick, let valk run the command itself: `valk todo step tests -- <command>` in a shell.",
        "inputSchema": {"type": "object", "properties": {
            "kind": {"type": "string", "enum": step_kinds},
            "item": {"type": "integer", "description": "The item's number in this repository (default: the one this session is on)"},
            "skip": {"type": "string", "description": "Left out: why, in one line"},
            "couldnt": {"type": "string", "description": "Not possible: what you tried"},
            "note": {"type": "string", "description": "A word on it"},
            "text": {"type": "string", "description": "Words or output as proof"},
            "link": {"type": "string", "description": "An http(s) link as proof"},
            "images": {"type": "array", "items": {"type": "string"}, "description": "png, jpeg, webp or gif files, each a path or label=path (before=, after=, mockup=)"},
            "proves": {"type": "array", "items": {"type": "string"}, "description": "The \"Done when\" lines it shows, as written"}
        }, "required": ["kind"]}
    })
}

/// The MCP tool `record_step`: what an agent says, with nothing run.
pub async fn from_json(client: &Client, cwd: &Path, args: &serde_json::Value) -> Result<String> {
    let word = |key: &str| args[key].as_str().filter(|s| !s.trim().is_empty());
    let list = |key: &str| -> Vec<String> {
        let all = args[key].as_array().into_iter().flatten();
        all.filter_map(|v| v.as_str().map(str::to_owned)).collect()
    };
    let kind = parse_kind(word("kind").unwrap_or_default()).map_err(anyhow::Error::msg)?;
    let (outcome, note) = match (word("skip"), word("couldnt")) {
        (Some(_), Some(_)) => bail!("skipped or couldn't, not both"),
        (Some(why), _) => (StepOutcome::Skipped, why),
        (_, Some(tried)) => (StepOutcome::Couldnt, tried),
        _ => (StepOutcome::Done, word("note").unwrap_or_default()),
    };
    let text = word("text").map(|t| StepProof::Text { text: t.into() });
    let link = word("link").map(|u| StepProof::Link { url: u.into() });
    let (commit, dirty) = checked_out(cwd);
    let step = NewStep {
        kind,
        outcome,
        note: note.to_owned(),
        proof: text.into_iter().chain(link).collect(),
        images: images(&list("images"), cwd)?,
        proves: list("proves"),
        commit,
        dirty,
    };
    let given = match &args["item"] {
        serde_json::Value::Null => None,
        n => Some(
            n.to_string()
                .trim_matches('"')
                .parse()
                .map_err(anyhow::Error::msg)?,
        ),
    };
    let id = crate::todo::or_mine(client, given).await?;
    keeps_steps(client, id).await?;
    let item = client.record_step(id, step).await?;
    Ok(format!("recorded on #{}: {}", item.number, kind.as_str()))
}

/// The commit at `dir` and whether anything there isn't committed.
fn checked_out(dir: &Path) -> (Option<String>, bool) {
    let git = Git::at(dir, Duration::from_secs(10));
    let said = |args: &[&str]| {
        let out = git.run(args).ok()?;
        Some(String::from_utf8_lossy(&out).trim().to_owned())
    };
    let commit = said(&["rev-parse", "HEAD"]).filter(|c| !c.is_empty());
    let dirty = said(&["status", "--porcelain"]).is_some_and(|s| !s.is_empty());
    (commit, dirty)
}

/// `before=shot.png`, or a file on its own.
pub fn images(given: &[String], here: &Path) -> Result<Vec<NewImage>> {
    let one = |given: &String| {
        // A file that has a `=` in its name is that file.
        let (label, file) = match given.split_once('=') {
            Some((label, file)) if !here.join(given).exists() => (label, file),
            _ => ("", given.as_str()),
        };
        if file.is_empty() {
            bail!("`{given}` names no file");
        }
        Ok(NewImage {
            path: here.join(file),
            label: label.to_owned(),
        })
    };
    given.iter().map(one).collect()
}

/// Runs `command`, its output going on to ours as it comes, and keeps its end. One
/// that can't start is as a shell has it: 127 for one not found, else 126.
fn run(command: &[String]) -> StepProof {
    let started = Instant::now();
    let tail = Arc::new(Mutex::new(VecDeque::new()));
    let child = Command::new(&command[0])
        .args(&command[1..])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let exit = match child {
        Ok(mut child) => {
            let out = child.stdout.take().map(|o| {
                let tail = Arc::clone(&tail);
                std::thread::spawn(move || pass_on(o, std::io::stdout(), &tail))
            });
            let err = child.stderr.take().map(|e| {
                let tail = Arc::clone(&tail);
                std::thread::spawn(move || pass_on(e, std::io::stderr(), &tail))
            });
            let status = child.wait();
            for reader in [out, err].into_iter().flatten() {
                let _ = reader.join();
            }
            status.ok().and_then(|s| s.code())
        }
        Err(e) => {
            let why = format!("{}: {e}\n", command[0]);
            eprint!("{why}");
            keep(&tail, why.as_bytes());
            Some(match e.kind() {
                std::io::ErrorKind::NotFound => 127,
                _ => 126,
            })
        }
    };
    let bytes: Vec<u8> = match tail.lock() {
        Ok(mut t) => t.drain(..).collect(),
        Err(_) => Vec::new(),
    };
    StepProof::Run {
        command: command
            .iter()
            .map(|w| quoted(w))
            .collect::<Vec<_>>()
            .join(" "),
        exit,
        output: String::from_utf8_lossy(&bytes).into_owned(),
        ms: started.elapsed().as_millis() as u64,
    }
}

/// `word` as a shell takes it back, so a command kept can be run again as it reads.
fn quoted(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c);
    match !word.is_empty() && word.chars().all(plain) {
        true => word.to_owned(),
        false => format!("'{}'", word.replace('\'', r"'\''")),
    }
}

fn pass_on(mut from: impl Read, mut to: impl Write, tail: &Mutex<VecDeque<u8>>) {
    let mut buf = [0; 8192];
    while let Ok(n @ 1..) = from.read(&mut buf) {
        let _ = to.write_all(&buf[..n]).and_then(|()| to.flush());
        keep(tail, &buf[..n]);
    }
}

fn keep(tail: &Mutex<VecDeque<u8>>, bytes: &[u8]) {
    if let Ok(mut tail) = tail.lock() {
        tail.extend(bytes);
        let over = tail.len().saturating_sub(TAIL);
        tail.drain(..over);
    }
}

/// The item's steps for `valk todo show`: a line each, what's expected and missing
/// too; empty when there's nothing to say.
pub async fn show(client: &Client, item: &Item, pieces: bool) -> Result<String> {
    use valkyrie_proto::StepsShown;
    let rows = match item.steps_shown(pieces) {
        StepsShown::Nothing => return Ok(String::new()),
        StepsShown::NoneReported => return Ok("\nsteps: none reported\n".into()),
        StepsShown::Rows(rows) => rows,
    };
    let (steps, answers, moved) = client.item_steps(item.id).await?;
    let mut out = String::from("\nsteps:\n");
    for (kind, stands) in rows {
        let Some(step) = stands.and_then(|s| steps.iter().find(|w| w.id == s.step)) else {
            out += &format!("  {}: not reported\n", kind.as_str());
            continue;
        };
        out += &format!(
            "  {}: {}",
            kind.as_str(),
            item.mockup_says(step.id)
                .map_or_else(|| step.says(), |(s, _)| s.to_owned())
        );
        if !step.note.is_empty() {
            out += &format!(": {}", step.note.replace('\n', " "));
        }
        out += &format!(" (by {}", if step.by == "human" { "you" } else { &step.by });
        if let Some(c) = &step.commit {
            out += &format!(", at {}", &c[..c.len().min(7)]);
        }
        if step.dirty {
            out += " with uncommitted changes";
        }
        if moved.contains(&step.id) {
            out += ", the branch has moved since";
        }
        out += ")\n";
        for p in &step.proof {
            match p {
                StepProof::Run { command, .. } => out += &format!("    $ {command}\n"),
                StepProof::Image { name, label } => {
                    let path = client.step_image(item.id, name.clone()).await?;
                    let label = if label.is_empty() { "image" } else { label };
                    out += &format!("    {label}: {}\n", path.display());
                }
                StepProof::Link { url } => out += &format!("    {url}\n"),
                StepProof::Text { .. } | StepProof::Unknown => {}
            }
        }
        if kind == StepKind::FailingTest
            && let Some(then) = valkyrie_proto::bug_steps::then(&steps)
        {
            out += &format!("    {}", then.says());
            if let Some(c) = then.step().and_then(|s| s.commit.as_deref()) {
                out += &format!(" (at {})", &c[..c.len().min(7)]);
            }
            out.push('\n');
        }
        if let Some(a) = answers.iter().rev().find(|a| a.step == step.id) {
            // Its row says how a mockup was answered.
            let word = match a.approved {
                _ if item.mockup_says(step.id).is_some() => "",
                true => "approved",
                false => "changes wanted",
            };
            let said = [word, &a.comment.replace('\n', " ")];
            let said = said.into_iter().filter(|s| !s.is_empty());
            let said = said.collect::<Vec<_>>().join(": ");
            if !said.is_empty() {
                out += &format!("    you: {said}\n");
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_run_keeps_its_exit_and_both_streams() {
        let sh = |c: &str| run(&["sh".into(), "-c".into(), c.into()]);
        let StepProof::Run { exit, output, .. } = sh("echo out; echo err >&2; exit 3") else {
            panic!("a run");
        };
        assert_eq!(exit, Some(3));
        assert!(output.contains("out") && output.contains("err"), "{output}");
        let StepProof::Run { exit, .. } = sh("kill -9 $$") else {
            panic!("a run");
        };
        assert_eq!(exit, None);
        let StepProof::Run { exit, output, .. } = run(&["/no/such/thing".into()]) else {
            panic!("a run");
        };
        assert_eq!(exit, Some(127));
        assert!(output.contains("/no/such/thing"));
        let kept = ["sh", "-c", "it's; x", "a/b=c", ""].map(quoted).join(" ");
        assert_eq!(kept, r"sh -c 'it'\''s; x' a/b=c ''");
    }

    #[test]
    fn an_image_may_have_a_label() {
        let here = Path::new("/w");
        let got = images(&["before=a.png".into(), "/x/b.png".into()], here).unwrap();
        assert_eq!((&*got[0].label, &*got[1].label), ("before", ""));
        assert_eq!(got[0].path, Path::new("/w/a.png"));
        assert_eq!(got[1].path, Path::new("/x/b.png"));
        assert!(images(&["before=".into()], here).is_err());
    }
}
