# Keys and the mouse

A few keys get you started: `↩` on the home screen opens a session, `^]`
or `Alt-h` takes you home, and `Alt-n` goes through each session that needs you.
Rest the mouse on a tab for a peek at its agent's state, summary and screen.
In a session, `^\` is actions, for what the Alt keys don't do: split, rename,
decisions.

`?` shows the keys for the screen and row you're on, and the foot of every screen
says so. `j` / `k` scroll the list when it's taller than the terminal, a click on a
line presses its key, `esc` or `q` closes it, and any other key does what it says.
Press `?` again for every key there is. In a session or while you're typing, where
`?` is a letter, `^\` opens it instead.

## All default keys, remapping, and the mouse

| Where | Key | Does |
|---|---|---|
| Home | `↩` | open the selected session |
| | `n` | a blank shell, attached: a new tab in the daemon's default folder |
| | `/` | type a task in the composer, Home's top row (`+ New session`): `↩` starts the agent on it in a worktree of its own and attaches, `^f` files it to the backlog, `alt-↩` adds a line (with several, `↩` opens Start agents: a row per line, `tab` · `shift-tab` change the row's repository · agent, `d` drops it, `↩` starts them all), `tab` · `shift-tab` change the repository · agent, `^t` steps the steering its folder's new sessions get (full, lean, none), `Esc` keeps the draft |
| | `#` | find a backlog item by number or title: `↩` starts a ready one, opens the session of one already running |
| | `s` | on the composer: start the top ready item |
| | `x` · `r` | close (twice; once when the row reads `all clear · close?`) · rename |
| | `a` · `B` | on a row that reads `2 left: …`: continue with the next ready piece · return its item to the backlog |
| | `↩` on `merge PR #N` | the review run: the ready PRs one at a time in merge order, `m` merge · `c` comment · `→` skip · `o` browser · `p` the proof for each "Done when" line (`j` / `k` pick a run or picture, `↩` opens it, or draws a picture here over SSH) · `esc` leave ([review run](working-with-many.md#merging-the-ready-prs-in-one-pass)) |
| | `f` · `F` | watch the selected session, or stop · Watch: up to four sessions side by side, live, the same as the web app's Watch tab ([Watch](working-with-many.md#watch-several-sessions-side-by-side)) |
| | `<` · `>` | move the selected session up · down: its tab moves too, and the web app lists it there ([order](working-with-many.md#the-order-of-your-sessions)) |
| | `w` · `h` | away summary · past sessions, `↩` resumes one |
| | `s` | elsewhere, the supervisor: what waits on you and what it did ([supervisor](supervisor.md)) |
| | `O` | the orchestrator: one agent that oversees all your sessions, started if none runs ([orchestrator](supervisor.md#the-orchestrator)) |
| | `u` | reports: what each unattended run left when it ended, read ones too; `↩` reads one, `s` opens its session while it's there, and a scheduled job's report runs its job again (`r`) or opens it (`o`). Unread ones are also listed under Reports on Home ([reports](jobs.md#reports-from-unattended-runs)) |
| | `W` | the selected session's repository wiki: read pages, `s` maps the repository, `S` rewrites stale pages ([wiki](wiki.md)) |
| | `.` | keys |
| Watch | `j` / `k` · `↩` | the next / previous tile · attach it (`Alt-h` comes back to Watch) |
| | `/` · `1`–`9` | write a line to the tile (`↩` sends it, `Esc` drops it) · answer the tile that asks |
| | `f` · `Esc` | stop watching it · back to Home |
| Home and pages | `,` · `?` | settings (on Chat, the chat settings) · the keys for where you are; `?` again for every key, with the tutor at its foot (`t`): an agent that teaches Valkyrie, one lesson at a time |
| Pages | `a` · `d` · `e` | accept · reject (or drop) · edit, wherever there's one to answer or change; `d` hides Home's `install` row |
| | `x` · `z` · `/` | delete, then `x` again to confirm · undo the last answer (Memory) or delete (Docs) · search the list (`↩` keeps it, `Esc` clears it) |
| | `[` / `]` | the section's tabs, on the row under the section names: Home's (Sessions · Watch), the Backlog's (Board · Features · Pull requests), Memory's; in History, the window (`h` / `l` there pick all, work, chats or jobs). Lists stay up to date on their own, so there's no reload key. |
| | `K` | in Backlog, Features and Flow, on a piece of a feature: keep it for yourself, or hand it back to the feature orchestrator ([Backlog](backlog.md)) |
| | `I` · `a` · `D` | in Backlog and Features, on an item: write or edit its intent in your editor · accept an agent's draft, or its change to the agreed intent, once the item itself is accepted · throw the draft away (press it twice) ([Backlog](backlog.md#what-an-item-is-for)) |
| | `H` | in Backlog, on an open item: refine it, an agent says it back to you first; or go to the one that is ([Backlog](backlog.md#what-an-item-is-for)). `alt-↩` on a new item adds and refines it. `PgUp` · `PgDn` read on through a draft with pieces |
| | `v` · `a` · `C` | in Backlog and Features, on an item whose mockup waits on you: open its pictures and links, or draw the pictures here over SSH (`j` / `k` the next and previous, `↩` full size) · approve what you saw, once the item and its draft intent are accepted · say what should change ([Backlog](backlog.md#steps-with-proof)) |
| | `a` · `C` · `D` | in Backlog and Features, on a shipped item that asks "Is this what you meant?": yes · no, and what's different · dismiss ([Backlog](backlog.md#is-it-what-you-meant)) |
| | `V` | in Backlog, Features and Flow, on a feature with open pieces: have a second agent review its pull requests, or stop it ([it uses more quota](supervisor.md#a-review-before-you-merge-a-piece)) |
| | `t` · `T` | on the Backlog's Board: the next filter (All · Ready · Running · Review); in Flow: tiles or rows · in Flow: the feature the row is in, in Features, as a click on its name does ([Backlog](backlog.md)) |
| | `<` / `>` · `P` | in Backlog: move the item up / down in its lane, ahead of its priority · put it back in priority order ([Backlog](backlog.md#the-order-of-a-lane)) |
| Anywhere | `Alt-1`–`Alt-9` · `Alt-h` | jump to a tab · home |
| | `Alt-j` / `Alt-k` · `Alt-p` | next / previous tab · the tab you were last on |
| | `Alt-n` | the next session that needs you: a prompt, a question, or a finished turn that left you something, in the order of Needs you. Each comes up once; press it again to skip one. After the last, a page says who you skipped and who is still working, and `Alt-n` there goes through the skipped ones again (`↩` or `Esc`: home). With nobody to go to, you stay where you are |
| | `Alt-/` | find a session: every session in one list, in tab order; type to narrow it (name, repo, folder, what it's doing), `↑`/`↓` or `Alt-j`/`Alt-k` move, `↩` attaches, `Esc` goes back. When the tab strip can't show every tab, its `‹3` / `3›` marks say how many it left off, with a `●` when one of them waits on you; a click on a mark opens this too |
| | `Alt-t` · `Alt-w` · `Alt-o` | new shell tab · close tab · next pane |
| | `Alt-z` | zoom: the pane you're in fills the screen, `Alt-z` again shows the split; `Alt-o` while zoomed shows the next pane full-size |
| | `Alt-a` | add a bug or idea into the backlog (`↩` adds, `alt-↩` adds and refines, `Esc` cancels), then back where you were |
| | `Alt-m` | mini terminal: a small shell in a box over the screen, for a side command; `Alt-m` again puts it away, and it keeps running until you `exit` it |
| Attached, or typing | `^\` | the keys for where you are; in a session, those are the actions (below) |
| | `^]` | back home |
| Actions | `s` / `v` · `p` · `z` | split below / beside · the pane's menu · zoom |
| | `/` | find a session, as `Alt-/` |
| | `a` | when its agent asks you to accept something (a line over the status bar): read it, then `a` accepts and `d` says not yet |
| | `r` · `,` | rename the tab · settings |
| | `m` | minimal tabs: one row each; at the side, a rail of icons that opens under the mouse |
| | `d` | decisions to review, over the session (`a`/`d` accept/reject) |
| | `D` | the pictures and mockups its agent showed (`↩` opens one on your desktop, or draws it here over SSH, and `↩` again enlarges it: [more](usage.md#pictures-and-mockups-an-agent-shows-you)), the docs this session wrote, and the markdown and text files its branch changed (read-only), in a column beside its panes: `↩` reads one, `esc` goes back, then closes it, `D` again closes it. A click on a doc the session mentions (`doc 8`, `doc #8`, `docs 14 and 15`, `valk doc read 8`, or its path in the docs folder), or on a `.md`, `.markdown` or `.txt` path in its repository that git doesn't ignore, reads it there too |
| | `I` | when the session is on a backlog item: edit the item's intent |
| | `X` | when the session is on an open backlog item: ship the item, pressed twice; the first asks, with what it leaves behind, such as a pull request not seen merged. The session stays, and closing it takes the item's worktree away if it's clean and merged |
| | `f` · `F` | when its item is a piece of a feature: that feature, in Features · when its item is under way: the item, in Flow. `esc` comes back to the session |
| | `C` | its changes since the last commit, untracked files included, in the same column (it takes the place of the docs): `↩` reads a file's hunks, `esc` goes back, then closes it, `C` again closes it. It's read again as the agent works |

**Remapping.** Press `.` on the home screen (or in the settings panel), then `↩`
and the new key. `⌫` clears a key, `r` puts back its default, and `R` twice puts
back every default. A key can be Alt and almost any key, or Ctrl and a letter,
apart from the ones programs need (Ctrl-C, Ctrl-D, Ctrl-Z, …). `^]` always goes
home, so a remap can't lock you out. Changes are kept in `settings.toml` as
`keys.<action> = "<key>"`.

**On a Mac,** the Alt keys are Option, once your terminal sends Option as Meta.
Until it does, Option types `˙` and friends, and the bar says where to change it.
Setting only the left Option key keeps the right one for `é`, `€` and the like.

| Terminal | Setting |
|---|---|
| Terminal.app | Settings → Profiles → Keyboard → Use Option as Meta key |
| iTerm2 | Settings → Profiles → Keys → Left Option key: Esc+ |
| Ghostty | `macos-option-as-alt = left` |
| kitty | `macos_option_as_alt left` |
| WezTerm | `send_composed_key_when_left_alt_is_pressed = false` |

**The mouse.** Rest the pointer on a tab to peek at it. Click a tab, drag it to reorder, right-click it for a menu, right-click a pane to split
it, and drag a divider to resize. `? keys` at the foot of a screen, each
line of the list it opens, and `◇ N to review` click like the keys. Click a link in a
session to open it in your browser (Ctrl+click over a program that takes the mouse,
such as vim). Over SSH, the link is copied to your clipboard instead.
