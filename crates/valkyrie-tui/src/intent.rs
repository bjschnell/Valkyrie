//! An item's intent from the backlog page (backlog #731): `I` writes it in your
//! editor, and an agent's draft is accepted (`a`) or thrown away (`D`, twice).

use crate::backlog::Do;
use crate::refine::Shown;
use crate::theme::Theme;
use crate::{App, Edited};
use anyhow::Result;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Stylize;
use ratatui::text::Line;
use ratatui::widgets::{Clear, Paragraph, Widget, Wrap};
use std::path::PathBuf;
use valkyrie_proto::intent::{ASSUMED, DONE_WHEN, NOT_DOING, SEE, WHY};
use valkyrie_proto::{Intent, Item, ItemChange, ItemStatus, SeenPiece};

/// What `a` accepts on `item`: one thing at a time, the item, then its draft intent,
/// then its mockup (#734), so no yes covers another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Accepts {
    Item,
    Intent,
    Mockup,
}

impl Accepts {
    pub(crate) fn of(item: &Item) -> Option<Self> {
        if item.status == ItemStatus::Proposed {
            Some(Self::Item)
        } else if item.status == ItemStatus::Open && item.intent_draft.is_some() {
            Some(Self::Intent)
        } else if item.status == ItemStatus::Open && item.mockup_waiting().is_some() {
            Some(Self::Mockup)
        } else {
            None
        }
    }
}

/// What a key does to `item`'s draft. `shown`: its text is on screen, or the key that
/// puts it there; nothing accepts or discards it unread. `armed`: `D` was pressed on it just now. `pieces`:
/// those drawn under it, settled with it (backlog #732).
pub(crate) fn settle(
    item: &Item,
    accept: bool,
    shown: Result<(), &'static str>,
    armed: bool,
    pieces: Option<&Shown>,
) -> Do {
    let Some(draft) = &item.intent_draft else {
        return Do::Say(format!("#{} has no draft intent", item.number));
    };
    if let Err(key) = shown {
        return Do::Say(format!("read it first: {key}"));
    }
    let pieces = match its(item, pieces) {
        Ok(pieces) => pieces,
        Err(why) => return why,
    };
    if !accept && !armed {
        return Do::Say(format!(
            "D again throws away {}'s draft intent for #{}",
            draft.by, item.number
        ));
    }
    Do::SettleIntent {
        id: item.id,
        draft: Box::new(draft.clone()),
        accept,
        pieces,
    }
}

/// `item`'s proposed pieces as they were drawn, to settle with its draft; `Err` while
/// some of them haven't been on screen.
pub(crate) fn its(item: &Item, shown: Option<&Shown>) -> Result<Option<Vec<SeenPiece>>, Do> {
    let Some(shown) = shown.filter(|s| s.id == item.id && item.intent_draft.is_some()) else {
        return Ok(None);
    };
    if !shown.pieces.is_empty() && !shown.whole {
        return Err(Do::Say(
            "read its pieces first: pgdn goes on to the end".into(),
        ));
    }
    Ok(Some(shown.pieces.clone()))
}

/// The footer's keys for an `item` with a draft: five, the primary first. `first` is
/// what `↩` does to it.
pub(crate) fn keys(
    item: &Item,
    first: &'static str,
    pieces: usize,
) -> Option<[(&'static str, &'static str); 5]> {
    item.intent_draft.as_ref()?;
    let edit = (" I ", "edit intent ");
    let discard = (" D ", "discard intent ");
    Some(match Accepts::of(item)? {
        Accepts::Item => [
            (" a ", "accept item "),
            edit,
            discard,
            (" e ", "edit "),
            (" d ", "drop item "),
        ],
        Accepts::Intent => [
            (" ↩ ", first),
            (
                " a ",
                match pieces {
                    0 => "accept intent ",
                    1 => "accept intent + piece ",
                    _ => "accept intent + pieces ",
                },
            ),
            edit,
            discard,
            match item.refining {
                Some(_) => (" H ", crate::refine::word(item)),
                None => (" e ", "edit "),
            },
        ],
        Accepts::Mockup => return None,
    })
}

/// What the detail says under your words: an agent's draft, then the intent you
/// accepted. Nothing for an item without either.
pub(crate) fn lines(item: &Item, now: u64, t: &Theme) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    if let Some(draft) = item.intent_draft.as_ref().filter(|_| !item.closed()) {
        let ago = crate::age(draft.at * 1000, now);
        let mut how = match Accepts::of(item) {
            Some(Accepts::Item) => " accept the item first (a), then this".to_owned(),
            _ => " a accepts it".to_owned(),
        };
        if item.intent.is_some() {
            how.push_str(" in place of the one below");
        }
        out.push(Line::default());
        out.push(Line::from(vec![
            " Draft intent".fg(t.accent).bold(),
            format!(
                " by {} · {ago} · agents don't see it until you accept it",
                draft.by
            )
            .fg(t.muted),
        ]));
        out.push(Line::from(
            format!("{how} · I edits it · D discards it").fg(t.muted),
        ));
        parts(draft, t, &mut out);
    }
    if let Some(accepted) = &item.intent {
        let by = match accepted.by.as_str() {
            "human" => " by you".to_owned(),
            by => format!(" by {by}, accepted by you"),
        };
        // With a draft too, `I` opens the draft.
        let edits = if item.closed() || item.intent_draft.is_some() {
            ""
        } else {
            " · I edits it"
        };
        out.push(Line::default());
        out.push(Line::from(vec![
            " Intent".fg(t.muted).bold(),
            format!("{by}{edits}").fg(t.muted),
        ]));
        parts(accepted, t, &mut out);
    }
    out
}

fn parts(intent: &Intent, t: &Theme, out: &mut Vec<Line<'static>>) {
    let bullets = |l: &[String]| l.iter().map(|x| format!("- {x}")).collect::<Vec<_>>();
    let words = |s: &str| s.lines().map(str::to_owned).collect::<Vec<_>>();
    for (name, said) in [
        (WHY, words(&intent.why)),
        (SEE, words(&intent.see)),
        (DONE_WHEN, bullets(&intent.done_when)),
        (NOT_DOING, bullets(&intent.not_doing)),
        (ASSUMED, bullets(&intent.assumed)),
    ] {
        if said.is_empty() {
            continue;
        }
        out.push(Line::from(format!(" {name}").fg(t.muted)));
        out.extend(
            said.into_iter()
                .map(|l| Line::from(format!("   {l}").fg(t.fg))),
        );
    }
}

/// What to say at the foot of `pane` when `text`, the detail before its notes, runs
/// past it: `steps`, its last lines, are `item`'s steps, and its intent ends before
/// `intent_end`. `I` opens the intent alone, so steps out of sight name what has both.
pub(crate) fn cut_off(
    item: &Item,
    text: &[Line<'static>],
    intent_end: usize,
    steps: usize,
    pane: Rect,
) -> Option<String> {
    let intent = item.intent.is_some() || item.intent_draft.is_some();
    if steps > 0 && runs_past(text, pane) {
        Some(format!("valk todo show {} has all of it", item.number))
    } else if intent && runs_past(&text[..intent_end], pane) {
        Some("I opens all of it".into())
    } else {
        None
    }
}

/// Whether `text` runs past the foot of `pane`, which is padded a column a side.
fn runs_past(text: &[Line<'static>], pane: Rect) -> bool {
    if pane.width <= 2 {
        return false;
    }
    runs_past_from(text, pane.width - 2, pane.height)
}

/// Whether anything of `text`, wrapped to `width`, is drawn from row `from` on.
pub(crate) fn runs_past_from(text: &[Line<'static>], width: u16, from: u16) -> bool {
    if width == 0 {
        return false;
    }
    // Two rows under it: one could be the gap between two blocks.
    let under = Rect::new(0, 0, width, 2);
    let mut drawn = Buffer::empty(under);
    Paragraph::new(text.to_vec())
        .wrap(Wrap { trim: false })
        .scroll((from, 0))
        .render(under, &mut drawn);
    drawn.content().iter().any(|c| c.symbol() != " ")
}

/// Says on the last row of `pane` that the item goes on, and `what` shows the rest.
pub(crate) fn draw_more(frame: &mut Frame, pane: Rect, what: &str, t: &Theme) {
    let row = Rect {
        y: pane.bottom().saturating_sub(1),
        height: pane.height.min(1),
        ..pane
    };
    frame.render_widget(Clear, row);
    frame.render_widget(
        Line::from(format!("  … there's more: {what}").fg(t.accent)),
        row,
    );
}

impl App {
    /// Opens item `id`'s draft, else its intent, else a blank one, in your editor.
    /// `pieces`, those drawn under a draft, are accepted as it's saved.
    pub(crate) async fn edit_intent(&mut self, id: u32, pieces: Option<Vec<SeenPiece>>) {
        let Some(item) = self.items.iter().find(|i| i.id == id) else {
            return self.say("that item is gone".into());
        };
        let draft = item.intent_draft.clone();
        let from = draft.clone().or_else(|| item.intent.clone());
        let title = format!("#{} intent", item.number);
        let what = Edited::Intent {
            id,
            number: item.number,
            draft: draft.map(Box::new),
            pieces,
        };
        self.start_edit(what, from.unwrap_or_default().form(), title)
            .await;
    }

    /// Saves what you wrote as item `id`'s intent. Your file goes only once it's
    /// saved, so a refusal never loses it.
    pub(crate) async fn save_intent(
        &mut self,
        id: u32,
        number: u32,
        draft: Option<Box<Intent>>,
        pieces: Option<Vec<SeenPiece>>,
        text: String,
        path: PathBuf,
    ) {
        let intent = match Intent::parse(&text) {
            Ok(i) => Box::new(i),
            Err(why) => {
                return self.say(format!("not saved, yours is in {}: {why}", path.display()));
            }
        };
        let its = with_pieces(pieces.as_ref().map_or(0, Vec::len));
        let said = match (intent.is_empty(), draft.is_some()) {
            (true, true) => format!("draft intent{its} thrown away"),
            (true, false) => "intent cleared".into(),
            (false, _) if its.is_empty() => "intent saved".into(),
            (false, _) => format!("intent saved{its} accepted"),
        };
        match self
            .client
            .change_item(
                id,
                ItemChange::Intent {
                    intent,
                    draft,
                    pieces,
                },
            )
            .await
        {
            Ok((item, _)) => {
                let _ = std::fs::remove_file(&path);
                self.show_item(item);
                self.say(format!("#{number} {said}"));
            }
            Err(e) => self.say(format!("not saved, yours is in {}: {e:#}", path.display())),
        }
    }

    /// Accepts or throws away the draft that was on screen; the daemon refuses if it
    /// changed since, and the push shows the new one.
    pub(crate) async fn settle_intent(
        &mut self,
        id: u32,
        draft: Box<Intent>,
        accept: bool,
        pieces: Option<Vec<SeenPiece>>,
    ) -> Result<()> {
        let its = with_pieces(pieces.as_ref().map_or(0, Vec::len));
        let change = match accept {
            true => ItemChange::AcceptIntent { draft, pieces },
            false => ItemChange::DiscardIntent { draft, pieces },
        };
        let (item, _) = self.client.change_item(id, change).await?;
        let did = if accept {
            "accepted: it goes into the brief"
        } else {
            "thrown away"
        };
        self.say(format!("#{} draft intent{its} {did}", item.number));
        self.show_item(item);
        Ok(())
    }

    /// Shows `item` as the daemon answered, not at the next push.
    pub(crate) fn show_item(&mut self, item: Item) {
        if let Some(i) = self.items.iter_mut().find(|i| i.id == item.id) {
            *i = item;
        }
    }
}

/// " and its 2 pieces", or nothing without any.
fn with_pieces(n: usize) -> String {
    match n {
        0 => String::new(),
        1 => " and its piece".into(),
        n => format!(" and its {n} pieces"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(status: &str, draft: bool) -> Item {
        let mut i: Item = serde_json::from_value(serde_json::json!({
            "id": 9, "number": 2, "title": "t", "status": status, "created": 1, "updated": 1,
        }))
        .unwrap();
        i.intent_draft = draft.then(|| Intent {
            why: "w".into(),
            by: "claude".into(),
            ..Default::default()
        });
        i
    }

    #[test]
    fn a_accepts_the_item_first_and_only_then_its_draft() {
        assert_eq!(Accepts::of(&item("proposed", true)), Some(Accepts::Item));
        assert_eq!(Accepts::of(&item("open", true)), Some(Accepts::Intent));
        assert_eq!(Accepts::of(&item("open", false)), None);
        assert_eq!(Accepts::of(&item("shipped", true)), None);
    }

    #[test]
    fn a_draft_is_settled_only_once_its_read_and_thrown_away_on_the_second_press() {
        let i = item("open", true);
        let done = |accept| Do::SettleIntent {
            id: 9,
            draft: Box::new(i.intent_draft.clone().unwrap()),
            accept,
            pieces: None,
        };
        let said = |d: Do| matches!(d, Do::Say(_));
        assert_eq!(settle(&i, true, Ok(()), false, None), done(true));
        let unread = settle(&i, true, Err("↩ shows it"), false, None);
        assert_eq!(unread, Do::Say("read it first: ↩ shows it".into()));
        assert!(
            said(settle(&i, false, Ok(()), false, None)),
            "the first D asks"
        );
        assert_eq!(settle(&i, false, Ok(()), true, None), done(false));
        assert!(said(settle(
            &item("open", false),
            false,
            Ok(()),
            true,
            None
        )));
    }
}
