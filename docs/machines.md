# Connecting your machines

Run Valkyrie on more than one machine (a laptop, a desktop, an always-on box)
and you can drive them all from one place. There are two ways:

- **One web app over every host.** One machine is *home*: the one your phone
  already pairs with. Add the others under Settings → Connections, and home's
  web app shows every machine's sessions, Needs you, reports, chats and jobs in
  one list, each tagged with its machine. It goes over Tailscale and needs no
  SSH key. This is the way to use from a phone.
- **Over SSH.** `valk --remote HOST` opens the TUI here on another machine's
  sessions, and `valk remote web HOST` opens that machine's own web app. It
  needs only SSH, no Tailscale, and you drive one machine at a time.

Use the web app route when you want everything in one place, or a phone to
reach every machine. Use SSH when the machines aren't on a tailnet, when you
want to act on another machine from the TUI (the TUI only reads other hosts,
see [In the TUI](#in-the-tui)), or for a quick look at one machine.

## One web app over every host

### What you need

- Tailscale on every machine, all logged in as the same Tailscale user. A
  tagged machine, or one shared in from someone else's tailnet, is refused.
- Valkyrie on each, speaking the same protocol. Releases can differ as long as
  the protocol matches; Connections says when it doesn't (see
  [Versions](#versions)).
- Home's web app working on your phone first ([Phone and web](install.md#phone-and-web)).

Home can't add itself: Connections lists the *other* machines on your tailnet.

### 1. Let the other machine connect

On each machine you want to reach from home (not on home itself, unless home
should be reachable from another machine too):

- Web app: Settings, under Web server → Other machines, **Let my other
  machines connect**.
- TUI: `,` → Web server → Other machines, `↩` to switch it.

That turns on a second listener beside the web app, on port 7879, bound only to
the machine's tailnet addresses: never localhost, your LAN, or `0.0.0.0`. The
row then says "On 100.x.y.z, fd7a:…, your own machines only", or why it isn't
listening (Tailscale missing or logged out, the port taken). It speaks plain
HTTP; Tailscale already encrypts the hop.

Every caller is checked with `tailscale whois` before anything else: it has to
be one of your own untagged machines. Passing that check only lets a caller
ask to pair. Everything else wants a device token, which only a pairing code
you typed gives out (step 3).

In `settings.toml` it's `host_listen = true`, and `host_port` changes the port.
A development daemon (`valk daemon --dev`) never opens it.

### 2. Add it at home

On home:

- Web app: Settings → **Connections** → Add a host.
- TUI: `,` → Connections, `n`, then the name.

The name is the machine's tailnet name (`box`, as `tailscale status` lists it),
with `:port` if it isn't 7879 (`laptop:7900`). Home keeps the list in its
`settings.toml` (`hosts = ["box", "laptop:7900"]`), so the TUI and every
browser paired with home see the same machines. It holds no secrets.

### 3. Pair this browser with it

Each browser or phone pairs with each machine once, with a code from that
machine:

1. On the other machine, get a code: `valk web pair` in its terminal, `p` in its
   TUI, or Add a device in its web app.
2. At home, in Settings → Connections, type the machine's name and the code
   under Add a host, then **Add**. For a machine already listed, open its row
   and tap **Pair with a code**: the name is filled in.

The row turns **connected**, with its version, and its sessions join the
list on Home. On the other machine, `valk web devices` lists the pairing named for
this browser and home's machine, and `valk web revoke` unpairs it there.

The token is kept in this browser only, never on home's disk, so an agent on
home can't use it. That's why each phone pairs with each machine itself. A
phone that hasn't shows "box: not paired on this device" in Jobs, Chat, Needs
you and Reports, which opens Connections with the name filled in.

Pairing also turns on **pushes**: home keeps a read-only link to the machine
and relays its notifications to your phone, tagged "· on box". A row paired
before pushes existed says "No pushes from it yet"; open it and tap **Turn on
pushes**. You're away, for pushes, when you haven't pressed a key on home or on
that machine.

### What you see across machines

In home's web app, these merge every connected machine's, each tagged with it:

- Home's sessions. Opening one drives it on its own machine: chat,
  terminal, Review changes, uploads, Watch.
- Needs you: questions and permission prompts, decisions, launch offers, filed
  items, moves, proposed jobs, low disk. Your answer goes back to the machine
  it came from.
- Reports, unread on Home and all of them under History → Reports.
- History's search.
- Chat: every machine's chats, and new ones start on the **chat host** you pick
  ([Chatting on another machine](chat.md#chatting-on-another-machine)).
- Jobs.
- Pushes to your phone, and the badge.

Per-host screens get a host picker that starts on home: Backlog, Memory
(decisions, docs, the wiki), Jobs, and this daemon's own settings (Web
server, Updates). A link to another machine's thing carries it in the address
(`#/backlog/3@box`), so a home link never opens another machine's item with
the same number.

What stays home's:

- New sessions: the + starts them on home. To start one on another machine,
  use its own web app or `valk --remote box new`.
- Connections, the chat host, this browser's own settings, and toasts.
- Each machine keeps its own agents, repositories, backlog, settings and
  login. Machines never drive each other: every request goes from your
  browser, through home's web server, to that machine with that machine's
  token.

If home is down, the other machines still answer at their own web app, as
before.

### In the TUI

The TUI's Settings › Connections lists the same machines with their version,
whether they answer, and whether home pushes from them. `n` adds one, `x` twice
removes it, and `↩` opens it over `valk --remote` (so that needs SSH, below).
Pairing a machine is the web app's: the TUI holds no token that can act.

Over home's read-only push links, the TUI also lists other machines' jobs
(`J`) and what needs you there, each tagged with the machine. It only reads
them: `↩` opens that machine over `valk --remote`, where you answer or run. A
machine without pushes turned on in the web app says so instead.

### Versions

Every machine has to speak the same protocol, not the same release. A machine
on another one shows as **outdated** in Connections ("box runs protocol 62,
this app speaks 63: upgrade one of them") and is left out of the merged lists;
home and the rest carry on. `valk upgrade` on either keeps every session.
Newer features show up from a machine once it runs a release that has them
(a chat reply's push, say).

### When it doesn't connect

- **unreachable**: home's web server can't reach the machine on the tailnet. Is
  it on, is the listener on (step 1), is the port right?
- **unpaired**: this browser has no token for it, or the machine refused it
  (revoked, or its pairings were reset). Pair again with a new code.
- **"tailscale doesn't list box on your tailnet"**: the name isn't one of your
  own machines in `tailscale status`; check the spelling.
- On the far machine, `daemon.log` in its state folder names every refused
  caller and why.

### Removing a machine

Open its row in Connections and tap **Remove** (TUI: `x` twice). Home takes it
off its list, for every browser and the TUI, and forgets its push link; this
browser forgets its token. On the machine
itself, `valk web revoke` takes the pairing away, and switching off Let my
other machines connect closes the port.

## Another machine over SSH

`valk --remote HOST` opens the TUI here on HOST's sessions. HOST is anything
`ssh` takes: `box`, `me@box`, an alias from `~/.ssh/config`. Each connection
runs `ssh HOST valk bridge`, which starts HOST's daemon if need be. Pings, the
clipboard, desktop notifications and links happen on the machine you sit at.
`ls`, `new`, `kill`, `rename`, `send` and `dump` work the same way
(`valk --remote box ls`). Anything that reads a repository or this machine's
settings doesn't: run it there with `ssh box valk …`.

- Both machines need the same release. If they differ, `valk --remote` says so;
  `valk upgrade` on each keeps every session.
- `ssh` may ask for a password before the TUI starts. After that the TUI reuses
  that connection, and if it drops, reconnecting needs a key or your SSH agent.
- `valk` is found on HOST's `PATH`, else in `~/.local/bin`.
- Editing a doc and adding a phone (`p`) need HOST's own TUI: `ssh -t box valk`.

The web app works the same way. `valk remote web HOST` makes sure HOST's daemon
runs its web app (`valk web up` there), forwards a local port to it, and opens it
in your browser, paired. Each host keeps its own port (`valk remote ls`), so a
browser stays paired with each. In the desktop app, the server icon at the foot
of the rail switches hosts or connects to a new one, each in a window of its
own. While a host's window is open, its agents count on the tray and notify
you like this computer's, with the host in the title. The desktop app can't ask
for a password, so it needs your SSH key or agent.
If something else already listens on a host's port, connecting stops and names
the port.
