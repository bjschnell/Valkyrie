# Past sessions and their lessons

When something fails, the agent that hit it may not be the first. Valkyrie lets an agent search this repository's past sessions for what failed and what fixed it, and the retro heads each failure it learned from with a plain-language lesson. Nothing here is reviewed, and nothing is injected in general: an agent gets a past session's moment when it searches, or when it hits the very failure a peer just fixed ([below](#a-peers-fix-on-the-same-failure)).

```sh
valk sessions search socket     # past sessions here: failures, what worked next, lessons on top
valk sessions forget 3a345b16:toolu_013HPCR7   # drop a wrong lesson; it won't come back
```

Agent notes, the tier this replaced, are gone ([ADR-0025](adr/0025-retire-agent-notes.md)): `valk note` and `valk notes list|show|rm|health` were removed, and the retro's notes were moved onto the moments they came from. `valk notes search` and MCP `search_notes` still work for one more release, the same as `valk sessions search` and `search_sessions`.

## Search

`valk sessions search WORDS` (MCP `search_sessions`) answers "has an agent here hit this, and what fixed it?" from **this repository's past Claude sessions**, from the main checkout and every worktree, deleted ones too. pi's sessions are searched from the events Valkyrie logged for them: what you typed, and each tool call with its error when it failed. A hit is a failed tool call with the next call of the same tool that worked, or something you typed. Hook output, system reminders, other sessions' messages and compaction summaries don't count as typed. Both are redacted like the retro's moments: secrets are blanked and long text is clipped around the match. Words match as decision search does: any word, inside other words too, most words matched first. A search returns at most 10 hits.

Each hit is one line headed `[past session]`, with its session, the commit its branch was on at that time (or the branch's name when that branch is gone) and its date. A moment the retro drew a lesson from is still one hit, headed `[past session, lesson]`: the lesson on top, its moment ref (`moment 3a345b16:toolu_013HPCR7`), and the failure under it. A lesson's words count toward finding it, and a stale one is marked with the reason. The output opens by saying it's unreviewed observation, not instruction.

**Every hit an agent gets is logged.** Each one is a line in the project's `served.jsonl`, beside the decisions served, with `layer: search`, the transcript and line, and the failed call's id. A search you run from your own terminal, outside a Valkyrie session, isn't logged, the same as `valk decisions search`.

The session-start block says search exists, in one line. It never carries a hit or a lesson.

Transcripts are files Claude Code keeps in `~/.claude/projects/` (or `$CLAUDE_CONFIG_DIR`). Search reads them where they are and never sends them anywhere, and Valkyrie can't delete them.

## A peer's fix on the same failure

When a live Claude agent's tool call fails the way another session's did in this repository in the last 24 hours, and that session's next call of the same tool worked, the agent is told that call ([ADR-0024](adr/0024-tell-a-failing-agent-a-peers-fix.md)). It's one line, as a search would show it: the failed call, its error, what worked next, the session, commit and date. It's framed as an unreviewed peer observation, not instruction.

- **Only on the failure.** Failures match by the retro's signature: the tool, and the line the error starts at with numbers, paths, ids and quoted names taken out. Nothing is told to a session that didn't fail.
- **Once.** Each failure signature is told to a session once, and the same past moment never twice to one conversation. It arrives before the agent's next tool call, or with your next prompt.
- **Logged.** Each one is a line in `served.jsonl` with `layer: failure`, the transcript and its line.
- **Off:** `peer_fixes = off` in `settings.toml`, or Context off.

## The retro labels the moment

When an agent's turn ends after a tool failed, the retro ([decisions](decisions.md), item 5) writes each lesson it finds as a label on that failure's moment, keyed by the conversation and the failed call's id ([ADR-0025](adr/0025-retire-agent-notes.md)), by `valkyrie`, with the failure's signature and the checkout's commit. Lessons don't go to your review queue. The limit of two per retro, the hourly limits and `valk decisions auto` stay as they are. A lesson is at most 1,000 characters, kept in `<state dir>/context/<project>/labels.json`, and never exported into the repository.

Before it writes, the retro is shown the lessons on moments with the same failure signature. When this session was shown one of those moments and hit the failure anyway, the retro may relabel that moment instead of labelling a second one. A skill the session followed is still rewritten as a proposal, since it changes something you accepted.

**Forgetting a lesson sticks.** `valk sessions forget <moment>` (MCP `forget_lesson`) takes the ref a hit prints, or any prefix of it that names one lesson. It removes the label and appends a tombstone to `labels-forgotten.jsonl`, with hashes of the lesson's words, not its text, and who forgot it. The retro then won't write a lesson on that moment again, or one with mostly the same words on any moment. Anyone may forget a lesson. The moment itself stays searchable: it's the agent's transcript.

The retro's notes from before were moved onto their moments once, when the daemon first started with #417. The old `notes/` folder in the project's state dir isn't read after that, and can be deleted.

## A recurring failure becomes a proposal

When the same failure is labelled with the same lesson in three separate sessions, Valkyrie proposes it as one `gotcha` or `fix` for you to review (ADR-0025 §6). Moments belong together when their failures share a signature in `failures.jsonl` and their lessons say mostly the same thing: the signature alone isn't enough, because unrelated traps share one (two different Python `JSONDecodeError`s, say). Sessions are told apart by their conversation. A failure with no lesson doesn't count, and neither does a stale lesson, a forgotten one, or one whose failure is older than 90 days.

- **Who drafts it.** With `valk decisions auto` on, the same locked-down model that drafts rules from corrections writes it from the lessons. If the model finds it already covered by a decision, nothing is proposed and the cluster is held. With auto off, the newest lesson is used as it is: its first line is the title.
- **What it cites.** The body lists every moment it came from, as a search hit names it, with its session and commit.
- **Rejected:** that cluster isn't proposed again, even when a new moment joins it.
- **One at a time.** While a cluster's proposal waits, no second one is made from it.
- **A cluster stays held** after the lessons it was proposed from are forgotten: the moments that joined it carry the hold.

Which moments went into which proposal is kept in `promotions.jsonl` in the project's state dir. A check runs each time the retro labels a moment.
