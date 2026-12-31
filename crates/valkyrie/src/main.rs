// The MCP tools are one `json!` list, past the default limit of 128.
#![recursion_limit = "256"]
mod alias;
#[cfg(all(test, unix))]
mod alone_tests;
mod autoweb;
mod bench;
mod context;
mod daemon_service;
mod doc;
mod doctor;
mod follow;
mod guard;
mod hook;
mod intent;
mod jobs;
mod mcp;
mod meant;
mod pane;
mod pings;
mod plan_draft;
mod remote;
mod service;
mod sessions;
mod shown;
mod stats;
mod statusline;
mod step_ask;
mod todo;
mod tools;
mod ui_work;
mod update;
mod wiki;
mod work_step;
mod worktree;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use valkyrie_proto::client::{Client, Pushes};
use valkyrie_proto::{ConnectedClient, SessionId, Size, SpawnSpec};

/// Set when `valk web` restarts itself as the upgraded binary.
const WEB_RESTARTED: &str = "VALK_WEB_RESTARTED";

#[derive(Parser)]
#[command(
    name = "valk",
    version = update::VERSION,
    about = "Attention-first manager for coding-agent CLIs"
)]
struct Cli {
    /// Daemon socket path.
    #[arg(long, global = true, env = "VALK_SOCKET")]
    socket: Option<PathBuf>,
    /// Another machine's Valkyrie, over SSH: the TUI, and `ls`, `new`, `kill`,
    /// `rename`, `send` and `dump`, run against its daemon. HOST is anything `ssh`
    /// takes (`box`, `me@box`, an alias from ~/.ssh/config).
    #[arg(long, global = true, value_name = "HOST")]
    remote: Option<String>,
    /// Open on a new chat: how the TUI starts one on the chat host.
    #[arg(long, hide = true, requires = "remote")]
    chat: bool,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

/// What a reviewer answers.
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Answer {
    Pass,
    Findings,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the daemon in the foreground.
    Daemon {
        /// Take over from a previous daemon image (set by an upgrade handoff).
        #[arg(long, hide = true)]
        resume_fd: Option<i32>,
        /// Check that a handoff on stdin parses, print the format and exit.
        #[arg(long, hide = true)]
        handoff_check: bool,
        /// A throwaway daemon for development: its `valk web` lets any browser in
        /// with the token `dev-token`, no pairing. Never for the daemon you use.
        #[arg(long)]
        dev: bool,
        /// Keep a web server of its own on this address, whatever `settings.toml`
        /// says: a verify run's or a demo's daemon, beside yours.
        #[arg(long, value_name = "ADDR")]
        web: Option<std::net::SocketAddr>,
        /// Started by the boot service `valk setup service` installs: with
        /// another daemon already serving, exit 0, so the service manager
        /// doesn't restart this one over and over.
        #[arg(long, hide = true)]
        service: bool,
    },
    /// Update valk to the latest release, then switch the running daemon to it,
    /// keeping every session. A build from source skips the download.
    /// An edge build follows edge, the rolling build of main, instead.
    Upgrade {
        /// Switch the daemon to this valk binary instead; nothing is downloaded.
        #[arg(long)]
        exe: Option<PathBuf>,
        /// Don't download: switch the daemon to this binary as it is.
        #[arg(long, conflicts_with = "exe")]
        local: bool,
        /// Only say whether a newer release is out.
        #[arg(long, conflicts_with_all = ["exe", "local"])]
        check: bool,
        /// Install this release tag instead of the latest.
        #[arg(long, value_name = "TAG", conflicts_with_all = ["exe", "local"])]
        tag: Option<String>,
        /// Move onto edge, the rolling build of main: later upgrades follow it.
        #[arg(long, conflicts_with_all = ["exe", "local", "tag", "stable"])]
        edge: bool,
        /// Move back onto versioned releases.
        #[arg(long, conflicts_with_all = ["exe", "local", "tag"])]
        stable: bool,
    },
    /// Spawn a session: `valk new -- claude`.
    New {
        #[arg(long)]
        cwd: Option<PathBuf>,
        #[arg(long)]
        name: Option<String>,
        /// Attach right after spawning.
        #[arg(short, long)]
        attach: bool,
        /// Start in a new git worktree beside the repository, on BRANCH (an existing
        /// one is checked out; without BRANCH, one named after --name).
        #[arg(short, long, value_name = "BRANCH", num_args = 0..=1, default_missing_value = "")]
        worktree: Option<String>,
        /// How much of Valkyrie's steering its agent gets: full, lean (a short
        /// start, nothing after) or none (raw agent; the merge guard still holds).
        /// Without it, the folder's default from the repositories list, else full.
        #[arg(long, value_parser = parse_profile)]
        profile: Option<valkyrie_proto::ContextProfile>,
        /// Start it as a run of JOB with nobody watching: its end, or a question
        /// it asks, files a report on Home instead of waiting on you, and it
        /// never counts toward needs-you or the tray.
        #[arg(long, value_name = "JOB")]
        unattended: Option<String>,
        /// When an unattended run's report pushes to your phone: always,
        /// failure (the default) or never.
        #[arg(long, value_parser = parse_push, requires = "unattended")]
        push: Option<valkyrie_proto::PushPolicy>,
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// List sessions.
    Ls,
    /// Open the TUI, optionally attached to a session.
    Attach { session: Option<SessionId> },
    /// Kill a session.
    Kill { session: SessionId },
    /// Name a session; without a name it goes back to its directory's.
    Rename {
        session: SessionId,
        name: Option<String>,
    },
    /// Publish a short status on this session's tab and home row, e.g.
    /// `valk status "tests 41/50"`. A new one replaces it; it goes after --ttl.
    Status {
        /// What to show (40 characters at most); leave it out with --clear.
        #[arg(required_unless_present = "clear", conflicts_with = "clear")]
        text: Option<String>,
        /// Seconds it shows for; 0 keeps it until it is replaced or cleared.
        #[arg(long, default_value_t = 600, value_name = "SECS")]
        ttl: u64,
        /// Take the status down.
        #[arg(long)]
        clear: bool,
        /// The session to publish on, when not run inside one.
        #[arg(long, short)]
        session: Option<SessionId>,
    },
    /// From an agent told another live agent owns lines it needs: say it can't
    /// work around them, e.g. `valk untangle "the parser must change for this"`.
    /// The conflict goes to the user, both versions side by side, once it stops.
    Untangle {
        /// One line on why.
        why: String,
        /// The session saying it, when not run inside one.
        #[arg(long, short)]
        session: Option<SessionId>,
    },
    /// Show the user pictures, mockups or links beside this session, where they can
    /// open them from the web app, a phone or the TUI: `valk show after.png`. An
    /// .html file opens as a live page they can click through; it must hold its own
    /// styles and scripts, since it gets no network. The files are copied.
    Show {
        /// png, jpeg, webp, gif or .html files, or http(s) links.
        #[arg(required = true, value_name = "FILE|LINK")]
        what: Vec<String>,
        /// What to call it, when showing one; its file name otherwise.
        #[arg(long, short)]
        label: Option<String>,
        /// The session to show it in, when not run inside one.
        #[arg(long, short)]
        session: Option<SessionId>,
    },
    /// Say where this session's work got to, at the end of a turn that did work:
    /// it shows on the session's row, your move first, until the next one. E.g.
    /// `valk wrap --stage your-review --done "phase 1" --you "merge PR #381"`.
    Wrap {
        /// shaping, planning, building, verifying, in-pr, your-review, merged or
        /// shipped.
        #[arg(long, value_parser = parse_stage)]
        stage: Option<valkyrie_proto::Stage>,
        /// What this turn got done, one line.
        #[arg(long, default_value = "")]
        done: String,
        /// Something left: an item number or a few words; repeat for more.
        #[arg(long)]
        left: Vec<String>,
        /// Something only the user can do now, a verb and its object ("merge PR
        /// #381"); repeat for more.
        #[arg(long)]
        you: Vec<String>,
        /// What you'll do next when told to go.
        #[arg(long, default_value = "")]
        next: String,
        /// Take the wrap-up down.
        #[arg(long, conflicts_with_all = ["stage", "done", "left", "you", "next"])]
        clear: bool,
        /// The session it's about, when not run inside one.
        #[arg(long, short)]
        session: Option<SessionId>,
    },
    /// From an agent Valkyrie started to review a pull request: its answer, once.
    /// `valk verdict pass "<what you ran and opened>"`, or `valk verdict findings -`
    /// with the problems on stdin.
    Verdict {
        #[arg(value_enum)]
        answer: Answer,
        /// What you checked, or what goes wrong and how to see it; `-` reads stdin.
        text: String,
    },
    /// Print a session's visible screen as plain text.
    Dump { session: SessionId },
    /// Send input to a session. Understands \r \n \t \e and \xHH escapes.
    /// Fails, saying why, when the daemon refuses it.
    Send { session: SessionId, text: String },
    /// Drive the panes of a tab: split, run, read, wait, close, resize. An agent
    /// run in a session drives its own tab.
    Pane {
        #[command(subcommand)]
        action: pane::PaneCmd,
    },
    /// Forward an agent hook event (stdin JSON) to the daemon. Agents run this; it
    /// prints nothing, always exits 0, and does nothing outside a Valkyrie session.
    #[command(hide = true)]
    Hook {
        agent: String,
        /// Run from the user's own settings: quiet where the session already has it.
        #[arg(long)]
        ambient: bool,
    },
    /// Print the project's decisions for an agent's session start. Agents
    /// run this; like `hook`, it never fails.
    #[command(hide = true, name = "context-hook")]
    ContextHook {
        agent: String,
        /// Run from the user's own settings: quiet where the session already has it.
        #[arg(long)]
        ambient: bool,
        /// The session has the `valkyrie` skill loaded (a Claude session Valkyrie
        /// started), so its start points at the skill instead of carrying it.
        #[arg(long)]
        with_skill: bool,
    },
    /// Claude Code's status line, as Valkyrie sets it: tells the daemon how much of
    /// the plan is used, then runs `--then`, the user's own status line.
    #[command(hide = true)]
    Statusline {
        #[arg(long)]
        then: Option<String>,
    },
    /// Record a project decision that every agent in this repo gets from now on. Run
    /// by an agent, it is only proposed, for you to accept.
    Decide {
        /// One line (a skill's says when to use it).
        title: String,
        /// A sentence or two of why (a skill's steps); `-` reads it from stdin.
        body: Option<String>,
        #[arg(short, long, default_value = "decision", value_parser = context::parse_kind)]
        kind: valkyrie_proto::DecisionKind,
        /// Ask for review instead of making it active at once.
        #[arg(long)]
        propose: bool,
        /// The decision this one replaces, once accepted.
        #[arg(long, value_name = "ID")]
        supersedes: Option<u32>,
        /// Ask to review it again this many days after each confirmation (default:
        /// 30 when it names a version or URL, else never).
        #[arg(long, value_name = "DAYS")]
        review_in: Option<u32>,
        /// Record it as your habit, in every project, not this one's: how far you
        /// ship (`-k policy`, `template: ship` and `until: commit|push|pr`).
        #[arg(long)]
        user: bool,
        /// A path glob it's about, relative to the project root
        /// (`crates/valkyrie-tui/**`); repeat for more. Agents get its body the
        /// first time they read or edit a file in it. Default: the files it names.
        #[arg(long = "scope", value_name = "GLOB", conflicts_with = "user")]
        scope: Vec<String>,
    },
    /// Hand a session's work to another agent: its goal and asks, where it left off
    /// (summarized by a small model), the files it changed, the project's decisions.
    /// Prints it, or with --to starts that agent on it.
    Handoff {
        session: SessionId,
        /// Start this agent (claude, codex, pi or copilot) in the same directory, with the
        /// handoff as its first message.
        #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(valkyrie_proto::agent::BRIEFED))]
        to: Option<String>,
        /// Attach to the new session (with --to).
        #[arg(short, long, requires = "to")]
        attach: bool,
        /// Start it in this folder instead of the session's own (with --to). A
        /// chat moves there, and keeps running (backlog #497).
        #[arg(long, requires = "to", value_name = "DIR")]
        cwd: Option<PathBuf>,
        /// Skip the model's summary; use the session's last reply.
        #[arg(long)]
        no_summary: bool,
    },
    /// Serve this project's decisions to an agent over MCP (stdio):
    /// `claude mcp add valkyrie -- valk mcp`.
    Mcp,
    /// List this project's decisions, or review one.
    Decisions {
        /// Include rejected, superseded and retired ones.
        #[arg(long, global = true)]
        all: bool,
        /// Your habits, which hold in every project, instead of this project's.
        #[arg(long, global = true)]
        user: bool,
        #[command(subcommand)]
        action: Option<context::DecisionsCmd>,
    },
    /// The old name of `valk sessions search`, kept for a release.
    #[command(hide = true)]
    Notes {
        #[command(subcommand)]
        action: sessions::NotesCmd,
    },
    /// Past agent sessions: resume one, or search this repository's for what
    /// failed and what fixed it. Lists the ones that ended without a command.
    Sessions {
        #[command(subcommand)]
        action: Option<sessions::SessionsCmd>,
    },
    /// The backlog: bugs, features and chores written down for later, each of
    /// which can start an agent on itself. Lists the open ones without a command.
    Todo {
        #[command(subcommand)]
        action: Option<todo::TodoCmd>,
    },
    /// Scheduled runs: a cron line starts a headless agent turn or a plain
    /// command, and its end lands on Home as a report. Lists them without
    /// a command.
    Jobs {
        #[command(subcommand)]
        action: Option<jobs::JobsCmd>,
    },
    /// Docs for you to read: plans, research and reports agents write into the
    /// docs folder (your Obsidian vault, if you point it there).
    #[command(subcommand)]
    Doc(doc::DocCmd),
    /// This repository's agent wiki: pages agents write for agents about how the
    /// code is built, so the next one designs against it without re-exploring.
    /// Kept in Valkyrie's store, not the repository. Lists the pages without a
    /// command; `valk wiki explore` starts an agent that writes them.
    Wiki {
        #[command(subcommand)]
        action: Option<wiki::WikiCmd>,
    },
    /// Learn Valkyrie: start an agent that teaches it one hands-on lesson at a
    /// time, in your home directory, and open it. One already running is opened
    /// instead. The TUI's `?` and the web app start the same one.
    Tutor {
        /// The agent that teaches.
        #[arg(long, default_value = "claude", value_parser = clap::builder::PossibleValuesParser::new(valkyrie_proto::agent::BRIEFED))]
        agent: String,
        /// Print the tutor's brief instead of starting it.
        #[arg(long)]
        print: bool,
        /// Print the session's id instead of opening it. Without a terminal,
        /// that's what it does anyway.
        #[arg(short, long, conflicts_with = "print")]
        detach: bool,
    },
    /// Check this machine's install: old builds still running, leftover daemons and
    /// sockets, hooks at another valk, worktrees nobody owns, disk used. Exits 1
    /// when something needs a look.
    Doctor(doctor::DoctorCmd),
    /// The worktrees sessions and backlog launches made beside the repository.
    #[command(subcommand)]
    Worktree(worktree::WorktreeCmd),
    /// Install agent integrations.
    #[command(subcommand)]
    Setup(SetupCmd),
    /// The web app (phones, other machines): the daemon runs it; this says where,
    /// how phones reach it, and shows a pairing code. The web server page in
    /// Settings turns it off or moves it.
    Web {
        /// The web app's address, for the commands below (default: where the
        /// daemon runs it, `web_listen`).
        #[arg(long)]
        listen: Option<std::net::SocketAddr>,
        /// The address phones open, for the pairing QR code (default: `web_url`,
        /// else this machine's tailnet name).
        #[arg(long)]
        url: Option<String>,
        /// The server itself, as the daemon runs it: no pairing code,
        /// and it stops once the setting goes off or the daemon goes away.
        #[arg(long, hide = true)]
        managed: bool,
        /// With --managed: also listen on this port on this machine's tailnet
        /// addresses, for your other machines (`host_listen`).
        #[arg(long, hide = true, requires = "managed")]
        host_port: Option<u16>,
        #[command(subcommand)]
        action: Option<WebCmd>,
    },
    /// Other machines you reach over SSH: `valk --remote HOST` for the TUI,
    /// `valk remote web HOST` for the web app.
    #[command(subcommand)]
    Remote(RemoteCmd),
    /// The daemon's socket on stdin and stdout, for `valk --remote` on another
    /// machine to reach over SSH. Starts the daemon if need be.
    #[command(hide = true)]
    Bridge {
        /// The other machine's daemon says an agent runs it there: this one
        /// treats it as one. Read by the daemon from the command line.
        #[arg(long)]
        agent: Option<String>,
    },
    /// Print the screen a recorded transcript (`.raw`) leaves behind.
    Render {
        file: PathBuf,
        #[arg(long, default_value_t = 120)]
        cols: u16,
        #[arg(long, default_value_t = 40)]
        rows: u16,
        /// Stop after this many bytes.
        #[arg(long)]
        upto: Option<usize>,
    },
    /// Re-run a recorded session (`<stem>.events.jsonl`) through the current state
    /// detection: timeline, drift from the recording, and accuracy against labels.
    Replay {
        events: PathBuf,
        /// JSON lines `{"at": <seconds>, "state": "<state>"}`, each holding until the next.
        #[arg(long)]
        labels: Option<PathBuf>,
    },
    /// What every agent did while you were gone, one line a session: shipped,
    /// stuck, abandoned, waiting on PR/CI. Prints markdown to paste as a standup.
    #[command(alias = "digest")]
    Summary {
        /// Where to start instead of when you were last gone: 90m, 12h, 3d, today,
        /// yesterday, 2026-11-10 or "2026-11-10 09:00" (local time).
        #[arg(long)]
        since: Option<String>,
        /// Group by repository or by day.
        #[arg(long, value_parser = ["repo", "day"], default_value = "repo")]
        by: String,
        /// Print JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Find the session where you said or did something: every word in your
    /// prompts, the agents' closing replies, the files they wrote, or what they
    /// were about (backlog item, branch, PR). Prints how to get back to each: a
    /// running one to attach, a closed one to resume. "Quote" a phrase
    Search {
        #[arg(required = true)]
        words: Vec<String>,
        /// How far back to look (by default, every session Valkyrie kept): 90m,
        /// 12h, 3d, today, yesterday, 2026-11-10 or "2026-11-10 09:00" (local time).
        #[arg(long)]
        since: Option<String>,
        /// Only sessions in this repository: its folder name, or a path in it
        /// (`.` for this one).
        #[arg(long)]
        repo: Option<String>,
        /// Most sessions to show, newest first.
        #[arg(long, default_value_t = valkyrie_context::search::DEFAULT_LIMIT)]
        limit: u32,
        /// Print JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Where agents stopped and waited on you: questions, permissions, turns that
    /// ended asking something. Read from the recorded sessions; no daemon needed.
    Pings {
        /// How many days back to look.
        #[arg(long, default_value_t = 30)]
        days: u64,
        /// Only sessions in this project (any of its worktrees; a deleted one by its
        /// `<repo>-<branch>` name beside the repository).
        #[arg(long)]
        repo: Option<PathBuf>,
        /// Print JSON, with every stop listed.
        #[arg(long)]
        json: bool,
        /// Also count stops that asked what an earlier session had asked and had
        /// answered (rough word matching; ADR-0017's baseline).
        #[arg(long)]
        repeats: bool,
    },
    /// Whether Valkyrie is helping, week by week: how often agents stopped on
    /// you, what context reached them and whether learned failures came back, the
    /// supervisor's steps, the backlog's pace, and (with Analytics on) which
    /// features got used. Read from this machine's records; no daemon needed.
    Stats {
        /// How many weeks back to look.
        #[arg(long, default_value_t = 8)]
        weeks: usize,
        /// The project to report on (any of its worktrees); the current one by
        /// default.
        #[arg(long)]
        repo: Option<PathBuf>,
        /// Print JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Whether the supervisor offers and takes steps on flagged sessions:
    /// on (the default) or off. Off, the PR poll still flags them.
    /// Without one, shows which. `orchestrator` (or `session`, its old name)
    /// starts the orchestrator: one Claude session that oversees all your other
    /// sessions and prompts the idle ones (or finds the one already running),
    /// and prints its id.
    Supervise {
        #[arg(value_parser = clap::builder::PossibleValuesParser::new([
            clap::builder::PossibleValue::new("on"),
            clap::builder::PossibleValue::new("off"),
            clap::builder::PossibleValue::new("orchestrator").alias("session"),
        ]))]
        mode: Option<String>,
        /// With `orchestrator`: open it in the TUI.
        #[arg(long)]
        attach: bool,
    },
    /// Raise a toast on every open `valk`, with a sound if you ask for one. With none
    /// open, it is a desktop notification (and the sound) from this process.
    Notify {
        /// What to say.
        text: String,
        /// A ping to go with it: `request` for something that needs you, `done` for
        /// something that finished. Silent without.
        #[arg(long, value_parser = ["request", "done"])]
        sound: Option<String>,
    },
    #[command(subcommand)]
    Bench(bench::BenchCmd),
}

#[derive(Subcommand)]
enum RemoteCmd {
    /// List your hosts, with the local address each one's web app gets.
    Ls,
    /// Remember a host, for the desktop app's host list and a port of its own.
    Add { host: String },
    /// Forget a host.
    Rm { host: String },
    /// Open a host's web app in this machine's browser, paired: its `valk web`
    /// (started there if need be) on a local port of its own, through SSH, until
    /// Ctrl-C.
    Web { host: String },
}

#[derive(Subcommand)]
enum WebCmd {
    /// Wait until the daemon's web server answers, and print where it listens.
    /// Exits 1, saying why, when it's off or can't start. The desktop app and
    /// `valk remote web` run it.
    Up,
    /// Show a new pairing QR code, and a short code to type, for the running server.
    Pair,
    /// Open the web app in this machine's browser, paired.
    Open {
        /// Print the pairing link instead of opening it (`valk remote web` on
        /// another machine reads it).
        #[arg(long)]
        print: bool,
    },
    /// List paired devices.
    Devices,
    /// Unpair a device by name, or `all`.
    Revoke { name: String },
    /// Say whether what listens on the address is your own web server: it has to
    /// read a file only you can. The desktop app checks this before it trusts
    /// the port. Exits 0 when it is.
    Check,
    /// Print where your latest `valk web` said it listens (`valk remote web` on
    /// another machine reads it). Exits 1 when none has.
    Address,
    /// Whether the daemon keeps the web app running on this machine (on by
    /// default). `on` or `off` sets it.
    Server {
        #[arg(value_parser = ["on", "off"])]
        state: Option<String>,
    },
}

#[derive(Subcommand)]
enum SetupCmd {
    /// Add `v` as a short name for `valk`, beside it on your PATH. Only when nothing
    /// else on your PATH is called `v`.
    Alias {
        /// Print what it would do instead.
        #[arg(long)]
        dry_run: bool,
        /// Remove the `v` instead.
        #[arg(long)]
        remove: bool,
    },
    /// Add Valkyrie's hooks to ~/.codex/hooks.json (then trust them once with /hooks).
    Codex {
        /// Print the resulting hooks.json instead of writing it.
        #[arg(long)]
        dry_run: bool,
        /// Remove Valkyrie's hooks instead.
        #[arg(long)]
        remove: bool,
        /// The valk binary the hooks run (default: this one).
        #[arg(long)]
        exe: Option<PathBuf>,
    },
    /// Write Valkyrie's hooks for GitHub Copilot CLI to ~/.copilot/hooks/valkyrie.json
    /// ($COPILOT_HOME/hooks/ when that's set). Restart copilot to load them.
    Copilot {
        /// Print the hooks file instead of writing it.
        #[arg(long)]
        dry_run: bool,
        /// Delete Valkyrie's hooks file instead.
        #[arg(long)]
        remove: bool,
        /// The valk binary the hooks run (default: this one).
        #[arg(long)]
        exe: Option<PathBuf>,
    },
    /// Add Valkyrie's hooks to Claude Code's own settings (~/.claude/settings.json),
    /// so a `claude` typed in any Valkyrie session gets the project's decisions and
    /// is watched like one Valkyrie started. `valk` does this itself while Context is on.
    /// Also installs the `/valk-tutor` skill (~/.claude/skills/valk-tutor), which
    /// teaches Valkyrie as `valk tutor` does.
    Claude {
        /// Print the resulting settings.json instead of writing it.
        #[arg(long)]
        dry_run: bool,
        /// Remove Valkyrie's hooks instead.
        #[arg(long)]
        remove: bool,
        /// The valk binary the hooks run (default: this one).
        #[arg(long)]
        exe: Option<PathBuf>,
    },
    /// Run the daemon as a boot service, so scheduled jobs run without a login:
    /// a systemd user unit (with linger) on Linux, a LaunchAgent on macOS. It
    /// gets this shell's PATH, without what only this session added, so jobs
    /// find claude, python and the rest. A daemon already running is left
    /// alone; it says how to switch over.
    Service {
        /// Print the service file and what it would run, and change nothing.
        #[arg(long)]
        print: bool,
        /// Turn the service off and delete its file. A daemon it's running
        /// keeps running.
        #[arg(long)]
        uninstall: bool,
        /// Replace a service file valk didn't write.
        #[arg(long, conflicts_with = "uninstall")]
        force: bool,
    },
    /// Retired: the daemon runs the web app itself, so this runs
    /// `valk web`. `--remove` takes away a service an older valk set up, which
    /// the daemon also does by itself.
    #[command(hide = true)]
    Web {
        /// Ignored: the web server page in Settings sets the address.
        #[arg(long, hide = true)]
        listen: Option<std::net::SocketAddr>,
        /// Ignored, as `--listen`.
        #[arg(long, hide = true)]
        url: Option<String>,
        /// As an older desktop app asks: `valk web up`.
        #[arg(long)]
        local: bool,
        /// Ignored: there's no service file to write.
        #[arg(long, hide = true)]
        exe: Option<PathBuf>,
        /// With `--remove`: say what it would remove.
        #[arg(long)]
        dry_run: bool,
        /// Stop the old service and remove it.
        #[arg(long)]
        remove: bool,
    },
}

/// `valk … | head -1`: once the reader is gone, `println!` panics with "failed
/// printing to stdout: Broken pipe", since Rust ignores SIGPIPE. End the way `cat`
/// does instead, killed by SIGPIPE, with nothing on stderr. Restoring SIGPIPE up
/// front would do it too, but would also kill the daemon on a dead client's socket
/// and turn a client's "daemon went away" error into a silent exit.
#[cfg(unix)]
fn die_quietly_on_closed_stdout() {
    let default = std::panic::take_hook();
    let epipe = format!(
        "failed printing to stdout: {}",
        std::io::Error::from_raw_os_error(libc::EPIPE)
    );
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| info.payload().downcast_ref::<&str>().copied());
        if message == Some(epipe.as_str()) {
            // SAFETY: plain libc calls; the process is ending either way.
            unsafe {
                libc::signal(libc::SIGPIPE, libc::SIG_DFL);
                libc::raise(libc::SIGPIPE);
            }
        }
        default(info);
    }));
}

fn main() -> Result<()> {
    #[cfg(unix)]
    die_quietly_on_closed_stdout();
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        // A hook must never print or exit nonzero (exit 2 blocks the agent), even
        // when its arguments or environment don't parse. It still reads its input,
        // or the agent writing it can hit EPIPE.
        Err(_) if std::env::args().any(|a| a == "hook" || a == "context-hook") => {
            hook::drain();
            return Ok(());
        }
        // Nor may the status line stop drawing the user's own.
        // Only as the settings run it, and not when asked for help.
        Err(e)
            if std::env::args().nth(1).as_deref() == Some("statusline")
                && !matches!(
                    e.kind(),
                    clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
                ) =>
        {
            let args: Vec<String> = std::env::args().collect();
            let then = args
                .iter()
                .position(|a| a == "--then")
                .and_then(|i| args.get(i + 1));
            statusline::run(
                &valkyrie_proto::default_socket_path(),
                then.map(String::as_str),
            )
        }
        Err(e) => e.exit(),
    };
    // Hooks report to the daemon that owns VALK_SESSION, which VALK_SOCKET names,
    // even from an elevated agent in an ordinary tab.
    if let Some(Cmd::Hook { agent, ambient }) = &cli.cmd {
        let socket = cli
            .socket
            .unwrap_or_else(valkyrie_proto::default_socket_path);
        hook::run(agent, &socket, *ambient);
        return Ok(());
    }
    if let Some(Cmd::ContextHook {
        agent,
        ambient,
        with_skill,
    }) = &cli.cmd
    {
        context::hook(agent, *ambient, *with_skill);
        return Ok(());
    }
    if let Some(Cmd::Statusline { then }) = &cli.cmd {
        let socket = cli
            .socket
            .unwrap_or_else(valkyrie_proto::default_socket_path);
        statusline::run(&socket, then.as_deref());
    }
    stats::record_cli();
    if let Some(host) = cli.remote {
        if cli.chat {
            valkyrie_tui::open_on_new_chat();
        }
        let host = valkyrie_proto::remote::Host::parse(&host)?;
        return tokio::runtime::Runtime::new()?.block_on(run_remote(cli.cmd, host));
    }
    let socket = valkyrie_proto::daemon_socket(cli.socket);
    tokio::runtime::Runtime::new()?.block_on(run(cli.cmd, socket))
}

/// The other machine `--remote` reaches, once its proxy listens.
#[cfg(unix)]
static REMOTE: std::sync::OnceLock<remote::Handle> = std::sync::OnceLock::new();

/// `valk --remote HOST …`: the command, against HOST's daemon through a proxy
/// socket (`remote::Proxy`). Only the TUI and the session commands: the rest
/// read or write this machine's disk (a repo, settings, the docs folder).
#[cfg(unix)]
async fn run_remote(cmd: Option<Cmd>, host: valkyrie_proto::remote::Host) -> Result<()> {
    match &cmd {
        None
        | Some(
            Cmd::Attach { .. }
            | Cmd::Ls
            | Cmd::New { .. }
            | Cmd::Kill { .. }
            | Cmd::Rename { .. }
            | Cmd::Send { .. }
            | Cmd::Dump { .. },
        ) => {}
        Some(_) => bail!(
            "--remote runs the TUI, ls, new, kill, rename, send and dump; for anything \
             else, `ssh {host} valk …`"
        ),
    }
    let agent = remote::local_agent().await;
    let proxy = remote::Proxy::start(host.clone(), agent)?;
    let _ = REMOTE.set(proxy.handle());
    valkyrie_tui::set_remote(host.to_string());
    let socket = proxy.socket.clone();
    // The proxy lives as long as the command: its socket goes with it.
    let result = run(cmd, socket).await;
    drop(proxy);
    result
}

#[cfg(windows)]
async fn run_remote(_: Option<Cmd>, host: valkyrie_proto::remote::Host) -> Result<()> {
    bail!("--remote isn't on Windows yet; `ssh -t {host} valk` does the same in a terminal")
}

/// Whether this process reaches another machine (`--remote`).
fn is_remote() -> bool {
    #[cfg(unix)]
    return REMOTE.get().is_some();
    #[cfg(windows)]
    false
}

async fn run(cmd: Option<Cmd>, socket: PathBuf) -> Result<()> {
    // Context changes reach the daemon, which keeps its own machine's hook.
    valkyrie_daemon::on_context_change(hook::sync_claude);
    valkyrie_daemon::doctor::outside(doctor::outside);
    valkyrie_tui::on_update_check(update::newer_release);
    valkyrie_tui::on_probe_hosts(valkyrie_web::probe::probe_hosts);
    valkyrie_tui::on_follow_hosts(valkyrie_web::farwatch::follow_hosts);
    valkyrie_tui::on_add_device(|| {
        valkyrie_web::store()
            .and_then(|store| store.new_short_code(None))
            .map(|short| short.code)
            .map_err(|e| format!("{e:#}"))
    });
    match cmd {
        Some(Cmd::Daemon {
            handoff_check: true,
            ..
        }) => {
            let mut json = Vec::new();
            std::io::Read::read_to_end(&mut std::io::stdin(), &mut json)?;
            valkyrie_daemon::check_handoff(&json)?;
            println!("{}", valkyrie_daemon::HANDOFF_VERSION);
            Ok(())
        }
        Some(Cmd::Daemon {
            resume_fd,
            dev,
            web,
            service,
            ..
        }) => {
            init_logging();
            let exe = std::env::current_exe()?;
            let state = valkyrie_proto::state_dir();
            // Also after an upgrade: the binary the hook runs may be a new one.
            hook::sync_claude(valkyrie_tui::context_enabled());
            // One daemon per machine on a state dir (backlog #297). An upgrade's new
            // image takes the claim the old one handed over (#509), before anything
            // below spawns a process that could inherit it; it already has the
            // sessions, so it serves them even without the claim.
            #[cfg(not(unix))]
            let _ = service;
            #[cfg(unix)]
            let _claim = match resume_fd {
                Some(fd) => valkyrie_daemon::resume_claim(fd, &state, &socket),
                None => match valkyrie_daemon::claim(&state, &socket) {
                    Ok(claim) => Some(claim),
                    Err(e) if service && e.is::<valkyrie_daemon::Claimed>() => {
                        eprintln!("{e}; the service stops here");
                        return Ok(());
                    }
                    Err(e) => return Err(e),
                },
            };
            // An upgrade's new image isn't given its flags again: the handoff has them.
            #[cfg(unix)]
            let (dev, web) = resume_fd.map_or((dev, web), valkyrie_daemon::resume_flags);
            if let Some(mode) = autoweb::mode(&socket, dev, web) {
                autoweb::starting(&mode);
                tokio::spawn(autoweb::keep(exe.clone(), socket.clone(), mode));
            }
            // Only the daemon serving this machine follows main (#377), never a
            // test's or a verify run's.
            if !dev && socket == valkyrie_proto::default_socket_path() {
                tokio::spawn(follow::keep(exe.clone(), socket.clone()));
            }
            match resume_fd {
                #[cfg(unix)]
                Some(fd) => valkyrie_daemon::resume(fd, &state, &exe).await,
                #[cfg(windows)]
                Some(_) => bail!("Windows upgrades restart the daemon; there is no handoff"),
                None => valkyrie_daemon::run(&socket, &state, &exe, dev).await,
            }
        }
        Some(Cmd::Upgrade {
            exe,
            local,
            check,
            tag,
            edge,
            stable,
        }) => {
            let channel = match (edge, stable) {
                (true, _) => Some(update::Channel::Edge),
                (_, true) => Some(update::Channel::Stable),
                _ => None,
            };
            let next = match exe {
                Some(exe) => update::Next::Handoff(Some(exe)),
                None if local => update::Next::Handoff(None),
                None => update::update(check, tag.as_deref(), channel)?,
            };
            match next {
                update::Next::Stop => Ok(()),
                // A daemon on another protocol or binary runs an older valk; on
                // this one, a handoff would only cost a replay (a restart, on
                // Windows). The protocol alone can match across releases.
                update::Next::Current => match Client::connect(&socket).await {
                    Ok((client, _)) => {
                        let daemon = client.hello_info().await?;
                        if daemon.protocol != valkyrie_proto::PROTOCOL || daemon.other_build() {
                            upgrade(&socket, None).await
                        } else {
                            Ok(())
                        }
                    }
                    _ => Ok(()),
                },
                update::Next::Handoff(Some(new)) if !local => {
                    if Client::connect(&socket).await.is_ok() {
                        upgrade(&socket, Some(new.clone())).await?;
                    } else {
                        println!("no daemon running; the next valk command starts one");
                    }
                    update::activate(&new)
                }
                update::Next::Handoff(exe) => upgrade(&socket, exe).await,
            }
        }
        None => {
            require_tty()?;
            let (client, pushes) = connect(&socket).await?;
            valkyrie_tui::run(client, pushes, None, socket).await
        }
        Some(Cmd::Attach { session }) => {
            require_tty()?;
            let (client, pushes) = connect(&socket).await?;
            valkyrie_tui::run(client, pushes, session, socket).await
        }
        Some(Cmd::New {
            cwd,
            name,
            attach,
            worktree,
            profile,
            unattended,
            push,
            command,
        }) => {
            let unattended = unattended.map(|job| valkyrie_proto::Unattended {
                job,
                job_name: None,
                push: push.unwrap_or_default(),
                ..Default::default()
            });
            // Check before spawning so a failed attach can't leave a stray session behind.
            if attach {
                require_tty()?;
            }
            let (client, pushes) = connect(&socket).await?;
            // A terminal without a real size (`ssh host valk new …`, scripts)
            // reports 0×0; the first attach resizes the session anyway.
            let size = valkyrie_tui::session_size()
                .ok()
                .filter(|s| s.cols >= 20 && s.rows >= 4)
                .unwrap_or(Size {
                    cols: 120,
                    rows: 40,
                });
            // On another machine a directory is its path there, and none is its
            // daemon's default.
            let cwd = match cwd {
                // Relative to what? Not this shell's directory, nor the daemon's.
                Some(dir) if is_remote() && dir.is_relative() => {
                    bail!(
                        "--cwd on another machine is a full path there, not {}",
                        dir.display()
                    )
                }
                Some(dir) if is_remote() => Some(dir),
                Some(dir) => Some(valkyrie_proto::canonical(&dir)?),
                None if is_remote() => None,
                None => Some(std::env::current_dir()?),
            };
            // Before the spawn: an image program asks for the cell size at startup.
            if let Some((width, height)) = valkyrie_tui::cell_pixels() {
                let _ = client.cell_pixels(None, width, height);
            }
            let info = client
                .spawn(SpawnSpec {
                    command,
                    cwd,
                    name,
                    size,
                    // This login's agent socket and display mean nothing there.
                    env: if is_remote() {
                        Vec::new()
                    } else {
                        valkyrie_proto::login_env()
                    },
                    worktree,
                    hidden: false,
                    profile,
                    unattended,
                    kind: Default::default(),
                    origin: None,
                })
                .await?;
            if attach {
                valkyrie_tui::run(client, pushes, Some(info.id), socket).await
            } else {
                println!("{}", info.id);
                Ok(())
            }
        }
        Some(Cmd::Ls) => {
            let (client, _) = connect(&socket).await?;
            for s in client.list().await? {
                let state = match s.exited {
                    None => s.stands().label(s.status.state).to_string(),
                    Some(Some(code)) => format!("exited {code}"),
                    Some(None) => "exited".into(),
                };
                // On one line: a backlog launch's argument is a whole brief.
                let command = s
                    .command
                    .join(" ")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                let command = match command.char_indices().nth(60) {
                    Some((cut, _)) => format!("{}…", &command[..cut]),
                    None => command,
                };
                println!(
                    "{:>3}  {:<14} {:<7} {:<13} {}  {}",
                    s.id,
                    s.name,
                    s.status.agent,
                    state,
                    command,
                    s.cwd.display()
                );
                if let Some(summary) = &s.status.summary {
                    match s.status.resets_at.filter(|_| s.exited.is_none()) {
                        Some(at) => println!("     {summary} · resets {}", local_time(at)),
                        None => println!("     {summary}"),
                    }
                }
                if let Some(report) = &s.report {
                    println!("     ▸ {report}");
                }
            }
            Ok(())
        }
        Some(Cmd::Web {
            listen,
            url,
            managed,
            host_port,
            action,
        }) => match action {
            None if !managed => {
                if listen.is_some() || url.is_some() {
                    bail!(
                        "`valk web` no longer runs a server by hand: the daemon runs it \
                         (ADR-0023). Set its address on the web server page in Settings, \
                         or `web_listen` and `web_url` in settings.toml"
                    );
                }
                let client = connect(&socket).await?.0;
                autoweb::front_door(&client).await
            }
            None => {
                let listen = listen.unwrap_or(autoweb::LISTEN);
                init_logging();
                // Now, while it names this binary: an upgrade renames a new one over it.
                let exe = std::env::current_exe();
                valkyrie_proto::binary_id();
                // Set across the restart below, for the log to say so.
                let restarted = std::env::var_os(WEB_RESTARTED).is_some();
                // The daemon must be up, and speak this protocol, before phones arrive.
                let (client, _) = connect(&socket).await?;
                drop(client);
                let result = valkyrie_web::run(valkyrie_web::Options {
                    listen,
                    socket,
                    url,
                    restarted,
                    managed,
                    host_port,
                })
                .await;
                // Upgraded: carry on as the daemon's binary (else this one's
                // replacement), which serves the new app.
                #[cfg(unix)]
                if let Err(e) = &result
                    && let Some(upgraded) = e.downcast_ref::<valkyrie_web::Upgraded>()
                    && let Some(exe) = upgraded.daemon.follow(exe.ok())
                {
                    use std::os::unix::process::CommandExt;
                    let failed = std::process::Command::new(&exe)
                        .args(std::env::args_os().skip(1))
                        .env(WEB_RESTARTED, "1")
                        .exec();
                    bail!("{e}; restarting as {} failed: {failed}", exe.display());
                }
                #[cfg(windows)]
                let _ = exe;
                result
            }
            Some(WebCmd::Up) => {
                let client = connect(&socket).await?.0;
                println!("{}", autoweb::up(&client).await?.listen);
                Ok(())
            }
            Some(WebCmd::Pair) => {
                // A paired device can accept decisions; an agent mustn't pair one.
                let client = connect(&socket).await?.0;
                client.vouch("pairing a phone").await?;
                let state = client.web_server_config(None, None, None).await?;
                let listen = listen.unwrap_or(state.listen.parse()?);
                let url = url.or(state.url).unwrap_or(state.default_url);
                let url = valkyrie_web::public_url(Some(url), listen);
                valkyrie_web::print_pairing(&valkyrie_web::store()?, &url, true)
            }
            Some(WebCmd::Open { print }) => {
                connect(&socket)
                    .await?
                    .0
                    .vouch("pairing this browser")
                    .await?;
                let listen = listen.unwrap_or_else(|| autoweb::Place::now().listen);
                open_web(&valkyrie_web::store()?, listen, print)
            }
            Some(WebCmd::Devices) => {
                for d in valkyrie_web::store()?.devices() {
                    let by = d.added_by.as_deref().unwrap_or("this machine");
                    // A watch link only reads this host's notices, for another
                    // machine's pushes.
                    let what = match d.scope {
                        valkyrie_web::auth::Scope::Watch => "watch link",
                        valkyrie_web::auth::Scope::Full => "paired",
                    };
                    println!("{}  ({what} {}, added by {by})", d.name, d.created_unix);
                }
                Ok(())
            }
            Some(WebCmd::Revoke { name }) => {
                let n = valkyrie_web::store()?.revoke(&name)?;
                println!("unpaired {n} device(s)");
                Ok(())
            }
            Some(WebCmd::Address) => match valkyrie_web::listening() {
                Some(addr) => {
                    println!("{addr}");
                    Ok(())
                }
                None => bail!("no valk web has said where it listens"),
            },
            Some(WebCmd::Server { state }) => {
                let client = connect(&socket).await?.0;
                let on = client.web_server(state.map(|s| s == "on")).await?;
                let place = autoweb::Place::now();
                let addr = place.listen;
                let how = if on != "on" {
                    "the daemon doesn't run the web app".into()
                } else if service::installed().is_some() {
                    format!(
                        "an old `{}` service runs the web app until the daemon removes it",
                        service::DEFAULT_NAME
                    )
                } else {
                    let reach = if addr.ip().is_loopback() {
                        "this machine only".to_string()
                    } else {
                        format!("reachable beyond this machine (web_listen = {addr})")
                    };
                    let url = place
                        .url
                        .map(|u| format!(", opened as {u}"))
                        .unwrap_or_default();
                    format!("the daemon keeps the web app running on http://{addr}, {reach}{url}")
                };
                println!("{on}: {how}");
                Ok(())
            }
            Some(WebCmd::Check) => {
                use valkyrie_web::proof::Local;
                let listen = listen.unwrap_or_else(|| autoweb::Place::now().listen);
                match valkyrie_web::proof::check(listen).await? {
                    Local::Ours => {
                        println!("{listen} is your valk web");
                        Ok(())
                    }
                    Local::Stranger => bail!(
                        "something answers on {listen}, and it isn't your valk web \
                         (or it's one from before this check: restart it)"
                    ),
                    Local::Nothing => bail!("nothing listens on {listen}"),
                }
            }
        },
        Some(Cmd::Bridge { .. }) => remote::bridge(&socket).await,
        Some(Cmd::Remote(cmd)) => {
            use valkyrie_proto::remote::Host;
            match cmd {
                RemoteCmd::Ls => remote::list(),
                RemoteCmd::Add { host } => remote::add(&Host::parse(&host)?),
                RemoteCmd::Rm { host } => remote::remove(&Host::parse(&host)?),
                RemoteCmd::Web { host } => {
                    let host = Host::parse(&host)?;
                    // The other machine sees only `sshd`; this one knows who asks.
                    connect(&socket)
                        .await?
                        .0
                        .vouch("pairing a browser with another machine")
                        .await?;
                    remote::web(&host).await
                }
            }
        }
        Some(Cmd::Kill { session }) => connect(&socket).await?.0.kill(session).await,
        Some(Cmd::Rename { session, name }) => {
            connect(&socket).await?.0.rename(session, name).await
        }
        Some(Cmd::Status {
            text,
            ttl,
            clear,
            session,
        }) => {
            let session = session.or_else(pane::me).context(
                "not in a Valkyrie session: say which with --session (`valk ls` lists them)",
            )?;
            let text = if clear { None } else { text };
            connect(&socket).await?.0.report(session, text, ttl).await
        }
        Some(Cmd::Untangle { why, session }) => {
            let session = session.or_else(pane::me).context(
                "not in a Valkyrie session: say which with --session (`valk ls` lists them)",
            )?;
            println!(
                "{}",
                connect(&socket).await?.0.untangle(session, why).await?
            );
            Ok(())
        }
        Some(Cmd::Show {
            what,
            label,
            session,
        }) => {
            let session = session.or_else(pane::me).context(
                "not in a Valkyrie session: say which with --session (`valk ls` lists them)",
            )?;
            if label.is_some() && what.len() > 1 {
                anyhow::bail!("--label names one: show them one at a time to name each");
            }
            let label = label.unwrap_or_default();
            let show = what.iter().map(|w| shown::new_picture(w, &label));
            let show = show.collect::<Result<Vec<_>>>()?;
            println!(
                "{}",
                shown::show(&connect(&socket).await?.0, session, show).await?
            );
            Ok(())
        }
        Some(Cmd::Wrap {
            stage,
            done,
            left,
            you,
            next,
            clear,
            session,
        }) => {
            let session = session.or_else(pane::me).context(
                "not in a Valkyrie session: say which with --session (`valk ls` lists them)",
            )?;
            let wrap = (!clear).then_some(valkyrie_proto::Wrap {
                stage,
                done,
                left,
                you,
                next,
                ..Default::default()
            });
            if wrap.as_ref().is_some_and(valkyrie_proto::Wrap::is_empty) {
                anyhow::bail!(
                    "say something: --done, --left, --you, --next or --stage (or --clear)"
                );
            }
            connect(&socket).await?.0.wrap(session, wrap).await
        }
        Some(Cmd::Verdict { answer, text }) => {
            let text = match text.as_str() {
                "-" => std::io::read_to_string(std::io::stdin())?,
                _ => text,
            };
            let client = connect(&socket).await?.0;
            let said = client.review_verdict(answer == Answer::Pass, text).await?;
            println!("{said}");
            Ok(())
        }
        Some(Cmd::Dump { session }) => {
            print!("{}", connect(&socket).await?.0.dump(session).await?);
            Ok(())
        }
        Some(Cmd::Send { session, text }) => {
            let client = connect(&socket).await?.0;
            type_keys(&client, session, unescape(&text)?).await
        }
        Some(Cmd::Pane { action }) => pane::run(&connect(&socket).await?.0, action).await,
        Some(Cmd::Hook { .. } | Cmd::ContextHook { .. } | Cmd::Statusline { .. }) => {
            unreachable!("handled before the runtime starts")
        }
        Some(Cmd::Decide {
            title,
            body,
            kind,
            propose,
            supersedes,
            review_in,
            user,
            scope,
        }) => {
            let client = connect(&socket).await?.0;
            let args = context::Decide {
                title,
                body,
                kind,
                propose,
                supersedes,
                review_in,
                user,
                scope,
            };
            context::decide(&client, args).await
        }
        Some(Cmd::Handoff {
            session,
            to,
            attach,
            cwd,
            no_summary,
        }) => {
            if attach {
                require_tty()?;
            }
            let (client, pushes) = connect(&socket).await?;
            let (text, from) = context::handoff(&client, session, !no_summary).await?;
            let Some(agent) = to else {
                print!("{text}");
                return Ok(());
            };
            let cwd = match cwd {
                Some(dir) => valkyrie_proto::canonical(&dir)?,
                None => from.cwd.clone(),
            };
            // A chat moves through the daemon (backlog #497): its summary is
            // its own agent's, on its own account, and both ends get the link.
            if from.kind.is_chat() {
                let summary = context::chat_summary(&client, session, !no_summary).await?;
                let info = client
                    .move_chat(
                        session,
                        valkyrie_proto::ChatMoveTo {
                            cwd,
                            agent,
                            model: String::new(),
                            profile: None,
                            summary,
                            transcript: true,
                            size: Size {
                                cols: 120,
                                rows: 40,
                            },
                        },
                    )
                    .await?;
                return if attach {
                    valkyrie_tui::run(client, pushes, Some(info.id), socket).await
                } else {
                    println!("{}", info.id);
                    Ok(())
                };
            }
            // In a private file, not on the command line, where every local user
            // could read it (ps) and the session lists would show it.
            let file = context::save_handoff(&text, session)?;
            let first = format!(
                "Read the handoff in {} and carry on that work.",
                file.display()
            );
            let info = client
                .spawn(SpawnSpec {
                    command: valkyrie_proto::agent::brief_command(&agent, "", first),
                    cwd: Some(cwd),
                    name: None,
                    size: Size {
                        cols: 120,
                        rows: 40,
                    },
                    env: valkyrie_proto::login_env(),
                    worktree: None,
                    hidden: false,
                    ..Default::default()
                })
                .await?;
            if attach {
                valkyrie_tui::run(client, pushes, Some(info.id), socket).await
            } else {
                println!("{}", info.id);
                Ok(())
            }
        }
        Some(Cmd::Mcp) => mcp::serve(connect(&socket).await?.0).await,
        Some(Cmd::Todo { action }) => {
            if matches!(
                action,
                Some(
                    todo::TodoCmd::Launch { attach: true, .. }
                        | todo::TodoCmd::Refine { attach: true, .. }
                )
            ) {
                require_tty()?;
            }
            let (client, mut pushes) = connect(&socket).await?;
            match todo::run(&client, &mut pushes, &socket, action).await? {
                Some(info) => valkyrie_tui::run(client, pushes, Some(info.id), socket).await,
                None => Ok(()),
            }
        }
        Some(Cmd::Jobs { action }) => jobs::run(&connect(&socket).await?.0, action).await,
        Some(Cmd::Wiki { action }) => {
            let action = action.unwrap_or(wiki::WikiCmd::List);
            if wiki::run_local(&action)?.is_some() {
                return Ok(());
            }
            let wiki::WikiCmd::Explore {
                stale,
                agent,
                print,
                attach,
            } = action
            else {
                unreachable!("run_local handles the rest");
            };
            let (root, brief) = wiki::explore_brief(stale)?;
            if print {
                print!("{brief}");
                return Ok(());
            }
            if attach {
                require_tty()?;
            }
            let (client, pushes) = connect(&socket).await?;
            let info = wiki::explore(&client, root, stale, agent).await?;
            if attach {
                valkyrie_tui::run(client, pushes, Some(info.id), socket).await
            } else {
                println!("{}", info.id);
                Ok(())
            }
        }
        Some(Cmd::Tutor {
            agent,
            print,
            detach,
        }) => {
            if print {
                print!(
                    "{}",
                    valkyrie_context::tutor::brief(&valkyrie_context::valk_command())
                );
                return Ok(());
            }
            let attach = !detach && require_tty().is_ok();
            let (client, pushes) = connect(&socket).await?;
            let size = valkyrie_tui::session_size().unwrap_or(Size {
                cols: 120,
                rows: 40,
            });
            let info = client
                .tutor(agent, size, valkyrie_proto::login_env())
                .await?;
            if attach {
                valkyrie_tui::run(client, pushes, Some(info.id), socket).await
            } else {
                println!("{}", info.id);
                Ok(())
            }
        }
        Some(Cmd::Doc(cmd)) => doc::run(&connect(&socket).await?.0, cmd).await,
        Some(Cmd::Notes {
            action: sessions::NotesCmd::Search { words },
        }) => sessions::search_sessions(&words),
        Some(Cmd::Sessions { action }) => {
            let action = action.unwrap_or(sessions::SessionsCmd::Recent {
                limit: 20,
                json: false,
            });
            match action {
                sessions::SessionsCmd::Search { words } => sessions::search_sessions(&words),
                sessions::SessionsCmd::Forget { moment } => {
                    let client = connect(&socket).await?.0;
                    let t = client
                        .forget_label(std::env::current_dir()?, moment)
                        .await?;
                    println!(
                        "forgot the lesson on moment {}; the retro won't write it again",
                        valkyrie_proto::Label::moment_ref(&t.conversation, &t.call)
                    );
                    Ok(())
                }
                sessions::SessionsCmd::Recent { limit, json } => {
                    let client = connect(&socket).await?.0;
                    let mut sessions = client.history().await?;
                    sessions.truncate(limit);
                    if json {
                        println!("{}", serde_json::to_string_pretty(&sessions)?);
                    } else {
                        let tz = jiff::tz::TimeZone::system();
                        print!("{}", sessions::recent_text(&sessions, &tz));
                    }
                    Ok(())
                }
                sessions::SessionsCmd::Resume { which, attach } => {
                    if attach {
                        require_tty()?;
                    }
                    let (client, pushes) = connect(&socket).await?;
                    let sessions = client.history().await?;
                    let key = sessions::pick(&sessions, &which)?;
                    let size = valkyrie_tui::session_size()
                        .ok()
                        .filter(|s| s.cols >= 20 && s.rows >= 4)
                        .unwrap_or(Size {
                            cols: 120,
                            rows: 40,
                        });
                    let info = client.resume(key, size).await?;
                    if attach {
                        valkyrie_tui::run(client, pushes, Some(info.id), socket).await
                    } else {
                        println!("{}", info.id);
                        Ok(())
                    }
                }
            }
        }
        Some(Cmd::Doctor(cmd)) => doctor::run(&socket, cmd).await,
        Some(Cmd::Worktree(cmd)) => worktree::run(&socket, cmd).await,
        Some(Cmd::Decisions { all, user, action }) => {
            context::decisions(&connect(&socket).await?.0, all, user, action).await
        }
        Some(Cmd::Setup(SetupCmd::Alias { dry_run, remove })) => alias::run(remove, dry_run),
        Some(Cmd::Setup(SetupCmd::Service {
            print,
            uninstall,
            force,
        })) => {
            let opts = daemon_service::Opts {
                print,
                uninstall,
                force,
            };
            daemon_service::run(&socket, opts).await
        }
        Some(Cmd::Setup(SetupCmd::Codex {
            dry_run,
            remove,
            exe,
        })) => {
            let exe = match exe {
                Some(exe) => std::path::absolute(exe)?,
                None => std::env::current_exe()?,
            };
            hook::setup_codex(&exe, &hook::codex_hooks_path(), remove, dry_run)
        }
        Some(Cmd::Setup(SetupCmd::Copilot {
            dry_run,
            remove,
            exe,
        })) => {
            let exe = match exe {
                Some(exe) => std::path::absolute(exe)?,
                None => std::env::current_exe()?,
            };
            hook::setup_copilot(&exe, &hook::copilot_hooks_path(), remove, dry_run)
        }
        Some(Cmd::Setup(SetupCmd::Claude {
            dry_run,
            remove,
            exe,
        })) => {
            let exe = match exe {
                Some(exe) => std::path::absolute(exe)?,
                None => std::env::current_exe()?,
            };
            let settings = hook::claude_settings_path();
            hook::setup_claude(&exe, &settings, remove, dry_run, false)?;
            let valk = match std::env::current_exe().is_ok_and(|me| me == exe) {
                true => valkyrie_context::valk_command(),
                false => exe.to_string_lossy().into_owned(),
            };
            hook::setup_tutor_skill(&valk, &settings.with_file_name("skills"), remove, dry_run)
        }
        Some(Cmd::Setup(SetupCmd::Web {
            local,
            dry_run,
            remove,
            ..
        })) => {
            if remove {
                let Some(unit) = service::installed() else {
                    println!("{} isn't installed", service::DEFAULT_NAME);
                    return Ok(());
                };
                if dry_run {
                    println!(
                        "would stop {} and delete {}",
                        service::DEFAULT_NAME,
                        unit.file.display()
                    );
                    return Ok(());
                }
                connect(&socket)
                    .await?
                    .0
                    .vouch("removing the web app's service")
                    .await?;
                service::retire(&unit)?;
                println!("removed {}", unit.file.display());
                return Ok(());
            }
            eprintln!(
                "`valk setup web` is retired: the daemon runs the web app (ADR-0023). \
                 `valk web` shows where, and pairs a phone"
            );
            let client = connect(&socket).await?.0;
            if local {
                // An older desktop app's way of asking for `valk web up`.
                autoweb::up(&client).await.map(drop)
            } else {
                autoweb::front_door(&client).await
            }
        }
        Some(Cmd::Render {
            file,
            cols,
            rows,
            upto,
        }) => {
            print!("{}", tools::render(&file, Size { cols, rows }, upto)?);
            Ok(())
        }
        Some(Cmd::Replay { events, labels }) => {
            print!("{}", tools::replay_report(&events, labels.as_deref())?);
            Ok(())
        }
        Some(Cmd::Pings {
            days,
            repo,
            json,
            repeats,
        }) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis() as u64;
            let since = now.saturating_sub(days.saturating_mul(86_400_000));
            let dir = valkyrie_proto::state_dir().join("sessions");
            // With --repeats, earlier sessions' answers may predate the window.
            let from = match repeats {
                true => since.saturating_sub(pings::REPEAT_LOOKBACK_DAYS * 86_400_000),
                false => since,
            };
            let pool = pings::collect(&dir, from, repo.as_deref())?;
            let at = pool.partition_point(|p| p.t < since);
            let pings = &pool[at..];
            if json {
                let mut out = pings::json(pings, days, since, now);
                if repeats {
                    out["asked_again"] = pings::repeats_json(&pool, since);
                }
                println!("{out}");
            } else {
                print!("{}", pings::report(pings, days, since, now)?);
                if repeats {
                    print!("{}", pings::repeats_report(&pool, since)?);
                }
            }
            Ok(())
        }
        Some(Cmd::Stats { weeks, repo, json }) => {
            let weeks = weeks.clamp(1, 13);
            let now = stats::now_secs();
            let root = stats::root(repo.as_deref())?;
            let input = stats::gather(&root, now, weeks)?;
            let s = stats::compute(&input, now, weeks, &root.to_string_lossy());
            if json {
                println!("{}", stats::json(&s));
            } else {
                print!("{}", stats::report(&s));
            }
            Ok(())
        }
        Some(Cmd::Summary { since, by, json }) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis() as u64;
            let since = since
                .map(|s| {
                    valkyrie_context::digest::parse_since(&s, now, &jiff::tz::TimeZone::system())
                })
                .transpose()?;
            let by = valkyrie_proto::DigestGroup::parse_str(&by).unwrap_or_default();
            let client = connect(&socket).await?.0;
            let digest = client.digest(since, by).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&digest)?);
            } else {
                print!("{}", digest.markdown);
            }
            Ok(())
        }
        Some(Cmd::Search {
            words,
            since,
            repo,
            limit,
            json,
        }) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis() as u64;
            let tz = jiff::tz::TimeZone::system();
            let since = since
                .map(|s| valkyrie_context::digest::parse_since(&s, now, &tz))
                .transpose()?;
            // A path names its repository; anything else is a folder name.
            let repo = repo.map(|r| {
                let path = std::path::Path::new(&r);
                if path.exists() {
                    let root = valkyrie_context::project::root(&std::path::absolute(path)?);
                    if let Some(name) = root.file_name() {
                        return Ok(name.to_string_lossy().into_owned());
                    }
                }
                anyhow::Ok(r)
            });
            let repo = repo.transpose()?;
            let client = connect(&socket).await?.0;
            let results = client
                .search(words.join(" "), since, repo, Some(limit))
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&results)?);
            } else {
                print!("{}", valkyrie_context::search::render(&results, &tz));
            }
            Ok(())
        }
        Some(Cmd::Supervise { mode, attach })
            if matches!(mode.as_deref(), Some("orchestrator" | "session")) =>
        {
            if attach {
                require_tty()?;
            }
            let (client, pushes) = connect(&socket).await?;
            let size = valkyrie_tui::session_size()
                .ok()
                .filter(|s| s.cols >= 20 && s.rows >= 4)
                .unwrap_or(Size {
                    cols: 120,
                    rows: 40,
                });
            let (cwd, env) = match is_remote() {
                // Its daemon's home: this machine's directory means nothing there.
                true => (PathBuf::new(), Vec::new()),
                false => (std::env::current_dir()?, valkyrie_proto::login_env()),
            };
            let info = client.supervisor_session(cwd, size, env).await?;
            if attach {
                valkyrie_tui::run(client, pushes, Some(info.id), socket).await
            } else {
                println!("{}", info.id);
                Ok(())
            }
        }
        Some(Cmd::Supervise { mode, attach }) => {
            if attach {
                bail!("--attach goes with `valk supervise orchestrator`");
            }
            let client = connect(&socket).await?.0;
            let asked = mode.is_none();
            let on = client.supervise(mode.map(|m| m == "on")).await?;
            println!(
                "{on}: {}",
                if on == "on" {
                    "a flagged session offers a step; steps you've made a policy run on their own \
                     while the Context setting is on"
                } else {
                    "flagged sessions show their flag and offer nothing; no step runs on its own"
                }
            );
            if asked {
                print!("{}", second_looks(&std::env::current_dir()?));
            }
            Ok(())
        }
        Some(Cmd::Notify { text, sound }) => {
            use valkyrie_proto::NoticeSound;
            let sound = sound.map(|s| match s.as_str() {
                "request" => NoticeSound::Request,
                _ => NoticeSound::Done,
            });
            // No daemon, or nobody watching: deliver it here.
            let watchers = match connect(&socket).await {
                Ok((client, _)) => client.notify(&text, sound).await?,
                Err(_) => 0,
            };
            if watchers == 0 && !valkyrie_tui::deliver_notice(&text, sound) {
                bail!("no valk is open and nothing here could show it (is notify-send installed?)");
            }
            Ok(())
        }
        Some(Cmd::Bench(cmd)) => bench::run(cmd, &socket).await,
    }
}

/// The TUI reads raw keys from stdin and draws to stdout, so both must be a terminal.
/// `valk web open`: pairs this machine's browser with a fresh code and opens the
/// app in it, on the local address (its own origin, so its own device).
fn open_web(
    store: &valkyrie_web::auth::Store,
    listen: std::net::SocketAddr,
    print: bool,
) -> Result<()> {
    let url = valkyrie_web::local_url(listen);
    let reachable = std::net::TcpStream::connect_timeout(
        &url.trim_start_matches("http://").parse()?,
        std::time::Duration::from_secs(1),
    )
    .is_ok();
    anyhow::ensure!(reachable, "nothing answers at {url}; `valk web` says why");
    let link = valkyrie_web::pairing_link(store, &url)?;
    if print {
        println!("{link}");
        return Ok(());
    }
    let over_ssh =
        std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some();
    if !over_ssh && valkyrie_tui::open_link(&link).is_ok() {
        println!("opened the web app in your browser");
        println!("  (if it didn't open: {link})");
    } else {
        println!("open this in a browser on this machine: {link}");
    }
    println!(
        "  the link works once, for {} minutes; the browser stays paired until `valk web revoke`",
        valkyrie_web::auth::CODE_TTL_SECS / 60
    );
    Ok(())
}

fn require_tty() -> Result<()> {
    use std::io::IsTerminal;
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        bail!("the TUI needs an interactive terminal (stdin and stdout must be a tty)");
    }
    Ok(())
}

/// Connect, starting a background daemon first if none is listening.
/// Hands the running daemon over to `exe` and waits until the new image answers.
/// Deliberately skips the protocol check: the old daemon may speak an older one, and
/// `Hello` and `Upgrade` keep their shape across versions for exactly this.
async fn upgrade(socket: &Path, exe: Option<PathBuf>) -> Result<()> {
    let exe = valkyrie_proto::canonical(&match exe {
        Some(exe) => exe,
        None => std::env::current_exe()?,
    })?;
    let (client, _pushes) = Client::connect(socket).await.with_context(|| {
        format!(
            "no daemon on {}; nothing to upgrade (the next valk command starts one)",
            socket.display()
        )
    })?;
    const PREDATES: &str =
        "the running daemon predates upgrades; restart it once instead (this ends its sessions)";
    let before = client.hello_info().await.context(PREDATES)?;
    anyhow::ensure!(before.protocol >= 3, PREDATES);
    let sessions = client.list().await?.len();
    let following = connected_clients(socket).await.unwrap_or_default();
    client.upgrade(exe.clone()).await?;
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if let Ok((client, _)) = Client::connect(socket).await
            && let Ok(now) = client.hello_info().await
        {
            let log = valkyrie_proto::state_dir().join("daemon.log");
            // Windows has no exec to hand off through: the daemon restarts, and its
            // sessions come back from the restore list.
            #[cfg(windows)]
            {
                anyhow::ensure!(
                    now.boot != before.boot,
                    "the daemon is still the old one; see {}",
                    log.display()
                );
                // Restored ones arrive one by one; give them a moment.
                tokio::time::sleep(Duration::from_millis(500)).await;
                let back = client.list().await?.len();
                println!(
                    "daemon restarted on {} (protocol {}); {back}/{sessions} sessions \
                     back, agents in their conversations, shells in their directories",
                    exe.display(),
                    now.protocol
                );
                left_behind(socket, following, now.protocol).await;
                return Ok(());
            }
            #[cfg(unix)]
            {
                anyhow::ensure!(
                    now.boot == before.boot,
                    "a different daemon answered: the old one went away instead of handing off; see {}",
                    log.display()
                );
                anyhow::ensure!(
                    now.generation > before.generation,
                    "the daemon is still the old one (generation {}); see {}",
                    now.generation,
                    log.display()
                );
                let (protocol, after) = (now.protocol, now.generation);
                let kept = client.list().await?.len();
                println!(
                    "daemon now runs {} (protocol {protocol}, generation {after}); {kept}/{sessions} sessions kept",
                    exe.display()
                );
                left_behind(socket, following, protocol).await;
                return Ok(());
            }
        }
        anyhow::ensure!(
            std::time::Instant::now() < deadline,
            "the daemon did not come back; see {}",
            valkyrie_proto::state_dir().join("daemon.log").display()
        );
    }
}

/// The clients connected to the daemon that say which build they are (the TUI and
/// `valk web`). On a connection of its own: a daemon from before `Clients` hangs up
/// on it.
async fn connected_clients(socket: &Path) -> Option<Vec<ConnectedClient>> {
    let (client, _) = Client::connect(socket).await.ok()?;
    client.clients().await.ok()
}

/// How long `valk upgrade` waits for clients to follow. Debug builds take
/// `VALK_FOLLOW_WAIT_MS`, for tests.
fn follow_wait() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("VALK_FOLLOW_WAIT_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
    {
        return Duration::from_millis(ms);
    }
    Duration::from_secs(10)
}

/// After an upgrade, waits for each client connected before it (by pid, which an
/// exec keeps) to come back on the daemon's build or to be gone (a TUI follows
/// within a second, `valk web` within a few), and names any still on another build
/// or protocol: those didn't follow.
async fn left_behind(socket: &Path, before: Vec<ConnectedClient>, protocol: u32) {
    let mut waiting: Vec<u32> = before.iter().map(|c| c.client.pid).collect();
    if waiting.is_empty() {
        return;
    }
    match waiting.len() {
        1 => println!("waiting for 1 client to follow…"),
        n => println!("waiting for {n} clients to follow…"),
    }
    let deadline = std::time::Instant::now() + follow_wait();
    let mut conn: Option<Client> = None;
    let mut clients = Vec::new();
    while std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if conn.is_none() {
            conn = Client::connect(socket).await.ok().map(|(client, _)| client);
        }
        let Some(client) = &conn else { continue };
        match client.clients().await {
            Ok(now) => clients = now,
            Err(_) => {
                conn = None;
                continue;
            }
        }
        waiting
            .retain(|&pid| alive(pid) && !clients.iter().any(|c| c.client.pid == pid && c.current));
        if waiting.is_empty() {
            return;
        }
    }
    // Only those still waited on: one that connected after the upgrade isn't news.
    for ConnectedClient { client, .. } in clients
        .iter()
        .filter(|c| !c.current && waiting.contains(&c.client.pid))
    {
        // Only the kinds the daemon keeps; never print what a peer sent as is.
        let who = match client.kind.as_str() {
            "tui" => "a TUI",
            "web" => "valk web",
            _ => "a client",
        };
        if client.protocol != protocol {
            println!(
                "{who} (pid {}) still speaks protocol {}; restart it",
                client.pid, client.protocol
            );
        } else {
            println!(
                "{who} (pid {}) still runs another valk than the daemon; restart it",
                client.pid
            );
        }
    }
}

/// Whether process `pid` still exists (Windows can't tell, so says yes).
fn alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // Pid 0 would signal our own process group, and always look alive.
        let Ok(pid @ 1..) = i32::try_from(pid) else {
            return false;
        };
        // SAFETY: signal 0 only checks that the process exists.
        let sent = unsafe { libc::kill(pid, 0) };
        sent == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(windows)]
    {
        let _ = pid;
        true
    }
}

/// Types `data` into `session`: an error when the daemon refuses it, a line when
/// it's held.
async fn type_keys(client: &Client, session: SessionId, data: Vec<u8>) -> Result<()> {
    client.type_keys(session, data).await?;
    say_if_held(client, session).await;
    Ok(())
}

/// Says so when what was just typed into `session` waits for memory (backlog
/// #593), which the reply doesn't tell.
async fn say_if_held(client: &Client, session: SessionId) {
    if let Ok(Some(low)) = client.low_memory().await
        && low.held.iter().any(|h| h.session == Some(session))
    {
        eprintln!(
            "valk: held, {}. Session {session} gets it once \
             there's room; don't send it again",
            low.reason()
        );
    }
}

/// How long a daemon may hang up on `Hello` before it's taken for an old one.
const HELLO_WAIT: Duration = Duration::from_millis(500);

async fn connect(socket: &Path) -> Result<(Client, Pushes)> {
    #[cfg(unix)]
    if let Some(remote) = REMOTE.get() {
        return remote.connect(socket).await;
    }
    // One that's stopping, or restarting, still takes a connection for a moment
    // and hangs up: asked again, it's gone and started afresh, or back. Only one
    // that keeps hanging up is what the last arm takes it for.
    let until = std::time::Instant::now() + HELLO_WAIT;
    let (conn, hello) = loop {
        let conn = start_or_connect(socket).await?;
        let hello = conn.0.hello().await;
        if hello.is_ok() || std::time::Instant::now() >= until {
            break (conn, hello);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    match hello {
        Ok(p) if p == valkyrie_proto::PROTOCOL => Ok(conn),
        Ok(p) => bail!(
            "the running daemon speaks protocol {p}, this valk {}; run `valk upgrade` \
             (keeps every session)",
            valkyrie_proto::PROTOCOL
        ),
        // Daemons before protocol 2 hang up on `Hello`.
        Err(_) => bail!(
            "the running daemon on {} is older than this valk. Stop it to upgrade \
             (this ends its sessions): pkill -f 'valk --socket {} daemon'",
            socket.display(),
            socket.display()
        ),
    }
}

async fn start_or_connect(socket: &Path) -> Result<(Client, Pushes)> {
    if let Ok(conn) = Client::connect(socket).await {
        return Ok(conn);
    }
    #[cfg(unix)]
    {
        let len = socket.as_os_str().len();
        if len > valkyrie_proto::MAX_SOCKET_PATH {
            bail!(
                "socket path {} is {len} bytes, over the {} a unix socket allows; \
                 pick a shorter one with --socket or VALK_SOCKET",
                socket.display(),
                valkyrie_proto::MAX_SOCKET_PATH
            );
        }
    }
    for old in valkyrie_proto::legacy_socket_paths() {
        // Checked first: connecting creates the socket's directory.
        if old != socket && old.exists() && Client::connect(&old).await.is_ok() {
            eprintln!(
                "note: an older daemon is still running on {} with its own \
                 sessions; this starts a new one. Stop the old one when done with them: \
                 pkill -f 'overseer --socket {} daemon'",
                old.display(),
                old.display()
            );
        }
    }
    // The boot service, when it's set up for this daemon: started by its
    // service manager, it gets the service's environment, not this shell's.
    if daemon_service::start_installed(socket) {
        let until = std::time::Instant::now() + daemon_service::START_WAIT;
        while std::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if let Ok(conn) = Client::connect(socket).await {
                return Ok(conn);
            }
        }
    }
    let log_dir = valkyrie_proto::state_dir();
    valkyrie_proto::private_dir_all(&log_dir)?;
    // The log records full command lines, so keep it private like the transcripts.
    let log = valkyrie_proto::private_file()
        .create(true)
        .append(true)
        .open(log_dir.join("daemon.log"))?;
    let mut scoped = own_scope();
    let mut daemon = spawn_daemon(socket, &log, scoped).context("start daemon")?;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        if let Ok(conn) = Client::connect(socket).await {
            return Ok(conn);
        }
        // systemd-run that couldn't make the scope: start it where we are.
        if scoped && matches!(daemon.try_wait(), Ok(Some(status)) if !status.success()) {
            scoped = false;
            daemon = spawn_daemon(socket, &log, false).context("start daemon")?;
        }
    }
    bail!(
        "daemon did not start; see {}",
        log_dir.join("daemon.log").display()
    )
}

/// Starts `valk daemon` in the background, logging to `log`. Its own session, like
/// herdr's server: closing the terminal or SSH connection that started it must not
/// take the sessions down with it.
#[cfg(unix)]
fn spawn_daemon(
    socket: &Path,
    log: &std::fs::File,
    scoped: bool,
) -> std::io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    let mut daemon = daemon_command(socket, log, scoped)?;
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        daemon.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    match daemon.spawn() {
        // No systemd-run here after all.
        Err(e) if scoped && e.kind() == std::io::ErrorKind::NotFound => {
            spawn_daemon(socket, log, false)
        }
        spawned => spawned,
    }
}

/// Starts `valk daemon` in the background, logging to `log`: no console (closing
/// the terminal must not end it), and out of the starter's job if it may leave,
/// so a task or terminal ending its job doesn't take the sessions along.
#[cfg(windows)]
fn spawn_daemon(
    socket: &Path,
    log: &std::fs::File,
    _scoped: bool,
) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::{
        CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, DETACHED_PROCESS,
    };
    let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;
    match daemon_command(socket, log, false)?
        .creation_flags(flags | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
    {
        Ok(child) => Ok(child),
        // A job that doesn't allow it: stay in it.
        Err(_) => daemon_command(socket, log, false)?
            .creation_flags(flags)
            .spawn(),
    }
}

/// Whether this process runs in a systemd service's own cgroup, as `valk web`
/// does under `valk setup web` (`cgroup` is `/proc/self/cgroup`).
fn in_service(cgroup: &str) -> bool {
    cgroup
        .lines()
        .any(|line| line.starts_with("0::") && line.trim_end().ends_with(".service"))
}

/// Whether the daemon this process starts should get a systemd scope of its own.
/// Started from inside a service, it would stay in the service's cgroup with every
/// session and build it runs, and the service would be billed for all of it: a
/// `valk-web` of 30 MB showing as gigabytes (backlog #244). Only Linux has these.
fn own_scope() -> bool {
    cfg!(target_os = "linux")
        && std::fs::read_to_string("/proc/self/cgroup").is_ok_and(|cgroup| in_service(&cgroup))
}

/// `valk daemon` on `socket`; with `scoped`, through `systemd-run --user --scope`,
/// which starts it in a new scope unit and then becomes it.
fn daemon_command(
    socket: &Path,
    log: &std::fs::File,
    scoped: bool,
) -> std::io::Result<std::process::Command> {
    let exe = std::env::current_exe()?;
    let mut daemon = if scoped {
        let mut run = std::process::Command::new("systemd-run");
        run.args(["--user", "--scope", "--collect", "--quiet"])
            .arg("--description=Valkyrie daemon and its sessions")
            .arg("--")
            .arg(exe);
        run
    } else {
        std::process::Command::new(exe)
    };
    daemon
        .arg("--socket")
        .arg(socket)
        .arg("daemon")
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log.try_clone()?);
    Ok(daemon)
}

fn unescape(s: &str) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b != b'\\' {
            out.push(b);
            continue;
        }
        match bytes.next() {
            Some(b'r') => out.push(b'\r'),
            Some(b'n') => out.push(b'\n'),
            Some(b't') => out.push(b'\t'),
            Some(b'e') => out.push(0x1b),
            Some(b'\\') => out.push(b'\\'),
            Some(b'x') => {
                let hex: Vec<u8> = bytes.by_ref().take(2).collect();
                let hex = std::str::from_utf8(&hex)?;
                out.push(u8::from_str_radix(hex, 16).with_context(|| format!("bad \\x{hex}"))?);
            }
            other => bail!("unknown escape \\{}", other.map(char::from).unwrap_or(' ')),
        }
    }
    Ok(out)
}

/// Logs to stderr, at `info` unless `RUST_LOG` says otherwise. A line that can't
/// be written (the disk is full) is dropped: by default the subscriber reports
/// that with `eprintln!` to the same stderr, which panics, wherever the event was
/// logged, locks held and all (backlog #228).
fn init_logging() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_writer(std::io::stderr)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .log_internal_errors(false)
        .init();
}

/// A reset time in local time: `00:20` within the day, `Thu 08:00` further off.
fn local_time(at: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let format = if at.saturating_sub(now) >= 86_400 {
        "%a %H:%M"
    } else {
        "%H:%M"
    };
    jiff::Timestamp::from_second(at as i64)
        .map(|ts| {
            ts.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime(format)
                .to_string()
        })
        .unwrap_or_default()
}

/// A `--stage` as typed: `in-pr`, `your-review`.
fn parse_push(s: &str) -> Result<valkyrie_proto::PushPolicy, String> {
    valkyrie_proto::PushPolicy::parse(s).ok_or_else(|| "one of always, failure, never".into())
}

fn parse_profile(s: &str) -> Result<valkyrie_proto::ContextProfile, String> {
    valkyrie_proto::ContextProfile::parse(s).ok_or_else(|| "one of full, lean, none".into())
}

fn parse_stage(s: &str) -> Result<valkyrie_proto::Stage, String> {
    valkyrie_proto::Stage::parse_str(s).ok_or_else(|| {
        let names: Vec<&str> = valkyrie_proto::Stage::ALL
            .iter()
            .map(|s| s.name())
            .collect();
        format!("one of {}", names.join(", "))
    })
}

/// How the ghost pair (backlog #352) has done in the repository at `cwd`, for
/// `valk supervise`: whether it's on, and how the attempt after each suggestion
/// went, so it can be turned off if it doesn't help.
fn second_looks(cwd: &std::path::Path) -> String {
    use valkyrie_context::{ghost, steps};
    let root = valkyrie_context::project::root(cwd);
    let store = valkyrie_context::Store::new(context::store_base());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let t = ghost::tally(&store.ghosts(&root, now));
    let on = match valkyrie_proto::setting_on("VALK_GHOST", "ghost") {
        true => "on",
        false => "off (ghost = off in settings.toml)",
    };
    format!(
        "second looks: {on}. Last {days} days here: {runs} run, {suggested} suggested; \
         the next attempt worked {worked}, failed {failed}, never came {none}.\n",
        days = steps::STEP_DAYS,
        runs = t.runs,
        suggested = t.suggested,
        worked = t.worked,
        failed = t.failed,
        none = t.no_attempt,
    )
}

#[cfg(test)]
mod tests {

    #[cfg(target_os = "linux")]
    #[test]
    fn a_daemon_started_from_a_service_gets_a_scope_of_its_own() {
        use super::{daemon_command, in_service};
        // `valk web` under `valk setup web`: whatever it starts is billed to its unit.
        let web = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/valk-web.service\n";
        assert!(in_service(web));
        // A terminal, or a daemon's session: already somewhere of its own.
        let term = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-ghostty.scope\n";
        assert!(!in_service(term));
        assert!(!in_service("0::/\n"));
        assert!(!in_service(""));

        let log = std::fs::File::open("/dev/null").unwrap();
        let socket = std::path::Path::new("/run/user/1000/v.sock");
        let plain = daemon_command(socket, &log, false).unwrap();
        assert_eq!(plain.get_program(), std::env::current_exe().unwrap());
        let scoped = daemon_command(socket, &log, true).unwrap();
        assert_eq!(scoped.get_program(), "systemd-run");
        let args: Vec<_> = scoped
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let exe = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let at = args
            .iter()
            .position(|a| a == "--")
            .expect("a -- before the daemon");
        assert!(args[..at].contains(&"--user".to_owned()));
        assert!(args[..at].contains(&"--scope".to_owned()));
        assert_eq!(
            args[at + 1..],
            [
                exe,
                "--socket".into(),
                "/run/user/1000/v.sock".into(),
                "daemon".into()
            ]
        );
    }
    #[test]
    fn unescape() {
        assert_eq!(
            super::unescape(r"a\e[B\r\x1d\\").unwrap(),
            b"a\x1b[B\r\x1d\\"
        );
        assert!(super::unescape(r"\q").is_err());
    }

    /// Backlog #199: the away page is called Summary; `digest` stays as an alias.
    #[test]
    fn summary_is_the_command_and_digest_still_works() {
        use clap::Parser;
        for word in ["summary", "digest"] {
            let cli = super::Cli::try_parse_from(["valk", word, "--by", "day"])
                .unwrap_or_else(|e| panic!("{word}: {e}"));
            assert!(
                matches!(cli.cmd, Some(super::Cmd::Summary { .. })),
                "{word}"
            );
        }
    }
}
