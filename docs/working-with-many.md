# Working with many agents

What helps when several agents run at once: keeping their work apart, watching
them side by side, catching up after a break, and merging what they finished.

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

Home tells you who needs you. When you'd rather watch a few agents
actually work, watch them: `f` on a session on Home, then `F` to open
Watch. On the web `f` works on an open session too, and so do the eye on a
session's row (point at it) and **Watch** in a session's menu. It's a tab of
Home, beside Sessions, on the web and in the terminal.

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

## What each row on Home says

A session on a backlog item says which one, and how far it is: four steps, for
Design, In progress, PR open and Done, as Flow has them.

- **On the web** the row starts with the steps and the item's number, `shop#3`
  when the rows are from several repositories. Then what the agent said, or the
  stage in words when it said nothing.
- **In the TUI** the steps are four squares before the age (`▪▪▫▫`). The number is
  in the detail beside the list.

A session driving a feature has no steps, since its pieces are each at their own.
One on no item says its agent and state, as does one gone on from an item that
shipped.

## The order of your sessions

Sessions keep the order you put them in, and nothing else reorders them: a new one goes
last. There's one order for the TUI's tabs, its Home and the web app, kept across
restarts, so moving a session in one moves it in all of them.

- **On the web,** drag a row under Sessions by its dots: they show when the mouse is on
  the row, and are always there on a phone. Or pick a row with `j` / `k` and press `<`
  or `>`.
- **In the TUI,** drag a tab, or press `<` or `>` on a session on Home.

A split tab moves as one. Another machine's sessions are listed after this one's, and
move among themselves.

### Sessions an agent started

On Home, a session an agent started sits under that agent's session, stepped in: what
an orchestrator launched, and what any other agent started with `valk new`,
`valk todo launch` or `valk pane split`. The ones not stepped in are yours, or
Valkyrie's own (a job, a review).

- **It's only how Home draws them.** The tab order stays the same, and so does the
  number beside a session, so the numbers down the list can skip about.
- `<`, `>` and dragging move one among those the same agent started. Moving the agent's
  session takes them along.
- A pane an agent opens in its own tab stays with that tab.
- Close the agent's session and the ones it started stay, on their own.

A session you start yourself stays on its own, also when a feature orchestrator drives
it: Flow shows which agent drives what. Sessions from before Valkyrie kept track of
this do too.

## What happened while you were gone

`valk summary` starts with **your moves**: everything only you can do, across
every session. That means a question an agent asked, a plan waiting for your
approval, red CI that ci-fix gave up on, a PR ready to merge, and an item to ship
or accept. A move that other backlog items wait behind comes first and says so
("holding up 2 pieces"); the rest follow, the longest waiting first. The list comes from what each agent said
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
A second row of choices (`h` / `l` in the TUI) keeps **All**, **Work**,
**Chats** or **Jobs**, in every window. In the web app a chat's row opens it in
Chat. Runs from before this was recorded count as work, and a job that is a
plain command isn't in History's timeline: its reports are under History → Reports.

## Merging the ready PRs in one pass

When several pull requests are ready, Home lists a `merge PR #N` row for
each. `↩` on one of those rows (in the web app, a tap) starts a **review run**,
which shows the PRs one at a time in the order they're best merged in, the same
order the backlog's Pull requests tab shows. For each PR you get its CI state,
the open PRs it would conflict with, what its agent said it did and what's left,
and its diff. If its backlog item has a "Done when" list, each line shows
[its proof](#the-proof-for-each-done-when-line).

| TUI | Web | Does |
|---|---|---|
| `m` | Merge | runs `gh pr merge --merge` as you, for this PR only, and keeps the branch |
| `c` | Comment | sends your text to the PR's session as its next prompt (a session that has ended is resumed first) |
| `→` | Skip | goes to the next PR, for this run only |
| `o` | the PR's name | opens it on GitHub |
| `p` | a tap on a line | shows the proof for each "Done when" line; in the TUI it takes the diff's place, and `p` or `esc` brings the diff back |
| `esc` | Back | ends the run |

After a merge, Valkyrie reads the remaining PRs again before it shows the next
one, so a conflict that merge just caused shows up first. Every merge takes its
own key press, so nothing merges as a batch. Agents can't merge this way: the
daemon refuses the request when it comes from an agent, and the merge guard on
their own `gh pr merge` hasn't changed. If GitHub refuses the merge (the branch
is behind its base, or a required check hasn't passed), the run shows `gh`'s
reason and stays on that PR.

### The proof for each Done when line

A pull request whose item has a "Done when" list says how each line stands, from the steps
the agent [recorded](backlog.md) with `valk todo step … --proves "<the line>"`:

| Mark | Means |
|---|---|
| `✓` | tests or a build that Valkyrie ran for this line passed on the pull request's latest commit, with nothing uncommitted |
| `✗` | the newest run for it failed |
| `!` | it passed, but on an older commit or with uncommitted changes |
| `·` | something was reported for it (words, a link, images) that Valkyrie didn't run |
| `○` | no proof |

A tick says the command passed, not that it was the right command. Nothing here blocks or
delays a merge. Proof that names no line is listed under the others as `Not tied to a line`.

In the web app, failed lines and lines with images start open, and a tap opens or closes
any line that has something to show; a tap on an image enlarges it. In the TUI, `p` shows
all of it: `j` / `k` pick a run or a picture, and `↩` opens a run's output or shows the
picture in your picture viewer. Over SSH, with no desktop, or with `--remote`, the picture is
drawn in the terminal instead, if it takes Kitty graphics; if not, look in the web app.

A reviewer agent, when you have [reviews](supervisor.md#a-review-before-you-merge-a-piece)
on, gets the same lines and how each stands. An item without a list shows none of this.
