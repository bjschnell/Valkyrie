//! What a session's agent showed (backlog #744), and the mockups on its item, in the
//! docs column beside it: rows there, opened by the desktop, or drawn here where that
//! can't (`picture_view`). The web app lists the same ones (`web/src/lib/pictures.ts`).

use crate::{App, RunDone, links};
use anyhow::Context;
use std::path::{Path, PathBuf};
use valkyrie_proto::client::Client;
use valkyrie_proto::{
    Doc, Item, Picture, PictureKind, SessionId, StepApproval, StepProof, WorkStep,
};

/// What their group is called in the list, which it comes first in.
pub(crate) const GROUP: &str = "pictures and mockups";

/// What a row opens, as its key in the list says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Shot {
    Picture(u32),
    Page(u32),
    Link(String),
    /// An item's id, and the name its step kept the image by.
    Mockup(u32, String),
}

impl Shot {
    pub(crate) fn from_key(key: &str) -> Option<Shot> {
        let (kind, what) = key.strip_prefix("shown:")?.split_once(':')?;
        Some(match kind {
            "picture" => Shot::Picture(what.parse().ok()?),
            "page" => Shot::Page(what.parse().ok()?),
            "link" => Shot::Link(what.to_owned()),
            "mockup" => {
                let (item, name) = what.split_once(':')?;
                Shot::Mockup(item.parse().ok()?, name.to_owned())
            }
            _ => return None,
        })
    }

    fn key(&self) -> String {
        match self {
            Shot::Picture(id) => format!("shown:picture:{id}"),
            Shot::Page(id) => format!("shown:page:{id}"),
            Shot::Link(url) => format!("shown:link:{url}"),
            Shot::Mockup(item, name) => format!("shown:mockup:{item}:{name}"),
        }
    }

    /// The word its row starts with.
    pub(crate) fn word(&self) -> &'static str {
        match self {
            Shot::Picture(_) => "picture",
            Shot::Page(_) => "page",
            Shot::Link(_) => "link",
            Shot::Mockup(..) => "mockup",
        }
    }

    /// A row of the list: `about` under it, then when.
    fn row(&self, title: &str, about: String, at: u64) -> Doc {
        let created = jiff::Timestamp::from_second(at as i64);
        Doc {
            id: 0,
            kind: Default::default(),
            title: title.to_owned(),
            path: String::new(),
            key: self.key(),
            unread: false,
            by: about,
            created: created.map(|t| t.to_string()).unwrap_or_default(),
            session: None,
            commit: None,
            item: None,
            repo: None,
            edited: Vec::new(),
            hash: None,
            text: None,
        }
    }
}

/// A web address, and nothing an opener could take for a file or an option.
fn web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

fn shown(pictures: &[Picture]) -> Vec<(u64, Doc)> {
    let row = |p: &Picture| {
        let shot = match p.kind {
            PictureKind::Picture => Shot::Picture(p.id),
            PictureKind::Page => Shot::Page(p.id),
            PictureKind::Link if web(&p.url) => Shot::Link(p.url.clone()),
            _ => return None,
        };
        Some((p.at, shot.row(&p.label, String::new(), p.at)))
    };
    pictures.iter().filter_map(row).collect()
}

/// `item`'s mockups: those waiting on the user, or else the newest one.
fn mockups(item: &Item, steps: &[WorkStep], answers: &[StepApproval]) -> Vec<(u64, Doc)> {
    let waits = item.mockup_waiting().is_some();
    let newest = item.steps.as_ref().and_then(|s| s.mockup.as_ref());
    let from: Vec<&WorkStep> = match waits {
        true => valkyrie_proto::mockup::waiting(steps, answers),
        false => {
            let is = |s: &&WorkStep| newest.is_some_and(|m| m.step == s.id);
            steps.iter().filter(is).collect()
        }
    };
    let about = match waits {
        true => format!("#{} waits on you", item.number),
        false => format!("#{}", item.number),
    };
    let mut out = Vec::new();
    for s in from {
        for p in &s.proof {
            let (shot, title) = match p {
                StepProof::Image { name, label } => (
                    Shot::Mockup(item.id, name.clone()),
                    if label.is_empty() { "mockup" } else { label },
                ),
                StepProof::Link { url } if web(url) => (Shot::Link(url.clone()), url.as_str()),
                _ => continue,
            };
            out.push((s.at, shot.row(title, about.clone(), s.at)));
        }
    }
    out
}

/// The rows for `session`, the newest first. What can't be listed (an older daemon
/// has no pictures) is left out: its docs still show.
pub(crate) async fn rows(client: &Client, session: SessionId, item: Option<Item>) -> Vec<Doc> {
    let mut all = shown(&client.pictures(session).await.unwrap_or_default());
    if let Some(item) = item.filter(|i| i.steps.as_ref().is_some_and(|s| s.mockup.is_some()))
        && let Ok((steps, answers, _)) = client.item_steps(item.id).await
    {
        all.extend(mockups(&item, &steps, &answers));
    }
    all.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    all.into_iter().map(|(_, row)| row).collect()
}

/// Read by a browser before anything of the page's: it gets no network here either.
const NO_NETWORK: &str = "<!doctype html><meta http-equiv=\"Content-Security-Policy\" \
     content=\"default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval'; \
     style-src 'unsafe-inline'; img-src data: blob:; media-src data: blob:; \
     font-src data:; form-action 'none'; base-uri 'none'\">\n";

/// A copy of the page at `path` for the desktop's browser, beside it.
fn page_to_open(path: &Path) -> anyhow::Result<PathBuf> {
    let html = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let copy = path.with_extension("open.html");
    let mut file = valkyrie_proto::private_file();
    let mut file = file.write(true).create(true).truncate(true).open(&copy)?;
    std::io::Write::write_all(&mut file, &[NO_NETWORK.as_bytes(), &html].concat())?;
    Ok(copy)
}

async fn open(client: &Client, session: SessionId, shot: Shot) -> Result<&'static str, String> {
    let said = |e: anyhow::Error| format!("{e:#}");
    let (path, how) = match shot {
        Shot::Picture(id) => (
            client.picture_file(session, id).await.map_err(said)?,
            "in your picture viewer",
        ),
        Shot::Mockup(item, name) => (
            client.step_image(item, name).await.map_err(said)?,
            "in your picture viewer",
        ),
        Shot::Page(id) => {
            let path = client.picture_file(session, id).await.map_err(said)?;
            (page_to_open(&path).map_err(said)?, "in your browser")
        }
        Shot::Link(url) => {
            links::open_page(&url).await?;
            return Ok("in your browser");
        }
    };
    if !path.is_file() {
        return Err("it's gone".into());
    }
    links::open_file(&path).await.map(|()| how)
}

impl App {
    /// The item `session` is on.
    pub(crate) fn item_on(&self, session: SessionId) -> Option<Item> {
        let work = valkyrie_proto::session_work(&self.items, self.boot(), session);
        work.item.cloned()
    }

    /// Opens what the row `key` beside `session` names, in front of you or not at all.
    pub(crate) fn open_shot(&mut self, session: SessionId, key: &str) {
        let Some(shot) = Shot::from_key(key) else {
            return self.say("this valk can't open that".into());
        };
        let link = matches!(shot, Shot::Link(_));
        if let (Shot::Link(url), true) = (&shot, links::over_ssh()) {
            return self.open_url(url);
        }
        // The files are on the daemon's machine.
        let far = crate::remote().is_some() && !link;
        if far || !links::has_desktop() {
            return match shot {
                Shot::Picture(_) | Shot::Mockup(..) => self.ask_picture(session, shot, key),
                Shot::Page(_) => {
                    self.say("a terminal can't show a page: open it on the web or phone".into())
                }
                Shot::Link(_) => self.say("no desktop here: open it on the web or phone".into()),
            };
        }
        let Some(tx) = self.run_done.clone() else {
            return;
        };
        let client = self.client.clone();
        tokio::spawn(async move {
            let _ = tx.send(RunDone::Picture(match open(&client, session, shot).await {
                Ok(how) => format!("opened {how}"),
                Err(e) => format!("couldn't open it: {e}"),
            }));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use valkyrie_proto::{ItemSteps, Mockup, MockupState, StepKind};

    #[test]
    fn a_row_says_what_it_opens() {
        for shot in [
            Shot::Picture(3),
            Shot::Page(4),
            Shot::Link("https://claude.ai/a:b".into()),
            Shot::Mockup(9, "1-2.png".into()),
        ] {
            assert_eq!(Shot::from_key(&shot.key()), Some(shot));
        }
        for key in ["file:a.md", "8", "shown:tape:1", "shown:page:x", "shown:"] {
            assert_eq!(Shot::from_key(key), None, "{key}");
        }
        // Only a web address goes to an opener.
        let link = |url: &str| Picture {
            kind: PictureKind::Link,
            url: url.into(),
            ..Default::default()
        };
        let rows = shown(&[link("https://a.b"), link("file:///etc/passwd"), link("-x")]);
        assert_eq!(rows.len(), 1);
        assert!(shown(&[Picture::default()]).is_empty(), "an unknown kind");
    }

    #[test]
    fn an_items_mockups_are_those_waiting_or_the_newest() {
        let step = |id: u32| WorkStep {
            id,
            at: u64::from(id),
            kind: StepKind::Mockup,
            outcome: valkyrie_proto::StepOutcome::Done,
            proof: vec![
                StepProof::Image {
                    name: format!("{id}-1.png"),
                    label: "phone".into(),
                },
                StepProof::Text {
                    text: "words".into(),
                },
            ],
            ..Default::default()
        };
        let item = |state| {
            let mut item = crate::backlog::tests::item(9, 1);
            item.number = 7;
            item.steps = Some(ItemSteps {
                mockup: Some(Mockup {
                    step: 2,
                    state,
                    ..Default::default()
                }),
                ..Default::default()
            });
            item
        };
        let steps = [step(1), step(2)];
        let says = |state| -> Vec<(String, String)> {
            let rows = mockups(&item(state), &steps, &[]);
            rows.into_iter().map(|(_, d)| (d.key, d.by)).collect()
        };
        let key = |id: u32| format!("shown:mockup:9:{id}-1.png");
        let waits = || "#7 waits on you".to_owned();
        assert_eq!(
            says(MockupState::Waiting),
            [(key(2), waits()), (key(1), waits())]
        );
        assert_eq!(says(MockupState::Approved), [(key(2), "#7".into())]);
    }

    #[test]
    fn a_page_opens_as_a_copy_with_no_network() {
        let dir = std::env::temp_dir().join(format!("valk-tui-page-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("4.html"), "<p>hi").unwrap();
        let copy = page_to_open(&dir.join("4.html")).unwrap();
        let text = std::fs::read_to_string(&copy).unwrap();
        assert_eq!(copy, dir.join("4.open.html"));
        assert!(text.starts_with("<!doctype html><meta http-equiv") && text.ends_with("<p>hi"));
        assert_eq!(std::fs::read(dir.join("4.html")).unwrap(), b"<p>hi");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
