# Using Valkyrie

```sh
valk                       # open the TUI
valk tutor                 # learn Valkyrie: an agent teaches it, one lesson at a time
valk new -a -- claude      # start Claude Code in a new session and attach
valk new -- codex          # start Codex in the background
valk new -- pi             # start pi (no setup step; see "Pi" below)
valk new -w --name "fix login" -a -- claude   # in its own git worktree and branch
valk ls                    # list sessions, with their state
valk handoff 3 --to codex -a   # start codex on session 3's work, with a resume of it
valk notify "deploy done" --sound done   # a toast, ping and desktop notification
valk pings                 # where agents stopped and waited on you, last 30 days
valk stats                 # is Valkyrie helping? the agents week by week, this repo
valk sessions search WORDS # past sessions here: what failed, what fixed it, lessons on top
valk summary                # what every agent did while you were gone, as markdown
valk sessions              # agent sessions that ended, newest first, numbered
valk sessions resume 1 -a  # pick the newest back up where it left off, and attach
valk search WORDS          # the session where you (or an agent) said or did something
valk setup codex           # once, if you use Codex: adds Valkyrie's hooks
valk setup copilot         # once, if you use GitHub Copilot CLI: adds Valkyrie's hooks
valk setup alias           # optional: type v instead of valk, if nothing else is called v
valk setup service         # optional: run the daemon at boot, for scheduled jobs (see Scheduled jobs)
valk --remote box          # the TUI here, on box's sessions, over SSH
valk remote web box        # box's web app in this machine's browser, paired
```

## Learning it: the tutor

`valk tutor` starts an agent (Claude, or `--agent codex`, `pi` or `copilot`) that teaches Valkyrie
one hands-on lesson at a time: sessions and their states, driving one without
attaching, the TUI, decisions, the backlog, the supervisor. It opens a shell
pane beside itself for you to type in and reads what happened, so there is
nothing to paste back. Before teaching a command it reads that command's
`--help`, so it teaches the build you have. A second `valk tutor` opens the
lesson in progress instead of starting over. `?` on the TUI's home screen
and "Start the tutor" in the web app start the same one.
`valk setup claude` also installs it as a skill, so `/valk-tutor` works in any
Claude Code session, and `valk tutor --print` shows its brief.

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

## One worktree per agent

`-w`/`--worktree [BRANCH]` starts a session in a new git worktree, so agents in the
same repo never edit one checkout. The worktree goes beside the main checkout as
`<repo>-<branch>` (for example `~/repos/app-fix-login`).

- The branch is new, made from the current `HEAD`, unless BRANCH already exists.
  Without BRANCH, it's named after `--name`.
- Uncommitted changes and ignored files (`node_modules`, `.env`) don't come along.
- Every worktree shares the repo's decisions. The phone's New session screen has
  the same option.
- Once the work is merged, `valk worktree prune` lists which worktrees could go
  and why the others stay; `valk worktree prune --yes` takes away those whose
  branch is in `origin`'s default branch, with the branch, unless a session runs
  there, a backlog item owns it, it has no commits of its own, or it has changes.
  It lists the ignored files (`.env`, `target/`) that go with each.
- The daemon also sweeps on its own every 10 minutes, so finished worktrees and
  their build output don't fill the disk. A worktree goes when its backlog item
  shipped or was dropped, when it's merged with commits of its own, or when
  nothing moved in it for 14 days and all of it is merged or pushed to `origin`.
  It never goes while it has changes, moved within the hour, holds ignored files
  other than build output (`.env` keeps it; `target/`, `node_modules/` don't),
  is locked, has an open item on it, or a program runs in it. A shell left idle
  at its prompt there with no jobs (an agent stopped with Ctrl+C) is closed first. Its branch goes only if it's merged. Turn it off
  with `worktree_sweep = off` in `settings.toml`.
- A worktree the sweep keeps still loses its cargo `target/` folder (up to
  24 GB each) once nothing was built there for an hour and its work is done (an
  agent still sits in it after its pull request merged), or once nothing was
  built there for 3 days, whatever it's for. The next build makes it again. It
  stays while cargo builds there or a program runs from it, `valk` included.
- When a disk under Valkyrie's state or a repository it knows of runs low (under
  10 GB or 5% free), the Inbox shows a **Disk low** row at the top of Needs you,
  in the TUI and the web app, with a toast when it starts. Its one action, Free
  space, deletes every worktree's cargo `target/` that nothing was built in for an
  hour, whatever the work, with the same guards. It pushes to your phone when it
  starts, unless the web app is on screen, and counts on the badge until there's
  room.

## Which repositories you're offered

The launcher, the backlog's Repository field and the wiki all offer the same list
of repositories, which the daemon keeps. A repository is on it when a session
runs in it or a backlog item is for it, or it sits one level under a folder Valkyrie
looks in (`~/repos`, `~/src`, `~/code`, `~/projects`, `~/dev`, `~/work` and `~/git` to
start with). A worktree counts as its main checkout, however it's named.

- **Web app:** in the New session screen, × on a repo hides it. Browse to a
  repository and pick **Add … to repos**, or to a folder and pick **Find repos in …**
  to have Valkyrie look in it too. **Finding repos in N folders** lists the folders
  and the hidden repos: × stops looking in a folder, **Show** brings a repo back.
  The backlog's Repository field and the wiki's picker end with **Add a
  repository…**, which takes a path.
- **TUI:** in a backlog edit (`e`), Shift-Tab steps through the list and `^R` adds
  a repository by path, typed or pasted.

Your changes are kept in `~/.config/valkyrie/repos.json`.

## Another machine over SSH

`valk --remote HOST` opens the TUI here on HOST's sessions. HOST is anything
`ssh` takes: `box`, `me@box`, an alias from `~/.ssh/config`. Each connection
runs `ssh HOST valk bridge`, which starts HOST's daemon if need be. Pings, the
clipboard, desktop notifications and links happen on the machine you sit at.
`ls`, `new`, `kill`, `rename`, `send` and `dump` work the same way
(`valk --remote box ls`). Anything that reads a repository or this machine's
settings doesn't: run it there with `ssh box valk …`.

- Both machines need the same release. If they differ, `valk --remote` says so;
  `valk upgrade` on each keeps every session.
- `ssh` may ask for a password before the TUI starts. After that the TUI reuses
  that connection, and if it drops, reconnecting needs a key or your SSH agent.
- `valk` is found on HOST's `PATH`, else in `~/.local/bin`.
- Editing a doc and adding a phone (`p`) need HOST's own TUI: `ssh -t box valk`.

The web app works the same way. `valk remote web HOST` makes sure HOST's daemon
runs its web app (`valk web up` there), forwards a local port to it, and opens it
in your browser, paired. Each host keeps its own port (`valk remote ls`), so a
browser stays paired with each. In the desktop app, the server icon at the foot
of the rail switches hosts or connects to a new one, each in a window of its
own. While a host's window is open, its agents count on the tray and notify
you like this computer's, with the host in the title. The desktop app can't ask
for a password, so it needs your SSH key or agent.

## Agents drive their panes

An agent in a session can split its own tab and work the other panes, the way
herdr's `pane` commands do. A pane it starts never takes your keyboard.

```sh
valk pane list                     # panes of my tab: id, where it sits, state; * is me
valk pane split -d right -- npm run dev   # prints the new pane's id
valk pane run 4 "cargo test"       # type it and press Enter
valk pane wait 4 --match "test result" --timeout 300   # exits 124 on timeout
valk pane read 4 -n 40             # the last 40 lines, scrollback included
valk pane prompt 5 "fix the lint" --wait   # an agent's whole turn: prints how it
                                   # ended; exits 1 if it needs a human, 3 if the
                                   # prompt never landed
valk pane resize 4 30 · valk pane close 4
```

Agents learn of it from their session-start context.

## Where each agent got to

At the end of a turn that did work, an agent wraps up: what it got done, what's
left, and what only you can do now. Its row in the Inbox, in the terminal and on
the web, shows that in place of a guessed summary, your move first:

```
api-fix    finished   you: merge PR #381 · 2 left · phase 1: hunk detection
docs-pass  finished   all clear · rewrote phone.md
```

It stays until the agent's next wrap-up; once you prompt it again, the row goes
back to what it's doing. Agents learn to do it from their session-start context;
you or a script can too:

```sh
valk wrap --done "phase 1: hunk detection" --left "#348" --left "#349" \
  --you "merge PR #381" --next "#348" --stage your-review
valk wrap --clear
```

A wrap-up is the agent's word, so Valkyrie checks it. It compares it with the
branch in git, the pull request, the backlog item and the plan docs the agent
wrote. When they disagree, the row says so next to the agent's words, which are
left as written:

```
api-fix    finished   you: merge PR #381 · phase 1 · ⚠ says merge-ready, CI red
docs-pass  finished   all clear · rewrote phone.md · ⚠ uncommitted changes
ui-tweak   finished   PR #377 merged · was: you: merge PR #377 · tab colors
```

The checks are: a merge-ready claim against red CI or a conflict, a claim of
being in review with no PR on the branch, and "done, nothing left" with
uncommitted or unpushed changes. A PR that merged after the wrap-up moves the
work to merged. With no wrap-up, the row says what the facts show: `asked you:
<the question>` when the last reply ended on one, `you: merge PR #12`, `CI red
on PR #12`, `waiting on CI`, `stalled: commits not pushed`, or `you: approve
plan (doc 18)` for a plan doc no comment has approved yet. A comment approves
only when it says nothing else ("lgtm", "go", "sounds good, thanks"): "great,
but split step 3", "ok, one change first" or a question leaves the plan
waiting on you. A session with no item, branch or
plan only shows when it asked you something. Pull requests are read every five
minutes, whether `valk supervise` is on or off. Off, they're only read, never
flagged.

Open a session whose turn ended since you last looked, and three lines sit over
the top of its screen until you type, so you don't have to scroll back to
remember what it was doing:

```
Goal   #360 Re-entry card
Got to in-pr · phase 1 done
Needs  you: merge PR #381 · #348 · 2 left
```

The goal is its backlog item, or the first prompt you typed. "Got to" is the
checked stage, what the wrap-up says it got done, and any ⚠ marks; with no
wrap-up it's the session's last summary line. "Needs" is what's on you, what
the wrap-up says is left, and how much of its chain is left. In the TUI the
lines move to the bottom of the pane when the program's cursor is in the top
rows.

Once a session on a backlog item has clean work (nothing uncommitted or
unpushed), no open pull request and nothing on you, its row offers a close-out:

```
api-fix    finished   all clear · close? · phase 2 done
ui-tweak   finished   2 left: #348 #349 · phase 1 done
```

`all clear` means every item of its chain is shipped or dropped. The chain is
its item, that item's pieces, what it comes after, and the other pieces of its
parent. What it filed along the way doesn't count. One `x` in the TUI, or the
Close button under the session's name in the web app, closes it. Each item of
the session's that shipped loses its worktree too, if it's clean, the same
check `valk todo ship` makes. With items left, `a` (Continue) tells the session
to take the next ready one, `B` (Return to backlog) puts its own item back as
`valk todo return` does, when it's open with no pull request, and `x` twice
(Close anyway) closes it. Work that isn't clean gets no close-out: the row says
what's in the way.

Close three all-clear sessions within 15 minutes of their rows reading
`all clear`, in three different sessions, and a `template: close` / `on: clear`
policy is proposed. Once you accept it, a session that has read all clear for 10
minutes closes by itself, and its shipped items' clean worktrees go too, the same
as an `x`. Until then its row reads `all clear · closes itself soon`, and the
away digest keeps a line for it (`#12 shipped · closed on its own after 10m all
clear (policy #31)`). Anything that ends all clear starts the 10 minutes over,
including a prompt you type. A prompt typed after the 10 minutes, into a session
the policy would already have closed, counts against proposing it. Turning off
the Context setting or `valk supervise off` stops it, and retiring the policy
ends it.

When a turn that did work (edited files, committed, pushed, or opened or
changed a pull request) ends without a wrap-up, Valkyrie asks the agent for one
through its Stop hook, once, before the turn reaches you. It never asks twice in
a row. It doesn't ask when the turn ended on a question or waits on a
permission, since those already say what your move is. It doesn't ask when the
turn only read, built or tested. When a `ship` or `ci-fix` policy blocks the stop
too, the request for a wrap-up rides along with the policy's own. This works for
Claude, Codex and pi.

`valk stats` counts how often you still asked an agent where things stand, how
often it had wrapped up when you did, and how often the facts contradicted a
wrap-up. It also counts how many turns that did work were wrapped up without
being asked, and how often the hook had to ask. `valk pings` breaks that down by
check.

## When two agents' work collides

Two agents in separate worktrees of one repository that change the same lines
each show `⇄ untangling src/foo.rs lines 40–72 with #3 api (#3 owns it)`.
Valkyrie picks one owner by rule (an open pull request, else whoever changed the
file first, else the lower session number), and tells the other agent to build
around the owner's version. It clears once a later check finds their work merges
cleanly.

It comes to you in Needs you when it won't settle: still conflicting after three
of the other agent's turns, or that agent says it can't work around the owner's
lines (`valk untangle "<why>"`, which agents learn from the instruction). The
session's detail shows both versions side by side, and you pick one:

- `a` **make it the owner**: the owner's agent is told to build around it now.
- `o` **fold its work into the owner's**: its agent commits and hands over; the
  owner's agent merges that branch in.
- `d` **let both run**: they settle it when their pull requests meet.

Nothing commits, rebases or merges for an agent: each choice is a fixed message
to the agents. Every conflict ends up as a line in the repository's
`supervisor.jsonl`: owner, the rule that picked it, turns, what you chose, and
how it ended.

Work that merges cleanly can still fail to build: one agent changes what
`parse` takes while another adds new calls to the old one. The agent adding the
calls is told, once, on its next edit or prompt: "session #3 api is changing
`fn parse(cfg)` to `fn parse(cfg, opts)` in src/config.rs; your branch adds 4
lines that use `parse`". It goes by the definition's first line, so a change
further down a signature spread over several lines isn't seen.

## Watch: several sessions side by side

The Inbox tells you who needs you. When you'd rather watch a few agents
actually work, watch them: `f` on a session in the Inbox (on the web, too, or
**Watch** in a session's menu), then `F` to open Watch. It's a tab of
Work (`g w`), beside Flow and Features, on the web and in the terminal.

Watch holds four. Each tile is one session, kept live: its state and what it
says it's doing, then its screen in the terminal, or its conversation on the
web. `j` and `k` move between tiles, `↩` opens the one you're on, `1`–`9`
answer it when it asks, `/` writes a line to it without opening it, and `f`
stops watching it. On the web a tile's name opens it, its answers are buttons,
and each tile has a line to write in; on a phone the tiles are a row you swipe
through.

Valkyrie keeps one list for all your clients, so the terminal and the web app
watch the same sessions. It's a view, not a layout: your tabs and splits stay
as they are.

## What happened while you were gone

`valk summary` starts with **your moves**: everything only you can do, across
every session, most urgent first. That means a question an agent asked, then a
plan waiting for your approval, red CI that ci-fix gave up on, a PR ready to
merge, and an item to ship or accept. The list comes from what each agent said
in its wrap-up (`valk wrap`), checked against git, the PR and the backlog.
When the two disagree, you see a ⚠ ("says merge-ready, CI red"), and a PR that
merged since the wrap-up shows as "ship #N", not "merge". Two sessions asking
for the same thing show up as one move.

After that comes a line for each agent session since you were last away, with
what its agent said it got done and what's left. It counts you as gone after 30
minutes without typing into any session. It's markdown, so you can paste it as
a standup.

```sh
valk summary                       # since you were last gone
valk summary --since yesterday --by day
valk summary --since 12h --json
```

History (`h` in the TUI, History in the web app) shows the same thing under
**Since you left**: your moves on top, then the sessions in flight, waiting on
CI, and finished. Every line opens something. `↩` or a tap on a move opens the
PR, the plan doc or the item it's about, or its session with the reply box
focused. A session that has ended resumes with `R`. The other windows (today,
3 days and longer) keep the by-day timeline with the supervisor's steps, and
`y` or Copy copies the markdown.

A chat's row says `chat`, and an unattended agent run's says `job` and which.
A second row of choices (`h` / `l` in the TUI) keeps **all**, **work**,
**chats** or **jobs**, in every window. In the web app a chat's row opens it in
Chat. Runs from before this was recorded count as work, and a job that is a
plain command isn't in History's timeline: its reports are under History → Reports.

## Chat

Not everything is work in a repository. **Chat** is a section of its own
(the second tab on the phone, `g c` in either app) for asking an agent
anything. A chat runs in a home folder, `~/assistant` unless you change it,
with the short start (the lean profile), on Claude Code pinned to Sonnet.

- **New chat** (`n`, or the rail's + while you're in Chat) opens the usual
  composer with its place set to Chat. What you type is the first message.
  The model chip (tab in the TUI) picks another model for this chat only.
- The list has the live chats and the past ones, newest first, under their
  day. A reply you haven't opened is bold. `/` searches what was said in them.
- A chat whose agent sits idle for 15 minutes is ended, so a month of chats
  doesn't keep a month of agents running. Its row stays, still bold if you
  hadn't read its last reply. In the web app, opening an ended chat shows the
  conversation without starting anything, and a reply starts it again on its
  conversation, with what you typed. In the TUI, ↩ starts it again. A chat
  comes back only on the account it ran on: if the settings name another one
  now, its row says why it can't. Set the minutes, or 0 for never, with the
  other chat settings.
- A personal job's run is listed at the top under **Job runs** while it goes,
  and opens as a session. Its report takes its place once it files one. The web app
  lists every connected host's; the TUI lists this daemon's. A project job's run
  stays under the Inbox's Sessions, named for its job.
- Chats stay off the Inbox's Sessions. A chat whose turn ended is never
  something that needs you; a question or a permission prompt from one is, and
  shows in Needs you like any other. Opening it lands in Chat.
- When a chat replies and you're away from the keyboard with no web app on
  screen, your phone gets the reply. It never counts on the badge, and reading
  the chat clears it with the next push. A reply on another connected machine
  comes through too, once that machine runs a version that sends them.

### Chatting on another machine

If your assistant lives on another machine, add it under Settings →
Connections, then pick it as the **chat host**: Settings → Chat host in the web
app, or `,` on the Chat page in the TUI. It's one choice for this machine's web
app, on every device, and its TUI. New chats then start over there, in that
machine's chat folder, on its model and account. While it can't be reached, a
new chat waits and keeps what you typed; it never starts here instead.

In the web app the list and the search hold every connected machine's chats,
each tagged with its machine, and a reply goes to the machine the chat is on.
The TUI lists this machine's chats, and `n` opens the chat host's own Chat over
`valk --remote`. Moving a chat to a project works on the machine it runs on.

The folder, the agent, the model, the account, and the idle minutes are under Settings → Chat in
the web app, and `,` on the Chat page in the TUI. Only you can change them,
not an agent. By default a chat uses the agent's own login. To use another
account, name an env file that only you can read (`chmod 600`). If that file
can't be read, or anyone else can read it, the chat doesn't start. It never
falls back to your login quietly.

### Moving a chat to a project

When a chat turns into work on a repo, **Move to a project** (the button on a
chat in the web app, `m` on a running chat in the TUI) starts a session in the
repo on what the chat settled. Pick the repo, read the summary, change it if
you like (`e` opens it in your editor in the TUI), and choose whether the whole
chat goes along as a file (on by default; it's kept privately in Valkyrie's
state folder). The session runs on the repo's usual agent and steering, which
the chips (`a` and `s`) change. One **Start in <repo>** and it runs.

The summary is written by the chat's own agent and model, on the account the
chat started on, with no tools. A chat on a private account never has its words
sent anywhere else. When that agent can't write one, the move takes the chat's
last reply instead and says why. The chat keeps running. Each end links to the
other: the new session says "from chat '…'" and opens on a "Moved from chat"
card, and the chat and its row say "Moved to <repo> · session N". Only you can
move a chat, not an agent.

`valk handoff 3 --to claude --cwd ~/repos/app` does the same from a shell, and
`--cwd` starts any handoff in another folder.

## Reports from unattended runs

A run nobody watches, such as a scheduled job, shouldn't put a line in Needs you
every time it ends. Start it unattended and it files a **report** instead:

```sh
valk new --unattended mail --push failure -- claude -p "triage my inbox"
valk new --unattended disk --push never -- sh -c 'df -h /'
```

The report records how the run ended and what it said. It's filed once per run,
at whichever comes first:

- a turn ends: done, with the agent's whole last reply
- it asks a question or for a permission: failed, with what it asked, since
  nobody is there to answer
- a failed turn, or the program exits non-zero: failed. An exit quotes the
  screen's last lines, so a plain command's output is its report.

A report never counts toward Needs you, the badge or the tray. Unread ones are
listed under **Reports** in the Inbox, next to Needs you. Opening one marks it
read and moves it to History: History → Reports in the web app, `u` in the TUI.
It stays there for 30 days.

A failed run is the exception, whether it's a scheduled job's or one started
with `valk new --unattended`. Its report waits in Needs you and counts on the
badge until you open it or a later run of the job ends, whether that run
succeeds or fails. A quiet run that ends ok also clears it,
even though it files no report. There's one item per job: a newer failure
replaces the older one, which stays unread under Reports. Both the web app and
the TUI list every connected host's failures.

In the web app, another host's unread reports are in the same Inbox list,
tagged with the host's name. Opening one marks it read on that host. History →
Reports lists every connected host's too, read or not, tagged the same way, and
a job's page links each run's report, whichever host it's on. In the TUI,
`valk --remote <host>` shows that host's reports.

The rest of Needs you works the same way: every connected host's
waiting sessions, decisions to review, ready items, agent-filed items, proposed
jobs, next moves (ship, accept, merge) and a low disk are in the one list, tagged
with the host. In the web app your answer goes to the host it came from. With
that host's pushes turned on in Settings → Connections, they count on the phone's
badge, and decisions, ready items, proposed jobs and a low disk push as home's do.

The TUI only reads another host's Needs you, and it needs that host's pushes
turned on too. Each row starts with the host's name and counts with yours, and
the preview shows what it says. ↩ opens that host over `valk --remote`, where you
answer it. A host that can't be read lists nothing. When nothing else needs you,
the Inbox names the hosts it hasn't heard from.

A scheduled job's report links back to its job: **Open job** (`o`) goes to the
job's page, and **Run again** (`r`) starts a run now, as the job page's Run now
does. Both act on the host the report came from. A run started by hand with
`valk new --unattended`, or one whose job was removed, has neither.

`--push` sets when a report goes to your phone: `always`, `failure` (the
default) or `never`. A push goes out as soon as the report is filed, whether or
not you're at the desk. Tapping it opens the report.

## Scheduled jobs

Valkyrie has its own cron. Claude Code's scheduled tasks end with the session
that made them, and Codex has none. A job is a cron line, a folder, and either
one headless agent turn or a plain command. Each run is an unattended session,
so it ends in a report (above). Only a failed run's report waits in Needs you.

```sh
valk jobs add mail --cron "0 7 * * 1-5" --agent claude --model haiku \
  --env ~/.config/valk/api.env --prompt @prompts/mail.md --push always
valk jobs add backup --cron @daily --timeout 2h -- restic backup ~/docs
valk jobs                      # each job, its next fire and its last run
valk jobs run mail             # now
valk jobs retry mail           # again, after a failed run
valk jobs history mail         # start, length, session, tokens, result
valk jobs edit mail --model sonnet
valk jobs pause mail; valk jobs resume mail; valk jobs rm mail
```

- **When.** Five fields (minute hour day month weekday) in the daemon's local
  time, or `@hourly`, `@daily`, `@weekly`, `@monthly`, `@yearly`.
- **Agent runs** use `claude -p`, `codex exec` or `pi -p`, with the model
  pinned per job (pi can run on a local model, below). `--prompt @FILE` reads the prompt from a file in the folder
  at each run.
- **Account.** An agent job must name the account it runs as. `--env FILE` is
  a `KEY=VALUE` file that only you can read (`chmod 600`). It's read at each
  run, and its values go only into that run's environment, never into
  Valkyrie's files or logs. `--env inherit` uses the daemon's own login. A
  command job inherits unless it's given a file.
- **Checked when you save it.** Adding or editing a command job is refused if
  its program couldn't start: a path must exist and be executable, and a bare
  name must be on the daemon's `PATH`, which can differ from your shell's (or on
  the `PATH` its env file sets). An env file must exist and be readable only by
  you. One that breaks later is a failed report at its next run.
- **Tools are denied by default.** `--allow TOOL` (repeat it) is Claude's
  `--allowedTools` or pi's `--tools`. With none, Claude keeps its read-only
  defaults and pi gets no tools. `--permission` is Claude's permission mode or
  Codex's sandbox (`read-only` unless given). A tool the run wasn't allowed
  makes it a failed report. Nothing is bypassed unless you name the bypass.
- **Timeout.** A run is killed after `--timeout` (30 minutes by default) and
  reported as timed out.
- **Quiet when there's nothing to say.** `--quiet` (off by default;
  `valk jobs edit NAME --no-quiet` turns it off) is for checks that print
  nothing when all is well, such as an urgent-mail check every few hours. A run
  that exits 0 with no output, trimmed, files no report and pushes nothing;
  its history row still records it, as `ok · quiet`. For an agent job the
  output is its final reply, so its prompt should say to reply with nothing
  when there's nothing to report. A failure, a timeout or any output files a
  report as usual, and `--push` decides whether it pushes. The jobs screens in
  the TUI and the web app set it too (**When ok**).
- **Overlap.** A fire that comes while the last run is still going is skipped,
  and the skip is recorded.
- **Durable.** Jobs and their history are kept across restarts and upgrades.
  A fire missed while the machine was down runs once when the daemon is back,
  however many were missed. A paused job owes nothing when it resumes.
- **Never merges or ships.** Every program a job starts counts as an agent to
  the daemon, so merging, shipping and accepting are refused, whatever it
  runs. (A script that calls `gh pr merge` itself goes around Valkyrie, so
  don't schedule one.)
- **Yours to add and run.** Adding, editing, removing, pausing, resuming,
  running and retrying a job is for you, from your own terminal or a paired
  device: an agent, or a job's own run, is refused, so nothing schedules work
  for itself. Anyone can list jobs and read their history.
- **An agent proposes; you approve.** Ask an agent to "make me a job that..."
  and it drafts one with `valk jobs propose add NAME ...` (the same options as
  `valk jobs add`), or a change with `valk jobs propose edit NAME ...`, or the
  MCP tool `propose_job`. The proposal is kept but never scheduled. It waits in
  Needs you on the TUI and the web app, and pushes to your phone. Its card shows
  the whole spec, or for a change only what changes, with ⚠ on what gives the
  run more than the defaults: a bypassed permission, allowed tools, an MCP
  config, an env file, a program to run. An env file shows as its path. A
  proposal never reads it; your approval does, as your own add would. **Approve**
  schedules it (`a` in the TUI), **Edit** opens it in the jobs dialog to change
  first, and saving there approves it (↩ in the TUI), and **Reject** drops it
  (`d`). From a terminal, use `valk jobs proposals`, `valk jobs approve ID` and
  `valk jobs reject ID`. A change is refused if the job changed after it was
  proposed. A newer proposal from the same session replaces that session's
  older one, and at most 20 wait. Removing, pausing and running have no
  proposal route.
- A finished run's session stays for an hour for you to look at, then closes.
  Its report stays.

The Jobs screens (`J` in the TUI, Jobs in the web app) list, add, run and change
them too. With other machines in Settings → Connections, both list every host's
jobs, each row naming its host.

The TUI only reads another host's jobs. It needs that host's pushes turned on in
the web app's Settings → Connections; without them, the host's row says so. ↩ on
one of its jobs shows the details and the last run, and ↩ again opens the host
over `valk --remote`, where `J` has the run history and changes the job.

### Run jobs without a login

Jobs only fire while the daemon runs. On a machine nobody logs into, install
it as a service:

```sh
valk setup service --print       # show the service file and what it would run
valk setup service               # write it, turn it on, start it if no daemon runs
valk setup service --uninstall   # turn it off and delete it; a running daemon keeps running
```

- **Linux** gets a systemd user unit, `~/.config/systemd/user/valk-daemon.service`,
  turned on at boot. A user unit only starts at boot with linger on
  (`loginctl enable-linger`). Without it, the service starts at your first login
  and stops at your last logout. Setup warns when linger is off, and at a
  terminal it offers to turn it on.
- **macOS** gets a LaunchAgent, `~/Library/LaunchAgents/dev.valkyrie.daemon.plist`,
  restarted if it crashes. A LaunchAgent starts at login, so an always-on Mac
  needs automatic login.
- **Windows** isn't supported yet. The command prints how to set up a Task
  Scheduler task by hand.
- **The service's environment.** It gets the `PATH` of the shell you run setup
  from, which is how jobs find `claude`, `python` and the rest. It also gets your
  login shell and any `XDG_*_HOME` folders you set, and nothing else: an agent's
  variables never reach it. Folders only that session had are dropped (temp and
  runtime folders, a folder named for a session's id). Homebrew's folders are
  added on macOS. To change the `PATH`, run setup again from a shell that has
  the `PATH` you want.
- **Warnings.** Setup warns when linger is off, when an agent on your `PATH`
  isn't on the service's, and when a job would trip under the service: an agent
  job on `--env inherit` (the service has no keys from your shell), an env file
  that's missing or readable by others, or a program not on the service's `PATH`.
  It looks at the env files' permissions and never reads them.
- **A running daemon is left alone.** Switching it to the service would end its
  sessions, so setup only turns the service on. Then it says how to switch: from a
  plain terminal (not an agent's), stop the old daemon and
  `systemctl --user start valk-daemon`. Otherwise the service takes over at the
  next boot or login.
- **One daemon.** Once the service is set up, a `valk` that finds no daemon
  running starts the service instead of a daemon of its own. A service daemon
  started while another daemon is running exits cleanly, so it isn't restarted
  over and over. `valk upgrade` keeps working: the service's daemon switches to
  the new binary in place.
- A file at that path that valk didn't write (a unit written by hand) is shown,
  not replaced; `--force` replaces it. The log is still `daemon.log` in the
  state folder.

### pi on a local model

A job can run pi against an OpenAI-compatible server you host, such as
llama.cpp serving Qwen on another box on your tailnet. That way private or bulk
work stays on your machines and doesn't depend on one vendor's account.
Valkyrie only starts `pi -p --model PROVIDER/ID`. The provider, its address and
any key live in pi's own config, and Valkyrie never reads them.

1. Add the server to pi's `~/.pi/agent/models.json` on the machine the daemon
   runs on:

   ```json
   {
     "providers": {
       "lan": {
         "baseUrl": "http://qwen-box:8080/v1",
         "api": "openai-completions",
         "apiKey": "$LAN_LLM_KEY",
         "models": [{ "id": "qwen4:35b-a3b", "contextWindow": 100000 }]
       }
     }
   }
   ```

   A server with no key still needs a placeholder `apiKey` such as `"none"`.
   `$NAME` reads the key from the environment, so it can come from the job's
   `--env` file, the same as any other account. See pi's `docs/models.md` and
   `docs/llama-cpp.md`.
2. Check it by hand: `pi -p --model lan/qwen4:35b-a3b --no-tools "say hi"`.
   `pi --list-models` shows the names `--model` and `--fallback-model` take.
3. Add the job. This one, a news digest, holds nothing private, so it can fall
   back to a cloud model:

   ```sh
   valk jobs add digest --cron "0 6 * * *" --agent pi \
     --model lan/qwen4:35b-a3b --fallback-model anthropic/claude-haiku-5-5 \
     --env ~/.config/valk/pi.env --prompt @prompts/digest.md
   ```

**When the server is down.** A run whose error says it never reached its
model server (connection refused, timed out, no route) files a report that
says **model server unreachable**, with the job and the model. That report is
filed whether or not a fallback follows, and it pushes as the job's `--push`
says. With `--fallback-model`, the job then runs once more at once on that
model (`history` shows it as "on the fallback model"). That run files its own
report, named `digest (fallback anthropic/claude-haiku-5-5)`, so you see both:
that the local server was down, and what the fallback did. A fallback run that
can't reach its server either doesn't fall back again. `--fallback-model none`
removes the fallback. The fallback model needs its own credentials, so put its
key in the same env file or in pi's login.

**A cloud fallback leaves the fleet.** Whenever the local server is down, a
fallback to a cloud model sends the job's prompt to that provider, along with
anything the run reads on your machines. For a private job, leave out
`--fallback-model` (the unreachable report still tells you the run didn't
happen), or fall back to another local model, e.g. a second llama.cpp box
under its own provider in `models.json`.

**How long a down box takes to fail.** A server that refuses the connection
fails in about 15 seconds. A box that's switched off or off the tailnet
doesn't answer at all, so each attempt waits out pi's 10-second connect
timeout. pi retries 3 times by default, which comes to about a minute. To fail
sooner, lower pi's retries in `~/.pi/agent/settings.json`:

```json
{ "retry": { "maxRetries": 1 } }
```

That brings it to about 20 seconds. Use the agent-directory file: pi running
headless ignores a project's `.pi/settings.json` in a folder it hasn't been
told to trust. Don't lower `retry.provider.timeoutMs` for this. It's pi's
request timeout, and a slow local model can need longer than a short timeout
allows. Either way, a run that still hangs is killed at the job's `--timeout`.

The same model names work for a pi session you start yourself, e.g.
`valk new -- pi --model lan/qwen4:35b-a3b`.

Each run is a session of its own, so its output never lands in a conversation
you're having. A run that stopped on a question stays open: open it from the
report (`s` in the TUI, Session in the web app) to answer. The session keeps its
unattended mark across a daemon restart.

## Merging the ready PRs in one pass

When several pull requests are ready, the Inbox lists a `merge PR #N` row for
each. `↩` on one of those rows (in the web app, a tap) starts a **review run**,
which shows the PRs one at a time in the order they're best merged in, the same
order the backlog's Pull requests tab shows. For each PR you get its CI state,
the open PRs it would conflict with, what its agent said it did and what's left,
and its diff.

| TUI | Web | Does |
|---|---|---|
| `m` | Merge | runs `gh pr merge --merge` as you, for this PR only, and keeps the branch |
| `c` | Comment | sends your text to the PR's session as its next prompt (a session that has ended is resumed first) |
| `→` | Skip | goes to the next PR, for this run only |
| `o` | the PR's name | opens it on GitHub |
| `esc` | Back | ends the run |

After a merge, Valkyrie reads the remaining PRs again before it shows the next
one, so a conflict that merge just caused shows up first. Every merge takes its
own key press, so nothing merges as a batch. Agents can't merge this way: the
daemon refuses the request when it comes from an agent, and the merge guard on
their own `gh pr merge` hasn't changed. If GitHub refuses the merge (the branch
is behind its base, or a required check hasn't passed), the run shows `gh`'s
reason and stays on that PR.

## Is it helping?

`valk stats` reads what Valkyrie already records on this machine and shows the
current repository week by week, over the last 8 weeks (`--weeks N`, up to 13):

- **Sessions:** how often agents stopped and waited on you (questions,
  permissions, blocks, turn ends that asked you something), per session, and the
  stops a policy kept going instead.
- **Context:** the conversations that got the project's decisions, how many each
  read whole, what searches found, failed tool calls, and how many of those
  failed the same way as one a note or decision had already been written about.
- **Supervisor:** steps offered, taken as offered, taken by a policy, and the
  policy blocks you overrode.
- **Backlog:** items you and the agents filed, shipped, and the median days from
  filed to shipped, with a split by the agent and model each item last launched.

On top, a trend sets the later half of the window against the earlier half and
says better, worse or flat. The trend shows correlation, not cause: a better
number can come from anything else that changed that month too.

```sh
valk stats                       # this repository, the last 8 weeks
valk stats --repo ~/repos/app --weeks 4
valk stats --json
```

**Which features get used** is counted only with **Analytics** on (the settings
panel, `,`, or `analytics = on` in `settings.toml`; `VALK_ANALYTICS=on|off`
overrides it). It's off by default. With it on, each `valk` subcommand, MCP tool
call, and action taken in the TUI or web app (start, launch, review, search and so
on, not typing or scrolling) adds a line to `~/.local/state/valkyrie/usage.jsonl`:
when, where, the feature's name, and whether you or an agent used it. Arguments
are never recorded, nothing leaves the machine, and lines older than 90 days are
dropped. `valk stats` then lists what got used, by you and by agents, and the
commands nobody ran.

## Picking up a session you closed

`valk sessions` lists the Claude and Codex sessions of the last 31 days that
have ended, newest first: what each was about, where its work ended up and when.
`valk sessions resume N` starts number N again in a new tab, on its own
conversation, in its own directory, with the options it started with (its
first prompt isn't sent again). If its worktree has been taken away since, it
is added back on the session's branch first. A session whose conversation is
already running again isn't listed, and resuming one twice opens the same tab.

```sh
valk sessions                     # the list (also `valk sessions recent --json`)
valk sessions resume 2 --attach   # by number, or by the key `--json` gives
```

In the TUI it's `h` on the home screen, then `↩` on a session. On the phone,
the arrow-in-a-circle on the home screen, then tap one.

## Find the session where you said something

`valk search` finds the sessions whose history holds every word you give it,
in any case: your prompts, each agent's closing reply at the end of a turn, the
files it wrote or edited, and what it was about (its backlog item, topic,
branch and pull request). `"Quote"` a phrase to keep it whole. You get one hit
per session, newest first, with the time and the line that matched. Each hit
also says how to get back to that session: `valk attach N` while it's running,
or for a closed one a `valk new … -- claude --resume <id>` that picks its
conversation up again in a new session where it worked. It reads the same logs
the summary does, all of them: Valkyrie keeps them after the agents delete their
own transcripts (Claude Code's go after about 30 days), so an old session is
still found, though resuming it may not work.

```sh
valk search zoom pane                 # every session Valkyrie kept
valk search '"merge guard"' --since 3d
valk search layout.rs --repo .        # only this repository
valk search flaky test --json
```

Agents can search the same way: from their shell, or with the MCP tool
`search_history`. A [lean](settings.md) session's start block points at it for
recalling a past conversation.

The agent's mid-turn messages aren't searched, only the reply it ended each
turn with. A hit whose worktree has since been removed says so: the agent may
not find its conversation from another folder. In the web app, the magnifier on
the home screen (or `/`) opens the same search. A running session opens on a
tap, and a closed one has a Resume button.

## Docs for you to read

Agents write plans, research and reports as markdown into one docs folder
instead of scattering them around the repository. Point it at a folder in your
Obsidian vault and they show up there:

```sh
valk doc root ~/vault/valk         # you only; an agent can't move it
valk doc list                      # newest first
valk doc read 3                    # with the hash an edit needs
```

Docs from inside a repository go in `repos/<name>/`, the rest at the top. Each
one says which agent, session, commit and backlog item it came from. Agents can
edit any doc, yours too, but only from the version on disk: if you saved in
between, their edit is refused and they fold your change in first. Every version
an edit replaces is kept.

The web app's **Docs** page (the page icon on the home screen) lists them, with a
count of the ones an agent wrote since you last looked. It shows them read-only,
with tables, task lists and `[[wikilinks]]` to other docs. It never writes to a
file, so your own docs stay as you left them.

To comment on a doc, tap a heading, paragraph, list item or code block, or use
**Comment on the doc**. If the session that wrote it is still running, its agent
gets your comment at its next prompt, with the text you tapped. The comment shows
as *sent* until that session edits the doc, and then as *answered*. If the
session is gone, the comment stays *open* on the doc. **Resolve** closes a
comment. Comments are kept beside the docs in `<state dir>/docs/comments/`, not
in the files, so Obsidian never sees them. Only Claude sessions get comments for
now.
