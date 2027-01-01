# Installing Valkyrie

There are two ways in:

- **From a release** (no source on the machine): `install-release.sh` downloads the
  prebuilt `valk`, a single static binary, to `~/.local/bin`. See
  [Prebuilt binary](#prebuilt-binary-no-checkout).
- **From a checkout**: `./install.sh` builds `valk` from this checkout and installs it
  to `~/.cargo/bin`. It installs Rust with rustup first if you don't have it (it asks), and needs
  [Node](https://nodejs.org) 22.12 or later, with npm, to build the web app.
  Rerun it to update: if a daemon is running, the script hands it to the new binary
  with `valk upgrade`, and every session keeps running. If the `valk` on your PATH
  is already this checkout's `target/release/valk` (a symlink, say), the script
  rebuilds that in place instead, so there's only one `valk` for the daemon and the
  agents' hooks to run.

Windows x64 runs natively using ConPTY and a local named pipe. The PowerShell
installer needs no administrator access. WSL2 is also available, using the separate
`install-wsl.ps1` installer.

## Linux

```sh
git clone https://github.com/bjschnell/Valkyrie.git ~/repos/valkyrie
cd ~/repos/valkyrie && ./install.sh
```

A C toolchain is needed for linking (`build-essential`, `base-devel`), and Node 22.12 or
later for the web app. A distribution's own `nodejs` can be older than that:
`node --version` tells.

## macOS

```sh
xcode-select --install            # the C toolchain, once
brew install node                 # 22.12 or later, for the web app (or from nodejs.org)
git clone https://github.com/bjschnell/Valkyrie.git ~/repos/valkyrie
cd ~/repos/valkyrie && ./install.sh
```

- **Terminal.** Ghostty, kitty, WezTerm and iTerm2 all work. Ghostty and kitty also show
  images (yazi previews). In Terminal.app or iTerm2, make sure Option isn't eating
  `Ctrl-\`. It shouldn't by default.
- **Pings** play through `afplay`.
- **Status:** the macOS build compiles and has been checked against the macOS SDK.
  Foreground-agent detection, `cd`-following and the upgrade handoff use macOS calls
  (`proc_pidinfo`, `KERN_PROCARGS2`, an unlinked handoff file). They haven't been run
  on a Mac yet, so check them on your first run. Start a shell tab, `cd` somewhere, and
  run `claude`. The tab should be named after the directory and show `claude ·`. Then
  run `valk upgrade` and confirm the sessions survive.

## Prebuilt binary (no checkout)

Each `v*` tag builds `valk` for Linux x86_64 and arm64 (static, musl: it runs on any
distro and any WSL, whatever its glibc), macOS arm64, and Windows x64, and attaches the builds, each
with a `.sha256`, to a GitHub release with `install-release.sh`. The binary carries the
web app too, so it is the only file you need.

Nothing is cloned:

```sh
curl -fsSL https://raw.githubusercontent.com/bjschnell/Valkyrie/main/install-release.sh | bash
```

It installs to `~/.local/bin` (set `VALK_BIN_DIR` for another directory, `VALK_VERSION`
for a tag other than the latest), checks the checksum, and hands a running daemon to
the new binary. To update, run `valk upgrade` ([Updating](#updating)). Ubuntu puts `~/.local/bin` on PATH at
login once it exists, so open a new shell after the first install.

Releases are cut by merging release-please's pull request; see
[Versions and releases](releasing.md).

## Windows (native)

Use Windows x64 with Windows 10 version 1809 or newer, or Windows 11, and Windows
Terminal. Install Claude Code or Codex on Windows and work in Windows directories.
Claude hooks use Git Bash, so install Git for Windows when using Claude Code.
Standard npm launchers for Claude, Codex and pi are supported. Other `.cmd` or `.bat`
programs should be started from a shell tab.

```powershell
irm https://raw.githubusercontent.com/bjschnell/Valkyrie/main/install.ps1 | iex
```

The installer downloads the Windows release, verifies its SHA-256 checksum, installs
it under `%LOCALAPPDATA%\Programs\Valkyrie`, and adds a native `valk` command to
your user PATH and a Windows Terminal profile. `VALK_VERSION` selects a release tag;
`VALK_BIN_DIR` selects another install directory. Reopen Windows Terminal to see the
profile. No Rust, WSL, or administrator access is needed.

To update, run `valk upgrade` or rerun the line. Each install uses a new version directory, so a running
binary can stay open while its replacement is downloaded. The `valk.cmd` launcher
runs that native executable. Older version directories are retained; remove them
once no TUI, web server, or daemon uses them. The daemon starts the web server
again on the new executable after an update.

Closing the TUI leaves sessions running in the background. Windows upgrades restart
the daemon: Claude and Codex conversations resume, and shell sessions reopen in their
last directories, but running commands stop. This differs from Unix's live upgrade
handoff. Logging out or rebooting also stops running programs.

A terminal opened with Run as administrator gets a daemon of its own, so its
sessions are elevated too. Its tabs are separate from your usual ones, and an
unelevated `valk` can't reach them. `valk upgrade` restarts only the daemon of the
terminal that runs it, so run it from an administrator terminal as well if one is open.
If every terminal you open is elevated (UAC off, or the built-in Administrator), you
keep the one daemon you already have.

State and transcripts live under `%LOCALAPPDATA%\Valkyrie`, and settings under
`%APPDATA%\Valkyrie`. Shell tabs use PowerShell 7 when it is on PATH, otherwise
Windows PowerShell; `SHELL` overrides the choice. Links open in your Windows browser,
and pings play through the Windows sound API.

From source, install Rust, the Visual Studio C++ build tools and Node 22.12 or later,
then run:

```powershell
cargo build --locked --release -p valkyrie
.\target\release\valk.exe
```

The named-pipe and ConPTY integration tests have run on Windows CI, including
input/output, exit codes, process termination, directory tracking, and npm launcher
arguments. Releases require the Windows and Linux CI checks to pass. Interactive
Windows Terminal input and Task Scheduler setup still need a manual check.

## Windows (WSL2)

Valkyrie runs inside the WSL Linux VM, and you use it from Windows Terminal. Your
agents (Claude Code, Codex) and the repos you work on live in WSL too. A Windows-side
`claude` isn't visible to Valkyrie.

**The installer** does all of it from PowerShell:

```powershell
irm https://raw.githubusercontent.com/bjschnell/Valkyrie/main/install-wsl.ps1 | iex
```

It:
1. installs WSL2 and Ubuntu if you have no distro (Windows asks for permission, and
   may want a restart; then run the same line again), and asks for a Linux username
   and password. Otherwise it uses your default distro; `VALK_WSL_DISTRO` picks
   another.
2. inside it, installs `curl` and `pulseaudio-utils` (for pings) if they're missing,
   and runs `install-release.sh`.
3. offers to install Claude Code inside WSL if it isn't there.
4. adds a **Valkyrie** profile to Windows Terminal, as a fragment, so your
   `settings.json` is untouched. It runs `wsl.exe -d Ubuntu --cd ~ --exec bash -lc valk`.
5. adds a `valk` command for PowerShell and cmd (`%LocalAppData%\Programs\Valkyrie`,
   on your user PATH) that runs the one inside WSL.
6. offers to keep WSL running with no window open (below).

Windows Terminal reads new profiles, and new terminals pick up PATH, only when they
start. If it was open while you installed, restart it to see the profile and `valk`.

To update, run `valk upgrade` inside WSL. Clone repos into the Linux filesystem (`~/repos`), not
`/mnt/c`: it's much faster, and file watching works. Behind a corporate proxy, set
`HTTPS_PROXY` inside WSL. Windows Terminal binds neither `Ctrl-\` nor `Ctrl-]` by
default. If either does nothing, look for a conflicting action under Settings → Actions.

**WSL shuts its VM down** a little while after the last WSL window closes, and that
stops the daemon. Sessions come back on the next `valk` (the restore list resumes
Claude and Codex conversations), but running work stops. The installer offers to
raise the idle timeout in `%UserProfile%\.wslconfig`:

```ini
[wsl2]
vmIdleTimeout=-1
```

It takes effect the next time WSL starts, or after `wsl --shutdown`.

**By hand**, the installer's steps are: `wsl --install -d Ubuntu` from an
administrator PowerShell and reboot; inside Ubuntu,
`sudo apt install -y curl pulseaudio-utils` and the
[prebuilt binary](#prebuilt-binary-no-checkout) line (or `./install.sh` from a
checkout in `~/repos`, which also needs `build-essential`); then a Windows Terminal
profile with the command line above and a font with the `⌂ ● ⠋` glyphs, such as
Cascadia Mono.

## Updating

`valk upgrade` updates everything at once: it downloads the latest release for your
platform, checks its checksum, puts it in place of the `valk` you ran, and hands the
running daemon to it. On Linux and macOS every session keeps running; on Windows they
restart as described above. On Linux and macOS everything else follows: an open TUI
restarts into the daemon's new `valk` on the same tab, the daemon's web server
restarts itself as that binary, and an open web app reloads (if you're typing in a field, once you leave
it). If a TUI or `valk web` stays on an older build, `valk upgrade` names it so you can
restart it. On Windows an open TUI reconnects, and only a newer protocol needs a restart. Run it from a shell tab inside Valkyrie or from any terminal.

- The home screen says so too, at the right of its header (`↑ v0.0.2 (abc1234)
  valk upgrade`). It asks GitHub at most once a day and keeps the answer in
  `update-check` in the state directory. Turn it off with **Updates** in the settings
  (`,`), `updates = false` in `settings.toml`, or `VALK_UPDATES=off`. A build from
  source never asks.
- `valk upgrade --check` only says whether a newer release is out.
- `valk upgrade --tag v0.0.2` installs that release instead of the latest.
- `valk upgrade --edge` moves this machine onto **edge**, a build of `main` that is
  replaced after every push that passes the tests ([Edge](releasing.md#edge-the-rolling-build-of-main)).
  From then on a plain `valk upgrade`, and the home screen's notice, follow edge;
  `valk upgrade --stable` goes back to versioned releases. To install edge on a new
  machine, set `VALK_VERSION=edge` for the install line.
- `valk upgrade --local` downloads nothing and hands the daemon to this binary.
- Releases are told apart by the commit they were built from, not only the tag.

A `valk` built from a checkout never downloads a release over itself: `git pull &&
./install.sh` rebuilds it and hands the daemon over. `valk upgrade` on such a build only
does the handoff. Downloads use `curl` and `tar`, which Linux, macOS and Windows 10
1803 or later already have.

### Automatic updates

**Automatically update** in the settings (**Auto-update** under `,` in the TUI,
Settings → Updates in the web app; `follow_main = on` in `settings.toml`) does the
upgrade for you, on any install. A stable install checks once an hour for a new
versioned release and downloads it. On edge or from a checkout, the daemon checks
every five minutes, and right after the supervisor sees a pull request merge,
whether main has moved. On edge it downloads the new edge build. From a checkout,
it fast-forwards the checkout to
`origin/main` and runs `cargo build --release` there. It only does that when the
checkout is on `main` with nothing uncommitted. It always builds into the checkout's
own `target/`, even if `CARGO_TARGET_DIR` is set. The build runs `node` and `npm`, so
they have to be on the daemon's PATH, not only your shell's (nvm and fnm add them to a
shell). Once the binary is ready, it waits
until no agent is mid-turn and hands the daemon over, so sessions keep running. An
agent that has gone quiet in a long tool call counts as mid-turn. The web server and
open TUIs follow the handoff as above. An update raises no notification; the settings
row says what it runs and what it's doing ("on v0.4.0", "building abc1234", "ready;
switching once 2 agents finish", "the checkout is on feat/x, not main"). Something it
can't get past by itself, such as a failed build, is toasted once. A failed build is logged to
`follow-main-build.log` in the state directory and isn't tried again until main moves.
It's off by default, and Linux and macOS only.

## Checking the install

`valk doctor` says what's wrong with this machine's install, with the command for each,
and exits 1 when something needs a look (`--json` prints it for a script). It never
starts a daemon; with none running it checks what it can. It looks for:

- a TUI, web server or daemon on an older build than the `valk` on disk. An update that
  waits for agents to finish is only mentioned, until it has waited a day.
- more than one `valk` on your PATH, or Claude Code, Codex or Copilot hooks that run
  another one.
- other `valk daemon` processes over an hour old, and sockets nothing answers.
- worktrees with no session or open item that nothing moved in for 14 days, and why the
  sweep keeps each.
- recordings over 5 GB, or `target/` folders over 50 GB together.
- a socket path too long for the system, and a web server that doesn't answer.

`valk doctor --fix` does what loses nothing: it sweeps finished worktrees now (by
[the sweep's rules](usage.md#one-worktree-per-agent), even with `worktree_sweep = off`),
points Claude Code's hooks at this `valk`, and deletes dead sockets, but not on a network
home, where one may be another machine's. It never stops a daemon or a session. Only you
can run it; an agent can run the plain check.

The daemon looks every hour too. What it finds is one quiet row, last in **Needs you** on
Home in the TUI and the web app, which never counts on the badge. `d` in the TUI, or
**Hide until there's more** in the web app, takes it away until something new turns up.
Each machine shows only its own. Stray daemons and dead sockets aren't looked for on
Windows.

## After installing

- `valk` opens the TUI. `valk new -a -- claude` starts an agent and attaches.
- `valk setup codex` once, if you use Codex: it adds Valkyrie's hooks, for accurate
  states. Claude Code needs nothing, because its hooks are added per session.
- `valk setup alias` adds `v` as a short name for `valk` (Linux, macOS, WSL), as a
  link beside it. It does nothing if anything else on your PATH is already called
  `v`; `--remove` takes it away. A shell alias or function named `v` still wins
  over it, since the shell checks those before PATH.
- To update, run `valk upgrade` ([Updating](#updating)).
- `,` opens the settings: the theme, whether sessions take the theme's colors or
  your terminal's, the tab style (`underline`, `folder` or `cards`), which side the
  tabs are on (`top`, `left`, `right`), how much each tab shows (`full`, or `minimal`:
  one row, its state icon and name, and at the side a rail of icons that opens under
  the mouse; `m` in actions switches it), the ping sound (`chime`, `pop`,
  `wood`, `beep`, 8-bit `coin`, `powerup`, `zap`, `1up`, or `none`), and whether to say when a newer release
  is out. They are kept in
  `~/.config/valkyrie/settings.toml` (`%APPDATA%\Valkyrie\settings.toml` on Windows),
  which you can also edit by hand. `VALK_THEME`,
  `VALK_SESSION_COLORS`, `VALK_TABS`, `VALK_TAB_SIDE`, `VALK_TAB_DETAIL`, `VALK_SOUND` and `VALK_UPDATES` override it
  for one run.

## Phone and web

The daemon runs the web app for you, on localhost (port 8790), and keeps it
running alongside your sessions, in a process of its own. `valk web open` opens
it paired in this computer's browser. The *Web server* page in Settings (in valk
or the web app) turns it off, moves it to another address or port, and sets the
address phones open; those are `web_server`, `web_listen` and `web_url` in
[settings](settings.md). How your phone reaches it is up to you. The app
installs and sends notifications only over HTTPS.

```sh
valk web         # where it runs, how phones reach it, and a QR code to pair one
valk web pair    # another QR code and short code
```

It follows `valk upgrade` on its own. An older `valk setup web` service is
stopped and removed by the daemon, which keeps its address; `valk setup web
--remove` does that by hand.

- **Tailscale.** If Tailscale runs on this machine, `tailscale serve --bg 8790`
  puts the app on your tailnet, so only your devices reach it, over HTTPS;
  `valk web` prints that command when nothing forwards to it yet. Turn on HTTPS
  certificates once in the Tailscale admin console (DNS → HTTPS Certificates);
  without them the page won't open. On Linux, `tailscale serve` needs
  `sudo tailscale set --operator=$USER` once.
- **Your own proxy or tunnel.** Forward HTTPS to `127.0.0.1:8790`, keep the `Host`
  header (or set `X-Forwarded-Host`), and set the public address as the phone URL
  (`web_url`) so the QR code points there. The server answers only to names it
  knows: an IP address, `localhost`, the phone URL and this machine's tailnet
  name. Reaching it by any other name (a LAN hostname, say) needs that name as
  the phone URL. Anyone who can
  reach that address can try to pair, so put it somewhere only you can reach.

Scan the QR code it prints. The code works once, for ten minutes; `valk web pair`
prints another. A paired device stays paired until you revoke it. To use the web
app on the computer running Valkyrie, run `valk web open`: it opens the app in
your browser, already paired. To add any other device, including the app
installed on an iPhone's Home Screen (which can't open the QR link), tap **Add a
device** in an app that's already paired, or press `p` in `valk`, and type the
short code it shows into the new device's pairing screen. `valk web pair` prints
one too. `valk web devices` lists paired devices, and `valk web revoke <name>`
unpairs one (and stops its notifications).

**More than one machine.** One web app can show and drive every machine you run
Valkyrie on: see [Connecting your machines](machines.md).

**Chat.** A Claude Code, Codex, pi or Copilot session opens on its Chat tab: the conversation from the
agent's own transcript, with each tool call as a card you can open for the command, diff
or output. The Terminal tab is the live screen. A `claude` typed at a shell prompt is
found too. A Codex typed at a prompt needs `valk setup codex` once.

**Start, review, dictate.** The `+` on Home starts Claude Code, Codex or a shell in a
folder, optionally with a first message. When an agent finishes, **Review changes** shows
its repo's diff, and one tap tells it to commit, run the tests, or explain. Every message
box has a mic for dictation. When several prompts wait for a plain yes, **Allow all**
answers them together, after showing you each one.

**Install it and get notifications.** On iPhone, open the link in Safari, tap Share →
Add to Home Screen, and open Valkyrie from the Home Screen. iOS only offers
notifications to an installed app. On Android, use Chrome's Install app. Then open
Settings in the app (under **More** in the bottom bar on a phone, at the foot of the rail on a desktop) and turn notifications on. You'll get one when an agent needs you,
finishes or stops while you're away: no typing at any session for 90 seconds, and the
app not open. Notifications need the HTTPS address, and the web server has to keep running to send
them.


## The desktop app

A native window around the web app, with a tray icon that counts the sessions
that need you and notifications for them. Each release carries installers, from
the first one after 0.4.0 on:

| System | File on the release page |
|---|---|
| Debian, Ubuntu | `Valkyrie_<version>_amd64.deb` |
| Any Linux (x86_64) | `Valkyrie_<version>_amd64.AppImage` |
| macOS (Apple silicon) | `Valkyrie_<version>_aarch64.dmg` |
| Windows (x64) | `Valkyrie_<version>_x64_en-US.msi` |

The installers aren't signed with a certificate yet. On macOS, open the app
once, then allow it under System Settings, Privacy & Security, Open Anyway. On
Windows, choose More info, then Run anyway.

You don't need `valk` installed first: the app carries the `valk` of its release
and, on a machine with none, puts it where the install scripts do
(`~/.local/bin/valk`, or `%LOCALAPPDATA%\Programs\Valkyrie\valk.exe`). It is
then yours: `valk upgrade` updates it, and the app never replaces a `valk` that
is already there, cargo's (`~/.cargo/bin`) included. Only the binary is placed:
to use `valk` in a terminal too, add that directory to your PATH, or run the
install script, which also sets up Windows Terminal.

On first launch the app finds the daemon's web server, starting the daemon if
need be, and asks to pair: press Pair. Closing the window keeps it in the tray;
Quit is in the tray's menu.

The app updates itself: at launch, and from Check for updates in the tray, it
asks before installing a newer app and restarting. That's the app only; `valk`
keeps its own updates (`valk upgrade`), and your sessions keep running. The
AppImage, the `.msi` and the macOS app update this way. The `.deb` doesn't:
install the new `.deb` over it.

Uninstalling the `.deb` or the `.msi` unpairs the app (`valk web revoke
"Desktop app"`), so the token left in its data stops working. macOS and the
AppImage have no uninstall step: there the old device goes when the app pairs
again, or remove it yourself with `valk web devices` and `valk web revoke`.

From source it needs Rust 1.90 or newer and, on Linux, the WebKitGTK 4.1 and
appindicator development packages (`webkit2gtk-4.1` and `libayatana-appindicator`
on Arch; `libwebkit2gtk-4.1-dev` and `libayatana-appindicator3-dev` on Debian and
Ubuntu):

```sh
cargo run --release -p valkyrie-desktop --features window
```
