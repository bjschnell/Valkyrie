# ADR-0001: alacritty_terminal as the VT engine

Status: accepted (M0), revisit after M0 latency/throughput numbers
Outcome: kept after those numbers (noted 2026-12-23, below)
Date: 2026-10-06
Revisit when: an agent needs terminal behaviour the crate drops and that can't be handled in front of it, or an upgrade of the crate breaks more than `valkyrie-term`

## Context
The daemon keeps a parsed screen model per session (DESIGN §4.1). Candidates: `alacritty_terminal` 0.26 (Apache-2.0), `vte` 0.15 + own grid, `vt100` 0.16 (MIT), `termwiz` 0.23.

## Decision
Use `alacritty_terminal`, wrapped behind our own `valkyrie-term` crate so no alacritty type leaks into the protocol or clients.

Reasons, from reading the 0.26 source:
- `Term::damage()` / `reset_damage()` give per-line damage bounds → row diffs for the wire come almost free.
- `Event::PtyWrite` answers terminal queries (DA, DSR/cursor position, colors). Agent TUIs (Ink-based Claude Code, Codex) send these; a grid that cannot answer them breaks real agents.
- `Event::Bell` and `Event::Title` are cheap attention signals for M1 state detection.
- Configurable scrollback, wide-char/spacer handling, full mode tracking (`TermMode`: app cursor, bracketed paste, mouse, focus) battle-tested by a production terminal.
- `vte` alone means writing the grid ourselves; `vt100` is simpler but less complete; `termwiz` drags in wezterm's larger surface.

## Consequences
- Apache-2.0 dependency; compatible with MIT/Apache dual licensing.
- API is not stable across minor versions; the wrapper crate contains the blast radius.
- Kitty keyboard protocol left disabled in M0 (agents fall back to legacy key encoding).

## Outcome (recorded 2026-12-23)
Kept. The status asked for another look after M0's numbers, and they left no reason to switch (DESIGN §13, 2026-10-06): VT parse and diff ran at about 210–250 MiB/s on recorded agent transcripts, and keystroke to screen update through the daemon was 29 µs at p99.

- The wrapper held: only `valkyrie-term` uses `alacritty_terminal`. It hasn't been tested by an upgrade, since the crate is still at 0.26.0.
- One gap had to be filled. The crate drops the Kitty graphics protocol, so `valkyrie-term::graphics` takes those commands out of the output before the parser sees it (DESIGN §8.4, 2026-10-07).
- The Kitty keyboard protocol is still off.
