<div align="center">

<img src="web/public/icons/icon-512.png" width="128" alt="Valkyrie logo: a horned, braided Viking helmet in violet neon">

# Valkyrie

**Many agents, one focus.**

Run Claude Code, Codex, pi and Copilot side by side. Valkyrie tells you which
one needs you, keeps them out of each other's way, and teaches all of them what
you taught one. In your terminal, on your phone, across your machines.

[![CI](https://github.com/bjschnell/Valkyrie/actions/workflows/ci.yml/badge.svg)](https://github.com/bjschnell/Valkyrie/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/bjschnell/Valkyrie?label=release&color=bd93f9)](https://github.com/bjschnell/Valkyrie/releases)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-ff79c6)](LICENSE)
[![Built with Rust](https://img.shields.io/badge/built%20with-Rust-dea584?logo=rust)](https://www.rust-lang.org)
![Platforms](https://img.shields.io/badge/runs%20on-Linux%20%C2%B7%20macOS%20%C2%B7%20Windows%20%C2%B7%20WSL2-50fa7b)

<img src="docs/images/demo.gif" alt="The Valkyrie home screen: an agent stops on a permission prompt and moves to the top of the queue, is answered and goes back to work, and another finishes" width="100%">

```sh
curl -fsSL https://raw.githubusercontent.com/bjschnell/Valkyrie/main/install-release.sh | bash
```

<sub>Free and open source. One binary, no sudo. Windows is in the [quick start](#quick-start).</sub>

</div>

## The problem

Five agents in five tabs: one sat on a permission prompt for twenty minutes,
two edited the same file, another needed "we use pnpm" for the third time
today, and a PR went red after its agent stopped. You end up babysitting.

## How it works

- **It hosts your terminals.** Each agent runs in a Valkyrie tab. A background
  daemon owns them, so closing the window or losing SSH stops nothing.
- **It reads each agent's state** from its hooks and its screen: working,
  asking, blocked or done. That drives the queue, the chime and the phone.
- **It talks to agents through hooks.** Your rules and warnings reach each agent
  when they matter. Your repo and your CLAUDE.md stay untouched.
- **You stay in charge.** Agents propose rules, jobs and backlog items; you
  accept them. No agent merges or pushes to main without your yes.

## What you get

**Never miss a waiting agent**
- **One queue of who needs you.** `Alt-n` jumps to the next one.
- **A chime and a push** when an agent asks, finishes or fails.
- **Watch.** Up to four agents side by side, each a tile you can type into.
- **Pick up where you left off.** Ended sessions resume; search finds any prompt or reply.

**Agents that don't collide**
- **One worktree per agent.** An agent started from the backlog gets its own checkout and branch.
- **Line-level warnings.** An agent hears before it edits lines another live agent changed.
- **You settle what they can't.** A conflict that won't untangle comes to you, both versions side by side.
- **Hand off mid-task.** Move work from Claude to Codex, with its context.

**Agents that get unstuck**
- **Ghost pair.** A cheap model takes one look at a stuck agent and suggests one thing.
- **Peer fixes.** A Claude agent that fails the way another just did is told the fix that worked.
- **A supervisor on your PRs.** Red CI or a conflict with main, and the fix is one tap away.
- **Finish the job.** Say how far you ship, and an agent that stops short of it is kept going.

**It learns your project**
- **Teach one, teach all.** Correct one agent and the rest learn the rule, once you approve it.
- **Picks up your habits.** What you keep telling agents becomes a proposed rule, so you can stop.
- **No re-exploring.** Agents map the repo into a wiki and search past sessions for what failed and what fixed it.
- **Context profiles.** Full steering, a lean start, or none, per folder.

**Know where everything stands**
- **Wrap-ups.** Each agent's row says what it got done and what your move is, checked against git and the PR.
- **Back from lunch?** One digest of every agent's work, your moves on top.
- **Review run.** Step through merge-ready PRs in the order they should merge.
- **A backlog that starts agents.** Jot a bug, tap to start an agent on it. Big features show as a tree.
- **See what changed.** A session's diff and docs open right beside it.
- **Is it helping?** `valk stats` shows, week by week, how often agents waited on you.

**More than coding**
- **Chat.** Ask an agent anything, from your phone too. When a chat turns into work, move it into a project.
- **Scheduled jobs.** Valkyrie's own cron for headless agent runs and commands, each ending in a report.

**Wherever you are**
- **A phone app.** Run `valk web`, scan one QR code, and answer prompts with a tap.
- **All your machines in one app**, over your tailnet. [Connect them](docs/machines.md).
- **A desktop app** in your tray that counts who needs you.
- **Eighteen themes**, five with digital rain, or bring your own.

<p align="center">
  <img src="docs/images/phone.png" alt="The phone app: the inbox with a prompt's answers as buttons and the supervisor's fix for a pull request that conflicts with main, and the chat view of a session" width="49%">
  <img src="docs/images/phone-work.png" alt="A finished agent's changes as a diff with Commit it, Run the tests and Explain buttons, and the backlog board with the items in progress" width="49%">
</p>

<img src="docs/images/themes.png" alt="The home screen in the tokyonight, matrix, cyberpunk and gruvbox themes" width="100%">

## Quick start

```sh
# Linux, WSL2, macOS (Apple silicon)
curl -fsSL https://raw.githubusercontent.com/bjschnell/Valkyrie/main/install-release.sh | bash
```

```powershell
# Windows 10 1809+ x64, in PowerShell
irm https://raw.githubusercontent.com/bjschnell/Valkyrie/main/install.ps1 | iex
```

1. Run `valk`, press `n` for a shell, and start `claude`, `codex`, `pi` or `copilot`.
2. Start a few more. `Alt-n` takes you to whichever one needs you.
3. Run `valk web` and scan the code to add your phone.

New to it? `valk tutor` starts an agent that teaches Valkyrie one hands-on
lesson at a time.

## FAQ

**Which agents does it work with?**
Claude Code, Codex, pi and GitHub Copilot CLI get full state tracking and their
prompts on your phone. Any other program runs as a regular terminal tab.

**How is it different from tmux?**
tmux shows you terminals; it doesn't know what's in them. Valkyrie reads each
agent's state, so it can rank who's waiting, put the prompt on your phone and
give every agent your project's rules.

**Does my code go anywhere?**
Only where your agents already send it. The small model that drafts rules is
Haiku on your own Claude login, with no tools, and one setting turns it off.
Nothing listens beyond localhost until you turn it on.

**What does it cost?**
Nothing; it's AGPL-3.0. Drafting rules and writing summaries makes small Haiku
calls on your own Claude login. `valk decisions auto off` stops the automatic ones.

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
<sub>If Valkyrie catches a prompt you would have missed, a ⭐ helps other people find it.</sub>
</div>
