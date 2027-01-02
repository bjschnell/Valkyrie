# ADR-0023: The daemon owns the web server

Status: accepted (2026-11-29)

Supersedes the service parts of ADR-0020 §4 (the desktop app's `valk setup web
--local`) and the hand-run server in ADR-0010's consequences.

## Context

The web server (`valk web`) could run in three ways: by hand in a terminal, as
a user service from `valk setup web` (systemd, launchd, Task Scheduler), or
started by the daemon (`autoweb`, backlog #316). Each had its own way to
restart, its own logs and its own upgrade story. Restarting or fixing the web
app meant chasing a systemctl unit, and gotcha #12 ("restart valk-web after
upgrading, not the daemon") and #318 (a stale `valk web` after a handoff) came
out of having more than one owner.

The daemon also couldn't tell its web bridge from anything else. It counted
any process whose command line read `valk web` as the bridge for the user's
paired devices. A detached process can write that command line itself (#322).

## Decision

1. **One owner.** Only the daemon starts, restarts and stops the web server.
   It runs as the daemon's own child process (`valk web --managed`), not in the
   daemon's process, so a bug or a leak in the web server can't take the PTYs
   down. The user controls it from the app only: the web server page (#321) in
   the TUI and the web app sets on/off, the listen address and port, and the
   phone URL (`web_server`, `web_listen`, `web_url` in `settings.toml`).
2. **`valk web` is the front door.** It starts the daemon if need be, waits
   for the server, and says where it runs, what phones open, whether
   `tailscale serve` still needs running, and shows a pairing code when the
   user runs it from their own terminal. `valk web up` does the same quietly
   and prints the address; the desktop app and `valk remote web` use it.
   `valk web --listen ADDR` without a subcommand is refused.
3. **The bridge is the daemon's child, pinned by start time.** The keeper
   names the child it started, or adopted after a handoff, by pid and process
   start time (`valkyrie_daemon::web::server`). Only a peer with that pid and
   that start time counts as the bridge. A command line proves nothing, and a
   pid reused by another process has another start time. That closes #322's
   spoof. The bridge speaks for the paired devices whoever started the
   daemon, so an agent's shell above it doesn't count (#327). On a `--dev`
   daemon it does: anyone can use `dev-token` there (ADR-0010), so a verify
   run's bridge still counts as the agent that started it.
4. **Handoff.** An upgrade re-execs the daemon in place, so the child is still
   its child. The new image adopts it from `<state>/web/managed`, as since
   #318. The child itself follows the upgrade by re-execing as the daemon's new
   binary, which keeps its pid and start time. `--web ADDR` and `--dev` go
   along in the handoff, so the server stays there, or none is started (#653,
   #715). Windows has no handoff: an upgrade restarts the daemon with the same
   flags, the old server exits once its daemon goes away, and the new daemon
   starts its own.
5. **Migration.** The first time the daemon on this machine's socket finds a
   `valk-web` service whose `--socket` is its own, it stops the service (only
   its `valk web`: the unit has `KillMode=process` and the launchd agent
   `AbandonProcessGroup`, and on Windows the task is deleted rather than
   ended, since ending it ends its job), deletes the file, and copies the
   service's `--listen` and `--url` into `web_listen` and `web_url` when those
   aren't set. A service it can't remove is stood aside for, as before, and the
   web server page shows it. A service for another socket (a test's, a verify
   run's) is never touched. `valk setup web` stays only as a stub: it prints
   that it's retired and runs `valk web` (`--local`, as an older desktop app
   sends it, runs `valk web up`), and `--remove` takes a service away by hand.
6. **Development daemons.** `valk daemon --dev --web ADDR` keeps a server of
   its own on `ADDR`, on whatever `settings.toml` says, so a verify run gets
   a web app beside the user's without reading or changing the user's
   settings. A `--dev` daemon without `--web`, or any daemon on a socket of
   its own, keeps none.

## Consequences

- One place to look: the daemon's log says when it started, moved, stopped or
  adopted the server; the server's own log is `<state>/web/server.log`.
- Gotcha #12 and #318 are moot: there's no service to restart, and the server
  follows the daemon through an upgrade.
- A `valk web` left running by hand from before this change still holds its
  port. The page shows "port taken" until it's stopped, and its devices aren't
  treated as the user's meanwhile.
- `tailscale serve` is no longer run for the user. `valk web` prints the one
  command when the tailnet name is the phone URL and nothing forwards to it
  yet.
- A daemon started by an old unit's `valk web` keeps running after the unit is
  removed. On Linux it may stay in the removed unit's cgroup until it next
  restarts.
- An older `valk` on another machine, or beside the desktop app, is still
  asked `valk setup web --local` when it doesn't know `valk web up` (clap's
  exit code 2).
