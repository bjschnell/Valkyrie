//! Refining an item from the backlog page (backlog #732): `H` has an agent say it
//! back, or goes to the one that is; and the pieces its draft intent came with,
//! accepted and discarded with it once they've been read.

use crate::App;
use crate::backlog::{Do, last_agent};
use crate::theme::Theme;
use anyhow::Result;
use ratatui::layout::Rect;
use ratatui::style::Stylize;
use ratatui::text::Line;
use valkyrie_proto::{Held, Item, ItemStatus, SeenPiece};

/// The proposed pieces of the item `id` as last drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shown {
    pub id: u32,
    pub pieces: Vec<SeenPiece>,
    /// The end of them has been on screen: nothing settles them before that.
    pub whole: bool,
    /// How far down the item is scrolled, as asked and as last drawn.
    pub top: u16,
    drawn: u16,
}

impl Shown {
    /// `item`'s as they are now, from where `before` left them if they're the same.
    pub(crate) fn of(item: &Item, all: &[Item], before: Option<Self>) -> Self {
        let pieces: Vec<SeenPiece> = item
            .draft_pieces(all)
            .into_iter()
            .map(SeenPiece::of)
            .collect();
        match before {
            Some(b) if b.id == item.id && b.pieces == pieces => b,
            _ => Self {
                id: item.id,
                pieces,
                whole: false,
                top: 0,
                drawn: 0,
            },
        }
    }

    /// The row a pane `height` high is drawn from, `last` at most, and never past
    /// rows that weren't on screen, however fast the keys came.
    pub(crate) fn scrolled(&mut self, last: u16, height: u16) -> u16 {
        let next = self.drawn + height.saturating_sub(2);
        self.top = self.top.min(last).min(next);
        self.drawn = self.top;
        self.whole |= self.top == last;
        self.top
    }
}

/// What `H` does to `item`.
pub(crate) fn press(item: &Item) -> Do {
    let n = item.number;
    match item.status {
        ItemStatus::Proposed => Do::Say("accept it first: a".into()),
        ItemStatus::Open if item.project.is_none() => {
            Do::Say(format!("#{n} has no folder yet: pick one in the web app"))
        }
        ItemStatus::Open => Do::Refine {
            id: item.id,
            agent: match &item.refining {
                Some(r) => crate::backlog::briefed(&r.agent).unwrap_or("claude"),
                None => last_agent(item),
            },
        },
        other => Do::Say(format!("#{n} is {}: o reopens it", other.as_str())),
    }
}

/// The footer's word for `H`.
pub(crate) fn word(item: &Item) -> &'static str {
    match item.refining {
        Some(_) => "open refining",
        None => "refine",
    }
}

/// Under the title of an item nobody has started: why it doesn't start by itself, or
/// that it's short on detail, which waits while you're `typing`. Nothing for any other.
pub(crate) fn lines(item: &Item, typing: bool, now: u64, t: &Theme) -> Vec<Line<'static>> {
    let held = match (item.held(), &item.refining) {
        (Some(Held::Refining), Some(r)) => {
            let ago = crate::age(r.at * 1000, now);
            Line::from(vec![
                " Being refined".fg(t.accent).bold(),
                format!(" by {} · {ago} · so it won't start by itself", r.agent).fg(t.muted),
            ])
        }
        (Some(held), _) => Line::from(format!(" {}", held.says()).fg(t.muted)),
        _ if !typing && item.thin() && item.project.is_some() => {
            Line::from(" Short on detail? H has an agent say it back to you first".fg(t.muted))
        }
        _ => return Vec::new(),
    };
    vec![held]
}

/// The pieces proposed with a draft, in full, under it.
pub(crate) fn piece_lines(item: &Item, all: &[Item], t: &Theme) -> Vec<Line<'static>> {
    let pieces = item.draft_pieces(all);
    if pieces.is_empty() {
        return Vec::new();
    }
    let mut out = vec![
        Line::default(),
        Line::from(vec![
            " Proposed pieces".fg(t.accent).bold(),
            " one pull request each · accepted or discarded with the intent".fg(t.muted),
        ]),
    ];
    for p in pieces {
        out.push(Line::from(format!("   #{} {}", p.number, p.title).fg(t.fg)));
        out.extend(
            p.body
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| Line::from(format!("     {l}").fg(t.muted))),
        );
    }
    out.push(Line::from(
        " Accepted pieces are ready to build, so they may start on their own".fg(t.muted),
    ));
    out
}

/// How far down `text` goes in `pane`: the last top row that still fills it.
pub(crate) fn last_top(text: &[Line<'static>], pane: Rect) -> u16 {
    let width = pane.width.saturating_sub(2);
    let mut top = 0;
    while top < 2000 && crate::intent::runs_past_from(text, width, pane.height + top) {
        top += 1;
    }
    top
}

/// What a daemon too old to refine items says, in words.
fn too_old(e: anyhow::Error) -> anyhow::Error {
    match valkyrie_proto::refine::unknown(&format!("{e:#}")) {
        true => anyhow::anyhow!(valkyrie_proto::refine::TOO_OLD),
        false => e,
    }
}

impl App {
    /// Starts `agent` refining item `id`, or finds the one that is, and goes there.
    pub(crate) async fn refine(&mut self, id: u32, agent: &str) -> Result<()> {
        let size = self.session_size()?;
        let info = self
            .client
            .refine_item(id, agent, size, None)
            .await
            .map_err(too_old)?;
        self.park();
        self.refresh().await;
        self.switch_to(info.id).await;
        self.unpark_unless_attached();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backlog::{Page, rows, tests::item};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use valkyrie_proto::{Intent, ItemKind, Refining};

    fn idea() -> Item {
        let mut i = item(1, 1);
        i.title = "Saved carts".into();
        i.project = Some("/shop".into());
        i
    }

    /// `idea` with a draft, and `n` pieces proposed with it.
    fn drafted(n: u32) -> Vec<Item> {
        let mut one = idea();
        one.intent_draft = Some(Intent {
            why: "carts get lost".into(),
            by: "claude".into(),
            ..Default::default()
        });
        let mut all = vec![one];
        for id in 2..2 + n {
            let mut p = item(id, 1);
            p.title = format!("Piece {id}");
            p.body = "Done when:\n- it works".into();
            p.status = ItemStatus::Proposed;
            p.parent = Some(1);
            p.project = Some("/shop".into());
            p.filed_by = Some((7, 4));
            all.push(p);
        }
        all
    }

    fn screen(page: &Page, all: &[Item], h: u16) -> String {
        let t = crate::theme::DRACULA;
        let rows = rows(all, &[], 7);
        let mut terminal = Terminal::new(TestBackend::new(90, h)).unwrap();
        let draw = |f: &mut ratatui::Frame| page.draw(f, &rows, all, &[], 7, 60_000, &t);
        terminal.draw(draw).unwrap();
        let cells = terminal.backend().buffer().content().chunks(90);
        let lines: Vec<String> = cells
            .map(|r| r.iter().map(|c| c.symbol()).collect())
            .chain([crate::keysheet::said()])
            .collect();
        lines.join("\n")
    }

    /// The page with item 1 read on its own.
    fn on(all: &[Item]) -> Page {
        let at = rows(all, &[], 7).iter().position(|(_, i)| i.id == 1);
        let mut page = Page::default();
        (page.reading, page.cursor) = (true, at.unwrap());
        page
    }

    fn press(page: &mut Page, all: &[Item], keys: &[u8]) -> Vec<Do> {
        page.keys(keys, &rows(all, &[], 7), &[], 7)
    }

    #[test]
    fn a_short_item_is_offered_refining_in_one_line_and_never_while_typing() {
        let mut one = idea();
        let hint = "Short on detail? H has an agent say it back to you first";
        let page = on(std::slice::from_ref(&one));
        assert!(screen(&page, std::slice::from_ref(&one), 24).contains(hint));
        one.body = "word ".repeat(30);
        let text = screen(&page, std::slice::from_ref(&one), 24);
        assert!(
            !text.contains("Short on detail") && text.contains("H refine"),
            "{text}"
        );
        // Adding one: the prompt alone, its keys as they were.
        let thin = [idea()];
        let mut adding = on(&thin);
        adding.reading = false;
        press(&mut adding, &thin, b"n");
        let text = screen(&adding, &thin, 24);
        assert!(!text.contains("Short on detail"), "{text}");
        assert!(text.contains("↩ add") && text.contains("alt ↩ add and refine"));
    }

    #[test]
    fn return_adds_an_item_and_alt_return_has_it_refined_too() {
        let add = |keys: &[u8]| {
            let mut page = Page::default();
            page.keys(b"n", &[], &[], 7);
            page.keys(b"save the cart", &[], &[], 7);
            page.keys(keys, &[], &[], 7)
        };
        let added = |refine| {
            [Do::Add {
                kind: ItemKind::Bug,
                text: "save the cart".into(),
                refine,
            }]
        };
        assert_eq!(add(b"\r"), added(false));
        assert_eq!(add(b"\x1b\r"), added(true));
        assert!(add(b"\x1b").is_empty(), "esc still cancels");
    }

    #[test]
    fn h_refines_an_open_item_and_no_other() {
        let mut one = idea();
        let go = |agent| Do::Refine { id: 1, agent };
        assert_eq!(super::press(&one), go("claude"));
        one.refining = Some(Refining {
            session: 4,
            boot: 7,
            agent: "codex".into(),
            checkout: "/x".into(),
            at: 1,
            settled: false,
        });
        assert_eq!(super::press(&one), go("codex"), "the one that's there");
        let text = screen(
            &on(std::slice::from_ref(&one)),
            std::slice::from_ref(&one),
            24,
        );
        assert!(text.contains("Being refined by codex"), "{text}");
        assert!(text.contains("H open refining"), "{text}");
        one.status = ItemStatus::Proposed;
        assert_eq!(super::press(&one), Do::Say("accept it first: a".into()));
        one.status = ItemStatus::Dropped;
        assert!(matches!(super::press(&one), Do::Say(_)));
        (one.status, one.project) = (ItemStatus::Open, None);
        assert!(matches!(super::press(&one), Do::Say(_)));
    }

    #[test]
    fn one_accept_takes_the_draft_and_the_pieces_once_all_of_it_was_on_screen() {
        let all = drafted(2);
        let mut page = on(&all);
        let text = screen(&page, &all, 40);
        for said in [
            "Draft intent waits on you, so it won't start by itself",
            "Proposed pieces",
            "#2 Piece 2",
            "- it works",
            "they may start on their own",
            "a accept intent + pieces",
        ] {
            assert!(text.contains(said), "{said}: {text}");
        }
        assert!(!text.contains("there's more"), "{text}");
        let seen: Vec<SeenPiece> = all[1..].iter().map(SeenPiece::of).collect();
        let took = |pieces| {
            [Do::SettleIntent {
                id: 1,
                draft: Box::new(all[0].intent_draft.clone().unwrap()),
                accept: true,
                pieces,
            }]
        };
        assert_eq!(press(&mut page, &all, b"a"), took(Some(seen.clone())));

        // Short: refused until pgdn has shown the end, however fast it's pressed.
        let many = drafted(9);
        let mut page = on(&many);
        assert!(screen(&page, &many, 20).contains("there's more: pgdn goes on"));
        for key in [b"a", b"I"] {
            assert!(matches!(&press(&mut page, &many, key)[..], [Do::Say(_)]));
        }
        press(&mut page, &many, &b"\x1b[6~".repeat(20));
        assert!(
            screen(&page, &many, 20).contains("there's more"),
            "a page on"
        );
        for _ in 0..20 {
            press(&mut page, &many, b"\x1b[6~");
            screen(&page, &many, 20);
        }
        let text = screen(&page, &many, 20);
        assert!(
            text.contains("Piece 10") && !text.contains("there's more"),
            "{text}"
        );
        assert!(matches!(
            &press(&mut page, &many, b"a")[..],
            [Do::SettleIntent { pieces: Some(p), .. }] if p.len() == 9
        ));
        // Another piece turns up: it hasn't been read.
        let more = drafted(10);
        page.cursor = on(&more).cursor;
        screen(&page, &more, 20);
        assert!(matches!(&press(&mut page, &more, b"a")[..], [Do::Say(_)]));
    }

    #[test]
    fn a_daemon_from_before_it_says_so() {
        let old = "the daemon couldn't read `refine_item` (unknown variant); if this valk is newer";
        let said = too_old(anyhow::anyhow!(old)).to_string();
        assert!(said.contains("older Valkyrie that can't refine"), "{said}");
        let other = too_old(anyhow::anyhow!("#1 is dropped")).to_string();
        assert_eq!(other, "#1 is dropped");
    }
}
