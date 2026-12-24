# ADR-0025: Retire the agent-notes tier; the retro's lessons label past-session moments

Status: accepted (2026-12-13, spike #371 option B); built: the label (#417), promotion from failure recurrence (#418), removing the commands (#419; `valk notes search` and MCP `search_notes` kept as aliases for one release)
Superseded in part by [ADR-0028](0028-no-gatekeeping-clauses.md) (2026-12-23): the clause in Consequences that "the answer is a new ADR, not reviving this tier".
Date: 2026-12-14
Supersedes: [ADR-0017](0017-agent-notes.md) §1–3 (the notes tier, `valk note`, numbered notes, provenance and replacement as a note's), §7 (promotion from recurring notes), §8 (`valk notes rm`)
Amends: [ADR-0017](0017-agent-notes.md) §4–6 (what search, the retro and staleness work on), [ADR-0011](0011-learning-loops.md) §1 (what the retro writes, which ADR-0017 had already changed once)

## Context
ADR-0017 added notes: a tier below decisions that agents and the retro write without review, found only by search. It shipped only on four rules, because the Honcho-style memory the author turned down on 2026-10-29 had been wrong, sticky and untraceable: a note must be checkable, correctable, traceable and deletable.

Spike #371 (doc 24) measured a month of it in this repository:
- **Agents never wrote one.** All 7 notes came from the retro. The session-start line ADR-0017 gave as the fix for rare searches didn't change that.
- **Nothing found a note.** 0 note serves in 9,845 lines of `served.jsonl`, against 212 past-session serves from 35 searches. A search by hand finds a note fine, right beside the moment it was written from. The note is a one-line summary of something recall already returns.
- **Promotion never fired.** 0 notes promoted. A note's signature came up again after it was written twice in four weeks, and only one of those was the same trap.
- **Signatures are too coarse to carry a lesson alone.** Notes #5 (`gh api --jq`, not `gh run view | python`) and #6 (talk to the daemon over a raw socket when `valk ls --json` won't parse) share signature `d51a2d6a…`, a Python `JSONDecodeError`. A note matched by signature can be the wrong lesson.

The one thing a note gives that recall doesn't is the retro's plain-language lesson ("do X instead"). That's worth keeping. Its own store, numbering and commands aren't.

## Decision
1. **No notes tier.** `notes/NNNN.md`, its numbering, `valk note [--replaces N]` and `valk notes list|show|rm|health` go (#419). Nothing replaces them as a place agents write to: agents didn't use it.
2. **The retro's lesson is a label on the moment it came from** (amends ADR-0017 §5 and ADR-0011 §1).
   - A **moment** is what recall already finds: a failed tool call in a transcript, with the next call of the same tool that worked. A label is keyed by that moment, its conversation and tool-call id, not by a number of its own.
   - The retro drafts the lesson as it does now: same consent (`valk decisions auto`), same limit of two per retro, same hourly limits. It writes the label instead of a note. Skill patches still go to review.
   - A label is at most 1,000 characters, cleaned like a decision, stored in the project's state dir, never exported to the repository.
   - The 7 existing notes are relabelled onto their moments or dropped (#417). There are few enough that dropping them loses nothing.
3. **Search shows the label as the moment's headline** (amends ADR-0017 §4). `valk sessions search` returns one hit per moment, headed with its lesson when it has one. There's no `[agent note #N]` hit kind. `valk notes search` and MCP `search_notes` stay for one release as aliases of sessions search, because the session-start block, skills and existing prompts name them (#419). The framing doesn't change: unreviewed observation, not instruction.
4. **ADR-0017's four rules hold as properties of past-session recall:**
   - **Checkable.** A moment carries its session and the commit its branch was on, as every past-session hit already prints. A label inherits both. Nothing is written outside a session.
   - **Correctable.** The retro relabels a moment: the new lesson replaces the old one on the same moment, so two never sit side by side. When a session was told a moment and hit the failure anyway, the retro may relabel it, as ADR-0017 §5 let it replace a served note.
   - **Traceable.** Serves are already logged per transcript line in `served.jsonl` (`layer: "search"` or `"failure"`, with `transcript` and `line`), so a label that misleads traces back to the moment it sits on.
   - **Deletable.** One forget command removes a moment's label and writes a tombstone (its signature and a hash of its words, who forgot it, when). The retro doesn't write a label that matches a tombstone, on that moment or another. The moment itself stays searchable: it's the agent's transcript, which Valkyrie can't delete (ADR-0017 §8, ADR-0024).
5. **Staleness applies to labels** (ADR-0017 §6, unchanged in substance). A label's anchors come from its text, measured from the moment's commit. A stale label is still shown, marked, and doesn't count toward promotion.
6. **Promotion reads failure recurrence, not notes** (replaces ADR-0017 §7; #418). A signature in `failures.jsonl` from **three** separate sessions becomes one `gotcha` or `fix` proposal, drafted from those moments' labels under the same consent, citing each moment (session, commit). The rest of §7 carries over: one proposal per cluster at a time, a rejected cluster isn't proposed again, and a tombstoned lesson isn't proposed. Only the user makes anything active (ADR-0007 §4).
7. **A peer's fix carries no note** (ADR-0024). #353 tells a failing agent the verified fix from a transcript, the failure and then the success, with no note riding along. Once #417 lands, the moment's label may head that fix the way it heads a search hit. It is never matched or told on its own.

## Consequences
- **Less to keep and less to learn.** A store, a numbering scheme, five commands and the web app's notes view go. Recall, which agents do use, gets the one useful part.
- **One hit per trap, not two.** Search stopped returning a note and the moment it summarised side by side.
- **A wrong label is still possible,** since the retro writes it unreviewed. It's bounded as notes were: shown only on a search or a matching failure, framed as observation, logged, relabelled by the retro or forgotten in one command.
- **Agents lose a place to write findings for each other.** They never used it. If that changes, the answer is a new ADR, not reviving this tier.
- **The retro's existing notes go,** migrated or dropped by #417.

## Rejected
- **Folding notes into #353's injection** (spike option A): notes add nothing over the transcript's failure-then-success, and the signature collision would inject the wrong lesson, the failure ADR-0017 was written to avoid.
- **Retiring notes and the retro's lessons outright** (option C): simpler, but it drops the one output better than raw recall, and promotion loses the text it drafts from. B costs little more, since most of the code goes either way.

## Open questions
- **Promotion by signature alone can cluster unrelated traps,** the same collision as notes #5 and #6. Three sessions sharing `d51a2d6a…` could be three different `JSONDecodeError`s. #418 should check that a cluster's labels agree (the `already_known` word test) before drafting one proposal from them, or split it.
- **The forget command's name and who may run it** are #417's to settle. ADR-0017 §8 let anyone delete and listed agents' deletions for the user; that's the default unless #417 finds a reason otherwise.
