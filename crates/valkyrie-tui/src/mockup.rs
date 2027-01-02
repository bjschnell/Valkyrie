//! A mockup waiting on you (backlog #734), on its item in the backlog page. `v` opens its
//! pictures, or draws them here where the desktop can't (`picture_view::Window`), and
//! only then does `a` approve them; `C` asks for changes. The web card does the same (web/src/components/Mockup.tsx).

use crate::backlog::{Do, Typing};
use crate::edit::LineEdit;
use crate::intent::Accepts;
use crate::picture_view::{self, Window, title};
use crate::theme::Theme;
use crate::work_steps::{self, Loaded};
use crate::{App, links};
use ratatui::style::Stylize;
use ratatui::text::Line;
use valkyrie_proto::client::Client;
use valkyrie_proto::{Item, StepProof, mockup};

/// What one answer covers: every mockup since the last answer, the newest first.
#[derive(Debug, Default, PartialEq, Eq)]
struct Shows {
    /// The newest one's step, which an answer names.
    step: u32,
    /// `(name, label)` of each picture.
    images: Vec<(String, String)>,
    links: Vec<String>,
    /// What reads here as it is, a link no browser takes included.
    text: Vec<String>,
}

/// `None` until the item's steps are read.
fn shows(item: &Item, loaded: Option<&Loaded>) -> Option<Shows> {
    let step = item.mockup_waiting()?.step;
    let loaded = loaded.filter(|l| Some(l.key) == work_steps::key(item))?;
    let waiting = mockup::waiting(&loaded.steps, &loaded.answers);
    if waiting.first()?.id != step {
        return None;
    }
    let mut out = Shows {
        step,
        ..Shows::default()
    };
    for p in waiting.iter().flat_map(|s| &s.proof) {
        match p {
            StepProof::Image { name, label } => out.images.push((name.clone(), label.clone())),
            StepProof::Link { url } if is_web(url) => out.links.push(url.clone()),
            StepProof::Link { url } => out.text.push(url.clone()),
            StepProof::Text { text } => out.text.extend(text.lines().map(str::to_owned)),
            StepProof::Run { .. } | StepProof::Unknown => {}
        }
    }
    Some(out)
}

/// An agent wrote it: anything but a page's address isn't handed to the system's opener.
fn is_web(url: &str) -> bool {
    let start = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    start.starts_with("https://") || start.starts_with("http://")
}

/// What the page knows of the selected item's mockup.
#[derive(Clone, Copy)]
pub(crate) struct Seen<'a> {
    pub(crate) loaded: Option<&'a Loaded>,
    /// The mockup `v` opened last, by item and step: a newer one isn't it.
    pub(crate) opened: Option<(u32, u32)>,
    /// The detail is on screen, and whole: a mockup in words is read there.
    pub(crate) shown: bool,
    pub(crate) whole: bool,
    /// Its pictures are drawn here, not opened in the desktop's viewer.
    pub(crate) draws: bool,
    /// There's a browser here. Without one (SSH) a link is read as it is, for you to
    /// open yourself, and holds nothing up (backlog #788).
    pub(crate) browser: bool,
}

impl Seen<'_> {
    /// Words are read here; a picture, or a page with a browser for it, has to be opened.
    fn opens(&self, shows: &Shows) -> bool {
        !shows.images.is_empty() || self.browser && !shows.links.is_empty()
    }

    /// Some of it is read on the item.
    fn reads(&self, shows: &Shows) -> bool {
        !shows.text.is_empty() || !self.browser && !shows.links.is_empty()
    }

    fn opened(&self, item: &Item, shows: &Shows) -> bool {
        self.opened == Some((item.id, shows.step))
    }

    /// Whether `a` can approve it, or what has to be done first.
    fn ready(&self, item: &Item, shows: &Shows) -> Result<(), String> {
        if !self.shown {
            Err("look at it first: ↩ shows it".into())
        } else if self.opens(shows) && !self.opened(item, shows) {
            Err("look at it first: v opens it".into())
        } else if self.reads(shows) && !self.whole {
            let n = item.number;
            Err(format!("it doesn't all fit here: valk todo show {n}"))
        } else {
            Ok(())
        }
    }
}

const READING: &str = "still reading the mockup: press it again";

/// `a`, once neither the item nor its intent is what it accepts.
pub(crate) fn approve(item: &Item, seen: Seen) -> Do {
    let Some(shows) = shows(item, seen.loaded) else {
        return Do::Say(READING.into());
    };
    match seen.ready(item, &shows) {
        Ok(()) => Do::AnswerMockup {
            id: item.id,
            step: shows.step,
            approved: true,
            comment: String::new(),
        },
        Err(why) => Do::Say(why),
    }
}

/// `v`.
pub(crate) fn view(item: &Item, seen: Seen) -> Do {
    match shows(item, seen.loaded) {
        None => Do::Say(READING.into()),
        Some(s) if s.images.is_empty() && s.links.is_empty() => {
            Do::Say("it's in words: they're all here".into())
        }
        Some(s) => Do::OpenMockup {
            id: item.id,
            step: s.step,
            images: (s.images.into_iter())
                .map(|(name, label)| (name, title(&label)))
                .collect(),
            links: s.links,
        },
    }
}

/// `C`: what should change, to write.
pub(crate) fn changes(item: &Item) -> Option<Typing> {
    let m = item.mockup_waiting()?;
    Some(Typing::Changes {
        id: item.id,
        number: item.number,
        step: m.step,
        by: m.by.clone(),
        text: LineEdit::default(),
    })
}

/// The footer's keys while a mockup is what's next to answer, five at most. An
/// intent's own (`intent::keys`) come first. `first` is what `↩` does.
pub(crate) fn keys(
    item: &Item,
    seen: Seen,
    first: &'static str,
) -> Option<Vec<(&'static str, &'static str)>> {
    item.mockup_waiting()?;
    let (view, change) = (("v", "view mockup"), ("C", "ask for changes"));
    let edit = ("e", "edit");
    match Accepts::of(item)? {
        Accepts::Intent => None,
        Accepts::Item => Some(vec![
            ("a", "accept item"),
            view,
            change,
            edit,
            ("d", "drop item"),
        ]),
        Accepts::Mockup => {
            let first = if first == "open" { "open agent" } else { first };
            let mut keys = vec![("↩", first)];
            let shows = shows(item, seen.loaded);
            // In words, there's nothing for `v` to open.
            if shows.as_ref().is_none_or(|s| seen.opens(s)) {
                keys.push(view);
            }
            // Offered only where it works.
            if shows.is_some_and(|s| seen.ready(item, &s).is_ok()) {
                keys.push(("a", "approve mockup"));
            }
            keys.extend([change, edit]);
            Some(keys)
        }
    }
}

/// The block for a waiting mockup, a blank line first; empty for an item without one.
pub(crate) fn lines(item: &Item, seen: Seen, now: u64, t: &Theme) -> Vec<Line<'static>> {
    let Some(m) = item.mockup_waiting() else {
        return Vec::new();
    };
    let shows = shows(item, seen.loaded);
    let opened = shows
        .as_ref()
        .is_some_and(|s| seen.opens(s) && seen.opened(item, s));
    let ago = crate::age(m.at * 1000, now);
    let mark = match (opened, seen.draws) {
        (false, _) => "",
        (true, true) => " · seen",
        (true, false) => " · opened",
    };
    let mut out = vec![
        Line::default(),
        Line::from(vec![
            " Mockup to approve".fg(t.accent).bold(),
            format!(" by {} · {ago}{mark}", m.by).fg(t.muted),
        ]),
    ];
    let opens = shows.as_ref().is_none_or(|s| seen.opens(s));
    let now_opens = if opens && !opened {
        " · v opens it now"
    } else {
        ""
    };
    let how = match Accepts::of(item) {
        Some(Accepts::Item) if item.intent_draft.is_some() => {
            format!("a takes the item, then the intent, then this{now_opens}")
        }
        Some(Accepts::Item) => format!("a takes the item first, then this{now_opens}"),
        Some(Accepts::Intent) => format!("a takes the intent first, then this{now_opens}"),
        _ if opened && seen.draws => "a approves what you saw · C asks for changes".into(),
        _ if opened => "a approves what you opened · C asks for changes".into(),
        _ if !opens => "a approves it · C asks for changes".into(),
        _ if shows.as_ref().is_some_and(|s| s.images.is_empty()) => {
            "v opens it in your browser, then a can approve".into()
        }
        _ if seen.draws => "v draws them here, then a can approve".into(),
        _ => "v opens them in your picture viewer, then a can approve".into(),
    };
    out.push(Line::from(format!(" {how}").fg(t.muted)));
    let Some(shows) = shows else {
        return out;
    };
    let yours = !seen.browser && !shows.links.is_empty();
    let named = (shows.images.into_iter()).map(|(name, label)| (title(&label), name, opened));
    let links = (shows.links.into_iter()).map(|url| ("link".to_owned(), url, opened && !yours));
    let rows: Vec<_> = named.chain(links).collect();
    let wide = rows.iter().map(|(l, ..)| l.chars().count()).max();
    let wide = wide.unwrap_or_default().min(24);
    for (label, what, opened) in rows {
        out.push(Line::from(vec![
            "   ".into(),
            if opened { "✓ " } else { "" }.fg(t.done),
            format!("{label:<wide$}").fg(t.fg),
            format!("  {what}").fg(t.muted),
        ]));
    }
    if yours {
        let why = match links::over_ssh() {
            true => "can't open over SSH",
            false => "no desktop here",
        };
        let pad = " ".repeat(wide + 5);
        out.push(Line::from(
            format!("{pad}{why}: open it yourself").fg(t.muted),
        ));
    }
    out.extend(
        shows
            .text
            .into_iter()
            .map(|l| Line::from(format!("   {l}").fg(t.fg))),
    );
    out
}

/// Opens each of them here, or says which one didn't.
async fn open_all(
    client: &Client,
    id: u32,
    images: Vec<(String, String)>,
    pages: Vec<String>,
) -> Result<(), String> {
    let mut files = Vec::new();
    for (name, _) in images {
        let path = client.step_image(id, name.clone()).await;
        let path = path.map_err(|e| format!("{e:#}"))?;
        if !path.is_file() {
            return Err(format!("{name} is gone"));
        }
        files.push((name, path));
    }
    for (name, path) in files {
        let got = links::open_file(&path).await;
        got.map_err(|e| format!("{name}: {e}"))?;
    }
    for url in pages {
        let got = links::open_page(&url).await;
        got.map_err(|e| format!("{url}: {e}"))?;
    }
    Ok(())
}

impl App {
    /// Opens a mockup's pictures and pages, after which `a` can approve it. Only what
    /// did open in front of you counts (backlog #756), so the opener's word is waited
    /// for, off the key loop: `mockup_opened` hears it. Pictures with no viewer for
    /// them are drawn here (backlog #788), once any page has opened.
    pub(crate) fn open_mockup(
        &mut self,
        id: u32,
        step: u32,
        mut images: Vec<(String, String)>,
        mut pages: Vec<String>,
    ) {
        if !links::has_desktop() {
            // Read on the item, whole, for you to open (backlog #788).
            let page = std::mem::take(&mut pages).into_iter().next();
            if let (true, Some(page)) = (images.is_empty(), page) {
                let said = match links::over_ssh().then(|| links::open(&page)) {
                    Some(Ok(_)) => format!("copied {page} (no browser over SSH): open it yourself"),
                    Some(Err(e)) => format!("can't copy the link: {e}"),
                    None => "no desktop here: open the link yourself".into(),
                };
                return self.say(said);
            }
        }
        let draw = match picture_view::draws_here() {
            true => Window::mockup(id, step, std::mem::take(&mut images)),
            false => None,
        };
        let draw = match draw {
            Some(window) if pages.is_empty() => return self.ask_window(window),
            draw => draw,
        };
        let Some(tx) = self.run_done.clone() else {
            return;
        };
        let client = self.client.clone();
        tokio::spawn(async move {
            let got = open_all(&client, id, images, pages).await;
            let _ = tx.send(crate::RunDone::Mockup {
                id,
                step,
                got,
                draw: draw.map(Box::new),
            });
        });
    }

    /// What came of opening mockup `step` of item `id`.
    pub(crate) fn mockup_opened(
        &mut self,
        id: u32,
        step: u32,
        got: Result<(), String>,
        draw: Option<Box<Window>>,
    ) {
        if let Err(e) = got {
            return self.say(format!("can't open the mockup: {e}"));
        }
        // Its pictures are still to be looked at.
        if let Some(window) = draw {
            return self.ask_window(*window);
        }
        if let Some(page) = &mut self.backlog {
            page.opened = Some((id, step));
        }
        self.say(format!("opened #{}'s mockup", self.item_no(id)));
    }

    /// Sends your answer to the mockup that was on screen: the daemon refuses it if a
    /// newer one came in. What you wrote is then back to send for that one.
    pub(crate) async fn answer_mockup(
        &mut self,
        id: u32,
        step: u32,
        approved: bool,
        comment: String,
    ) {
        let sent = self
            .client
            .answer_step(id, step, approved, comment.clone())
            .await;
        match sent {
            Ok((item, note)) => {
                let did = match approved {
                    true => "mockup approved",
                    false => "asked for changes",
                };
                let note = note.map(|n| format!(". {n}")).unwrap_or_default();
                self.say(format!("#{} {did}{note}", item.number));
                self.show_item(item);
            }
            Err(e) => {
                self.say(format!("{e:#}"));
                let item = self.items.iter().find(|i| i.id == id);
                let again = item.filter(|_| !approved).and_then(changes);
                if let (
                    Some(page),
                    Some(Typing::Changes {
                        id,
                        number,
                        step,
                        by,
                        ..
                    }),
                ) = (&mut self.backlog, again)
                {
                    let text = LineEdit::new(comment);
                    page.typing = Some(Typing::Changes {
                        id,
                        number,
                        step,
                        by,
                        text,
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backlog::{Page, rows};
    use valkyrie_proto::{ClientMsg, Intent, ItemStatus, ItemSteps, MockupState, StepKind};
    use valkyrie_proto::{StepApproval, WorkStep};

    fn image(label: &str) -> StepProof {
        StepProof::Image {
            name: format!("1-{label}.png"),
            label: label.into(),
        }
    }

    fn link(url: &str) -> StepProof {
        StepProof::Link { url: url.into() }
    }

    fn words(text: &str) -> StepProof {
        StepProof::Text { text: text.into() }
    }

    /// Item 1 with these mockups, one record each, as the daemon sends and is asked.
    fn with(mockups: &[&[StepProof]]) -> (Item, Loaded) {
        let steps: Vec<WorkStep> = (1..)
            .zip(mockups)
            .map(|(id, proof)| WorkStep {
                id,
                kind: StepKind::Mockup,
                by: "claude".into(),
                proof: proof.to_vec(),
                ..Default::default()
            })
            .collect();
        let mut item = crate::backlog::tests::item(1, 1);
        item.steps = Some(ItemSteps {
            count: steps.len() as u32,
            stands: valkyrie_proto::work_step::standing(&steps),
            unreproduced: None,
            mockup: mockup::standing(&steps, &[], &[]),
        });
        let loaded = Loaded {
            key: work_steps::key(&item).unwrap(),
            steps,
            answers: vec![],
            moved: vec![],
        };
        (item, loaded)
    }

    fn page(loaded: &Loaded) -> Page {
        let mut page = Page::default();
        page.reading = true;
        page.steps = Some(loaded.clone());
        page
    }

    fn press(page: &mut Page, item: &Item, keys: &str) -> Vec<Do> {
        page.keys(
            keys.as_bytes(),
            &rows(std::slice::from_ref(item), &[], 7),
            &[],
            7,
        )
    }

    fn screen(page: &Page, item: &Item, h: u16) -> String {
        let t = crate::theme::DRACULA;
        let all = std::slice::from_ref(item);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(84, h)).unwrap();
        terminal
            .draw(|f| page.draw(f, &rows(all, &[], 7), all, &[], 7, 60_000, &t))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = |r: &[ratatui::buffer::Cell]| r.iter().map(|c| c.symbol()).collect::<String>();
        let keys = crate::keysheet::said();
        let lines: Vec<String> = buffer.content().chunks(84).map(row).chain([keys]).collect();
        lines.join("\n")
    }

    fn approves(step: u32) -> Do {
        Do::AnswerMockup {
            id: 1,
            step,
            approved: true,
            comment: String::new(),
        }
    }

    #[test]
    fn a_mockup_is_opened_before_it_can_be_approved_and_a_newer_one_again() {
        let url = "https://example.com/m";
        let (item, loaded) = with(&[&[image("desktop"), image("phone"), link(url)]]);
        let mut p = page(&loaded);
        let text = screen(&p, &item, 40);
        for said in [
            "Mockup to approve by claude",
            "v opens them in your picture viewer, then a can approve",
            "   desktop  1-desktop.png",
            "   phone    1-phone.png",
            "   link     https://example.com/m",
            "· Mockup        waiting on you",
            "↩ launch · v view mockup · C ask for changes · e edit",
        ] {
            assert!(text.contains(said), "{said}: {text}");
        }
        assert_eq!(text.matches("1-phone.png").count(), 1, "drawn once: {text}");
        assert_eq!(
            press(&mut p, &item, "a"),
            [Do::Say("look at it first: v opens it".into())]
        );
        assert_eq!(
            press(&mut p, &item, "v"),
            [Do::OpenMockup {
                id: 1,
                step: 1,
                images: vec![
                    ("1-desktop.png".into(), "desktop".into()),
                    ("1-phone.png".into(), "phone".into())
                ],
                links: vec![url.into()],
            }]
        );
        p.opened = Some((1, 1));
        let text = screen(&p, &item, 40);
        for said in [
            "· opened",
            "a approves what you opened · C asks for changes",
            "✓ desktop  1-desktop.png",
            "↩ launch · v view mockup · a approve mockup · C ask for changes · e edit",
        ] {
            assert!(text.contains(said), "{said}: {text}");
        }
        assert_eq!(press(&mut p, &item, "a"), [approves(1)]);

        // A newer one: what was opened isn't what waits.
        let (item, loaded) = with(&[&[image("desktop")], &[image("phone")]]);
        let still_old = press(&mut p, &item, "a");
        assert_eq!(still_old, [Do::Say(READING.into())], "not read yet");
        p.steps = Some(loaded);
        assert!(!screen(&p, &item, 40).contains("a approve"));
        assert!(matches!(&press(&mut p, &item, "a")[..], [Do::Say(_)]));
        // One answer covers both, so `v` opens both.
        let [
            Do::OpenMockup {
                step: 2, images, ..
            },
        ] = &press(&mut p, &item, "v")[..]
        else {
            panic!("the newest, with every one since the last answer");
        };
        let names: Vec<&str> = images.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["1-phone.png", "1-desktop.png"]);
    }

    /// The item, its intent and its mockup all wait: one press never takes two.
    #[test]
    fn a_accepts_the_item_then_the_intent_then_the_mockup() {
        let (mut item, loaded) = with(&[&[image("desktop")]]);
        let mut p = page(&loaded);
        p.opened = Some((1, 1));
        item.status = ItemStatus::Proposed;
        item.intent_draft = Some(Intent {
            why: "w".into(),
            by: "claude".into(),
            ..Default::default()
        });
        let text = screen(&p, &item, 40);
        assert!(text.contains("a takes the item, then the intent, then this"));
        assert!(text.contains("a accept item · I edit intent"), "{text}");
        assert!(!text.contains("approve mockup"), "{text}");
        assert_eq!(press(&mut p, &item, "a"), [Do::Status(1, ItemStatus::Open)]);
        item.status = ItemStatus::Open;
        let text = screen(&p, &item, 40);
        assert!(text.contains("a takes the intent first, then this"));
        assert!(text.contains("a accept intent · I edit intent"), "{text}");
        assert!(!text.contains("approve mockup"), "{text}");
        assert!(matches!(
            &press(&mut p, &item, "a")[..],
            [Do::SettleIntent { accept: true, .. }]
        ));
        item.intent_draft = None;
        assert_eq!(press(&mut p, &item, "a"), [approves(1)]);
        // Without an intent the item still comes first.
        item.status = ItemStatus::Proposed;
        let text = screen(&p, &item, 40);
        let keys = "a accept item · v view mockup · C ask for changes · e edit · d drop item";
        assert!(text.contains(keys), "{text}");
        assert_eq!(press(&mut p, &item, "a"), [Do::Status(1, ItemStatus::Open)]);
        // Finished: nothing waits.
        item.status = ItemStatus::Shipped;
        assert!(!screen(&p, &item, 40).contains("Mockup to approve"));
        assert!(press(&mut p, &item, "a").is_empty());
    }

    #[test]
    fn one_in_words_is_read_here_and_whole() {
        let odd = "file:///etc/passwd";
        let long = "a list\n".repeat(30);
        let (item, loaded) = with(&[&[words("a list, then a button"), link(odd)]]);
        let mut p = page(&loaded);
        let text = screen(&p, &item, 40);
        assert!(text.contains("a list, then a button") && text.contains(odd));
        assert!(text.contains("↩ launch · a approve mockup · C ask for changes · e edit"));
        assert!(matches!(&press(&mut p, &item, "v")[..], [Do::Say(_)]));
        assert_eq!(press(&mut p, &item, "a"), [approves(1)]);
        // Cut off, it wasn't all seen.
        let (item, loaded) = with(&[&[words(&long)]]);
        let mut p = page(&loaded);
        assert!(screen(&p, &item, 24).contains("there's more: valk todo show 1"));
        assert!(matches!(&press(&mut p, &item, "a")[..], [Do::Say(_)]));
        // Nor is the narrow list the item.
        p.reading = false;
        screen(&p, &item, 60);
        assert!(matches!(&press(&mut p, &item, "a")[..], [Do::Say(_)]));
    }

    #[test]
    fn asking_for_changes_says_what() {
        let (item, loaded) = with(&[&[image("desktop")]]);
        let mut p = page(&loaded);
        assert!(press(&mut p, &item, "C").is_empty());
        let text = screen(&p, &item, 40);
        assert!(text.contains("What should change on #1"), "{text}");
        assert!(text.contains("↩ send to claude  esc cancel"), "{text}");
        assert!(matches!(&press(&mut p, &item, "\r")[..], [Do::Say(_)]));
        assert_eq!(
            press(&mut p, &item, "hours first\r"),
            [Do::AnswerMockup {
                id: 1,
                step: 1,
                approved: false,
                comment: "hours first".into(),
            }]
        );
        assert!(p.typing.is_none());
        // The item's other prompts show where it's all there is on screen, too.
        press(&mut p, &item, "Nleft: tests");
        let text = screen(&p, &item, 24);
        assert!(text.contains("note on #1  left: tests"), "{text}");
        p.typing = None;
        // An item without a mockup has neither key, and draws as before.
        let plain = crate::backlog::tests::item(1, 1);
        assert!(press(&mut p, &plain, "vC").is_empty() && p.typing.is_none());
        assert!(!screen(&p, &plain, 40).contains("ockup"));
    }

    #[test]
    fn the_answer_reads_on_its_step() {
        let (mut item, mut loaded) = with(&[&[image("desktop")]]);
        let mut answered = |state, approved, comment: &str| {
            let m = item.steps.as_mut().unwrap().mockup.as_mut().unwrap();
            m.state = state;
            loaded.answers = vec![StepApproval {
                step: 1,
                approved,
                comment: comment.into(),
                at: 0,
            }];
            screen(&page(&loaded), &item, 40)
        };
        let text = answered(MockupState::Changes, false, "hours first");
        assert!(text.contains("· Mockup        changes wanted"), "{text}");
        assert!(text.contains("     you: hours first"), "{text}");
        let text = answered(MockupState::Approved, true, "");
        assert!(text.contains("✓ Mockup        approved by you"), "{text}");
        assert!(
            !text.contains("you: ") && !text.contains("to approve"),
            "{text}"
        );
    }

    /// Backlog #788: with no browser a link is yours to open, and holds nothing up.
    #[test]
    fn over_ssh_a_link_is_read_here_in_full() {
        let url = "https://example.com/a/preview/with/a/long/address/that/goes/past/one/line?of=the&detail=pane#end";
        links::OVER_SSH.with(|s| s.set(true));
        let (item, loaded) = with(&[&[image("desktop"), link(url)]]);
        let mut p = page(&loaded);
        let text = screen(&p, &item, 40);
        for said in [
            "v draws them here, then a can approve",
            "can't open over SSH: open it yourself",
        ] {
            assert!(text.contains(said), "{said}: {text}");
        }
        let joined: String = text.split_whitespace().collect();
        assert!(joined.contains(url), "{text}");
        assert!(matches!(&press(&mut p, &item, "a")[..], [Do::Say(_)]));
        p.opened = Some((1, 1));
        let text = screen(&p, &item, 40);
        for said in ["· seen", "a approves what you saw", "✓ desktop"] {
            assert!(text.contains(said), "{said}: {text}");
        }
        assert!(!text.contains("✓ link"), "{text}");
        assert_eq!(press(&mut p, &item, "a"), [approves(1)]);

        // Nothing but a link: there's no picture to wait for.
        let (item, loaded) = with(&[&[link(url)]]);
        let mut p = page(&loaded);
        assert!(screen(&p, &item, 40).contains("a approves it"));
        assert_eq!(press(&mut p, &item, "a"), [approves(1)]);
        // Cut off, it wasn't shown in full.
        screen(&p, &item, 9);
        assert!(matches!(&press(&mut p, &item, "a")[..], [Do::Say(_)]));
        links::OVER_SSH.with(|s| s.set(false));
    }

    /// Only what did open can be approved: nothing opens over SSH, with no desktop, or
    /// with nothing that takes it (backlog #756).
    #[tokio::test]
    async fn v_opens_it_here_and_not_over_ssh() {
        let dir = std::env::temp_dir().join(format!("valk-tui-mockup-{}", std::process::id()));
        let (mut app, sent) = crate::tests::answering_app(&dir, vec![]).await;
        app.items = vec![with(&[&[image("desktop")]]).0];
        app.backlog = Some(Page::default());
        let opened = |app: &App| app.backlog.as_ref().unwrap().opened;
        let took = || links::OPENED.with(|o| std::mem::take(&mut *o.borrow_mut()));
        let (images, pages) = (
            vec![("1-1.png".to_owned(), "desktop".to_owned())],
            vec!["https://e.com".to_owned()],
        );

        let (tx, mut done) = tokio::sync::mpsc::unbounded_channel();
        app.run_done = Some(tx);
        took();

        // Over SSH or with no desktop they're drawn here, and a terminal that can't
        // leaves them unseen.
        for no_desktop in [&links::OVER_SSH, &links::NO_DESKTOP] {
            no_desktop.with(|s| s.set(true));
            app.open_mockup(1, 1, images.clone(), pages.clone());
            app.picture_answered(false);
            assert_eq!((opened(&app), took()), (None, vec![]));
            assert!(app.status.contains("can't draw pictures"), "{}", app.status);
            no_desktop.with(|s| s.set(false));
        }
        // Nor with an opener that says it can't.
        links::REFUSES.with(|r| r.set(true));
        for (images, pages) in [(images.clone(), vec![]), (vec![], pages.clone())] {
            app.open_mockup(1, 1, images, pages);
            app.on_run_done(done.recv().await.unwrap());
            assert_eq!((opened(&app), took()), (None, vec![]));
            assert!(
                app.status.contains("nothing here opens it"),
                "{}",
                app.status
            );
        }
        links::REFUSES.with(|r| r.set(false));
        app.open_mockup(1, 1, images, pages);
        app.on_run_done(done.recv().await.unwrap());
        assert_eq!(opened(&app), Some((1, 1)));
        assert_eq!(took().len(), 2);
        // Gone from disk: nothing was looked at.
        app.open_mockup(1, 2, vec![("gone.png".into(), "gone".into())], vec![]);
        app.on_run_done(done.recv().await.unwrap());
        assert_eq!((opened(&app), took()), (Some((1, 1)), vec![]));
        assert!(app.status.ends_with("gone.png is gone"), "{}", app.status);

        app.answer_mockup(1, 1, true, String::new()).await;
        assert_eq!(app.status, "#1 mockup approved. claude is being told.");
        // Refused, as for a newer one: what was written is back in the prompt.
        app.items = vec![with(&[&[image("a")], &[image("b")]]).0];
        app.answer_mockup(1, 1, false, "hours first".into()).await;
        let typing = &app.backlog.as_ref().unwrap().typing;
        assert!(
            matches!(typing, Some(Typing::Changes { step: 2, text, .. }) if text.text() == "hours first"),
            "{typing:?}"
        );
        let sent = sent.lock().unwrap();
        let answers = |m: &&ClientMsg| matches!(m, ClientMsg::AnswerStep { .. });
        assert_eq!(sent.iter().filter(answers).count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
