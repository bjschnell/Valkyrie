# ADR-0013: Valkyrie learns your routine replies to agents' stops and, once you accept, answers them through the hooks

Status: accepted (2026-11-11); all five phases shipped (#34, #36, #37, #38, #42); Codex's hooks are #43
Amended 2026-12-04: §1 and §5, a stop is judged in the session's own checkout, not wherever its shell is (#341).
Date: 2026-11-01
Amends: [ADR-0011](0011-learning-loops.md) §5 (a new signal: your replies), DESIGN §7 (the supervisor's first jobs move into the hooks)

## Context
The week's trial of the backlog (2026-10-28 to 11-01) answered its question: the backlog became the place work starts from, and GitHub issue import isn't needed. It also showed where the user still gets pulled in for nothing:

- **Shipping.** Over 30 days, 60 of the 114 turn ends that asked the user something offered to commit, push or open a PR. The miner learned decision #11 from those replies ("ship finished work as a PR without asking, once the user approves it or an independent verifier passes it"), and the user accepted it on 10-28. On 11-01, 4 of the 5 sessions started on one backlog bug each still stopped before a PR. Most ended on a statement, not a question ("committed as 6120299… I haven't opened a PR or pushed"), so `valk pings` didn't count them. One said: "I held off because you didn't ask for it."

  Those agents never saw #11. The session-start block ranks patterns last and used to cut whole entries at its budget, and with thirteen active decisions every pattern was cut (fixed in #64). So this trial doesn't show that a rule written as text fails. It shows that text depends on a delivery path nobody was checking. Even delivered, #11 waited on a verifier that nothing started.
- **CI.** PRs #57 and #60 went red and needed the user to tell the agent to fix them. #60's failure was `cargo fmt --check`, which the agent could have run before pushing.

Two lessons:
1. **A rule written as text is advice, and its delivery can silently fail.** ADR-0011 learns well: the miner found the shipping habit. But what it learns is text an agent may never get, and may not follow when it does. Nothing measured either.
2. **A rule one user writes by hand isn't the product.** Everyone using Valkyrie should get fewer trivial stops because Valkyrie watched how they answer them, not because they found the right setting.
3. **How far to go is the user's preference, not Valkyrie's.** This author wants agents to go all the way to a PR. Someone else answers every stop with "commit it" and opens PRs themselves. Both should get their own workflow automatically. Valkyrie shouldn't pick a default for them, or take a stand on public repositories for them.

The user's line for what an agent may decide: anything code, scripts or infrastructure can settle deterministically is settled there. The supervisor (DESIGN §7) handles only what's left.

## Decision
1. **Every stop has a work state, read by code.** On each `Stop`, the daemon reads the session's git state in its directory and labels the stop with one of these states:
   - **`unshipped`:** a branch other than the default one has uncommitted work, or commits not on its upstream, and has no open PR. The state carries how far the work got: `uncommitted`, `unpushed` (committed, not on its upstream), or `no-pr` (pushed, no PR).
   - **`pr-red`:** the branch's PR has failed checks. This needs `gh`. Without it, this state is never set.
   - **`clean`:** anything else, including any stop on the default branch. Nothing is ever pushed to the default branch.

   **The session's directory** is the checkout the session works in, not wherever its shell happens to be (amended 2026-12-04, #341). The item's branch checkout, when the item's branch is checked out somewhere else, comes first. Otherwise it's the stop's `cwd`, but only if that `cwd` is in the checkout Valkyrie launched the session in (`VALK_LAUNCH_DIR`), in the item's checkout, or on the item's branch. A checkout nested in the launch's (a submodule, a worktree kept inside the repository) counts as the launch's. A `cwd` anywhere else isn't judged: no policy blocks the stop, and no `work` line is written. That covers the case where an agent removes its own worktree and Claude Code puts its shell back in a checkout another session works in. A launch directory that's gone leaves only the item's checkout. A session Valkyrie didn't launch, or one launched outside git, is judged in its `cwd` as before. Work done in a checkout the session made itself, without taking an item for it, isn't judged; the backlog instructions say to take an item with `--branch` for that work. A branch that tracks the default branch's remote copy (`git worktree add -b X <path> origin/main`) has no work of its own until it commits past it.

   The item a session took (ADR-0012) supplies its PR when it has one. Otherwise `gh pr view` on the branch does, cached per branch for a minute. `valk pings` counts `unshipped` and `pr-red` stops as asks whatever the reply says, which fixes the undercount above.
2. **Your next prompt is paired with that state.** When the user's next prompt in a session follows a stop that isn't `clean`, the pair is recorded in `replies.jsonl` in the project's state dir, kept for 90 days like `failures.jsonl`.
   - **Classifying the reply:** it's either *routine* for that state ("ship it", "yes", "commit and PR", "fix CI") or *anything else*. A routine reply to `unshipped` also says how far the user sent the work: commit, push, or PR. That's read from the reply ("just commit it") and confirmed by the next stop's state. When the agent committed and the user then pushed or opened the PR themselves, the reply meant commit. The extractor's locked-down model does this, under the same consent (`valk decisions auto`) and hourly limits, on the redacted prompt alone. With `auto off`, nothing is classified and nothing below is proposed.
   - **What is stored:** the state, the classification and a hash of the prompt. The prompt's text is kept only for routine replies, to quote as evidence, clipped to 120 characters.
3. **A `policy` is a decision whose body picks a template.** Code holds a fixed set of templates. A policy names one, plus the few parameters that template takes. Nothing in a policy is free text that reaches an agent. Version 1 has two templates:
   - **`ship`** (on `unshipped`, short of `<until>`): "Run `<checks>`. If they pass, `<steps>`. If they fail and you can't fix them, stop and say why. Never merge." `<until>` is `commit`, `push` or `pr`, and `<steps>` is fixed text for each:
     - **`commit`:** "commit your work, then stop."
     - **`push`:** "commit and push the branch."
     - **`pr`:** "commit, push and open a PR, and record it on your item with `valk todo take N --pr URL`."

     A stop that has already reached `<until>` is `clean` to this policy. `<until>` is learned: it's the furthest step the user's routine replies sent work to, among the replies the proposal quotes. When they disagree, the nearest step wins and the proposal says so. Raising it later is one more routine reply away, because a reply that sends work further than the policy did counts toward a new proposal that supersedes it.
   - **`ci-fix`** (on `pr-red`): "PR #N's checks failed. Read the failing logs (`gh run view --log-failed`), fix it, push, and wait for the checks (`gh pr checks --watch`). If the failure is in code you didn't change, file it with `valk todo add -k bug` and say so instead of retrying." It fires at most twice per PR. After that the stop goes through and the queue marks it as needing you. The reason names each failed check with its link (`detailsUrl` for a check run, `targetUrl` for a commit status), because CI isn't always GitHub Actions. A repo on GitHub whose CI runs elsewhere (Jenkins, Azure Pipelines) reports to the PR as commit statuses, which `pr-red` already reads, but `gh run view` has no logs for them. For those checks, the agent is told to open the link, or to run the same check locally if it can't reach the link.

     **Changed in phase 4 (2026-11-03).**
     - **What turns it on:** the repository's own accepted `ci: gh` fact (ADR-0016 §3), never one in the user scope, not a `template: ci-fix` decision of its own and not any red PR. It needs no `until`, so a repository can fix CI without a shipping habit.
     - **Flaky CI (#17):** a failure in code the agent didn't change is looked up in `valk todo list` and filed if it's new, then the failed jobs are rerun once (`gh run rerun <run> --failed`). Filing it and stopping without a retry left the user typing "rerun it" by hand, as during the trial. The twice-per-PR limit still bounds it.
     - **The limit** is counted per PR URL in the project's state dir (`ci-fix.json`), since the hook keeps nothing between turns. A PR not blocked for 90 days starts over, even one left at the limit. Two sessions stopping on one PR in the same instant can each count from the same number: at worst one extra block.
     - **After the limit:** a red stop that goes through, including the one right after the last block, is marked `valk_ci_fix_spent` and shows in the queue as *blocked* ("CI still red on PR #N after 2 fixes"), not *finished*. It's still a turn end for everything else (replies, the extractor).

   **`<checks>`** is the project's check command, the only free parameter, and it is part of what the user accepts. `<until>` is a choice from a fixed list, not text.
4. **Policies are proposed early, from evidence.** As the user chose on 2026-11-01, an offer comes early rather than after a long wait.
   - **When:** after the second routine reply to the same state in two different sessions, the daemon proposes that state's template.
   - **What the proposal shows:** the replies it quotes, the template's full text, and a `<checks>` the model drafted from the project's CI configuration (`.github/workflows/*`, `.gitlab-ci.yml` and the like). If there is none, it drafts from the commands that passed before the user's last approvals (ADR-0011 §5). The user can edit `<checks>` while accepting.
   - **Review:** it appears in the review queue like any proposal. Agents can propose a policy, and only the user can accept one (ADR-0007).
   - **Limits:** one active policy per template per project. A rejected template isn't offered again in that project for 30 days.
5. **The observer hook enforces it, on `Stop`** (changed in phase 2 from "the context hook": see below). On Claude's or Codex's main-thread `Stop`, `valk hook claude` (or `codex`) reads the project's active `ship` policy and the work state in the session's directory (§1) itself.
   - **When it blocks:** only when a policy matches and the payload's `stop_hook_active` is false. It then prints Claude Code's block output with the template's text, so the agent keeps going instead of stopping. That's one nudge per turn, so it can't loop. A `ship` block on `no-pr` comes once per pushed head, not every turn: a branch may be pushed only to run CI, and an agent that heard the nudge and still stops has a reason, so its stops go through until it pushes again (#88). An `unpushed` block likewise comes once per head: the push may have been refused (by the user or the client's permission layer), and repeating it every turn leaves the agent stuck between the two (#406). Uncommitted work still blocks every turn. A branch marked `git config branch.<b>.valk-ship local` (or a repository marked `valk.ship local`) isn't blocked, and the user's habit holds only in the repository the session was launched in: an aside in an unrelated repository isn't project work (#406).
   - **What the daemon hears:** the same Stop, marked `valk_continued` (policy, state, until). The tracker doesn't count it as a turn end, so the queue never shows *finished* for a turn the agent didn't take, no `work` line is written, and the extractor doesn't read a turn that hasn't ended.
   - **Why the observer, not the context hook:** Claude runs a stop's hooks in parallel. With the context hook deciding, the observer's Stop would usually reach the daemon first and the queue would flash *finished* (and sound) before the block took effect, and `pings` would count the stop as a stall. One process that both reports and decides has no race. ADR-0005's "the observer prints nothing" gets one exception: the user's own accepted policy.
   - **Waiting on `gh`:** only for `until: pr` on a pushed branch, at most 3 s (Claude gives the hook 5). No answer lets the stop through.
   - **When it stays quiet:** outside a Valkyrie session, with the Context setting off, on a subagent's stop, or when nothing matches.
   - **Codex:** `valk hook codex` blocks the same way (backlog #398). Codex 0.177.0's `Stop` takes the same `{"decision": "block", "reason": …}`, keeps the turn going with the reason as a new prompt, and marks the next `Stop` `stop_hook_active` (backlog #356). Its hook timeout is also 5 s.
6. **Every action is logged and measured.**
   - **Log:** each blocked stop is in the session's event log, marked `valk_continued`, and `valk pings` counts them as *kept going by a policy*. (Phase 2 dropped the separate `policy.jsonl`: the event log already has the session, policy, state and time.)
   - **Handled:** the session's next stop was `clean`, or a PR opened, with no prompt from the user in between. (Phase 5: the next stop reached the policy's `<until>`, or, for a template without one, left the state it acted on. A stop short of it where the agent's last message says something failed is handled too, since the template tells it to stop and say why.)
   - **Overridden:** the user interrupted, or answered the block's outcome with something that isn't routine. (Phase 5: a prompt before the kept-going turn ended, or a reply the extractor's model classifies as *other* to a stop still short of `<until>`. With `auto off` only interrupts are seen. Undoing a block that ended `clean` isn't seen.)
   - **Health:** `valk decisions health` reports a policy overridden in three or more sessions, to reword or retire, as ADR-0011 §6 does for decisions. (Phase 5: each outcome is a line in `policy.jsonl` in the policy's scope, the user's for a habit, kept 90 days. That's the file phase 2 dropped, now for outcomes rather than blocks. Only sessions since the policy was accepted count. A project's health shows the user's habits too.)
   - **Stopping it:** retiring the policy (`valk decisions retire N`) stops it, and turning off the Context setting stops all of them.
7. **What this leaves to others.**
   - **Decision #19** (which superseded #11 on 11-01: open a PR once the checks pass, no verifier) stays as text for agents the hooks don't reach. The `ship` policy is the same rule enforced, for any user, at whatever step their replies set. The PR is the review, and merging stays the user's.
   - **The supervisor** (DESIGN §7) is for what a hook can't see: a PR that goes red after its session ended, work across sessions, and anything that needs judgement rather than a template.

     **Changed 2026-11-04 (backlog #67).** The most common case of the first, CI failing minutes after the agent's last stop, is now covered without a supervisor. The daemon already reads each backlog item's PR every 5 minutes to ship it on merge (ADR-0015 §2). When that read finds failed checks, each of the item's sessions from this daemon boot that is sitting idle (`idle` or `done`) shows as blocked in the queue: "CI red on PR #N: <checks>". It only flags. Nothing is typed into the agent, and you decide whether to prompt it. A session that's working, waiting on you or already blocked keeps what it shows. Once you've seen the flag, the same flag isn't raised again. It comes back only when the session goes idle again, or when a different set of checks fails. A session that isn't on a backlog item with a recorded PR isn't covered, so that part is still the supervisor's.

     **Changed 2026-11-04 (backlog #69, [ADR-0019](0019-supervisor.md)).** The same poll also flags a PR that conflicts with its base ("PR #N conflicts with main"). ADR-0019 sets out the supervisor that picks a step for each flag.

## Phases
1. Stop states, and `pings` counting `unshipped` and `pr-red` stops.
2. The `policy` kind, the `ship` template and enforcement on `Stop`. Policies come from `valk decide --kind policy` for now.
3. Reply pairs, classification and early proposals.
4. The `ci-fix` template (`gh`).
5. Measurement in `health`.

[ADR-0016](0016-learn-habits-and-repo-facts.md) splits a policy's settings into the user's habits, learned across repositories, and each repository's facts, learned from what runs in it, and adds `ci: agent`. Its phase 1 comes before phases 3–4 here.

## Consequences
- **Every stop costs a `git status` and an upstream check** in the session's directory, inside the daemon rather than the hook. A huge repository should make this skip, not slow the hook. The 300 ms limit holds either way.
- **Public repositories.** `ship` with `<until>` at `push` or `pr` sends code to the remote before the user has read it. Valkyrie doesn't decide whether that's fine. It goes only as far as the user's own replies did, and the proposal says when the remote is public.
- **Coverage is only as wide as the templates.** GitLab, Gerrit and repos without PRs get `ship` without PR detection (`unshipped` falls back to "commits not on upstream") and no `ci-fix` until each gets a template. A narrow set code can check was chosen over a model writing rules, which nobody could audit.
- **A misread reply costs a rejected proposal, not an action.** Nothing acts until the user accepts, and the hook acts on state, never on what the agent's text says.
- **Claude Code's `Stop` block is verified** (2.1.316, 2026-11-01). A `Stop` hook printing `{"decision": "block", "reason": …}` kept a `claude -p` session going: the agent followed the reason, and the next `Stop` arrived with `stop_hook_active: true`, so a single nudge can't loop.
- **To verify before phase 2:**
  - Codex's `Stop` hook (0.164.0 here): whether it can block. *Answered 2026-12-10 (backlog #356): it can, on 0.177.0. The same `{"decision": "block", "reason": …}` keeps the turn going with the reason as a new prompt, and the next `Stop` carries `stop_hook_active: true`. The wrap-up nudge (#357) uses it, and so do `ship` and `ci-fix` since #398.*
  - Whether a session started outside Valkyrie, which has no hooks (DESIGN §7's blind spot), should get a hint to start with `valk new`.
