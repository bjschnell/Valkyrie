//! "Is this what you meant?" (backlog #747), on a shipped item in the backlog page:
//! `a` yes, `C` no and how, `D` not saying. The web card does the same
//! (web/src/components/Meant.tsx).

use crate::App;
use crate::backlog::{Do, Typing};
use crate::edit::LineEdit;
use crate::theme::Theme;
use ratatui::style::Stylize;
use ratatui::text::Line;
use valkyrie_proto::{Item, ItemChange, MeantAnswer};

/// What `a` or `D` says to the question on `item`; `None` for another key, or when
/// nothing is asked.
pub(crate) fn press(item: &Item, key: &[u8]) -> Option<Do> {
    item.meant_open()?;
    let answer = match key {
        b"a" => MeantAnswer::Yes,
        b"D" => MeantAnswer::Dismissed,
        _ => return None,
    };
    Some(Do::Meant {
        id: item.id,
        answer,
        words: String::new(),
    })
}

/// `C`: what's different, to write.
pub(crate) fn no(item: &Item) -> Option<Typing> {
    item.meant_open()?;
    Some(Typing::Meant {
        id: item.id,
        number: item.number,
        text: LineEdit::default(),
    })
}

/// The keys while it's asked.
pub(crate) fn keys(item: &Item) -> Option<Vec<(&'static str, &'static str)>> {
    item.meant_open()?;
    Some(vec![
        ("a", "yes, it's what I meant"),
        ("C", "no, say what"),
        ("D", "dismiss"),
    ])
}

/// The question or your answer, over the intent it's about, and what an item a no
/// filed is about: a blank line first, or nothing. `writes`: the no is being written.
pub(crate) fn lines(
    item: &Item,
    all: &[Item],
    writes: bool,
    now: u64,
    t: &Theme,
) -> Vec<Line<'static>> {
    let named = |id: Option<u32>| all.iter().find(|i| Some(i.id) == id);
    let mut out = Vec::new();
    if let Some(of) = item.not_meant {
        let of = named(Some(of)).map_or("an item since deleted".into(), |i| {
            format!("#{} {}", i.number, i.title)
        });
        out.push(Line::from(
            format!(" You said this of {of}: it wasn't what you meant").fg(t.muted),
        ));
    }
    if let Some(at) = item.meant_open() {
        out.push(Line::from(vec![
            " Is this what you meant?".fg(t.accent).bold(),
            format!(" merged {}", crate::age(at * 1000, now)).fg(t.muted),
        ]));
        let how: &[String] = &match writes {
            true => vec![format!(
                " This becomes a new item linked to #{}.",
                item.number
            )],
            false => vec![
                " a yes · C no, say what · D dismiss".into(),
                " Leave it until you've tried it.".into(),
            ],
        };
        out.extend(how.iter().map(|l| Line::from(l.clone().fg(t.muted))));
    } else if let Some(m) = &item.meant {
        let said = match m.answer {
            Some(MeantAnswer::Yes) => Some(" You said this is what you meant".to_owned()),
            Some(MeantAnswer::No) => {
                let filed = named(m.item)
                    .map(|i| format!(" · filed as #{} {}", i.number, i.title))
                    .unwrap_or_default();
                Some(format!(" You said this isn't what you meant{filed}"))
            }
            Some(MeantAnswer::Dismissed) | None => None,
        };
        out.extend(said.map(|s| Line::from(s.fg(t.muted))));
    }
    if !out.is_empty() {
        out.insert(0, Line::default());
    }
    out
}

impl App {
    /// Sends your answer. Refused, what you wrote is back to send again.
    pub(crate) async fn answer_meant(&mut self, id: u32, answer: MeantAnswer, words: String) {
        let change = ItemChange::Meant {
            answer,
            words: words.clone(),
        };
        match self.client.change_item(id, change).await {
            Ok((item, note)) => {
                let n = item.number;
                self.say(match (answer, note) {
                    (_, Some(filed)) => filed,
                    (MeantAnswer::Yes, _) => format!("#{n} is what you meant"),
                    (MeantAnswer::No, _) => format!("#{n} isn't what you meant"),
                    (MeantAnswer::Dismissed, _) => format!("#{n} isn't asked about again"),
                });
                self.show_item(item);
            }
            Err(e) => {
                self.say(format!("{e:#}"));
                let number = self.item_no(id);
                if let (Some(page), false) = (&mut self.backlog, words.is_empty()) {
                    let text = LineEdit::new(words);
                    page.typing = Some(Typing::Meant { id, number, text });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backlog::{Page, rows};

    fn asked() -> Item {
        serde_json::from_value(serde_json::json!({
            "id": 1, "number": 8, "title": "Spending", "status": "shipped",
            "created": 1, "updated": 2, "intent": {"why": "see where the money goes"},
            "meant": {"asked": 2},
        }))
        .unwrap()
    }

    fn press(page: &mut Page, item: &Item, keys: &str) -> Vec<Do> {
        let rows = rows(std::slice::from_ref(item), &[], 7);
        page.keys(keys.as_bytes(), &rows, &[], 7)
    }

    fn screen(page: &Page, all: &[Item]) -> String {
        let t = crate::theme::DRACULA;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(96, 30)).unwrap();
        let shown = rows(&all[..1], &[], 7);
        terminal
            .draw(|f| page.draw(f, &shown, all, &[], 7, 60_000, &t))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = |r: &[ratatui::buffer::Cell]| r.iter().map(|c| c.symbol()).collect::<String>();
        let keys = crate::keysheet::said();
        let lines: Vec<String> = buffer.content().chunks(96).map(row).chain([keys]).collect();
        lines.join("\n")
    }

    fn says(answer: MeantAnswer, words: &str) -> Do {
        Do::Meant {
            id: 1,
            answer,
            words: words.into(),
        }
    }

    #[test]
    fn a_shipped_item_asks_over_its_intent_and_takes_an_answer() {
        let item = asked();
        let mut page = Page::default();
        page.reading = true;
        let text = screen(&page, std::slice::from_ref(&item));
        let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("no {s:?} in {text}"));
        assert!(at("Is this what you meant?") < at("see where the money goes"));
        assert!(text.contains("C no, say what"), "{text}");
        assert_eq!(press(&mut page, &item, "a"), [says(MeantAnswer::Yes, "")]);
        assert_eq!(
            press(&mut page, &item, "D"),
            [says(MeantAnswer::Dismissed, "")]
        );

        // A no is written first, and says nothing empty.
        assert_eq!(press(&mut page, &item, "C"), []);
        assert!(matches!(&press(&mut page, &item, "\r")[..], [Do::Say(_)]));
        press(&mut page, &item, "the total is off");
        let text = screen(&page, std::slice::from_ref(&item));
        assert!(text.contains("What's different on #8"), "{text}");
        assert!(text.contains("becomes a new item"), "{text}");
        assert_eq!(
            press(&mut page, &item, "\r"),
            [says(MeantAnswer::No, "the total is off")]
        );
        assert!(page.typing.is_none());
    }

    #[test]
    fn once_answered_it_says_so_and_asks_no_more() {
        let mut item = asked();
        let mut filed = asked();
        (filed.id, filed.number, filed.title) = (2, 15, "The total is off".into());
        (filed.meant, filed.not_meant) = (None, Some(1));
        let meant = item.meant.as_mut().unwrap();
        (meant.answer, meant.item) = (Some(MeantAnswer::No), Some(2));
        let mut page = Page::default();
        page.reading = true;
        let text = screen(&page, &[item.clone(), filed.clone()]);
        assert!(text.contains("filed as #15 The total is off"), "{text}");
        assert!(!text.contains("Is this what you meant?"), "{text}");
        assert!(!press(&mut page, &item, "a").contains(&says(MeantAnswer::Yes, "")));
        let text = screen(&page, &[filed, item]);
        assert!(
            text.contains("You said this of #8 Spending: it wasn't"),
            "{text}"
        );
    }
}
