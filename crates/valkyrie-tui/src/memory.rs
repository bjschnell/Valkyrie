//! Memory's own tabs (TUI redesign T4b, backlog #269): Decisions and Skills,
//! beside Docs and Wiki (`g m`, then `[ ]`). Decisions has what's up for
//! review on top, `a`/`d` answering it (`e` rewrites it in your editor, then
//! accepts; `z` takes the last answer back), then every accepted one grouped by kind;
//! Skills the accepted procedures; Lessons the retro's lessons on past-session
//! moments (ADR-0025, #425), `x` twice forgetting one. A selected row's
//! text shows beside the list on a wide screen; `↩` reads it in full. A policy
//! you keep overriding says so on its row, and its text quotes what you said
//! instead, beside `e` to reword it (backlog #309). Check-up is the queue of
//! accepted decisions with their evidence, what needs a look first (backlog
//! #550): `a` keeps one, `e` rewords it, `x` retires it, `p` pins it, and `A`
//! keeps every one in its group when that's "Due for a check" (past its review
//! date, nothing else) or "No evidence either way".

use crate::markdown;
use crate::next_key;
use crate::search::{Search, Searched};
use crate::theme::Theme;
use ratatui::style::{self, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};
use std::path::{Path, PathBuf};
use valkyrie_proto::{
    CardGroup, Decision, DecisionCard, DecisionKind, DecisionStatus, Label, Lesson,
    PolicyOverrides, ReviewAction,
};

/// The user scope's root: habits that hold in every project.
const USER_SCOPE: &str = "~user";

/// Memory's tabs that this page draws; Docs and Wiki are pages of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tab {
    Decisions,
    /// Check-up: the accepted decisions with their evidence, to keep, reword or retire.
    Review,
    Skills,
    Lessons,
}

/// What a key on the page asks the app to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Do {
    Close,
    /// Accept (or reject) the proposal at this index of the pushed proposals.
    Review {
        index: usize,
        accept: bool,
    },
    /// Open the proposal at this index in your editor, to accept what you write.
    Edit {
        index: usize,
    },
    /// Open an accepted policy in your editor, to reword it in place.
    Reword(Box<Decision>),
    /// Take back the last answer given here (`Page::undo`).
    Undo,
    /// Keep, retire, pin or unpin an accepted decision from Check-up.
    Act {
        project: PathBuf,
        id: u32,
        title: String,
        seen: u64,
        action: ReviewAction,
    },
    /// Keep every card of a batched group: (project, id, seen).
    KeepAll(Vec<(PathBuf, u32, u64)>),
    /// Forget the lesson on `moment` in `project` (`valk sessions forget`).
    Forget {
        project: PathBuf,
        moment: String,
    },
    /// A line for the status bar.
    Say(String),
}

/// What `z` takes back: the last answer given on this page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Undo {
    pub(crate) project: PathBuf,
    pub(crate) id: u32,
    pub(crate) title: String,
    /// Its `updated` once answered: the undo is refused if it changed since.
    pub(crate) seen: u64,
    pub(crate) how: Reverse,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reverse {
    /// An accept or a reject: proposed again, with this wording when you
    /// rewrote it on the way in (`e`). A retire: in use again.
    Reopen(Option<Wording>),
}

/// A decision's words, as `e` edits them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Wording {
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) kind: DecisionKind,
    /// `None` for a habit, which has no scope.
    pub(crate) scope: Option<Vec<String>>,
}

impl Wording {
    pub(crate) fn of(d: &Decision) -> Self {
        Self {
            title: d.title.clone(),
            body: d.body.clone(),
            kind: d.kind,
            scope: (!is_habit(d)).then(|| d.scope.clone()),
        }
    }

    /// The file your editor opens: its kind and where it applies over a `---`,
    /// then the title as a heading and the body.
    pub(crate) fn text(&self) -> String {
        let mut out = format!("kind: {}\n", self.kind.as_str());
        if let Some(scope) = &self.scope {
            out.push_str(&format!("scope: {}\n", scope.join(" ")));
        }
        out.push_str(&format!("---\n# {}\n\n{}", self.title, self.body));
        if !self.body.ends_with('\n') {
            out.push('\n');
        }
        out
    }

    /// Reads back what `text` wrote, as edited. A habit's scope stays `None`
    /// whatever the file says; dropping the `scope:` line leaves it as it was.
    pub(crate) fn parse(text: &str, habit: bool) -> Result<Self, String> {
        let kinds = || {
            DecisionKind::ALL
                .iter()
                .map(|k| k.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        // An editor that saves CRLF lines.
        let text = &text.replace("\r\n", "\n");
        let (head, rest) = text
            .split_once("\n---\n")
            .or_else(|| text.strip_prefix("---\n").map(|r| ("", r)))
            .ok_or("no `---` line between the kind and the title")?;
        let mut kind = None;
        let mut scope = None;
        for line in head.lines().map(str::trim).filter(|l| !l.is_empty()) {
            match line.split_once(':') {
                Some(("kind", v)) => {
                    let v = v.trim();
                    kind = Some(
                        DecisionKind::parse(v)
                            .ok_or_else(|| format!("no kind `{v}`: it's one of {}", kinds()))?,
                    );
                }
                Some(("scope", v)) => {
                    scope = Some(
                        v.split([' ', ','])
                            .filter(|g| !g.is_empty())
                            .map(String::from)
                            .collect(),
                    );
                }
                _ => return Err(format!("`{line}` isn't `kind:` or `scope:`")),
            }
        }
        let kind = kind.ok_or_else(|| format!("no `kind:` line: it's one of {}", kinds()))?;
        let rest = rest.trim_start_matches(['\n', '\r']);
        let (first, body) = rest.split_once('\n').unwrap_or((rest, ""));
        let title = first
            .strip_prefix('#')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .ok_or("no title: the line after `---` is `# ` and the title")?;
        Ok(Self {
            title: title.to_string(),
            body: body.trim().to_string(),
            kind,
            scope: if habit { None } else { scope },
        })
    }
}

/// A habit: it holds in every project, so it has no scope.
pub(crate) fn is_habit(d: &Decision) -> bool {
    d.project.as_os_str() == USER_SCOPE
}

/// What the cursor is on, by identity, so it stays on the same thing when a
/// push reorders the list (else `a` could accept another proposal).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Anchor {
    Review(std::path::PathBuf, u32),
    Decision(std::path::PathBuf, u32),
    /// A lesson, by its project and the failed call it labels.
    Lesson(std::path::PathBuf, String),
}

/// How far reading may scroll; drawing keeps it to the text's length.
const SCROLL_MAX: usize = 10_000;

/// A row of a tab: a group's label, or one thing in it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Head(String, usize),
    /// A proposal, by its index among the pushed proposals.
    Review(usize),
    Decision(usize),
    Lesson(usize),
    /// A card of the review queue, by its index among the cards.
    Card(usize),
}

#[derive(Debug)]
pub(crate) struct Page {
    pub(crate) tab: Tab,
    pub(crate) decisions: Option<Vec<Decision>>,
    /// The retro's lessons, newest first; `None` until the daemon answers.
    lessons: Option<Vec<Lesson>>,
    /// Why the lessons couldn't be read, while the decisions could.
    lessons_failed: Option<String>,
    /// The lesson `x` was pressed on once: a second `x` forgets it.
    armed: Option<Anchor>,
    /// The policies that kept going lately, with their overrides; empty until
    /// the daemon answers (an older daemon never does).
    overrides: Vec<PolicyOverrides>,
    /// The review queue, in the daemon's order; `None` until it answers.
    cards: Option<Vec<DecisionCard>>,
    /// Why the queue couldn't be read, while the decisions could.
    cards_failed: Option<String>,
    failed: Option<String>,
    /// Index among the selectable rows (not the labels); `anchor` wins when
    /// the thing it names is still listed.
    cursor: usize,
    anchor: Option<Anchor>,
    /// Reading the selected row in full, scrolled this far.
    reading: Option<usize>,
    /// The last answer given here, which `z` takes back.
    pub(crate) undo: Option<Undo>,
    /// `/`: rows whose words have every word typed.
    pub(crate) search: Search,
    /// Where the rows were drawn, for a click (backlog #281).
    pub(crate) hits: crate::RowHits,
}

impl Page {
    pub(crate) fn new(tab: Tab) -> Self {
        Page {
            tab,
            decisions: None,
            lessons: None,
            lessons_failed: None,
            armed: None,
            overrides: Vec::new(),
            cards: None,
            cards_failed: None,
            failed: None,
            cursor: 0,
            anchor: None,
            reading: None,
            undo: None,
            search: Search::default(),
            hits: crate::RowHits::default(),
        }
    }

    /// On the list, nothing read in full: where section keys are the app's.
    pub(crate) fn at_list(&self) -> bool {
        self.reading.is_none() && !self.search.typing
    }

    /// What the daemon said: every project's decisions, or why not.
    pub(crate) fn loaded(&mut self, got: Result<Vec<Decision>, String>) {
        match got {
            Ok(decisions) => {
                self.decisions = Some(decisions);
                self.failed = None;
            }
            Err(e) => self.failed = Some(e),
        }
    }

    /// The retro's lessons in every project, or why not. Failing keeps what
    /// was there.
    pub(crate) fn lessons_loaded(&mut self, got: Result<Vec<Lesson>, String>) {
        match got {
            Ok(lessons) => {
                self.lessons = Some(lessons);
                self.lessons_failed = None;
            }
            Err(e) => self.lessons_failed = Some(e),
        }
    }

    /// The review queue, or why not. Failing keeps what was there.
    pub(crate) fn cards_loaded(&mut self, got: Result<Vec<DecisionCard>, String>) {
        match got {
            Ok(cards) => {
                self.cards = Some(cards);
                self.cards_failed = None;
            }
            Err(e) => self.cards_failed = Some(e),
        }
    }

    fn card(&self, i: usize) -> Option<&DecisionCard> {
        self.cards.as_ref()?.get(i)
    }

    fn lesson(&self, i: usize) -> Option<&Lesson> {
        self.lessons.as_ref()?.get(i)
    }

    /// The daemon's override tallies. Failing keeps what was there: they only
    /// add to what the page shows.
    pub(crate) fn overrides_loaded(&mut self, got: Result<Vec<PolicyOverrides>, String>) {
        if let Ok(overrides) = got {
            self.overrides = overrides;
        }
    }

    /// An accepted policy's overrides, if it kept going lately.
    fn overrides_of(&self, d: &Decision) -> Option<&PolicyOverrides> {
        if d.kind != DecisionKind::Policy || d.status != DecisionStatus::Active {
            return None;
        }
        self.overrides
            .iter()
            .find(|o| o.id == d.id && o.project == d.project)
    }

    /// The accepted policy a row is, which `e` rewords.
    fn policy_at(&self, row: Option<&Row>) -> Option<&Decision> {
        let Some(Row::Decision(i)) = row else {
            return None;
        };
        self.decisions
            .as_ref()?
            .get(*i)
            .filter(|d| d.kind == DecisionKind::Policy && d.status == DecisionStatus::Active)
    }

    /// How many each tab holds, for the strip: `Decisions 24 · Skills 4`.
    pub(crate) fn count(&self, tab: Tab, proposals: &[Decision]) -> Option<usize> {
        match tab {
            Tab::Lessons => self.lessons.as_ref().map(|_| ())?,
            // What needs a look, not the whole queue: the rest can wait.
            Tab::Review => {
                return Some(
                    self.cards
                        .as_ref()?
                        .iter()
                        .filter(|c| c.group == CardGroup::Look)
                        .count(),
                );
            }
            _ => self.decisions.as_ref().map(|_| ())?,
        }
        Some(
            self.rows(tab, proposals)
                .iter()
                .filter(|r| !matches!(r, Row::Head(..)))
                .count(),
        )
    }

    fn accepted(&self) -> impl Iterator<Item = (usize, &Decision)> {
        self.decisions
            .iter()
            .flatten()
            .enumerate()
            .filter(|(_, d)| d.status == DecisionStatus::Active)
    }

    /// A tab's rows in the order drawn, as far as `/` leaves them: each group's
    /// label counts what's left in it, and one with nothing left goes.
    fn rows(&self, tab: Tab, proposals: &[Decision]) -> Vec<Row> {
        let rows = self.all_rows(tab, proposals);
        if self.search.query.trim().is_empty() {
            return rows;
        }
        let mut out = Vec::new();
        let mut head: Option<(String, usize)> = None;
        for row in rows {
            match row {
                Row::Head(label, _) => {
                    Self::close_group(&mut out, head.take());
                    head = Some((label, out.len()));
                }
                row if self.search.matches(&self.said(&row, proposals)) => out.push(row),
                _ => {}
            }
        }
        Self::close_group(&mut out, head);
        out
    }

    /// Puts a group's label in front of what it kept, counted, or nothing.
    fn close_group(out: &mut Vec<Row>, head: Option<(String, usize)>) {
        if let Some((label, from)) = head {
            let n = out.len() - from;
            if n > 0 {
                out.insert(from, Row::Head(label, n));
            }
        }
    }

    /// What `/` matches a row by: its title, kind and repository (a lesson:
    /// its text, repository and session).
    fn said(&self, row: &Row, proposals: &[Decision]) -> String {
        if let Row::Card(i) = *row {
            return self
                .card(i)
                .map(|c| {
                    let d = &c.decision;
                    format!("{} {} {}", d.title, d.kind.as_str(), repo_name(&d.project))
                })
                .unwrap_or_default();
        }
        if let Row::Lesson(i) = *row {
            return self
                .lesson(i)
                .map(|l| {
                    format!(
                        "{} {} {}",
                        l.label.text,
                        repo_name(&l.project),
                        l.label.session
                    )
                })
                .unwrap_or_default();
        }
        let decision = match *row {
            Row::Review(i) => proposals.get(i),
            Row::Decision(i) => self.decisions.as_ref().and_then(|d| d.get(i)),
            _ => None,
        };
        decision
            .map(|d| format!("{} {} {}", d.title, d.kind.as_str(), repo_name(&d.project)))
            .unwrap_or_default()
    }

    /// A tab's rows in the order drawn. Decisions: To review, then the accepted
    /// by kind, your habits last. Skills: by repository.
    fn all_rows(&self, tab: Tab, proposals: &[Decision]) -> Vec<Row> {
        let mut rows = Vec::new();
        match tab {
            Tab::Decisions => {
                if !proposals.is_empty() {
                    rows.push(Row::Head("To review".into(), proposals.len()));
                    rows.extend((0..proposals.len()).map(Row::Review));
                }
                // Each kind's group, your habits (the user scope, any kind) last.
                let groups = [
                    ("Constraints", Some(DecisionKind::Constraint)),
                    ("Gotchas", Some(DecisionKind::Gotcha)),
                    ("Decisions", Some(DecisionKind::Decision)),
                    ("Patterns", Some(DecisionKind::Pattern)),
                    ("Fixes", Some(DecisionKind::Fix)),
                    ("Policies", Some(DecisionKind::Policy)),
                    ("Your habits", None),
                ];
                for (label, kind) in groups {
                    let these: Vec<usize> = self
                        .accepted()
                        .filter(|(_, d)| {
                            let habit = d.project.as_os_str() == USER_SCOPE;
                            d.kind != DecisionKind::Skill
                                && match kind {
                                    Some(kind) => !habit && d.kind == kind,
                                    None => habit,
                                }
                        })
                        .map(|(i, _)| i)
                        .collect();
                    if these.is_empty() {
                        continue;
                    }
                    rows.push(Row::Head(label.into(), these.len()));
                    rows.extend(these.into_iter().map(Row::Decision));
                }
            }
            Tab::Review => {
                let cards = self.cards.iter().flatten().enumerate();
                for (label, group) in [
                    ("Needs a look", CardGroup::Look),
                    ("Due for a check", CardGroup::Due),
                    ("Working", CardGroup::Working),
                    ("No evidence either way", CardGroup::Quiet),
                ] {
                    let these: Vec<usize> = cards
                        .clone()
                        .filter(|(_, c)| c.group == group)
                        .map(|(i, _)| i)
                        .collect();
                    if these.is_empty() {
                        continue;
                    }
                    rows.push(Row::Head(label.into(), these.len()));
                    rows.extend(these.into_iter().map(Row::Card));
                }
            }
            Tab::Skills => {
                let skills: Vec<(usize, &Path)> = self
                    .accepted()
                    .filter(|(_, d)| d.kind == DecisionKind::Skill)
                    .map(|(i, d)| (i, d.project.as_path()))
                    .collect();
                by_repo(&mut rows, &skills, Row::Decision);
            }
            Tab::Lessons => {
                let lessons: Vec<(usize, &Path)> = self
                    .lessons
                    .iter()
                    .flatten()
                    .enumerate()
                    .map(|(i, l)| (i, l.project.as_path()))
                    .collect();
                by_repo(&mut rows, &lessons, Row::Lesson);
            }
        }
        rows
    }

    /// Every project's decisions again, after a review.
    pub(crate) fn decisions_loaded(&mut self, got: Result<Vec<Decision>, String>) {
        match got {
            Ok(decisions) => {
                self.decisions = Some(decisions);
                self.failed = None;
            }
            Err(e) => self.failed = Some(e),
        }
    }

    fn anchor_of(&self, row: &Row, proposals: &[Decision]) -> Option<Anchor> {
        Some(match *row {
            Row::Review(i) => {
                let d = proposals.get(i)?;
                Anchor::Review(d.project.clone(), d.id)
            }
            Row::Decision(i) => {
                let d = self.decisions.as_ref()?.get(i)?;
                Anchor::Decision(d.project.clone(), d.id)
            }
            Row::Lesson(i) => {
                let l = self.lesson(i)?;
                Anchor::Lesson(l.project.clone(), l.label.call.clone())
            }
            Row::Card(i) => {
                let d = &self.card(i)?.decision;
                Anchor::Decision(d.project.clone(), d.id)
            }
            Row::Head(..) => return None,
        })
    }

    /// The cursor's place among `picks`: where its anchor is now, else where it
    /// was (the next row, once a reviewed proposal leaves).
    fn place(&self, picks: &[Row], proposals: &[Decision]) -> usize {
        self.anchor
            .as_ref()
            .and_then(|a| {
                picks
                    .iter()
                    .position(|r| self.anchor_of(r, proposals).as_ref() == Some(a))
            })
            .unwrap_or(self.cursor)
            .min(picks.len().saturating_sub(1))
    }

    fn picks(&self, proposals: &[Decision]) -> Vec<Row> {
        self.rows(self.tab, proposals)
            .into_iter()
            .filter(|r| !matches!(r, Row::Head(..)))
            .collect()
    }

    /// Keys while the page is open. List: j/k pick, ↩ reads in full, `a`/`d`
    /// accept or reject a proposal, `e` rewrites it then accepts (an accepted
    /// policy: rewords it in place), `z` takes the
    /// last answer back, `x` twice forgets a lesson, `/` searches, Esc or `q` closes. Reading:
    /// j/k and PgUp/PgDn scroll, Esc back to the list; `a`, `d`, `e` and `z`
    /// act on the row being read as they do in the list.
    pub(crate) fn keys(&mut self, mut bytes: &[u8], proposals: &[Decision]) -> Vec<Do> {
        let mut out = Vec::new();
        let picks = self.picks(proposals);
        let n = picks.len();
        self.cursor = self.place(&picks, proposals);
        while !bytes.is_empty() {
            let key = next_key(bytes);
            let whole = key.len() == bytes.len();
            bytes = &bytes[key.len()..];
            if let Some(scroll) = &mut self.reading {
                match key {
                    b"\x1b" if whole => self.reading = None,
                    b"q" => self.reading = None,
                    [0x03] => out.push(Do::Close),
                    b"k" | b"\x1b[A" | b"\x1bOA" => *scroll = scroll.saturating_sub(1),
                    b"j" | b"\x1b[B" | b"\x1bOB" => *scroll = (*scroll + 1).min(SCROLL_MAX),
                    b"\x1b[5~" => *scroll = scroll.saturating_sub(20),
                    b"\x1b[6~" | b" " => *scroll = (*scroll + 20).min(SCROLL_MAX),
                    b"g" | b"\x1b[H" | b"\x1b[1~" => *scroll = 0,
                    _ => {}
                }
                // The row's own keys go on to the list's handling below.
                if !matches!(key, b"a" | b"d" | b"e" | b"z" | b"x" | b"p" | b"A") {
                    continue;
                }
            }
            let searching = self.search.typing;
            match self.search.key(key, whole) {
                Searched::No => {}
                // The search ended: the rest of the read would act on rows
                // picked before it narrowed them.
                _ if searching && !self.search.typing => break,
                Searched::Kept => continue,
                Searched::Changed => {
                    self.cursor = 0;
                    self.anchor = None;
                    continue;
                }
            }
            // Any other key takes back a first `x`.
            let armed = self.armed.take();
            match key {
                b"\x1b" if whole => out.push(Do::Close),
                b"q" | [0x03] => out.push(Do::Close),
                b"k" | b"\x1b[A" | b"\x1bOA" => self.cursor = self.cursor.saturating_sub(1),
                b"j" | b"\x1b[B" | b"\x1bOB" => {
                    self.cursor = (self.cursor + 1).min(n.saturating_sub(1))
                }
                b"g" | b"\x1b[H" | b"\x1b[1~" => self.cursor = 0,
                b"G" | b"\x1b[F" | b"\x1b[4~" => self.cursor = n.saturating_sub(1),
                b"\r" | b"\n" if n > 0 => self.reading = Some(0),
                b"a" | b"e" | b"p" if matches!(picks.get(self.cursor), Some(Row::Card(_))) => {
                    let Some(Row::Card(i)) = picks.get(self.cursor) else {
                        continue;
                    };
                    let Some(d) = self.card(*i).map(|c| &c.decision) else {
                        continue;
                    };
                    if key == b"p" && !pinnable(d) {
                        continue;
                    }
                    out.push(match key {
                        b"e" => Do::Reword(Box::new(d.clone())),
                        _ => Do::Act {
                            project: d.project.clone(),
                            id: d.id,
                            title: d.title.clone(),
                            seen: d.updated,
                            action: match (key, d.pinned) {
                                (b"a", _) => ReviewAction::Confirm,
                                (_, false) => ReviewAction::Pin,
                                (_, true) => ReviewAction::Unpin,
                            },
                        },
                    });
                    break;
                }
                b"A" if self.tab == Tab::Review => {
                    // The selected card's group, when it's one kept at once:
                    // its cards as listed, so a search narrows what's kept.
                    let group = match picks.get(self.cursor) {
                        Some(Row::Card(i)) => self.card(*i).map(|c| c.group),
                        _ => None,
                    }
                    .filter(|g| batched(*g));
                    let quiet: Vec<(PathBuf, u32, u64)> = picks
                        .iter()
                        .filter_map(|r| match r {
                            Row::Card(i) => self.card(*i),
                            _ => None,
                        })
                        .filter(|c| Some(c.group) == group)
                        .map(|c| {
                            (
                                c.decision.project.clone(),
                                c.decision.id,
                                c.decision.updated,
                            )
                        })
                        .collect();
                    if !quiet.is_empty() {
                        out.push(Do::KeepAll(quiet));
                        break;
                    }
                }
                b"a" | b"d" => {
                    if let Some(Row::Review(index)) = picks.get(self.cursor) {
                        out.push(Do::Review {
                            index: *index,
                            accept: key == b"a",
                        });
                        // One answer a read: the list changes under the next key.
                        break;
                    }
                }
                b"e" => {
                    if let Some(Row::Review(index)) = picks.get(self.cursor) {
                        out.push(Do::Edit { index: *index });
                        break;
                    }
                    if let Some(d) = self.policy_at(picks.get(self.cursor)) {
                        out.push(Do::Reword(Box::new(d.clone())));
                        break;
                    }
                }
                b"z" => {
                    out.push(Do::Undo);
                    break;
                }
                b"x" if matches!(picks.get(self.cursor), Some(Row::Card(_))) => {
                    let Some(row @ Row::Card(i)) = picks.get(self.cursor) else {
                        continue;
                    };
                    let (Some(d), here) = (
                        self.card(*i).map(|c| c.decision.clone()),
                        self.anchor_of(row, proposals),
                    ) else {
                        continue;
                    };
                    if armed.is_some() && armed == here {
                        out.push(Do::Act {
                            project: d.project,
                            id: d.id,
                            title: d.title,
                            seen: d.updated,
                            action: ReviewAction::Retire,
                        });
                        break;
                    }
                    let said = format!(
                        "x again retires #{} “{}”; z brings it back",
                        d.id,
                        crate::fit(&d.title, 40)
                    );
                    self.armed = here;
                    out.push(Do::Say(said));
                }
                b"x" => {
                    let Some(row @ Row::Lesson(i)) = picks.get(self.cursor) else {
                        continue;
                    };
                    let (Some(l), here) = (self.lesson(*i), self.anchor_of(row, proposals)) else {
                        continue;
                    };
                    if armed.is_some() && armed == here {
                        out.push(Do::Forget {
                            project: l.project.clone(),
                            moment: format!("{}:{}", l.label.conversation, l.label.call),
                        });
                        break;
                    }
                    let said = format!(
                        "x again forgets “{}” for good",
                        crate::fit(first_line(&l.label.text), 40)
                    );
                    self.armed = here;
                    out.push(Do::Say(said));
                }
                _ => {}
            }
        }
        if out.iter().any(|d| !matches!(d, Do::Say(_))) {
            // An answer changes the row under the reader: back to the list.
            self.reading = None;
        }
        self.anchor = picks
            .get(self.cursor)
            .and_then(|r| self.anchor_of(r, proposals));
        out
    }

    /// The selected row's text: title, what it is and where it came from, then
    /// the body as markdown.
    fn detail(
        &self,
        row: &Row,
        proposals: &[Decision],
        width: u16,
        t: &Theme,
    ) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        if let Row::Lesson(i) = *row
            && let Some(l) = self.lesson(i)
        {
            return lesson_detail(l, width, t);
        }
        if let Row::Card(i) = *row
            && let Some(c) = self.card(i)
        {
            return card_detail(c, width, t);
        }
        let decision = match *row {
            Row::Review(i) => proposals.get(i),
            Row::Decision(i) => self.decisions.as_ref().and_then(|d| d.get(i)),
            _ => None,
        };
        if let Some(d) = decision {
            lines.push(Line::from(d.title.clone().fg(t.fg).bold()));
            let mut about = format!("{} · {}", d.kind.as_str(), repo_name(&d.project));
            if !d.scope.is_empty() {
                about.push_str(&format!(" · applies to {}", d.scope.join(", ")));
            }
            lines.push(Line::from(about.fg(t.muted)));
            let from = match &d.provenance.session {
                Some(session) => format!("came up in “{session}”, by {}", d.provenance.by),
                None => format!("by {}", d.provenance.by),
            };
            lines.push(Line::from(from.fg(t.muted)));
            if matches!(row, Row::Decision(_)) {
                lines.extend(self.instead(d, width, t));
            }
            if matches!(row, Row::Review(_)) {
                let mut keys = vec!["a".fg(t.accent).bold(), " accept · ".fg(t.dim())];
                // A flagged decision or a proposed scope is in use already.
                if d.status == DecisionStatus::Proposed {
                    keys.extend(["e".fg(t.accent).bold(), " edit, then accept · ".fg(t.dim())]);
                }
                keys.extend(["d".fg(t.accent).bold(), " reject".fg(t.dim())]);
                if self.undo.is_some() {
                    keys.extend([
                        " · ".fg(t.dim()),
                        "z".fg(t.accent).bold(),
                        " undo".fg(t.dim()),
                    ]);
                }
                lines.push(Line::from(keys));
            }
            lines.push(Line::default());
            lines.extend(markdown::render(&d.body, width, t).lines);
        }
        lines
    }

    /// An accepted policy's overrides since it was accepted: the tally, then
    /// what you said instead, newest first, each quoted under where and when,
    /// and `e` to reword it on that evidence (backlog #309). Nothing for a
    /// policy that hasn't kept going lately.
    fn instead(&self, d: &Decision, width: u16, t: &Theme) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        if d.kind != DecisionKind::Policy || d.status != DecisionStatus::Active {
            return lines;
        }
        if let Some(o) = self.overrides_of(d) {
            let tally = format!(
                "overridden in {} of the {} sessions it kept going since it was accepted",
                o.overridden, o.blocked
            );
            lines.push(Line::default());
            lines.push(Line::from(match o.flagged {
                true => tally.fg(t.needs),
                false => tally.fg(t.muted),
            }));
            if !o.said.is_empty() {
                lines.push(Line::from(
                    "what you said instead, newest first:".fg(t.muted),
                ));
            }
            let tz = jiff::tz::TimeZone::system();
            let room = usize::from(width).saturating_sub(4).max(10);
            for said in &o.said {
                lines.push(Line::from(
                    format!("  {}", said_where(said, &tz)).fg(t.muted),
                ));
                lines.push(Line::from(
                    format!("  “{}”", crate::fit(&said.said, room)).fg(t.fg),
                ));
            }
            let rest = match (o.older, o.unsaid) {
                (0, 0) => None,
                (n, 0) => Some(format!("… and {n} older")),
                (0, u) => Some(format!("{u} where what you said wasn't recorded")),
                (n, u) => Some(format!(
                    "… and {n} older, and {u} where what you said wasn't recorded"
                )),
            };
            lines.extend(rest.map(|r| Line::from(format!("  {r}").fg(t.muted))));
        }
        lines.push(Line::from(vec![
            "e".fg(t.accent).bold(),
            " reword it".fg(t.dim()),
        ]));
        lines
    }

    /// A row as listed: a marker, its title, then its kind and repository as faint
    /// words.
    fn line(&self, row: &Row, proposals: &[Decision], width: usize, t: &Theme) -> Line<'static> {
        let fit = crate::fit;
        // A policy you keep overriding: its state, as a word in the ask color.
        let mut flagged = false;
        // A lesson whose files changed under it: `stale`, in the same color.
        let mut stale = false;
        // A review card's strongest evidence, in the same color.
        let mut state_word: Option<&'static str> = None;
        let (mark, title, words) = match *row {
            Row::Head(ref label, n) => {
                return Line::from(vec![
                    format!(" {label} ").fg(t.dim()).bold(),
                    n.to_string().fg(t.dim()),
                ]);
            }
            Row::Review(i) => {
                let d = &proposals[i];
                (
                    "■".fg(t.accent),
                    d.title.clone(),
                    format!("{} · {}", d.kind.as_str(), repo_name(&d.project)),
                )
            }
            Row::Decision(i) => {
                let d = &self.decisions.as_ref().expect("listed")[i];
                // Its heading says the kind, but not for a habit, which can be any.
                let words = match self.tab {
                    Tab::Decisions if d.project.as_os_str() == USER_SCOPE => {
                        format!("{} · {}", d.kind.as_str(), repo_name(&d.project))
                    }
                    _ => repo_name(&d.project),
                };
                flagged = self.overrides_of(d).is_some_and(|o| o.flagged);
                (" ".into(), d.title.clone(), words)
            }
            Row::Card(i) => {
                let c = &self.cards.as_ref().expect("listed")[i];
                state_word = card_state(c);
                let d = &c.decision;
                (
                    " ".into(),
                    d.title.clone(),
                    format!("{} · {}", d.kind.as_str(), repo_name(&d.project)),
                )
            }
            Row::Lesson(i) => {
                let l = &self.lessons.as_ref().expect("listed")[i];
                stale = l.stale.is_some();
                let words = session_of(&l.label).unwrap_or_else(|| short_moment(&l.label));
                (" ".into(), first_line(&l.label.text).to_string(), words)
            }
        };
        const OVERRIDDEN: &str = "overridden · ";
        const STALE: &str = "stale · ";
        let state = if flagged {
            OVERRIDDEN.chars().count()
        } else if stale {
            STALE.chars().count()
        } else if let Some(w) = state_word {
            w.chars().count() + 3
        } else {
            0
        };
        let room = width.saturating_sub(words.chars().count() + state + 6);
        let title = fit(&title, room);
        let pad = room.saturating_sub(unicode_width::UnicodeWidthStr::width(title.as_str()));
        let mut spans = vec![
            " ".into(),
            mark,
            " ".into(),
            title.fg(t.fg),
            " ".repeat(pad + 2).into(),
        ];
        if flagged {
            spans.push("overridden".fg(t.needs));
            spans.push(" · ".fg(t.muted));
        }
        if stale {
            spans.push("stale".fg(t.needs));
            spans.push(" · ".fg(t.muted));
        }
        if let Some(w) = state_word {
            spans.push(w.fg(t.needs));
            spans.push(" · ".fg(t.muted));
        }
        spans.push(words.fg(t.muted));
        Line::from(spans)
    }

    pub(crate) fn draw(&self, frame: &mut ratatui::Frame, proposals: &[Decision], t: &Theme) {
        let area = frame.area();
        let rect = crate::section_rect(area);
        frame.render_widget(Clear, rect);
        // Reading in full or typing a search: no rows to click.
        self.hits.clear();
        let hint = |k: &'static str, w: &'static str| [k.fg(t.accent).bold(), w.fg(t.muted)];
        let picks = self.picks(proposals);
        let cursor = self.place(&picks, proposals);
        let here = picks.get(cursor).cloned();
        let on_review = matches!(here, Some(Row::Review(_)));
        // The row's own keys, which act in the list and while reading it.
        let proposed = matches!(here, Some(Row::Review(i))
            if proposals.get(i).is_some_and(|d| d.status == DecisionStatus::Proposed));
        let policy = self.policy_at(here.as_ref());
        let flagged = policy.is_some_and(|d| self.overrides_of(d).is_some_and(|o| o.flagged));
        let card = match here {
            Some(Row::Card(i)) => self.card(i),
            _ => None,
        };
        let row_keys: Vec<[Span; 2]> = if let Some(c) = card {
            // Keep first: what most cards want. The batched ones can go at once.
            let mut keys = vec![hint(" a ", "keep ")];
            if batched(c.group) {
                keys.push(hint(" A ", "keep all "));
            } else {
                keys.push(hint(" e ", "reword "));
            }
            keys.push(hint(" x ", "retire "));
            if pinnable(&c.decision) {
                keys.push(match c.decision.pinned {
                    true => hint(" p ", "unpin "),
                    false => hint(" p ", "pin "),
                });
            }
            keys
        } else if on_review {
            let mut keys = vec![hint(" a ", "accept ")];
            if proposed {
                keys.push(hint(" e ", "edit "));
            }
            keys.push(hint(" d ", "reject "));
            keys
        } else if policy.is_some() {
            vec![hint(" e ", "reword ")]
        } else if matches!(here, Some(Row::Lesson(_))) {
            vec![hint(" x ", "forget ")]
        } else {
            Vec::new()
        };
        let hints: Vec<Span> = if self.reading.is_some() {
            // At most five: undo (z) still works here, unlisted.
            let mut hints = row_keys;
            hints.push(hint(" ↑↓ ", "scroll "));
            hints.push(hint(" esc ", "back "));
            hints.concat()
        } else if self.search.typing {
            [hint(" ↩ ", "keep "), hint(" esc ", "clear ")].concat()
        } else {
            let read = hint(" ↩ ", "read ");
            let undo = self.undo.is_some().then(|| hint(" z ", "undo "));
            let mut hints = row_keys;
            if card.is_some() {
                // Five at most: undo (z) and search (/) still work, unlisted.
                hints.push(read);
            } else if on_review {
                hints.extend(undo);
                hints.push(read);
            } else {
                // A policy you keep overriding: rewording it is the thing to do.
                match flagged {
                    true => hints.push(read),
                    false => hints.insert(0, read),
                }
                hints.extend(undo);
                hints.push(hint(" / ", "search "));
            }
            hints.concat()
        };
        let around = if self.reading.is_some() || self.search.typing {
            ""
        } else {
            "[ ] tab · j/k move"
        };
        let title = match self.tab {
            Tab::Decisions => " Decisions ",
            Tab::Review => " Check-up ",
            Tab::Skills => " Skills ",
            Tab::Lessons => " Lessons ",
        };
        let block = crate::section_block(t)
            .title(title.fg(t.fg).bold())
            .title_bottom(
                crate::page_footer(hints, around, rect.width.saturating_sub(2), t).left_aligned(),
            );
        let inner = block.inner(rect);
        frame.render_widget(block, rect);

        if let (Some(scroll), Some(row)) = (self.reading, &here) {
            let lines = self.detail(row, proposals, inner.width.saturating_sub(2), t);
            let text = Paragraph::new(lines).wrap(Wrap { trim: false });
            let total = text.line_count(inner.width.saturating_sub(2).max(1));
            let scroll = scroll.min(total.saturating_sub(inner.height as usize));
            frame.render_widget(
                text.scroll((scroll as u16, 0))
                    .block(Block::new().padding(ratatui::widgets::Padding::horizontal(1))),
                inner,
            );
            return;
        }

        let (list_area, detail_area) = crate::list_and_detail(frame, inner, t);

        let mut lines: Vec<Line> = vec![match self.search.shown() {
            true => self.search.line(t),
            false => Line::default(),
        }];
        let (loaded, failed) = match self.tab {
            Tab::Lessons => (
                self.lessons.is_some(),
                self.lessons_failed.as_ref().or(self.failed.as_ref()),
            ),
            Tab::Review => (self.cards.is_some(), self.cards_failed.as_ref()),
            _ => (self.decisions.is_some(), self.failed.as_ref()),
        };
        match (loaded, failed) {
            (_, Some(e)) if self.tab == Tab::Review => lines.push(
                format!(" Couldn't load the check-up: {e} · trying again")
                    .fg(t.blocked)
                    .into(),
            ),
            (_, Some(e)) if self.tab == Tab::Lessons => lines.push(
                format!(" Couldn't load the lessons: {e} · trying again")
                    .fg(t.blocked)
                    .into(),
            ),
            (_, Some(e)) => lines.push(
                format!(" Couldn't load memory: {e} · trying again")
                    .fg(t.blocked)
                    .into(),
            ),
            (false, None) => lines.push(" Loading…".fg(t.muted).into()),
            _ if picks.is_empty() && !self.search.query.is_empty() => lines.push(
                format!(" Nothing matches “{}”: esc clears it", self.search.query)
                    .fg(t.muted)
                    .into(),
            ),
            _ if picks.is_empty() => lines.push(
                match self.tab {
                    Tab::Decisions => " Nothing decided yet: agents propose, you review.",
                    Tab::Review => " Nothing accepted yet: what you accept is checked here.",
                    Tab::Skills => " No skills yet: agents propose procedures worth repeating.",
                    Tab::Lessons => {
                        " No lessons yet: the retro writes one on a failure an agent got past."
                    }
                }
                .fg(t.muted)
                .into(),
            ),
            _ => {}
        }
        let width = list_area.width as usize;
        let mut at = 0;
        let mut seen = 0;
        let mut clickable = Vec::new();
        for row in self.rows(self.tab, proposals) {
            if matches!(row, Row::Head(..)) {
                if lines.len() > 1 {
                    lines.push(Line::default());
                }
                lines.push(self.line(&row, proposals, width, t));
                continue;
            }
            let mut line = self.line(&row, proposals, width, t);
            if seen == cursor {
                at = lines.len();
                line.spans[0] = "▌".fg(t.accent);
                let pad = width.saturating_sub(line.width());
                line.spans.push(" ".repeat(pad).into());
                line = t
                    .lift_faint(line)
                    .style(style::Style::new().bg(t.selection));
            }
            clickable.push((lines.len(), seen as isize - cursor as isize));
            seen += 1;
            lines.push(line);
        }
        let room = list_area.height as usize;
        let skip = (at + 1).saturating_sub(room);
        if !self.search.typing {
            self.hits.record(list_area, skip, &clickable);
        }
        frame.render_widget(Paragraph::new(lines).scroll((skip as u16, 0)), list_area);

        if let (Some(area), Some(row)) = (detail_area, &here) {
            let lines = self.detail(row, proposals, area.width.saturating_sub(2), t);
            frame.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .block(Block::new().padding(ratatui::widgets::Padding::new(1, 1, 1, 0))),
                area,
            );
        }
    }
}

/// Where and when an override was: `2026-11-30 · interrupted · valkyrie, session x`.
/// A card's evidence, each a line, in the ask color when it says to look.
/// Empty: nothing either way.
pub(crate) fn evidence(c: &DecisionCard) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    if let Some(o) = &c.overridden {
        out.push((
            format!(
                "overridden in {} of the {} sessions it kept going since",
                o.overridden, o.blocked
            ),
            o.flagged,
        ));
    }
    if !c.restated.is_empty() {
        let n = c.restated.len();
        out.push(match c.restated_flagged {
            true => (
                format!("you said it again in {n} sessions since: it isn't landing"),
                true,
            ),
            false => (
                format!("you said something like it again in {n} session since"),
                false,
            ),
        });
    }
    if c.recurred > 0 {
        out.push((
            format!(
                "the failure it came from happened in {} sessions since",
                c.recurred
            ),
            true,
        ));
    }
    if let Some(churn) = &c.churn {
        out.push((churn.clone(), true));
    }
    // Age, not a sign it fails: in the text color.
    if let Some(why) = &c.past_review {
        out.push((why.clone(), false));
    }
    if let Some(days) = c.unserved {
        out.push((format!("no session got it in {days} days of work"), true));
    }
    out
}

/// Whether pinning means anything for `d`: a constraint is in every block in
/// full already, and a skill, a policy or a habit has no body to put there.
fn pinnable(d: &Decision) -> bool {
    !is_habit(d)
        && !matches!(
            d.kind,
            DecisionKind::Constraint | DecisionKind::Skill | DecisionKind::Policy
        )
}

/// The word a card's row carries for its strongest evidence, if any says to look.
/// Whether a card's group is kept all at once with `A`: age alone, or no
/// evidence either way.
fn batched(g: CardGroup) -> bool {
    matches!(g, CardGroup::Due | CardGroup::Quiet)
}

fn card_state(c: &DecisionCard) -> Option<&'static str> {
    if c.recurred > 0 {
        Some("failing")
    } else if c.overridden.as_ref().is_some_and(|o| o.flagged) {
        Some("overridden")
    } else if c.restated_flagged {
        Some("restated")
    } else if c.churn.is_some() {
        Some("files changed")
    } else if c.past_review.is_some() {
        Some("due")
    } else if c.unserved.is_some() {
        Some("unserved")
    } else {
        None
    }
}

/// A day, `YYYY-MM-DD`, in `tz`.
fn day(at: u64, tz: &jiff::tz::TimeZone) -> String {
    i64::try_from(at)
        .ok()
        .and_then(|s| jiff::Timestamp::from_second(s).ok())
        .map_or_else(
            || "?".into(),
            |t| {
                t.to_zoned_datetime(tz.clone())
                    .strftime("%Y-%m-%d")
                    .to_string()
            },
        )
}

/// A review card in full: what it is, when you stood behind it and what it
/// came from, its reach, its evidence with what you said, the keys, the body.
fn card_detail(c: &DecisionCard, width: u16, t: &Theme) -> Vec<Line<'static>> {
    let d = &c.decision;
    let tz = jiff::tz::TimeZone::system();
    let room = usize::from(width).saturating_sub(4).max(10);
    let mut lines = vec![Line::from(d.title.clone().fg(t.fg).bold())];
    let mut about = format!(
        "#{} · {} · {}",
        d.id,
        d.kind.as_str(),
        repo_name(&d.project)
    );
    if d.pinned {
        about.push_str(" · pinned");
    }
    lines.push(Line::from(about.fg(t.muted)));
    lines.push(Line::from(
        format!("accepted {} · by {}", day(c.accepted, &tz), d.provenance.by).fg(t.muted),
    ));
    if let Some(q) = &c.quote {
        lines.push(Line::from(
            format!("from “{}”", crate::fit(q, room)).fg(t.muted),
        ));
    }
    lines.push(Line::from(
        format!(
            "reached {} sessions in 90 days, read whole in {}",
            c.sessions, c.reads
        )
        .fg(t.muted),
    ));
    lines.push(Line::default());
    let said = evidence(c);
    if said.is_empty() {
        lines.push(Line::from("no evidence either way".fg(t.muted)));
    }
    for (line, look) in said {
        lines.push(Line::from(match look {
            true => line.fg(t.needs),
            false => line.fg(t.muted),
        }));
    }
    let quoted = c
        .overridden
        .iter()
        .flat_map(|o| o.said.iter().map(|s| (said_where(s, &tz), s.said.clone())))
        .chain(c.restated.iter().map(|r| {
            (
                format!("{} · said again, session {}", day(r.at, &tz), r.session),
                r.said.clone(),
            )
        }));
    for (place, said) in quoted {
        lines.push(Line::from(format!("  {place}").fg(t.muted)));
        lines.push(Line::from(
            format!("  “{}”", crate::fit(&said, room)).fg(t.fg),
        ));
    }
    let key = |k: &'static str, w: &'static str| [k.fg(t.accent).bold(), w.fg(t.dim())];
    let mut keys = Vec::new();
    keys.extend(key("a", " keep · "));
    keys.extend(key("e", " reword · "));
    keys.extend(key(
        "x",
        if pinnable(d) {
            " retire · "
        } else {
            " retire"
        },
    ));
    if pinnable(d) {
        keys.extend(key("p", if d.pinned { " unpin" } else { " pin" }));
    }
    match c.group {
        CardGroup::Due => keys.extend(key(" · A", " keep all due for a check")),
        CardGroup::Quiet => keys.extend(key(" · A", " keep all with no evidence")),
        _ => {}
    }
    lines.push(Line::default());
    lines.push(Line::from(keys));
    lines.push(Line::default());
    lines.extend(markdown::render(&d.body, width, t).lines);
    lines
}

fn said_where(o: &valkyrie_proto::Override, tz: &jiff::tz::TimeZone) -> String {
    let date = i64::try_from(o.at)
        .ok()
        .and_then(|s| jiff::Timestamp::from_second(s).ok())
        .map_or_else(
            || "?".into(),
            |t| {
                t.to_zoned_datetime(tz.clone())
                    .strftime("%Y-%m-%d")
                    .to_string()
            },
        );
    format!("{date} · {} · {}, session {}", o.how, o.repo, o.session)
}

/// A lesson's first line: its title.
fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

/// The Valkyrie session a lesson was written in, if it was.
fn session_of(l: &Label) -> Option<String> {
    match l.session.as_str() {
        "none" | "" => None,
        s => Some(s.to_string()),
    }
}

/// The moment as a search hit names it: `3a345b16:toolu_013HPCR7`.
fn short_moment(l: &Label) -> String {
    Label::moment_ref(&l.conversation, &l.call)
}

/// A lesson read in full: its title, where its moment is (the repository, the
/// session, the commit and the ref a search hit prints), why it may be out of
/// date, `x` to forget it, then the rest of its text.
fn lesson_detail(l: &Lesson, width: u16, t: &Theme) -> Vec<Line<'static>> {
    let label = &l.label;
    let mut lines = vec![Line::from(
        first_line(&label.text).to_string().fg(t.fg).bold(),
    )];
    let mut about = vec![repo_name(&l.project)];
    about.extend(session_of(label).map(|s| format!("in {s}")));
    about.extend(
        label
            .commit
            .as_ref()
            .map(|c| format!("at {}", c.chars().take(7).collect::<String>())),
    );
    lines.push(Line::from(about.join(" · ").fg(t.muted)));
    lines.push(Line::from(
        format!("moment {}", short_moment(label)).fg(t.muted),
    ));
    if let Some(why) = &l.stale {
        lines.push(Line::from(vec![
            "stale".fg(t.needs),
            format!(": {why}").fg(t.muted),
        ]));
    }
    lines.push(Line::from(vec![
        "x".fg(t.accent).bold(),
        " twice forgets it, so the retro won't write it again".fg(t.dim()),
    ]));
    let rest = label.text.split_once('\n').map_or("", |(_, r)| r).trim();
    if !rest.is_empty() {
        lines.push(Line::default());
        lines.extend(markdown::render(rest, width, t).lines);
    }
    lines
}

/// `rows` grouped under each repository's name, in the order they first come.
fn by_repo(rows: &mut Vec<Row>, items: &[(usize, &Path)], row: fn(usize) -> Row) {
    let mut repos: Vec<&Path> = Vec::new();
    for (_, p) in items {
        if !repos.contains(p) {
            repos.push(p);
        }
    }
    for repo in repos {
        let these: Vec<usize> = items
            .iter()
            .filter(|(_, p)| *p == repo)
            .map(|(i, _)| *i)
            .collect();
        rows.push(Row::Head(repo_name(repo), these.len()));
        rows.extend(these.into_iter().map(row));
    }
}

/// `api` for `~/repos/api`, "your habits" for the user scope.
fn repo_name(project: &Path) -> String {
    if project.as_os_str() == USER_SCOPE {
        return "your habits".into();
    }
    project.file_name().map_or_else(
        || project.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests_support {
    use super::*;

    pub(super) fn decision(
        id: u32,
        project: &str,
        kind: DecisionKind,
        status: DecisionStatus,
    ) -> Decision {
        serde_json::from_value(serde_json::json!({
            "id": id, "project": project, "title": format!("d{id}"), "body": format!("body {id}"),
            "kind": kind.as_str(), "status": match status {
                DecisionStatus::Active => "active",
                DecisionStatus::Proposed => "proposed",
                _ => "rejected",
            },
            "created": 0, "updated": 0,
            "provenance": {"by": "claude", "session": "fix login"},
        }))
        .unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::*;
    use super::*;

    #[test]
    fn decisions_put_review_on_top_then_group_accepted_by_kind() {
        let mut page = Page::new(Tab::Decisions);
        page.loaded(Ok(vec![
            decision(1, "/r/api", DecisionKind::Gotcha, DecisionStatus::Active),
            decision(
                2,
                "/r/api",
                DecisionKind::Constraint,
                DecisionStatus::Active,
            ),
            decision(3, "/r/web", DecisionKind::Skill, DecisionStatus::Active),
            decision(4, "~user", DecisionKind::Decision, DecisionStatus::Active),
            decision(5, "/r/api", DecisionKind::Gotcha, DecisionStatus::Rejected),
        ]));
        let proposals = vec![decision(
            9,
            "/r/api",
            DecisionKind::Fix,
            DecisionStatus::Proposed,
        )];
        assert_eq!(
            page.rows(Tab::Decisions, &proposals),
            [
                Row::Head("To review".into(), 1),
                Row::Review(0),
                Row::Head("Constraints".into(), 1),
                Row::Decision(1),
                Row::Head("Gotchas".into(), 1),
                Row::Decision(0),
                Row::Head("Your habits".into(), 1),
                Row::Decision(3),
            ]
        );
        assert_eq!(page.rows(Tab::Skills, &proposals)[1], Row::Decision(2));
        assert_eq!(page.count(Tab::Decisions, &proposals), Some(4));
        assert_eq!(page.count(Tab::Skills, &proposals), Some(1));

        // a/d answer the proposal under the cursor, and only that.
        assert_eq!(
            page.keys(b"a", &proposals),
            [Do::Review {
                index: 0,
                accept: true
            }]
        );
        assert!(page.keys(b"jd", &proposals).is_empty());
        page.keys(b"k", &proposals);
        // Two answers in one read: only the first goes.
        assert_eq!(page.keys(b"aa", &proposals).len(), 1);
        // A proposal pushed ahead of it: the cursor stays on the same one.
        let more = vec![
            decision(8, "/r/api", DecisionKind::Gotcha, DecisionStatus::Proposed),
            proposals[0].clone(),
        ];
        assert_eq!(
            page.keys(b"d", &more),
            [Do::Review {
                index: 1,
                accept: false
            }]
        );
        // ↩ reads in full; Esc comes back, then closes.
        page.keys(b"\r", &proposals);
        assert!(!page.at_list());
        page.keys(b"\x1b", &proposals);
        assert!(page.at_list());
        // The keys its text offers work while reading, and answering goes
        // back to the list; scrolling and other keys stay in the reader.
        page.keys(b"\rjx", &proposals);
        assert!(!page.at_list());
        assert_eq!(
            page.keys(b"a", &proposals),
            [Do::Review {
                index: 0,
                accept: true
            }]
        );
        assert!(page.at_list());
        page.keys(b"\r", &proposals);
        assert_eq!(page.keys(b"e", &proposals), [Do::Edit { index: 0 }]);
        assert!(page.at_list());
        assert_eq!(page.keys(b"\x1b", &proposals), [Do::Close]);
    }

    #[test]
    fn e_edits_only_a_proposal_and_z_always_asks_to_undo() {
        let mut page = Page::new(Tab::Decisions);
        page.loaded(Ok(vec![decision(
            1,
            "/r/api",
            DecisionKind::Gotcha,
            DecisionStatus::Active,
        )]));
        let proposals = vec![decision(
            9,
            "/r/api",
            DecisionKind::Fix,
            DecisionStatus::Proposed,
        )];
        assert_eq!(page.keys(b"e", &proposals), [Do::Edit { index: 0 }]);
        // On an accepted one: nothing to edit before accepting.
        assert!(page.keys(b"je", &proposals).is_empty());
        // The app says when there's nothing to take back.
        assert_eq!(page.keys(b"z", &proposals), [Do::Undo]);
    }

    #[test]
    fn a_proposal_goes_through_the_editor_and_back() {
        let mut d = decision(9, "/r/api", DecisionKind::Gotcha, DecisionStatus::Proposed);
        d.scope = vec!["crates/a/**".into(), "web/*.ts".into()];
        let w = Wording::of(&d);
        let text = w.text();
        assert_eq!(
            text,
            "kind: gotcha\nscope: crates/a/** web/*.ts\n---\n# d9\n\nbody 9\n"
        );
        assert_eq!(Wording::parse(&text, false).unwrap(), w);
        // Rewritten: a new kind, one glob, a longer body.
        let edited = "kind: constraint\nscope: crates/a/**\n---\n# Sharper\n\nOne.\n\nTwo.\n";
        assert_eq!(
            Wording::parse(edited, false).unwrap(),
            Wording {
                title: "Sharper".into(),
                body: "One.\n\nTwo.".into(),
                kind: DecisionKind::Constraint,
                scope: Some(vec!["crates/a/**".into()]),
            }
        );
        // An empty scope applies everywhere; no scope line leaves it be.
        let everywhere = Wording::parse("kind: fix\nscope:\n---\n# T\n", false).unwrap();
        assert_eq!(everywhere.scope, Some(Vec::new()));
        let kept = Wording::parse("kind: fix\n---\n# T\n", false).unwrap();
        assert_eq!(kept.scope, None);
        // A habit has no scope line, and one typed in is ignored.
        let habit = decision(
            3,
            USER_SCOPE,
            DecisionKind::Decision,
            DecisionStatus::Proposed,
        );
        assert!(!Wording::of(&habit).text().contains("scope"));
        assert_eq!(
            Wording::parse("kind: fix\nscope: x\n---\n# T\n", true)
                .unwrap()
                .scope,
            None
        );
        // An editor that saves CRLF lines.
        assert_eq!(
            Wording::parse(&text.replace('\n', "\r\n"), false).unwrap(),
            w
        );
        // What it can't read, it says why.
        for bad in [
            "# no header\n",
            "kind: nope\n---\n# T\n",
            "---\n# T\n",
            "kind: fix\n---\nno heading\n",
            "kind: fix\n---\n#\n",
            "kind: fix\nwhat: ever\n---\n# T\n",
        ] {
            assert!(Wording::parse(bad, false).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn slash_narrows_every_group_and_counts_what_is_left() {
        let mut page = Page::new(Tab::Decisions);
        let mut a = decision(1, "/r/api", DecisionKind::Gotcha, DecisionStatus::Active);
        a.title = "Pin the socket path".into();
        let mut b = decision(2, "/r/web", DecisionKind::Gotcha, DecisionStatus::Active);
        b.title = "Toasts need their own row".into();
        let mut c = decision(
            3,
            "/r/api",
            DecisionKind::Constraint,
            DecisionStatus::Active,
        );
        c.title = "No secrets in logs".into();
        page.loaded(Ok(vec![a, b, c]));
        let proposals = vec![decision(
            9,
            "/r/api",
            DecisionKind::Fix,
            DecisionStatus::Proposed,
        )];
        assert!(page.keys(b"/web", &proposals).is_empty());
        assert!(!page.at_list(), "[ ] type while typing");
        assert_eq!(
            page.rows(Tab::Decisions, &proposals),
            [Row::Head("Gotchas".into(), 1), Row::Decision(1)]
        );
        // By repository and kind too; ↩ keeps it, Esc clears it, then closes.
        page.keys(b"\x7f\x7f\x7fapi gotcha\r", &proposals);
        assert_eq!(
            page.rows(Tab::Decisions, &proposals),
            [Row::Head("Gotchas".into(), 1), Row::Decision(0)]
        );
        assert!(page.keys(b"\x1b", &proposals).is_empty());
        assert_eq!(page.rows(Tab::Decisions, &proposals).len(), 7);
        assert_eq!(page.keys(b"\x1b", &proposals), [Do::Close]);
        // ↩ and a key after it in the same read (an unbracketed paste): the
        // rest isn't run against rows picked before the search narrowed them.
        assert!(page.keys(b"/web\ra", &proposals).is_empty());
        assert!(!page.search.typing);
    }

    #[test]
    fn the_page_draws_its_groups_without_boxes_inside() {
        let mut page = Page::new(Tab::Decisions);
        page.loaded(Ok(vec![decision(
            1,
            "/r/api",
            DecisionKind::Gotcha,
            DecisionStatus::Active,
        )]));
        let proposals = vec![decision(
            9,
            "/r/api",
            DecisionKind::Fix,
            DecisionStatus::Proposed,
        )];
        for width in [80, 140] {
            let mut term =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 20)).unwrap();
            term.draw(|f| page.draw(f, &proposals, &crate::theme::DRACULA))
                .unwrap();
            let screen: String = term
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect();
            for want in [
                "To review 1",
                "■ d9",
                "Gotchas 1",
                "d1",
                "a accept",
                "e edit",
            ] {
                assert!(screen.contains(want), "{width}: lacks {want:?}");
            }
            // Wide, the selected one's text beside the list.
            assert_eq!(screen.contains("body 9"), width >= 140, "{width}");
        }
    }
}

#[cfg(test)]
mod overrides {
    use super::tests_support::*;
    use super::*;
    use valkyrie_proto::{Override, PolicyOverrides};

    fn overridden(id: u32, flagged: bool) -> PolicyOverrides {
        PolicyOverrides {
            project: "/r/api".into(),
            id,
            overridden: 3,
            blocked: 5,
            flagged,
            said: vec![Override {
                at: 1_796_000_000,
                how: "interrupted".into(),
                repo: "api".into(),
                session: "fix login".into(),
                said: "no, just fix the test first".into(),
            }],
            older: 0,
            unsaid: 2,
        }
    }

    fn screen(page: &Page, width: u16) -> String {
        let mut term =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 24)).unwrap();
        term.draw(|f| page.draw(f, &[], &crate::theme::DRACULA))
            .unwrap();
        term.backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect()
    }

    #[test]
    fn e_rewords_an_accepted_policy_and_nothing_else_accepted() {
        let mut page = Page::new(Tab::Decisions);
        let policy = decision(2, "/r/api", DecisionKind::Policy, DecisionStatus::Active);
        page.loaded(Ok(vec![
            decision(1, "/r/api", DecisionKind::Gotcha, DecisionStatus::Active),
            policy.clone(),
        ]));
        // Gotchas first: `e` there does nothing.
        assert!(page.keys(b"e", &[]).is_empty());
        // Reading a gotcha, e still does nothing and the reader stays open.
        assert!(page.keys(b"\re", &[]).is_empty());
        assert!(!page.at_list());
        page.keys(b"\x1b", &[]);
        assert_eq!(
            page.keys(b"je", &[]),
            [Do::Reword(Box::new(policy.clone()))]
        );
        // Reading it in full, e rewords it too.
        page.keys(b"\r", &[]);
        let reading = screen(&page, 160);
        assert!(reading.contains("e reword  ↑↓ scroll  esc back"), "footer");
        assert_eq!(page.keys(b"e", &[]), [Do::Reword(Box::new(policy))]);
        assert!(page.at_list());
    }

    #[test]
    fn a_policy_you_keep_overriding_says_so_and_quotes_what_you_said() {
        let mut page = Page::new(Tab::Decisions);
        page.loaded(Ok(vec![
            decision(1, "/r/api", DecisionKind::Policy, DecisionStatus::Active),
            decision(2, "/r/api", DecisionKind::Policy, DecisionStatus::Active),
        ]));
        page.overrides_loaded(Ok(vec![overridden(1, true), overridden(2, false)]));
        let wide = screen(&page, 160);
        for want in [
            "overridden · api",
            "overridden in 3 of the 5 sessions it kept going",
            "what you said instead, newest first:",
            "· interrupted · api, session fix login",
            "“no, just fix the test first”",
            "2 where what you said wasn't recorded",
            "e reword it",
            // Rewording first in the footer: it's the thing to do here.
            "e reword  ↩ read",
        ] {
            assert!(wide.contains(want), "lacks {want:?}");
        }
        // Only the flagged one is marked on its row.
        assert_eq!(wide.matches("overridden · ").count(), 1);
        // Not flagged: its tally still shows, ↩ stays first.
        page.keys(b"j", &[]);
        let wide = screen(&page, 160);
        assert!(wide.contains("overridden in 3 of the 5"));
        assert!(wide.contains("↩ read  e reword"), "footer");
        // A failed load keeps what was there.
        page.overrides_loaded(Err("gone".into()));
        assert!(screen(&page, 160).contains("overridden · api"));
    }

    #[test]
    fn a_policy_that_never_kept_going_offers_only_the_reword() {
        let mut page = Page::new(Tab::Decisions);
        page.loaded(Ok(vec![decision(
            1,
            "/r/api",
            DecisionKind::Policy,
            DecisionStatus::Active,
        )]));
        let wide = screen(&page, 160);
        assert!(wide.contains("e reword it"));
        assert!(!wide.contains("overridden"));
    }
}

#[cfg(test)]
mod lessons {
    use super::*;

    fn lesson(project: &str, call: &str, text: &str, session: &str) -> Lesson {
        Lesson {
            project: project.into(),
            label: Label {
                conversation: "3a345b16-fa32-47d6".into(),
                call: call.into(),
                text: text.into(),
                sig: "d51a2d6a955ae9cc".into(),
                by: "valkyrie".into(),
                session: session.into(),
                commit: Some("abc1234def".into()),
                anchors: Vec::new(),
                created: 1,
            },
            stale: None,
        }
    }

    fn screen(page: &Page, width: u16) -> String {
        let mut term =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 24)).unwrap();
        term.draw(|f| page.draw(f, &[], &crate::theme::DRACULA))
            .unwrap();
        let buf = term.backend().buffer();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn page() -> Page {
        let mut page = Page::new(Tab::Lessons);
        page.loaded(Ok(Vec::new()));
        let mut stale = lesson(
            "/r/web",
            "toolu_01B",
            "Talk over the raw socket\nvalk web's bridge drops it.",
            "none",
        );
        stale.stale = Some("src/a.rs no longer exists".into());
        page.lessons_loaded(Ok(vec![
            lesson(
                "/r/api",
                "toolu_01A",
                "Use gh api --jq\nnot python.",
                "#271",
            ),
            stale,
        ]));
        page
    }

    #[test]
    fn lessons_list_by_repository_with_their_session_or_moment() {
        let page = page();
        assert_eq!(page.count(Tab::Lessons, &[]), Some(2));
        let wide = screen(&page, 160);
        for want in [
            " Lessons ",
            "api",
            "Use gh api --jq",
            "#271",
            "web",
            "Talk over the raw socket",
            // No session: the moment a search hit prints.
            "3a345b16:toolu_01B",
            "stale",
            "x forget",
            // Beside the list: where its moment is.
            "api · in #271 · at abc1234",
            "moment 3a345b16:toolu_01A",
            "not python.",
        ] {
            assert!(wide.contains(want), "{want:?} in\n{wide}");
        }
    }

    #[test]
    fn x_twice_forgets_the_lesson_under_the_cursor_and_anything_between_disarms() {
        let mut page = page();
        assert!(matches!(&page.keys(b"x", &[])[..], [Do::Say(s)] if s.contains("x again")));
        // Moving takes the first x back.
        page.keys(b"j", &[]);
        page.keys(b"k", &[]);
        assert!(matches!(&page.keys(b"x", &[])[..], [Do::Say(_)]));
        assert_eq!(
            page.keys(b"x", &[]),
            [Do::Forget {
                project: "/r/api".into(),
                moment: "3a345b16-fa32-47d6:toolu_01A".into(),
            }]
        );
        // Reading it in full, x still forgets it.
        page.keys(b"j\r", &[]);
        page.keys(b"x", &[]);
        assert!(matches!(&page.keys(b"x", &[])[..],
            [Do::Forget { moment, .. }] if moment.ends_with("toolu_01B")));
        // x on a decision does nothing.
        let mut decisions = Page::new(Tab::Decisions);
        decisions.loaded(Ok(vec![super::tests_support::decision(
            1,
            "/r/api",
            DecisionKind::Gotcha,
            DecisionStatus::Active,
        )]));
        assert!(decisions.keys(b"xx", &[]).is_empty());
    }

    #[test]
    fn no_lessons_says_where_they_come_from_and_a_failure_says_why() {
        let mut page = Page::new(Tab::Lessons);
        page.loaded(Ok(Vec::new()));
        assert!(screen(&page, 120).contains("Loading"));
        page.lessons_loaded(Ok(Vec::new()));
        assert!(screen(&page, 120).contains("No lessons yet"));
        page.lessons_loaded(Err("older daemon".into()));
        assert!(screen(&page, 120).contains("Couldn't load the lessons: older daemon"));
    }
}

/// The review queue (backlog #550).
#[cfg(test)]
mod review {
    use super::tests_support::decision;
    use super::*;

    fn card(id: u32, kind: DecisionKind, group: CardGroup) -> DecisionCard {
        let mut d = decision(id, "/r/app", kind, DecisionStatus::Active);
        d.updated = 100 + u64::from(id);
        DecisionCard {
            decision: d,
            group,
            accepted: 1_796_000_000,
            quote: None,
            sessions: 4,
            reads: 1,
            overridden: None,
            restated: Vec::new(),
            restated_flagged: false,
            recurred: 0,
            churn: None,
            past_review: None,
            unserved: None,
        }
    }

    fn page() -> Page {
        let mut look = card(1, DecisionKind::Fix, CardGroup::Look);
        look.recurred = 3;
        look.quote = Some("stop retrying the push".into());
        let mut due = card(5, DecisionKind::Decision, CardGroup::Due);
        due.past_review = Some("past its review date: last confirmed 2026-10-01".into());
        let mut page = Page::new(Tab::Review);
        page.loaded(Ok(Vec::new()));
        page.cards_loaded(Ok(vec![
            look,
            due,
            card(2, DecisionKind::Decision, CardGroup::Quiet),
            card(3, DecisionKind::Gotcha, CardGroup::Quiet),
        ]));
        page
    }

    fn screen(page: &Page, width: u16) -> String {
        let mut term =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 30)).unwrap();
        term.draw(|f| page.draw(f, &[], &crate::theme::DRACULA))
            .unwrap();
        let buf = term.backend().buffer();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn act(id: u32, action: ReviewAction) -> Do {
        Do::Act {
            project: "/r/app".into(),
            id,
            title: format!("d{id}"),
            seen: 100 + u64::from(id),
            action,
        }
    }

    #[test]
    fn cards_group_what_needs_a_look_first_and_count_only_that() {
        let page = page();
        assert_eq!(page.count(Tab::Review, &[]), Some(1));
        let shown = screen(&page, 140);
        let look = shown.find("Needs a look").unwrap();
        let due = shown.find("Due for a check").unwrap();
        let quiet = shown.find("No evidence either way").unwrap();
        assert!(look < due && due < quiet, "{shown}");
        assert!(shown.contains("failing"), "the row's state word: {shown}");
        // The card beside it: where it came from, reach, the evidence, the keys.
        assert!(shown.contains("from “stop retrying the push”"), "{shown}");
        assert!(shown.contains("reached 4 sessions in 90 days"), "{shown}");
        assert!(
            shown.contains("the failure it came from happened in 3 sessions since"),
            "{shown}"
        );
        assert!(shown.contains("a keep"), "{shown}");
    }

    #[test]
    fn a_keeps_e_rewords_p_pins_and_x_twice_retires() {
        let mut page = page();
        assert_eq!(page.keys(b"a", &[]), [act(1, ReviewAction::Confirm)]);
        assert_eq!(page.keys(b"p", &[]), [act(1, ReviewAction::Pin)]);
        let got = page.keys(b"e", &[]);
        assert!(matches!(&got[..], [Do::Reword(d)] if d.id == 1), "{got:?}");
        let first = page.keys(b"x", &[]);
        assert!(matches!(&first[..], [Do::Say(s)] if s.contains("x again retires #1")));
        assert_eq!(page.keys(b"x", &[]), [act(1, ReviewAction::Retire)]);
        // Anything between disarms it.
        page.keys(b"x", &[]);
        page.keys(b"j", &[]);
        let again = page.keys(b"x", &[]);
        assert!(
            matches!(&again[..], [Do::Say(s)] if s.contains("#5")),
            "{again:?}"
        );
    }

    #[test]
    fn a_pinned_card_unpins_and_shift_a_keeps_the_selected_batched_group() {
        let mut page = page();
        if let Some(cards) = &mut page.cards {
            cards[0].decision.pinned = true;
        }
        assert_eq!(page.keys(b"p", &[]), [act(1, ReviewAction::Unpin)]);
        // A constraint is in every block in full already: nothing to pin.
        if let Some(cards) = &mut page.cards {
            cards[0].decision.kind = DecisionKind::Constraint;
        }
        assert!(page.keys(b"p", &[]).is_empty());
        // On a card that needs a look, A keeps nothing: each is its own call.
        assert!(page.keys(b"A", &[]).is_empty());
        page.keys(b"j", &[]);
        assert_eq!(
            page.keys(b"A", &[]),
            [Do::KeepAll(vec![("/r/app".into(), 5, 105)])]
        );
        page.keys(b"j", &[]);
        assert_eq!(
            page.keys(b"A", &[]),
            [Do::KeepAll(vec![
                ("/r/app".into(), 2, 102),
                ("/r/app".into(), 3, 103)
            ])]
        );
        // Elsewhere A does nothing.
        let mut decisions = Page::new(Tab::Decisions);
        decisions.loaded(Ok(Vec::new()));
        assert!(decisions.keys(b"A", &[]).is_empty());
    }

    #[test]
    fn an_old_daemon_says_why_the_review_is_missing() {
        let mut page = Page::new(Tab::Review);
        page.loaded(Ok(Vec::new()));
        page.cards_loaded(Err("unknown request".into()));
        assert!(screen(&page, 100).contains("Couldn't load the check-up: unknown request"));
    }
}
