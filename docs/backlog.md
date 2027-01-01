# Backlog

Write a bug or an idea down when it comes up, on your phone or in a terminal, and
start an agent on it later with one tap. In the TUI, `Alt-a` writes one down from
anywhere, a session included, and takes you back.

```sh
valk todo add -k bug -f shot.png "Tab rename eats the last letter"
valk todo                  # what's open, and where each one is
valk todo launch 1         # claude in a worktree on fix/1-tab-rename-…, with a brief
valk todo edit 1 -k chore  # reword it (-t, -b), change its kind or repository
valk todo add -k spike "Can we drop sqlite?"  # explore and write up; no code, follow-ups once you accept a direction
valk todo add -k debt "Split the big match in supervise"  # behaviour-preserving cleanup, on refactor/
valk todo add --parent 12 "The settings page"  # a piece of #12, with its own branch and pull request
valk todo ship 1           # done: the worktree goes if it's clean, the branch if merged
valk todo take 4 -b fix/x  # an agent says it's on #4 (and --pr URL once it's open)
valk todo take 4 --steal   # one session per item: hand #4 to your session anyway
valk todo take 4 -b fix/x --checkout ../repo-4  # a worktree the agent made: shipping takes it away too
valk todo adopt 12         # a claude session you started by hand becomes an item (or A at home)
valk todo add --take -k bug "Off-by-one in resize" --branch fix/resize  # an agent tracks a fix nobody planned
valk todo ship --merged    # fetch, then list the items whose branch is merged; --yes ships them
valk todo note -i 4 "left: X"   # a handoff, kept for the item's next launch
valk todo note -i 9 "seen: Y"   # an agent on other work: shown on #9, kept out of its brief
valk todo step tests -- cargo test  # run it, and keep how it ended as proof on the item
valk todo step mockup --skip "only a label changed"  # a step left out, and why
valk todo return 5         # back to the backlog: stops its sessions, keeps the branch and worktree
valk todo intent 5         # what it's for and when it's done; --set writes it, --accept takes an agent's draft
valk todo intent 5 --add "it exports CSV"   # change one line of it; --reword and --drop too
valk todo meant 5 no "it exports PDF only"   # shipped, but not what you meant: files a linked item
valk todo accept 5         # also: show, drop, reopen, rm
```

In the web app, Backlog is four swim lanes, Up next, In progress, In review and
Done (one at a time on a phone: swipe or tap the switch), each item a row with where it stands (`needs you`, `PR #41 open`,
`after #3`) and its pieces indented under it. Up next is in two parts, Ready and
Waiting on another. A waiting item names the one that starts its chain (`Start #3
first`, or `#3 is running` once it's under way), and that one says what comes after
it (`First of 3, before #4, #6`), whether the chain is a feature's or only made with
`--after`. The TUI's page has the same two parts. Starting a waiting item takes a
second tap, or the same key again; a ready one starts at once. Items move on their own as their
agent works, waits on you or finishes; one with a pull request open waits in In
review unless its agent needs you. What agents filed waits in a tray at the top:
tick them and Keep or Drop. Tap a row for its card, then Edit (a panel beside the
list on a desktop), or use `e` on the TUI's backlog page (`b`), or
`valk todo edit`. You can ship an item from its session too: `Ship #N` in the session's
⋯ menu, or `^\` then `X` twice in the TUI. It asks first, naming a pull request not seen
merged or pieces still open; it never merges one. The session stays, with an offer to
close it, and closing takes its worktree away if it's clean and merged. A bug's brief tells the agent to reproduce it first; a feature's, to plan
and ask before writing code. Agents can add items too, as proposals you accept
before anything can start them. An agent that fixes something along the way files
and takes it in one go (`--take`), so its card follows the work; `ship --merged`
lists it as agent-filed, and shipping it accepts it. An agent can note any item,
say a find that bears on it; only notes from its own launch, and yours, go into
that item's next brief, so the rest are labelled with where they came from.

### Steps, with proof

An item keeps the steps it went through: who did each, when, on which commit, and what
shows it. Any agent records one with `valk todo step <kind>` (or the MCP tool
`record_step`). They show on the item's card on the web, where a tap on one opens its
output, its images and every other record of it, in the TUI's detail and in
`valk todo show`. The kinds are `mockup`, `reproduce`,
`failing-test`, `build`, `tests`, `screenshots` and `other`.

- `-- <command>` has valk run the command and keep its exit code and last lines. This is
  the only way to a tick: `tests` and `build` have to exit 0, and `failing-test` has to
  fail. A command that was never found (exit 126 or 127) counts for nothing.
- `--image before=a.png`, `--text` and `--link` are proof too, but show as reported: valk
  didn't see them happen. So does output pasted by hand.
- `--skip "<why>"` says why a step doesn't apply, and `--couldnt "<what you tried>"` that
  it wasn't possible.
- `--proves "<line>"` names the "Done when" line it shows, as written; repeat it when one
  run shows several. Case and spacing don't matter, but a reworded line loses its proof.
  An accepted item with a "Done when" list tells its agent this in the brief. For a pull
  request, only a run on its last commit with nothing uncommitted counts as shown, so
  commit first, and run it again after pushing more. A second agent that reviews the pull
  request is told where each line stands.

**A bug** goes reproduce, failing test, fix, test passes. Its failing test also says how
the same command did later: `then passed, same command`, `then failed again`, or `not seen
passing yet`. Only the same command counts, so run the one test by name both times
(`valk todo step failing-test -- cargo test tabs`, then `valk todo step tests -- cargo test
tabs`). A pass on the same commit with nothing uncommitted either time doesn't count, since
no code changed. A compile error also counts as failing, and a name that matches no test
often passes, so look at the output.

- A bug a test can't cover says why: `valk todo step failing-test --skip "<why>"`.
- One that can't be reproduced ends with `valk todo step reproduce --couldnt "<what you
  tried>"`. It comes back to you in **Needs you** with what was tried, until another step is
  recorded, it's launched again or you close it.
- When an agent on a bug stops after changing something, it's asked for what's missing: each
  step once per item, and not when it ended on a question.

### When an agent asks you to accept something

An agent that needs an item, a draft intent or a plan accepted asks for it where it works,
with `valk todo ask N` or `valk doc ask N`. One that tries to start an item you haven't
accepted is refused, and that becomes the ask. You read the thing itself there and answer:

- **On the web and a phone** it's a card over the message box, with **Accept** and **Not
  yet**. It folds to a line while you write. Over a desktop's terminal it's in the corner.
- **In the TUI** it's a line over the status bar. `^\ a` opens it: `a` accepts, `d` says not
  yet. It never opens by itself.
- **In Needs you** it's one row, which opens the same card. Answer in either place, or on the
  item's own card, and it's gone from both.

You accept what was on screen. If the agent changed it since, nothing is accepted and you
get the new version. **Not yet** drops nothing: its agent hears it, with your note if you
write one, and the row stays away until the thing changes or the agent asks again. Accepting
doesn't start an item. Its agent hears your yes and goes on. Only you can answer: any
agent is refused, an orchestrator too. What an agent files in passing isn't an ask. It waits
in the tray as before. One session has at most five asks waiting.

**A new screen or layout** goes mockup, your yes, build, before and after screenshots. An
agent records a mockup with every picture in one go (`valk todo step mockup --image
desktop=a.png --image phone=b.png`, or `--link <url>`). It waits for you as one row in
Needs you, and only you can answer it: an agent is refused, an orchestrator too. Your answer
is for the mockup you were looking at. If a newer one came in meanwhile it's refused, and a
mockup recorded after your yes waits again. The agent hears your answer once it's at rest
with nothing written in its input box, or else with the next message you send it, or in the
brief of the item's next launch.

- **Answer it** where its row opens it. In the web app and on a phone the pictures and links
  are on the item, with **Approve mockup** and **Ask for changes** at its foot; Approve
  works once every picture has loaded. In the TUI `v` opens them, then `a` approves and `C`
  asks for changes. Over SSH, with no desktop, or with `valk --remote`, `v` draws the pictures
  in the terminal instead, if it takes Kitty graphics (Ghostty, Kitty): `j` / `k` go through
  them, `↩` shows one at full size, and `a` works once you've seen them all. Any other
  terminal says to answer in the web app or on your phone. A link can't open over SSH: it's on
  the item in full for you to open, and `a` doesn't wait for it.
- **One yes at a time.** `a` in the TUI takes the item, then its draft intent, then the
  mockup, and `?` names the next. One answer covers every mockup since your last.
- An agent on an item is told once, as it starts, that the screen needs a mockup. What
  counts is a new UI file (`.tsx`, `.jsx`, `.vue`, `.svelte`, `.css`, `.scss`, `.html`, or a
  Rust file that draws with ratatui), or 25 new elements over the item's edits. Tests,
  stories, docs and build output don't.
- For a small fix the agent says so in a line, `valk todo step mockup --skip "small fix:
  <what>"`, and you see nothing of it.
- An agent that stops without the mockup, or without the screenshots once you approved it, is
  asked for them once.
- It's a reminder, not a lock: the edit goes through, and an agent can go on without one.
  Only Claude is told as it starts. Codex, and files written from a shell, are caught at the
  stop, from what the branch changed.

What's expected and wasn't recorded reads `not reported`: tests for a feature, chore or
debt; for a bug, a failing test as well, and how it was reproduced until that test has
failed; screenshots once there's a mockup. The newest record of a kind is the one that
shows, except that a failing test stays shown once it passes. Every record is kept until
the item is deleted. On a mockup a tick is your yes. Anywhere else it means valk ran
that command and saw it end that way, so read the command too: an agent picks what to
run. Text that looks like a secret is taken out, but a picture is kept as it is.

### The order of a lane

A lane is sorted by priority, then the oldest first, and you can put an item where you
want it. On the web, drag it by the dots on its row, press `<` or `>` on the one `j` / `k`
picked, or use **Move up** and **Move down** on its open card; **Undo** in the toast takes
it back, and the move is saved once that toast goes or you leave the page. In the TUI,
`<` and `>` move the selected item.

- The item keeps its priority. It sits by the one you dropped it above, so a new `p0`
  still goes above it, unless you put it above a `p0` or at the very top.
- This is also the order `valk todo next` and the supervisor go by, so moving an item up
  can change what's offered or started next. Features and Flow follow the same order.
- Its card says **Placed by you**. **Back to priority order** there (`P` in the TUI)
  undoes it, and so does giving it another priority.
- Items stay in their lane, and ready ones above those waiting on another. Done is always
  newest first, and nothing moves while you search. Only you can move items, not an agent.

`/` searches the backlog, on the web board (the box in the filter row) and in the
TUI: every word has to be in an item's title, description, kind or repository. `#12`
is item 12 and nothing else, `api#12` the one in `api`, and `12` also finds text with
a 12 in it. The item a number names goes to the top of its part of the board; the
rest keep their order. On the web, the search looks inside the repository and kind
you picked, and offers what it found outside them when it finds nothing there.
`Enter` goes to what it found, `Esc` clears it.

Work that needs more than one pull request is filed as one feature item with a piece
for each, and agents are told to do the same, with a short "Done when:" list in each
piece. When an agent files an item without a parent while it's on another, `valk todo
add` prints the command that makes it a piece; it never decides that itself, and says
nothing for a bug, which is usually a separate find.

The Backlog (`g b`) is what to pick up, and **Flow** (`g w`), a section of its own on
the web and in the TUI, is how what's under way is going. The Backlog's tabs are Board
and Features, and in the TUI Pull requests too (`[` / `]`); there, `t` steps the Board
through All, Ready, Running and Review.

A feature of several items reads best on the Features tab. Each item hangs under the item it's a piece
of (`--parent`), or else the first one it comes after (`--after`), so a chain of
phases is one tree. The feature's own item is its heading, with a cell of progress
for each piece of it (or each item, in a chain made with `--after` alone): done, needs you, blocked, running, in review, or not started.
Each row says where its item stands, who's on it and whose pull request should
merge before its own, and the one to start next stands out. Finished items fold
into one row (`8 finished`) until you open it (`↩`, or a tap), unless there's
unfinished work under them; finished features fold the same way. On the web the
features are a list on the left and the open one is on the right (`h` and `l` move
between them, `j` and `k` inside one; a phone shows the open one, then the others),
and each has an address, `#/work/features/12` for the one item 12 is in. The TUI
lists every feature's tree on one page. An item's card, and the TUI's detail, show
the tree it's in.

Flow shows only what's under way, as a graph. Every branch is an
item going through four stages: Design, In progress, PR open, Done. The circle it's
at says whose move it is: a spinner while an agent's turn is running (and only
then), a clock while CI or a rate limit is waited on, `!` when it needs you, `×`
when it's blocked, a pause when it stopped partway (interrupted, gone quiet, not
committed or pushed, or its pull request closed unmerged; an item keeps this once
its session is closed, until another starts on it), a dot in a ring when it's
to review (its agent finished with no pull request, as a spike does, or nobody is on
it), a check when it's done. The words by it say more: `Running 12m, tests 41/50`,
`You: merge PR #523`. Backlog and Features say the same state in the same color; only
Flow reads an open pull request's checks, so there they say `PR #523 open`. Design and In progress are what the agent last said in a wrap-up; PR open and Done are
checked.

With many agents at once, switch Flow to **tiles** (Rows / Tiles on the web, `t` in both;
each remembers your last choice). Every running agent has a tile, in the same groups as
the rows:

- One that needs you, is blocked or stopped is large and in color, with its words, and
  comes first in its group; groups with one come before the rest.
- The others are small: the state's icon, the item's number and how far through the four
  stages it is. Hovering on the web, or selecting it in the TUI, says the rest.
- A finished item is green: an outline on the web, the whole tile in the TUI. An item on
  its own stays until you prompt its agent again or close the session; a feature keeps its
  three newest.
- An agent on no backlog item is under **No backlog item**, with its state and no stage.

An agent's tile follows it to the item it takes next. Chats and plain shells have none.

A session's dot says the same on Home, its tab, its own header, Watch and in `valk ls`:
yellow when Needs you or Flow has something of its for you, red when it's stuck, green
only once its item is finished, and a quiet ring when its turn ended with nothing for
you. A piece its feature's orchestrator will pick up shows as waiting, not as yours.

A feature's branches fan out from its **feature orchestrator**: an agent on the feature's own
item, which drives the agents on its pieces. It's off until you start one (Start on
the web, `↩` or `L` on its row in the TUI, or `valk todo launch N` on the feature),
and you can start it with the feature half done. Its brief lists every piece as it
is, with the session, branch or pull request on it. It starts pieces that are ready,
answers their agents' plans and questions (and brings you the ones only you can
decide), checks a green pull request against its piece's "Done when" list, and tells
you what to merge first. Merging, shipping and accepting stay yours. Items that aren't
part of a feature each get a line of their own.

To keep a piece for yourself, choose **Me** on its card in the web app (or beside it
when you start a feature orchestrator), or press `K` on it in the TUI's Backlog, Features or
Flow. The piece then says `yours`, and:

- No agent can launch it, type into it or drop it, except the agent already on it,
  which keeps working and answers to you. The feature's own agents can't take it
  either; an agent you start by hand can (`valk todo take N`).
- Valkyrie doesn't start it by itself, and what it asks reaches you at once.
- **Its pull request gets no [separate review](supervisor.md#a-review-before-you-merge-a-piece)**:
  that check is yours too.

Choose **Feature orchestrator**, or press `K` again, to hand it back; the feature
orchestrator is told.
Only you can change it. It guards against mistakes and isn't a sandbox: an agent can
still edit files in the piece's worktree.

It keeps going until the feature is done: Valkyrie wakes it when a piece stops, asks
something in its reply, goes red or green, ships, or is ready to start
([supervisor](supervisor.md#the-feature-orchestrator)). What a piece asks goes to it
first: the piece says `Waiting: the feature orchestrator` and stays out of Home. It
comes to you when the feature orchestrator hands it over, goes away, or leaves it for six
minutes. Permissions and dialogs are yours at once. Under the branches, the pieces nobody has
started say what they wait for: `Next`, `After #12`, `To accept`.

Once you approve a plan doc (a comment like "lgtm", "go" or "sounds good"), the
pieces its session then files under the plan's item (`--parent`) come in already
accepted, marked `accepted via plan (doc M)`. Only that session's pieces of that
item count, and only up to 8 per plan; side finds and anything past the cap are
proposals as usual. The plan's item is the one its session was on when it wrote
the plan, or, for a plan written before there was one, the item it's on when it
files, once you've accepted that item. Drop one as you would any other.

A session's detail shows what's left of its work: the item it's on and the
parent that item is a piece of, then each required item (its pieces, what it comes
after, and its parent's other pieces) and each related one (what the session
filed along the way), with where each stands and a tally of the required ones,
`2 left` or `all clear`. When the session's work is clean, its row offers to
close it ([close-out](usage.md#where-each-agent-got-to)). In the TUI it sits above the
screen in the detail beside the list (or on its own screen when narrow); in the
web app it's the line under a session's name, which opens to the list.

### What an item is for

An item can carry an **intent**, so the agent that builds it and you agree on what you'll
get. It has five parts, each optional: **Why**, **What you'll see**, **Done when** (a
list, each line a separate check), **Not doing** and **Assumed**. The words you wrote the
item down in stay as they are, above it, and an item without an intent works as before.

- **Write one** with **Write an intent** on the item's Edit page in the web app, `I` in the
  TUI's backlog (it opens your editor), or `valk todo intent N --set "$(cat intent.txt)"`.
  **Edit intent** on the card changes it in place.
- **It goes in the brief** of the agent you start on the item, on a piece of it, and of the
  one that reviews its pull request.
- **An agent's intent is a draft** until you accept it. No brief has it, and other agents
  see that one waits, not what it says. It's a row in Needs you, which opens it
  [where its agent asks](#when-an-agent-asks-you-to-accept-something). On its
  card there's **Accept intent**, **Edit intent** (saving accepts it as you wrote it) or
  **Discard intent**; in the TUI `a`, `I`, and `D` twice. If the agent changed it after
  you read it, Valkyrie refuses and shows you the new one.
- **It can change during the build.** Tell the agent "oh, and also..." and, when that changes
  what you'd get or how you'd check it, it proposes the lines to add, reword or drop, not a
  new intent. You see what's added (`+`), changed (`~`, with what it was) and removed (`-`)
  over the intent as agreed: **Accept change** or **Discard change**, `a` or `D` twice in the
  TUI. Until you accept, the agreed intent stands and the agent builds that; then it's told
  what's agreed now. Checks that didn't change keep their proof, and new ones start with none.
  If you edit the intent meanwhile, the change follows your version. A remark that changes
  none of it asks you nothing. The review run says when a change still waits, since merging
  ships the item without it. From a terminal: `valk todo intent N --add "<line>"`,
  `--reword "<line>" "<new>"` and `--drop "<line>"`; yours are made as you say them.
- **Accepting an item doesn't accept its draft.** On a proposed item, `a` and **Accept
  item** take the item; the draft is asked about after that.

**Refine** has an agent write that intent with you, before anything is built. It's never
required: Save and Launch work as before, and a short item only gets a one-line hint.

- **Start it** with **Refine** on an open item's card or beside Save in the web app, `H` in
  the TUI's backlog (`alt ↩` on a new item adds and refines it), or `valk todo refine N`. An
  item an agent filed has to be accepted first.
- **The agent reads the code, your decisions and related items**, says back what it thinks you
  mean, points out a decision it goes against, and asks at most three questions, each with a
  suggested answer. Correct it in its chat until it's right. It builds nothing: it works in a
  checkout of its own, on no branch.
- **Work too big for one pull request comes with proposed pieces**, each with its own "Done
  when:" list. One accept takes the intent and all its pieces, and one discard drops them. You
  can edit a piece, not answer it alone. If a piece changed after you read it, Valkyrie refuses
  and shows you the new one. Accepted pieces are ready to build, so they may start on their own.
- **Nothing starts the item by itself** while it's being refined or its draft waits, and its row
  says so. Your own Launch still works.
- **The agent's session closes** once you've accepted or discarded, unless you have it open or
  a message to it half-written. Its checkout goes too, unless the agent left something in it;
  then a note on the item says what.

A "Done when:" list already in an item's own words counts as its checks until it has an
intent with some.

### Is it what you meant?

Once an item with an accepted intent ships and its work is in the default branch, Valkyrie
asks **Is this what you meant?**, once. It's the last row in Needs you, it isn't counted and
nothing notifies you, and it goes after 7 days. Leave it until you've tried the result: the
question stays on the item, over what you agreed.

- **Yes** or **Dismiss** ends it. **No** asks what's different and files that, in your words,
  as a new open item in the same repository, each linked to the other. The shipped one stays
  shipped.
- **Answer it** on the item in the web app, with `a`, `C` (no, and what's different) or `D`
  (dismiss) in the TUI, or with `valk todo meant N yes`, `no "<what's different>"` or
  `dismiss`. Only you can: an agent is refused.
- **A feature is asked about whole**, once every piece is in the default branch, and its
  pieces aren't.
- **A pull request merged into another branch** is asked about once its merge commit is in
  the default branch, as last fetched. If that branch is squashed on its way there, Valkyrie
  can't always tell, so it may not ask; `valk todo meant` still takes your answer.
- **It can't see a deploy.** "In the default branch" is as far as it knows, so for a project
  that deploys separately the row may come before the change is live.

`valk stats` shows how often the answer was no, by kind of work.
