# The supervisor

Policies act while an agent's turn is still open. The supervisor watches the
work after the agent has stopped: pull requests that go red or fall behind,
and backlog items that are ready to start
([ADR-0019](adr/0019-supervisor.md)).

## Red and conflicting pull requests

The daemon reads your open pull requests every 25 seconds while checks run on one
of them, and every five minutes otherwise ([more](#what-it-reads)). When one goes
red or conflicts with its base after its agent stopped, the session comes back
to the top of the queue as *blocked*, with the reason ("PR #142 conflicts with
main") and one step offered:

- `merge-base`: the agent merges the base in, resolves conflicts, runs your
  checks and pushes. It never rebases a pushed branch.
- `ci-fix`: the agent reads the failing logs and fixes them. With `ci: gh`
  set for the repository ([ci-fix](policies.md#ci-fix-staying-on-a-red-pull-request)),
  this one isn't offered: the agent is woken with it right away, up to ci-fix's
  two tries per pull request, and offered to you after that.
- `rerun`: when every failed check is a known flake, the failed jobs are rerun
  once, without waking the agent. When every failed check was cancelled before
  it ran (GitHub couldn't get a runner, say), that says nothing of the code:
  with `ci: gh` set they're rerun without asking, up to three times a push, and
  then `ci-fix` is offered to you rather than spending one of its tries.

A red check shows at once, but its step waits until the pull request's other
checks are done, or five minutes at most, so a fix sees every failure. After a
rerun, the old result isn't acted on again while the new one is on its way.

Take the same step on the same kind of
flag in two sessions, with no decline of it since, and a policy such as
`template: merge-base` / `on: conflicting` is proposed. Once you accept it, that
step runs without asking, and `valk decisions health` flags it if you keep
prompting those sessions differently before the PR comes back clean. `valk
pings` counts the steps it took.

It watches sessions with no backlog item too: an agent session whose branch has
an open PR you opened is flagged the same way (someone else's PR, checked out
to review, never is). `valk decisions health` compares how often you leave
those flags, and override the steps on them, with flags on backlog items, so
you can tell whether it reaches too far.

## What it reads

One GitHub search finds every open pull request you opened, in each repository
with an open backlog item or a live agent session, whether or not an item or a
session is on it. Other people's and bots' aren't listed. For each one you see:

- its review: draft, waiting for review (and from whom), changes requested,
  approved, or no review needed. A green one GitHub won't merge yet, a draft or one
  whose required review isn't given, shows as waiting in Flow and stays out of Needs
  you. A review you asked for where the repository requires none doesn't hold it;
- its checks: how many are done of how many, and since when. Commit statuses
  count. GitHub lists a job that waits for another only once that one is done, so
  the total can grow.

They're also read at once when Flow or the list of pull requests opens or comes
back into focus, and within 25 seconds of a push from this machine. A push from
elsewhere, with no checks running, can take five minutes to show. In tmux, the TUI
only knows it's back in focus with `set -g focus-events on`.

## Which PR to merge first

With several agents working at once, several PRs go up together. After each
poll the daemon checks which of a repository's open PRs would conflict with
each other, by test-merging their branches locally (`git merge-tree`, which
touches neither branch nor any checkout), and the supervisor page lists them
in the order to merge them:

- ready ones first (green, then pending, red), and one already conflicting
  with main last, since it needs main merged in before anything;
- a PR that collides with others goes after them, so only it has to merge
  main in, not all of them;
- then the oldest first.

Each one says whom it collides with: "merge after #236: conflicts on
src/foo.rs; then it needs the base merged in". A file one of them already
conflicts with main on doesn't count against a PR that only has that newer main
in it. It only suggests: merging stays yours.

When you merge one, every PR it was found to collide with is flagged as
conflicting right away, without waiting for GitHub to work it out again or for
the next poll, and offered `merge-base` as above. With the
`merge-base` / `conflicting` policy accepted, its agent is told to merge main
in within seconds of your merge. Once GitHub settles the PR's mergeability its
own answer wins, and the agent pushing a new head ends the prediction.

## When a PR merges

The agent whose PR merged doesn't wait for you to tell it. If it's idle, it gets
a short wrap-up typed in: the PR merged and its item shipped, so leave a handoff
note if anything's left, say what was filed, and stop. If it's mid-turn or
waiting on you, it gets the same text on its next prompt instead. Every other
agent in the repository hears on its next prompt that the base moved, without
being woken. For a PR with no backlog item, only one you opened, and that
Valkyrie saw open before it merged, counts. With the supervisor or Context off,
nothing is typed and the wrap-up waits for the next prompt.

### Carrying on to the next piece of the chain

If the item that shipped has a next piece, the wrap-up names it. A next piece
is an accepted sibling under the same parent, or an item whose `after` link
this ship cleared, with nobody on it and nothing unfinished in its way. Answer
"next", "keep going" or "do #N next" and the same agent takes it, with the
context it already has. Do that after two ships and a `template: continue` /
`on: shipped` policy is proposed. Once you accept it, the agent carries on by
itself:

- It takes the next piece on a new branch off the base in its own worktree,
  with the piece's brief. While it gets there, the piece isn't offered to anyone
  else.
- Past `quota_hold` (100% of the week unless `settings.toml` says otherwise), it
  stops instead, and its tab says the continue is held and why.
- Every third item goes to a fresh session instead, with the piece's brief and
  a note of the last wrap, so one session's context doesn't keep growing. That
  needs room under `max_running`, the old session counted until it stops.
- The chain stops at a piece that waits on something outside it, and the
  wrap-up says which piece and what it waits on. Anything outside the chain
  still waits for you.

### Starting an independent piece while a PR waits on review

Once the `on: shipped` policy is active here, a session whose PR goes green
gets one more option. If a sibling of its item, under the same parent, is
ready and has no `after` link on the PR's item, the agent hears about it on
your next prompt there. Say "next" or "keep going" and it starts that piece in
a new worktree off the base. The PR's own worktree stays on its branch, so
review comments and CI fixes go there. After the `shipped` policy has taken
three pieces itself, two such answers in two sessions propose a
`template: continue` / `on: review` policy. Once you accept it, a resting
session starts the piece by itself:

- A session has one PR waiting on review at a time, and stops at three items.
- Past `quota_hold`, it waits, and tries again on the next green read.
- The PR left in review stays a "merge PR #N" on Home and in the review run
  while the agent works on the next piece. When it merges, the agent is told,
  and it carries on with the piece it's on.

## When the week's quota is spent

Once the week's quota reaches `quota_hold` (100% unless `settings.toml` says
otherwise), no policy starts a ready item or wakes an agent to fix CI or merge the
base. A flagged session's step stays in Needs you, marked held, with the reason and
when the week resets:

- You can still take it: the step with "anyway" after it. A ready item waits on the
  TUI's board and supervisor page, and starting it yourself isn't held.
- It isn't counted and isn't pushed to your phone until the week resets. Then it's
  offered again, or the policy takes it. If the pull request changed meanwhile,
  the step is only offered.
- Rerunning failed jobs isn't held: it wakes no agent.
- A [scheduled agent job](jobs.md#scheduled-jobs) that comes due waits too, then
  runs once.
- Codex agents aren't held, since they don't spend Claude's week. A Copilot agent
  waits on Copilot's own plan.

The quota is read from running Claude sessions. If your week resets early, what's
held stays held until one of them reports the new number: prompt any Claude session.

## When memory is low

A few agents building at once can use up a machine's memory, and the daemon goes
down with them. So before it starts or wakes an agent, it checks what's available
(Linux's `MemAvailable`) and waits while less than `memory_hold` would be left: an
eighth of the machine's memory unless `settings.toml` says `memory_hold = N`, in
gigabytes, or `off`. A new agent's builds take a while to show in that number, so
each one started or woken in the last five minutes has 2 GB set aside for it (a
sixteenth of the machine's memory if that's less).

- What Valkyrie starts on its own waits and goes once there's room: launches by a
  policy, fresh sessions for a chain, reviews of pieces and what they found, a
  feature orchestrator's news, scheduled jobs that run an agent.
- A policy's CI fix or merge of the base is offered to you instead. A chain's next
  item is left for you, as past `quota_hold`. There's no second look at a stuck
  agent.
- An agent that launches, resumes or prompts another is refused, and told why. What
  it types with `valk send` waits: Enter is pressed once there's room, unless
  someone typed there first. `valk send` says so.
- What you start or type yourself always goes.

While anything waits, Needs you has a **Memory low** row that says how much is free
and what's waiting. A Mac or Windows machine holds nothing yet. Sessions that come
back after the daemon restarts aren't held, and keys that are waiting when it
restarts are dropped.

## Keeping the backlog moving

When an accepted item nobody's on has every
blocker shipped or dropped, and fewer than `max_running` agent sessions run in
its repository (3 unless `settings.toml` says `max_running = N`; yours count
too), the TUI's board offers to start it on its last agent and model: `R` starts it
and `X` leaves it. The offer isn't in Needs you and isn't pushed to your phone, since
the supervisor doesn't know your real build order or priority. On the web, start
items from the backlog or Home's ready list. When nothing
is ready, a model is asked once whether the first waiting item really needs its
unfinished blocker. Start two items this way and a `template: launch` / `on:
ready` policy is proposed, and once accepted it starts them on its own.

## The feature orchestrator

An agent on an item with pieces drives them ([Backlog](backlog.md)), but it only acts
while its own turn runs. So when one of its pieces moves, Valkyrie types it a short
message: which pieces stopped, asked something, went red or green, shipped or became
ready, and how many agents are running. When the last piece is in, it's told to run
the whole feature and hand it to you.

- News is typed only while the feature orchestrator rests and nobody typed there in the last
  minute. A question it asked you holds news back for five minutes, then the pieces
  go on and the question still stands. It holds still for 15 seconds first, so a
  policy's own step (`merge-base`, `ci-fix`) comes before it. Each state is told once,
  and counts as told when a turn begins on it. If none does, Enter is pressed again up
  to three times (never into a dialog, or once you've typed there), and the news is
  typed again after five minutes.
- A permission or a dialog in a piece's session is yours, and isn't told.
- While it lives, its pieces are its own to start: the `launch` and `continue`
  policies leave them alone, and carry on if it goes away.
- A piece you keep for yourself ([Backlog](backlog.md)) is left out: its stops and
  questions don't wake the feature orchestrator, but shipping it does, and so does handing it
  back.
- It may put its open pieces in order (`valk todo edit N --after M`, `--not-after M`),
  accepted or not. Their text and priority, and any item outside the feature, stay
  yours.
- Once a piece has shipped, its session is closed after ten clean, quiet minutes and
  its worktree taken away. One with uncommitted or unpushed work, an open pull
  request, a question, or you looking at it stays.
- Past `quota_hold`, or with the supervisor or Context off, nothing is typed.

## A review before you merge a piece

Off by default, because each review is another agent's run on your quota. You choose per
feature:

- **Web**: tick **Have a second agent review each PR** when you start its feature
  orchestrator, or later on the feature's item.
- **TUI**: starting a feature orchestrator (`↩` or `L`) opens a window with a
  **reviews** row, and `V` on the feature turns them on or off later.

Only you can change it, not an agent. A feature you haven't chosen for follows
**PR reviews** in the TUI's settings (`,`), **Settings → Features** in the web app, or
`piece_reviews` in `settings.toml`.

With it on, when the pull request of a feature's piece goes green, a second agent that
didn't write it checks it against the piece, its "Done when" list above all, before
you're asked to merge. If the change shows on screen, it opens the app as a throwaway copy,
never the one you're using. It runs on the piece's agent and model, in a session of its
own called `review PR #12` that you can watch, and a worktree beside the repository
(`<repo>-review-pr-12`) that goes away once the pull request merges or closes.

- What it finds is typed to the piece's agent and noted on the item. The fix, once
  green, is reviewed again.
- Meanwhile Flow says `Waiting: review of PR #12` and "merge PR #12" stays out of Needs
  you. You can still merge it yourself at any time.
- After two rounds with findings, when the piece's agent stops without a fix, or when
  the reviewer ends without an answer, it's the feature orchestrator's to settle, or
  yours without one. The merge then says why: `merge PR #12 (its second review still
  found problems)`.
- Each head is reviewed once, one at a time in a repository. A head that only merges
  the base branch in, with the pull request's own change the same, keeps its review.
- A pull request gets two reviews at most, whatever they found.
- It holds the merge for 45 minutes after the checks went green at most, waiting for
  its turn included. After that you're asked, with `(not reviewed in time)`, and a
  review already under way still reports.
- A reviewer can't push or merge, and can't type into other sessions. That guards
  against mistakes: it isn't a sandbox.

None starts once the 5-hour window is at 70%, by the last reading Valkyrie has. That
pull request goes to you without a review, and its next head can have one after the
window resets. With no reading yet, nothing holds it. To spend less on each, set
`review_model` in `settings.toml` (`sonnet`, say): Claude reviewers then run on it in
place of the piece's model.

Off, past `quota_hold`, or with the supervisor or Context off, no review starts and no
merge waits for one; the feature orchestrator still checks each piece itself. A piece
you keep for yourself is never reviewed, and a review under way stops when you keep it.

## A second look at a stuck agent

When a live Claude, Codex, pi or Copilot agent keeps hitting the same wall, a cheap model takes one
look and suggests one thing. Stuck means either:

- the same failure (the same tool, and the same error once numbers, paths and
  ids are taken out) three times, with no call of that tool working in between;
- or `ghost_calls` tool calls (40 by default) without a file changing, with at
  least two of them failing. An agent that's only reading code isn't stuck.

The session's own agent runs the model, unless `ghost_agent` names one for every
session. Claude's is Haiku unless `ghost_model` says otherwise; Codex's is
`codex exec` with its default model at low effort (`ghost_codex_model` to pick
another); pi's is `pi --print` with its default model at low thinking
(`ghost_pi_model`); Copilot's is `copilot -p` on its auto model
(`ghost_copilot_model`). Each runs with no tools, hooks, MCP servers or settings
(pi's also without extensions, skills or AGENTS.md), Codex's
in a read-only sandbox, and Copilot's with one tool, `view`, allowed only in a
private folder that holds the prompt (Copilot takes no prompt on stdin): it
can't edit, run anything or talk to you. (A Copilot run spends one of your
Copilot requests and leaves a saved session.) It reads
the failing call and its output, the branch's diff against its base, and up to
five hits from past sessions for that error, all redacted. The
hits are logged in `served.jsonl` like a search's. It answers with one
suggestion, or with nothing.

The agent gets the suggestion once, framed as an unreviewed observation and not
an instruction. It comes with the result of its next tool call, or with your
next prompt, whichever is first. While the model reads, the session line says
`second look…`, then `second look: <the suggestion>` until the agent's next call
of that tool shows whether it helped.

Guards:

- at most one a session an hour;
- not with the supervisor or Context off, or `ghost = off` in `settings.toml`;
- not once the week's quota is at `quota_hold` percent (100 by default).

Every suggestion is recorded in `supervisor.jsonl`, along with how the next
attempt went (worked, failed the same way, failed another way, or never came).
`valk supervise` shows the tally for the repository, so you can turn it off if
it doesn't help.

Codex sends no event for a failed call, so `valk hook codex` reads the exit code
from the session's rollout file and tells the daemon the call failed.

pi's extension reports each failed call with its error, and hands pi the
suggestion as a message it reads before its next model call. pi gets it with
the result of its next tool call only, not with your next prompt.

## The supervisor page

Everything the supervisor waits on you for, and what it did, in one place.
Press `s` on the TUI's home screen; the header counts what waits ("3 for the
supervisor: s"). On the web, what it waits on you for is in Home's Needs
you queue with everything else, what it did is in History's timeline, and
History's Supervisor tab (`s` on Home's keyboard) shows the pull
requests it watches and opens its session.

- **Waiting on you** (TUI): flagged pull requests with the step offered, ready
  items it offers to start, and step policies it learned from your answers.
  Each is answered right there (`a` takes, `o` the other step, `d` leaves or
  rejects). Flags also show on their session and offers on the board. On the web a
  flag is on its session's card, policies are Decide rows on Home, and offers to
  start aren't shown.
- **Pull requests:** each open pull request of yours the poll read on its last
  pass, each repository's in the order to merge them (numbered when there are
  two or more), with why, where its review and checks are, whom each collides
  with, and when it reads them next. One that merges or closes drops off.
- **What it did:** the last 90 days, newest first: each step you answered, each
  one a policy took without asking (named by the policy, so you can see what it
  does on its own).

The page is opened on purpose and closed again; it never stays up beside your
sessions.

## The orchestrator

The orchestrator is one agent over **all** your sessions. (The agent that drives the
pieces of a single feature is a [feature orchestrator](#the-feature-orchestrator);
the supervisor is the background watcher the rest of this page is about.)

Some things no fixed step covers: an agent that stopped short of its PR, two
agents whose work meets, or simply "what's everyone doing?". For those you can
open it: a Claude session that oversees all the others
([ADR-0019 §10](adr/0019-supervisor.md)):

```sh
valk supervise orchestrator            # start it (or find the one running); prints its id
valk supervise orchestrator --attach   # and open it in the TUI
```

- **Web:** **Start the orchestrator** under Needs you on Home (`O`). It's also on the phone's
  New session screen, on History → Supervisor, and in the command palette (`Ctrl+K`),
  which finds it by "orchestrator" or "supervisor".
- **TUI:** **Start the orchestrator** under New session on Home, or `O` from any row
  there. `c` on the supervisor page opens it too.

The row on Home is there while none runs. Once one does, it's a session named
`orchestrator` in your list, and `O` goes to it. (It was called the supervisor session
before 0.6; `valk supervise session` still works.)

- There's only ever one. Starting it again opens the one already running, and
  only you can start it, not an agent.
- Each time you prompt it, it gets the roster of every live agent session in
  every repository: state, what it's doing, any PR flag and the step on offer.
  Its first answer is a status, and it waits for you before prompting anyone.
- It reads sessions (`valk pane read`, `valk digest`, `valk todo`) and prompts
  them with `valk pane prompt`. The daemon lets a prompt through only when that
  agent is idle or done and the supervisor is on. A working agent, one waiting
  on you, or your own shell refuses its typing.
- Like every agent, it can't merge, ship, accept or drop anything.
- Every prompt it sends shows under "What it did" (`orchestrator to api:
  "…"`) and in the session's event log.

It runs only while you keep it open, so it costs tokens only then. For now it's
Claude only.

## Turning it off

```sh
valk supervise off    # no steps offered or taken; the flags still show
valk supervise on
```

Off also stops the orchestrator from prompting other sessions, and from
being started.

Turning Context off in the settings stops only the automatic steps.
