//! An item's intent as the backlog keeps it (backlog #731): cleaned, one draft at a
//! time, accepted only as the user saw it, and in briefs once it's theirs.

use crate::backlog::Backlog;
use crate::shown;
use anyhow::{Result, bail};
use valkyrie_proto::{Intent, Item, SessionId};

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
/// compared: it's over 2^53, so a browser sends back a rounded one (#755).
fn same_draft(item: &Item, seen: &Intent) -> Result<()> {
    let same = |draft: &Intent| {
        let boot = draft.boot;
        *draft
            == Intent {
                boot,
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
    item.intent = item.intent_draft.take();
    Ok(())
}

pub(crate) fn discard(item: &mut Item, seen: &Intent) -> Result<()> {
    same_draft(item, seen)?;
    item.intent_draft = None;
    Ok(())
}

impl Backlog {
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
        let without = without.replacen(asked, "", 1);
        assert_eq!(without, before[0], "it adds the intent and nothing else");
    }
}
