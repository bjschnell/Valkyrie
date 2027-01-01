//! Refining an item (backlog #732): what its agent is told, and the pieces it
//! proposes, settled with its draft intent as one.

use crate::backlog::{Backlog, one_line};
use crate::moves::Running;
use anyhow::{Result, bail};
use std::collections::HashMap;
use valkyrie_proto::{
    Door, Item, ItemKind, ItemStatus, Move, MoveKind, Refining, SeenPiece, SessionId,
};

/// The opening of a refining agent's brief.
pub(crate) const REFINE: &str = "Refine this item from my backlog: say back what you think I mean, before anyone builds it. Don't build it.";

const HOW: &str = "
How to go about it:
- First read the code it touches, the decisions that bear on it (`valk decisions search <words>`) and related items (`valk todo list`). Never ask me what those answer.
- Then tell me, in a few plain lines, what you think I mean, and save it as the draft intent in the same turn, so I can read it on the item.
- Ask at most three questions in all, and only about what I want: what it's for, how far it goes, what's enough. Give each a suggested answer, so \"yes\" is a full reply. None is fine. Technical choices are yours: put them under Assumed.
- If it goes against an active decision, say which (its number and title) and what it says, in your reply and under Assumed. Whether to go ahead is my call.
- Take only as much of my time as it needs. A clear bug: how to reproduce it and one stated assumption. A clear small change: two lines. A vague idea: talk it through with me.
- When I correct you or add something (\"also...\"), work it into the draft and save it again. Don't start a second round of questions.
";

const SAVE: &str = "
Save the draft with `valk todo intent N --set -`, each part under its name, any of them left out:

Why:
the problem, and who has it
What you'll see:
the result, in plain words
Done when:
- one check a line, each something that can be seen to be true
Not doing:
- where it stops
Assumed:
- what you decided for me, and any decision it goes against
";

const SPLIT: &str = "
If it's too big for one pull request, propose its pieces as well, one pull request each, each leaving the main branch usable: `valk todo add --parent N -k <kind> \"<title>\" --body -`, with `--after M` where order matters, each body ending in a \"Done when:\" list. If pieces are there already, build on those. I accept or discard the intent and its pieces together, so when I want one changed, edit it (`valk todo edit`), and drop one of yours that no longer fits (`valk todo drop`). Work for one pull request gets no pieces.
";

const PIECE: &str = "
It's already a piece of a feature, so it can't be split further. If it's too big for one pull request, tell me so.
";

const LIMITS: &str = "
Off limits: changing code, commits, branches, pull requests, taking or launching the item, and accepting anything. This folder is a throwaway copy of the main branch, there for you to read.

End each turn with a wrap-up: `valk wrap --stage shaping --you \"answer about #N\"` while you're waiting for an answer, and without `--you` once nothing is left to ask. I accept or discard the draft on the item, and this session then closes.
";

/// What the agent refining `item` is told. Only what the user wrote or accepted:
/// a waiting draft or a proposed piece is named, never quoted (ADR-0007).
pub fn brief(item: &Item, items: &[Item]) -> String {
    let mut text = format!(
        "{REFINE}\n\n# {}\n\nIt's #{}, a {} on my backlog.\n",
        item.title,
        item.number,
        match item.kind {
            ItemKind::Debt => "piece of tech debt",
            k => k.as_str(),
        }
    );
    if !item.body.is_empty() {
        text.push_str(&format!("\n{}\n", item.body));
    }
    text.push_str(&crate::intent::brief(item));
    if !item.attachments.is_empty() {
        text.push_str("\nAttached (screenshots and files; read them):\n");
        for a in &item.attachments {
            text.push_str(&format!("- {}\n", a.display()));
        }
    }
    let parent = item.parent.and_then(|p| items.iter().find(|i| i.id == p));
    if let Some(p) = parent {
        text.push_str(&format!(
            "\nIt's one piece of #{} {}.\n",
            p.number,
            one_line(&p.title)
        ));
        text.push_str(&crate::intent::parent_brief(p, str::to_owned));
    }
    let pieces: Vec<&Item> = (item.children(items).into_iter())
        .filter(|c| c.status != ItemStatus::Proposed && !c.unaccepted)
        .collect();
    if !pieces.is_empty() {
        text.push_str("\nIt already has these pieces:\n");
        for c in pieces {
            text.push_str(&format!(
                "- #{} {} ({})\n",
                c.number,
                one_line(&c.title),
                c.status.as_str()
            ));
        }
    }
    let how = [
        HOW,
        SAVE,
        if parent.is_some() { PIECE } else { SPLIT },
        LIMITS,
    ]
    .concat();
    text.push_str(
        &how.replace("intent N ", &format!("intent {} ", item.number))
            .replace("--parent N", &format!("--parent {}", item.number))
            .replace("#N", &format!("#{}", item.number)),
    );
    text
}

/// The pieces to settle along with `item`'s waiting draft, refused unless `seen`,
/// what was on screen, is what's there now.
pub(crate) fn same_pieces(
    item: &Item,
    seen: Option<&[SeenPiece]>,
    items: &[Item],
) -> Result<Vec<Item>> {
    let Some(seen) = seen else {
        return Ok(Vec::new());
    };
    let now = item.draft_pieces(items);
    let same = now.len() == seen.len() && now.iter().all(|p| seen.contains(&SeenPiece::of(p)));
    if !same {
        bail!(
            "#{}'s proposed pieces changed since you read them: read them again",
            item.number
        );
    }
    Ok(now.into_iter().cloned().collect())
}

/// Refuses settling the proposed piece `item` on its own while the draft it came
/// with waits: they're accepted or discarded together.
pub fn alone(item: &Item, items: &[Item]) -> Result<()> {
    let parent = item.parent.and_then(|p| items.iter().find(|i| i.id == p));
    if let Some(p) = parent
        && p.draft_pieces(items).iter().any(|i| i.id == item.id)
    {
        bail!(
            "#{} comes with #{}'s draft intent: accept or discard that, or edit this piece",
            item.number,
            p.number
        );
    }
    Ok(())
}

/// Leaves each item being refined one row in `moves`: what its agent asks while it
/// asks something, then the draft to accept. Between the two, while it works on the
/// draft, there's none.
pub fn add(moves: &mut Vec<Move>, items: &[Item], running: &[Running], boot: u64) {
    for item in items {
        let Some(r) = item.refining.as_ref().filter(|r| r.boot == boot) else {
            continue;
        };
        let Some(by) = running.iter().find(|s| s.id == r.session) else {
            continue;
        };
        let its = |m: &Move| m.from.contains(&by.key);
        let draft = |m: &Move| {
            m.from.is_empty()
                && m.text.starts_with("accept intent")
                && matches!(m.door, Door::Item { id } if id == item.id)
        };
        let asks = !r.settled && moves.iter().any(|m| its(m) && m.kind == MoveKind::Answer);
        moves.retain(|m| match (its(m), draft(m)) {
            (true, _) => asks && m.kind == MoveKind::Answer,
            (_, true) => !asks && !by.busy,
            _ => true,
        });
        for m in moves.iter_mut() {
            if its(m) {
                m.what = item.title.clone();
            } else if draft(m) {
                m.from.push(by.key.clone());
            }
        }
    }
}

impl Backlog {
    /// Writes `pieces` accepted, or dropped, with the draft they came with.
    pub(crate) fn settle(&self, pieces: Vec<Item>, accepted: bool, now: u64) -> Result<()> {
        for mut p in pieces {
            p.status = match accepted {
                true => ItemStatus::Open,
                false => ItemStatus::Dropped,
            };
            p.unaccepted = !accepted;
            p.updated = now;
            self.write(&p)?;
        }
        Ok(())
    }

    /// Records who is refining item `id`, or that nobody is any more. Not a change
    /// to the item itself, so `updated` stays.
    /// Remembers that item `id`, held now, would have shipped with its last piece.
    pub fn ship_due(&self, id: u32) -> Result<()> {
        let mut item = self.get(id)?;
        item.ship_due = true;
        self.write(&item)
    }

    pub fn refining(&self, id: u32, by: Option<Refining>) -> Result<Item> {
        let mut item = self.get(id)?;
        item.refining = by;
        self.write(&item)?;
        Ok(item)
    }
}

/// Points `item`'s refining agent, and the one whose change to its intent waits or was
/// answered, at the session it came back as, as `restored` does its other links.
/// Whether it did.
pub(crate) fn relink(
    item: &mut Item,
    was: &HashMap<(u64, SessionId), SessionId>,
    boot: u64,
) -> bool {
    let mut back = false;
    if let Some(d) = item.intent_draft.as_mut().filter(|d| d.is_change())
        && let Some(&now) = d.session.and_then(|s| was.get(&(d.boot, s)))
    {
        (d.session, d.boot, back) = (Some(now), boot, true);
    }
    if let Some(a) = &mut item.intent_answer
        && let Some(&now) = was.get(&(a.boot, a.session))
    {
        (a.session, a.boot, back) = (now, boot, true);
    }
    let Some(r) = &mut item.refining else {
        return back;
    };
    let Some(&now) = was.get(&(r.boot, r.session)) else {
        return back;
    };
    if let Some(d) = &mut item.intent_draft
        && d.session == Some(r.session)
        && d.boot == r.boot
    {
        // Still its own draft to read and correct.
        (d.session, d.boot) = (Some(now), boot);
    }
    (r.session, r.boot) = (now, boot);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backlog::{brief as launch_brief, is_brief};
    use valkyrie_proto::{Intent, ItemChange, NewItem};

    struct Temp(std::path::PathBuf);

    impl Temp {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("valkyrie-refine-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// An open item with a draft and two pieces, by the agent in session 4.
    fn refined(b: &Backlog) -> (Item, Vec<Item>) {
        let mine = NewItem {
            title: "Saved carts".into(),
            body: "customers lose their cart".into(),
            ..Default::default()
        };
        let id = b.add(&mine, "human", 1).unwrap().id;
        for title in ["Keep a cart", "Mail a reminder"] {
            let piece = NewItem {
                title: title.into(),
                body: "Done when:\n- it does".into(),
                parent: Some(id),
                ..Default::default()
            };
            b.add_filed(&piece, "claude", Some((7, 4)), 2).unwrap();
        }
        let refining = Refining {
            session: 4,
            boot: 7,
            agent: "claude".into(),
            checkout: "/tmp/x".into(),
            at: 2,
            settled: false,
        };
        b.refining(id, Some(refining)).unwrap();
        let draft = Intent {
            why: "SECRET why".into(),
            ..Default::default()
        };
        let item = b.draft_intent(id, &draft, "claude", Some(4), 7, 3).unwrap();
        let pieces = item.draft_pieces(&b.load()).into_iter().cloned().collect();
        (item, pieces)
    }

    fn accept(item: &Item, pieces: &[Item]) -> ItemChange {
        ItemChange::AcceptIntent {
            draft: Box::new(item.intent_draft.clone().unwrap()),
            pieces: Some(pieces.iter().map(SeenPiece::of).collect()),
        }
    }

    #[test]
    fn one_accept_takes_the_intent_and_the_pieces_that_were_read() {
        let dir = Temp::new("accept");
        let b = Backlog::new(&dir.0);
        let (item, pieces) = refined(&b);
        assert_eq!(pieces.len(), 2);
        let stale = accept(&item, &pieces);
        let edit = ItemChange::Edit {
            title: Some("Keep a cart for a month".into()),
            body: None,
            kind: None,
            cwd: None,
            priority: None,
            blocked_by: None,
            parent: None,
        };
        b.change(pieces[0].id, &edit, 3).unwrap();
        for refused in [stale, accept(&item, &pieces[1..])] {
            let err = b.change(item.id, &refused, 9).unwrap_err().to_string();
            assert!(err.contains("changed since"), "{err}");
        }
        assert!(b.get(item.id).unwrap().intent.is_none(), "all or nothing");
        let now: Vec<Item> = pieces.iter().map(|p| b.get(p.id).unwrap()).collect();
        assert!(now.iter().all(|p| p.status == ItemStatus::Proposed));
        let taken = b.change(item.id, &accept(&item, &now), 9).unwrap();
        assert!(taken.intent.is_some() && taken.intent_draft.is_none());
        assert!(taken.refining.unwrap().settled);
        for p in &pieces {
            assert_eq!(b.get(p.id).unwrap().status, ItemStatus::Open);
        }
    }

    #[test]
    fn an_older_clients_accept_leaves_the_pieces_proposed() {
        let dir = Temp::new("older");
        let b = Backlog::new(&dir.0);
        let (item, pieces) = refined(&b);
        let draft = Box::new(item.intent_draft.clone().unwrap());
        let change = ItemChange::AcceptIntent {
            draft,
            pieces: None,
        };
        b.change(item.id, &change, 9).unwrap();
        let p = b.get(pieces[0].id).unwrap();
        assert_eq!(p.status, ItemStatus::Proposed);
        assert!(alone(&p, &b.load()).is_ok(), "its draft is settled");
    }

    #[test]
    fn discarding_the_intent_drops_its_pieces_and_none_goes_alone() {
        let dir = Temp::new("discard");
        let b = Backlog::new(&dir.0);
        let (item, pieces) = refined(&b);
        let err = alone(&pieces[0], &b.load()).unwrap_err().to_string();
        assert!(err.contains("#1's draft intent"), "{err}");
        let change = ItemChange::DiscardIntent {
            draft: Box::new(item.intent_draft.clone().unwrap()),
            pieces: Some(pieces.iter().map(SeenPiece::of).collect()),
        };
        let gone = b.change(item.id, &change, 9).unwrap();
        assert!(gone.intent.is_none() && gone.status == ItemStatus::Open);
        let p = b.get(pieces[0].id).unwrap();
        assert_eq!((p.status, p.unaccepted), (ItemStatus::Dropped, true));
    }

    #[test]
    fn a_newer_draft_from_its_agent_opens_the_refining_again() {
        let dir = Temp::new("again");
        let b = Backlog::new(&dir.0);
        let (item, pieces) = refined(&b);
        b.change(item.id, &accept(&item, &pieces), 9).unwrap();
        let more = Intent {
            why: "also this".into(),
            ..Default::default()
        };
        let by_other = b.draft_intent(item.id, &more, "codex", Some(5), 7, 10);
        assert!(by_other.unwrap().refining.unwrap().settled);
        let by_it = b.draft_intent(item.id, &more, "claude", Some(4), 7, 10);
        assert!(!by_it.unwrap().refining.unwrap().settled);
    }

    #[test]
    fn nothing_the_user_hasnt_accepted_reaches_a_brief() {
        let dir = Temp::new("brief");
        let b = Backlog::new(&dir.0);
        let (item, _) = refined(&b);
        let items = b.load();
        for text in [brief(&item, &items), launch_brief(&item, &items)] {
            assert!(!text.contains("SECRET"), "{text}");
            assert!(!text.contains("Keep a cart"), "{text}");
            assert!(is_brief(&text));
        }
        let launch = launch_brief(&item, &items);
        assert!(
            launch.starts_with("Build this feature"),
            "proposals don't make it one to orchestrate: {launch}"
        );
    }

    #[test]
    fn the_brief_names_the_item_and_a_piece_isnt_split() {
        let dir = Temp::new("names");
        let b = Backlog::new(&dir.0);
        let (item, pieces) = refined(&b);
        let items = b.load();
        let text = brief(&item, &items);
        for has in [
            "customers lose their cart",
            "at most three questions",
            "goes against an active decision",
            "`valk todo intent 1 --set -`",
            "`valk todo add --parent 1 ",
            "answer about #1",
        ] {
            assert!(text.contains(has), "{has}: {text}");
        }
        assert!(!text.contains("#N"), "{text}");
        let piece = brief(&pieces[0], &items);
        assert!(piece.contains("can't be split further") && !piece.contains("--parent"));
    }

    #[test]
    fn an_item_being_refined_has_one_row_at_a_time() {
        let dir = Temp::new("rows");
        let b = Backlog::new(&dir.0);
        let (item, _) = refined(&b);
        let asks = |you: &[&str], busy| Running {
            id: 4,
            key: "k4".into(),
            what: "Refine #1 Saved carts".into(),
            busy,
            live: crate::moves::Live {
                work: Some(valkyrie_proto::Work {
                    you: you.iter().map(|y| (*y).to_owned()).collect(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        };
        let rows = |by: Running| {
            let running = [by];
            let mut moves = crate::moves::live(&running, std::slice::from_ref(&item));
            moves.extend(crate::moves::drafts(std::slice::from_ref(&item)));
            add(&mut moves, std::slice::from_ref(&item), &running, 7);
            let said = |m: &Move| (m.text.clone(), m.what.clone(), m.from.clone());
            moves.iter().map(said).collect::<Vec<_>>()
        };
        let row = |text: &str| (text.to_owned(), item.title.clone(), vec!["k4".to_owned()]);
        assert_eq!(
            rows(asks(&["answer about #1"], false)),
            [row("answer about #1")]
        );
        assert_eq!(rows(asks(&[], false)), [row("accept intent for #1")]);
        assert_eq!(
            rows(asks(&["accept intent"], false)),
            [row("accept intent for #1")]
        );
        assert_eq!(rows(asks(&[], true)), []);
    }

    #[test]
    fn a_restart_points_the_item_and_the_draft_at_the_session_it_came_back_as() {
        let dir = Temp::new("restart");
        let b = Backlog::new(&dir.0);
        let (item, _) = refined(&b);
        b.restored(&HashMap::from([((7, 4), 11)]), 8);
        let now = b.get(item.id).unwrap();
        let r = now.refining.unwrap();
        assert_eq!((r.session, r.boot), (11, 8));
        let d = now.intent_draft.unwrap();
        assert_eq!((d.session, d.boot), (Some(11), 8));
    }
}
