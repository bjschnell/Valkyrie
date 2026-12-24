# ADR-0002: Own PTYs in the daemon, no tmux

Status: accepted for M0 spike; confirm or reverse at end of M0
Outcome: confirmed at the end of M0 (noted 2026-12-23, below)
Date: 2026-10-06
Revisit when: sessions need to outlive a crash of the daemon, which owning the PTYs can't give

## Context
AoE and others are tmux-backed. DESIGN §3 lists owned PTY + VT state as differentiator 5 (latency, reliable state detection, phone rendering).

## Decision
The daemon spawns agents with `portable-pty` 0.9 and owns the master fd. Clients never touch the PTY; they receive screen state and send input bytes over the daemon protocol. Sessions outlive clients (dtach/abduco model, with a parsed screen instead of raw replay).

## Exit criteria for M0
Keep this decision if: Claude Code and Codex render and are drivable through `valk attach`; detach/reattach restores the screen; keystroke→echo p99 through the daemon < 16 ms locally (measured by `valk bench latency`).

## Consequences
- We own resize, query responses, mode mirroring, and reattach repaint (tmux did these for free).
- No dependency on the user's tmux config; one screen model serves TUI, web, and heuristics.

## Outcome (recorded 2026-12-23)
Confirmed. M0 met the exit criteria on 2026-10-06 (DESIGN §13): Claude Code and Codex rendered and took keys through `valk attach`, reattaching restored the full screen, and keystroke to screen update was 29 µs at p99 against the 16 ms budget (n=2000, `cat`; the client's own terminal render not included).

What owning the PTYs turned out to cost:
- **Restarting the daemon killed every session.** `valk upgrade` now re-execs it in place and keeps them ([ADR-0006](0006-upgrade-handoff.md)). Windows has no such handoff, so an upgrade there resumes agent conversations and reopens shells, and other running commands are lost ([ADR-0008](0008-native-windows.md)).
- **A crash or reboot still ends the processes.** The daemon starts the sessions again afterwards, agents in their own conversations (DESIGN §8.3).
- **Scrollback, mouse, clipboard, tabs and split panes had to be built** (DESIGN §8), where tmux has them already.
