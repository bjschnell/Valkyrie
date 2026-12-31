//! `valk todo meant` (backlog #747): whether a shipped item is what you meant.

use anyhow::Result;
use valkyrie_proto::client::Client;
use valkyrie_proto::{Item, ItemChange, MeantAnswer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Said {
    Yes,
    No,
    /// Not saying; it isn't asked again.
    Dismiss,
}

/// Where the question stands, as `valk todo show` prints it. `tag` names an item.
pub fn said(item: &Item, tag: impl Fn(u32) -> String) -> Option<String> {
    let meant = item.meant.as_ref()?;
    Some(match (meant.answer, meant.item) {
        (Some(MeantAnswer::Yes), _) => "you said this is what you meant".into(),
        (Some(MeantAnswer::No), Some(id)) => {
            format!("you said this isn't what you meant: filed as {}", tag(id))
        }
        (Some(MeantAnswer::No), None) => "you said this isn't what you meant".into(),
        (Some(MeantAnswer::Dismissed), _) => return None,
        (None, _) if meant.asked.is_none() => "merged, but not into the default branch yet".into(),
        (None, _) => format!(
            "is this what you meant? `valk todo meant {} yes`, `no \"<what's different>\"` or `dismiss`",
            tag(item.id)
        ),
    })
}

pub async fn run(
    client: &Client,
    item: &Item,
    tag: &str,
    answer: Option<Said>,
    words: String,
) -> Result<()> {
    let Some(answer) = answer else {
        match &item.intent {
            Some(i) if item.meant.is_some() => print!("{}", i.text()),
            _ => eprintln!(
                "{tag} isn't asked about: only an item that shipped with an accepted intent is"
            ),
        }
        if let Some(said) = said(item, |_| tag.to_owned()) {
            eprintln!("\n{said}");
        }
        return Ok(());
    };
    if answer != Said::No && !words.is_empty() {
        anyhow::bail!("only a `no` takes words: `valk todo meant {tag} no \"<what's different>\"`");
    }
    let answer = match answer {
        Said::Yes => MeantAnswer::Yes,
        Said::No => MeantAnswer::No,
        Said::Dismiss => MeantAnswer::Dismissed,
    };
    let change = ItemChange::Meant { answer, words };
    let (_, note) = client.change_item(item.id, change).await?;
    let said = match answer {
        MeantAnswer::Yes => "it's what you meant",
        MeantAnswer::No => "it isn't what you meant",
        MeantAnswer::Dismissed => "not asked again",
    };
    let filed = note.map(|n| format!("; {n}")).unwrap_or_default();
    println!("{tag} {}: {said}{filed}", item.title);
    Ok(())
}
