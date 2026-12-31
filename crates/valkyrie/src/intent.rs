//! `valk todo intent` (backlog #731): an item's intent read, written, and an agent's
//! draft of one accepted or thrown away.

use anyhow::{Result, bail};
use std::io::{BufRead, Write};
use valkyrie_proto::client::Client;
use valkyrie_proto::{Intent, IntentEdit, Item, ItemChange, SeenPiece};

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
    if i.is_change() {
        return format!(
            "change to the intent by {}, not accepted yet, so what's agreed stands:\n{}",
            who(&i.by),
            i.change_text()
        );
    }
    format!(
        "draft intent by {}, not accepted yet and in no brief:\n{}",
        who(&i.by),
        i.text()
    )
}

/// The pieces proposed with a draft, in full: they're accepted or discarded with it.
fn said_pieces(pieces: &[&Item]) -> String {
    let mut text = String::new();
    for p in pieces {
        text.push_str(&format!("\nproposed piece #{}: {}\n", p.number, p.title));
        if !p.body.is_empty() {
            text.push_str(&format!("{}\n", p.body));
        }
    }
    text
}

/// "it", or it and how many pieces.
fn all_of(pieces: usize) -> String {
    match pieces {
        0 => "it".into(),
        1 => "it and its piece".into(),
        n => format!("it and its {n} pieces"),
    }
}

/// The accepted one goes to stdout alone, so it can be saved, changed and given
/// back to `--set -`.
pub fn print(item: &Item, items: &[Item], tag: &str) {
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
        let pieces = item.draft_pieces(items);
        eprintln!(
            "\n{}\n{}\n`valk todo intent {tag} --accept` accepts {}, `--discard` throws it away",
            said_draft(d).trim_end(),
            said_pieces(&pieces),
            all_of(pieces.len())
        );
    }
}

/// Changes lines of what's agreed for `item`: yours as you say it, an agent's as a
/// change for you to accept.
pub async fn change(
    client: &Client,
    item: &Item,
    tag: &str,
    add: &[String],
    reword: &[String],
    drop: &[String],
) -> Result<()> {
    let agreed = item.agreed();
    // A line of the change that waits may be changed again.
    let on = item.intent_change().or(agreed.as_ref());
    let line = |was: &str, now: &str| match on {
        Some(on) => IntentEdit::reword(on, was, now)
            .or_else(|e| match &agreed {
                Some(agreed) => IntentEdit::reword(agreed, was, now).map_err(|_| e),
                None => Err(e),
            })
            .map_err(|e| anyhow::anyhow!("{tag}: {e}")),
        None => bail!("nothing is agreed for {tag} yet, so there's nothing to change"),
    };
    let mut edits = Vec::new();
    for pair in reword.as_chunks::<2>().0 {
        if pair[1].trim().is_empty() {
            bail!("say what “{}” should read, or --drop it", pair[0]);
        }
        edits.push(line(&pair[0], &pair[1])?);
    }
    for was in drop {
        edits.push(line(was, "")?);
    }
    edits.extend(add.iter().map(|l| IntentEdit::add(l)));
    let made = ItemChange::ChangeIntent { edits };
    let (now, _) = client.change_item(item.id, made).await?;
    match (now.intent_change(), item.intent_change()) {
        (Some(waits), _) if now.intent == item.intent => println!(
            "{tag} {}: change saved; the user accepts it, and until then what's agreed stands\n{}",
            item.title,
            waits.change_text().trim_end()
        ),
        (None, Some(_)) if now.intent == item.intent => {
            println!("{tag} {}: change taken back", item.title)
        }
        _ => println!("{tag} {}: intent changed", item.title),
    }
    Ok(())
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
        pieces: None,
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
pub async fn settle(
    client: &Client,
    item: &Item,
    items: &[Item],
    tag: &str,
    accept: bool,
) -> Result<()> {
    let Some(draft) = item.intent_draft.clone() else {
        bail!("{tag} has no draft intent waiting");
    };
    let pieces = item.draft_pieces(items);
    println!("{}{}", said_draft(&draft), said_pieces(&pieces));
    if accept && !pieces.is_empty() {
        println!("\nAccepted pieces are ready to build, so they may start on their own.");
    }
    let all = all_of(pieces.len());
    print!(
        "{} [y/N] ",
        match (accept, &item.intent) {
            _ if draft.is_change() => match accept {
                true => "Accept this change?".into(),
                false => "Throw this change away?".into(),
            },
            (true, Some(_)) => format!("Accept {all}, in place of the intent you have?"),
            (true, None) => format!("Accept {all}?"),
            (false, _) => format!("Throw {all} away?"),
        }
    );
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    if !matches!(answer.trim(), "y" | "Y" | "yes") {
        bail!("left as it was");
    }
    let changes = draft.is_change();
    let draft = Box::new(draft);
    let pieces = Some(pieces.into_iter().map(SeenPiece::of).collect());
    let change = match accept {
        true => ItemChange::AcceptIntent { draft, pieces },
        false => ItemChange::DiscardIntent { draft, pieces },
    };
    let (_, note) = client.change_item(item.id, change).await?;
    println!(
        "{tag} {}: {} {}",
        item.title,
        if changes { "intent change" } else { "intent" },
        if accept { "accepted" } else { "discarded" }
    );
    if let Some(note) = note {
        println!("{note}");
    }
    Ok(())
}
