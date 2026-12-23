# ADR-0026: One client drives many daemons, over the tailnet

Status: accepted (2026-12-18), backlog #455, a piece of #449; §1-2 built in #485, §3's proxy in #486, §5 in #456, amended by #532 and #541 (the TUI reads over the watch link)

Builds on ADR-0009 (add a device), ADR-0010 (the dev token), ADR-0020 (the
desktop app) and ADR-0023 (the daemon owns the web server).

## Context

Valkyrie is about to run on an always-on box as well as on the machines the
user codes on (#449, decision #101). The user wants one web app, on the phone
and the desktop, that shows and drives all of them. Today each machine's web
app is its own origin with its own pairing, and the only cross-machine path is
SSH (`valk --remote`, `valk remote web`, the desktop app's host switcher,
#179). SSH means a key with a full shell on the other machine, and a browser on
a phone can't use it.

The user settled the following on 2026-12-16:

- One client drives many daemons. Daemons never drive each other.
- Auth borrows Tailscale identity: a tailnet listener checks the caller with
  WhoIs. No SSH keys with full shell.
- A version mismatch is a message in a connections screen, not a hard failure.

The daemon listens only on its own socket. The network belongs to the web
server, the daemon's child (ADR-0023). It binds to localhost unless the user
sets `web_listen`, and a phone usually reaches it through `tailscale serve`.

One fact shapes most of this ADR. **WhoIs names a machine and its owner, not a
person.** Every process the user runs on their laptop, agents included, shows
up to WhoIs as "the user's laptop". Locally the daemon tells a human from an
agent by the process tree (vouching, ADR-0009). Across the network it can't. So
the tailnet check can decide who reaches a host at all, but on its own it
can't make a caller the user.

## Decision

### 1. What listens where

- **The daemon still listens on nothing but its socket.** The new listener
  belongs to the web server child (`valk web --managed`), for the same reason
  as ADR-0023: a bug in network code can't take the PTYs down.
- **A host listener, off by default.** The web server page (TUI and web app)
  gets a switch: "Let my other machines connect" (`host_listen = true` in
  `settings.toml`, port `host_port`, default 7879). When it's on, the web
  server binds the port on this machine's **tailnet addresses only**: the
  100.x IPv4 and fd7a: IPv6 that `tailscale ip` reports. It never binds
  0.0.0.0, a LAN address or localhost. It is a second listener beside
  `web_listen`, which doesn't change.
- If Tailscale is missing or logged out, nothing binds and the page says why.
  The keeper checks again when the tailnet address appears or changes, the way
  it already handles "port taken".
- It speaks plain HTTP and WebSocket. The tailnet's WireGuard tunnel already
  encrypts and authenticates the hop, so the host needs no certificate and no
  `tailscale serve`.
- We use the `tailscale` CLI as `tailscale.rs` already does (`status`, `ip`,
  `whois --json`). We don't embed tsnet, which would make every daemon a
  tailnet node of its own, with its own login and key to manage.
- A `--dev` daemon never opens a host listener. Its `dev-token` is public
  (ADR-0010).

### 2. Who gets in: two checks

**The gate (Tailscale).** On every accepted connection, the host listener runs
`tailscale whois --json <peer ip:port>` (cached per peer for a minute) and
lets the connection go on only if all of these hold:

- the caller's node is owned by the same Tailscale login as this machine
  (`UserProfile.LoginName` matches this node's owner, from `status --json`);
- the caller's node has no tags. Tagged nodes have no user identity;
- the caller's node isn't shared in from another tailnet.

Anything else is refused before HTTP, and the refusal is logged with the node
name. The user's tailnet ACLs still apply underneath. This replaces SSH: no key
on disk opens a shell, and only the user's own machines can see that the
listener exists.

**The user (a device token, as today).** Passing the gate isn't enough to act
as the user. The host listener serves the same `/ws` bridge and `/api/pair`
as `web_listen` (and, for a far session's changes and uploads, `/api/review`
and `/api/upload`, #494), and `/ws` wants a device token of *this* host as before. A
client gets one through ADR-0009's add-a-device flow, which already has the
human step built in: on the far host (its web app, TUI `p`, or `valk web
pair`), Add a device shows a short code. The user types it into the
connections screen at home. The device is recorded under the caller's WhoIs
node name ("phone via box"), and `valk web devices` lists and revokes it as
usual.

The browser keeps that token, in localStorage beside its home token, keyed by
host. It is never written on the home machine's disk, so an agent on the home
machine can't read it, the same way it can't read a phone's token today. An
agent there can pass the gate, but without a token it gets only `/api/pair`,
which takes nothing unless a code is open (ADR-0009).

**What a connected client may do.** On the far host the bridge is still the
daemon's own child, pinned by start time (ADR-0023 §3), so a device that comes
in over the host listener *is the user*, exactly as a paired phone is. The
same `allowed()` filter applies: no `Upgrade`, `Hook`, `TakeItem`, `ReadDoc`,
`WriteDoc` and so on. Merge, ship, accept, and adding, changing or running
jobs (#479) stay the user's. They pass only because a device token stands for
a human-made pairing, never because of WhoIs alone. The `Origin` check doesn't
apply on the host listener, because the browser's page isn't this host's (see
§3). The gate and the token replace it there.

### 3. How the web app fans out from one origin

- **The home server proxies, and the browser holds the keys.** The page comes
  from one origin: the home web server, the one the phone already pairs with.
  For each connected host, the browser opens a second WebSocket to the home
  server, at `/hosts/{name}/ws`. The home server checks the home device token
  and the same origin as `/ws` does today. Then it opens `ws://<host's tailnet
  address>:<host_port>/ws` and pipes frames both ways, passing along the far
  host's token from the browser's subprotocol header without reading or
  storing it.
- The home server connects only to a node that `tailscale status` lists as
  owned by the same login. A typed address or name that isn't one of the user's
  own tailnet nodes is refused, so the proxy can't be pointed at anything else
  on the network.
- As built (#486): the browser offers the subprotocols `valk.v1`,
  `bearer.<home token>` and `host.<far token>`; the far handshake gets
  `valk.v1, bearer.<far token>`. `hosts` holds machine names, each with an
  optional `:port` (default 7879): `hosts = ["box", "laptop:7900"]`. The
  pipe closes with 4401 (home token refused), 4404 (not in `hosts`), 4403
  (not one of the user's own untagged, unshared nodes), 4502 (unreachable)
  or 4411 (the far host refused its token); any other far close code passes
  through.
- Pairing goes the same way (#490): `POST /hosts/{name}/api/pair` takes the
  home token as `Authorization: Bearer`, makes the same checks, and posts the
  body (`{"code", "name"}`, as `/api/pair`) to the far host's `/api/pair`. The
  far host's answer, `{"token"}` or its refusal, comes back untouched and is
  never stored or logged at home. A refusal before the far host is asked is
  401 (home token), 403 (cross-origin, or not one of the user's own nodes),
  404 (not in `hosts`) or 502 (unreachable).
- A far session's changes and uploads go the same way (#494):
  `GET /hosts/{name}/api/review/{id}` and `POST /hosts/{name}/api/upload?name=`
  take the home token as `Authorization: Bearer` and the far one in
  `X-Valk-Host-Token`, make the pairing route's checks, and pass the far token
  on as the far host's bearer, never stored or logged at home. The host
  listener serves `/api/review/{id}` and `/api/upload` for a full device's
  token only (no watch link, no development token). The far daemon reads the
  diff, and the file lands in the far host's pastes folder, where its agent
  can read the path. The far host's answer, a refusal included, comes back as
  it came. The TUI opens no far session (§4), so it has nothing to change here.
- The rest of a far session's web features ride its own `/ws` (#507): Watch
  (`board`, `follow_board`), its backlog card, close-out, Add to the backlog
  (the item lands in the far host's backlog), the supervisor's step offers and
  Allow all. Each request goes to the session's host, and that host's daemon
  decides whether to allow it. Each daemon still holds its own four sessions on
  Watch. The web app holds four in all across hosts, a screen budget. Past four,
  for example when each host's TUI has filled its own board, Watch shows the
  first four by when they went on and lists the rest under them.
- **Why not have the browser connect to each host directly?** The phone would
  need HTTPS on every host (an `https` page can't open `ws://`), an origin
  allowlist on every host, and a route to every host. Going through the home
  server keeps one certificate and one origin. And #456 needs a server-side
  connection anyway (§5).
- **This isn't a daemon driving a daemon.** The home daemon never sees these
  frames. The pipe lives in the home web server, which acts for the browser,
  and every act on the far host comes from the browser with the far host's
  token. Daemons don't talk to each other.
- **The store holds one connection per host.** `web/src/store.ts` goes from
  one `Conn` to a map: `home` plus one per connected host. Sessions are keyed
  by `(host, id)`, because ids collide across daemons, and each one is drawn
  with a host tag. A request about a session goes to that session's host.
  Merged lists (sessions, inbox, and later cross-host search, per #457's note)
  are tagged by host. Per-host screens (backlog, docs, decisions, settings,
  jobs) get a host picker that defaults to home.
- As built (#492, #508): one pick serves Backlog, Memory (decisions, docs and
  the wiki), Jobs and the daemon's own settings (web server, updates). It lives in the
  browser's memory, so a reload lands on home. The browser's own settings
  and Connections stay home's. A thing on another host carries it in
  its address, as sessions do: `#/backlog/3@box`, `#/memory/docs/<key>@box`,
  `#/job/<name>@box`, `#/jobs/new@box`. Opening one picks that host, and an
  address without `@` is home's, so a home link never lands on another host's
  item with the same id. A picked host that drops shows "box isn't
  connected" with Show home, never home's data in its place. The Inbox and
  History's Reports don't follow the picker: they list every connected host's,
  each tagged (#503, #510). So does all of Needs you (#524, #542):
  decisions, launch offers, filed items, moves, proposed jobs and a low disk,
  each answered on its own host. A proposed job's dialog is `#/jobs/proposal/<id>@box`, and
  another host's merge opens the PR, since the review run is home's. Proposal
  toasts stay home's. The TUI has no picker: its Jobs
  lists every host's (#532, §5), and it changes another host only through
  `valk --remote`.
- As built (#530): Chat doesn't follow the picker either. It lists every
  connected host's chats, each tagged (`#/chat/12@box`, an ended one
  `#/chat/p/<key>@box`), and searches them all. New chats start on the **chat
  host**, `chat_host` in home's `settings.toml` beside `hosts`, the user's to
  set, home by default. One that isn't connected refuses the chat rather than
  start it at home, which may be another account. Taking the host off `hosts`
  resets it. In the TUI, `n` with a far chat host runs `valk --remote NAME
  --chat`.
- **The connections screen** shows each host's name (its tailnet node name),
  daemon version, reachability (connected, connecting, unreachable,
  unpaired, outdated), and when it was last seen. It also has Add (type a
  code) and Remove (forget the token). The list of host names, which holds no
  secrets, lives in the home daemon's `settings.toml` (`hosts`), so the TUI
  and the web app read the same list.
- **A version mismatch is a row, not a failure.** Each host's `Conn` already
  compares `PROTOCOL` in `Hello` and has an `outdated` state. Per host, that
  state now marks the row ("box runs protocol 71, this app speaks 73:
  upgrade one of them") and leaves that host out of the merged lists. Home and
  the other hosts carry on. `Hello` gains `version: Option<String>` (the
  daemon's release), with `#[serde(default)]`. That needs no PROTOCOL bump
  (#96).

### 4. The TUI (#93)

The TUI gets the same connections screen: the `hosts` list with name,
version, reachability and last seen, plus pairing and removing. Opening a host
from it hands over to the existing `valk --remote HOST` over SSH for now.
Driving many daemons from inside one TUI, and where a TUI would keep a far
host's token without leaving it readable to agents, are left open (see Not
now).

As built (#488; amended by #532, see §5): the TUI holds no far token of its own
and no token that can act. It lists other hosts' jobs, and what needs you there
(#541), over home's read-only watch links. Settings › Connections lists
`hosts` (add with `n`, remove with `x` twice, both for the user only) and asks
each host listener's `GET /api/hello`, which needs no token and answers
`{"version", "protocol"}` to anything past the gate. A row is reachable,
outdated (the protocol differs), unreachable (with why), or reachable with an
older release for a host from before the route. Last seen is the TUI's own
clock, and "pushes through home" comes from the names in the home server's
`watch.json` (§5). The probe runs in the TUI process, not the web server. It
only connects out, to addresses `tailscale status` lists as the user's own.
Enter starts `valk --remote NAME` in a session of its own and attaches.
Pairing stays the web app's, and the page says where.

### 5. What #456 (push and inbox from every daemon) builds on

Push needs a connection that stays up while no browser is open, so it can't
use the browser's tokens. #456 adds a **watch link**: at pairing time, next to
the browser's device token, the far host issues a second token scoped `watch`.
The home web server keeps that one on disk, 0600, in its state folder. Over
the host listener, a `watch` token gets only the read-only notice stream:
sessions, needs-you and reports, the same pushes the home server already turns
into Web Push. Any request that changes anything is refused. The home server
then pushes with its own VAPID key and subscriptions, tagged by host.

An agent on the home machine can read that file and see the far host's
notices. It can't act on anything. The far host's own agents can already read
all of that locally. #456 owns the scope, the token's storage and the relay.
This ADR fixes only the shape: watch tokens are read-only, issued by the far
host at pairing, and held by the home server.

As built (#456):

- **Issuing.** A device in `devices.json` has a `scope`, either `full` (the
  default, and every device made before #456) or `watch`. A watch link's token
  passes no device check, so it can't open a page, pair, subscribe to pushes or
  make another link. It is taken only by the host listener's `/ws`. There,
  `POST /api/pair` with `"watch": true` also answers `{"watch"}`, and the home
  proxy always asks for one. `POST /api/watch` with a full device's token
  (`Authorization: Bearer`) makes a link for a host paired before #456. Both
  are named `watch for <caller's node>`, and asking again replaces the older
  link.
- **Scope.** A watch link's `/ws` passes only `hello`, `watch_queue`,
  `watch_notices` with `shows: false`, and `presence`. Anything else, `visible`
  included, gets an `err`.
- **Home.** The home server strips `watch` from the far answer and keeps it in
  `watch.json` (0600), by host. `POST /hosts/{name}/api/watch {"token": <far
  token>}` serves the connections row's "Turn on pushes". `GET /api/watching`
  lists the hosts it pushes from. A link the far host refuses (4401) is
  forgotten, and so is one whose host leaves `hosts`.
- **Relay** (`crates/valkyrie-web/src/relay.rs`). It runs `notify`'s rules per
  host. A note's title ends `· on <host>`, its tags end `@<host>`, and a tap
  opens `#/s/{id}@<host>`, a report's page `#/report/{id}@<host>` (#503), or
  the Inbox for a notice. Away means away from both machines: no keypress at
  home or on that host. The badge counts every host's queue. Since #524 home and
  the relay take pushes through one function (`Watch::take`), so decisions,
  launch offers and proposed jobs push from a followed host too, and those, its
  moves and its filed items count on the badge. Since #542 so does its low disk,
  which pushes from `Disk`; the daemon's toast for it is marked (`Notice`'s
  `disk`) so it isn't pushed as well. The watch link's scope didn't
  change: `watch_queue` always carried them. Since #530 `queue` also carries
  chats' unread replies, pushed by the away rule and never counted; a tap opens
  the chat by its history key, which still works once the chat has ended.

- **The TUI follows them too** (#532, `crates/valkyrie-web/src/farwatch.rs`).
  §4 left open how a TUI reads a far host. It uses the watch link home already
  holds: `watch_queue` always carried every job, beside the queue, decisions,
  items and reports the relay reads. The scope didn't change, and there is no
  new token, route or message. So `watch.json` now has two readers on the home
  machine: its web server, and `valk` when it runs the TUI. This exposes
  nothing new: any process of the user's could already read the file. The
  TUI's side only reads it. The token goes into the handshake and is never
  logged, printed or handed to the screen's code, and only the relay forgets a
  refused one.
- The TUI follows every host in `hosts` for as long as it runs (#541; under #532
  only while Jobs was open), reading the list again every 30 s. Jobs (`J`) lists
  their jobs with home's. Opening one shows its details and last run. A run
  history isn't on the link, and adding it would widen the scope. A host with no
  link, a refused one, another protocol or no answer is a row that says so.
  Running or changing a far job is `valk --remote`'s, as in §4: the watch link
  would refuse it. Nothing is followed under `--remote`.
- The Inbox's Needs you (#541) reads the same follower: each host's waiting
  sessions, moves, failed runs, decisions, proposed jobs, launch offers, filed
  items and low disk, by kind after home's, counted with them and tagged with the
  host. The link already carried all of it. ↩ opens the host over `valk --remote`;
  no key answers from here. A host whose link is down lists nothing, and the line
  that says nothing needs you names it. Toasts and sounds stay home's.

## Consequences

- No new network surface unless the user turns it on, and then only on the
  tailnet, only for the user's own untagged machines.
- No SSH key or shell is needed to drive another machine from the phone. The
  existing SSH paths (`valk --remote`, the desktop app's host switcher, #179)
  stay as they are.
- Each far host is paired once, by code, from a browser. A new phone pairs
  home and then each host. That's one more step per host. In return, WhoIs
  never gets to stand in for the user.
- The home server becomes a single point of failure for the far hosts' web
  access. If home is down, the far hosts are still reachable at their own
  `web_listen` and through pairing, as today.
- No PROTOCOL bump. `Hello.version` is additive, and session ids stay as they
  are on the wire, because the host tag is added on the client.

## Not now

- Taking WhoIs alone as the user (rejected above).
- Tailscale identity headers from `tailscale serve` as a trust source. They
  name a person, but anything on the box that reaches the local port can
  forge them.
- A daemon-to-daemon link, cross-host session handoff, or a host acting for
  another host.
- Driving several daemons from one TUI. It reads them (§5); it doesn't act on
  them.
- Taking a tailnet-less network (LAN, reverse proxy) as a host gate.
