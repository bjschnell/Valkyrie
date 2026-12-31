//! A change an agent proposes to an intent already agreed (backlog #746): the lines
//! it adds, rewords or drops, never the whole again. It waits as the item's draft,
//! whose parts are what the intent would read as and whose `edits` say what's new.

use crate::intent::{ASSUMED, DONE_WHEN, NOT_DOING, SEE, WHY, named_part, same_check};
use crate::{Intent, Item, ItemStatus, SessionId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum IntentPart {
    Why,
    See,
    DoneWhen,
    NotDoing,
    Assumed,
}

impl IntentPart {
    pub const ALL: [Self; 5] = [
        Self::Why,
        Self::See,
        Self::DoneWhen,
        Self::NotDoing,
        Self::Assumed,
    ];

    /// As every screen names it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Why => WHY,
            Self::See => SEE,
            Self::DoneWhen => DONE_WHEN,
            Self::NotDoing => NOT_DOING,
            Self::Assumed => ASSUMED,
        }
    }

    /// Whether it's one text, changed as a whole, and not a list of lines.
    pub fn prose(self) -> bool {
        matches!(self, Self::Why | Self::See)
    }
}

/// One line added (`was` empty), dropped (`now` empty) or reworded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct IntentEdit {
    pub part: IntentPart,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub was: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub now: String,
}

impl IntentEdit {
    /// `line` added: under the part it opens with (`Not doing: x`), else a check.
    pub fn add(line: &str) -> Self {
        let (part, now) = named_part(line).unwrap_or((IntentPart::DoneWhen, line.trim()));
        Self {
            part,
            was: String::new(),
            now: now.to_owned(),
        }
    }

    /// `was`, a line of `on` or the name of one of its texts, reworded to `now`, or
    /// dropped when that's empty. `Err` says it isn't there.
    pub fn reword(on: &Intent, was: &str, now: &str) -> Result<Self, String> {
        let (part, was) = on
            .find(was)
            .ok_or_else(|| format!("the intent has no line “{}”", was.trim()))?;
        Ok(Self {
            part,
            was,
            now: now.trim().to_owned(),
        })
    }

    pub fn sign(&self) -> char {
        match (self.was.is_empty(), self.now.is_empty()) {
            (true, _) => '+',
            (_, true) => '-',
            _ => '~',
        }
    }

    /// The line it's about: the new one, or the one dropped.
    pub fn line(&self) -> &str {
        match self.now.is_empty() {
            true => &self.was,
            false => &self.now,
        }
    }
}

/// What the user made of a change (backlog #746), kept on the item until the agent
/// that proposed it was told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct IntentAnswer {
    pub accepted: bool,
    /// The agent's session, on the daemon `boot`.
    pub session: SessionId,
    #[serde(default)]
    pub boot: u64,
}

/// `edits` as one list, a second one to the same line folded into the first, and
/// what's back as it was left out.
fn fold(edits: impl IntoIterator<Item = IntentEdit>) -> Vec<IntentEdit> {
    let mut out: Vec<IntentEdit> = Vec::new();
    for mut e in edits {
        let earlier = out
            .iter()
            .position(|o| o.part == e.part && !e.was.is_empty() && same_check(&o.now, &e.was));
        let at = match earlier {
            Some(at) => {
                e.was = out.remove(at).was;
                at
            }
            None => out.len(),
        };
        // A line dropped and then added again.
        let back = out.iter().position(|o| {
            o.part == e.part && o.now.is_empty() && e.was.is_empty() && same_check(&o.was, &e.now)
        });
        if let Some(back) = back.filter(|_| !e.now.is_empty()) {
            out.remove(back);
        } else if !(same_check(&e.was, &e.now)) {
            out.insert(at.min(out.len()), e);
        }
    }
    out
}

impl Intent {
    /// Whether it's a change to an agreed intent, and not one of its own.
    pub fn is_change(&self) -> bool {
        !self.edits.is_empty()
    }

    fn list(&self, part: IntentPart) -> &[String] {
        match part {
            IntentPart::DoneWhen => &self.done_when,
            IntentPart::NotDoing => &self.not_doing,
            IntentPart::Assumed => &self.assumed,
            IntentPart::Why | IntentPart::See => &[],
        }
    }

    /// The part `said` is a line of, and that line as it's written. A text goes by its
    /// part's name.
    fn find(&self, said: &str) -> Option<(IntentPart, String)> {
        let in_part = |part: IntentPart, said: &str| {
            let mut lines = self.list(part).iter();
            let line = lines.find(|l| same_check(l, said))?;
            Some((part, line.clone()))
        };
        if let Some(found) = IntentPart::ALL.iter().find_map(|p| in_part(*p, said)) {
            return Some(found);
        }
        let (part, rest) = named_part(said)?;
        let text = match part {
            IntentPart::Why => &self.why,
            IntentPart::See => &self.see,
            _ => return in_part(part, rest),
        };
        (!text.is_empty() && rest.is_empty()).then(|| (part, text.clone()))
    }

    /// Makes one edit, or says why it can't be: its line isn't there, or there's
    /// nothing new in it.
    fn edit(&mut self, e: &IntentEdit) -> Result<(), String> {
        let name = e.part.name();
        if e.was.is_empty() && e.now.is_empty() {
            return Err("say the line to change".into());
        }
        if same_check(&e.was, &e.now) {
            return Err(format!("“{}” is what it says already", e.now));
        }
        let text = match e.part {
            IntentPart::Why => Some(&mut self.why),
            IntentPart::See => Some(&mut self.see),
            _ => None,
        };
        if let Some(text) = text {
            if *text != e.was {
                return Err(match e.was.is_empty() {
                    true => format!("it has a “{name}” already: reword that"),
                    false => format!("its “{name}” reads otherwise now"),
                });
            }
            text.clone_from(&e.now);
            return Ok(());
        }
        let list = match e.part {
            IntentPart::DoneWhen => &mut self.done_when,
            IntentPart::NotDoing => &mut self.not_doing,
            _ => &mut self.assumed,
        };
        let at = |line: &str| list.iter().position(|l| same_check(l, line));
        if !e.now.is_empty() && at(&e.now).is_some() {
            return Err(format!("“{}” is under {name} already", e.now));
        }
        match (e.was.is_empty(), at(&e.was)) {
            (true, _) => list.push(e.now.clone()),
            (false, None) => return Err(format!("no line “{}” under {name}", e.was)),
            (false, Some(i)) if e.now.is_empty() => {
                list.remove(i);
            }
            (false, Some(i)) => list[i].clone_from(&e.now),
        }
        Ok(())
    }

    /// `self`, agreed, with `edits` made on top of those that wait in `draft`: the
    /// change as it's then proposed. `None` once nothing is left of it. `Err` says
    /// what's wrong with `edits`.
    pub fn changed(
        &self,
        draft: Option<&Intent>,
        edits: &[IntentEdit],
    ) -> Result<Option<Intent>, String> {
        if edits.is_empty() {
            return Err("say what to add, reword or drop".into());
        }
        let mut result = draft.unwrap_or(self).clone();
        for e in edits {
            result.edit(e)?;
        }
        let waited = draft.map(|d| d.edits.as_slice()).unwrap_or_default();
        Ok(self.with(&fold(waited.iter().chain(edits).cloned())))
    }

    /// `self` with those of `edits` that still fit it; `None` when none does.
    pub fn with(&self, edits: &[IntentEdit]) -> Option<Intent> {
        let mut out = self.clone();
        let mut made = edits.to_vec();
        made.retain(|e| out.edit(e).is_ok());
        out.edits = made;
        out.is_change().then_some(out)
    }

    /// Its edits by part, in the order the parts are read.
    pub fn edits_by_part(&self) -> Vec<(IntentPart, Vec<&IntentEdit>)> {
        let of = |p: IntentPart| self.edits.iter().filter(move |e| e.part == p);
        IntentPart::ALL
            .into_iter()
            .map(|p| (p, of(p).collect::<Vec<_>>()))
            .filter(|(_, edits)| !edits.is_empty())
            .collect()
    }

    /// How many checks a change leaves as they are, in words; empty for none. The
    /// web app says the same (`web/src/lib/intent.ts`).
    pub fn checks_kept(&self) -> String {
        let new = |line: &String| {
            let mut edits = self.edits.iter();
            edits.any(|e| e.part == IntentPart::DoneWhen && same_check(&e.now, line))
        };
        match self.done_when.iter().filter(|l| !new(l)).count() {
            0 => String::new(),
            1 => "1 other check stays as it is".into(),
            n => format!("{n} other checks stay as they are"),
        }
    }

    /// A change as text: a line each, `+` added, `-` dropped, `~` reworded.
    pub fn change_text(&self) -> String {
        let mut out = String::new();
        for (part, edits) in self.edits_by_part() {
            out.push_str(&format!("{}:\n", part.name()));
            for e in edits {
                out.push_str(&format!("{} {}\n", e.sign(), e.line()));
                if e.sign() == '~' {
                    out.push_str(&format!("  was: {}\n", e.was));
                }
            }
            let kept = self.checks_kept();
            if part == IntentPart::DoneWhen && !kept.is_empty() {
                out.push_str(&format!("({kept})\n"));
            }
        }
        out
    }
}

impl Item {
    /// What's agreed for it, which a change is made to: the accepted intent with the
    /// checks that hold, else the "Done when:" list in its words as one. `None` with
    /// neither, or while the user hasn't accepted the item itself.
    pub fn agreed(&self) -> Option<Intent> {
        if self.status == ItemStatus::Proposed || self.unaccepted {
            return None;
        }
        let done_when = self.checks();
        match &self.intent {
            Some(i) => Some(Intent {
                done_when,
                ..i.clone()
            }),
            None => (!done_when.is_empty()).then(|| Intent {
                done_when,
                by: self.by.clone(),
                at: self.created,
                ..Intent::default()
            }),
        }
    }

    /// The change to its intent that waits on the user.
    pub fn intent_change(&self) -> Option<&Intent> {
        self.intent_draft.as_ref().filter(|d| d.is_change())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agreed() -> Intent {
        Intent {
            why: "slow".into(),
            done_when: vec![
                "it opens fast".into(),
                "it prints".into(),
                "it saves".into(),
            ],
            not_doing: vec!["sync".into()],
            ..Default::default()
        }
    }

    fn reword(on: &Intent, was: &str, now: &str) -> IntentEdit {
        IntentEdit::reword(on, was, now).unwrap()
    }

    #[test]
    fn a_change_is_the_lines_it_adds_rewords_and_drops() {
        let a = agreed();
        let edits = [
            IntentEdit::add("it exports CSV"),
            IntentEdit::add("Not doing: Excel"),
            reword(&a, "It opens  fast", "it opens in 1s"),
            reword(&a, "it prints", ""),
            reword(&a, "why", "too slow to use"),
        ];
        let c = a.changed(None, &edits).unwrap().unwrap();
        assert_eq!(
            c.done_when,
            ["it opens in 1s", "it saves", "it exports CSV"]
        );
        assert_eq!(c.not_doing, ["sync", "Excel"]);
        assert_eq!(
            c.change_text(),
            "Why:\n~ too slow to use\n  was: slow\nDone when:\n+ it exports CSV\n~ it opens in 1s\n  was: it opens fast\n- it prints\n(1 other check stays as it is)\nNot doing:\n+ Excel\n"
        );
    }

    #[test]
    fn a_change_that_changes_nothing_or_names_no_line_is_refused() {
        let a = agreed();
        for (edit, says) in [
            (IntentEdit::add("IT saves"), "already"),
            (IntentEdit::add(" "), "say the line"),
            (IntentEdit::add("Why: other"), "reword that"),
            (reword(&a, "it saves", "It  saves"), "already"),
            (reword(&a, "it saves", "it prints"), "already"),
        ] {
            let err = a.changed(None, &[edit]).unwrap_err();
            assert!(err.contains(says), "{err}");
        }
        assert!(IntentEdit::reword(&a, "it flies", "x").is_err());
        assert!(a.changed(None, &[]).is_err());
    }

    #[test]
    fn a_second_change_joins_the_first() {
        let a = agreed();
        let first = a.changed(None, &[IntentEdit::add("it exports")]);
        let first = first.unwrap().unwrap();
        let more = [
            reword(&first, "it exports", "it exports CSV"),
            reword(&first, "it prints", ""),
        ];
        let both = a.changed(Some(&first), &more).unwrap().unwrap();
        assert_eq!(
            both.done_when,
            ["it opens fast", "it saves", "it exports CSV"]
        );
        assert_eq!(both.edits.len(), 2);
        assert_eq!((both.edits[0].sign(), both.edits[1].sign()), ('+', '-'));
        // Taken back, line by line, until there's nothing to ask.
        let back = [
            reword(&both, "it exports CSV", ""),
            IntentEdit::add("it prints"),
        ];
        assert_eq!(a.changed(Some(&both), &back).unwrap(), None);
    }

    #[test]
    fn it_follows_the_agreed_intent_when_you_edit_that() {
        let a = agreed();
        let edits = [
            IntentEdit::add("it exports"),
            reword(&a, "it opens fast", "it opens in 1s"),
            reword(&a, "why", "other"),
        ];
        let c = a.changed(None, &edits).unwrap().unwrap();
        let mine = Intent {
            why: "mine".into(),
            done_when: vec!["it opens at once".into(), "it saves".into()],
            ..Default::default()
        };
        let now = mine.with(&c.edits).unwrap();
        assert_eq!(now.why, "mine");
        assert_eq!(
            now.done_when,
            ["it opens at once", "it saves", "it exports"]
        );
        assert_eq!(now.edits, [IntentEdit::add("it exports")]);
        assert_eq!(now.with(&now.edits), None, "it's all there already");
    }

    #[test]
    fn an_items_own_done_when_list_is_agreed_once_the_item_is() {
        let mut i: Item = serde_json::from_value(serde_json::json!({
            "id": 1, "title": "t", "body": "Done when:\n- it saves", "created": 1,
            "updated": 1, "by": "human",
        }))
        .unwrap();
        assert_eq!(i.agreed().unwrap().done_when, ["it saves"]);
        i.intent = Some(Intent {
            why: "w".into(),
            ..Default::default()
        });
        let both = i.agreed().unwrap();
        assert_eq!((both.why.as_str(), both.done_when.len()), ("w", 1));
        i.status = ItemStatus::Proposed;
        assert_eq!(i.agreed(), None, "an agent's words");
        (i.status, i.intent, i.body) = (ItemStatus::Open, None, "words".into());
        assert_eq!(i.agreed(), None);
    }
}
