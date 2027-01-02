# Using Valkyrie

```sh
valk                       # open the TUI
valk tutor                 # learn Valkyrie: an agent teaches it, one lesson at a time
valk new -a -- claude      # start Claude Code in a new session and attach
valk new -- codex          # start Codex in the background
valk new -- pi             # start pi (no setup step; see agents.md)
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
valk setup service         # optional: run the daemon at boot, for scheduled jobs (see jobs.md)
valk --remote box          # the TUI here, on box's sessions, over SSH
valk remote web box        # box's web app in this machine's browser, paired
```

On pages of their own: [pi and Copilot](agents.md), [Chat](chat.md),
[jobs and reports](jobs.md), and [working with many agents](working-with-many.md)
(collisions, Watch, what happened while you were gone, merging the ready PRs).

## Learning it: the tutor

`valk tutor` starts an agent (Claude, or `--agent codex`, `pi` or `copilot`) that teaches Valkyrie
one hands-on lesson at a time: sessions and their states, driving one without
attaching, the TUI, decisions, the backlog, the supervisor. It opens a shell
pane beside itself for you to type in and reads what happened, so there is
nothing to paste back. Before teaching a command it reads that command's
`--help`, so it teaches the build you have. A second `valk tutor` opens the
lesson in progress instead of starting over. `?` twice, then `t`, in the TUI
and "Start the tutor" in the web app start the same one.
`valk setup claude` also installs it as a skill, so `/valk-tutor` works in any
Claude Code session, and `valk tutor --print` shows its brief.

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
  10 GB or 5% free), Home shows a **Disk low** row at the top of Needs you,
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

## Another machine

Driving Valkyrie on your other machines, from one web app over Tailscale or
over SSH, is its own page: [Connecting your machines](machines.md).

## Agents drive their panes

An agent in a session can split its own tab and work the other panes, the way
herdr's `pane` commands do. A pane it starts never takes your keyboard.

```sh
valk pane list                     # panes of my tab: id, where it sits, state; * is me
valk pane split -d right -- npm run dev   # prints the new pane's id
valk pane run 4 "cargo test"       # type it and press Enter
valk pane wait 4 --match "test result" --timeout 300   # exits 124 on timeout
valk pane read 4 -n 40             # the last 40 lines, scrollback included
valk pane prompt 5 "fix the lint"  # an agent's next prompt; exits 3 if no turn
                                   # begins on it within some 12 seconds
valk pane prompt 5 "fix the lint" --wait   # its whole turn: prints how it ended;
                                   # exits 1 if it needs a human
valk pane resize 4 30 · valk pane close 4
```

Agents learn of it from their session-start context.

## Where each agent got to

At the end of a turn that did work, an agent wraps up: what it got done, what's
left, and what only you can do now. Its row on Home, in the terminal and on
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
minutes, or every 25 seconds while their checks run, whether `valk supervise` is on or off. Off, they're only read, never
flagged.

Open a session that waits on you, and its catch-up is at the top, in the web app
and in the TUI, so you don't have to remember what it was about:

```
#24       Choose which alerts I get                                ▪▫▫▫
so far    Drew the page for desktop and phone
asks you  approve the mockups
frees up  2 pieces: #25 Email settings, #26 Quiet hours
```

"So far" is what the agent last said it got done. "Asks you" is the question or
permission it stopped on, or what it has in Needs you; one that failed or was
cut off says `stopped` and why. "Frees up" is what waits behind its item in the
backlog. What isn't known is left out: there's no guessed summary here. Once
you've replied and the agent is at work again it says `answered` and who is
next, until you leave or the agent stops again; the web app has a button for
that, and Skip before you answer. In the TUI it's `Alt-n` for both. In the web app
a clear ask has its answers as buttons too ([more](phone.md)). In the TUI the
catch-up has rows of its own, so the agent's screen is a little shorter while
it's up. In a short pane it's only the item and what's asked.

Open one whose turn ended since you last looked with nothing for you, and three
lines sit over the top of its screen until you type, so you don't have to scroll back to
remember what it was doing:

```
Goal   #360 Re-entry card
Got to building · phase 1 done
Needs  #348 · 2 left
```

The goal is its backlog item, or the first prompt you typed. "Got to" is the
checked stage, what the wrap-up says it got done, and any ⚠ marks; with no
wrap-up it's the session's last summary line. "Needs" is what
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

## Is it helping?

`valk stats` reads what Valkyrie already records on this machine and shows the
current repository week by week, over the last 8 weeks (`--weeks N`, up to 13):

- **Sessions:** how often agents stopped and waited on you (questions,
  permissions, blocks, turn ends that asked you something), per session, and the
  stops a policy kept going instead. An agent hung up on (its tab closed) isn't a
  stop, and a red pull request is one until its reason changes or you prompt the
  agent.
- **Context:** the conversations that got the project's decisions, how many each
  read whole, what searches found, failed tool calls, and how many of those
  failed the same way as one a note or decision had already been written about.
- **Supervisor:** steps offered, taken as offered, taken by a policy, and the
  policy blocks you overrode.
- **Backlog:** items you and the agents filed, shipped, and the median days from
  filed to shipped, with a split by the agent and model each item last launched.
- **Is this what you meant?** by kind of work: how many shipped items you were asked
  about, how many you answered, and how many of those answers were no
  ([Backlog](backlog.md#is-it-what-you-meant)).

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

A plan Claude writes to its own folder (`~/.claude/plans/`) is saved as a doc here
too, and updated when Claude rewrites it. If you've edited the doc, your version stays
until Claude has read it. Once a comment of yours approves it (`lgtm`), it stays as it
was, and a rewrite becomes a new doc.

Docs from inside a repository go in `repos/<name>/`, the rest at the top. Each
one says which agent, session, commit and backlog item it came from. Agents can
edit any doc, yours too, except a plan you approved, and only from the version on
disk: if you saved in between, their edit is refused and they fold your change in first. Every version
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

## Pictures and mockups an agent shows you

An agent that made a screenshot, a picture or an HTML mockup can put it beside its
session, so you see it on your phone or from another machine without finding the file:

```sh
valk show after.png --label "After the fix"
valk show flow.html                          # a live page you can click through
valk show https://claude.ai/artifact/...     # a link, opened in a new tab
```

Agents are told about it, and have the MCP tool `show_picture`. You can run it too, with
`--session N`. Pictures come first in the list the docs button (or `D`) opens, with any
mockups on the session's backlog item; you still approve those on the item.

- **In the web app and on a phone** a picture or page opens in the pane, or full screen.
- **In the TUI** `↩` opens it in your picture viewer or browser. Over SSH, with no desktop,
  or with `valk --remote`, a picture is drawn in the terminal instead, if it takes Kitty
  graphics (Ghostty and kitty do): beside the session, then `↩` again for full size over it,
  where the arrows or `h j k l` move around one larger than the window. `esc` goes back.
  Other terminals say to open it on the web or phone, as every terminal does for a page.
  Over `--remote`, both machines need a valk with this in it. One that comes to over 8 MB
  as a PNG is shrunk to fit.
- **A page has no network** and can't reach Valkyrie. Its styles, scripts and images have to
  be inside the one file: a library loaded from a CDN won't load.
- **Valkyrie keeps a copy**, up to 10 MB each and the newest 50 in a conversation, until 30
  days after the last one shown.
