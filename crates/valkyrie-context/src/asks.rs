//! What agents ask the user to accept (backlog #745), and what became of it: kept in
//! one file, so an ask outlives a restart and an answer waits until its agent hears
//! it. An ask holds no text: what it's about is read when it's shown, and `mark`
//! tells one reading from another.

use crate::backlog::one_line;
use crate::moves::Running;
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use valkyrie_proto::{Ask, AskOf, Door, Item, ItemStatus, Move, MoveKind, SeenPiece, SessionId};

/// Most one session has waiting: past it the user is asked to approve in bulk, unread.
const MAX_WAITING: usize = 5;
/// Longest comment with an answer, in characters.
const MAX_COMMENT: usize = 1000;
/// An answer nobody was there to hear is let go of after this many seconds.
const UNHEARD: u64 = 14 * 24 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Accepted,
    NotYet,
    /// It ended some other way: dropped, discarded, taken back.
    Gone,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub outcome: Outcome,
    #[serde(default)]
    pub comment: String,
    /// What was on screen.
    #[serde(default)]
    pub mark: String,
    pub at: u64,
    #[serde(default)]
    pub heard: bool,
}

/// Who asks: its session, and its agent's conversation, which outlives that.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asker {
    pub by: String,
    pub boot: u64,
    pub session: SessionId,
    #[serde(default)]
    pub conversation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub of: AskOf,
    #[serde(flatten)]
    pub asker: Asker,
    pub at: u64,
    #[serde(default)]
    pub answer: Option<Answer>,
}

impl Kept {
    pub fn waits(&self) -> bool {
        self.answer.is_none()
    }

    /// Answered, and its agent wasn't told.
    pub fn unheard(&self) -> Option<&Answer> {
        self.answer.as_ref().filter(|a| !a.heard)
    }

    /// Whether the user said not yet to just this text.
    fn put_off(&self, mark: &str) -> bool {
        let not_yet = |a: &&Answer| a.outcome == Outcome::NotYet && a.mark == mark;
        self.answer.as_ref().filter(not_yet).is_some()
    }
}

/// Every ask, by what it's about.
#[derive(Debug, Default)]
pub struct Asks {
    path: PathBuf,
    kept: Vec<Kept>,
    /// Being answered now: that settles them, not what the answer changes on the way.
    answering: HashSet<AskOf>,
}

impl Asks {
    /// Those in `path`, and why they couldn't be read where they couldn't.
    pub fn load(path: PathBuf) -> (Self, Option<anyhow::Error>) {
        let read = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(anyhow::Error::from),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e.into()),
        };
        let (kept, why) = match read {
            Ok(kept) => (kept, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        let asks = Self {
            path,
            kept,
            answering: HashSet::new(),
        };
        (asks, why)
    }

    pub fn all(&self) -> &[Kept] {
        &self.kept
    }

    pub fn get(&self, of: AskOf) -> Option<&Kept> {
        self.kept.iter().find(|k| k.of == of)
    }

    fn save(&self) -> Result<()> {
        crate::write_atomic(
            &self.path,
            &format!("{}\n", serde_json::to_string(&self.kept)?),
        )
    }

    /// Keeps `asker`'s ask, in place of an earlier one for the same thing. Where the
    /// agent only ran into it (`again` false), the user's "not yet" to the same text
    /// stands, and this says false.
    pub fn ask(
        &mut self,
        of: AskOf,
        asker: Asker,
        mark: &str,
        again: bool,
        now: u64,
    ) -> Result<bool> {
        if let Some(k) = self.get(of) {
            if !again && k.put_off(mark) {
                return Ok(false);
            }
            if k.waits() && k.asker == asker {
                return Ok(true);
            }
        }
        let own = |k: &&Kept| k.waits() && k.asker == asker && k.of != of;
        if self.kept.iter().filter(own).count() >= MAX_WAITING {
            bail!(
                "{MAX_WAITING} of your asks wait on the user already: let them answer those first"
            );
        }
        self.kept.retain(|k| k.of != of);
        self.kept.push(Kept {
            of,
            asker,
            at: now,
            answer: None,
        });
        self.save()?;
        Ok(true)
    }

    /// Holds `settle` off `of` while the user's answer to it is carried out.
    pub fn begin(&mut self, of: AskOf) {
        self.answering.insert(of);
    }

    pub fn end(&mut self, of: AskOf) {
        self.answering.remove(&of);
    }

    /// Records the user's answer. `asker`: who to tell, where nobody asked outright.
    /// `tell`: false where its agent hears of it some other way.
    #[allow(clippy::too_many_arguments)]
    pub fn answer(
        &mut self,
        of: AskOf,
        asker: Option<Asker>,
        outcome: Outcome,
        mark: &str,
        comment: &str,
        tell: bool,
        now: u64,
    ) -> Result<()> {
        let had = self.kept.iter().position(|k| k.of == of);
        let had = had.map(|i| self.kept.remove(i));
        let asker = had.map(|k| k.asker).or(asker);
        let comment = clean(comment);
        self.kept.push(Kept {
            of,
            // Nobody to tell: kept so that "not yet" holds.
            asker: asker.clone().unwrap_or_default(),
            at: now,
            answer: Some(Answer {
                outcome,
                comment,
                mark: mark.to_owned(),
                at: now,
                heard: !tell || asker.is_none(),
            }),
        });
        self.save()
    }

    pub fn heard(&mut self, of: AskOf) -> Result<()> {
        if let Some(k) = self.kept.iter_mut().find(|k| k.of == of)
            && let Some(a) = &mut k.answer
        {
            a.heard = true;
            self.save()?;
        }
        Ok(())
    }

    /// Follows what became of each thing asked about, by whatever way: `stands` says
    /// whether it still waits, else how it ended. An ask on it ends with it; an answer
    /// everyone heard is dropped. Whether anything changed.
    pub fn settle(&mut self, now: u64, stands: impl Fn(&Kept) -> Option<Outcome>) -> Result<bool> {
        let before = self.kept.clone();
        let mut kept = Vec::with_capacity(before.len());
        for mut k in std::mem::take(&mut self.kept) {
            if self.answering.contains(&k.of) {
                kept.push(k);
                continue;
            }
            let ended = stands(&k);
            if k.waits()
                && let Some(outcome) = ended
            {
                k.answer = Some(Answer {
                    outcome,
                    comment: String::new(),
                    mark: String::new(),
                    at: now,
                    heard: false,
                });
            }
            let keep = match &k.answer {
                None => true,
                // "Not yet" is what hides it, for as long as it waits.
                Some(a) if a.heard => a.outcome == Outcome::NotYet && ended.is_none(),
                Some(a) => now.saturating_sub(a.at) < UNHEARD,
            };
            if keep {
                kept.push(k);
            }
        }
        self.kept = kept;
        let changed = self.kept != before;
        if changed {
            self.save()?;
        }
        Ok(changed)
    }
}

fn clean(comment: &str) -> String {
    let text = crate::shown(comment, true);
    text.trim().chars().take(MAX_COMMENT).collect()
}

fn mark(of: &impl Serialize) -> String {
    crate::docs::hash(&serde_json::to_string(of).unwrap_or_default())
}

/// `Ask::mark` for a proposed item: what the user reads before accepting it.
pub fn item_mark(i: &Item) -> String {
    mark(&(
        &i.title,
        &i.body,
        i.kind,
        i.priority,
        &i.project,
        i.parent,
        &i.attachments,
    ))
}

/// `Ask::mark` for the draft intent on `item`, with the pieces it brings.
pub fn intent_mark(item: &Item, items: &[Item]) -> String {
    let pieces: Vec<SeenPiece> = item
        .draft_pieces(items)
        .into_iter()
        .map(SeenPiece::of)
        .collect();
    mark(&(&item.intent_draft, pieces))
}

/// What to ask about for item `id`: itself while it's proposed, else its draft. A
/// piece that came with a draft is accepted with that.
pub fn on_item(id: u32, items: &[Item]) -> Result<AskOf> {
    let Some(item) = items.iter().find(|i| i.id == id) else {
        bail!("no such item");
    };
    if let Some(up) = item.comes_with(items) {
        if up.intent_draft.is_some() {
            return Ok(AskOf::Intent { id: up.id });
        }
        bail!(
            "#{} is accepted with #{}'s intent, which isn't drafted yet",
            item.number,
            up.number
        );
    }
    match item.status {
        ItemStatus::Proposed => Ok(AskOf::Item { id }),
        ItemStatus::Open if item.intent_draft.is_some() => Ok(AskOf::Intent { id }),
        ItemStatus::Open => bail!(
            "#{} is accepted already, with no draft intent waiting",
            item.number
        ),
        _ => bail!("#{} is {}", item.number, item.status.as_str()),
    }
}

/// `Ask::mark` for what's asked about an item, while it waits on the user.
pub fn waiting_mark(of: AskOf, items: &[Item]) -> Option<String> {
    let find = |id: u32| items.iter().find(|i| i.id == id);
    match of {
        AskOf::Item { id } => find(id)
            .filter(|i| i.status == ItemStatus::Proposed && i.comes_with(items).is_none())
            .map(item_mark),
        AskOf::Intent { id } => find(id)
            .filter(|i| i.status == ItemStatus::Open && i.intent_draft.is_some())
            .map(|i| intent_mark(i, items)),
        AskOf::Plan { .. } => None,
    }
}

/// How what's asked about an item ended; `None` while it waits.
pub fn ended(of: AskOf, items: &[Item]) -> Option<Outcome> {
    if waiting_mark(of, items).is_some() {
        return None;
    }
    Some(match of {
        AskOf::Item { id }
            if (items.iter()).any(|i| i.id == id && i.status == ItemStatus::Open) =>
        {
            Outcome::Accepted
        }
        _ => Outcome::Gone,
    })
}

/// A plan doc as an ask needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanSeen {
    pub title: String,
    /// The hash of the whole file.
    pub mark: String,
}

/// What the agent that asked is told of the answer; `None` while there's none to tell.
pub fn told(kept: &Kept, items: &[Item], plan: Option<&PlanSeen>) -> Option<String> {
    let answer = kept.unheard()?;
    let item = |id: u32| items.iter().find(|i| i.id == id);
    let (what, again) = match kept.of {
        AskOf::Item { id } => {
            let i = item(id)?;
            (
                format!("#{} “{}”", i.number, one_line(&i.title)),
                format!("valk todo ask {}", i.number),
            )
        }
        AskOf::Intent { id } => {
            let i = item(id)?;
            (
                format!("the draft intent of #{}", i.number),
                format!("valk todo ask {}", i.number),
            )
        }
        AskOf::Plan { id } => (
            match plan {
                Some(p) => format!("the plan “{}” (doc {id})", one_line(&p.title)),
                None => format!("the plan in doc {id}"),
            },
            format!("valk doc ask {id}"),
        ),
    };
    let said = match answer.comment.is_empty() {
        true => String::new(),
        false => format!(" They said: “{}”", answer.comment),
    };
    Some(match answer.outcome {
        Outcome::Accepted => {
            let next = match kept.of {
                AskOf::Item { id } => format!(
                    " Go on with what you asked it for: `valk todo take {0}` or `valk todo launch {0}` works now.",
                    item(id)?.number
                ),
                AskOf::Intent { id } => {
                    let agreed = item(id)?.agreed().map(|i| i.text()).unwrap_or_default();
                    format!(" This is what's agreed now:\n\n{agreed}")
                }
                AskOf::Plan { .. } => " Go ahead with it as written.".into(),
            };
            format!("Valkyrie: the user accepted {what}.{said}{next}")
        }
        Outcome::NotYet => format!(
            "Valkyrie: the user said not yet to {what}.{said} Leave it be: don't start on it. Once something about it changed, or they bring it up, ask again with `{again}`."
        ),
        Outcome::Gone => {
            format!("Valkyrie: {what} no longer waits to be accepted, and it wasn't accepted.")
        }
    })
}

/// What a row in Needs you asks to have accepted, where it does.
fn asked_by(m: &Move, items: &[Item]) -> Option<AskOf> {
    if m.quiet {
        return None;
    }
    match (m.kind, &m.door) {
        (MoveKind::Accept, Door::Item { id }) => Some(AskOf::Item { id: *id }),
        (MoveKind::Approve, Door::Item { id }) if !m.is_mockup() => Some(AskOf::Intent { id: *id }),
        (MoveKind::Approve, Door::Doc { id }) => return Some(AskOf::Plan { id: *id }),
        _ => None,
    }
    .filter(|of| waiting_mark(*of, items).is_some())
}

/// What `add` reads beside the rows.
pub struct Around<'a> {
    pub items: &'a [Item],
    pub running: &'a [Running],
    pub boot: u64,
    pub kept: &'a [Kept],
    /// The live session that asked, wherever its agent is now.
    pub session: &'a dyn Fn(&Kept) -> Option<SessionId>,
    pub plan: &'a dyn Fn(u32) -> Option<PlanSeen>,
}

/// Puts the asks on `moves`: on the row that says the same already, else on one of its
/// own. What the user said "not yet" to loses its row until it changes or is asked
/// about again.
pub fn add(moves: &mut Vec<Move>, around: &Around) {
    let Around { items, kept, .. } = *around;
    let mark = |of: AskOf| match of {
        AskOf::Plan { id } => (around.plan)(id).map(|p| p.mark),
        _ => waiting_mark(of, items),
    };
    let mut on: HashSet<AskOf> = HashSet::new();
    let mut out = Vec::with_capacity(moves.len());
    for mut m in std::mem::take(moves) {
        let Some((of, mark)) = asked_by(&m, items).and_then(|of| Some((of, mark(of)?))) else {
            out.push(m);
            continue;
        };
        let k = kept.iter().find(|k| k.of == of);
        if k.is_some_and(|k| k.put_off(&mark)) || !on.insert(of) {
            continue;
        }
        let ask = match k.filter(|k| k.waits()) {
            Some(k) => ask_of(k, mark, around),
            None => said(of, mark, &m, around),
        };
        // Its session has the row too, whoever's work left it there.
        let asker = around.running.iter().find(|r| Some(r.id) == ask.session);
        if let Some(r) = asker.filter(|r| !m.from.contains(&r.key)) {
            m.from.insert(0, r.key.clone());
        }
        m.text = text(of, items);
        m.ask = Some(Box::new(ask));
        out.push(m);
    }
    for k in kept.iter().filter(|k| k.waits() && !on.contains(&k.of)) {
        let Some(mark) = mark(k.of) else { continue };
        let ask = ask_of(k, mark, around);
        let from = (around.running.iter())
            .find(|r| Some(r.id) == ask.session)
            .map(|r| r.key.clone());
        let (kind, door) = match k.of {
            AskOf::Item { id } => (MoveKind::Accept, Door::Item { id }),
            AskOf::Intent { id } => (MoveKind::Approve, Door::Item { id }),
            AskOf::Plan { id } => (MoveKind::Approve, Door::Doc { id }),
        };
        let what = match k.of {
            AskOf::Item { id } | AskOf::Intent { id } => {
                let item = items.iter().find(|i| i.id == id);
                item.map(|i| i.title.clone())
            }
            AskOf::Plan { id } => (around.plan)(id).map(|p| p.title),
        };
        out.push(Move {
            kind,
            text: text(k.of, items),
            what: what.unwrap_or_default(),
            door,
            from: from.into_iter().collect(),
            marks: Vec::new(),
            last_ms: k.at * 1000,
            since_ms: None,
            holds: 0,
            ask: Some(Box::new(ask)),
            quiet: false,
            sessions: Vec::new(),
        });
    }
    *moves = out;
}

fn text(of: AskOf, items: &[Item]) -> String {
    let find = |id: u32| items.iter().find(|i| i.id == id);
    let number = |id: u32| find(id).map_or(id, |i| i.number);
    match of {
        AskOf::Item { id } => format!("accept #{}", number(id)),
        AskOf::Intent { id } => {
            let change = find(id).is_some_and(|i| i.intent_change().is_some());
            let what = if change { "intent change" } else { "intent" };
            format!("accept {what} for #{}", number(id))
        }
        AskOf::Plan { id } => format!("accept plan (doc {id})"),
    }
}

fn ask_of(k: &Kept, mark: String, around: &Around) -> Ask {
    Ask {
        of: k.of,
        session: (around.session)(k),
        by: k.asker.by.clone(),
        at: k.at,
        mark,
    }
}

/// The ask in a row nobody made outright: its session left the thing waiting.
fn said(of: AskOf, mark: String, m: &Move, around: &Around) -> Ask {
    let live = |id: SessionId| around.running.iter().find(|r| r.id == id);
    let item = |id: u32| around.items.iter().find(|i| i.id == id);
    let own = m.from.iter().find_map(|key| {
        let r = around.running.iter().find(|r| r.key == *key)?;
        Some(r.id)
    });
    let (session, by) = match of {
        AskOf::Intent { id } => {
            let draft = item(id).and_then(|i| i.intent_draft.as_ref());
            let wrote = draft
                .filter(|d| d.boot == around.boot)
                .and_then(|d| live(d.session?));
            let by = draft.map(|d| d.by.clone()).unwrap_or_default();
            (wrote.map(|r| r.id).or(own), by)
        }
        AskOf::Item { id } => (own, item(id).map(|i| i.by.clone()).unwrap_or_default()),
        AskOf::Plan { .. } => (own, String::new()),
    };
    Ask {
        of,
        session,
        by,
        at: m.since() / 1000,
        mark,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use valkyrie_proto::Intent;

    struct Temp(PathBuf);

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn temp(name: &str) -> Temp {
        let file = format!("valk-asks-{name}-{}.json", std::process::id());
        let path = std::env::temp_dir().join(file);
        let _ = std::fs::remove_file(&path);
        Temp(path)
    }

    fn item(id: u32, status: &str) -> Item {
        serde_json::from_value(serde_json::json!({
            "id": id, "number": id + 20, "title": format!("item {id}"), "status": status,
            "created": 1, "updated": 1, "by": "claude",
        }))
        .unwrap()
    }

    fn drafted(id: u32) -> Item {
        let mut i = item(id, "open");
        i.intent_draft = Some(Intent {
            why: "w".into(),
            by: "claude".into(),
            boot: 7,
            session: Some(4),
            at: 3,
            ..Default::default()
        });
        i
    }

    fn by(session: SessionId) -> Asker {
        Asker {
            by: "claude".into(),
            boot: 7,
            session,
            conversation: None,
        }
    }

    fn running(id: SessionId) -> Running {
        Running {
            id,
            key: format!("k{id}"),
            what: String::new(),
            busy: false,
            pr: None,
            item: None,
            repo: None,
            live: Default::default(),
            last_ms: 0,
        }
    }

    fn rows(moves: Vec<Move>, items: &[Item], kept: &[Kept]) -> Vec<Move> {
        let mut moves = moves;
        let running = [running(4), running(5)];
        add(
            &mut moves,
            &Around {
                items,
                running: &running,
                boot: 7,
                kept,
                session: &|k| Some(k.asker.session),
                plan: &|id| {
                    (id == 18).then(|| PlanSeen {
                        title: "The plan".into(),
                        mark: "p1".into(),
                    })
                },
            },
        );
        moves
    }

    const ITEM: AskOf = AskOf::Item { id: 1 };

    #[test]
    fn a_mark_follows_what_is_read_and_nothing_else() {
        let one = item(1, "proposed");
        let mut touched = one.clone();
        touched.updated = 99;
        assert_eq!(item_mark(&one), item_mark(&touched));
        let reworded = Item {
            body: "more".into(),
            ..one.clone()
        };
        assert_ne!(item_mark(&one), item_mark(&reworded));

        let up = drafted(1);
        let mut piece = item(2, "proposed");
        (piece.parent, piece.filed_by) = (Some(1), Some((7, 4)));
        let alone = intent_mark(&up, std::slice::from_ref(&up));
        let with = intent_mark(&up, &[up.clone(), piece.clone()]);
        assert_ne!(alone, with, "a piece is part of it");
        piece.body = "bigger".into();
        assert_ne!(with, intent_mark(&up, &[up.clone(), piece]));
    }

    #[test]
    fn an_item_is_asked_about_before_its_draft_and_a_piece_with_its_parents() {
        let mut piece = item(3, "proposed");
        (piece.parent, piece.filed_by) = (Some(2), Some((7, 4)));
        let items = [
            item(1, "proposed"),
            drafted(2),
            piece,
            item(4, "open"),
            item(5, "shipped"),
        ];
        assert_eq!(on_item(1, &items).unwrap(), ITEM);
        assert_eq!(on_item(2, &items).unwrap(), AskOf::Intent { id: 2 });
        assert_eq!(on_item(3, &items).unwrap(), AskOf::Intent { id: 2 });
        for id in [4, 5, 9] {
            assert!(on_item(id, &items).is_err(), "{id}");
        }
    }

    #[test]
    fn an_ask_is_kept_over_a_restart_and_not_yet_holds_for_the_same_text() {
        let at = temp("kept");
        let (mut asks, why) = Asks::load(at.0.clone());
        assert!(why.is_none());
        assert!(asks.ask(ITEM, by(4), "m1", false, 1).unwrap());
        let (mut asks, _) = Asks::load(at.0.clone());
        assert!(asks.get(ITEM).unwrap().waits());

        let not_yet = Outcome::NotYet;
        asks.answer(ITEM, None, not_yet, "m1", " later \u{1b}", true, 2)
            .unwrap();
        assert_eq!(asks.get(ITEM).unwrap().unheard().unwrap().comment, "later");
        // Running into it again isn't asking again, unless it changed.
        assert!(!asks.ask(ITEM, by(4), "m1", false, 3).unwrap());
        assert!(asks.ask(ITEM, by(4), "m2", false, 3).unwrap());
        asks.answer(ITEM, None, not_yet, "m2", "", true, 4).unwrap();
        assert!(asks.ask(ITEM, by(4), "m2", true, 5).unwrap(), "outright");

        for id in 2..=5 {
            asks.ask(AskOf::Item { id }, by(4), "m", true, 6).unwrap();
        }
        let more = AskOf::Item { id: 6 };
        assert!(asks.ask(more, by(4), "m", true, 6).is_err(), "too many");
        assert!(asks.ask(more, by(5), "m", true, 6).unwrap());

        std::fs::write(&at.0, "{").unwrap();
        assert!(Asks::load(at.0.clone()).1.is_some());
    }

    #[test]
    fn what_is_settled_elsewhere_ends_the_ask_and_is_told() {
        let at = temp("settle");
        let (mut asks, _) = Asks::load(at.0.clone());
        asks.ask(ITEM, by(4), "m", true, 1).unwrap();
        let now = |items: &[Item]| {
            let items = items.to_vec();
            move |k: &Kept| ended(k.of, &items)
        };
        assert!(!asks.settle(2, now(&[item(1, "proposed")])).unwrap());
        // Not under an answer that's being carried out.
        asks.begin(ITEM);
        assert!(!asks.settle(2, now(&[item(1, "open")])).unwrap());
        asks.end(ITEM);
        let items = [item(1, "open")];
        assert!(asks.settle(2, now(&items)).unwrap());
        let text = told(asks.get(ITEM).unwrap(), &items, None).unwrap();
        assert!(text.contains("accepted #21 “item 1”"), "{text}");
        asks.heard(ITEM).unwrap();
        asks.settle(3, now(&items)).unwrap();
        assert!(asks.all().is_empty());

        asks.ask(ITEM, by(4), "m", true, 1).unwrap();
        let items = [item(1, "dropped")];
        asks.settle(2, now(&items)).unwrap();
        let text = told(asks.get(ITEM).unwrap(), &items, None).unwrap();
        assert!(text.contains("wasn't accepted"), "{text}");
        // Nobody ever came back to hear it.
        asks.settle(3 + UNHEARD, now(&items)).unwrap();
        assert!(asks.all().is_empty());

        // "Not yet" is remembered while the thing still waits, and no longer.
        let not_yet = Outcome::NotYet;
        asks.answer(ITEM, None, not_yet, "m", "", true, 4).unwrap();
        asks.settle(9 + UNHEARD, now(&[item(1, "proposed")]))
            .unwrap();
        assert_eq!(asks.all().len(), 1);
        asks.settle(9 + UNHEARD, now(&[item(1, "open")])).unwrap();
        assert!(asks.all().is_empty());
    }

    #[test]
    fn an_ask_is_one_row_with_what_its_session_said() {
        let items = [item(1, "proposed"), drafted(2)];
        let kept = |of, session| Kept {
            of,
            asker: by(session),
            at: 9,
            answer: None,
        };
        let own = Move {
            kind: MoveKind::Accept,
            text: "accept #21 please".into(),
            what: "item 1".into(),
            door: Door::Item { id: 1 },
            from: vec!["k5".into()],
            marks: Vec::new(),
            last_ms: 5000,
            since_ms: None,
            holds: 0,
            ask: None,
            quiet: false,
            sessions: Vec::new(),
        };
        // Its session left it waiting without asking outright.
        let got = rows(vec![own.clone()], &items, &[]);
        let ask = got[0].ask.as_ref().unwrap();
        assert_eq!((ask.of, ask.session, ask.at), (ITEM, Some(5), 5));
        assert_eq!(ask.mark, item_mark(&items[0]));

        let asks = [
            kept(ITEM, 4),
            kept(AskOf::Intent { id: 2 }, 4),
            kept(AskOf::Plan { id: 18 }, 5),
            kept(AskOf::Plan { id: 19 }, 5),
        ];
        let mut moves = vec![own.clone()];
        moves.extend(crate::moves::drafts(&items));
        let got = rows(moves, &items, &asks);
        let said: Vec<_> = got.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(
            said,
            [
                "accept #21",
                "accept intent for #22",
                "accept plan (doc 18)"
            ]
        );
        assert_eq!(got[0].ask.as_ref().unwrap().session, Some(4));
        assert_eq!(got[0].from, ["k4", "k5"], "in the asker's session too");
        assert_eq!(
            (got[2].what.as_str(), &got[2].from[0]),
            ("The plan", &"k5".to_owned())
        );

        // Not yet: no row, until the text is another.
        let mut off = kept(ITEM, 4);
        off.answer = Some(Answer {
            outcome: Outcome::NotYet,
            comment: String::new(),
            mark: item_mark(&items[0]),
            at: 10,
            heard: true,
        });
        assert!(rows(vec![own.clone()], &items, &[off.clone()]).is_empty());
        let mut changed = items.clone();
        changed[0].body = "smaller".into();
        assert_eq!(rows(vec![own.clone()], &changed, &[off]).len(), 1);
        // Accepted: the row its session wrote is no ask.
        let done = [item(1, "open")];
        assert!(rows(vec![own], &done, &[])[0].ask.is_none());
    }
}
