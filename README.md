<div align="center">

<img src="web/public/icons/icon-512.png" width="128" alt="Valkyrie logo: a horned, braided Viking helmet in violet neon">

# Valkyrie

**Run all your coding agents in one place, and know which one needs you next.**

Valkyrie runs Claude Code, Codex, pi and Copilot side by side. You give them
work from a backlog, answer them when they ask, and merge what they finish.
It works in your terminal, in a browser and on your phone.

[![CI](https://github.com/bjschnell/Valkyrie/actions/workflows/ci.yml/badge.svg)](https://github.com/bjschnell/Valkyrie/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/bjschnell/Valkyrie?label=release&color=bd93f9)](https://github.com/bjschnell/Valkyrie/releases)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-ff79c6)](LICENSE)
[![Built with Rust](https://img.shields.io/badge/built%20with-Rust-dea584?logo=rust)](https://www.rust-lang.org)
![Platforms](https://img.shields.io/badge/runs%20on-Linux%20%C2%B7%20macOS%20%C2%B7%20Windows%20%C2%B7%20WSL2-50fa7b)

<img src="docs/images/demo.gif" alt="Valkyrie in the terminal: an agent stops on a permission prompt and moves to the top of the list, gets its answer and goes back to work, and another one finishes" width="100%">

```sh
curl -fsSL https://raw.githubusercontent.com/bjschnell/Valkyrie/main/install-release.sh | bash
```

<sub>Free and open source. One binary, no sudo. Windows is in the [quick start](#quick-start).</sub>

</div>

## Why use it

One coding agent is easy to keep up with. With five, one has been waiting on a
yes for twenty minutes, two are editing the same file, and you're telling the
third one today that you use pnpm.

Valkyrie takes care of that part. It keeps every agent running in the
background, shows you the ones that are waiting, gives each backlog item its own
copy of the repo, and passes on what you've already told the others. You decide
what gets built and what gets merged.

You keep using the agents you have, with your own logins. Valkyrie doesn't add
anything to your repo or your CLAUDE.md.

## What it looks like

### See who needs you

Home lists the agents waiting on you, with what they asked. Answer with a click
or a key, and they carry on. When two agents keep changing the same lines, you
see both versions and pick one.

<img src="docs/images/web-home.png" alt="Home: a pull request to merge, two agents in conflict with both versions of the line, and an open session asking to run the payment tests, with its answers as buttons" width="100%">

### Start agents from a backlog

Write down a bug or an idea when you think of it. Later, start an agent on it
with one click. It gets its own branch and checkout, and the card moves along as
the agent works. Agents can add things they find, and you choose which to keep.

<img src="docs/images/web-backlog.png" alt="The backlog board with Up next, In progress, In review and Done, and a bug an agent filed waiting to be accepted" width="100%">

### Agree on it before it's built

An item can say why you want it, what you'll see and when it's done. An agent can
write that with you. For a new screen, it shows you a mockup and waits for your
yes.

<img src="docs/images/web-mockup.png" alt="A backlog item open beside the board: why, what you'll see, a Done when list, and a mockup with Ask for changes and Approve mockup buttons" width="100%">

### Follow a big feature

Split a feature into pieces and one agent can run the whole thing. It starts the
pieces, answers the other agents' questions and brings you the ones only you can
answer. Flow shows how far each piece is.

<img src="docs/images/web-flow.png" alt="Flow: a guest checkout feature with four pieces going from Design to Done, one running its tests, two waiting on you and one shipped" width="100%">

### Watch them work

Put up to four agents side by side. Each tile is live, and you can answer or type
in it.

<img src="docs/images/web-watch.png" alt="Watch: four live sessions in a grid, one of them with a permission prompt's answers as buttons" width="100%">

### Check the work, then merge

Go through the finished pull requests in the order they should merge. Each one
shows its CI, its diff and which of your "Done when" checks passed on the latest
commit.

<img src="docs/images/web-review.png" alt="A review run on a pull request: two checks passed on the latest commit, one passed on an older commit, with Merge, Comment and Skip above the diff" width="100%">

### Say things once

Correct one agent, and Valkyrie suggests a rule from what you said. Accept it and
every agent in that repo gets it. Agents can also write a wiki of how the repo is
built, so the next one doesn't have to work it out again.

<p align="center">
  <img src="docs/images/web-memory.png" alt="Memory: a proposed rule, Don't add a date library, with the message it came from, above the rules already in use" width="49%">
  <img src="docs/images/web-wiki.png" alt="The wiki agents wrote about a repo, with one page marked stale" width="49%">
</p>

### Leave, and come back

When you've been away, History lists what's waiting on you first, then what each
agent did. Jobs run agents or commands on a schedule and leave you a report.

<p align="center">
  <img src="docs/images/web-history.png" alt="History since you left: three things to do, then the work in flight" width="49%">
  <img src="docs/images/web-jobs.png" alt="A scheduled job that reads last night's errors every weekday at 7, with its past runs" width="49%">
</p>

### Ask about anything

Chat is for everything that isn't in a repo. If a chat turns into real work, move
it to a project and an agent starts from what you settled.

<img src="docs/images/web-chat.png" alt="A chat about which database to use for a side project, with a Move to a project button" width="100%">

### Use it from your phone

It's the same app. You get a notification when an agent needs you, and you can
answer, read the diff or start something new from wherever you are.

<p align="center">
  <img src="docs/images/phone.png" alt="The phone app: Home with the supervisor's fix for a pull request that conflicts with main, and a session as a chat" width="49%">
  <img src="docs/images/phone-work.png" alt="A finished agent's diff with Commit it, Run the tests and Explain buttons, and the backlog on a phone" width="49%">
</p>

### All your machines in one list

Connect your other computers and their agents show up next to the ones here, each
with the name of its machine.

<p align="center">
  <img src="docs/images/web-machines.png" alt="Home with sessions from other machines in the same list, each tagged with its machine" width="70%">
</p>

### Make it yours

Pick one of eighteen themes, or make your own.

<img src="docs/images/themes.png" alt="The terminal app in the tokyonight, matrix, cyberpunk and gruvbox themes" width="100%">

## Everything it does

**Keeping up with agents**

- Lists every agent that's asking, blocked or finished, and jumps to the next with `Alt-n`
- Plays a sound when an agent needs you, and sends a push when you're away
- Keeps agents running when you close the window or lose SSH
- Shows a short wrap-up when an agent stops: what it did, what's left and what you need to do, checked against git and the pull request
- Opens an agent's diff, docs, screenshots and mockups beside its session
- Resumes sessions you closed, and searches everything you or an agent said

**Planning and building**

- Tracks bugs, features, chores, research and cleanup, with priorities and what has to come first
- Refines a rough idea with an agent before anyone builds it, and splits it up if it's big
- Records proof as an agent goes: the failing test, the passing one, before and after screenshots
- Starts the next ready item for you, if you let it
- Hands work from one agent to another, say Claude to Codex, along with where it got to

**Keeping agents out of trouble**

- Gives each backlog item its own git worktree, and cleans it up when the work is merged
- Warns an agent when another one is changing the same lines, or a function it calls
- Offers a fix when a pull request goes red or conflicts with main
- Has a small model take a second look when an agent is stuck
- Tells a Claude agent what worked when another one just got past the same error
- Can have a second agent review each piece of a feature before you merge it
- Holds back new agents when your weekly quota or your memory (on Linux) runs out

**Remembering things**

- Keeps your rules per repo, and your own habits across all of them
- Keeps the steps for things you do often as skills, once you approve them
- Learns how far you like work taken (commit, push or pull request) and keeps an agent going until it's there
- Lets agents search past sessions for what failed and what fixed it
- Flags rules that look out of date
- Lets you choose how much of this each folder gets, down to none

**Everything else**

- Chats, scheduled jobs and their reports
- Plans and research as markdown in a folder you pick, such as an Obsidian vault, with comments that reach the agent
- `valk stats`, to see week by week whether agents wait on you less
- A terminal app, a web app you can install on your phone, and a desktop app in your tray
- Linux, macOS, Windows and WSL2

A few of these work with some agents and not others. The [docs](#docs) say which.

## Quick start

```sh
# Linux, WSL2, macOS (Apple silicon)
curl -fsSL https://raw.githubusercontent.com/bjschnell/Valkyrie/main/install-release.sh | bash
```

```powershell
# Windows 10 1809+ x64, in PowerShell
irm https://raw.githubusercontent.com/bjschnell/Valkyrie/main/install.ps1 | iex
```

1. Run `valk`, press `n` for a shell, and start `claude`, `codex`, `pi` or
   `copilot`. Codex and Copilot need `valk setup codex` or `valk setup copilot`
   once first.
2. Start a few more. `Alt-n` takes you to whichever one needs you.
3. To add your phone, run `valk web` and scan the code. Your phone needs a way to
   reach your computer, and [Tailscale](docs/phone.md) is the easy one.

`valk tutor` starts an agent that teaches you the rest, one short lesson at a
time.

## FAQ

**Which agents does it work with?**
Claude Code, Codex, pi and GitHub Copilot CLI. Valkyrie knows when each of them is
working, asking or done. Anything else runs as a normal terminal tab.

**How is it different from tmux?**
tmux keeps terminals open, and so does Valkyrie. Valkyrie also knows what the agent
in each one is doing, so it can tell you who's waiting, let you answer from your
phone and give every agent your rules.

**Will it merge things without me?**
No. Accepting work, merging and shipping are yours. If an agent tries to merge or
push to main, Valkyrie stops it or asks you first.

**Does my code go anywhere?**
Only where your agents already send it. The small model that suggests rules is
Haiku on your own Claude login, and `valk decisions auto off` turns it off. Nothing
listens beyond your own machine until you turn that on.

**What does it cost?**
Nothing. Your agents use your own plans, and so do the small calls Valkyrie makes
to suggest rules and write summaries.

## Docs

[Install](docs/install.md) · [Using Valkyrie](docs/usage.md) ·
[Many agents](docs/working-with-many.md) · [pi and Copilot](docs/agents.md) ·
[Chat](docs/chat.md) · [Jobs and reports](docs/jobs.md) ·
[Your machines](docs/machines.md) · [Phone app](docs/phone.md) ·
[Project decisions](docs/decisions.md) · [Policies](docs/policies.md) ·
[Supervisor](docs/supervisor.md) · [Backlog](docs/backlog.md) ·
[Keys](docs/keys.md) · [Settings](docs/settings.md) · [All docs](docs/README.md)

## License

[AGPL-3.0](LICENSE). Use, change and share it freely. If you run a modified
version as a service for others, offer them its source.

<div align="center">
<br>
<sub>If you find it useful, a ⭐ helps other people find it too.</sub>
</div>
