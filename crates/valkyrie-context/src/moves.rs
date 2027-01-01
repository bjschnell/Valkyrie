//! The away digest rebuilt from wrap-ups (backlog #358, doc 14 §4): each
//! session's work as its agent wrapped it up and the facts checked it
//! (`lifecycle::classify`), the digest's group for it (`Lane`), and "your moves":
//! every `you` across the sessions, deduplicated, with the facts winning, what
//! holds other work up first, then the longest waiting (`rank`). Every line carries what it opens (`Door`). No summary pass: the
//! agents wrote it. Pure: the daemon gathers, this decides.

use crate::digest::{Run, pr_label};
use crate::lifecycle::{self, Facts, PrSeen};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use valkyrie_proto::{
    DigestEntry, Door, Item, ItemStatus, Lane, Move, MoveKind, Outcome, Stage, Work, WorkSide,
};

/// What a running session's daemon state adds to its log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Live {
    /// The daemon's checked read of its work: fresher than the log's (the PR
    /// poll, the plan docs).
    pub work: Option<Work>,
    /// The supervisor's flag on it holds a ci-fix step for you: CI is red and
    /// ci-fix won't take it on its own.
    pub fix_ci: bool,
    /// Green pull requests of its other open items, waiting on your review while
    /// it works on the next piece of its chain (backlog #366).
    pub waiting: Vec<String>,
    /// Its feature's orchestrator has what it asks for (backlog #574).
    pub led: bool,
}

/// The run's agent is mid-turn or waiting at a prompt: what its wrap-up said is
/// from before.
pub fn busy(run: &Run, live: bool) -> bool {
    live && run.exited_ms.is_none()
        && !matches!(
            run.state.as_deref(),
            None | Some("review_ready" | "idle" | "exited")
        )
}

/// Where a session that isn't running left its work, from its log alone: its
/// last turn end's git read and PR, the merges it heard of, the question it
/// ended on, and its wrap-up. A running session's comes from the daemon.
pub fn work_of(run: &Run, item: Option<&Item>, merged: &HashSet<String>) -> Option<Work> {
    let pr = match (&run.pr, run.work.as_deref()) {
        (Some(url), _) if merged.contains(url) => Some(PrSeen::Merged { url: url.clone() }),
        (Some(url), state) => Some(PrSeen::Open {
            url: url.clone(),
            red: state == Some("pr-red"),
            conflicts: false,
            // A log can't tell a green PR from one still running CI.
            green: false,
        }),
        (None, Some("no-pr")) => Some(PrSeen::None),
        (None, _) => None,
    };
    let facts = Facts {
        work: run.work.clone(),
        branch: run.branch.clone(),
        pr,
        question: run.question.clone(),
        prompt_ms: 0,
        reviews: Vec::new(),
        unchecked: Vec::new(),
    };
    lifecycle::classify(&facts, item, &[], run.wrap.as_ref()).work
}

/// Which group a line is under: what's being worked on or stopped short, what
/// waits on CI, what's finished.
pub fn lane(work: Option<&Work>, outcome: Outcome, busy: bool) -> Lane {
    if busy {
        return Lane::InFlight;
    }
    if let Some(w) = work {
        match w.side {
            Some(WorkSide::AskedYou | WorkSide::Stalled) => return Lane::InFlight,
            Some(WorkSide::Parked) => return Lane::Finished,
            None => {}
        }
        match w.stage {
            Some(Stage::Shaping | Stage::Planning | Stage::Building | Stage::Verifying) => {
                return Lane::InFlight;
            }
            Some(Stage::InPr) => return Lane::WaitingOnCi,
            Some(Stage::YourReview | Stage::Merged | Stage::Shipped) => return Lane::Finished,
            None => {}
        }
    }
    match outcome {
        Outcome::Stuck | Outcome::Abandoned | Outcome::Working => Lane::InFlight,
        Outcome::Waiting => Lane::WaitingOnCi,
        Outcome::Shipped | Outcome::Done => Lane::Finished,
    }
}

/// The first number after `#` in `text`: `merge PR #381` → 381.
fn number_after_hash(text: &str) -> Option<u32> {
    let at = text.find('#')?;
    let digits: String = text[at + 1..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// An item as a `you` writes it: `#12`, or `repo#12` for another repository's.
struct Named<'a> {
    repo: Option<&'a str>,
    number: u32,
}

/// What else an agent numbers and you accept: a decision, by any of its kinds, or a doc.
const RECORDS: [&str; 19] = [
    "decision",
    "decisions",
    "skill",
    "skills",
    "constraint",
    "constraints",
    "gotcha",
    "gotchas",
    "pattern",
    "patterns",
    "policy",
    "policies",
    "habit",
    "habits",
    "proposal",
    "proposals",
    "doc",
    "docs",
    "document",
];

/// A pull request, as a `you` writes it.
const PULLS: [&str; 4] = ["pr", "prs", "request", "requests"];

fn is_any(word: &str, of: &[&str]) -> bool {
    of.iter().any(|o| word.eq_ignore_ascii_case(o))
}

/// The first item `text` names. A pull request's, a decision's or a doc's number is
/// no item's ("ship it once PR #12 is in"), nor are the ones listed after it
/// ("decisions #142 and #143").
fn item_in(text: &str) -> Option<Named<'_>> {
    // Where the last number that's no item's ended.
    let mut list = None;
    text.match_indices('#').find_map(|(at, _)| {
        let number = number_after_hash(&text[at..])?;
        let before = &text[..at];
        let repo = before
            .rsplit(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.')))
            .next()
            .filter(|r| !r.is_empty());
        let word = before.split_whitespace().next_back().unwrap_or_default();
        let word = word.trim_start_matches(|c: char| !c.is_alphanumeric());
        let listed = list.is_some_and(|end: usize| {
            text[end..at]
                .split([' ', ','])
                .all(|w| w.is_empty() || is_any(w, &["and", "or", "&"]))
        });
        if listed || is_any(word, &PULLS) || is_any(word, &RECORDS) {
            let digits = text[at + 1..].bytes().take_while(u8::is_ascii_digit);
            list = Some(at + 1 + digits.count());
            return None;
        }
        Some(Named { repo, number })
    })
}

/// Whether what an `accept …` accepts is a decision or a doc: it names one by number
/// before any item. "accept it, as decision #4 says" accepts the session's item.
fn accepts_record(you: &str) -> bool {
    let words = you
        .split_whitespace()
        .map(|w| w.trim_matches(['(', ')', ',', '.', ';', ':']));
    let mut before = "";
    for word in words {
        if before.eq_ignore_ascii_case("accept") && word.eq_ignore_ascii_case("it") {
            return false;
        }
        let number = word.strip_prefix('#').unwrap_or(word);
        if number.starts_with(|c: char| c.is_ascii_digit()) && is_any(before, &RECORDS) {
            return true;
        }
        if word.contains('#') && !is_any(before, &PULLS) {
            return false;
        }
        before = word;
    }
    false
}

/// The item `named` is, for a session in the repository `here`. `None` when there's
/// none, or its repository's name is two's.
fn find_item<'a>(named: &Named, here: Option<&Path>, items: &'a [Item]) -> Option<&'a Item> {
    let mut found = items
        .iter()
        .filter(|i| i.number == named.number)
        .filter(|i| match named.repo {
            None => i.project.as_deref() == here,
            Some(name) => (i.project.as_deref())
                .and_then(Path::file_name)
                .is_some_and(|n| n == name),
        });
    found.next().filter(|_| found.next().is_none())
}

/// The doc a `you` names: "approve plan (doc 15)".
pub(crate) fn doc_in(text: &str) -> Option<u32> {
    let lower = text.to_lowercase();
    let at = lower.find("doc")?;
    let digits: String = lower[at + 3..]
        .trim_start_matches([' ', '#'])
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// What a prompt asks, in words: a permission's summary is `Permission: Bash ls`.
fn asked(what: &str) -> String {
    match what.strip_prefix("Permission: ") {
        Some(tool) => format!("allow {tool}?"),
        None => what.to_owned(),
    }
}

/// The PR number at the end of a pull request URL.
fn pr_number(url: &str) -> Option<u32> {
    url.trim_end_matches('/').rsplit('/').next()?.parse().ok()
}

/// One move as a session said it, before it's merged with the others'.
struct Said {
    kind: MoveKind,
    text: String,
    door: Door,
    /// What makes two sessions' moves the same move.
    same: String,
    /// What it's about, where that isn't what its session is on.
    what: Option<String>,
    /// It accepts a decision or a doc, not the item its session is on.
    record: bool,
}

impl Said {
    /// A move on `item`. By id: two repositories each have a #12.
    fn on(kind: MoveKind, text: String, item: &Item) -> Said {
        Said {
            kind,
            text,
            door: Door::Item { id: item.id },
            same: format!("item {}", item.id),
            what: None,
            record: false,
        }
    }

    /// Whether it's about something else than the item `own`.
    fn elsewhere(&self, own: Option<&Item>) -> bool {
        self.record || matches!(self.door, Door::Item { id } if own.is_none_or(|i| i.id != id))
    }
}

/// What kind of move a `you` is, what it opens, and what makes it the same as
/// another session's.
fn read_you(you: &str, s: &Source) -> Said {
    let (e, item) = (s.entry, s.item);
    let text = you.trim().to_owned();
    let lower = text.to_lowercase();
    let entry = e.door();
    let said = |kind, door, same: String| Said {
        kind,
        text: text.clone(),
        door,
        same,
        what: None,
        record: false,
    };
    if lower.starts_with("answer") || lower.starts_with("reply") {
        return said(MoveKind::Answer, entry, format!("{}\u{0}{lower}", e.key));
    }
    if lower.starts_with("approve") || lower.contains("plan") && doc_in(&text).is_some() {
        return match doc_in(&text) {
            Some(id) => said(MoveKind::Approve, Door::Doc { id }, format!("doc {id}")),
            None => said(MoveKind::Approve, entry, lower.clone()),
        };
    }
    if lower.starts_with("merge") {
        let n = number_after_hash(&text);
        // The entry's own PR when it's the one named, or none is.
        return match e
            .pr
            .as_ref()
            .filter(|url| n.is_none() || pr_number(url) == n)
        {
            Some(url) => said(
                MoveKind::Merge,
                Door::Pr { url: url.clone() },
                pr_label(url),
            ),
            None => said(
                MoveKind::Merge,
                entry,
                n.map_or(lower.clone(), |n| format!("PR #{n}")),
            ),
        };
    }
    // The item it names, the session's own only when it names none: one that isn't
    // found opens the session, never another item.
    let item_door = |kind| {
        let on = match item_in(&text) {
            Some(named) => find_item(&named, s.repo, s.items),
            None => item,
        };
        let Some(on) = on else {
            return said(kind, entry.clone(), lower.clone());
        };
        let mut it = Said::on(kind, text.clone(), on);
        it.what = it.elsewhere(item).then(|| on.title.clone());
        it
    };
    if lower.starts_with("ship") {
        return item_door(MoveKind::Ship);
    }
    if lower.starts_with("accept") {
        // No door opens a decision: its session does, never an item to accept.
        if accepts_record(&text) {
            let mut it = said(MoveKind::Accept, entry, lower.clone());
            it.record = true;
            return it;
        }
        return item_door(MoveKind::Accept);
    }
    said(MoveKind::Other, entry, lower.clone())
}

/// Whether `you` only accepts items, and none of them waits for it any more (backlog
/// #798). What it says beside that ("accept the mockup for #12", "accept #12, then
/// merge PR #4") may still be yours, so it stays.
fn accepted_already(you: &str, s: &Source) -> bool {
    const AROUND: [&str; 14] = [
        "it", "this", "the", "item", "items", "and", "backlog", "please", "bug", "feature",
        "chore", "spike", "debt", "&",
    ];
    let mut words = you.split_whitespace();
    if !(words.next()).is_some_and(|w| w.eq_ignore_ascii_case("accept")) {
        return false;
    }
    // Ends on its only brackets.
    let noted = (you.trim_end().strip_suffix(')')).is_some_and(|y| !y.contains(')'));
    let mut named = Vec::new();
    for word in words {
        let bare = word.trim_matches(['(', ')', ',', '.']);
        if let Some((repo, number)) = bare.split_once('#')
            && let Ok(number) = number.parse()
        {
            let repo = Some(repo).filter(|r| !r.is_empty());
            match find_item(&Named { repo, number }, s.repo, s.items) {
                Some(item) => named.push(item),
                None => return false,
            }
        } else if noted && word.starts_with('(') && !named.is_empty() {
            // Words on the item: "accept #12 (found while on it)".
            break;
        } else if !AROUND.iter().any(|a| bare.eq_ignore_ascii_case(a)) {
            return false;
        }
    }
    if named.is_empty() {
        named.extend(s.item);
    }
    !named.is_empty() && named.iter().all(|i| i.status != ItemStatus::Proposed)
}

/// What one session leaves on you, the facts winning over its wrap-up: a merge
/// of a PR that's since merged is a ship; once shipped, nothing; red CI that
/// ci-fix gave up on is yours to fix, not to merge.
fn of_entry(s: &Source) -> Vec<Said> {
    let (e, item, live, busy) = (s.entry, s.item, s.live, s.busy);
    let mut out = Vec::new();
    if busy {
        out.extend(waiting(live));
        // Mid-turn: the agent's move. A prompt waiting on you is yours.
        if e.outcome == Outcome::Stuck
            && let Some(what) = e.detail.strip_prefix("needs you: ")
        {
            out.push(Said {
                kind: MoveKind::Answer,
                text: format!("answer: {}", asked(what)),
                door: e.door(),
                same: format!("{}\u{0}prompt", e.key),
                what: None,
                record: false,
            });
        }
        return out;
    }
    let stage = e.work.as_ref().and_then(|w| w.stage);
    if let Some(w) = e.work.as_ref().filter(|_| !live.is_some_and(|l| l.led)) {
        let left = w.you.iter().filter(|y| !accepted_already(y, s));
        out.extend(left.map(|y| read_you(y, s)));
    }
    // Shipped or dropped since: nothing is left to do on it.
    let closed = |id| s.items.iter().any(|i| i.id == id && i.closed());
    out.retain(|s| !matches!(s.door, Door::Item { id } if closed(id)));
    // A session that ended can't be answered or told anything: its line says
    // what it was waiting on, with a resume. What's left on a PR, a plan doc or
    // an item still is yours.
    if e.session.is_none() {
        out.retain(|s| !matches!(s.kind, MoveKind::Answer | MoveKind::Other));
    }
    let shipped = stage == Some(Stage::Shipped)
        || item.is_some_and(|i| matches!(i.status, ItemStatus::Shipped | ItemStatus::Dropped));
    if shipped || stage == Some(Stage::Merged) {
        out.retain(|s| !matches!(s.kind, MoveKind::Merge | MoveKind::FixCi));
    }
    if shipped {
        out.retain(|s| !matches!(s.kind, MoveKind::Ship | MoveKind::Accept) || s.elsewhere(item));
        out.extend(waiting(live));
        return out;
    }
    if live.is_some_and(|l| l.fix_ci) {
        out.retain(|s| s.kind != MoveKind::Merge);
        let on = e.pr.as_deref().map(pr_label);
        out.push(Said {
            kind: MoveKind::FixCi,
            text: match &on {
                Some(pr) => format!("fix CI on {pr} (ci-fix gave up)"),
                None => "fix CI (ci-fix gave up)".into(),
            },
            door: e.door(),
            same: on.unwrap_or_else(|| e.key.clone()),
            what: None,
            record: false,
        });
    }
    if let Some(i) = item {
        let has = |out: &[Said], k| out.iter().any(|s| s.kind == k && !s.elsewhere(item));
        if stage == Some(Stage::Merged) && !has(&out, MoveKind::Ship) {
            out.push(Said::on(MoveKind::Ship, format!("ship #{}", i.number), i));
        }
        if i.status == ItemStatus::Proposed
            && !has(&out, MoveKind::Ship)
            && !has(&out, MoveKind::Accept)
        {
            out.push(Said::on(
                MoveKind::Accept,
                format!("accept #{}", i.number),
                i,
            ));
        }
    }
    out.extend(waiting(live));
    out
}

/// A PR the session left in your review while it took the next piece of its
/// chain (backlog #366): yours to merge, mid-turn or not.
fn waiting(live: Option<&Live>) -> Vec<Said> {
    live.map_or(&[][..], |l| &l.waiting[..])
        .iter()
        .map(|url| Said {
            kind: MoveKind::Merge,
            text: format!("merge {}", pr_label(url)),
            door: Door::Pr { url: url.clone() },
            same: pr_label(url),
            what: None,
            record: false,
        })
        .collect()
}

/// One entry's part in the moves: the entry, its item, what the daemon adds
/// while it runs, and whether it's mid-turn.
pub struct Source<'a> {
    pub entry: &'a DigestEntry,
    pub item: Option<&'a Item>,
    /// The backlog, and the repository the session is in: what a `#12` it wrote means.
    pub items: &'a [Item],
    pub repo: Option<&'a Path>,
    pub live: Option<&'a Live>,
    pub busy: bool,
}

/// Every move on you across `sources`, one per thing to do (two sessions saying
/// "merge PR #12" are one move naming both), as they came: `rank` orders them.
pub fn moves(sources: &[Source]) -> Vec<Move> {
    let mut out: Vec<(String, Move)> = Vec::new();
    for s in sources {
        let e = s.entry;
        let marks = e.work.as_ref().map(|w| w.marks.clone()).unwrap_or_default();
        for said in of_entry(s) {
            let same = format!("{:?}\u{0}{}", said.kind, said.same);
            let what = said.what.unwrap_or_else(|| e.what.clone());
            match out.iter_mut().find(|(k, _)| *k == same) {
                Some((_, m)) => {
                    if !m.from.contains(&e.key) {
                        m.from.push(e.key.clone());
                    }
                    for mark in &marks {
                        if !m.marks.contains(mark) {
                            m.marks.push(mark.clone());
                        }
                    }
                    let newer = e.last_ms > m.last_ms;
                    m.joined_by(e.last_ms, e.last_ms);
                    if newer {
                        m.from.retain(|k| *k != e.key);
                        m.from.insert(0, e.key.clone());
                        m.what = what;
                        // The newest session is the one to open, unless the move
                        // opens a PR, doc or item.
                        if matches!(m.door, Door::Session { .. } | Door::Resume { .. }) {
                            m.door = said.door;
                        }
                    }
                }
                None => out.push((
                    same,
                    Move {
                        kind: said.kind,
                        text: said.text,
                        what,
                        door: said.door,
                        quiet: false,
                        from: vec![e.key.clone()],
                        sessions: Vec::new(),
                        marks: marks.clone(),
                        last_ms: e.last_ms,
                        since_ms: None,
                        holds: 0,
                        ask: None,
                    },
                )),
            }
        }
    }
    out.into_iter().map(|(_, m)| m).collect()
}

/// Counts what each move holds up (backlog #758) and puts them in Needs you's order,
/// what nothing waits on last.
/// `on`: the item a session, by its key, is on.
pub fn rank<'a>(moves: &mut [Move], items: &'a [Item], on: impl Fn(&str) -> Option<&'a Item>) {
    for m in moves.iter_mut() {
        // A merge is its pull request's item's, whatever its agent has gone on to.
        let own: Vec<&Item> = match &m.door {
            Door::Item { id } => items.iter().filter(|i| i.id == *id).collect(),
            Door::Pr { url } => items
                .iter()
                .filter(|i| i.pr.as_ref() == Some(url))
                .collect(),
            _ => Vec::new(),
        };
        let own = match own.is_empty() {
            true => m.from.iter().filter_map(|k| on(k)).collect(),
            false => own,
        };
        m.holds = valkyrie_proto::held_up(&own, items);
    }
    moves.sort_by_key(|m| {
        (
            m.quiet,
            valkyrie_proto::needs_order(m.holds, false, m.since()),
        )
    });
}

/// A running session as the live Inbox reads it (backlog #359).
#[derive(Debug, Clone, Default)]
pub struct Running {
    pub id: u32,
    /// Its event log's name.
    pub key: String,
    /// What it's about: its item's title, else its name.
    pub what: String,
    /// Mid-turn or waiting at a prompt: the queue shows it, it has no moves.
    pub busy: bool,
    /// Its pull request, as last read.
    pub pr: Option<String>,
    pub item: Option<Item>,
    /// The repository it's in, `None` outside git.
    pub repo: Option<PathBuf>,
    pub live: Live,
    /// When its state last changed (ms).
    pub last_ms: u64,
}

/// What the running sessions' work leaves on you now, for the Inbox (doc 14 §5):
/// the digest's moves, from the live sessions only. A mid-turn session is the
/// agent's move (a prompt it waits at is in the queue already), and a red PR is
/// a ci-fix flag in the queue, so neither is a move here.
pub fn live(running: &[Running], items: &[Item]) -> Vec<Move> {
    let entries: Vec<DigestEntry> = running
        .iter()
        .map(|r| DigestEntry {
            key: r.key.clone(),
            session: Some(r.id),
            repo: String::new(),
            cwd: None,
            agent: String::new(),
            what: r.what.clone(),
            item: r.item.as_ref().map(|i| i.number),
            branch: None,
            pr: r.pr.clone(),
            outcome: Outcome::Done,
            detail: String::new(),
            summary: None,
            prompts: 0,
            first_ms: r.last_ms,
            last_ms: r.last_ms,
            ended_ms: None,
            work: r.live.work.clone(),
            lane: Lane::Finished,
            chat: false,
            job: None,
        })
        .collect();
    let sources: Vec<Source> = entries
        .iter()
        .zip(running)
        .map(|(entry, r)| Source {
            entry,
            item: r.item.as_ref(),
            items,
            repo: r.repo.as_deref(),
            live: Some(&r.live),
            busy: r.busy,
        })
        .collect();
    let mut out = moves(&sources);
    out.retain(|m| m.kind != MoveKind::FixCi);
    out
}

/// Says which running sessions each move waits on you in (backlog #760): those it came
/// from, or for an item's own row (`from` is empty) the ones on that item.
pub fn name_sessions(moves: &mut [Move], running: &[Running]) {
    for m in moves {
        let on = |r: &&Running| matches!(m.door, Door::Item { id } if r.item.as_ref().is_some_and(|i| i.id == id));
        m.sessions = match m.from.is_empty() {
            true => running.iter().filter(on).map(|r| r.id).collect(),
            false => (m.from.iter())
                .filter_map(|k| running.iter().find(|r| r.key == *k))
                .map(|r| r.id)
                .collect(),
        };
    }
}

/// The draft intents waiting on you (backlog #731), a move each: they come from an
/// item, not a session. Not on a proposed item, which waits on you already and shows
/// its draft there: this row comes once that's accepted. Nothing here accepts one
/// unread, so its row opens the item.
pub fn drafts(items: &[Item]) -> Vec<Move> {
    items
        .iter()
        .filter(|i| i.status == ItemStatus::Open)
        .filter_map(|i| {
            let draft = i.intent_draft.as_ref()?;
            Some(Move {
                kind: MoveKind::Approve,
                text: match draft.is_change() {
                    true => format!("accept intent change for #{}", i.number),
                    false => format!("accept intent for #{}", i.number),
                },
                what: i.title.clone(),
                door: Door::Item { id: i.id },
                quiet: false,
                from: Vec::new(),
                sessions: Vec::new(),
                marks: Vec::new(),
                last_ms: draft.at * 1000,
                since_ms: None,
                holds: 0,
                ask: None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use valkyrie_proto::Wrap;

    #[test]
    fn a_move_names_the_running_sessions_it_waits_in() {
        let item: Item = serde_json::from_value(serde_json::json!({
            "id": 41, "number": 7, "title": "t", "status": "open", "by": "human",
            "created": 0, "updated": 0}))
        .unwrap();
        let on = |id: u32, item: Option<Item>| Running {
            id,
            key: format!("k{id}"),
            item,
            ..Default::default()
        };
        let running = [on(1, None), on(2, None), on(3, Some(item))];
        let row = |from: &[&str], door: serde_json::Value| -> Move {
            serde_json::from_value(
                serde_json::json!({"kind": "merge", "text": "m", "what": "w",
                "door": door, "from": from, "last_ms": 1}),
            )
            .unwrap()
        };
        let pr = serde_json::json!({"to": "pr", "url": "https://x/1"});
        let its = |id: u32| serde_json::json!({"to": "item", "id": id});
        let mut moves = [
            row(&["k2", "gone", "k1"], pr),
            row(&[], its(41)),
            row(&["k1"], its(41)),
            row(&[], its(9)),
        ];
        name_sessions(&mut moves, &running);
        let got = moves.map(|m| m.sessions);
        assert_eq!(got, [vec![2, 1], vec![3], vec![1], vec![]]);
    }

    #[test]
    fn a_draft_intent_waits_on_you_once_its_item_is_accepted() {
        let item = |status: &str, draft: bool| -> Item {
            let mut i: Item = serde_json::from_value(serde_json::json!({
                "id": 40, "number": 4, "title": "Tabs", "status": status,
                "created": 1, "updated": 1,
            }))
            .unwrap();
            i.intent_draft = draft.then(|| valkyrie_proto::Intent {
                why: "w".into(),
                at: 3,
                ..Default::default()
            });
            i
        };
        let got = drafts(&[
            item("open", true),
            item("open", false),
            item("proposed", true),
            item("shipped", true),
        ]);
        assert_eq!(got.len(), 1);
        assert_eq!(
            (got[0].kind, got[0].text.as_str(), &got[0].door),
            (
                MoveKind::Approve,
                "accept intent for #4",
                &Door::Item { id: 40 }
            )
        );
    }

    const PR: &str = "https://github.com/o/r/pull/12";

    fn entry(key: &str, last_ms: u64) -> DigestEntry {
        DigestEntry {
            key: key.into(),
            session: Some(1),
            repo: "r".into(),
            cwd: None,
            agent: "claude".into(),
            what: format!("work {key}"),
            item: None,
            branch: None,
            pr: None,
            outcome: Outcome::Done,
            detail: "finished".into(),
            summary: None,
            prompts: 1,
            first_ms: 0,
            last_ms,
            ended_ms: None,
            work: None,
            lane: Lane::Finished,
            chat: false,
            job: None,
        }
    }

    fn work(stage: Option<Stage>, you: &[&str]) -> Work {
        Work {
            stage,
            side: None,
            you: you.iter().map(|s| s.to_string()).collect(),
            marks: Vec::new(),
            line: "x".into(),
            close: None,
        }
    }

    fn item(status: ItemStatus) -> Item {
        let mut i: Item = serde_json::from_value(serde_json::json!({
            "id": 40, "title": "t", "created": 0, "updated": 0,
        }))
        .unwrap();
        (i.status, i.number) = (status, 358);
        i
    }

    fn src(e: &DigestEntry) -> Source<'_> {
        Source {
            entry: e,
            item: None,
            items: &[],
            repo: None,
            live: None,
            busy: false,
        }
    }

    #[test]
    fn what_holds_work_up_comes_first_then_the_longest_waiting() {
        let of = |v: serde_json::Value| -> Item { serde_json::from_value(v).unwrap() };
        let items = [
            of(serde_json::json!({"id": 1, "title": "a", "created": 0, "updated": 0, "pr": PR})),
            of(
                serde_json::json!({"id": 2, "title": "b", "created": 0, "updated": 0, "blocked_by": [1]}),
            ),
            of(
                serde_json::json!({"id": 3, "title": "c", "created": 0, "updated": 0, "blocked_by": [2]}),
            ),
        ];
        let said = |key: &str, at, you: &str| {
            let mut e = entry(key, at);
            e.work = Some(work(None, &[you]));
            e
        };
        let mut merge = said("a", 90, "merge PR #12");
        merge.pr = Some(PR.into());
        let list = [
            merge,
            said("b", 50, "answer: pnpm or npm?"),
            said("c", 20, "check the copy"),
            said("d", 70, "check the copy"),
            said("e", 95, "look at it"),
        ];
        let mut got = moves(&list.iter().map(src).collect::<Vec<_>>());
        // The merge's own session is on item 3 by now: the PR is still item 1's.
        rank(&mut got, &items, |k| match k {
            "a" => Some(&items[2]),
            "e" => Some(&items[1]),
            _ => None,
        });
        let told: Vec<_> = got
            .iter()
            .map(|m| (m.text.as_str(), m.holds, m.since()))
            .collect();
        assert_eq!(
            told,
            [
                ("merge PR #12", 2, 90),
                ("look at it", 1, 95),
                // Said by two: since the first did, though the other is newer.
                ("check the copy", 0, 20),
                ("answer: pnpm or npm?", 0, 50),
            ]
        );
        assert_eq!(got[2].last_ms, 70);
    }

    #[test]
    fn each_move_has_its_door() {
        let mut a = entry("a", 10);
        a.pr = Some(PR.into());
        a.work = Some(work(Some(Stage::YourReview), &["merge PR #12"]));
        let mut b = entry("b", 5);
        b.work = Some(work(None, &["answer: pnpm or npm?"]));
        let mut c = entry("c", 7);
        c.work = Some(work(Some(Stage::Planning), &["approve plan (doc 15)"]));
        let got = moves(&[src(&a), src(&b), src(&c)]);
        let kinds: Vec<_> = got.iter().map(|m| (m.kind, m.door.clone())).collect();
        assert_eq!(
            kinds,
            vec![
                (MoveKind::Merge, Door::Pr { url: PR.into() }),
                (MoveKind::Answer, Door::Session { id: 1 }),
                (MoveKind::Approve, Door::Doc { id: 15 }),
            ]
        );
    }

    /// Backlog #789.
    #[test]
    fn accept_and_ship_open_the_item_they_name() {
        let of = |id: u32, number: u32, repo: &str| Item {
            id,
            number,
            title: format!("t{id}"),
            project: Some(repo.into()),
            ..item(ItemStatus::Proposed)
        };
        let mut items = [
            of(1, 5, "/r/app"),
            of(2, 12, "/r/app"),
            of(3, 12, "/r/web"),
            of(4, 7, "/r/web"),
        ];
        items[0].status = ItemStatus::Open;
        let mut e = entry("a", 10);
        let mut doors = |items: &[Item], you: &str| {
            e.work = Some(work(None, &[you]));
            let s = Source {
                item: Some(&items[0]),
                items,
                repo: Some(Path::new("/r/app")),
                ..src(&e)
            };
            let got = moves(&[s]);
            got.into_iter().map(|m| m.door).collect::<Vec<_>>()
        };
        let at = |id| [Door::Item { id }];
        for (you, id) in [
            ("accept #12", 2),
            ("Ship #12 once CI is green", 2),
            ("accept web#12", 3),
            ("accept (web#7)", 4),
            ("ship it", 1),
            // Not an item's number.
            ("ship it after PR #12", 1),
            ("ship it, pull request #12 is in", 1),
            ("ship #12 after PR #5", 2),
        ] {
            assert_eq!(doors(&items, you), at(id), "{you}");
        }
        // One it can't find opens the session, not another item.
        for you in ["accept #99", "accept api#12"] {
            assert_eq!(doors(&items, you), [Door::Session { id: 1 }], "{you}");
        }
        // Its own shipped leaves the other to accept, and its own unaccepted is asked too.
        items[0].status = ItemStatus::Shipped;
        assert_eq!(doors(&items, "accept #12"), at(2));
        items[0].status = ItemStatus::Proposed;
        assert_eq!(doors(&items, "accept #5"), at(1));
        assert_eq!(doors(&items, "accept it"), at(1));
        let both = [Door::Item { id: 2 }, Door::Item { id: 1 }];
        assert_eq!(doors(&items, "accept #12"), both);
        // Accepting one that's done would reopen it.
        items[0].status = ItemStatus::Open;
        items[1].status = ItemStatus::Shipped;
        assert_eq!(doors(&items, "accept #12"), []);
    }

    /// Backlog #809: a decision's number is no item's, and accepting one accepts no item.
    #[test]
    fn accepting_a_decision_opens_its_session_not_the_item_of_that_number() {
        let of = |id: u32, number: u32, status| Item {
            id,
            number,
            project: Some("/r/app".into()),
            ..item(status)
        };
        let mut items = [
            of(1, 5, ItemStatus::Open),
            of(2, 12, ItemStatus::Proposed),
            of(3, 13, ItemStatus::Proposed),
        ];
        let mut e = entry("a", 10);
        let mut doors = |items: &[Item], you: &str| {
            e.work = Some(work(None, &[you]));
            let s = Source {
                item: Some(&items[0]),
                items,
                repo: Some(Path::new("/r/app")),
                ..src(&e)
            };
            let got = moves(&[s]);
            got.into_iter().map(|m| m.door).collect::<Vec<_>>()
        };
        let session = Door::Session { id: 1 };
        let decisions = [
            "accept decision #12",
            "Accept Decision #12.",
            "accept decision 12",
            "accept decision #99",
            "accept decisions #12 and #13 after the merge",
            "accept decisions #99, #12 & #13",
            "accept decision #99 (retires #12)",
            "accept decision #99; answer #12's question",
            "accept the skill #12",
            "accept constraint #12",
        ];
        for you in decisions {
            assert_eq!(doors(&items, you), std::slice::from_ref(&session), "{you}");
        }
        for (you, id) in [
            ("accept #12 and decision #13", 2),
            ("accept the skill picker #12", 2),
            ("accept #12 once PRs #5 and #13 are in", 2),
            ("accept it, as decision #12 says", 1),
            ("ship it, decision #12 is accepted", 1),
            ("ship it after PRs #12 and #13", 1),
            ("ship it once decisions #12 and #13 are accepted", 1),
        ] {
            assert_eq!(doors(&items, you), [Door::Item { id }], "{you}");
        }
        // Its own item shipped leaves the decision to accept, and its own unaccepted
        // is asked too.
        items[0].status = ItemStatus::Shipped;
        assert_eq!(
            doors(&items, "accept decision #12"),
            std::slice::from_ref(&session)
        );
        items[0].status = ItemStatus::Proposed;
        let both = [session, Door::Item { id: 1 }];
        assert_eq!(doors(&items, "accept decision #12"), both);
    }

    /// Backlog #798: accepted, an item waits on nobody to accept it. What else is
    /// accepted about it still does.
    #[test]
    fn an_accept_goes_once_its_item_is_accepted() {
        let of = |id: u32, number: u32, repo: &str, status| Item {
            id,
            number,
            project: Some(repo.into()),
            ..item(status)
        };
        let items = [
            of(1, 5, "/r/app", ItemStatus::Open),
            of(2, 12, "/r/app", ItemStatus::Open),
            of(3, 12, "/r/web", ItemStatus::Open),
            of(4, 13, "/r/app", ItemStatus::Proposed),
        ];
        let mut e = entry("a", 10);
        let mut left = |you: &str| {
            e.work = Some(work(None, &[you]));
            let s = Source {
                item: Some(&items[0]),
                items: &items,
                repo: Some(Path::new("/r/app")),
                ..src(&e)
            };
            moves(&[s]).len()
        };
        for you in [
            "accept it",
            "Accept this item.",
            "accept #5",
            "accept #12",
            "accept #12 please",
            "accept the bug #12",
            "accept web#12",
            "accept (web#12)",
            "accept #12 (found while on it)",
            "accept #5, #12 and web#12",
        ] {
            assert_eq!(left(you), 0, "{you}");
        }
        for you in [
            "accept #13",
            "accept #12 and #13",
            "accept #99",
            "accept the mockup for #12",
            "accept the intent change for #12",
            "accept the enlarge line on #12",
            "accept #12's mockup",
            "accept the mockup",
            "accept decision #12",
            "accept #12, then merge PR #4",
            "accept #12 (a flake), then merge PR #4 (green)",
            "accept it and restart the daemon",
        ] {
            assert_eq!(left(you), 1, "{you}");
        }
    }

    #[test]
    fn two_repositories_items_of_one_number_are_two_moves() {
        let of = |id: u32, repo: &str| Item {
            id,
            number: 12,
            project: Some(repo.into()),
            ..item(ItemStatus::Proposed)
        };
        let items = [of(2, "/r/app"), of(3, "/r/web")];
        let (mut a, mut b) = (entry("a", 10), entry("b", 20));
        a.work = Some(work(None, &["accept #12"]));
        b.work = Some(work(None, &["accept #12"]));
        let on = |e, repo| Source {
            items: &items,
            repo: Some(Path::new(repo)),
            ..src(e)
        };
        let got = moves(&[on(&a, "/r/app"), on(&b, "/r/web")]);
        let doors: Vec<_> = got.iter().map(|m| m.door.clone()).collect();
        assert_eq!(doors, [Door::Item { id: 2 }, Door::Item { id: 3 }]);
    }

    #[test]
    fn two_sessions_saying_the_same_move_are_one_naming_both() {
        let mut a = entry("a", 10);
        a.pr = Some(PR.into());
        a.work = Some(work(Some(Stage::YourReview), &["merge PR #12"]));
        let mut b = entry("b", 20);
        b.pr = Some(PR.into());
        b.work = Some(work(Some(Stage::YourReview), &["Merge PR #12 when green"]));
        let got = moves(&[src(&a), src(&b)]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].from, vec!["b".to_string(), "a".to_string()]);
        assert_eq!(got[0].what, "work b");
        assert_eq!(got[0].last_ms, 20);
    }

    #[test]
    fn the_facts_win_a_merged_pr_is_a_ship_and_a_shipped_item_nothing() {
        let mut e = entry("a", 10);
        e.pr = Some(PR.into());
        e.work = Some(work(Some(Stage::Merged), &[]));
        let open = item(ItemStatus::Open);
        let s = Source {
            entry: &e,
            item: Some(&open),
            items: &[],
            repo: None,
            live: None,
            busy: false,
        };
        let got = moves(&[s]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].kind, MoveKind::Ship);
        assert_eq!(got[0].text, "ship #358");
        assert_eq!(got[0].door, Door::Item { id: 40 });

        e.work = Some(work(Some(Stage::Shipped), &["merge PR #12"]));
        let shipped = item(ItemStatus::Shipped);
        let s = Source {
            entry: &e,
            item: Some(&shipped),
            items: &[],
            repo: None,
            live: None,
            busy: false,
        };
        assert!(moves(&[s]).is_empty());
    }

    #[test]
    fn red_ci_ci_fix_gave_up_on_is_yours_to_fix_not_to_merge() {
        let mut e = entry("a", 10);
        e.pr = Some(PR.into());
        e.work = Some(Work {
            marks: vec!["⚠ says merge-ready, CI red".into()],
            ..work(Some(Stage::InPr), &["merge PR #12"])
        });
        let live = Live {
            work: None,
            fix_ci: true,
            ..Live::default()
        };
        let s = Source {
            entry: &e,
            item: None,
            items: &[],
            repo: None,
            live: Some(&live),
            busy: false,
        };
        let got = moves(&[s]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].kind, MoveKind::FixCi);
        assert_eq!(got[0].text, "fix CI on PR #12 (ci-fix gave up)");
        assert_eq!(got[0].marks, vec!["⚠ says merge-ready, CI red".to_string()]);
        // Without ci-fix giving up, the merge stays, with its mark.
        let got = moves(&[src(&e)]);
        assert_eq!(got[0].kind, MoveKind::Merge);
        assert_eq!(got[0].marks.len(), 1);
    }

    #[test]
    fn an_unaccepted_item_its_session_took_is_yours_to_accept() {
        let mut e = entry("a", 10);
        e.work = Some(work(Some(Stage::Building), &[]));
        let proposed = item(ItemStatus::Proposed);
        let s = Source {
            entry: &e,
            item: Some(&proposed),
            items: &[],
            repo: None,
            live: None,
            busy: false,
        };
        let got = moves(&[s]);
        assert_eq!(got[0].kind, MoveKind::Accept);
        assert_eq!(got[0].text, "accept #358");
    }

    #[test]
    fn mid_turn_only_a_prompt_waiting_on_you_is_a_move() {
        let mut e = entry("a", 10);
        e.work = Some(work(Some(Stage::YourReview), &["merge PR #12"]));
        let s = Source {
            entry: &e,
            item: None,
            items: &[],
            repo: None,
            live: None,
            busy: true,
        };
        assert!(moves(&[s]).is_empty());
        e.outcome = Outcome::Stuck;
        e.detail = "needs you: allow Bash(rm -rf target)?".into();
        let s = Source {
            entry: &e,
            item: None,
            items: &[],
            repo: None,
            live: None,
            busy: true,
        };
        let got = moves(&[s]);
        assert_eq!(got[0].kind, MoveKind::Answer);
        assert_eq!(got[0].text, "answer: allow Bash(rm -rf target)?");
        e.detail = "needs you: Permission: Bash npm run build".into();
        let s = Source {
            entry: &e,
            item: None,
            items: &[],
            repo: None,
            live: None,
            busy: true,
        };
        assert_eq!(moves(&[s])[0].text, "answer: allow Bash npm run build?");
    }

    #[test]
    fn an_ended_session_leaves_only_what_a_pr_doc_or_item_still_needs() {
        let mut e = entry("a", 10);
        e.session = None;
        e.pr = Some(PR.into());
        e.work = Some(work(
            Some(Stage::YourReview),
            &["answer: which port?", "check the copy", "merge PR #12"],
        ));
        let got = moves(&[src(&e)]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].kind, MoveKind::Merge);
        assert_eq!(got[0].door, Door::Pr { url: PR.into() });
    }

    #[test]
    fn lanes_follow_the_stage_then_the_outcome() {
        let w = |stage| work(Some(stage), &[]);
        assert_eq!(
            lane(Some(&w(Stage::Building)), Outcome::Done, false),
            Lane::InFlight
        );
        assert_eq!(
            lane(Some(&w(Stage::InPr)), Outcome::Done, false),
            Lane::WaitingOnCi
        );
        assert_eq!(
            lane(Some(&w(Stage::Merged)), Outcome::Waiting, false),
            Lane::Finished
        );
        assert_eq!(
            lane(Some(&w(Stage::Merged)), Outcome::Done, true),
            Lane::InFlight
        );
        let asked = Work {
            side: Some(WorkSide::AskedYou),
            ..work(None, &[])
        };
        assert_eq!(lane(Some(&asked), Outcome::Done, false), Lane::InFlight);
        assert_eq!(lane(None, Outcome::Waiting, false), Lane::WaitingOnCi);
        assert_eq!(lane(None, Outcome::Abandoned, false), Lane::InFlight);
        assert_eq!(lane(None, Outcome::Shipped, false), Lane::Finished);
    }

    #[test]
    fn an_ended_run_is_checked_from_its_log() {
        let run = Run {
            pr: Some(PR.into()),
            work: Some("pr-red".into()),
            wrap: Some(Wrap {
                stage: Some(Stage::YourReview),
                you: vec!["merge PR #12".into()],
                ..Wrap::default()
            }),
            ..Run::default()
        };
        let w = work_of(&run, None, &HashSet::new()).unwrap();
        assert_eq!(w.stage, Some(Stage::InPr));
        assert_eq!(w.marks, vec!["⚠ says merge-ready, CI red".to_string()]);
        let merged: HashSet<String> = [PR.to_string()].into();
        let w = work_of(&run, None, &merged).unwrap();
        assert_eq!(w.stage, Some(Stage::Merged));
    }

    fn running(id: u32, busy: bool, work: Work) -> Running {
        Running {
            id,
            key: format!("k{id}"),
            what: format!("work {id}"),
            busy,
            pr: Some(PR.into()),
            item: None,
            repo: None,
            live: Live {
                work: Some(work),
                fix_ci: false,
                waiting: Vec::new(),
                led: false,
            },
            last_ms: u64::from(id),
        }
    }

    #[test]
    fn what_a_piece_asks_its_orchestrator_is_no_move_but_shipping_it_is() {
        let mut asks = running(1, false, work(None, &["answer: go ahead?", "merge PR #12"]));
        assert_eq!(live(std::slice::from_ref(&asks), &[]).len(), 2);
        asks.live.led = true;
        assert!(live(std::slice::from_ref(&asks), &[]).is_empty());
        asks.item = Some(item(ItemStatus::Open));
        asks.live.work = Some(work(Some(Stage::Merged), &[]));
        assert_eq!(live(&[asks], &[])[0].kind, MoveKind::Ship);
    }

    #[test]
    fn the_inbox_lists_what_finished_sessions_leave_on_you_and_nothing_mid_turn() {
        let merge = work(Some(Stage::YourReview), &["merge PR #12"]);
        let got = live(
            &[running(1, false, merge.clone()), running(2, true, merge)],
            &[],
        );
        assert_eq!(got.len(), 1);
        assert_eq!(
            (got[0].kind, &got[0].door, &got[0].from),
            (
                MoveKind::Merge,
                &Door::Pr { url: PR.into() },
                &vec!["k1".to_string()]
            )
        );
        // Waiting on CI, or all clear: nothing on you.
        let ci = work(Some(Stage::InPr), &[]);
        assert!(live(&[running(3, false, ci)], &[]).is_empty());
    }

    #[test]
    fn the_inbox_asks_to_accept_an_item_an_agent_filed_and_to_ship_a_merged_one() {
        let mut a = running(1, false, work(Some(Stage::Building), &[]));
        a.item = Some(item(ItemStatus::Proposed));
        let mut b = running(2, false, work(Some(Stage::Merged), &[]));
        b.item = Some({
            let mut i = item(ItemStatus::Open);
            (i.id, i.number) = (41, 359);
            i
        });
        let got = live(&[a, b], &[]);
        let said: Vec<_> = got.iter().map(|m| (m.kind, m.text.as_str())).collect();
        assert_eq!(
            said,
            vec![
                (MoveKind::Accept, "accept #358"),
                (MoveKind::Ship, "ship #359")
            ]
        );
        assert_eq!(got[1].door, Door::Item { id: 41 });
    }

    #[test]
    fn red_ci_is_the_queue_s_flag_not_a_move() {
        let mut r = running(1, false, work(Some(Stage::InPr), &["merge PR #12"]));
        r.live.fix_ci = true;
        assert!(live(&[r], &[]).is_empty());
    }

    /// A session that took the next piece while its PR waits on review (#366):
    /// the PR stays yours to merge while it works, and once it rests.
    #[test]
    fn a_pr_left_in_review_stays_a_merge_while_the_session_works_on() {
        let other = "https://github.com/o/r/pull/30";
        let mut r = running(1, true, work(Some(Stage::Building), &[]));
        r.pr = None;
        r.live.waiting = vec![other.into()];
        let got = live(&[r.clone()], &[]);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].kind, MoveKind::Merge);
        assert_eq!(got[0].text, "merge PR #30");
        assert_eq!(got[0].door, Door::Pr { url: other.into() });
        // Resting, with its own PR green too: both, once each.
        r.busy = false;
        r.pr = Some(PR.into());
        r.live.work = Some(work(Some(Stage::YourReview), &["merge PR #12"]));
        let got: Vec<String> = live(&[r], &[]).into_iter().map(|m| m.text).collect();
        assert_eq!(got, ["merge PR #12", "merge PR #30"]);
    }
}
