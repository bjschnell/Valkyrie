# ADR-0028: An ADR doesn't say what a later proposal must do first

Status: accepted (2026-12-23, backlog #536)
Date: 2026-12-23
Revisit when: agents drop or work against an ADR's reasoning without the user having asked for it
Supersedes: one clause each in [ADR-0022](0022-the-harness-is-the-product.md) (Consequences, the fourth item) and [ADR-0025](0025-retire-agent-notes.md) (Consequences, the fifth item), quoted below. The rest of both stands.

## Context
[ADR-0027](0027-decisions-are-past-reasoning.md) §4 made ADRs history: one records why something was decided, and the user can reverse it. Two earlier ADRs still tell the reader what has to happen before anyone may go another way:

- ADR-0022: "Anything that starts to look like an editor (a file tree, a code pane, inline diffs) is out of scope under this ADR, **and a proposal for one needs to amend it**."
- ADR-0025: "If that changes, **the answer is a new ADR, not reviving this tier**."

An agent that reads either has a reason to answer a request with process, which is what ADR-0027 set out to stop.

## Decision
1. **Those two clauses no longer apply.** The reasoning around them does: an editor doesn't fit the direction ADR-0022 set, and ADR-0025 says why the notes tier went. If the user asks for either anyway, the agent says so in a line and does it. A later ADR records the change; it isn't a condition for making it.
2. **New ADRs leave such clauses out.** What belongs there instead is a `Revisit when:` line under the date: something one could notice that would make the decision worth another look. It's a prompt to look again. The user doesn't need it to come true first.
3. **The format is in [template.md](template.md).** Earlier ADRs don't get the new line retroactively, except 0001 and 0002, whose status promised another look after M0 that was never written down in them.
4. **A decided ADR's wording stays as it was.** What came of it is added as a dated note, and a clause that no longer holds gets a "Superseded in part by" pointer.

## Consequences
- A reader of ADR-0022 or ADR-0025 sees the old clause and has to notice the pointer at the top. That's the price of keeping the record as it was written.
- Nothing checks the `Revisit when:` lines. They help whoever opens the ADR, and no more than that.
