//! Finding decisions by their words (ADR-0014 §3–4): the ones a prompt bears on,
//! added to it by the hook, and a search an agent or you run on demand.

use std::collections::{BTreeMap, BTreeSet};
use valkyrie_proto::{Decision, DecisionKind, DecisionStatus};

/// The most decisions added to one prompt.
pub const MAX_PROMPT: usize = 3;
/// The most of a decision's body added to a prompt; `show` has the rest.
pub const PROMPT_BODY: usize = 500;
/// The most hits a search returns.
pub const MAX_SEARCH: usize = 20;

/// A text's words for matching: lowercase, three letters or more, without the
/// words every sentence has, and a plural's `s`.
pub fn words(text: &str) -> BTreeSet<String> {
    crate::extract::words(text)
        .into_iter()
        .filter(|w| !crate::mine::STOPWORDS.contains(&w.as_str()))
        .map(|w| match w.strip_suffix('s') {
            Some(one) if one.len() > 2 && !one.ends_with('s') => one.to_owned(),
            _ => w,
        })
        .collect()
}

/// The active decisions `prompt` bears on, best first, at most [`MAX_PROMPT`],
/// leaving out the ones in `had` (served whole this session already). Skills
/// have their own match ([`crate::skill::about`]) and a policy's hook does its
/// work, so neither is added.
///
/// A decision must share two words with the prompt, one of them in its title.
/// A shared word weighs one over how many decisions have it, so "shellcheck",
/// in one, says more than "server", in three, and the shared words must weigh
/// one in all: two everyday words aren't enough. A word more than a quarter of
/// the decisions have (this project's name, "agent") doesn't count at all.
pub fn for_prompt<'a>(
    prompt: &str,
    known: &'a [Decision],
    had: &BTreeSet<u32>,
) -> Vec<&'a Decision> {
    let candidates: Vec<(&Decision, BTreeSet<String>, BTreeSet<String>)> = known
        .iter()
        .filter(|d| d.status == DecisionStatus::Active)
        .filter(|d| !matches!(d.kind, DecisionKind::Skill | DecisionKind::Policy))
        .map(|d| (d, words(&d.title), words(&d.body)))
        .collect();
    // How many decisions have each word, over all of them, not only the ones
    // not yet served: what's common doesn't change with what was served.
    let mut have: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, title, body) in &candidates {
        for w in title.union(body) {
            *have.entry(w.as_str()).or_default() += 1;
        }
    }
    let common = (candidates.len() / 4).max(2);
    let said: BTreeSet<String> = words(prompt)
        .into_iter()
        .filter(|w| have.get(w.as_str()).is_some_and(|n| *n <= common))
        .collect();
    if said.len() < 2 {
        return Vec::new();
    }
    let mut scored: Vec<(f64, &Decision)> = candidates
        .iter()
        .filter(|(d, ..)| !had.contains(&d.id))
        .filter_map(|(d, title, body)| {
            let shared: Vec<&String> = title.union(body).filter(|w| said.contains(*w)).collect();
            let weight: f64 = shared.iter().map(|w| 1.0 / have[w.as_str()] as f64).sum();
            let in_title = title.iter().any(|w| said.contains(w));
            (in_title && shared.len() >= 2 && weight >= 1.0).then_some((weight, *d))
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.id.cmp(&a.1.id)));
    scored
        .into_iter()
        .take(MAX_PROMPT)
        .map(|(_, d)| d)
        .collect()
}

/// Active decisions, and with `inactive` the ones that ended (rejected, retired,
/// superseded); never proposals, which nobody has reviewed.
pub fn listed(d: &Decision, inactive: bool) -> bool {
    d.status == DecisionStatus::Active || (inactive && d.status != DecisionStatus::Proposed)
}

/// Two-letter words every sentence has. Ones that name something ("ci", "ui",
/// "db") aren't here.
const SHORT_FILLER: &[&str] = &[
    "an", "as", "at", "be", "by", "do", "if", "in", "is", "it", "me", "my", "no", "of", "on", "or",
    "so", "to", "up", "us", "we",
];

/// A search's words: lowercase, two characters or more, without the words every
/// sentence has unless that leaves none. Past sessions are searched with them
/// too (ADR-0017 §4).
pub fn query_words(query: &str) -> Vec<String> {
    let mut words: Vec<String> = query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 1)
        .map(str::to_owned)
        .collect();
    words.sort();
    words.dedup();
    let filler = |w: &String| {
        SHORT_FILLER.contains(&w.as_str()) || crate::mine::STOPWORDS.contains(&w.as_str())
    };
    if !words.iter().all(filler) {
        words.retain(|w| !filler(w));
    }
    words
}

/// How many of `words` are in `text`. A word of three letters or more matches
/// inside any word of it ("proto" finds "protocol"): a search is asked for, so
/// it errs on finding. A two-letter word only matches a whole word, or "it"
/// would find "exit" and "ci" "decision".
pub fn score(words: &[String], text: &str) -> usize {
    let text = text.to_lowercase();
    // Only built when there's a short word: this runs once per transcript line.
    let whole: BTreeSet<&str> = if words.iter().any(|w| w.len() <= 2) {
        text.split(|c: char| !c.is_alphanumeric()).collect()
    } else {
        BTreeSet::new()
    };
    words
        .iter()
        .filter(|w| {
            if w.len() > 2 {
                text.contains(w.as_str())
            } else {
                whole.contains(w.as_str())
            }
        })
        .count()
}

/// Decisions with any of `query`'s words in their kind, title or body, most
/// words matched first, at most [`MAX_SEARCH`]. A word matches inside another
/// ("proto" finds "protocol"): a search is asked for, so it errs on finding.
pub fn search<'a>(list: &'a [Decision], query: &str, inactive: bool) -> Vec<&'a Decision> {
    let words = query_words(query);
    let mut scored: Vec<(usize, &Decision)> = list
        .iter()
        .filter(|d| listed(d, inactive))
        .filter_map(|d| {
            let score = score(
                &words,
                &format!("{} {} {}", d.title, d.body, d.kind.as_str()),
            );
            (score > 0).then_some((score, d))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.id.cmp(&a.1.id)));
    scored
        .into_iter()
        .map(|(_, d)| d)
        .take(MAX_SEARCH)
        .collect()
}

/// One decision on one line: `#id [kind] title: body`, with its status when it
/// isn't active.
pub fn line(d: &Decision) -> String {
    let mut text = crate::stale::head(d);
    if d.status != DecisionStatus::Active {
        text.push_str(&format!(" ({})", d.status.as_str()));
    }
    let body = d.body.split_whitespace().collect::<Vec<_>>().join(" ");
    if !body.is_empty() {
        text.push_str(&format!(": {body}"));
    }
    text
}

/// The decisions a prompt bears on, for the hook to add to it; empty for none.
pub fn prompt_section(found: &[&Decision], valk: &str) -> String {
    if found.is_empty() {
        return String::new();
    }
    let mut text = String::from(
        "Project decisions that bear on this: the user's past reasoning, dated. This \
         request overrides them; if it conflicts with one, mention that in a line, do \
         what's asked, and propose a replacement with `",
    );
    text.push_str(valk);
    text.push_str(" decide --supersedes <id>`.\n");
    for d in found {
        let body = d.body.split_whitespace().collect::<Vec<_>>().join(" ");
        text.push_str(&format!("- {}", crate::stale::head(d)));
        if !body.is_empty() {
            text.push_str(": ");
            text.push_str(&clip(
                &body,
                PROMPT_BODY,
                &format!("{valk} decisions show {}", d.id),
            ));
        }
        text.push('\n');
    }
    text
}

/// `text` cut to `max` bytes at a word, saying where the rest is.
pub(crate) fn clip(text: &str, max: usize, rest: &str) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let cut = text[..end].rfind(' ').unwrap_or(end);
    format!("{}… (`{rest}` has the rest)", text[..cut].trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(id: u32, kind: DecisionKind, title: &str, body: &str) -> Decision {
        Decision {
            id,
            project: "/r".into(),
            title: title.into(),
            body: body.into(),
            kind,
            status: DecisionStatus::Active,
            created: 0,
            updated: 0,
            supersedes: None,
            superseded_by: None,
            pinned: false,
            scope: Vec::new(),
            proposed_scope: None,
            scope_asked: false,
            provenance: Default::default(),
            fresh: Default::default(),
        }
    }

    #[test]
    fn short_words_match_whole_words_and_filler_is_dropped() {
        // "it" says nothing.
        assert_eq!(query_words("nothing like it"), vec!["like", "nothing"]);
        assert_eq!(query_words("zebra it"), vec!["zebra"]);
        // A query that's all filler still searches for something.
        assert_eq!(query_words("it is"), vec!["is", "it"]);
        let ci = query_words("ci");
        assert_eq!(ci, vec!["ci"]);
        assert_eq!(score(&ci, "the exit code was 1"), 0);
        assert_eq!(score(&ci, "a decision about logging"), 0);
        assert_eq!(score(&ci, "CI failed on main"), 1);
        assert_eq!(score(&ci, "ci/windows: red"), 1);
        // Three letters and up still match inside a word.
        assert_eq!(score(&query_words("proto"), "the protocol types"), 1);
    }

    fn ids(v: &[&Decision]) -> Vec<u32> {
        v.iter().map(|d| d.id).collect()
    }

    /// Eight unrelated decisions, so no word is common by being in half of few.
    fn filler() -> Vec<Decision> {
        filler_from(100)
    }

    fn filler_from(from: u32) -> Vec<Decision> {
        [
            "Pair devices with a short code",
            "Rain animates under reduced motion",
            "Use Alt chords for keybinds",
            "Tags never move once published",
            "Release with release-please",
            "Keep idea capture out of the tool",
            "Lanes come from sessions",
            "Bamboo reports build status",
        ]
        .iter()
        .enumerate()
        .map(|(i, t)| d(from + i as u32, DecisionKind::Decision, t, ""))
        .collect()
    }

    #[test]
    fn a_prompt_gets_the_decisions_it_shares_words_with_best_first() {
        let mut known = filler();
        known.push(d(
            1,
            DecisionKind::Gotcha,
            "Run shellcheck on shell scripts before pushing",
            "CI lints them and fails on SC2015.",
        ));
        known.push(d(
            2,
            DecisionKind::Decision,
            "Shell completions are generated, not written",
            "clap_complete writes them at build time.",
        ));
        let prompt = "the install scripts fail shellcheck in CI, can you fix them?";
        assert_eq!(ids(&for_prompt(prompt, &known, &BTreeSet::new())), [1]);
        // Two words, but none of them in the title: the body alone is too loose.
        assert!(for_prompt("build time with clap_complete", &known, &BTreeSet::new()).is_empty());
        assert_eq!(
            ids(&for_prompt(
                "shell completions at build time",
                &known,
                &BTreeSet::new()
            )),
            [2]
        );
    }

    #[test]
    fn two_everyday_words_arent_enough() {
        let mut known = filler();
        known.extend(filler_from(200));
        known.push(d(
            1,
            DecisionKind::Fix,
            "Open the PR with gh api on a server error",
            "",
        ));
        known.push(d(
            2,
            DecisionKind::Gotcha,
            "The web server holds the phone's session",
            "",
        ));
        known.push(d(
            3,
            DecisionKind::Decision,
            "Open files from the server pane",
            "",
        ));
        // "open" and "server" are in two and three decisions: 1/2 + 1/3 < 1.
        assert!(for_prompt("open the server", &known, &BTreeSet::new()).is_empty());
        // "phone", in one, carries it.
        assert_eq!(
            ids(&for_prompt(
                "the server drops the phone",
                &known,
                &BTreeSet::new()
            )),
            [2]
        );
    }

    #[test]
    fn what_the_session_had_skills_and_policies_and_proposals_are_left_out() {
        let mut known = filler();
        known.push(d(1, DecisionKind::Gotcha, "Run shellcheck on scripts", ""));
        known.push(d(2, DecisionKind::Skill, "Run shellcheck on scripts", ""));
        known.push(d(3, DecisionKind::Policy, "Run shellcheck on scripts", ""));
        let mut proposed = d(4, DecisionKind::Gotcha, "Run shellcheck on scripts", "");
        proposed.status = DecisionStatus::Proposed;
        known.push(proposed);
        let prompt = "run shellcheck on the scripts";
        assert_eq!(ids(&for_prompt(prompt, &known, &BTreeSet::new())), [1]);
        assert!(for_prompt(prompt, &known, &BTreeSet::from([1])).is_empty());
    }

    #[test]
    fn a_word_most_decisions_have_doesnt_count_and_three_at_most() {
        // Every one is about the daemon; only the one about sockets is meant.
        let mut known: Vec<Decision> = (1..=8)
            .map(|i| {
                d(
                    i,
                    DecisionKind::Decision,
                    &format!("Daemon thing number{i}"),
                    "The daemon restarts.",
                )
            })
            .collect();
        known.push(d(
            9,
            DecisionKind::Gotcha,
            "Daemon socket path limit",
            "107 bytes.",
        ));
        let prompt = "the daemon restarts on a long socket path";
        assert_eq!(ids(&for_prompt(prompt, &known, &BTreeSet::new())), [9]);
        // Four words, each in four decisions, weigh one: all four match.
        let many: Vec<Decision> = (1..=4)
            .map(|i| {
                d(
                    i,
                    DecisionKind::Decision,
                    &format!("Alpha beta gamma delta {i}"),
                    "",
                )
            })
            .chain(filler())
            .chain(filler_from(200))
            .collect();
        assert_eq!(
            for_prompt("alpha beta gamma delta", &many, &BTreeSet::new()).len(),
            MAX_PROMPT
        );
    }

    #[test]
    fn a_long_body_is_clipped_at_a_word_and_says_where_the_rest_is() {
        let body = "word ".repeat(200);
        let one = d(7, DecisionKind::Gotcha, "Title", &body);
        let text = prompt_section(&[&one], "valk");
        assert!(text.contains("- #7 [gotcha] Title: word word"));
        assert!(text.contains("word… (`valk decisions show 7` has the rest)"));
        assert!(text.len() < PROMPT_BODY + 300);
        assert!(prompt_section(&[], "valk").is_empty());
    }

    #[test]
    fn the_prompt_section_dates_each_decision_and_puts_this_request_first() {
        let mut one = d(7, DecisionKind::Decision, "Title", "Body");
        // 2026-11-02, when the user accepted it.
        one.fresh.confirmed = 1_793_577_600;
        let text = prompt_section(&[&one], "valk");
        assert!(
            text.contains("- #7 [decision, 2026-11-02] Title: Body"),
            "{text}"
        );
        assert!(text.contains("This request overrides them"), "{text}");
        assert!(text.contains("`valk decide --supersedes <id>`"), "{text}");
        assert!(!text.contains("follow them"), "{text}");
        // Never dated: no date rather than 1970.
        let undated = prompt_section(&[&d(8, DecisionKind::Gotcha, "T", "")], "valk");
        assert!(undated.contains("- #8 [gotcha] T\n"), "{undated}");
    }

    #[test]
    fn search_ranks_by_words_matched_and_skips_inactive_unless_asked() {
        let mut retired = d(3, DecisionKind::Decision, "Use npm", "");
        retired.status = DecisionStatus::Retired;
        let list = [
            d(1, DecisionKind::Decision, "Use pnpm for installs", ""),
            d(
                2,
                DecisionKind::Decision,
                "Use pnpm workspaces for installs of tools",
                "",
            ),
            retired,
        ];
        assert_eq!(ids(&search(&list, "pnpm installs tools", false)), [2, 1]);
        assert_eq!(ids(&search(&list, "npm", false)), [2, 1]);
        assert_eq!(ids(&search(&list, "npm", true)), [3, 2, 1]);
        let mut proposed = d(4, DecisionKind::Decision, "Use npm everywhere", "");
        proposed.status = DecisionStatus::Proposed;
        assert!(search(&[proposed], "npm", true).is_empty());
        assert!(search(&list, "kubernetes", true).is_empty());
    }
}
