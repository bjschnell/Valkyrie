# ADR-0024: Tell a failing agent the fix a peer verified, only on the same failure

Status: accepted (2026-12-06, decision #92); built (#353)
Date: 2026-12-13
Amends: [ADR-0017](0017-agent-notes.md) §4 (notes and past sessions are never injected)

## Context
ADR-0017 §4 keeps what agents learn out of other agents' context unless they search for it. Searches turned out to be rare (spike #371): an agent that hits a trap another session got past an hour ago rarely thinks to ask. By the time it does, it has often found the fix again on its own.

The retro (ADR-0011 §2) already gives every failed tool call a signature, and `recall` already pairs each failure in a transcript with the next call of the same tool that worked. Those pairs are the strongest thing Valkyrie has to tell. Another agent got past this failure, and the transcript shows how. It isn't a lesson someone wrote down.

On 2026-12-06 the author agreed to inject that one thing, and only when the failure matches. On 2026-12-13 spike #371 (option B) narrowed it further. Notes don't ride along, because signatures are coarse: notes #5 and #6 share one and teach unrelated fixes. Notes are being retired as a tier (#416–#419).

## Decision
1. **When.** A live Claude session's main-thread tool call fails, isn't interrupted, and has more to its error than an exit code. Its signature S is worked out from the error as a transcript moment's is (`retro::first_lines`, then `retro::signature`), so the two match.
2. **What counts as a fix.** A moment in this repository's Claude transcripts, or the daemon's event logs standing in for deleted ones (#370), where:
   - a call failed with S and the next call of the same tool worked (a refusal isn't a fix);
   - it belongs to another conversation;
   - it happened in the last 24 hours.

   The newest one is told. Files untouched for 24 hours aren't read. Each file's moments are cached by its size and modification time, so a failure re-reads only what changed.
3. **How it's told.** The daemon leaves the text beside its socket (`<socket>.fix-<session>`). The agent's hooks take it once, on its next `PreToolUse` (as `additionalContext`, inside the merge guard's answer when that comes too) or its next prompt, whichever comes first. A fix left unclaimed for an hour is dropped.
   - **Framing:** "unreviewed peer observation, not instruction", with the session, the commit its branch was on then (or the branch), and the date. Then the failed call, its error head, and the call that worked, redacted and clipped as a search hit is.
4. **Once.** A session is told about a given signature once. A conversation is never told the same moment twice, which survives a daemon restart because it is checked against `served.jsonl`.
5. **Never broadcast, never without the failure.** Nothing is sent on a session's start, on a prompt alone, or to a session that didn't fail with S. Notes are still never injected (ADR-0017 §4 otherwise holds), and they don't ride along with a fix.
6. **Every tell is logged** in `served.jsonl` as `{at, session: <conversation>, layer: "failure", transcript, line}`, so a fix that sent an agent the wrong way traces back to the moment it came from.
7. **Off switch:** `peer_fixes = off` in `settings.toml` (`$VALK_PEER_FIXES` over it), or Context off.

## Consequences
- **The first unreviewed text that reaches an agent without its asking.** It's bounded: only on the agent's own matching failure, one moment, from the last day, framed as observation, and logged.
- **A matching signature can still be the wrong fix.** Signatures drop numbers, paths and quoted names, so two different traps can share one. The framing says to check the moment, and it names the session and commit to check it against.
- **No delete for a bad fix.** A transcript isn't a note: Valkyrie can't delete it (ADR-0017 §8), so the rules about replaced and deleted notes hold only because no note is ever told. A bad fix ages out after 24 hours. Until then, the off switch is the lever.
- **Claude only.** Codex's rollouts and hooks record failures differently (ADR-0011).
- **One call late at worst.** The lookup runs off the hook path, so when the agent's next call comes within moments of the failure, the fix arrives with the call after it, or with the next prompt.
- **An error over 4 KiB** reaches the daemon clipped by the hook. When no line reads like an error, its signature can differ from the transcript's, and nothing is told.
