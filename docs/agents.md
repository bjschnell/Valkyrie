# Other agents: pi and Copilot

Claude Code needs no setup, and Codex needs `valk setup codex` once
([after installing](install.md#after-installing)). pi and GitHub Copilot CLI run
next to them.

## Pi

[pi](https://github.com/earendil-works/pi-mono) runs next to Claude Code and Codex:
`valk new -- pi`, `+` in the TUI's composer (shift-tab to pick Pi), or Pi in the web
app's launcher. Install it with `npm install -g @earendil-works/pi-coding-agent` and
sign in the way pi does (`/login` or an API key). Valkyrie never handles model
credentials.

There's no setup step. Each pi session Valkyrie starts loads two files the daemon
writes under its state folder (`agents/pi/`):

- **An extension** (`-e valk-pi.js`) reports pi's events to `valk hook pi`. The
  queue reads pi's state from those events, not from the screen: working, done (or
  a question, when the turn ends on one), stopped on an error, interrupted, and
  waiting on an extension's dialog. pi asks no permissions, so "needs you" only
  comes from a question or a dialog. The merge guard refuses `gh pr merge` and
  pushes to the default branch, as it does for Codex.
- **The `valkyrie` skill** (`--skill`). pi lists only its name and description in
  the prompt, and reads it when the task calls for it. It covers how to read
  decisions, file and take backlog items, write docs and wrap up, all through the
  `valk` CLI.

pi gets the context Claude gets. Its first prompt carries a line saying Valkyrie is
there and pointing at the skill, then Claude's session-start block: your habits, the
project's constraints and pinned decisions in full, and every other decision's title.
After that, each prompt brings the decisions it bears on, and the first read or edit
of a file brings the decisions scoped to it, which pi reads before its next model
call. A trial on a local model found that without these, pi seldom looked decisions
up on its own (backlog #431).

After a restart, a pi session comes back with `pi --session <id>` and keeps its
options. `--print`, `--mode json`/`rpc` and pi's package commands are one-shot and
aren't restored.

A backlog item starts on pi too: pick Pi in the launch form (TUI `L`, the web
card's agent field) or `valk todo launch N --agent pi`; `--model` takes pi's model
name. So do `valk handoff --to pi`, `valk tutor --agent pi` and `valk wiki explore
--agent pi`.

The Stop policies (`ship`, `ci-fix`) and the wrap-up nudge reach pi as they reach
Claude: the extension asks `valk hook pi` at `agent_before_settle`, the last point
a run can go on, and a block continues the run with its reason, shown in pi's
transcript.

The web app's Chat tab reads pi's own session file (the extension says where it
is): what you typed, what pi said, and its tool calls as the same cards Claude's
get. A branch you left with `/tree` stays in pi's file, so the Chat tab shows it
in the order it was written. A pi session that ended is in `valk sessions` and
comes back with `valk sessions resume`, and `valk sessions search` finds its
failed tool calls and what worked next, from the events Valkyrie logged.

The [second look](supervisor.md#a-second-look-at-a-stuck-agent) at a stuck agent
works for pi too, run by `pi --print` unless `ghost_agent` names another agent.

A pi session signed in to a Claude plan feeds the quota reading too. Each model
response carries the plan's five-hour and weekly use in its headers, and the
extension passes them on, so the home screens, `quota_hold` and the supervisor see
that plan's use whichever agent spends it. Signed in with an API key or to another
provider, pi sends nothing and the reading stays Claude Code's. Another plan's
limits (Codex) aren't read yet (backlog #307).

## Copilot

[GitHub Copilot CLI](https://docs.github.com/en/copilot/how-tos/copilot-cli) (`copilot`)
runs next to the others: `valk new -- copilot`. Install it with `npm install -g
@github/copilot` and sign in the way it asks. Valkyrie never handles your GitHub
credentials.

Run `valk setup copilot` once. It writes one file, `~/.copilot/hooks/valkyrie.json`
(`$COPILOT_HOME/hooks/` if you set that), and touches nothing else in that folder.
Copilot reads hooks when it starts, so restart any `copilot` already open.
`valk setup copilot --remove` deletes the file again.

What works (checked against Copilot CLI 1.0.128):

- **The queue.** Copilot's hooks tell Valkyrie when a turn starts and ends, when a
  tool runs, when it asks for permission or asks you a question, and when it stops
  on an error it can't recover from. A finished turn's summary line is Copilot's
  last reply, read from its transcript. Copilot sends no event when you interrupt a
  turn (ctrl+c), so Valkyrie reads its idle prompt off the screen instead.
- **Context.** Each session starts with the project's decisions, as Claude and Codex
  get them, and each prompt carries what other agents in the repository are doing.
  Copilot's session-start hook runs with your first prompt, not at launch.
- **Restart.** After a restart, a session comes back with `copilot --resume=<id>` and
  keeps its options. A `-p` run was one-shot and isn't restored. Copilot asks again
  whether to trust the folder each time it resumes (unless you picked "remember"),
  so a restored session waits on you in the queue until you answer.

A backlog item starts on Copilot too: pick Copilot in the launch form (TUI `L`, the
web card's agent field) or `valk todo launch N --agent copilot`; `--model` takes
Copilot's model name (empty is its auto choice, the only one on Copilot Free). So
do `valk handoff --to copilot`, `valk tutor --agent copilot` and `valk wiki explore
--agent copilot`. Each passes its brief as `copilot -i "<brief>"`.

The Stop policies (`ship`, `ci-fix`) and the wrap-up nudge reach Copilot as they
reach Claude: a blocked stop starts another turn with the policy's text. The merge
guard refuses `gh pr merge` and pushes to the default branch, and a file's scoped
decisions arrive before Copilot reads or edits it.

A stuck Copilot session gets the ghost pair's second look too: a failed shell
command counts as a failure (Copilot reports it as a finished call with an exit
code), and the suggestion comes on its next tool call or prompt.

The web app's Chat tab reads Copilot's own transcript
(`~/.copilot/session-state/<id>/events.jsonl`) from the first prompt, its
`apply_patch` edits as a diff card per file. `valk sessions` lists and searches
Copilot sessions from Valkyrie's own record of their hooks.

Copilot's plan has its own quota reading: while a Copilot session runs, the daemon
asks GitHub with your `gh` login (`gh api /copilot_internal/user`, at most every
five minutes) how much of the month's allowance is left: premium requests on a
paid plan, chat on Copilot Free, which Copilot CLI's turns spend. The TUI's header
and the web app's meters show it beside Claude's, and `quota_hold` holds work in
a Copilot session on Copilot's plan, not Claude's. GitHub doesn't document that
endpoint; if it changes, the reading just stops coming.

Not there yet for Copilot: peer fixes and the warning about lines
another agent owns (Copilot edits by patch, which Valkyrie doesn't read for lines
yet).
