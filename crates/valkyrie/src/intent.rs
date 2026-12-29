//! `valk todo intent` (backlog #731): an item's intent read, written, and an agent's
//! draft of one accepted or thrown away.

use anyhow::{Result, bail};
use std::io::{BufRead, Write};
use valkyrie_proto::client::Client;
use valkyrie_proto::{Intent, Item, ItemChange};

fn who(by: &str) -> &str {
    if by == "human" { "you" } else { by }
}

/// An accepted intent, as `valk todo show` prints it.
pub fn said(i: &Intent) -> String {
    match i.by.as_str() {
        "human" => format!("intent:\n{}", i.text()),
        by => format!("intent, written by {by} and accepted:\n{}", i.text()),
    }
}

/// A draft, likewise.
pub fn said_draft(i: &Intent) -> String {
    format!(
        "draft intent by {}, not accepted yet and in no brief:\n{}",
        who(&i.by),
        i.text()
    )
}

/// The accepted one goes to stdout alone, so it can be saved, changed and given
/// back to `--set -`.
pub fn print(item: &Item, tag: &str) {
    match &item.intent {
        Some(i) => print!("{}", i.text()),
        None => {
            eprintln!("{tag} has no intent");
            let checks = item.checks();
            if !checks.is_empty() {
                eprintln!("its own words say it's done when:");
                for c in checks {
                    eprintln!("- {c}");
                }
            }
        }
    }
    if let Some(d) = &item.intent_draft {
        eprintln!(
            "\n{}\n`valk todo intent {tag} --accept` accepts it, `--discard` throws it away",
            said_draft(d).trim_end()
        );
    }
}

pub async fn set(client: &Client, item: &Item, tag: &str, text: String) -> Result<()> {
    let text = match text.as_str() {
        "-" => std::io::read_to_string(std::io::stdin())?,
        _ => text,
    };
    let intent = Intent::parse(&text).map_err(anyhow::Error::msg)?;
    let clears = intent.is_empty();
    let change = ItemChange::Intent {
        intent: Box::new(intent),
        draft: None,
    };
    let (now, _) = client.change_item(item.id, change).await?;
    // An agent's is kept as a draft, whatever it asked for.
    let drafted = now.intent_draft != item.intent_draft;
    println!(
        "{tag} {}: {}",
        item.title,
        match (drafted, clears) {
            (true, _) => "draft intent saved; the user accepts it",
            (false, true) => "intent cleared",
            (false, false) => "intent saved",
        }
    );
    if !drafted && now.intent_draft.is_some() {
        println!("an agent's draft still waits: `valk todo intent {tag}` shows it");
    }
    Ok(())
}

/// Accepts or discards the draft just printed, and no other: the daemon refuses if
/// it changed while you read it.
pub async fn settle(client: &Client, item: &Item, tag: &str, accept: bool) -> Result<()> {
    let Some(draft) = item.intent_draft.clone() else {
        bail!("{tag} has no draft intent waiting");
    };
    println!("{}", said_draft(&draft));
    print!(
        "{} [y/N] ",
        match (accept, &item.intent) {
            (true, Some(_)) => "Accept it, in place of the one you have?",
            (true, None) => "Accept it?",
            (false, _) => "Throw it away?",
        }
    );
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    if !matches!(answer.trim(), "y" | "Y" | "yes") {
        bail!("left as it was");
    }
    let draft = Box::new(draft);
    let change = match accept {
        true => ItemChange::AcceptIntent { draft },
        false => ItemChange::DiscardIntent { draft },
    };
    client.change_item(item.id, change).await?;
    println!(
        "{tag} {}: intent {}",
        item.title,
        if accept { "accepted" } else { "discarded" }
    );
    Ok(())
}
