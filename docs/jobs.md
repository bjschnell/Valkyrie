# Jobs and reports

Runs nobody watches: the reports they leave, Valkyrie's own cron, running it on a
machine nobody logs into, and jobs on a model you host.

## Reports from unattended runs

A run nobody watches, such as a scheduled job, shouldn't put a line in Needs you
every time it ends. Start it unattended and it files a **report** instead:

```sh
valk new --unattended mail --push failure -- claude -p "triage my inbox"
valk new --unattended disk --push never -- sh -c 'df -h /'
```

The report records how the run ended and what it said. It's filed once per run,
at whichever comes first:

- a turn ends: done, with the agent's whole last reply
- it asks a question or for a permission: failed, with what it asked, since
  nobody is there to answer
- a failed turn, or the program exits non-zero: failed. An exit quotes the
  screen's last lines, so a plain command's output is its report.

A report never counts toward Needs you, the badge or the tray. Unread ones are
listed under **Reports** on Home, next to Needs you. Opening one marks it
read and moves it to History: History → Reports in the web app, `u` in the TUI.
It stays there for 30 days.

A failed run is the exception, whether it's a scheduled job's or one started
with `valk new --unattended`. Its report waits in Needs you and counts on the
badge until you open it or a later run of the job ends, whether that run
succeeds or fails. A quiet run that ends ok also clears it,
even though it files no report. There's one item per job: a newer failure
replaces the older one, which stays unread under Reports. Both the web app and
the TUI list every connected host's failures.

In the web app, another host's unread reports are in the same list on Home,
tagged with the host's name. Opening one marks it read on that host. History →
Reports lists every connected host's too, read or not, tagged the same way, and
a job's page links each run's report, whichever host it's on. In the TUI,
`valk --remote <host>` shows that host's reports.

The rest of Needs you works the same way: every connected host's
waiting sessions, decisions to review, ready items, agent-filed items, proposed
jobs, next moves (ship, accept, merge) and a low disk are in the one list, tagged
with the host. In the web app your answer goes to the host it came from. With
that host's pushes turned on in Settings → Connections, they count on the phone's
badge (all but ready items, since nothing is blocked on those), and decisions, ready items, proposed jobs and a low disk push as home's do.

The TUI only reads another host's Needs you, and it needs that host's pushes
turned on too. Each row starts with the host's name and counts with yours, and
the preview shows what it says. ↩ opens that host over `valk --remote`, where you
answer it. A host that can't be read lists nothing. When nothing else needs you,
Home names the hosts it hasn't heard from.

A report's page says how the run went, then when it finished, how long it took,
what started it, its tokens and cost, its agent and its folder. The trigger and
tokens come from the job's history, so a run started by hand doesn't show them.
An agent's reply is shown as markdown; a command's output is shown as it was
printed. In a list, on a job's page and in a notification, a report shows its
first line of text, without headings or markdown marks.

A scheduled job's report links back to its job: **Open job** (`o`) goes to the
job's page, and **Run again** (`r`) starts a run now, as the job page's Run now
does. Both act on the host the report came from. A run started by hand with
`valk new --unattended`, or one whose job was removed, has neither.

`--push` sets when a report goes to your phone: `always`, `failure` (the
default) or `never`. A push goes out as soon as the report is filed, whether or
not you're at the desk. Tapping it opens the report.

## Scheduled jobs

Valkyrie has its own cron. Claude Code's scheduled tasks end with the session
that made them, and Codex has none. A job is a cron line, a folder, and either
one headless agent turn or a plain command. Each run is an unattended session,
so it ends in a report (above). Only a failed run's report waits in Needs you.

```sh
valk jobs add mail --cron "0 7 * * 1-5" --agent claude --model haiku \
  --env ~/.config/valk/api.env --prompt @prompts/mail.md --push always
valk jobs add backup --cron @daily --timeout 2h -- restic backup ~/docs
valk jobs                      # each job, its next fire and its last run
valk jobs run mail             # now
valk jobs retry mail           # again, after a failed run
valk jobs history mail         # start, length, session, tokens, result
valk jobs edit mail --model sonnet
valk jobs pause mail; valk jobs resume mail; valk jobs rm mail
```

- **When.** Five fields (minute hour day month weekday) in the daemon's local
  time, or `@hourly`, `@daily`, `@weekly`, `@monthly`, `@yearly`. The jobs
  screens say it in words ("Weekdays at 07:00"), with the cron line on the job's
  own page, and their form offers common times and your repositories, with
  **Another time…** and **Another folder…** for ones you type (`←`/`→` steps
  through them in the TUI, where typing starts your own). A line with no short, exact wording shows as it is. Another host's
  times are on that host's clock.
- **Agent runs** use `claude -p`, `codex exec` or `pi -p`, with the model
  pinned per job (pi can run on a local model, below). `--prompt @FILE` reads the prompt from a file in the folder
  at each run.
- **Account.** An agent job must name the account it runs as. `--env FILE` is
  a `KEY=VALUE` file that only you can read (`chmod 600`). It's read at each
  run, and its values go only into that run's environment, never into
  Valkyrie's files or logs. `--env inherit` uses the daemon's own login. A
  command job inherits unless it's given a file.
- **Checked when you save it.** Adding or editing a job is refused if its
  program couldn't start: a path must exist and be executable, and a bare name,
  an agent job's `claude`, `codex` or `pi` included, must be on the daemon's
  `PATH`, which can differ from your shell's (or on the `PATH` its env file
  sets). An env file must exist and be readable only by
  you. One that breaks later is a failed report at its next run.
- **Tools are denied by default.** `--allow TOOL` (repeat it) is Claude's
  `--allowedTools` or pi's `--tools`. With none, Claude keeps its read-only
  defaults and pi gets no tools. `--permission` is Claude's permission mode or
  Codex's sandbox (`read-only` unless given). A tool the run wasn't allowed
  makes it a failed report. Nothing is bypassed unless you name the bypass.
- **Timeout.** A run is killed after `--timeout` (30 minutes by default) and
  reported as timed out.
- **Quiet when there's nothing to say.** `--quiet` (off by default;
  `valk jobs edit NAME --no-quiet` turns it off) is for checks that print
  nothing when all is well, such as an urgent-mail check every few hours. A run
  that exits 0 with no output, trimmed, files no report and pushes nothing;
  its history row still records it, as `ok · quiet`. For an agent job the
  output is its final reply, so its prompt should say to reply with nothing
  when there's nothing to report. A failure, a timeout or any output files a
  report as usual, and `--push` decides whether it pushes. The jobs screens in
  the TUI and the web app set it too (**When ok**).
- **Overlap.** A fire that comes while the last run is still going is skipped,
  and the skip is recorded.
- **Durable.** Jobs and their history are kept across restarts and upgrades.
  A fire missed while the machine was down runs once when the daemon is back,
  however many were missed. A paused job owes nothing when it resumes.
- **Waits for the week's quota.** Once the week reaches
  [`quota_hold`](settings.md) (100% unless you set it), an agent run that comes due
  waits for the reset, then runs once, however many fires passed. The job says
  `held until Thu 08:00: the week's quota is at 100%`. **Run now** starts it anyway,
  and then nothing is owed. Only runs that spend that quota wait: Claude, or pi on an
  `anthropic/` model, with `--env inherit`. An env file counts as another account,
  even if it signs in to the same plan. A fallback to a held model is skipped, and
  the job's history says so.
- **Never merges or ships.** Every program a job starts counts as an agent to
  the daemon, so merging, shipping and accepting are refused, whatever it
  runs. (A script that calls `gh pr merge` itself goes around Valkyrie, so
  don't schedule one.)
- **Yours to add and run.** Adding, editing, removing, pausing, resuming,
  running and retrying a job is for you, from your own terminal or a paired
  device: an agent, or a job's own run, is refused, so nothing schedules work
  for itself. Anyone can list jobs and read their history.
- **An agent proposes; you approve.** Ask an agent to "make me a job that..."
  and it drafts one with `valk jobs propose add NAME ...` (the same options as
  `valk jobs add`), or a change with `valk jobs propose edit NAME ...`, or the
  MCP tool `propose_job`. The proposal is kept but never scheduled. It waits in
  Needs you on the TUI and the web app, and pushes to your phone. Its card shows
  the whole spec, or for a change only what changes, with ⚠ on what gives the
  run more than the defaults: a bypassed permission, allowed tools, an MCP
  config, an env file, a program to run. An env file shows as its path. A
  proposal never reads it; your approval does, as your own add would. **Approve**
  schedules it (`a` in the TUI), **Edit** opens it in the jobs dialog to change
  first, and saving there approves it (↩ in the TUI), and **Reject** drops it
  (`d`). From a terminal, use `valk jobs proposals`, `valk jobs approve ID` and
  `valk jobs reject ID`. A change is refused if the job changed after it was
  proposed. A newer proposal from the same session replaces that session's
  older one, and at most 20 wait. Removing, pausing and running have no
  proposal route.
- A finished run's session stays for an hour for you to look at, then closes.
  Its report stays.

The Jobs screens (`J` in the TUI, Jobs in the web app) list, add, run and change
them too. With other machines in Settings → Connections, both list every host's
jobs, each row naming its host.

The TUI only reads another host's jobs. It needs that host's pushes turned on in
the web app's Settings → Connections; without them, the host's row says so. ↩ on
one of its jobs shows the details and the last run, and ↩ again opens the host
over `valk --remote`, where `J` has the run history and changes the job.

## Run jobs without a login

Jobs only fire while the daemon runs. On a machine nobody logs into, install
it as a service:

```sh
valk setup service --print       # show the service file and what it would run
valk setup service               # write it, turn it on, start it if no daemon runs
valk setup service --uninstall   # turn it off and delete it; a running daemon keeps running
```

- **Linux** gets a systemd user unit, `~/.config/systemd/user/valk-daemon.service`,
  turned on at boot. A user unit only starts at boot with linger on
  (`loginctl enable-linger`). Without it, the service starts at your first login
  and stops at your last logout. Setup warns when linger is off, and at a
  terminal it offers to turn it on.
- **macOS** gets a LaunchAgent, `~/Library/LaunchAgents/dev.valkyrie.daemon.plist`,
  restarted if it crashes. A LaunchAgent starts at login, so an always-on Mac
  needs automatic login.
- **Windows** isn't supported yet. The command prints how to set up a Task
  Scheduler task by hand.
- **The service's environment.** It gets the `PATH` of the shell you run setup
  from, which is how jobs find `claude`, `python` and the rest. It also gets your
  login shell and any `XDG_*_HOME` folders you set, and nothing else: an agent's
  variables never reach it. Folders only that session had are dropped (temp and
  runtime folders, a folder named for a session's id). Homebrew's folders are
  added on macOS. To change the `PATH`, run setup again from a shell that has
  the `PATH` you want.
- **Warnings.** Setup warns when linger is off, when an agent on your `PATH`
  isn't on the service's, and when a job would trip under the service: an agent
  job on `--env inherit` (the service has no keys from your shell), an env file
  that's missing or readable by others, or a program not on the service's `PATH`.
  It looks at the env files' permissions and never reads them.
- **A running daemon is left alone.** Switching it to the service would end its
  sessions, so setup only turns the service on. Then it says how to switch: from a
  plain terminal (not an agent's), stop the old daemon and
  `systemctl --user start valk-daemon`. Otherwise the service takes over at the
  next boot or login.
- **One daemon.** Once the service is set up, a `valk` that finds no daemon
  running starts the service instead of a daemon of its own. A service daemon
  started while another daemon is running exits cleanly, so it isn't restarted
  over and over. `valk upgrade` keeps working: the service's daemon switches to
  the new binary in place.
- A file at that path that valk didn't write (a unit written by hand) is shown,
  not replaced; `--force` replaces it. The log is still `daemon.log` in the
  state folder.

## pi on a local model

A job can run pi against an OpenAI-compatible server you host, such as
llama.cpp serving Qwen on another box on your tailnet. That way private or bulk
work stays on your machines and doesn't depend on one vendor's account.
Valkyrie only starts `pi -p --model PROVIDER/ID`. The provider, its address and
any key live in pi's own config, and Valkyrie never reads them.

1. Add the server to pi's `~/.pi/agent/models.json` on the machine the daemon
   runs on:

   ```json
   {
     "providers": {
       "lan": {
         "baseUrl": "http://qwen-box:8080/v1",
         "api": "openai-completions",
         "apiKey": "$LAN_LLM_KEY",
         "models": [{ "id": "qwen4:35b-a3b", "contextWindow": 100000 }]
       }
     }
   }
   ```

   A server with no key still needs a placeholder `apiKey` such as `"none"`.
   `$NAME` reads the key from the environment, so it can come from the job's
   `--env` file, the same as any other account. See pi's `docs/models.md` and
   `docs/llama-cpp.md`.
2. Check it by hand: `pi -p --model lan/qwen4:35b-a3b --no-tools "say hi"`.
   `pi --list-models` shows the names `--model` and `--fallback-model` take.
3. Add the job. This one, a news digest, holds nothing private, so it can fall
   back to a cloud model:

   ```sh
   valk jobs add digest --cron "0 6 * * *" --agent pi \
     --model lan/qwen4:35b-a3b --fallback-model anthropic/claude-haiku-5-5 \
     --env ~/.config/valk/pi.env --prompt @prompts/digest.md
   ```

**When the server is down.** A run whose error says it never reached its
model server (connection refused, timed out, no route) files a report that
says **model server unreachable**, with the job and the model. That report is
filed whether or not a fallback follows, and it pushes as the job's `--push`
says. With `--fallback-model`, the job then runs once more at once on that
model (`history` shows it as "on the fallback model"). That run files its own
report, named `digest (fallback anthropic/claude-haiku-5-5)`, so you see both:
that the local server was down, and what the fallback did. A fallback run that
can't reach its server either doesn't fall back again. `--fallback-model none`
removes the fallback. The fallback model needs its own credentials, so put its
key in the same env file or in pi's login.

**A cloud fallback leaves the fleet.** Whenever the local server is down, a
fallback to a cloud model sends the job's prompt to that provider, along with
anything the run reads on your machines. For a private job, leave out
`--fallback-model` (the unreachable report still tells you the run didn't
happen), or fall back to another local model, e.g. a second llama.cpp box
under its own provider in `models.json`.

**How long a down box takes to fail.** A server that refuses the connection
fails in about 15 seconds. A box that's switched off or off the tailnet
doesn't answer at all, so each attempt waits out pi's 10-second connect
timeout. pi retries 3 times by default, which comes to about a minute. To fail
sooner, lower pi's retries in `~/.pi/agent/settings.json`:

```json
{ "retry": { "maxRetries": 1 } }
```

That brings it to about 20 seconds. Use the agent-directory file: pi running
headless ignores a project's `.pi/settings.json` in a folder it hasn't been
told to trust. Don't lower `retry.provider.timeoutMs` for this. It's pi's
request timeout, and a slow local model can need longer than a short timeout
allows. Either way, a run that still hangs is killed at the job's `--timeout`.

The same model names work for a pi session you start yourself, e.g.
`valk new -- pi --model lan/qwen4:35b-a3b`.

Each run is a session of its own, so its output never lands in a conversation
you're having. A run that stopped on a question stays open: open it from the
report (`s` in the TUI, Session in the web app) to answer. The session keeps its
unattended mark across a daemon restart.
