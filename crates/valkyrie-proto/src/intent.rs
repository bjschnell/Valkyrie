//! What an item is for, agreed before it's built (backlog #731): why, what you'll
//! see, the checks that say it's done, where it stops and what was assumed. All of
//! it optional. The item's own words are never rewritten: this sits beside them.

use crate::intent_change::{IntentEdit, IntentPart};
use crate::{Item, SessionId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Intent {
    /// The problem, and who has it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// The result, in plain words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub see: String,
    /// Separate checks. A check is its text: proof names it, as `same_check` compares.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub done_when: Vec<String>,
    /// Where it stops.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_doing: Vec<String>,
    /// What whoever wrote it decided for the user.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assumed: Vec<String>,
    /// `human`, or the agent that wrote it. The daemon fills in this and the rest,
    /// whatever a client sends.
    #[serde(default)]
    pub by: String,
    /// The agent's session on the daemon `boot`, since two can both be `claude`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    #[serde(default)]
    pub boot: u64,
    /// Seconds since the epoch.
    #[serde(default)]
    pub at: u64,
    /// Set on a draft that changes an agreed intent (backlog #746): what it changes.
    /// The parts above are then the whole as it would read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<IntentEdit>,
}

/// The parts, in the order they're read, by the names every screen gives them.
pub const WHY: &str = "Why";
pub const SEE: &str = "What you'll see";
pub const DONE_WHEN: &str = "Done when";
pub const NOT_DOING: &str = "Not doing";
pub const ASSUMED: &str = "Assumed";

const PARTS: [&str; 5] = [WHY, SEE, DONE_WHEN, NOT_DOING, ASSUMED];

impl Intent {
    /// Says nothing: saving one clears what was there.
    pub fn is_empty(&self) -> bool {
        self.why.is_empty()
            && self.see.is_empty()
            && self.done_when.is_empty()
            && self.not_doing.is_empty()
            && self.assumed.is_empty()
    }

    /// The parts it has, as text: what `valk todo intent` prints and a brief says.
    pub fn text(&self) -> String {
        self.written(false)
    }

    /// Every part, the empty ones too, to fill in: what an editor opens with.
    /// `parse` reads it back.
    pub fn form(&self) -> String {
        self.written(true)
    }

    fn written(&self, all: bool) -> String {
        let list = |items: &[String]| {
            let lines: Vec<String> = items.iter().map(|i| format!("- {i}")).collect();
            lines.join("\n")
        };
        let parts = [
            self.why.clone(),
            self.see.clone(),
            list(&self.done_when),
            list(&self.not_doing),
            list(&self.assumed),
        ];
        let said: Vec<String> = PARTS
            .iter()
            .zip(parts)
            .filter(|(_, text)| all || !text.is_empty())
            .map(|(name, text)| match text.is_empty() {
                true => format!("{name}:\n"),
                false => format!("{name}:\n{text}\n"),
            })
            .collect();
        said.join("\n")
    }

    /// Reads `text` back: each part under its name, any of them left out. `Err`
    /// says what's wrong with it, for whoever wrote it.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut parts: [Vec<&str>; 5] = Default::default();
        let mut at = None;
        for line in text.lines() {
            if let Some((part, rest)) = part_of(line) {
                at = Some(part);
                if !rest.is_empty() {
                    parts[part].push(rest);
                }
            } else if let Some(part) = at {
                parts[part].push(line);
            } else if !line.trim().is_empty() {
                return Err(format!(
                    "put each part under its name: {}:",
                    PARTS.join(":, ")
                ));
            }
        }
        let [why, see, done_when, not_doing, assumed] = parts;
        let prose = |lines: Vec<&str>| lines.join("\n").trim().to_owned();
        Ok(Self {
            why: prose(why),
            see: prose(see),
            done_when: entries(&done_when),
            not_doing: entries(&not_doing),
            assumed: entries(&assumed),
            ..Self::default()
        })
    }
}

/// The part `line` starts, and what follows its name on the line.
fn part_of(line: &str) -> Option<(usize, &str)> {
    if line.starts_with([' ', '\t']) {
        return None;
    }
    PARTS.iter().enumerate().find_map(|(i, name)| {
        let rest = heading(line, name)?;
        Some((i, rest))
    })
}

/// The part `line` names, and what it says of it: `Not doing: x`, or the name alone.
pub(crate) fn named_part(line: &str) -> Option<(IntentPart, &str)> {
    let (part, rest) = part_of(line.trim())?;
    Some((IntentPart::ALL[part], rest))
}

/// What follows `name` when `line` opens with it as a heading: `Name:`, `Name: text`,
/// `## Name` or `**Name:** text`.
fn heading<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let marks = ['#', '*', '_', ' '];
    let line = line.trim();
    // `* text` is a bullet, not bold.
    if bullet(line).is_some() {
        return None;
    }
    let open = line.trim_start_matches(marks);
    let mut rest = open.chars();
    for want in name.chars() {
        let got = rest.next()?;
        let same = got.eq_ignore_ascii_case(&want) || (want == '\'' && got == '’');
        if !same {
            return None;
        }
    }
    let rest = rest.as_str().trim_start_matches(['*', '_']);
    match rest.strip_prefix(':') {
        Some(text) => Some(text.trim_start_matches(['*', '_']).trim()),
        None => rest.trim().is_empty().then_some(""),
    }
}

/// The text of `line` when it's a list entry: `- x`, `* x`, `1. x`, `- [ ] x`.
fn bullet(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let rest = match line.strip_prefix(['-', '*', '+', '•']) {
        Some(rest) => rest,
        None => {
            let rest = line.trim_start_matches(|c: char| c.is_ascii_digit());
            if rest.len() == line.len() {
                return None;
            }
            rest.strip_prefix(['.', ')'])?
        }
    };
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    let rest = rest.trim();
    let ticked = ["[ ]", "[x]", "[X]"]
        .iter()
        .find_map(|b| rest.strip_prefix(b));
    Some(ticked.unwrap_or(rest).trim())
}

/// A list as someone typed it: an entry per bullet, or per line without one. An
/// indented line goes on with the entry above.
fn entries(lines: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in lines.iter().filter(|l| !l.trim().is_empty()) {
        match (bullet(line), out.last_mut()) {
            (Some(text), _) => out.push(text.to_owned()),
            (None, Some(last)) if line.starts_with([' ', '\t']) => {
                last.push(' ');
                last.push_str(line.trim());
            }
            _ => out.push(line.trim().to_owned()),
        }
    }
    once(out)
}

/// `list` on single-spaced lines, without empty ones or one said twice.
fn once(list: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for entry in list {
        let entry = entry.split_whitespace().collect::<Vec<_>>().join(" ");
        if !entry.is_empty() && !out.iter().any(|had| same_check(had, &entry)) {
            out.push(entry);
        }
    }
    out
}

/// Whether `a` and `b` are one check: the same text, case and spacing aside.
pub fn same_check(a: &str, b: &str) -> bool {
    let key = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    key(a) == key(b)
}

/// The "Done when:" list in an item's own words: the bullets under it as a heading,
/// or the rest of a line that starts with it, as one check. Mid-paragraph it's left
/// alone, since where it ends would be a guess. The web app reads the same
/// (`web/src/lib/intent.ts`), on the same cases (`intent_cases.json`).
fn body_checks(body: &str) -> Vec<String> {
    let lines: Vec<&str> = body.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        let Some(rest) = heading(line, DONE_WHEN) else {
            continue;
        };
        if !rest.is_empty() {
            return once(vec![rest.to_owned()]);
        }
        let mut list: Vec<&str> = Vec::new();
        for l in &lines[i + 1..] {
            let goes_on = !list.is_empty() && l.starts_with([' ', '\t']);
            if l.trim().is_empty() {
                continue;
            }
            if bullet(l).is_none() && !goes_on {
                break;
            }
            list.push(l);
        }
        if !list.is_empty() {
            return entries(&list);
        }
    }
    Vec::new()
}

impl Item {
    /// The checks that say it's done: the accepted intent's, else a "Done when:"
    /// list in its body, else none. The one answer everything uses. On an item the
    /// user hasn't accepted the body's are an agent's words, which never go in a
    /// brief (ADR-0007).
    pub fn checks(&self) -> Vec<String> {
        match &self.intent {
            Some(i) if !i.done_when.is_empty() => i.done_when.clone(),
            _ => body_checks(&self.body),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(body: &str) -> Item {
        serde_json::from_value(serde_json::json!({
            "id": 1, "title": "t", "body": body, "created": 1, "updated": 1,
        }))
        .unwrap()
    }

    #[derive(Deserialize)]
    struct Case {
        name: String,
        body: String,
        checks: Vec<String>,
    }

    #[test]
    fn a_done_when_list_in_a_body_is_read_as_checks() {
        let cases: Vec<Case> = serde_json::from_str(include_str!("intent_cases.json")).unwrap();
        for c in cases {
            assert_eq!(item(&c.body).checks(), c.checks, "{}", c.name);
        }
    }

    #[test]
    fn the_accepted_intents_checks_win_and_a_drafts_never_count() {
        let mut i = item("Done when:\n- from the body");
        i.intent_draft = Some(Intent {
            done_when: vec!["from the draft".into()],
            ..Default::default()
        });
        assert_eq!(i.checks(), ["from the body"]);
        i.intent = Some(Intent {
            why: "no checks in it".into(),
            ..Default::default()
        });
        assert_eq!(i.checks(), ["from the body"]);
        i.intent.as_mut().unwrap().done_when = vec!["agreed".into()];
        assert_eq!(i.checks(), ["agreed"]);
    }

    #[test]
    fn a_check_is_its_text_case_and_spacing_aside() {
        assert!(same_check("It  opens", " it opens"));
        assert!(!same_check("it opens", "it closes"));
    }

    #[test]
    fn it_reads_back_as_it_was_written() {
        let full = Intent {
            why: "Agents guess.\n\nThey ask later.".into(),
            see: "A card.".into(),
            done_when: vec!["it shows".into(), "it saves".into()],
            not_doing: vec!["shaping".into()],
            assumed: Vec::new(),
            ..Default::default()
        };
        assert_eq!(Intent::parse(&full.text()).unwrap(), full);
        assert_eq!(Intent::parse(&full.form()).unwrap(), full);
        assert!(!full.text().contains("Assumed") && full.form().contains("Assumed:"));
        let blank = Intent::parse(&Intent::default().form()).unwrap();
        assert!(blank.is_empty());
    }

    #[test]
    fn parts_may_be_written_loosely_but_must_be_named() {
        let got = Intent::parse("## why\nx\nWhat you’ll see: y\ndone when\none\n- two\n  more\n")
            .unwrap();
        assert_eq!((got.why.as_str(), got.see.as_str()), ("x", "y"));
        assert_eq!(got.done_when, ["one", "two more"]);
        let err = Intent::parse("just words").unwrap_err();
        assert!(err.contains("Why:, What you'll see:"), "{err}");
    }

    /// An item with no intent is the same on the wire and on disk as before.
    #[test]
    fn an_item_without_one_is_written_as_before() {
        let json = serde_json::to_string(&item("b")).unwrap();
        assert!(!json.contains("intent"), "{json}");
    }
}
