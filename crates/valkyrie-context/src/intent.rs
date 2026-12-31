//! An item's intent as the backlog keeps it (backlog #731): cleaned, one draft at a
//! time, accepted only as the user saw it, and in briefs once it's theirs.

use crate::backlog::Backlog;
use crate::shown;
use anyhow::{Result, anyhow, bail};
use valkyrie_proto::{Intent, IntentEdit, Item, ItemStatus, SessionId};

/// Longest `why` or `see`: a paragraph or two, not the plan.
pub const MAX_TEXT: usize = 2000;
/// Longest entry of a list, and most entries in one.
pub const MAX_ENTRY: usize = 500;
pub const MAX_ENTRIES: usize = 20;

/// What an agent that didn't write a draft reads in its place (ADR-0007 §4).
const WITHHELD: &str = "(A draft the user hasn't accepted yet: its text isn't shown to agents. \
                        Don't build from it or guess at it; the user reads it on the item.)";

/// `new` as it's kept: plain text within the caps, single-line entries, nothing blank.
/// Who wrote it and when is the caller's to fill in, never the client's.
fn clean(new: &Intent) -> Result<Intent> {
    let prose = |name: &str, text: &str| {
        let text = shown(text, true).trim().to_owned();
        if text.chars().count() > MAX_TEXT {
            bail!("{name} is over {MAX_TEXT} characters");
        }
        Ok(text)
    };
    let list = |name: &str, entries: &[String]| {
        let mut out: Vec<String> = Vec::new();
        for entry in entries {
            let entry = crate::backlog::one_line(&shown(entry, false));
            if entry.is_empty()
                || out
                    .iter()
                    .any(|had| valkyrie_proto::intent::same_check(had, &entry))
            {
                continue;
            }
            if entry.chars().count() > MAX_ENTRY {
                bail!("a line under {name} is over {MAX_ENTRY} characters");
            }
            out.push(entry);
        }
        if out.len() > MAX_ENTRIES {
            bail!("{name} has over {MAX_ENTRIES} lines");
        }
        Ok(out)
    };
    use valkyrie_proto::intent::{ASSUMED, DONE_WHEN, NOT_DOING, SEE, WHY};
    Ok(Intent {
        why: prose(WHY, &new.why)?,
        see: prose(SEE, &new.see)?,
        done_when: list(DONE_WHEN, &new.done_when)?,
        not_doing: list(NOT_DOING, &new.not_doing)?,
        assumed: list(ASSUMED, &new.assumed)?,
        ..Intent::default()
    })
}

/// Refuses unless `seen` is the draft that waits on `item`. Its `boot` isn't
/// compared: it's over 2^53, so a browser sends back a rounded one (#755). Nor are its
/// `edits`, which a client from before them leaves out: the parts say the same.
fn same_draft(item: &Item, seen: &Intent) -> Result<()> {
    let same = |draft: &Intent| {
        let boot = draft.boot;
        *draft
            == Intent {
                boot,
                edits: draft.edits.clone(),
                ..seen.clone()
            }
    };
    match &item.intent_draft {
        Some(draft) if same(draft) => Ok(()),
        Some(_) => bail!(
            "#{}'s draft intent changed since you read it: read it again",
            item.number
        ),
        None => bail!("#{} has no draft intent waiting", item.number),
    }
}

/// The user's own `new` on `item`, accepted as it's saved. `draft` is the one it was
/// edited from, which it settles.
pub(crate) fn set(item: &mut Item, new: &Intent, draft: Option<&Intent>, now: u64) -> Result<()> {
    let new = clean(new)?;
    if let Some(seen) = draft {
        same_draft(item, seen)?;
        item.intent_draft = None;
        if new.is_empty() {
            return Ok(());
        }
    }
    item.intent = (!new.is_empty()).then(|| Intent {
        by: "human".into(),
        at: now,
        ..new
    });
    Ok(())
}

pub(crate) fn accept(item: &mut Item, seen: &Intent) -> Result<()> {
    same_draft(item, seen)?;
    let agreed = item.agreed();
    item.intent = item.intent_draft.take().map(|draft| match agreed {
        // Still whose it was: the agent changed some lines of it.
        Some(agreed) if draft.is_change() => Intent {
            by: agreed.by,
            session: agreed.session,
            boot: agreed.boot,
            edits: Vec::new(),
            ..draft
        },
        _ => draft,
    });
    Ok(())
}

pub(crate) fn discard(item: &mut Item, seen: &Intent) -> Result<()> {
    same_draft(item, seen)?;
    item.intent_draft = None;
    Ok(())
}

/// The user's own `edits` to what's agreed, made as they're sent.
pub(crate) fn change(item: &mut Item, edits: &[IntentEdit], now: u64) -> Result<()> {
    let new = changed(item, None, edits)?;
    let agreed = Intent {
        edits: Vec::new(),
        ..new.unwrap_or_default()
    };
    set(item, &agreed, None, now)
}

/// What's agreed for `item` with `edits` on top of the change in `draft`.
fn changed(item: &Item, draft: Option<&Intent>, edits: &[IntentEdit]) -> Result<Option<Intent>> {
    let n = item.number;
    let Some(agreed) = item.agreed() else {
        bail!(match item.status {
            ItemStatus::Proposed =>
                format!("the user hasn't accepted #{n}: change its own words with `valk todo edit`"),
            _ => format!("nothing is agreed for #{n} yet, so there's nothing to change"),
        });
    };
    let edits: Vec<IntentEdit> = edits.iter().map(clean_edit).collect();
    agreed
        .changed(draft, &edits)
        .map_err(|e| anyhow!("#{n}: {e}"))
}

/// `e` as `clean` keeps the part it's in, so the two compare.
fn clean_edit(e: &IntentEdit) -> IntentEdit {
    let line = |text: &str| match e.part.prose() {
        true => shown(text, true).trim().to_owned(),
        false => crate::backlog::one_line(&shown(text, false)),
    };
    IntentEdit {
        part: e.part,
        was: line(&e.was),
        now: line(&e.now),
    }
}

/// Keeps the change that waits on `item` a change to what's agreed now, which the
/// user may just have edited: accepting it never takes that back. Lines that no
/// longer fit are left out, and the draft goes with the last of them.
pub(crate) fn follow(item: &mut Item) {
    if item.status != ItemStatus::Open {
        return;
    }
    let Some(draft) = item.intent_change() else {
        return;
    };
    let new = item.agreed().and_then(|agreed| agreed.with(&draft.edits));
    let (by, session, boot, at) = (draft.by.clone(), draft.session, draft.boot, draft.at);
    item.intent_draft = new.map(|new| Intent {
        by,
        session,
        boot,
        at,
        ..new
    });
}

/// What the agent that proposed a change is told once the user answered it.
pub fn told(item: &Item) -> Option<String> {
    let answer = item.intent_answer.as_ref().filter(|_| !item.closed())?;
    let n = item.number;
    let agreed = item.agreed().map(|i| i.text()).unwrap_or_default();
    Some(match answer.accepted {
        true => format!(
            "Valkyrie: the user answered your change to the intent of #{n}. This is what's agreed now, so build to it, and show each \"Done when\" line that has no proof yet:\n\n{agreed}"
        ),
        false => format!(
            "Valkyrie: the user turned down your change to the intent of #{n}. Leave it out. What's agreed stands:\n\n{agreed}"
        ),
    })
}

/// How the agent building `item` proposes a change to what's agreed.
pub(crate) const CHANGE: &str = " If I tell you something while you build that changes what I'd get or how I'd check it, propose those lines, not a new intent: `valk todo intent --add \"<line>\"`, `--reword \"<line, as written>\" \"<new>\"` or `--drop \"<line>\"` (a \"Done when\" line, or `Not doing: <line>` for another part). I accept it on the item; until I do, build what's agreed and leave the change out. A remark on how you do it, on wording or on a small fix changes none of that: just do it, and ask nothing.";

impl Backlog {
    /// Keeps the agent `by`'s `edits` to what's agreed for item `id` as its draft, on
    /// top of a change of its own that waits. Taking back all of that ends it.
    pub fn draft_change(
        &self,
        id: u32,
        edits: &[IntentEdit],
        by: &str,
        session: Option<SessionId>,
        boot: u64,
        now: u64,
    ) -> Result<Item> {
        let mut item = self.get(id)?;
        if item.closed() {
            bail!("#{} is {}", item.number, item.status.as_str());
        }
        if let Some(d) = &item.intent_draft {
            let own = session.is_some() && d.session == session && d.boot == boot;
            if !d.is_change() || !own {
                bail!(
                    "{}'s {} for #{} waits on the user: they answer that first",
                    d.by,
                    if d.is_change() {
                        "change"
                    } else {
                        "draft intent"
                    },
                    item.number
                );
            }
        }
        item.intent_draft = match changed(&item, item.intent_draft.as_ref(), edits)? {
            Some(new) => Some(Intent {
                by: by.to_owned(),
                session,
                boot,
                at: now,
                edits: new.edits.clone(),
                ..clean(&new)?
            }),
            None => None,
        };
        item.updated = now;
        self.write(&item)?;
        Ok(item)
    }

    /// Notes that an agent heard the user's answer to its change of item `id`.
    pub fn change_heard(&self, id: u32) -> Result<Item> {
        let mut item = self.get(id)?;
        item.intent_answer = None;
        self.write(&item)?;
        Ok(item)
    }

    /// Keeps the agent `by`'s `new` on item `id` as its draft, in place of any that
    /// waited. `session` is the agent's, on the daemon `boot`.
    pub fn draft_intent(
        &self,
        id: u32,
        new: &Intent,
        by: &str,
        session: Option<SessionId>,
        boot: u64,
        now: u64,
    ) -> Result<Item> {
        let mut item = self.get(id)?;
        if item.closed() {
            bail!("#{} is {}", item.number, item.status.as_str());
        }
        if item.intent_change().is_some() {
            bail!(
                "a change to #{}'s intent waits on the user: they answer that first",
                item.number
            );
        }
        let new = clean(new)?;
        if new.is_empty() {
            bail!("the intent says nothing");
        }
        item.intent_draft = Some(Intent {
            by: by.to_owned(),
            session,
            boot,
            at: now,
            ..new
        });
        // More from its refining agent, after the user settled the last one.
        if let Some(r) = &mut item.refining
            && Some(r.session) == session
            && r.boot == boot
        {
            r.settled = false;
        }
        item.updated = now;
        self.write(&item)?;
        Ok(item)
    }
}

/// Takes the draft's text out of `item` before an agent sees it, unless that agent
/// wrote it: `reader` is its session, on the daemon `boot`. It still sees that one
/// waits, and whose.
pub fn withhold(item: &mut Item, reader: Option<SessionId>, boot: u64) {
    let Some(draft) = &mut item.intent_draft else {
        return;
    };
    let author = draft.session.is_some() && draft.session == reader && draft.boot == boot;
    if !author {
        *draft = Intent {
            why: WITHHELD.into(),
            by: std::mem::take(&mut draft.by),
            session: draft.session,
            boot: draft.boot,
            at: draft.at,
            ..Intent::default()
        };
    }
}

/// `item`'s accepted intent, for a brief that just gave its words; empty without one,
/// so such a brief is what it was. A draft is never mentioned.
pub(crate) fn brief(item: &Item) -> String {
    match &item.intent {
        Some(i) => format!(
            "\nThe intent I agreed for it. Where it differs from what's written above, the intent holds:\n\n{}",
            i.text()
        ),
        None => String::new(),
    }
}

/// The same for the feature a piece belongs to, cut as the feature's body is.
pub(crate) fn parent_brief(parent: &Item, cut: impl Fn(&str) -> String) -> String {
    match &parent.intent {
        Some(i) => format!(
            "\nThe intent I agreed for all of #{}:\n\n{}\n",
            parent.number,
            cut(&i.text())
        ),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backlog::{Lead, brief as launch_brief, brief_with, review_brief};
    use valkyrie_proto::{ItemChange, ItemStatus, NewItem};

    struct Temp(std::path::PathBuf);

    impl Temp {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            let n = N.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("valkyrie-intent-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn intent(check: &str) -> Intent {
        Intent {
            why: format!("why {check}"),
            done_when: vec![check.into()],
            ..Intent::default()
        }
    }

    fn add(b: &Backlog, title: &str, parent: Option<u32>) -> Item {
        let new = NewItem {
            title: title.into(),
            body: format!("the words of {title}"),
            parent,
            ..NewItem::default()
        };
        b.add(&new, "human", 1).unwrap()
    }

    fn save(b: &Backlog, id: u32, new: Intent, draft: Option<Intent>) -> Result<Item> {
        let change = ItemChange::Intent {
            intent: Box::new(new),
            draft: draft.map(Box::new),
            pieces: None,
        };
        b.change(id, &change, 9)
    }

    fn accept(b: &Backlog, id: u32, draft: Intent) -> Result<Item> {
        let draft = Box::new(draft);
        b.change(
            id,
            &ItemChange::AcceptIntent {
                draft,
                pieces: None,
            },
            9,
        )
    }

    #[test]
    fn the_users_is_accepted_as_saved_and_an_empty_one_clears_it() {
        let dir = Temp::new();
        let b = Backlog::new(&dir.0);
        let id = add(&b, "one", None).id;
        let mut forged = intent("  it \u{1b}works ");
        (forged.by, forged.session) = ("claude".into(), Some(4));
        let i = save(&b, id, forged, None).unwrap().intent.unwrap();
        assert_eq!((i.by.as_str(), i.session, i.at), ("human", None, 9));
        assert_eq!(i.done_when, ["it works"], "cleaned");
        assert_eq!(b.get(id).unwrap().body, "the words of one");
        let gone = save(&b, id, Intent::default(), None).unwrap();
        assert_eq!(gone.intent, None);
        let long = intent(&"x".repeat(MAX_ENTRY + 1));
        let err = save(&b, id, long, None).unwrap_err().to_string();
        assert!(err.contains("Done when"), "{err}");
    }

    #[test]
    fn a_draft_is_accepted_only_as_it_was_read() {
        let dir = Temp::new();
        let b = Backlog::new(&dir.0);
        let id = add(&b, "one", None).id;
        save(&b, id, intent("mine"), None).unwrap();
        // The same second, the same agent: still another draft.
        let first = b.draft_intent(id, &intent("a"), "claude", Some(4), 7, 5);
        let read = first.unwrap().intent_draft.unwrap();
        b.draft_intent(id, &intent("b"), "claude", Some(4), 7, 5)
            .unwrap();
        for refused in [
            accept(&b, id, read.clone()),
            save(&b, id, intent("edited"), Some(read.clone())),
        ] {
            let err = refused.unwrap_err().to_string();
            assert!(err.contains("changed since"), "{err}");
        }
        let now = b.get(id).unwrap();
        assert_eq!(now.checks(), ["mine"], "the accepted one holds meanwhile");
        let taken = accept(&b, id, now.intent_draft.unwrap()).unwrap();
        assert_eq!(
            (taken.checks(), taken.intent_draft),
            (vec!["b".into()], None)
        );
        assert_eq!(taken.intent.unwrap().by, "claude");
        assert!(accept(&b, id, read).is_err(), "nothing waits");
    }

    /// A browser holds whole numbers exactly up to 2^53, and a daemon's boot is in
    /// nanoseconds, so the draft comes back with another one (#755).
    #[test]
    fn a_draft_read_in_a_browser_is_accepted_edited_and_discarded() {
        const BOOT: u64 = 1_798_613_516_703_613_457;
        let dir = Temp::new();
        let b = Backlog::new(&dir.0);
        let id = add(&b, "one", None).id;
        let read = |text: &str| {
            let item = b.draft_intent(id, &intent(text), "claude", Some(4), BOOT, 5);
            let mut draft = item.unwrap().intent_draft.unwrap();
            draft.boot = draft.boot as f64 as u64;
            assert_ne!(draft.boot, BOOT, "rounded, as a browser does");
            draft
        };
        let discard = |draft: Intent| {
            let draft = Box::new(draft);
            b.change(
                id,
                &ItemChange::DiscardIntent {
                    draft,
                    pieces: None,
                },
                9,
            )
        };
        let results = [
            ("accept", accept(&b, id, read("a"))),
            ("edit", save(&b, id, intent("better"), Some(read("b")))),
            ("discard", discard(read("c"))),
        ];
        let refused: Vec<_> = results
            .iter()
            .filter_map(|(what, r)| Some(format!("{what}: {}", r.as_ref().err()?)))
            .collect();
        assert!(refused.is_empty(), "{refused:#?}");

        // One that really changed is still refused: its words, its author, or when.
        let draft = read("d");
        let changed = [
            Intent {
                why: "x".into(),
                ..draft.clone()
            },
            Intent {
                see: "x".into(),
                ..draft.clone()
            },
            Intent {
                done_when: vec!["x".into()],
                ..draft.clone()
            },
            Intent {
                not_doing: vec!["x".into()],
                ..draft.clone()
            },
            Intent {
                assumed: vec!["x".into()],
                ..draft.clone()
            },
            Intent {
                by: "codex".into(),
                ..draft.clone()
            },
            Intent {
                at: 6,
                ..draft.clone()
            },
        ];
        for other in changed {
            for refused in [
                accept(&b, id, other.clone()),
                save(&b, id, intent("edited"), Some(other.clone())),
                discard(other.clone()),
            ] {
                let err = refused.unwrap_err().to_string();
                assert!(err.contains("changed since"), "{other:?}: {err}");
            }
        }
        assert!(discard(draft).is_ok(), "it still waited");
    }

    #[test]
    fn a_draft_edited_or_discarded_is_settled() {
        let dir = Temp::new();
        let b = Backlog::new(&dir.0);
        let id = add(&b, "one", None).id;
        let draft = |text: &str| {
            let item = b.draft_intent(id, &intent(text), "claude", Some(4), 7, 5);
            item.unwrap().intent_draft.unwrap()
        };
        let edited = save(&b, id, intent("better"), Some(draft("a"))).unwrap();
        assert_eq!(
            (edited.checks(), &edited.intent_draft),
            (vec!["better".to_owned()], &None)
        );
        // Saved empty: the draft goes, the accepted one stays.
        let emptied = save(&b, id, Intent::default(), Some(draft("b"))).unwrap();
        assert_eq!(
            (emptied.checks(), &emptied.intent_draft),
            (vec!["better".to_owned()], &None)
        );
        let change = ItemChange::DiscardIntent {
            draft: Box::new(draft("c")),
            pieces: None,
        };
        let gone = b.change(id, &change, 9).unwrap();
        assert_eq!(
            (gone.checks(), gone.intent_draft),
            (vec!["better".to_owned()], None)
        );
    }

    #[test]
    fn accepting_an_item_leaves_its_draft_waiting() {
        let dir = Temp::new();
        let b = Backlog::new(&dir.0);
        let id = b
            .add(
                &NewItem {
                    title: "x".into(),
                    ..Default::default()
                },
                "claude",
                1,
            )
            .unwrap()
            .id;
        b.draft_intent(id, &intent("a"), "claude", Some(4), 7, 5)
            .unwrap();
        let status = ItemStatus::Open;
        let item = b.change(id, &ItemChange::Status { status }, 9).unwrap();
        assert_eq!((item.status, &item.intent), (ItemStatus::Open, &None));
        assert!(item.intent_draft.is_some());
    }

    #[test]
    fn only_its_author_reads_a_draft() {
        let dir = Temp::new();
        let b = Backlog::new(&dir.0);
        let id = add(&b, "one", None).id;
        let item = b
            .draft_intent(id, &intent("secret"), "claude", Some(4), 7, 5)
            .unwrap();
        let read = |reader, boot| {
            let mut i = item.clone();
            withhold(&mut i, reader, boot);
            serde_json::to_string(&i).unwrap()
        };
        assert!(read(Some(4), 7).contains("secret"));
        for (reader, boot) in [(Some(5), 7), (Some(4), 8), (None, 7)] {
            let said = read(reader, boot);
            assert!(!said.contains("secret"), "{said}");
            assert!(said.contains("hasn't accepted yet"), "{said}");
        }
    }

    /// The launch brief of an item with no intent, up to the closing note, which
    /// others add to. Reword a brief on purpose and this is the one place to follow.
    const PLAIN: &str = "Build this feature from my backlog. It was written down quickly, so read the relevant code first and give me a short plan. If anything about what I want is unclear, ask me before writing code.\n\n# one\n\nthe words of one\n";

    #[test]
    fn an_accepted_intent_is_in_every_brief_and_a_draft_in_none() {
        let dir = Temp::new();
        let b = Backlog::new(&dir.0);
        let feature = add(&b, "one", None).id;
        let url = "https://github.com/o/r/pull/7";
        let plain = b.get(feature).unwrap();
        assert!(launch_brief(&plain, &[]).starts_with(&format!("{PLAIN}\n(This is item #1 ")));

        let piece = add(&b, "two", Some(feature)).id;
        // Its own launch, its piece's, a reviewer's, and as the one driving them.
        let briefs = || {
            let items = b.load();
            let (f, p) = (b.get(feature).unwrap(), b.get(piece).unwrap());
            [
                brief_with(&f, &[], &|_| None, &Lead::default()),
                launch_brief(&p, &items),
                review_brief(&f, url, None, None),
                launch_brief(&f, &items),
            ]
        };
        let before = briefs();
        let drafted = b.draft_intent(feature, &intent("it holds"), "claude", Some(4), 7, 5);
        assert_eq!(briefs(), before, "a draft changes no brief");

        accept(&b, feature, drafted.unwrap().intent_draft.unwrap()).unwrap();
        b.draft_intent(feature, &intent("a newer one"), "claude", Some(4), 7, 5)
            .unwrap();
        for (now, was) in briefs().iter().zip(&before) {
            assert!(now.contains("Done when:\n- it holds\n"), "{now}");
            assert!(!now.contains("a newer one"), "{now}");
            assert!(now.len() > was.len());
        }
        let f = b.get(feature).unwrap();
        let without = briefs()[0].replacen(&brief(&f), "", 1);
        // Its checks bring how to prove them (#736).
        let asked = crate::check_proof::ask(&f);
        assert!(!asked.is_empty());
        let without = without.replacen(&asked, "", 1);
        assert_eq!(without, before[0], "it adds the intent and nothing else");
    }

    fn propose(b: &Backlog, id: u32, edits: &[IntentEdit]) -> Result<Item> {
        b.draft_change(id, edits, "claude", Some(4), 7, 5)
    }

    fn mine(b: &Backlog, id: u32, checks: &[&str]) -> Item {
        let done_when = checks.iter().map(|c| c.to_string()).collect();
        let new = Intent {
            done_when,
            ..intent("x")
        };
        save(b, id, new, None).unwrap()
    }

    #[test]
    fn a_change_waits_beside_what_stands_until_its_accepted() {
        let dir = Temp::new();
        let b = Backlog::new(&dir.0);
        let id = add(&b, "one", None).id;
        let agreed = mine(&b, id, &["it saves", "it prints"]).intent.unwrap();
        let edits = [
            IntentEdit::add(" it  \u{1b}exports "),
            IntentEdit::reword(&agreed, "it prints", "").unwrap(),
        ];
        let item = propose(&b, id, &edits).unwrap();
        assert_eq!(item.checks(), ["it saves", "it prints"], "it stands");
        assert!(!launch_brief(&item, &[]).contains("it exports"));
        assert_eq!(item.held(), Some(valkyrie_proto::Held::Change));
        // Another says it instead, or an agent sends a whole one over it.
        let other = b.draft_change(id, &edits, "codex", Some(5), 7, 6);
        assert!(other.unwrap_err().to_string().contains("answer that first"));
        let whole = b.draft_intent(id, &intent("all new"), "claude", Some(4), 7, 6);
        assert!(whole.is_err());

        let draft = item.intent_draft.unwrap();
        assert_eq!(draft.edits.len(), 2);
        let taken = accept(&b, id, draft).unwrap();
        assert_eq!(taken.checks(), ["it saves", "it exports"]);
        let now = taken.intent.as_ref().unwrap();
        assert_eq!((now.by.as_str(), now.is_change()), ("human", false));
        let told = told(&taken).unwrap();
        assert!(told.contains("- it exports"), "{told}");
        assert_eq!(super::told(&b.change_heard(id).unwrap()), None);
    }

    #[test]
    fn a_change_turned_down_leaves_the_intent_and_says_so() {
        let dir = Temp::new();
        let b = Backlog::new(&dir.0);
        let id = add(&b, "one", None).id;
        mine(&b, id, &["it saves"]);
        let item = propose(&b, id, &[IntentEdit::add("it exports")]).unwrap();
        // From a client that knows no edits.
        let mut draft = item.intent_draft.unwrap();
        draft.edits.clear();
        let change = ItemChange::DiscardIntent {
            draft: Box::new(draft),
            pieces: None,
        };
        let item = b.change(id, &change, 9).unwrap();
        assert_eq!(
            (item.checks(), &item.intent_draft),
            (vec!["it saves".into()], &None)
        );
        let told = told(&item).unwrap();
        assert!(
            told.contains("turned down") && !told.contains("exports"),
            "{told}"
        );
    }

    #[test]
    fn your_edit_meanwhile_is_never_taken_back() {
        let dir = Temp::new();
        let b = Backlog::new(&dir.0);
        let id = add(&b, "one", None).id;
        mine(&b, id, &["it saves"]);
        propose(&b, id, &[IntentEdit::add("it exports")]).unwrap();
        let item = mine(&b, id, &["it saves twice"]);
        let draft = item.intent_draft.unwrap();
        assert_eq!(draft.done_when, ["it saves twice", "it exports"]);
        // Written in yourself, it's nothing to ask any more, and its agent hears.
        let item = mine(&b, id, &["it saves twice", "it exports"]);
        assert_eq!(item.intent_draft, None);
        assert!(told(&item).unwrap().contains("- it exports"));
    }

    #[test]
    fn a_done_when_list_in_the_items_words_takes_a_change_too() {
        let dir = Temp::new();
        let b = Backlog::new(&dir.0);
        let new = NewItem {
            title: "x".into(),
            body: "Words.\n\nDone when:\n- it saves".into(),
            ..NewItem::default()
        };
        let id = b.add(&new, "human", 1).unwrap().id;
        let item = propose(&b, id, &[IntentEdit::add("it exports")]).unwrap();
        assert_eq!(item.checks(), ["it saves"]);
        let taken = accept(&b, id, item.intent_draft.unwrap()).unwrap();
        assert_eq!(taken.checks(), ["it saves", "it exports"]);
        assert_eq!(taken.body, new.body);
        // With nothing agreed there's nothing to change, or to ask.
        let bare = add(&b, "two", None).id;
        let err = propose(&b, bare, &[IntentEdit::add("it exports")]).unwrap_err();
        assert!(err.to_string().contains("nothing is agreed"), "{err}");
        assert_eq!(b.get(bare).unwrap().intent_draft, None);
    }

    #[test]
    fn your_own_change_is_made_as_its_sent() {
        let dir = Temp::new();
        let b = Backlog::new(&dir.0);
        let id = add(&b, "one", None).id;
        mine(&b, id, &["it saves"]);
        let edits = vec![IntentEdit::add("it exports")];
        let item = b
            .change(id, &ItemChange::ChangeIntent { edits }, 9)
            .unwrap();
        assert_eq!(item.checks(), ["it saves", "it exports"]);
        assert!(item.intent_draft.is_none() && !item.intent.unwrap().is_change());
    }

    #[test]
    fn a_change_takes_no_proposed_piece_with_it() {
        let dir = Temp::new();
        let b = Backlog::new(&dir.0);
        let id = add(&b, "one", None).id;
        mine(&b, id, &["it saves"]);
        let mut piece = add(&b, "two", Some(id));
        (piece.status, piece.filed_by) = (ItemStatus::Proposed, Some((7, 4)));
        b.write(&piece).unwrap();
        let item = propose(&b, id, &[IntentEdit::add("it exports")]).unwrap();
        let all = b.load();
        assert!(item.draft_pieces(&all).is_empty());
        assert!(piece.comes_with(&all).is_none(), "it waits by itself");
    }
}
