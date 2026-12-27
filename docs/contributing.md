# Contributing

Issues and pull requests are welcome. To run the tests:

```sh
cargo test --workspace             # Rust tests; needs Node 22.12 or later
cd web && npm ci && npm test       # web tests
```

CI fails a pull request that takes a crate, or a folder of `web/src`, below its line coverage in
`scripts/coverage-floors.toml`. `scripts/coverage --check` tells you before you push
(it needs `rustup component add llvm-tools`), and `scripts/coverage --missing PATH`
lists the lines no test runs. When you add tests, raise the floor.

CI tests a pull request on Linux and Windows. macOS is tested once it's merged, and
again before a release, because its runners are slow and often a long wait. Put the
`macos` label on a pull request that changes Mac-specific code (`cfg(target_os =
"macos")`, launchd, `osascript`, the macOS side of the desktop app) or that you expect
to behave differently there, such as path, process or socket handling. The label runs CI
again with the macOS jobs, no push needed, once any run in progress is done, and `CI
Pass` then waits for the Rust tests on macOS; taking it off runs CI again without them.
Wait for the new run before merging: until it finishes, GitHub can still show the
previous run's `CI Pass`. Only people with triage access can add a label, so if you
don't have it, ask in the pull request.

To try the web app against a throwaway daemon, give it its own state and socket and
start it with `--dev --web ADDR`: it keeps a web server of its own on `ADDR`
([ADR-0023](adr/0023-the-daemon-owns-the-web-server.md)), which takes `dev-token`
at the pairing screen ([ADR-0010](adr/0010-dev-token.md)). Never use `--dev` for
the daemon you use.

```sh
S=$(mktemp -d); chmod 700 $S
export XDG_STATE_HOME=$S VALK_SOCKET=$S/d.sock
valk daemon --dev --web 127.0.0.1:8833 &
valk web up    # waits for it, then prints 127.0.0.1:8833
```

[DESIGN.md](../DESIGN.md) is the design and its history, and [docs/adr](adr)
holds the architecture decisions: why each was made at the time, open to being
reversed ([ADR-0027](adr/0027-decisions-are-past-reasoning.md)). Start a new one from
[the template](adr/template.md). Commits follow Conventional Commits, and versions
follow semver; [docs/releasing.md](releasing.md) says how both work and how a
release is cut.

## How it's built

Valkyrie is a Rust workspace:

| Crate | Role |
|---|---|
| `valkyrie` | the `valk` binary and CLI |
| `valkyrie-daemon` | PTY host, session manager, socket server, upgrade handoff |
| `valkyrie-term` | per-session screen model on `alacritty_terminal` |
| `valkyrie-agents` | agent adapters, state tracking, queue ranking (pure logic) |
| `valkyrie-proto` | wire protocol: messages, framing, async client |
| `valkyrie-context` | project decisions: store, project roots, the injected block |
| `valkyrie-tui` | the terminal client (ratatui) |
| `valkyrie-web` | serves the web app and bridges it to the daemon |

The web app (`web/`, React + Vite) is built and embedded by `valkyrie-web`'s `build.rs`:
after a change in `web/`, `cargo build` is enough. That needs Node 22.12 or later, and
runs `npm ci` when `web/node_modules` is missing or older than the lock file. Without
Node, set `VALK_SKIP_WEB=1`: everything but the web app builds and its tests pass, and
`valk web` serves a page that says the app is missing. `web/dist`, which `npm run build`
writes, isn't committed. A branch from before that changed conflicts in it once: merge
main, then `git rm -r web/dist`.

The web app's wire types, `web/src/proto.gen.ts`, are generated from
`valkyrie-proto`. After changing a message or a type in it, run
`UPDATE_PROTO_TS=1 cargo test -p valkyrie-proto proto_ts` and commit the file:
`cargo test` fails while it's stale, and the web typecheck then catches what the
change broke.

### When to bump `PROTOCOL`

Only for a breaking change. The daemon and every client talk whenever their
`PROTOCOL` matches, even when they're different builds, such as a remote machine one
release behind. So an addition leaves it alone:

- a new request, reply or push: an older daemon answers a request it doesn't know
  with "run `valk upgrade`", and an older client skips a push it doesn't know;
- a new field with `#[serde(default)]` (and `skip_serializing_if` where it's
  optional);
- a new value in an enum. An older client can't read a message that carries the
  new value, so for an enum the daemon sends often (in sessions or the queue), give it
  a `#[serde(other)]` variant, as `AgentState` and `AskKind` have, and handle it
  as "unknown".

Bump it for a removal or a rename (message, field or value), a field without a
default, or a field whose meaning changes. A change that can't be read either way
is better done as a new message beside the old one.

What only the web app and `valk web` speak (the Chat view's updates, the app's
own notices, what `valk web` adds to the hello) is generated the same way from
`valkyrie-web` into `web/src/web.gen.ts`: after changing one of those types, run
`UPDATE_WEB_TS=1 cargo test -p valkyrie-web web_ts` and commit the file.
