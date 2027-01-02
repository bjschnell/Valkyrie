# The phone app

`valk web` serves Valkyrie as an app for your phone or any browser. Instead of a
terminal squeezed onto a small screen, you get an app made for keeping up with
agents:

- Home shows who needs you, with a prompt's answers as buttons. One tap
  answers it, and **Allow all** clears a run of plain yes prompts.
- Each agent's work reads as a chat, built from its transcript, with the live
  terminal a tab away.
- When an agent finishes, **Review changes** shows its diff, and one tap asks it
  to commit, run the tests or explain.
- Start Claude Code, Codex or a shell in any folder, dictate messages, and send
  files and screenshots to an agent.
- Push notifications tell you when an agent needs you or stops on a failure
  while you're away: three minutes with no key or click in Valkyrie, on the
  terminal or the app. A finished turn doesn't buzz; it's on the board. A chat's reply does. What you
  dealt with at the desk is cleared from the phone with the next push, and the
  away summary sums up what every agent did meanwhile.
- **History** is one timeline of what every agent and the supervisor did, by
  day, with counts of what finished, got stuck or shipped; Resume picks an
  ended session up where it left off.
- **Memory** (the pin, or `d`) lists what Valkyrie keeps for agents: decisions,
  skills, policies and your habits. Read one in full with where it came from,
  then edit, pin, retire or restore it.
- Search every session's history (the field on top of History) for something
  you or an agent said, and resume the session it was in.

<p align="center">
  <img src="images/phone.png" alt="The phone app: Home with a prompt's answers as buttons, and the chat view of a session" width="640">
</p>

```sh
valk web    # where the web app runs, how phones reach it, and a pairing QR code
```

The daemon runs the web app for you, on localhost (127.0.0.1:8790) unless you
move it, and keeps it running; the daemon itself never listens on a network.
The *Web server* page in Settings (in `valk` or the web app) turns it off,
changes its address and port, and sets the address phones open. How your
devices reach it is up to you: Tailscale, a reverse proxy or a tunnel. With
Tailscale, `valk web` tells you the one `tailscale serve` command to run if it
isn't forwarded yet; otherwise set the phone URL to the address your devices
open. Until there's one, `valk web` shows no QR code, since a phone can't open
127.0.0.1: it says so, and gives a link and a short code for a browser on this
machine. The app installs and sends notifications only over HTTPS.

If a phone's push service (Apple's, Google's or Mozilla's) keeps refusing its
notifications, Settings says so: under **Notifications** in the web app, and on
the *Web server* page in `valk`, whose row reads "pushes refused". Each device has
its count, the last one's time and the reason the service gave. It goes a week
after the last refusal.

If this machine can't reach the push service at all, as when a laptop has just
woken without a network, it tries again three times over about two and a half
minutes, unless you've dealt with it by then. After that the notification is
dropped, which only the log says. It does the same when the push service is too
busy or broken for a moment (it answers 429 or 5xx), waiting longer if the service
asks it to; one it still won't take counts as refused.

Scan the QR code it prints. The code works once, for ten minutes; the device
stays paired until you revoke it.

To add another device, such as the app installed on your Home Screen (on iPhone
it can't open the QR link) or a laptop, open **Settings → Add a device** (under **More** in the bottom bar on a phone, at the foot of the rail on a desktop)
in an app that's already paired, or press `p` in `valk`. Type the short code it shows into the
new device's pairing screen.

```sh
valk web pair             # print another QR code and short code
valk web open             # open it in this computer's browser, paired
valk web devices          # list paired devices
valk web revoke <name>    # unpair one
```

On a computer, the session's terminal takes your keyboard: click it and every
key goes to the program, the session is sized to the window, and the wheel
scrolls back through its history. Ctrl+C is the program's, so copy and paste are
Ctrl+Shift+C and Ctrl+Shift+V (Cmd+C and Cmd+V on a Mac). Click anywhere else,
or press Ctrl+Shift+Enter, to get the keyboard back.
A program that uses the mouse (vim, htop, lazygit) gets your clicks, drags and
wheel there too; hold Shift to select text instead.
A doc the session mentions ("doc 16", "docs 14 and 15", `valk doc read 16`, or
its path in your docs folder), or a markdown or text file in its repository, is
underlined in its chat and its
terminal; click it to read it beside the session (Shift-click while a program
has the mouse).

Pictures and HTML mockups an agent shows with `valk show` are in the same place, above its
docs ([more](usage.md#pictures-and-mockups-an-agent-shows-you)). In one, Previous and Next
(or the left and right arrow keys) go through the rest, and Full screen gives it the window.

A phone's bottom bar has Home, Flow, Backlog, Chat and **More**, which opens a menu
with Jobs, Memory, History and Settings. A desktop has them all on the rail.

On a wide screen the session list stays beside a session opened from Home. Opened
from anywhere else (Flow, Watch, a backlog item), the session has the full width, and
Back, or `q`, returns you there. A reload forgets where that was: Back then goes Home.

A session that waits on you says what it was about at its top: its item, what it got done,
what it asks you, and what your answer frees up. **Skip** goes on to the next one without
answering. Reply, and it says Answered, with a button for the next one.

A clear ask has its answers as buttons there, and pressing one opens the next agent that
needs you, with what you answered shown at its top for a moment:

- **A prompt with options** (a permission, a plan, a question with choices): each option.
  The ones you write in stay by the message box.
- **A mockup**: **View mockups** opens it. Once its pictures have loaded, **Approve and go
  on** is there. Approving it on its item's card goes on too.
- **A plan, item or intent** it asks you to accept: the button on its card, by the message box.
- **A merge**: **Open review run** starts the review run at that pull request. Nothing
  merges from the session.

A question in the agent's own words has only the message box, and a reply you type never
moves you on. Neither does an answer that didn't arrive: you stay, and it says why, such as a
message half written in the agent's input box.

The line under a session's title leads to its place: **See in Flow** shows its item among
what's under way, and "part of", in the list the line opens, its feature in Features. Back
there names the session, and `q` or a tap on it returns to it.

The Alt keys from the terminal app move between sessions: `Alt-j` and `Alt-k` step through
them, `Alt-1` to `Alt-9` jump to one, `Alt-n` goes through everyone who needs you, `Alt-p`
to the one you were last on and `Alt-h` home. They work while you type in a
terminal too. `Alt-n` shows each agent once, then a page that says who you skipped and
who is still working.

Beside the list, Home opens the agent that has waited longest by itself. Answer it with a
button and the next one opens; type a reply and you stay with it. It never moves you while
you're typing, or away from a session you opened yourself.

With nothing picked on Home, the pane beside it asks "What's next?": a box
to start work, the top three backlog items ready to start, and a line on what the
supervisor watches. New session, the list's top row, opens it, and so do `n` and
Esc. The box only takes the keyboard when you ask (`n`, `/` or a click), and Esc
hands it back with your text kept. One line and Enter starts an agent on it in
its own worktree, in the repo the line names or the one you used last, on the
agent and model that repo last ran; the chips under the box change either.
Ctrl+Enter (Cmd+Enter) files the line to the backlog instead. `#` finds an item by
number or title: a ready one starts, one with a session opens it, a blocked one
shows greyed out. Several lines (Shift+Enter, or a paste) open Start agents. On a
phone the box sits over the tab bar while nothing needs you; otherwise the +
starts a session.

Start agents (also in the command palette) starts several at once, a session
each in its own worktree. Every line shows the repo and agent it will start on,
to change before anything runs; a line like `web#7` is that backlog item, and
ticking one under Ready in the backlog (on a phone, Pick from the backlog) adds
it with its repo fixed. Dictating, a pause or saying "next" starts another line.
Ctrl+Enter (Cmd+Enter) starts them all; a line that couldn't start stays, with
why. `j` and `k` move through the lines, `d` drops one, and Esc closes it with the
lines back in the composer.

Ctrl+K (Cmd+K on a Mac) opens the command palette: type to jump to any session,
page, doc or backlog item, or to run an action: start a session, add a backlog
item, accept what an agent proposed, switch the theme. While a terminal has the
keyboard, Ctrl+K is the program's (it deletes to the end of the line), so press
Ctrl+Shift+K there; it works everywhere.
