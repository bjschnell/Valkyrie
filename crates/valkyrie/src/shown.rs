//! `valk show`, and the MCP tool beside it (backlog #744).

use anyhow::{Context, Result};
use valkyrie_proto::client::Client;
use valkyrie_proto::{NewPicture, SessionId};

/// `what` as the daemon takes it: a link as it is, a file by its absolute path.
pub(crate) fn new_picture(what: &str, label: &str) -> Result<NewPicture> {
    let link = what.starts_with("https://") || what.starts_with("http://");
    let what = match link {
        true => what.to_owned(),
        false => {
            let path = valkyrie_proto::canonical(std::path::Path::new(what))
                .with_context(|| format!("can't read {what}"))?;
            path.to_str().context("the path isn't UTF-8")?.to_owned()
        }
    };
    Ok(NewPicture {
        what,
        label: label.to_owned(),
    })
}

/// `show_picture` in the MCP server's list.
pub(crate) fn tool() -> serde_json::Value {
    serde_json::json!({
        "name": "show_picture",
        "description": "Show the user a picture, a mockup or a link beside this session, where they can open it from the web app, a phone or the TUI. Use it for every picture you make for them, instead of giving its path. An .html file opens as a live page they can click through; it must hold its own styles and scripts, since it gets no network. The file is copied. Same as `valk show`.",
        "inputSchema": {"type": "object", "properties": {
            "what": {"type": "string", "description": "A png, jpeg, webp, gif or .html file's path, or an http(s) link"},
            "label": {"type": "string", "description": "What to call it, a few words; its file name otherwise"}
        }, "required": ["what"]}
    })
}

/// Shows them, and what to tell whoever asked.
pub(crate) async fn show(
    client: &Client,
    session: SessionId,
    show: Vec<NewPicture>,
) -> Result<String> {
    let n = show.len();
    let all = client.show_pictures(session, show).await?;
    let labels: Vec<&str> = all.iter().take(n).rev().map(|p| &*p.label).collect();
    Ok(format!("shown beside this session: {}", labels.join(", ")))
}
