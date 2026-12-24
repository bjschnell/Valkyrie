<div align="center">

<img src="web/public/icons/icon-512.png" width="128" alt="Valkyrie logo: a horned, braided Viking helmet in violet neon">

# Valkyrie

**Many agents, one focus.**

An agent manager that learns how you work. Claude Code, Codex, pi and Copilot
run side by side, with one queue of who needs you, on every machine you own,
in your terminal and on your phone.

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

## What it does

**Run a crowd of agents**
- **One queue.** Every agent's state in one list. `Alt-n` jumps to whoever needs you.
- **Your agents.** Claude Code, Codex, pi and GitHub Copilot CLI, plus any shell.
- **Watch.** Up to four sessions side by side, each a tile you can type into.
- **Nothing dies.** Sessions outlive the terminal and a dropped SSH link; ended ones resume where they left off.

**Agents that don't collide**
- **Line-level warnings.** An agent hears before it edits lines another live agent changed.
- **You settle what they can't.** A conflict that won't untangle comes to you, both versions side by side.
- **Peer fixes.** A Claude agent that fails the way another just did is told the fix that worked.
- **Ghost pair.** A cheap model takes one look at a stuck agent and suggests one thing.
- **Hand off mid-task.** Move work from Claude to Codex, with its context.

**Learns your project**
- **Teach one, teach all.** Correct one agent and the rest learn the rule, once you approve it.
- **No re-exploring.** A repo wiki and searchable past sessions, so the next agent starts ahead.
- **Context profiles.** Full steering, a lean start, or none, per folder.

**Get interrupted less**
- **Wrap-ups.** Each agent's row says what got done and what your move is, checked against git and the PR.
- **Back from lunch?** One digest of every agent's work, your moves on top, each line a door.
- **Review run.** Step through merge-ready PRs in merge order, one key per merge.
- **A supervisor on your PRs.** Red CI or a conflict with main, and the fix is one tap away.
- **A backlog that starts agents.** Big features show as a tree, work in flight as a graph.
- **See what changed.** A session's diff and docs open right beside it.
- **Main stays yours.** No agent merges without your yes.

**An assistant, too**
- **Chat.** Ask an agent anything. Chats end when idle, resume when you reply, and move into a project when they turn into work.
- **Scheduled jobs.** Valkyrie's own cron for headless agent runs and commands, each ending in a report. Agents can propose jobs; you approve them.

**Every machine, every screen**
- **One Valkyrie over all your machines.** Every host's sessions, chats, jobs and reports in one app, over your tailnet. [Connect them](docs/machines.md).
- **A phone app.** Run `valk web`, scan one QR code, and answer prompts with a tap.
- **A desktop app** in your tray that counts who needs you.
- **Upgrades that keep sessions running** on Linux and macOS, automatic if you want.
- **Eighteen themes**, five with digital rain, or bring your own pack.

<p align="center">
  <img src="docs/images/phone.png" alt="The phone app: the inbox with a prompt's answers as buttons and the supervisor's fix for a pull request that conflicts with main, and the chat view of a session" width="49%">
  <img src="docs/images/phone-work.png" alt="A finished agent's changes as a diff with Commit it, Run the tests and Explain buttons, and the backlog board with the items in progress" width="49%">
</p>

<img src="docs/images/themes.png" alt="The home screen in the tokyonight, matrix, cyberpunk and gruvbox themes" width="100%">

## FAQ

**Does it change my repo or my CLAUDE.md?**
No. Rules live in Valkyrie's own store and reach agents through hooks. You can
export them to the repo if you want them in git.

**Does my code go anywhere?**
Only where your agents already send it. The small model that drafts rules is
Haiku on your own Claude login, with no tools, and one setting turns it off.
Nothing listens beyond localhost until you turn it on.

**How is it different from tmux?**
tmux shows you terminals; it doesn't know what's in them. Valkyrie hosts the
terminals itself and reads each agent's state, so it can rank who's waiting,
put the prompt on your phone and give every agent your project's rules.

**What does it cost?**
Nothing; it's AGPL-3.0. Drafting rules and writing summaries makes small Haiku
calls on your own Claude login. `valk decisions auto off` stops the automatic ones.

## Quick start

```sh
# Linux, WSL2, macOS (Apple silicon)
curl -fsSL https://raw.githubusercontent.com/bjschnell/Valkyrie/main/install-release.sh | bash
```

```powershell
# Windows 10 1809+ x64, in PowerShell
irm https://raw.githubusercontent.com/bjschnell/Valkyrie/main/install.ps1 | iex
```

Run `valk`, press `n` for a shell, and start `claude`, `codex`, `pi` or
`copilot`. Start a few more; `Alt-n` takes you to whichever needs you. Run
`valk web` and scan the code to add your phone. New to it? `valk tutor` starts
an agent that teaches Valkyrie one lesson at a time.

## Docs

[Install](docs/install.md) · [Using Valkyrie](docs/usage.md) ·
[Your machines](docs/machines.md) · [Phone app](docs/phone.md) ·
[Keys](docs/keys.md) · [Settings](docs/settings.md) ·
[Project decisions](docs/decisions.md) · [Supervisor](docs/supervisor.md) ·
[Backlog](docs/backlog.md) · [All docs](docs/README.md)

## License

[AGPL-3.0](LICENSE). Use, change and share it freely. If you run a modified
version as a service for others, offer them its source.

<div align="center">
<br>
<sub>If Valkyrie catches a prompt you would have missed, a ⭐ helps other people find it.</sub>
</div>
