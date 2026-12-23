# ADR-0027: Decisions and ADRs are history the user can reverse

Status: accepted (2026-12-22, backlog #531)
Date: 2026-12-22
Supersedes: the framing of what agents are served under [ADR-0007](0007-context-store.md) §6 and [ADR-0014](0014-serve-decisions-by-relevance.md) §1–3: decisions presented as rules the user confirmed, to be followed, with a conflict raised instead of acted on. What is served, when, and within what budget is unchanged.

## Context
ADR-0007 §6 put the project's active decisions into every session, and ADR-0014 split that into the index, per-file and per-prompt layers. Neither ADR worded the text itself. The code did, in four places (the session-start block, the per-prompt and per-file sections, and the MCP server's instructions), and all four said the same thing: these are "confirmed by the user. Follow them. If one looks wrong or out of date, say so instead of quietly working around it."

That wording made agents defend old decisions against the user. When the user asked to revisit something, agents answered "per ADR-18 / decision #N we already decided…", which is what the text told them to do:
- **No entry had a date.** A rule accepted six weeks ago read with the same authority as what the user was saying now.
- **"Say so instead of working around it" told the agent to raise the conflict, not to do what was asked.** The user then had to argue with their own past self, through the agent, to get the change made.
- **Decisions only leave by hand.** Corrections, mining, the retro and `learn` all add decisions, but only a manual retire takes one away. None of the 26 ADRs had ever been superseded, and the code cites them in over 500 comments, so the record read as settled law.

ADR-0018 already records a case of this kind: injected wording that worked against the model's better default.

## Decision
1. **A decision is the user's past reasoning, dated, and the user's current request overrides it.** Every served surface says so in a sentence or two: the block, the per-prompt and per-file sections, the lean block and the MCP instructions. When a request conflicts with a decision, the agent mentions the conflict in one line, does what was asked, and proposes a replacement with `valk decide --supersedes N` (MCP `propose_decision` with `supersedes`). The conflict line is there so the user sees it, not to block the work.
2. **Each served decision shows the day the user accepted it**, as `#N [kind, YYYY-MM-DD] title`: the day they accepted it, or reconfirmed it since (`Freshness.confirmed`, else its last change). A decision with no date shows none rather than 1970.
3. **Replacing a decision is the normal way to revisit one.** An agent proposes the replacement, and accepting it marks the old one `superseded` (ADR-0007 §5, unchanged). Agents already had `--supersedes`; this ADR makes it what they're pointed at.
4. **ADRs are history too.** An ADR records why something was decided when it was. The user can reverse it, and a later ADR that does so supersedes it instead of amending it in place. An ADR cited in code explains a reason; it doesn't forbid a change the user asks for.

## Consequences
- The user's request wins without an argument first, and the record stays honest: the old decision is superseded by a dated replacement instead of being quietly ignored.
- A constraint is still served in full in every session. It now reads as a strong past preference, not an order, so an agent asked to cross one says so in a line and does it. If the user wants a hard stop, that's a policy (ADR-0013), which the hooks enforce.
- Dates cost about 12 characters per entry in a 6,000-character block, so with this repo's ~70 decisions a few fewer titles fit before "N more not shown".
- Not done here, filed as backlog items: moving the long how-to-propose text out of every session into the on-demand `valkyrie` skill, a review date after which unpinned decisions are marked as possibly out of date, narrower proposals from corrections, a "Revisit when:" field in the ADR template, and an eval of how often agents push back with context set to full, lean or off.
