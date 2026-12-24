# Chat

Not everything is work in a repository. **Chat** is a section of its own
(the second tab on the phone, `g c` in either app) for asking an agent
anything. A chat runs in a home folder, `~/assistant` unless you change it,
with the short start (the lean profile), on Claude Code pinned to Sonnet.

- **New chat** (`n`, or the rail's + while you're in Chat) opens the usual
  composer with its place set to Chat. What you type is the first message.
  The model chip (tab in the TUI) picks another model for this chat only.
- The list has the live chats and the past ones, newest first, under their
  day. A reply you haven't opened is bold. `/` searches what was said in them.
- A chat whose agent sits idle for 15 minutes is ended, so a month of chats
  doesn't keep a month of agents running. Its row stays, still bold if you
  hadn't read its last reply. In the web app, opening an ended chat shows the
  conversation without starting anything, and a reply starts it again on its
  conversation, with what you typed. In the TUI, ↩ starts it again. A chat
  comes back only on the account it ran on: if the settings name another one
  now, its row says why it can't. Set the minutes, or 0 for never, with the
  other chat settings.
- A personal job's run is listed at the top under **Job runs** while it goes,
  and opens as a session. Its report takes its place once it files one. The web app
  lists every connected host's; the TUI lists this daemon's. A project job's run
  stays under the Inbox's Sessions, named for its job.
- Chats stay off the Inbox's Sessions. A chat whose turn ended is never
  something that needs you; a question or a permission prompt from one is, and
  shows in Needs you like any other. Opening it lands in Chat.
- When a chat replies and you're away from the keyboard with no web app on
  screen, your phone gets the reply. It never counts on the badge, and reading
  the chat clears it with the next push. A reply on another connected machine
  comes through too, once that machine runs a version that sends them.

## Chatting on another machine

If your assistant lives on another machine, add it under Settings →
Connections, then pick it as the **chat host**: Settings → Chat host in the web
app, or `,` on the Chat page in the TUI. It's one choice for this machine's web
app, on every device, and its TUI. New chats then start over there, in that
machine's chat folder, on its model and account. While it can't be reached, a
new chat waits and keeps what you typed; it never starts here instead.

In the web app the list and the search hold every connected machine's chats,
each tagged with its machine, and a reply goes to the machine the chat is on.
The TUI lists this machine's chats, and `n` opens the chat host's own Chat over
`valk --remote`. Moving a chat to a project works on the machine it runs on.

The folder, the agent, the model, the account, and the idle minutes are under Settings → Chat in
the web app, and `,` on the Chat page in the TUI. Only you can change them,
not an agent. By default a chat uses the agent's own login. To use another
account, name an env file that only you can read (`chmod 600`). If that file
can't be read, or anyone else can read it, the chat doesn't start. It never
falls back to your login quietly.

## Moving a chat to a project

When a chat turns into work on a repo, **Move to a project** (the button on a
chat in the web app, `m` on a running chat in the TUI) starts a session in the
repo on what the chat settled. Pick the repo, read the summary, change it if
you like (`e` opens it in your editor in the TUI), and choose whether the whole
chat goes along as a file (on by default; it's kept privately in Valkyrie's
state folder). The session runs on the repo's usual agent and steering, which
the chips (`a` and `s`) change. One **Start in <repo>** and it runs.

The summary is written by the chat's own agent and model, on the account the
chat started on, with no tools. A chat on a private account never has its words
sent anywhere else. When that agent can't write one, the move takes the chat's
last reply instead and says why. The chat keeps running. Each end links to the
other: the new session says "from chat '…'" and opens on a "Moved from chat"
card, and the chat and its row say "Moved to <repo> · session N". Only you can
move a chat, not an agent.

`valk handoff 3 --to claude --cwd ~/repos/app` does the same from a shell, and
`--cwd` starts any handoff in another folder.
