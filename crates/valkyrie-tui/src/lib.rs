//! Terminal client. Talks to the daemon only through `valkyrie-proto` (ADR-0004).
//!
//! Input is read as raw stdin bytes and forwarded untouched while attached, so the
//! program sees exactly what the user's terminal sends. For that to be correct the
//! outer terminal mirrors the program's input modes (app cursor, bracketed paste…).

mod asks;
mod avatar;
mod backlog;
mod batch;
mod blocks;
mod catchup;
mod chats;
mod check_proof;
mod clip;
mod comments;
mod compose;
mod conflict;
mod connections;
mod diff;
mod digest;
mod docs;
mod edit;
mod far;
mod features;
mod flow;
mod history;
mod intent;
mod job_proposals;
mod jobs;
mod keys;
mod keysheet;
mod kitty;
mod links;
mod markdown;
mod meant;
mod memory;
mod mini;
mod mockup;
mod mouse;
mod move_chat;
mod needing;
mod panes;
mod picture_view;
mod pictures;
mod ping;
mod prs;
mod quiet;
mod quota;
mod rain;
mod refine;
mod reports;
mod review_run;
#[cfg(test)]
mod screen_tests;
mod search;
mod settings;
mod supervisor;
mod switcher;
mod term;
mod theme;
mod tiles;
mod watch;
mod webserver;
mod wiki;
mod work_steps;

use anyhow::Result;
use keys::{Action, Key, Keymap};
pub use links::open as open_link;
use mouse::{Input, Mouse, MouseKind, Selection};
pub use ping::deliver as deliver_notice;
use ping::{Kind, Ping, Pinger};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::cursor::SetCursorStyle;
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Margin, Position, Rect};
use ratatui::style::{self, Modifier, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Cell, HighlightSpacing, Padding, Paragraph, Row as TableRow, Table,
    TableState, Wrap,
};
pub use settings::context_enabled;
use settings::{Field, Settings, TabSide, TabStyle};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use theme::{Theme, stand_icon, stand_word, state_icon, state_word};
use tokio::sync::mpsc;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use valkyrie_proto::client::{Client, DaemonInfo, Pushes};
use valkyrie_proto::flow::FlowStage;
use valkyrie_proto::nest::{MAX_INDENT, Nested, nest};
use valkyrie_proto::{
    AgentState, AgentStatus, ClientBuild, CloseAct, CloseOut, Color, CursorShape, Decision, Item,
    ItemChange, KeptItem, Modes, NewItem, Pane, QueueItem, ReviewAction, Row, RunReport,
    ScreenUpdate, ScrollAnchor, ServerMsg, SessionId, SessionInfo, ShippedItem, Side, Size,
    SpawnSpec, Stand, Style,
};

/// Ctrl-] — detach from the attached session, whatever the keys page maps.
pub const DETACH_KEY: u8 = keys::HOME_KEY;
/// Ctrl-\ — tab mode's key unless remapped; tests type it.
#[cfg(test)]
const TABS_KEY: u8 = 0x1c;

/// The first direct key in `bytes`: where it starts, what it does, and its length.
fn find_direct(bytes: &[u8], map: &Keymap) -> Option<(usize, Action, usize)> {
    (0..bytes.len()).find_map(|i| map.at(&bytes[i..]).map(|(a, n)| (i, a, n)))
}

/// How long the TUI keeps trying to reach the daemon after the connection drops. An
/// upgrade handoff takes milliseconds; a daemon restart is not coming back.
const RECONNECT_FOR: Duration = Duration::from_secs(10);

static UPDATE_CHECK: std::sync::OnceLock<fn() -> Option<String>> = std::sync::OnceLock::new();

/// Sets how the TUI learns of a newer release: `f` names it (`v0.0.2 (abc1234)`), or
/// gives `None`. It runs on its own thread, at start and when the Updates setting is
/// turned on, so it may block on the network.
pub fn on_update_check(f: fn() -> Option<String>) {
    let _ = UPDATE_CHECK.set(f);
}

static ADD_DEVICE: std::sync::OnceLock<fn() -> Result<String, String>> = std::sync::OnceLock::new();

/// Sets how `p` on the home screen adds a device to the web app: `f` makes a short
/// pairing code (`KQ7-4M2`) for its pairing screen.
pub fn on_add_device(f: fn() -> Result<String, String>) {
    let _ = ADD_DEVICE.set(f);
}

/// How the connections page asks its hosts (`on_probe_hosts`).
type ProbeHosts = fn(&[String]) -> Vec<valkyrie_proto::HostProbe>;

static PROBE_HOSTS: std::sync::OnceLock<ProbeHosts> = std::sync::OnceLock::new();

/// Sets how the connections page asks each of `hosts` what it
/// runs, without a token: `f` blocks for a few seconds, on its own thread.
pub fn on_probe_hosts(f: ProbeHosts) {
    let _ = PROBE_HOSTS.set(f);
}

/// How the hosts are followed (`on_follow_hosts`).
pub(crate) type FollowHosts =
    fn(Vec<String>) -> tokio::sync::mpsc::UnboundedReceiver<valkyrie_proto::HostNews>;

static FOLLOW_HOSTS: std::sync::OnceLock<FollowHosts> = std::sync::OnceLock::new();

/// Sets how the lists that show other machines follow `hosts`,
/// read-only: `f` starts it, and it goes on until the receiver is dropped.
pub fn on_follow_hosts(f: FollowHosts) {
    let _ = FOLLOW_HOSTS.set(f);
}

/// How often the connections page asks its hosts again while it's open: lists
/// are live, so it has no reload key.
const PROBE_EVERY: Duration = Duration::from_secs(15);

/// How often `hosts` is read again, to follow a host added elsewhere.
const HOSTS_EVERY: Duration = Duration::from_secs(30);

static REMOTE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Says the daemon is another machine's (`valk --remote HOST`): its paths are
/// that machine's, this one's login environment means nothing there, and its
/// binary isn't one to run here.
pub fn set_remote(host: String) {
    let _ = REMOTE.set(host);
}

/// Set by `valk --remote HOST --chat`: open on a new chat (backlog #530).
static ON_NEW_CHAT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Opens the TUI on Chat, asking a new chat's first message (backlog #530).
pub fn open_on_new_chat() {
    ON_NEW_CHAT.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn remote() -> Option<&'static str> {
    REMOTE.get().map(String::as_str)
}

/// The login environment a session started from here gets: none on another
/// machine, where this one's agent socket and display mean nothing.
fn spawn_env() -> Vec<(String, Option<String>)> {
    if remote().is_some() {
        Vec::new()
    } else {
        valkyrie_proto::login_env()
    }
}

/// The terminal, through a backend that stays silent while nothing changes.
type Term = Terminal<quiet::Quiet<CrosstermBackend<std::io::Stdout>>>;

pub async fn run(
    client: Client,
    pushes: Pushes,
    attach_to: Option<SessionId>,
    socket: PathBuf,
) -> Result<()> {
    // Now, while it names this binary: an upgrade renames a new one over it.
    let exe = std::env::current_exe();
    valkyrie_proto::binary_id();
    // Raw mode, the alternate screen and ratatui's panic hook; then the same
    // terminal behind `Quiet`.
    drop(ratatui::try_init()?);
    #[cfg(windows)]
    vt_input();
    let mut terminal = Terminal::new(quiet::Quiet::new(CrosstermBackend::new(std::io::stdout())))
        .inspect_err(|_| ratatui::restore())?;
    // ratatui's own hook (installed by init) restores raw mode and the screen; chain
    // ours in front so mirrored input modes don't outlive a panic either.
    let ratatui_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = reset_terminal_modes();
        ratatui_hook(info);
    }));
    let mut app = App::new(client, socket.clone());
    app.own_session = std::env::var("VALK_SESSION")
        .ok()
        .and_then(|s| s.parse().ok());
    let result = app.run(&mut terminal, pushes, attach_to).await;
    let _ = reset_terminal_modes();
    ratatui::restore();
    // Quit with a doc still open in your editor: nothing will save it.
    if let Some(e) = &app.editing {
        let what = match e.what {
            Edited::Doc { .. } => "A doc was still open in your editor and wasn't saved",
            Edited::Proposal { .. } => {
                "A proposal was still open in your editor and wasn't accepted"
            }
            Edited::Reword { .. } => "A policy was still open in your editor and wasn't saved",
            Edited::Intent { .. } => "An intent was still open in your editor and wasn't saved",
            Edited::MoveSummary { .. } => "A chat's move summary was still open in your editor",
        };
        eprintln!("{what}; what you wrote goes to {}", e.path.display());
    }
    // Another machine's daemon names a binary there, never one to run here.
    #[cfg(unix)]
    if let Err(e) = &result
        && remote().is_none()
        && let Some(restart) = e.downcast_ref::<Restart>()
        && let Some(exe) = restart.daemon.follow(exe.ok())
    {
        use std::os::unix::process::CommandExt;
        let mut cmd = std::process::Command::new(&exe);
        cmd.arg("--socket").arg(&socket).arg("attach");
        cmd.args(restart.attach.map(|id| id.to_string()));
        let failed = cmd.exec();
        anyhow::bail!(
            "{restart}; restarting as {} failed: {failed}",
            exe.display()
        );
    }
    #[cfg(windows)]
    let _ = exe;
    result
}

/// The daemon came back from an upgrade, or speaks another protocol: this TUI is
/// out of date even when it still speaks the protocol. On Unix `run` then restarts
/// the TUI as the daemon's binary (else the one it was started from, which the
/// upgrade replaced), on the same session.
#[derive(Debug)]
struct Restart {
    /// What the daemon said when it came back.
    daemon: DaemonInfo,
    #[cfg_attr(windows, allow(dead_code))]
    attach: Option<SessionId>,
}

impl std::fmt::Display for Restart {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        if let Some(host) = remote() {
            // Never "run the new valk": this machine's is the one behind.
            write!(
                f,
                "valk on {host} now speaks protocol {}, this one {}; bring both to the \
                 same release (`valk upgrade` on each keeps every session)",
                self.daemon.protocol,
                valkyrie_proto::PROTOCOL
            )
        } else if self.daemon.protocol == valkyrie_proto::PROTOCOL {
            write!(f, "the daemon was upgraded; run the new valk")
        } else {
            write!(
                f,
                "the daemon now speaks protocol {}, this valk {}; run the new valk",
                self.daemon.protocol,
                valkyrie_proto::PROTOCOL
            )
        }
    }
}

impl std::error::Error for Restart {}

/// What the backlog's `S` task found (`asking`) or shipped.
/// A review run's request came back (backlog #365).
#[derive(Debug)]
enum RunDone {
    Loaded(String, Result<Box<valkyrie_proto::PrReview>, String>),
    Merged(String, Result<String, String>),
    Commented(Result<String, String>),
    /// The open pull requests, read from GitHub just now (backlog #800).
    Watched(Result<valkyrie_proto::supervisor::Watch, String>),
    /// A picture was opened, or why not.
    Picture(String),
    /// A picture to draw here is ready, or why not (backlog #771).
    Fitted(picture_view::Fitted),
    /// The backlog's `v` opened a mockup, or why not.
    Mockup {
        id: u32,
        step: u32,
        got: Result<(), String>,
        /// Its pictures, still to be drawn here.
        draw: Option<Box<picture_view::Window>>,
    },
}

struct Shipping {
    asking: bool,
    unfetched: usize,
    result: std::result::Result<(Vec<ShippedItem>, Vec<KeptItem>), String>,
}

struct App {
    client: Client,
    socket: PathBuf,
    /// The session this TUI runs inside (`$VALK_SESSION`, read once at startup):
    /// attaching it would feed the TUI's output back to itself. `None` in tests,
    /// so a test run inside a valk session sees the same TUI as CI.
    own_session: Option<SessionId>,
    /// What the daemon said when this TUI connected: an upgrade keeps its `boot`
    /// and raises its `generation`, a restart changes its `boot`.
    daemon: Option<DaemonInfo>,
    /// The ranked attention queue, as last pushed by the daemon.
    queue: Vec<QueueItem>,
    /// What the running sessions' work leaves on you, as
    /// pushed with the queue (backlog #359).
    moves: Vec<valkyrie_proto::Move>,
    sessions: Vec<SessionInfo>,
    /// Every project's decisions waiting on a human, oldest first, as last pushed.
    proposals: Vec<Decision>,
    /// Every backlog item, as last pushed (DESIGN §8.12).
    items: Vec<Item>,
    /// Unattended runs' reports, newest first, as last pushed (backlog #450).
    reports: Vec<RunReport>,
    /// The Inbox's composer: a task to start or file (backlog #276).
    composer: compose::Composer,
    /// Start agents: the composer's lines, one session each (backlog #280).
    batch: Option<batch::Batch>,
    /// The supervisor at a glance, for the composer's last line: what it
    /// watches, and the last thing it did.
    glance: Option<Glance>,
    /// The repositories pickers offer (backlog #240), as the backlog last fetched it.
    repo_list: valkyrie_proto::RepoList,
    /// Ready items the supervisor offers to start, as last pushed with the items.
    launches: Vec<valkyrie_proto::LaunchOffer>,
    /// The plan's quota, as last pushed (protocol 30).
    quota: Option<valkyrie_proto::Quota>,
    /// Other agents' plans, as last pushed (backlog #468).
    plans: Vec<valkyrie_proto::PlanQuota>,
    /// The disks running low on space (backlog #300): one Needs-you row.
    disk: Vec<valkyrie_proto::LowDisk>,
    /// The agents held back for want of memory (backlog #593): one Needs-you row.
    low_memory: Option<valkyrie_proto::LowMemory>,
    /// What's wrong with the install (backlog #373): one row, last in Needs you.
    doctor: Vec<valkyrie_proto::Finding>,
    /// Where a background task (`P`'s model call) reports a line to say.
    said: Option<mpsc::UnboundedSender<String>>,
    /// The backlog page is open (`b`).
    backlog: Option<backlog::Page>,
    /// A flagged decision `d` was pressed on once: retiring has no undo, so it
    /// takes a second `d`.
    retire_armed: Option<(PathBuf, u32)>,
    /// How far down the shown proposal's text is scrolled: whose it is, the top
    /// row, and how many rows show. Drawing keeps it in range.
    proposal_scroll: std::cell::Cell<ProposalScroll>,
    /// The links in the proposal text last drawn, by row of the whole text.
    proposal_links: std::cell::RefCell<Vec<markdown::Link>>,
    /// One selection over the proposals, then the queue rows, then the session rows.
    selected: usize,
    /// What the home screen last drew where, first match wins: its rows (each with
    /// its index in the selection), the backlog panel, the bar's chips, the preview.
    /// What a click or the wheel is matched against.
    home_rows: std::cell::RefCell<Vec<(Rect, Hit)>>,
    /// The mouse is Valkyrie's on the home screen too (written once per detach).
    home_captured: bool,
    view: Option<Attached>,
    status: String,
    quit: bool,
    /// Theme, tabs and sound; `,` opens the panel that changes them.
    settings: Settings,
    /// Where `settings` are kept.
    settings_file: PathBuf,
    /// A newer release, for the home screen's header.
    newer: Option<String>,
    /// The update check under way.
    newer_rx: Option<std::sync::mpsc::Receiver<Option<String>>>,
    /// Where the backlog's `S` reports back from its task, while `run` reads it.
    shipping: Option<mpsc::UnboundedSender<Shipping>>,
    /// The review run over the merge-ready PRs, while it's open (backlog #365).
    run: Option<review_run::Run>,
    /// Where the run's slow requests (a read, a merge, a comment) answer.
    run_done: Option<mpsc::UnboundedSender<RunDone>>,
    /// That task is under way: another `S` waits for it.
    ship_busy: bool,
    /// The settings panel is open, its cursor on this field.
    settings_cursor: Option<usize>,
    /// The mini terminal's shell, once started (`mini.rs`).
    mini: Option<mini::Mini>,
    /// The keys page is open (`.` on the home screen).
    keys_page: Option<KeysPage>,
    /// The web server page is open (Enter on the settings panel's Web server row).
    web_page: Option<webserver::Page>,
    /// The connections page is open (Enter on the settings panel's Connections
    /// row, ADR-0026 §4).
    conn_page: Option<connections::Page>,
    /// When each host last answered, kept from one opening of the page to the next.
    hosts_seen: std::collections::HashMap<String, u64>,
    /// The hosts' answers, while a check is out, and when it went.
    probe_rx: Option<tokio::sync::oneshot::Receiver<Vec<valkyrie_proto::HostProbe>>>,
    /// The other hosts, followed read-only while the TUI runs: Needs you (#541)
    /// and the Jobs page (#532) list what's on them.
    far: far::Far,
    /// When `hosts` was last read for `far`.
    far_read: Option<Instant>,
    probed_at: Option<Instant>,
    /// What following main last did, as the daemon said when the settings panel
    /// opened (backlog #377); shown under the panel on its row.
    follow_status: Option<String>,
    /// The daemon's web server has pushes that keep being refused (backlog #622):
    /// its row in the settings panel says so, and its page has them.
    pushes_refused: bool,
    /// The away digest is open (`w` on the home screen).
    digest: Option<digest::Page>,
    /// The supervisor page is open (`s` on the home screen).
    supervisor: Option<supervisor::Page>,
    /// The reports page is open (`u` on the home screen, or ↩ on a report in
    /// the Inbox; backlog #450).
    reports_page: Option<reports::Page>,
    /// Jobs is open (`J` on the home screen, or `g j`; backlog #477).
    jobs_page: Option<jobs::Page>,
    /// Chat is open (`g c`; backlog #452).
    chats_page: Option<chats::Page>,
    /// The scheduled jobs, as the daemon last pushed them; `None` until then.
    jobs: Option<Vec<valkyrie_proto::JobView>>,
    /// Jobs agents proposed, waiting on you (backlog #522), oldest first.
    job_proposals: Vec<valkyrie_proto::JobProposal>,
    /// Watch is open (`F` on the home screen, backlog #378, #381).
    watch: Option<watch::Page>,
    /// The Docs page is open (`D` on the home screen).
    docs: Option<docs::Page>,
    /// The terminal's answers to whether it draws pictures (backlog #771), and the
    /// last one: `None` until it says.
    answers: kitty::Answers,
    draws: Option<bool>,
    /// A picture waiting on that answer, and what the terminal shows of ours.
    picture_asked: Option<picture_view::Asked>,
    /// Pictures in a window of their own, over the page they were opened from.
    window: Option<picture_view::Window>,
    on_screen: picture_view::OnScreen,
    /// The docs a session wrote, read beside its panes (`D` in tab mode, or a
    /// click on a mention of one; backlog #311).
    beside: Option<Beside>,
    /// Which docs page a `docs::Do` answers: home's, or the one beside a session.
    docs_on: DocsOn,
    /// The repository wiki is open (`W` on the home screen).
    wiki: Option<wiki::Page>,
    /// Memory's Decisions or Skills tab (`g m`).
    memory: Option<memory::Page>,
    /// Backlog's Pull requests tab: the PRs the supervisor's poll watches.
    prs: Option<prs::Page>,
    /// A doc open in your editor, in a session of its own.
    editing: Option<Editing>,
    /// When the open section page last loaded on its own (`reload_page`).
    page_loaded: Instant,
    /// What the last `review_at` would take back, for Memory's `z`.
    last_answer: Option<Option<memory::Undo>>,
    /// The selected session's screen text, for the preview pane.
    preview: Option<(SessionId, String)>,
    pinger: Pinger,
    /// The last ping, shown in the bar for `TOAST_FOR`.
    toast: Option<(Ping, Instant)>,
    /// Spots agents' new backlog proposals, for a toast (#194).
    new_proposals: ping::Proposals,
    /// The start of a mouse report the last read cut off.
    partial: Vec<u8>,
    /// Tab mode: the next key acts on the attached tab (split, rename, …) rather
    /// than going to the program.
    tab_mode: bool,
    /// The item a first `X` in tab mode offered to ship: a second one ships it
    /// (backlog #792), and any other key forgets it.
    session_ship: Option<u32>,
    /// What an agent asks you to accept, open to read and answer.
    ask: Option<asks::Dialog>,
    /// The tab attached before this one, for Alt-p.
    previous: Option<SessionId>,
    /// The section page you attached from, set aside until you come home, so
    /// home is the section and row you left (spec: Two layers).
    parked: Option<Parked>,
    /// `g` was pressed: the next key picks a section.
    g_pending: bool,
    /// The cursor was put somewhere, by a key, a click or an attach. Until then
    /// it stays on the top row while the first pushes arrive, rather than
    /// following whichever row loaded first (backlog #267).
    cursor_moved: bool,
    /// `x` pressed once on this session: a second closes it (rule 9: x always
    /// confirms).
    kill_armed: Option<SessionId>,
    /// The popup of the keys on this screen is open (`keysheet`), over everything.
    keys_open: bool,
    /// How far it's scrolled, or the panel of a session's actions, where it doesn't fit.
    keys_top: u16,
    /// What the last draw said the screen's keys are, and where it put them.
    shown_keys: keysheet::Shown,
    /// The sheet of every key is open, from `?` in that popup.
    help: bool,
    /// Find a session (Alt-/): every session, to type in and pick from.
    switcher: Option<switcher::Switcher>,
    /// How wide the bar under a session was last drawn, so a click finds its
    /// keys where they were drawn.
    bar_cols: std::cell::Cell<u16>,
    /// How wide home's list was last drawn: under 100 columns a session's
    /// detail is its own screen (spec: Layout by width).
    home_cols: std::cell::Cell<u16>,
    /// That screen is open, for the selected session.
    home_detail: bool,
    /// The Alt-n run going on, and the page it ends on (`needing`).
    needing: needing::Needing,
    /// The session being renamed, and the name typed so far.
    renaming: Option<(SessionId, edit::LineEdit)>,
    /// A tab's menu, opened with a right click or Alt-w.
    menu: Option<Menu>,
    /// The decisions to review, opened over a session with `d` in tab mode, its
    /// cursor on this proposal.
    reviewing: Option<usize>,
    /// The tab being dragged to a new place.
    tab_drag: Option<SessionId>,
    /// The tab last pressed, and when: a second press soon after renames it.
    tab_press: Option<(SessionId, Instant)>,
    /// The mouse is over the minimal tabs' rail, which opens it.
    rail_hover: bool,
    /// An Alt key has come through, so the terminal sends Option as Meta, or isn't
    /// a Mac's: no hint about it is needed.
    alt_works: bool,
    /// Bracketed paste is on in the outer terminal for a backlog prompt
    /// (`sync_paste`).
    paste_forced: bool,
    /// The tab under the mouse, and since when: resting there peeks at it.
    hover_tab: Option<(usize, Instant)>,
    /// The attached tab's other panes, when it is split; `view` is the focused one.
    others: Vec<Attached>,
    /// The catch-up over each pane that has one (backlog #761).
    catch_ups: std::collections::HashMap<SessionId, catchup::Phase>,
    /// The attached tab's split layout (`None`: one pane).
    layout: Option<Pane>,
    /// The focused pane fills the screen, the others hidden but running
    /// (`toggle_zoom`). This TUI's alone; the layout doesn't change.
    zoomed: bool,
    /// Every split tab's layout, from the last session list.
    layouts: Vec<Pane>,
    /// The divider being dragged, and the ratio it was last dragged to.
    divider_drag: Option<(valkyrie_proto::layout::Divider, u16)>,
    /// The pane a button went down in: its drag and release go there too.
    mouse_owner: Option<SessionId>,
    /// Whether the mouse capture has been written to the terminal.
    captured: bool,
    /// Tests draw at this size (terminal minus the bar) instead of the terminal's.
    fixed_size: Option<Size>,
}

struct Attached {
    id: SessionId,
    name: String,
    /// `name` is the agent's topic, not the user's (`SessionInfo::auto_name`).
    auto_name: bool,
    rows: Vec<Row>,
    cursor: Option<(u16, u16)>,
    shape: CursorShape,
    modes: Modes,
    title: Option<String>,
    exited: Option<Option<i32>>,
    status: Option<AgentStatus>,
    /// Whose move it is, as the last session list had it; `None` once `status` is newer.
    stand: Option<Stand>,
    /// Screen width, for copying wrapped rows.
    cols: u16,
    /// Scrolled back into history; `None` shows the live screen.
    scroll: Option<Scrolled>,
    /// Text dragged over with the mouse; stays highlighted until the next key or click.
    selection: Option<Selection>,
    selecting: bool,
    /// A short message for the bar (`copied 42 chars`), and until when it shows.
    notice: Option<(String, Instant)>,
    /// The size last asked of the daemon for this pane.
    size: Size,
    /// Its re-entry card (backlog #360): set as you attach to it for the first
    /// time since its turn ended, gone at your first keystroke.
    reentry: Option<valkyrie_proto::Reentry>,
}

/// A page of scrollback (`Reply::Scrollback`).
struct Scrolled {
    from_top: u32,
    history: u32,
    rows: Vec<Row>,
}

/// What most terminals send for Shift-PageUp.
const SHIFT_PAGE_UP: &[u8] = b"\x1b[5;2~";
/// Deletes every image (and its data) from the outer terminal, asking for no reply.
const CLEAR_IMAGES: &str = "\x1b_Ga=d,d=A,q=2\x1b\\";
/// Lines per wheel notch.
const WHEEL_LINES: i64 = 3;
/// How long a notice stays in the attached bar.
const NOTICE_FOR: Duration = Duration::from_secs(3);
/// How long the hint about Option stays: long enough to follow it.
const OPTION_HINT_FOR: Duration = Duration::from_secs(15);

impl Attached {
    fn new(id: SessionId, name: String, status: Option<AgentStatus>) -> Self {
        Self {
            id,
            name,
            auto_name: false,
            rows: Vec::new(),
            cursor: None,
            shape: CursorShape::Block,
            modes: Modes::default(),
            title: None,
            exited: None,
            status,
            stand: None,
            cols: 0,
            scroll: None,
            selection: None,
            selecting: false,
            notice: None,
            size: Size { cols: 0, rows: 0 },
            reentry: None,
        }
    }

    /// What is on screen: the scrollback page, or the live screen.
    fn shown(&self) -> &[Row] {
        match &self.scroll {
            Some(page) => &page.rows,
            None => &self.rows,
        }
    }

    fn notice(&mut self, text: String) {
        self.notice_for(text, NOTICE_FOR);
    }

    fn notice_for(&mut self, text: String, time: Duration) {
        self.notice = Some((text, Instant::now() + time));
    }
}

impl App {
    fn new(client: Client, socket: PathBuf) -> Self {
        Self {
            client,
            socket,
            own_session: None,
            daemon: None,
            queue: Vec::new(),
            moves: Vec::new(),
            sessions: Vec::new(),
            proposals: Vec::new(),
            items: Vec::new(),
            composer: compose::Composer::default(),
            batch: None,
            glance: None,
            repo_list: Default::default(),
            quota: None,
            plans: Vec::new(),
            disk: Vec::new(),
            low_memory: None,
            doctor: Vec::new(),
            backlog: None,
            retire_armed: None,
            proposal_scroll: Default::default(),
            proposal_links: Default::default(),
            selected: 0,
            home_rows: Default::default(),
            home_captured: false,
            view: None,
            status: String::new(),
            quit: false,
            settings: Settings::load(),
            settings_file: settings::path(),
            newer: None,
            newer_rx: None,
            shipping: None,
            run: None,
            run_done: None,
            ship_busy: false,
            launches: Vec::new(),
            said: None,
            settings_cursor: None,
            keys_page: None,
            web_page: None,
            conn_page: None,
            hosts_seen: Default::default(),
            probe_rx: None,
            far: far::Far::default(),
            far_read: None,
            probed_at: None,
            follow_status: None,
            pushes_refused: false,
            digest: None,
            supervisor: None,
            reports_page: None,
            jobs_page: None,
            chats_page: None,
            jobs: None,
            job_proposals: Vec::new(),
            reports: Vec::new(),
            watch: None,
            docs: None,
            answers: kitty::Answers::default(),
            draws: None,
            picture_asked: None,
            window: None,
            on_screen: Default::default(),
            beside: None,
            docs_on: DocsOn::Home,
            wiki: None,
            memory: None,
            prs: None,
            editing: None,
            page_loaded: Instant::now(),
            last_answer: None,
            preview: None,
            pinger: Pinger::default(),
            toast: None,
            new_proposals: ping::Proposals::default(),
            partial: Vec::new(),
            tab_mode: false,
            session_ship: None,
            ask: None,
            previous: None,
            parked: None,
            g_pending: false,
            cursor_moved: false,
            kill_armed: None,
            keys_open: false,
            keys_top: 0,
            shown_keys: keysheet::Shown::default(),
            help: false,
            switcher: None,
            bar_cols: std::cell::Cell::new(80),
            home_cols: std::cell::Cell::new(120),
            home_detail: false,
            needing: needing::Needing::default(),
            renaming: None,
            menu: None,
            reviewing: None,
            tab_press: None,
            tab_drag: None,
            rail_hover: false,
            alt_works: false,
            paste_forced: false,
            hover_tab: None,
            catch_ups: Default::default(),
            others: Vec::new(),
            layout: None,
            zoomed: false,
            layouts: Vec::new(),
            divider_drag: None,
            mouse_owner: None,
            captured: false,
            fixed_size: None,
            mini: None,
        }
    }

    async fn run(
        &mut self,
        terminal: &mut Term,
        mut pushes: Pushes,
        attach_to: Option<SessionId>,
    ) -> Result<()> {
        let mut stdin = stdin_bytes();
        let mut winch = Resizes::new()?;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        // Only redraws, for the working spinner; runs while one is on screen.
        let mut anim = tokio::time::interval(SPIN_EVERY);
        anim.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        self.daemon = self.client.hello_as(ClientBuild::this("tui")).await.ok();
        self.report_cell(None);
        self.ask_draws();
        if let Err(e) = self.client.watch_queue().await {
            self.status = format!("queue unavailable: {e:#}");
        }
        // Best effort: an older daemon doesn't know notices.
        let _ = self.client.watch_notices(true).await;
        self.refresh().await;
        // The composer's repositories and supervisor line (backlog #276).
        self.load_repos().await;
        self.load_glance().await;
        if let Some(id) = attach_to {
            self.attach(id).await;
        } else if ON_NEW_CHAT.load(std::sync::atomic::Ordering::Relaxed) {
            self.go_section(Section::Chat).await;
            if let Some(page) = &mut self.chats_page {
                page.ask_new();
            }
        } else if self.settings.open_on_chat {
            // Open on: chat (#499). The Inbox's count still says what waits on you.
            self.go_section(Section::Chat).await;
        }
        self.look_for_updates();
        let (shipping_tx, mut shipping) = mpsc::unbounded_channel();
        self.shipping = Some(shipping_tx);
        let (said_tx, mut said) = mpsc::unbounded_channel();
        self.said = Some(said_tx);
        let (run_tx, mut run_done) = mpsc::unbounded_channel();
        self.run_done = Some(run_tx);
        // Keys and the mouse on the home screen, menus and pages count as being at
        // the keyboard, not only what's typed into a session (backlog #361).
        let mut here_at: Option<Instant> = None;

        while !self.quit {
            // However the sessions were read: a chat that ended is drawn as its
            // past row at once (backlog #776).
            self.chats_follow().await;
            self.draw(terminal)?;
            let peek_due = self.peek_due();
            tokio::select! {
                bytes = stdin.recv() => match bytes {
                    Some(bytes) => {
                        let mut bytes = self.take_answers(bytes);
                        if self.view.is_none() {
                            let back;
                            (bytes, back) = take_focus(bytes);
                            if back {
                                self.read_prs_now();
                            }
                        }
                        if bytes.is_empty() {
                            continue;
                        }
                        if is_you(&bytes) && here_at.is_none_or(|t| t.elapsed() >= HERE_EVERY) {
                            let _ = self.client.here();
                            here_at = Some(Instant::now());
                        }
                        self.on_input(bytes).await;
                        self.sync_paste();
                    }
                    None => break,
                },
                msg = pushes.recv() => {
                    let Some(msg) = msg else {
                        pushes = self.reconnect(terminal).await?;
                        continue;
                    };
                    let running: Vec<SessionId> = self
                        .view
                        .iter()
                        .chain(&self.others)
                        .filter(|v| v.exited.is_none())
                        .map(|v| v.id)
                        .collect();
                    let mut queue_changed = self.on_push(msg)?;
                    // Coalesce bursts into one redraw.
                    while let Ok(msg) = pushes.try_recv() {
                        queue_changed |= self.on_push(msg)?;
                    }
                    let ended = running.into_iter().find(|&id| {
                        self.view.iter().chain(&self.others).any(|v| v.id == id && v.exited.is_some())
                    });
                    self.after_pushes(ended, queue_changed).await;
                    if pushes.take_lagged() {
                        self.resync().await;
                    }
                }
                news = self.far.next() => {
                    self.on_far(news);
                    // Coalesce bursts into one redraw, as home's pushes are.
                    while let Some(news) = self.far.ready() {
                        self.on_far(news);
                    }
                }
                _ = winch.recv() => {
                    // A font size change resizes the window too. First, so the PTY
                    // resize below carries the new pixel size in one SIGWINCH.
                    for id in self.pane_ids() {
                        self.report_cell(Some(id));
                    }
                    if self.view.is_none() {
                        self.report_cell(None);
                    }
                    self.relayout();
                    self.on_screen.resized();
                    terminal.backend_mut().forget();
                    terminal.autoresize()?;
                }
                _ = tick.tick() => {
                    self.refresh().await;
                    if self.page_loaded.elapsed() >= PAGE_RELOAD {
                        self.reload_page().await;
                    }
                    // What the web server is doing, while its page is open.
                    if self.web_page.as_ref().is_some_and(|p| p.editing.is_none()) {
                        self.load_web(None, None, None).await;
                    }
                    // What the hosts said, and asking again, while their page is open.
                    self.conn_tick();
                    self.far_tick().await;
                    self.move_tick();
                    self.picture_tick();
                    // An editor that ended while you were elsewhere.
                    self.finish_edit().await;
                    self.update_preview().await;
                    self.load_watch().await;
                    if let Some(newer) = self.newer_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
                        self.newer = newer;
                        self.newer_rx = None;
                    }
                }
                Some(done) = shipping.recv() => self.on_shipping(done),
                Some(done) = run_done.recv() => self.on_run_done(done),
                Some(line) = said.recv() => self.say(line),
                _ = anim.tick(), if self.animating() => {}
                _ = sleep_until(self.pinger.next_due()), if self.pinger.next_due().is_some() => {
                    self.fire_pings();
                }
                _ = sleep_until(peek_due), if peek_due.is_some() => {
                    self.update_preview().await;
                }
            }
        }
        Ok(())
    }

    /// The daemon connection dropped, usually for an upgrade handoff: reconnect and
    /// put the same view back.
    async fn reconnect(&mut self, terminal: &mut Term) -> Result<Pushes> {
        self.say("daemon connection lost; reconnecting…".into());
        self.draw(terminal)?;
        let deadline = std::time::Instant::now() + RECONNECT_FOR;
        while std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let Ok((client, pushes)) = Client::connect(&self.socket).await else {
                continue;
            };
            let info = match client.hello_as(ClientBuild::this("tui")).await {
                // Another machine's upgrade leaves this valk as it was: carry on
                // while it still speaks the protocol.
                Ok(info)
                    if info.protocol == valkyrie_proto::PROTOCOL
                        && (remote().is_some()
                            || !self.daemon.as_ref().is_some_and(|d| info.upgraded_from(d))) =>
                {
                    info
                }
                Ok(info) => {
                    return Err(Restart {
                        daemon: info,
                        attach: self.view.as_ref().map(|v| v.id),
                    }
                    .into());
                }
                Err(_) => continue,
            };
            self.client = client;
            // Session ids start over in a restarted daemon: re-attaching by id could
            // land in an unrelated program.
            let same = self.daemon.as_ref().is_some_and(|d| d.boot == info.boot);
            if !same {
                self.pinger.reset();
            }
            self.daemon = Some(info);
            let said = if same {
                "reconnected to the daemon".into()
            } else {
                self.view = None;
                self.others.clear();
                self.layout = None;
                self.reset_outer_modes();
                "the daemon restarted; restorable sessions came back with new ids".into()
            };
            self.say(said);
            if let Err(e) = self.client.watch_queue().await {
                self.say(format!("queue unavailable: {e:#}"));
            }
            let _ = self.client.watch_notices(true).await;
            self.report_cell(None);
            self.refresh().await;
            if let Some(id) = self.view.as_ref().map(|v| v.id) {
                self.attach(id).await;
            }
            return Ok(pushes);
        }
        anyhow::bail!("lost the daemon connection")
    }

    /// Something on the home screen or the tab strip is spinning.
    fn animating(&self) -> bool {
        self.sessions
            .iter()
            .any(|s| s.exited.is_none() && s.status.state == AgentState::Working)
            || (self.settings.theme.rain.is_some() && self.view.is_none())
    }

    /// Fetches the screen for the preview pane: the selected session's at home, the
    /// peeked tab's while attached.
    async fn update_preview(&mut self) {
        let id = match &self.view {
            None => self.selection().0,
            Some(_) => self.peeked().map(|s| s.id),
        };
        let Some(id) = id else {
            self.preview = None;
            return;
        };
        // A slow daemon leaves the last one, rather than holding up the keys.
        let dump = tokio::time::timeout(PREVIEW_WAIT, self.client.dump(id)).await;
        if let Ok(text) = dump {
            self.preview = text.ok().map(|text| (id, text));
        }
    }

    /// The tab the mouse rests on, when it is another session than the attached
    /// tab's: a peek at it shows over the session.
    fn peeked(&self) -> Option<&SessionInfo> {
        let s = self.tab_session(self.peek_tab()?)?;
        (!self.pane_ids().contains(&s.id)).then_some(s)
    }

    /// The tab under the mouse, once it has rested there `HOVER_DELAY`: a pointer
    /// on its way to a click doesn't flash a peek.
    fn peek_tab(&self) -> Option<usize> {
        self.hover_tab
            .filter(|(_, at)| at.elapsed() >= HOVER_DELAY)
            .map(|(i, _)| i)
    }

    /// When the peek under the mouse is due, until it shows.
    fn peek_due(&self) -> Option<Instant> {
        self.hover_tab
            .map(|(_, at)| at + HOVER_DELAY)
            .filter(|&due| due > Instant::now())
    }

    async fn refresh(&mut self) {
        match self.client.list_tabs().await {
            Ok((sessions, layouts)) => {
                let anchor = self.anchor();
                self.sessions = sessions;
                self.layouts = layouts;
                self.restore(anchor);
                for id in self.pane_ids() {
                    let status = self.sessions_status(id);
                    let stand = self.sessions.iter().find(|s| s.id == id).and_then(|s| {
                        let now = status.as_ref().is_some_and(|q| q.seq == s.status.seq);
                        now.then(|| s.stands())
                    });
                    // A shell's name follows the agent in its foreground.
                    let name = self
                        .sessions
                        .iter()
                        .find(|s| s.id == id)
                        .map(|s| (s.name.clone(), s.auto_name));
                    if let Some(pane) = self.pane_mut(id) {
                        pane.status = status;
                        pane.stand = stand;
                        if let Some((name, auto)) = name {
                            pane.name = name;
                            pane.auto_name = auto;
                        }
                    }
                }
                self.follow_catch_ups();
                self.sync_panes().await;
            }
            Err(e) => self.status = format!("list failed: {e:#}"),
        }
    }

    /// Screen pushes were dropped while this TUI couldn't keep up (its terminal
    /// stalled): attach again for a fresh snapshot, keeping the view as it is.
    async fn resync(&mut self) {
        // An exited session too: its last output may be among the dropped pushes.
        let Some(id) = self.view.as_ref().map(|v| v.id) else {
            return;
        };
        // A dropped image delete would leave its image up; the replay after the
        // snapshot puts back the ones still shown.
        let mut out = term::outer();
        let _ = write!(out, "{CLEAR_IMAGES}").and_then(|()| out.flush());
        self.on_screen.cleared();
        let attached = match self.session_size() {
            Ok(size) => self.client.attach(id, size).await,
            Err(e) => Err(e),
        };
        if let Err(e) = attached {
            self.status = format!("resync failed: {e:#}");
        }
    }

    /// Attaches to `id`'s tab, every pane of it, with `id` focused.
    async fn attach(&mut self, id: SessionId) {
        self.drop_g();
        self.home_detail = false;
        self.help = false;
        self.keys_open = false;
        self.kill_armed = None;
        self.close_needing();
        self.attach_tab(id).await;
    }

    async fn detach(&mut self) {
        self.drop_g();
        self.help = false;
        self.keys_open = false;
        self.kill_armed = None;
        if let Some(view) = &self.view {
            self.previous = Some(view.id);
        }
        self.view = None;
        self.others.clear();
        self.layout = None;
        self.mouse_owner = None;
        self.divider_drag = None;
        self.tab_mode = false;
        self.hover_tab = None;
        self.menu = None;
        self.reviewing = None;
        // Detaching ends its watch too; the next press attaches it again.
        if let Some(m) = &mut self.mini {
            m.open = false;
        }
        self.reset_outer_modes();
        let _ = self.client.detach().await;
        self.unpark();
        self.refresh().await;
        // The preview showed a peeked tab, or nothing, while attached.
        self.update_preview().await;
    }

    async fn on_input(&mut self, mut bytes: Vec<u8>) {
        if !self.partial.is_empty() {
            let mut joined = std::mem::take(&mut self.partial);
            joined.extend(bytes);
            bytes = joined;
        }
        // The keys popup is over everything, and the sheet it opens over the rest.
        if self.keys_open {
            return self.popup_input(bytes).await;
        }
        if self.help {
            return self.help_input(bytes).await;
        }
        if self.ask.is_some() {
            return self.ask_input(bytes).await;
        }
        let Some(bytes) = self.keys_asked(bytes).await else {
            return;
        };
        let mut bytes = bytes;
        // A dialog over everything: it has every key and click while open.
        if self.switcher.is_some() {
            return self.switcher_input(bytes).await;
        }
        if self.needing_over() && !self.dialog_open() && !self.mini_open() {
            return self.needing_input(bytes).await;
        }
        // Pictures in a window have every key, and take no clicks.
        if self.window.is_some() && self.window_on_top() {
            if let Some(cut) = mouse::unfinished(&bytes) {
                self.partial = bytes.split_off(cut);
            }
            let partial = std::mem::take(&mut self.partial);
            for input in mouse::split(&bytes) {
                match input {
                    Input::Mouse(_) => {}
                    Input::Bytes(keys) if self.window.is_some() => self.window_keys(&keys),
                    // A key earlier in the read closed it.
                    Input::Bytes(keys) => Box::pin(self.on_input(keys)).await,
                }
            }
            self.partial = partial;
            return;
        }
        // A dialog over the backlog has the keys, as over the other pages.
        if self.view.is_none()
            && (self.backlog.is_none() || self.dialog_open())
            && !self.mini_open()
        {
            // Home: reports are clicks, and never typed into a prompt.
            if let Some(cut) = mouse::unfinished(&bytes) {
                self.partial = bytes.split_off(cut);
            }
            for input in mouse::split(&bytes) {
                match input {
                    Input::Bytes(keys) => Box::pin(self.home_screen_keys(keys)).await,
                    Input::Mouse(m) => self.on_home_mouse(m).await,
                }
            }
            return;
        }
        if self.web_page.is_some() {
            return self.web_page_keys(&bytes).await;
        }
        if self.conn_page.is_some() {
            return self.conn_page_keys(&bytes).await;
        }
        if self.keys_page.is_some() {
            return self.keys_page_keys(&bytes);
        }
        if self.digest.is_some() {
            return self.digest_keys(&bytes).await;
        }
        if self.supervisor.is_some() {
            return self.supervisor_keys(&bytes).await;
        }
        if self.reports_page.is_some() {
            return self.reports_keys(&bytes).await;
        }
        if self.jobs_page.is_some() {
            return self.jobs_keys(&bytes).await;
        }
        if self.chats_page.is_some() {
            return self.chats_keys(&bytes).await;
        }
        if self.watch.is_some() {
            return self.watch_keys(&bytes).await;
        }
        if self.wiki.is_some() {
            return self.wiki_keys(&bytes).await;
        }
        if self.memory.is_some() && self.view.is_none() {
            return self.memory_keys(&bytes).await;
        }
        if self.prs.is_some() && self.view.is_none() {
            return self.prs_keys(&bytes).await;
        }
        // Over a session, the Docs page waits: your editor on a doc is one.
        if self.docs_shown() {
            return self.docs_keys(&bytes).await;
        }
        if self.backlog.is_some() {
            // A mouse report cut off by the read isn't typed into a prompt.
            if let Some(cut) = mouse::unfinished(&bytes) {
                self.partial = bytes.split_off(cut);
            }
            if self.view.is_none() {
                // At home the backlog is a section: a click is the strip's or a
                // row's, never keys to the page (backlog #281), and a key goes
                // to `g` and the strip's keys first. The cut-off report stays
                // after these bytes, not before.
                let partial = std::mem::take(&mut self.partial);
                for input in mouse::split(&bytes) {
                    match input {
                        Input::Mouse(m) => self.on_home_mouse(m).await,
                        // A click or key earlier in the read left the backlog, or
                        // opened a dialog over it.
                        Input::Bytes(keys) if self.backlog.is_none() || self.dialog_open() => {
                            Box::pin(self.on_input(keys)).await;
                        }
                        Input::Bytes(keys) => {
                            let Some(rest) = self.section_keys(keys).await else {
                                continue;
                            };
                            if self.backlog.is_none() || self.dialog_open() {
                                Box::pin(self.on_input(rest)).await;
                            } else {
                                self.backlog_keys(&rest).await;
                            }
                        }
                    }
                }
                self.partial = partial;
                return;
            }
            // Over a session: `,` and `?` first, and the dialog they open has the
            // keys (backlog #697). A click isn't the page's here either.
            let partial = std::mem::take(&mut self.partial);
            for input in mouse::split(&bytes) {
                match input {
                    Input::Mouse(_) => {}
                    // A key earlier in the read closed the backlog.
                    Input::Bytes(keys) if self.backlog.is_none() => {
                        Box::pin(self.on_input(keys)).await;
                    }
                    Input::Bytes(keys) => Box::pin(self.home_screen_keys(keys)).await,
                }
            }
            self.partial = partial;
            return;
        }
        if self.settings_cursor.is_some() {
            return self.settings_keys(&bytes).await;
        }
        if self.mini_open() {
            return self.mini_input(bytes).await;
        }
        if self.view.is_some() {
            // Every report is Valkyrie's first: it finds the pane under the pointer,
            // and passes reports on to a program that asked for the mouse.
            // A report cut off by the end of this read finishes in the next one.
            if let Some(cut) = mouse::unfinished(&bytes) {
                self.partial = bytes.split_off(cut);
            }
            let inputs = mouse::split(&bytes);
            for input in inputs {
                // A key closes a peek the mouse opened, as it would a tooltip.
                if matches!(input, Input::Bytes(_)) {
                    self.hover_tab = None;
                }
                match (&self.view, input) {
                    // A key earlier in the read opened the backlog page.
                    (_, Input::Bytes(rest)) if self.backlog.is_some() => {
                        Box::pin(self.home_screen_keys(rest)).await;
                    }
                    (_, Input::Mouse(_)) if self.backlog.is_some() => {}
                    // The key sheet opened over the session earlier in the read.
                    (Some(_), Input::Bytes(rest)) if self.help => {
                        Box::pin(self.help_keys(&rest)).await;
                    }
                    // Detached mid-read: the rest belongs to the home screen.
                    (None, Input::Bytes(rest)) => Box::pin(self.home_input(&rest)).await,
                    (None, Input::Mouse(_)) => {}
                    (Some(_), Input::Mouse(m)) if self.reviewing.is_some() => {
                        self.on_proposal_mouse(m)
                    }
                    (Some(_), Input::Mouse(m)) => self.on_mouse(m).await,
                    // A finished program: any key returns home (or to the next pane),
                    // unless you are reading its scrollback.
                    (Some(view), Input::Bytes(keys))
                        if view.exited.is_some()
                            && view.scroll.is_none()
                            && !self.tab_mode
                            && self.renaming.is_none()
                            && self.menu.is_none()
                            && self.reviewing.is_none()
                            && !self.beside_shown()
                            && find_direct(&keys, &self.settings.keys).is_none() =>
                    {
                        if self.others.is_empty() {
                            self.detach().await;
                        } else {
                            self.cycle_focus(1);
                        }
                    }
                    (Some(_), Input::Bytes(bytes)) => self.on_keys(bytes).await,
                }
            }
            return;
        }
        self.home_screen_keys(bytes).await;
    }

    /// Typed keys while on the home screen, whichever page or prompt is over it.
    async fn home_screen_keys(&mut self, bytes: Vec<u8>) {
        // Over a page, the row above its keys says what the last key did, not
        // something said before it (backlog #277).
        if self.page_open() {
            self.status.clear();
        }
        let Some(bytes) = self.section_keys(bytes).await else {
            return;
        };
        if self.web_page.is_some() {
            return self.web_page_keys(&bytes).await;
        }
        if self.conn_page.is_some() {
            return self.conn_page_keys(&bytes).await;
        }
        if self.keys_page.is_some() {
            return self.keys_page_keys(&bytes);
        }
        // `,` or `?` over a page opened one of these in this read.
        if self.keys_open {
            return self.popup_input(bytes).await;
        }
        if self.settings_cursor.is_some() {
            return self.settings_keys(&bytes).await;
        }
        // `g b` opened it in this read.
        if self.backlog.is_some() {
            return self.backlog_keys(&bytes).await;
        }
        if self.digest.is_some() {
            return self.digest_keys(&bytes).await;
        }
        if self.supervisor.is_some() {
            return self.supervisor_keys(&bytes).await;
        }
        if self.reports_page.is_some() {
            return self.reports_keys(&bytes).await;
        }
        if self.jobs_page.is_some() {
            return self.jobs_keys(&bytes).await;
        }
        if self.chats_page.is_some() {
            return self.chats_keys(&bytes).await;
        }
        if self.watch.is_some() {
            return self.watch_keys(&bytes).await;
        }
        if self.wiki.is_some() {
            return self.wiki_keys(&bytes).await;
        }
        if self.memory.is_some() {
            return self.memory_keys(&bytes).await;
        }
        if self.prs.is_some() {
            return self.prs_keys(&bytes).await;
        }
        if self.docs.is_some() {
            return self.docs_keys(&bytes).await;
        }
        if self.renaming.is_some() {
            return self.rename_keys(&bytes).await;
        }
        // The decisions opened from the Inbox take the keys until Esc.
        if self.reviewing.is_some() {
            return self.review_keys(&bytes).await;
        }
        if self.run.is_some() {
            return self.run_keys(&bytes);
        }
        if self.batch.is_some() && self.view.is_none() {
            return self.batch_keys(&bytes).await;
        }
        if self.composing() {
            return self.compose_keys(&bytes).await;
        }
        self.option_hint(&bytes);
        self.home_input(&bytes).await;
    }

    /// What the home screen drew at `at`.
    fn home_hit(&self, at: Position) -> Option<Hit> {
        let hits = self.home_rows.borrow();
        hits.iter()
            .find(|(area, _)| area.contains(at))
            .map(|&(_, hit)| hit)
    }

    /// A press on a home row selects it, and on the selected row does what Enter
    /// does; a chip or the backlog panel does what its key does. The wheel moves the
    /// selection, or scrolls a proposal's text over the preview.
    async fn on_home_mouse(&mut self, m: Mouse) {
        self.drop_g();
        // Settings and its pages take keys only: a click isn't the page's behind.
        if self.dialog_open() {
            return;
        }
        // The strip stays on top of every section page.
        if m.kind == MouseKind::Press
            && let Some(Hit::Section(section)) = self.home_hit(Position::new(m.x, m.y))
        {
            return self.go_section(section).await;
        }
        if m.kind == MouseKind::Press
            && let Some(Hit::Tab(tab)) = self.home_hit(Position::new(m.x, m.y))
        {
            if self.tab_on() != Some(tab) && self.sections_listen() {
                self.open_tab(tab).await;
            }
            return;
        }
        // A feature's name in Flow leads to it in Features (backlog #750).
        if m.kind == MouseKind::Press
            && let Some(id) = self.backlog.as_ref().and_then(|p| p.name_at(m.x, m.y))
        {
            return self.open_features(Some(id)).await;
        }
        if self.docs.is_some() {
            return self.on_docs_mouse(m).await;
        }
        if self.watch.is_some() {
            if m.kind == MouseKind::Press {
                self.watch_mouse(m.x, m.y).await;
            }
            return;
        }
        // A section page's list: a click or the wheel is the j/k and ↩ it takes.
        if let Some(keys) = self.page_mouse_keys(&m) {
            return self.page_keys(&keys).await;
        }
        if self.backlog.is_some()
            || self.digest.is_some()
            || self.supervisor.is_some()
            || self.reports_page.is_some()
            || self.jobs_page.is_some()
            || self.chats_page.is_some()
            || self.wiki.is_some()
            || self.memory.is_some()
            || self.prs.is_some()
            || self.renaming.is_some()
        {
            return;
        }
        // Over the open decisions: the wheel and links are the dialog's, not the
        // rows' behind it.
        if self.reviewing.is_some() {
            return self.on_proposal_mouse(m);
        }
        let hit = self.home_hit(Position::new(m.x, m.y));
        match m.kind {
            MouseKind::Press => match hit {
                Some(Hit::Row(row)) if row == self.selected => {
                    self.on_home_key(HomeKey::Enter).await
                }
                Some(Hit::Row(row)) => {
                    self.selected = row;
                    self.cursor_moved = true;
                    self.kill_armed = None;
                    // A click off the composer hands the keys back; the draft stays.
                    if row != 0 && std::mem::take(&mut self.composer.typing) {
                        self.sync_paste();
                    }
                    self.update_preview().await;
                }
                Some(Hit::Key(key)) => self.on_home_key(key).await,
                Some(Hit::Section(section)) => self.go_section(section).await,
                Some(Hit::Tab(_)) => {}
                // Links are a proposal's: after one, the preview holds a session.
                Some(Hit::Preview) if self.proposal().is_some() => {
                    if let Some(url) = self.proposal_link_at(m.x, m.y) {
                        self.open_url(&url);
                    }
                }
                Some(Hit::Preview) | None => {}
            },
            MouseKind::WheelUp | MouseKind::WheelDown => {
                let down = m.kind == MouseKind::WheelDown;
                if hit == Some(Hit::Preview) && self.proposal().is_some() {
                    self.scroll_proposal_rows(if down { WHEEL_ROWS } else { -WHEEL_ROWS });
                } else {
                    let key = if down { HomeKey::Down } else { HomeKey::Up };
                    self.on_home_key(key).await;
                }
            }
            _ => {}
        }
    }

    /// The keys a press or the wheel stands for over the open section page's
    /// list (backlog #281): ↩ on the selected row, j/k to another, j/k a notch.
    /// None off the rows, or with no list page open.
    fn page_mouse_keys(&self, m: &Mouse) -> Option<Vec<u8>> {
        let hits = if let Some(page) = &self.backlog {
            &page.hits
        } else if let Some(page) = &self.prs {
            &page.hits
        } else if let Some(page) = &self.memory {
            &page.hits
        } else if let Some(page) = &self.digest {
            &page.hits
        } else {
            return None;
        };
        match m.kind {
            MouseKind::Press => hits.click(m.x, m.y),
            MouseKind::WheelDown => Some(b"j".to_vec()),
            MouseKind::WheelUp => Some(b"k".to_vec()),
            _ => None,
        }
    }

    /// `keys` to the open section page, as if typed there.
    async fn page_keys(&mut self, keys: &[u8]) {
        if self.backlog.is_some() {
            self.backlog_keys(keys).await;
        } else if self.prs.is_some() {
            self.prs_keys(keys).await;
        } else if self.memory.is_some() {
            self.memory_keys(keys).await;
        } else if self.digest.is_some() {
            self.digest_keys(keys).await;
        } else if self.docs.is_some() {
            self.docs_keys(keys).await;
        } else if self.wiki.is_some() {
            self.wiki_keys(keys).await;
        } else if self.supervisor.is_some() {
            self.supervisor_keys(keys).await;
        } else if self.reports_page.is_some() {
            self.reports_keys(keys).await;
        } else if self.jobs_page.is_some() {
            self.jobs_keys(keys).await;
        } else if self.chats_page.is_some() {
            self.chats_keys(keys).await;
        } else if self.watch.is_some() {
            self.watch_keys(keys).await;
        }
    }

    /// Takes the mouse on the home screen: clicks, no motion. Written once per
    /// detach; attaching writes its own modes (`update_capture`).
    fn capture_home(&mut self) {
        if self.home_captured {
            return;
        }
        self.home_captured = true;
        let mut out = term::outer();
        // Focus reports too, to read the pull requests on show again when you come
        // back (backlog #800). Attached, they're the program's (`write_modes`).
        let (off, on) = (mouse::CAPTURE_OFF, mouse::CAPTURE_ON);
        let _ = write!(out, "{off}{on}\x1b[?1004h");
        let _ = out.flush();
    }

    /// Keys on the home screen.
    async fn home_input(&mut self, bytes: &[u8]) {
        // An Alt-n earlier in the read ended its run: home is behind that page.
        if self.needing_over() {
            return Box::pin(self.needing_input(bytes.to_vec())).await;
        }
        let mut answered = false;
        for (key, end) in home_keys_at(bytes, &self.settings.keys) {
            // One answer a read: after it the queue moves, and a second digit
            // (a paste, a held key) could land on another session.
            if let HomeKey::Answer(_) = key
                && std::mem::replace(&mut answered, true)
            {
                continue;
            }
            Box::pin(self.on_home_key(key)).await;
            // The rest of the read goes to what the key opened: a page, a dialog,
            // a prompt or a session. Home is behind it, out of sight (backlog #644).
            let rest = &bytes[end..];
            if !rest.is_empty() && !self.home_has_keys() {
                // A mouse report the read cut off comes after these, not before.
                let cut = std::mem::take(&mut self.partial);
                Box::pin(self.on_input(rest.to_vec())).await;
                self.partial.extend(cut);
                return;
            }
        }
    }

    /// Nothing is over the home screen: its own keys act on what the user sees.
    /// What `on_input` and `home_screen_keys` ask before they get to it.
    fn home_has_keys(&self) -> bool {
        self.view.is_none()
            && !self.page_open()
            && !self.help
            && !self.keys_open
            && self.switcher.is_none()
            && !self.mini_open()
            && self.web_page.is_none()
            && self.conn_page.is_none()
            && self.keys_page.is_none()
            && self.settings_cursor.is_none()
            && self.renaming.is_none()
            && self.reviewing.is_none()
            && self.run.is_none()
            && self.batch.is_none()
            && !self.composing()
    }

    /// Keys while attached: scrollback keys when scrolled back, else the program's.
    async fn on_keys(&mut self, bytes: Vec<u8>) {
        if self.renaming.is_some() {
            return self.rename_keys(&bytes).await;
        }
        if self.menu.is_some() {
            return self.menu_keys(&bytes).await;
        }
        if self.reviewing.is_some() {
            return self.review_keys(&bytes).await;
        }
        if self.tab_mode {
            return self.tab_keys(&bytes).await;
        }
        // The docs beside the session have the keyboard, but for the direct
        // keys, which do what they do everywhere.
        if self.beside_shown() {
            let Some((i, action, len)) = find_direct(&bytes, &self.settings.keys) else {
                return self.beside_keys(&bytes).await;
            };
            self.beside_keys(&bytes[..i]).await;
            let after = bytes[i + len..].to_vec();
            if action == Action::Tabs {
                self.open_actions();
                return Box::pin(self.tab_keys(&after)).await;
            }
            self.on_direct(action).await;
            return Box::pin(self.after_direct(&after)).await;
        }
        self.option_hint(&bytes);
        let Some(view) = &mut self.view else { return };
        view.selection = None;
        // The re-entry card is read once: typing anything takes it down.
        view.reentry = None;
        let page = view.rows.len().max(2) as i64 - 1;
        let mut rest: &[u8] = &bytes;
        if view.scroll.is_none() && !view.modes.alt_screen && rest.starts_with(SHIFT_PAGE_UP) {
            // Shift-PageUp scrolls back, as in most terminals. A full-screen program
            // has no scrollback and gets the key.
            rest = &rest[SHIFT_PAGE_UP.len()..];
            self.scroll_by(-page).await;
        }
        if self.view.as_ref().is_some_and(|v| v.scroll.is_some()) {
            rest = self.scroll_keys(rest, page).await;
        }
        if rest.is_empty() {
            return;
        }
        let Some(view) = &self.view else { return };
        let id = view.id;
        match find_direct(rest, &self.settings.keys) {
            Some((i, action, len)) => {
                if i > 0 {
                    self.catch_up_typed(id, &rest[..i]);
                    let _ = self.client.input(id, rest[..i].to_vec());
                }
                let after = &rest[i + len..];
                if action == Action::Tabs {
                    self.open_actions();
                    // Keys typed right after ^\ in the same read belong to the strip.
                    return Box::pin(self.tab_keys(after)).await;
                }
                self.on_direct(action).await;
                // Keys typed right after it in the same read go where it led.
                Box::pin(self.after_direct(after)).await;
            }
            None => {
                let keys = match self.image_paste(rest).await {
                    Some(paste) => paste,
                    None => rest.to_vec(),
                };
                self.catch_up_typed(id, &keys);
                let _ = self.client.input(id, keys);
            }
        }
    }

    /// An agent's image-paste key with an image on the clipboard: the saved image's
    /// path, to paste in the key's place (see `clip`).
    async fn image_paste(&self, keys: &[u8]) -> Option<Vec<u8>> {
        let view = self.view.as_ref()?;
        let session = self.sessions.iter().find(|s| s.id == view.id)?;
        if !clip::is_image_key(keys) || !clip::pastes_image_path(&session.status.agent) {
            return None;
        }
        let bracketed = view.modes.bracketed_paste;
        let dir = valkyrie_proto::pastes::dir();
        // The TUI waits for it, so a clipboard that never answers (a hung owner,
        // broken WSL interop) gives up and the key goes through as typed.
        let read = tokio::task::spawn_blocking(move || clip::save_image(&dir));
        let path = tokio::time::timeout(Duration::from_secs(3), read)
            .await
            .ok()?
            .ok()??;
        Some(clip::paste_text(&path, bracketed))
    }

    /// Keys that came in the same read as a direct key, after it.
    async fn after_direct(&mut self, keys: &[u8]) {
        if keys.is_empty() {
            return;
        }
        if self.switcher.is_some() {
            self.switcher_input(keys.to_vec()).await;
        } else if self.needing_over() {
            Box::pin(self.needing_input(keys.to_vec())).await;
        } else if self.backlog.is_some() {
            self.backlog_keys(keys).await;
        } else if self.menu.is_some() {
            self.menu_keys(keys).await;
        } else if self.view.is_some() {
            self.on_keys(keys.to_vec()).await;
        } else {
            self.home_input(keys).await;
        }
    }

    /// Does what a direct key says, attached or from home.
    async fn on_direct(&mut self, action: Action) {
        let here = self.view.as_ref().map(|v| v.id);
        match action {
            // Attached, `on_keys` hands the strip the keyboard; home has no strip.
            Action::Tabs => {}
            Action::NewTab => self.new_shell(self.attached_cwd()).await,
            Action::Home => {
                if here.is_some() {
                    self.detach().await;
                }
            }
            Action::Tab(i) => match self.tab_session(i as usize).map(|s| s.id) {
                Some(id) => self.switch_to(id).await,
                None => self.say(format!("no tab {}", i + 1)),
            },
            Action::NextTab | Action::PrevTab => {
                let step = if action == Action::NextTab { 1 } else { -1 };
                let n = self.tabs().len() as isize;
                if n == 0 {
                    return;
                }
                // From home, forward is the first tab and back the last.
                let i = match self.attached_index() {
                    Some(i) => (i as isize + step).rem_euclid(n),
                    None if step > 0 => 0,
                    None => n - 1,
                };
                if let Some(id) = self.tab_session(i as usize).map(|s| s.id) {
                    self.switch_to(id).await;
                }
            }
            Action::Needing => self.next_needing().await,
            Action::Last => {
                match self
                    .previous
                    .filter(|&id| self.sessions.iter().any(|s| s.id == id))
                {
                    Some(id) => self.switch_to(id).await,
                    None => self.say("no tab to go back to".into()),
                }
            }
            Action::Close => {
                if let Some(id) = here {
                    self.open_menu(id, MENU_CLOSE);
                }
            }
            Action::Pane => self.cycle_focus(1),
            Action::Zoom => self.toggle_zoom(),
            Action::Mini => self.toggle_mini().await,
            Action::Sessions => self.open_switcher(),
            Action::Capture => {
                self.open_backlog().await;
                if let Some(page) = &mut self.backlog {
                    page.typing = Some(backlog::Typing::add());
                    page.capture = true;
                }
            }
        }
    }

    /// Find a session, on the attached one's row.
    fn open_switcher(&mut self) {
        let here = self.view.as_ref().map(|v| v.id);
        let at = self
            .listed()
            .iter()
            .position(|s| Some(s.id) == here)
            .unwrap_or(0);
        self.tab_mode = false;
        self.switcher = Some(switcher::Switcher::new(at));
    }

    /// The sessions Find a session lists: the Inbox's, in tab order, that match
    /// what's typed.
    fn switcher_shown(&self) -> Vec<&SessionInfo> {
        let query = self.switcher.as_ref().map_or("", |s| s.query.text());
        self.listed()
            .into_iter()
            .filter(|s| switcher::matches(s, query))
            .collect()
    }

    /// Find a session over the whole screen, which dims; its keys on the footer.
    fn draw_switcher(&self, frame: &mut ratatui::Frame) {
        let Some(sw) = &self.switcher else { return };
        let t = self.settings.theme;
        let area = frame.area();
        dim(frame, area, t);
        let [body, footer] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(area);
        // The dialog's inside, as `Switcher::draw` sizes it.
        let width =
            (body.width.saturating_sub(4).min(switcher::MAX_WIDTH) as usize).saturating_sub(2);
        let now = now_ms();
        let spin = (now / SPIN_EVERY.as_millis() as u64) as usize;
        let rows = self
            .switcher_shown()
            .iter()
            .map(|s| inbox_session_row(s, self.tab_of(s.id), now, spin, width, t))
            .collect();
        sw.draw(frame, body, footer, rows, self.sessions.len(), t);
    }

    /// Keys and clicks while Find a session is open: a click on a row attaches
    /// it, one off the rows closes it; Ctrl-] closes it and goes home.
    async fn switcher_input(&mut self, mut bytes: Vec<u8>) {
        if let Some(cut) = mouse::unfinished(&bytes) {
            self.partial = bytes.split_off(cut);
        }
        for input in mouse::split(&bytes) {
            let Some(sw) = &self.switcher else { break };
            match input {
                Input::Mouse(m) if m.kind == MouseKind::Press => {
                    let at = sw.row_at(m.x, m.y);
                    let id = at.and_then(|i| self.switcher_shown().get(i).map(|s| s.id));
                    self.switcher = None;
                    if let Some(id) = id {
                        self.switcher_attach(id).await;
                    }
                }
                Input::Mouse(_) => {}
                Input::Bytes(keys) => {
                    let mut rest: &[u8] = &keys;
                    while !rest.is_empty() {
                        let key = switcher::next_key(rest);
                        rest = &rest[key.len()..];
                        if key == [keys::HOME_KEY] {
                            self.switcher = None;
                            self.on_direct(Action::Home).await;
                            break;
                        }
                        let shown: Vec<SessionId> =
                            self.switcher_shown().iter().map(|s| s.id).collect();
                        let Some(sw) = &mut self.switcher else { break };
                        match sw.key(key, &shown, &self.settings.keys) {
                            switcher::Outcome::Stay => continue,
                            switcher::Outcome::Close => self.switcher = None,
                            switcher::Outcome::Attach(id) => {
                                self.switcher = None;
                                self.switcher_attach(id).await;
                            }
                        }
                        break;
                    }
                    // What came after the key that closed it goes where it led.
                    if !rest.is_empty() {
                        return Box::pin(self.on_input(rest.to_vec())).await;
                    }
                }
            }
        }
    }

    /// Attaches the session picked in Find a session; from home, the section's
    /// page waits for you to come back to it.
    async fn switcher_attach(&mut self, id: SessionId) {
        if self.view.is_some() {
            return self.switch_to(id).await;
        }
        self.park();
        self.switch_to(id).await;
        self.unpark_unless_attached();
    }

    /// Whether `key` is the one tab mode is mapped to.
    fn is_tabs_key(&self, key: &[u8]) -> bool {
        self.settings
            .keys
            .get(Action::Tabs)
            .map(Key::bytes)
            .as_deref()
            == Some(key)
    }

    /// The attached tab's place among the tabs.
    fn attached_index(&self) -> Option<usize> {
        self.tab_of(self.view.as_ref()?.id)
    }

    /// The session tab `i` shows (see `face`).
    fn tab_session(&self, i: usize) -> Option<&SessionInfo> {
        let tabs = self.tabs();
        let tab = tabs.get(i)?;
        Some(&self.sessions[self.face(tab)])
    }

    /// The session's actions (`^\\`), from the panel's top, nothing armed.
    fn open_actions(&mut self) {
        self.tab_mode = true;
        self.session_ship = None;
        self.keys_top = 0;
    }

    /// Scrolls the keys popup, or the panel of a session's actions, `step` rows.
    fn scroll_keys_popup(&mut self, step: i16) {
        let over = self.shown_keys.over;
        // It may have grown shorter since the last step.
        let top = self.keys_top.min(over);
        self.keys_top = top.saturating_add_signed(step).min(over);
    }

    /// Keys in tab mode: one acts on the attached tab, then the keyboard goes back
    /// to the session. Getting around (tabs, home, panes, what needs you) is the
    /// direct keys' (`keys`), so tab mode keeps only what they don't do. Keys after
    /// the one that hands the keyboard back go to the session.
    async fn tab_keys(&mut self, mut keys: &[u8]) {
        let toggle = self.settings.keys.get(Action::Tabs).map(Key::bytes);
        while self.tab_mode && !keys.is_empty() {
            let armed = self.session_ship.take();
            // Tab mode's own key gives the keyboard back.
            if let Some(toggle) = &toggle
                && keys.starts_with(toggle)
            {
                keys = &keys[toggle.len()..];
                self.tab_mode = false;
                continue;
            }
            // The capture key works here too, so a thought isn't lost to the strip.
            if let Some((Action::Capture, len)) = self.settings.keys.at(keys) {
                self.tab_mode = false;
                self.on_direct(Action::Capture).await;
                return self.backlog_keys(&keys[len..]).await;
            }
            let key = next_key(keys);
            // A lone Esc is a key; Esc with more after it is Alt plus that key.
            let whole = key.len() == keys.len();
            keys = &keys[key.len()..];
            match key {
                b"," => {
                    self.tab_mode = false;
                    self.settings_cursor = Some(0);
                    return self.settings_keys(keys).await;
                }
                // The strip stays in tab mode, so you see the change and can undo it.
                b"m" => self.change(Field::TabDetail, 1),
                b"r" => {
                    if let Some(view) = &self.view {
                        let name = self
                            .sessions
                            .iter()
                            .find(|s| s.id == view.id)
                            .map_or_else(|| view.name.clone(), |s| s.name.clone());
                        self.renaming = Some((view.id, edit::LineEdit::new(name)));
                        self.tab_mode = false;
                        // What follows `r` in the same read is the new name.
                        return Box::pin(self.rename_keys(keys)).await;
                    }
                }
                // The intent of the item it's on, in your editor.
                b"I" => {
                    self.tab_mode = false;
                    let item = self.view.as_ref().and_then(|v| self.open_item_on(v.id));
                    match item.map(|i| i.id) {
                        Some(id) => self.edit_intent(id, None).await,
                        None => self.say("this session isn't on a backlog item".into()),
                    }
                    return;
                }
                // Ships the item it's on, pressed twice; the session stays.
                b"X" => {
                    let item = self.view.as_ref().and_then(|v| self.open_item_on(v.id));
                    match item.map(|i| i.id) {
                        Some(id) if armed == Some(id) => {
                            self.tab_mode = false;
                            self.ship_here(id).await;
                            return;
                        }
                        // The panel's row asks, with what it would leave behind.
                        Some(id) => self.session_ship = Some(id),
                        None => {
                            self.tab_mode = false;
                            self.say("this session isn't on an open backlog item".into());
                            return;
                        }
                    }
                }
                // Where its item is: its feature in Features, and itself in Flow (backlog
                // #752). Esc there comes back to the session.
                b"f" => {
                    self.tab_mode = false;
                    let feature = self.view.as_ref().and_then(|v| self.feature_of(v.id));
                    match feature {
                        Some(id) => self.open_features(Some(id)).await,
                        None => self.say("its item isn't a piece of a feature".into()),
                    }
                    return;
                }
                b"F" => {
                    self.tab_mode = false;
                    let session = self.view.as_ref().map(|v| v.id);
                    match session.and_then(|s| Some((self.flowing_on(s)?, s))) {
                        Some((item, session)) => self.open_flow_at(item, session).await,
                        None => self.say("this session isn't on an item under way".into()),
                    }
                    return;
                }
                // Splits of the focused pane, vim's way round: `s` below, `v` beside.
                b"s" | b"v" | b"S" | b"V" => {
                    self.tab_mode = false;
                    let side = match key {
                        b"s" => Side::Down,
                        b"v" => Side::Right,
                        b"S" => Side::Up,
                        _ => Side::Left,
                    };
                    self.split(side).await;
                }
                b"z" => {
                    self.tab_mode = false;
                    self.toggle_zoom();
                }
                b"/" => {
                    self.tab_mode = false;
                    self.open_switcher();
                    return Box::pin(self.switcher_input(keys.to_vec())).await;
                }
                // The docs this session wrote, beside it; again, they close.
                b"D" => {
                    self.tab_mode = false;
                    if self.beside_shown() && !self.diff_shown() {
                        self.close_beside();
                    } else {
                        self.open_beside(None).await;
                    }
                    return;
                }
                // Its changes, in the same column; again, they close.
                b"C" => {
                    self.tab_mode = false;
                    if self.diff_shown() {
                        self.close_beside();
                    } else {
                        self.open_diff().await;
                    }
                    return;
                }
                b"p" => {
                    self.tab_mode = false;
                    self.open_focused_pane_menu();
                    return Box::pin(self.menu_keys(keys)).await;
                }
                b"b" => {
                    self.tab_mode = false;
                    match self.toast_proposal() {
                        Some(id) => self.open_backlog_at(id).await,
                        None => self.open_backlog().await,
                    }
                    return;
                }
                // What the agent here asks you to accept, to read. It goes before a
                // toast's proposal: one that pops as you press it is never accepted.
                b"a" if self.ask_row() => {
                    self.tab_mode = false;
                    self.open_ask_here().await;
                    return;
                }
                // The backlog proposal on the toast, answered without leaving.
                b"a" | b"x" => {
                    self.tab_mode = false;
                    self.answer_proposal(key == b"a").await;
                }
                b"d" => {
                    self.tab_mode = false;
                    if self.proposals.is_empty() {
                        if let Some(view) = &mut self.view {
                            view.notice("no decisions to review".into());
                        }
                    } else {
                        self.reviewing = Some(0);
                        return Box::pin(self.review_keys(keys)).await;
                    }
                }
                [DETACH_KEY] => {
                    self.tab_mode = false;
                    self.detach().await;
                    return;
                }
                // The key sheet, over the session; its keys are the sheet's.
                b"?" => {
                    self.tab_mode = false;
                    self.help = true;
                    return;
                }
                b"q" => self.tab_mode = false,
                b"\x1b" if whole => self.tab_mode = false,
                _ => self.scroll_keys_popup(keysheet::scroll_step(key)),
            }
        }
        if !keys.is_empty() && self.view.is_some() {
            Box::pin(self.on_keys(keys.to_vec())).await;
        }
    }

    /// Keys while a name is being typed: Enter saves (blank: back to the directory's
    /// name), Esc cancels, and the rest edit it (`LineEdit::key`).
    async fn rename_keys(&mut self, mut keys: &[u8]) {
        let mut typed = Vec::new();
        while self.renaming.is_some() && !keys.is_empty() {
            let key = next_key(keys);
            let whole = key.len() == keys.len();
            keys = &keys[key.len()..];
            if key.len() == 1 && key[0] >= 0x20 && key[0] != 0x7f {
                typed.push(key[0]);
                continue;
            }
            let tabs = self.is_tabs_key(key);
            let Some((id, name)) = &mut self.renaming else {
                break;
            };
            name.insert(&String::from_utf8_lossy(&std::mem::take(&mut typed)));
            name.truncate(NAME_MAX);
            match key {
                b"\r" | b"\n" => {
                    let (id, name) = (*id, name.text().trim().to_string());
                    self.renaming = None;
                    let name = (!name.is_empty()).then_some(name);
                    if let Err(e) = self.client.rename(id, name).await {
                        self.say(format!("rename failed: {e:#}"));
                    }
                    self.refresh().await;
                }
                b"\x1b" if whole => self.renaming = None,
                [0x03] => self.renaming = None,
                _ if tabs => self.renaming = None,
                k => {
                    name.key(k);
                }
            }
        }
        if let Some((_, name)) = &mut self.renaming {
            name.insert(&String::from_utf8_lossy(&typed));
            // A name fits a tab.
            name.truncate(NAME_MAX);
        }
    }

    /// Bracketed paste on in the outer terminal while a backlog prompt is open, so a
    /// multi-line paste reaches it as one, at home too; after, the program's mode.
    fn sync_paste(&mut self) {
        // A backlog prompt, or a search being typed on any page (#273): a
        // pasted line break mustn't end it.
        let want = self.backlog.as_ref().is_some_and(|p| p.typing.is_some())
            || self.searching()
            || self.composing()
            || self.noting_ask();
        let program = self.view.as_ref().is_some_and(|v| v.modes.bracketed_paste);
        let Some(final_byte) = paste_change(want, self.paste_forced, program) else {
            return;
        };
        self.paste_forced = want;
        let mut out = term::outer();
        let _ = write!(out, "\x1b[?2004{final_byte}");
        let _ = out.flush();
    }

    /// An attached session's bar, and a toast on the row over it.
    fn draw_session_bar(&self, frame: &mut ratatui::Frame, view: &Attached, body: Rect, bar: Rect) {
        self.bar_cols.set(bar.width);
        let panel = style::Style::new().bg(self.settings.theme.panel);
        if self.ask_row() && bar.y > body.y {
            self.draw_ask_row(frame, Rect::new(body.x, bar.y - 1, body.width, 1));
        }
        // A toast takes its own row over the bar for its few seconds, never the
        // bar's own line, which it would push off (rule 9, backlog #203).
        if let Some(toast) = self.toast()
            && bar.y > body.y
        {
            let row = Rect::new(body.x, bar.y - 1, body.width, 1);
            frame.render_widget(ratatui::widgets::Clear, row);
            frame.render_widget(
                Paragraph::new(Line::from(self.toast_line(toast))).style(panel),
                row,
            );
        }
        frame.render_widget(Paragraph::new(self.bar(view).line).style(panel), bar);
    }

    /// Over a section's page, the row above its keys: a toast, else what a key
    /// said, as at home (rule 9: never the hint line).
    fn draw_said(&self, frame: &mut ratatui::Frame) {
        // Over a section's page, a toast takes the row above its keys, as at
        // home (rule 9: never the hint line).
        let t = self.settings.theme;
        let area = frame.area();
        // Not over the backlog's own dialog (the launch form).
        let dialog = self
            .backlog
            .as_ref()
            .is_some_and(|p| matches!(p.typing, Some(backlog::Typing::Launch(_))));
        // What a key said goes there too: a refusal, or where an editor's
        // text was kept, is seen on the page that said it (backlog #277).
        let said = match self.toast() {
            Some(toast) => Some(Line::from(self.toast_line(toast))),
            None if !self.status.is_empty() => {
                Some(Line::from(format!(" {} ", self.status).fg(t.fg).bold()))
            }
            None => None,
        };
        if self.view.is_none()
            && self.page_open()
            && !dialog
            && area.height > 2
            && let Some(said) = said
        {
            let row = Rect::new(area.x, area.bottom() - 2, area.width, 1);
            frame.render_widget(ratatui::widgets::Clear, row);
            frame.render_widget(
                Paragraph::new(said).style(style::Style::new().bg(t.panel)),
                row,
            );
        }
    }

    /// A section's page is over home: Backlog, Memory, History, or one of the
    /// pages reached by a key (Docs, Wiki, PRs, the supervisor).
    fn page_open(&self) -> bool {
        self.needing_over() || self.section_open()
    }

    fn section_open(&self) -> bool {
        self.backlog.is_some()
            || self.memory.is_some()
            || self.digest.is_some()
            || self.docs.is_some()
            || self.wiki.is_some()
            || self.prs.is_some()
            || self.supervisor.is_some()
            || self.reports_page.is_some()
            || self.jobs_page.is_some()
            || self.chats_page.is_some()
            || self.watch.is_some()
    }

    /// A page's `/` search is being typed.
    fn searching(&self) -> bool {
        self.backlog.as_ref().is_some_and(|p| p.search.typing)
            || self.memory.as_ref().is_some_and(|p| p.search.typing)
            || self.docs.as_ref().is_some_and(|p| p.search.typing)
            || self.wiki.as_ref().is_some_and(|p| p.search.typing)
            || self.prs.as_ref().is_some_and(|p| p.search.typing)
            || self.supervisor.as_ref().is_some_and(|p| p.search.typing)
    }

    /// The program's modes as the outer terminal should have them: a backlog prompt
    /// keeps bracketed paste on (`sync_paste`).
    fn outer_modes(&self, m: Modes) -> Modes {
        forced_modes(m, self.paste_forced)
    }

    /// Back to a plain shell's modes; `sync_paste` turns paste back on if a prompt
    /// is still open.
    fn reset_outer_modes(&mut self) {
        let _ = reset_terminal_modes();
        self.on_screen.cleared();
        self.paste_forced = false;
        self.home_captured = false;
    }

    /// A Mac's Option typed a character where an Alt key was meant (the terminal
    /// doesn't send Option as Meta): says where to change that, until an Alt key has
    /// come through. The character still goes to the program.
    fn option_hint(&mut self, bytes: &[u8]) {
        // Alt keys are two bytes, Esc and the key; control keys one.
        if let Some((_, 2)) = self.settings.keys.at(bytes) {
            self.alt_works = true;
        }
        let meant = keys::option_typed(bytes).and_then(|k| self.settings.keys.action(Key::Alt(k)));
        if self.alt_works || meant.is_none() {
            return;
        }
        let fix = keys::option_fix(|var| std::env::var(var).ok());
        let text = format!("⌥ isn't alt in this terminal · {fix}");
        match &mut self.view {
            Some(view) => view.notice_for(text, OPTION_HINT_FOR),
            None => self.status = text,
        }
    }

    /// A message in the bar: the attached session's, else the home screen's.
    fn say(&mut self, text: String) {
        match &mut self.view {
            Some(view) => view.notice(text),
            None => self.status = text,
        }
    }

    /// Attaches to `id` from another session, unless it is the one already attached.
    async fn switch_to(&mut self, id: SessionId) {
        if self.others.iter().any(|p| p.id == id) {
            self.focus(id);
        } else if self.view.as_ref().is_none_or(|v| v.id != id) {
            self.attach(id).await;
        }
    }

    /// The attached session's directory, for a new shell started beside it.
    fn attached_cwd(&self) -> Option<PathBuf> {
        let id = self.view.as_ref()?.id;
        Some(self.sessions.iter().find(|s| s.id == id)?.cwd.clone())
    }

    /// The composer has the keys: typing, on its row, at home.
    fn composing(&self) -> bool {
        self.composer.typing && self.view.is_none() && self.row() == Some(InboxRow::Compose)
    }

    /// The composer, typing: its row selected, `with` the draft (`#`).
    async fn compose_focus(&mut self, with: &str) {
        self.cursor_moved = true;
        self.selected = self.compose_at();
        self.home_detail = false;
        self.composer.focus(with);
        self.sync_paste();
        // The pickers' list, for tab; a slow daemon leaves the last one.
        self.load_repos().await;
        self.update_preview().await;
    }

    /// The repositories tab steps through, and what ↩ starts with.
    fn compose_defaults(&self) -> (Vec<PathBuf>, compose::Defaults) {
        let known: Vec<PathBuf> = self
            .repo_list
            .repos
            .iter()
            .map(|r| r.path.clone())
            .collect();
        let repos = compose::repos(&known, &self.items);
        let d = compose::defaults(&self.composer, &repos, &self.items);
        (repos, d)
    }

    /// The steering profile new sessions in `dir` get (backlog #453).
    fn folder_profile(&self, dir: &Path) -> valkyrie_proto::ContextProfile {
        valkyrie_proto::repos::profile_for(&self.repo_list.profiles, dir)
    }

    /// ^t in the composer: the next steering profile for the folder it starts
    /// in, kept by the daemon as that folder's default.
    async fn step_steering(&mut self) {
        let (_, d) = self.compose_defaults();
        let dir = compose::folder(&d);
        let next = self.folder_profile(&dir).next();
        let edit = valkyrie_proto::RepoEdit::Profile {
            path: dir.clone(),
            profile: Some(next),
        };
        match self.client.repo_edit(edit).await {
            Ok(list) => {
                self.repo_list = list;
                let place = valkyrie_context::repos::label(&dir, &valkyrie_proto::home_dir());
                let what = match next {
                    valkyrie_proto::ContextProfile::Full => "full: decisions, backlog and policies",
                    valkyrie_proto::ContextProfile::Lean => "lean: a short start, nothing after",
                    valkyrie_proto::ContextProfile::None => "none: the raw agent",
                };
                self.say(format!("New sessions in {place}: {what}"));
            }
            Err(e) => self.say(format!("{e:#}")),
        }
    }

    /// The `#` search's matches.
    fn compose_found(&self) -> Vec<compose::Found> {
        match self.composer.item_query() {
            Some(q) => compose::find(q, &self.items, &self.sessions, self.boot()),
            None => Vec::new(),
        }
    }

    /// Keys while the composer is typing: they're the draft's, not the Inbox's.
    async fn compose_keys(&mut self, bytes: &[u8]) {
        for did in self.composer.keys(bytes) {
            match did {
                compose::Composed::Kept => {}
                compose::Composed::Done => self.sync_paste(),
                compose::Composed::Repo => {
                    let (repos, d) = self.compose_defaults();
                    self.composer.repo = Some(compose::step_repo(&d, &repos));
                }
                compose::Composed::Agent => {
                    let (_, d) = self.compose_defaults();
                    self.composer.agent = Some(compose::step_agent(&d));
                }
                compose::Composed::Steering => self.step_steering().await,
                compose::Composed::Start if self.composer.item_query().is_some() => {
                    self.compose_pick().await
                }
                // Several lines: one session each, checked first (#280).
                compose::Composed::Start if self.composer.task().contains('\n') => {
                    self.open_batch();
                    return;
                }
                compose::Composed::Start => self.compose_start().await,
                compose::Composed::File => self.compose_file().await,
            }
            // A start attached: the rest of the read is the session's.
            if self.view.is_some() {
                return;
            }
        }
        let found = self.compose_found().len();
        self.composer.pick = self.composer.pick.min(found.saturating_sub(1));
    }

    /// ↩ on a draft of several lines: the Start agents dialog, a row each.
    fn open_batch(&mut self) {
        let (repos, d) = self.compose_defaults();
        let b = batch::Batch::new(self.composer.task(), &d, &repos);
        if b.rows.is_empty() {
            return;
        }
        self.batch = Some(b);
        self.composer.typing = false;
        self.sync_paste();
    }

    /// Keys while Start agents is open: the dialog's alone.
    async fn batch_keys(&mut self, bytes: &[u8]) {
        let (repos, _) = self.compose_defaults();
        let Some(b) = &mut self.batch else { return };
        for did in b.keys(bytes, &repos) {
            match did {
                // Back to the draft, as the rows now have it, typing again.
                batch::Did::Back => {
                    if let Some(b) = self.batch.take()
                        && !b.rows.is_empty()
                    {
                        self.composer.text = b.draft();
                    }
                    self.composer.typing = true;
                    self.sync_paste();
                }
                batch::Did::Start => self.start_batch().await,
            }
        }
    }

    /// ↩ in Start agents: a session for every row, each in a worktree of its
    /// own. Started rows leave the dialog; one that failed stays, with why,
    /// to change and try again. Nothing attaches: they're several.
    async fn start_batch(&mut self) {
        let Some(mut b) = self.batch.take() else {
            return;
        };
        let size = self.session_size().unwrap_or(Size { cols: 80, rows: 24 });
        let mut started: Vec<String> = Vec::new();
        let mut left = Vec::new();
        for mut row in b.rows.drain(..) {
            let spec = compose::spawn_spec(&row.defaults(), &row.task, size, spawn_env());
            match self.client.spawn(spec).await {
                Ok(info) => started.push(info.name),
                Err(e) => {
                    row.failed = Some(format!("{e:#}"));
                    left.push(row);
                }
            }
        }
        self.refresh().await;
        let n = started.len();
        let said = format!("started {n} session{}", if n == 1 { "" } else { "s" });
        if left.is_empty() {
            self.composer.clear();
            self.say(said);
            return;
        }
        b.rows = left;
        b.cursor = 0;
        let failed = b.rows.len();
        self.batch = Some(b);
        self.say(format!(
            "{said}, {failed} couldn't start: tab or shift-tab, then ↩"
        ));
    }

    /// ↩: starts the agent on the task in a worktree of its own and attaches
    /// (a shell starts in the repository itself).
    async fn compose_start(&mut self) {
        let (_, d) = self.compose_defaults();
        let size = self.session_size().unwrap_or(Size { cols: 80, rows: 24 });
        let spec = compose::spawn_spec(&d, self.composer.task(), size, spawn_env());
        match self.client.spawn(spec).await {
            Ok(info) => {
                self.composer.clear();
                self.composer.typing = false;
                self.sync_paste();
                self.refresh().await;
                self.attach(info.id).await;
            }
            Err(e) => self.say(format!("couldn't start it: {e:#}")),
        }
    }

    /// ^f: the draft as a backlog item in the repository shown. Typed by you,
    /// so a real item, not a proposal.
    async fn compose_file(&mut self) {
        let task = self.composer.task().to_owned();
        if task.is_empty() || self.composer.item_query().is_some() {
            return self.say("type a task to file it".into());
        }
        let (_, d) = self.compose_defaults();
        let (title, body) = compose::as_item(&task);
        let item = valkyrie_proto::NewItem {
            title,
            body,
            cwd: d.repo,
            ..Default::default()
        };
        match self.client.add_item(item).await {
            Ok(item) => {
                self.composer.clear();
                self.composer.typing = false;
                self.sync_paste();
                self.say(format!("filed {}: {}", compose::label(&item), item.title));
            }
            Err(e) => self.say(format!("couldn't file it: {e:#}")),
        }
    }

    /// ↩ on a `#` match: a ready item starts, one with a session opens it.
    async fn compose_pick(&mut self) {
        let found = self.compose_found();
        let Some(f) = found.get(self.composer.pick).cloned() else {
            return self.say("no open item matches".into());
        };
        match f.what {
            compose::Can::Start => self.compose_launch(f.id).await,
            compose::Can::Open(id, _) => {
                self.composer.clear();
                self.composer.typing = false;
                self.sync_paste();
                self.attach(id).await;
            }
            compose::Can::No(why) => self.say(format!("{} is {why}", f.label)),
        }
    }

    /// `s` on the composer: the top ready item, without typing.
    async fn start_ready(&mut self) {
        let top = compose::ready(&self.items, &self.sessions, self.boot())
            .first()
            .map(|i| i.id);
        match top {
            Some(id) => self.compose_launch(id).await,
            None => self.say("nothing ready in the backlog".into()),
        }
    }

    /// Starts backlog item `id` as the backlog's ↩ does, and attaches.
    async fn compose_launch(&mut self, id: u32) {
        let Some(item) = self.items.iter().find(|i| i.id == id) else {
            return;
        };
        // What it last ran (decision #46), else the agent picked here, as the web
        // app's composer has it.
        let picked = self
            .composer
            .agent
            .and_then(|i| backlog::briefed(compose::AGENTS[i % compose::AGENTS.len()].0));
        let agent = match item.launch {
            Some(_) => backlog::last_agent(item),
            None => picked.unwrap_or("claude"),
        };
        let size = self.session_size().unwrap_or(Size { cols: 80, rows: 24 });
        match self.client.launch_item(id, agent, true, size, None).await {
            Ok(info) => {
                self.composer.clear();
                self.composer.typing = false;
                self.sync_paste();
                self.refresh().await;
                self.attach(info.id).await;
            }
            Err(e) => self.say(format!("couldn't start it: {e:#}")),
        }
    }

    /// The supervisor at a glance, for the composer's last line.
    async fn load_glance(&mut self) {
        let watch = tokio::time::timeout(PREVIEW_WAIT, self.client.supervisor_watch(false)).await;
        let log = tokio::time::timeout(PREVIEW_WAIT, self.client.supervisor_log()).await;
        if let Ok(Ok(w)) = watch {
            self.glance = Some(Glance {
                on: w.on,
                watching: w.own().prs.len(),
                last: match log {
                    Ok(Ok((entries, _))) => entries.into_iter().max_by_key(|e| e.at),
                    _ => self.glance.as_ref().and_then(|g| g.last.clone()),
                },
            });
        }
    }

    /// Starts `$SHELL` (in `cwd`, else the daemon's default) and attaches to it.
    /// A `cwd` that's gone (a worktree swept away under its tab) gives way to the
    /// nearest directory above it that's still there.
    async fn new_shell(&mut self, cwd: Option<PathBuf>) {
        let shell = valkyrie_proto::default_shell();
        let size = self.session_size().unwrap_or(Size { cols: 80, rows: 24 });
        // Another machine's paths can't be looked at here.
        let local = remote().is_none();
        let cwd = if local {
            cwd.and_then(|d| nearest_dir(&d))
        } else {
            cwd
        };
        let mut spec = SpawnSpec {
            command: vec![shell],
            cwd,
            name: None,
            size,
            env: spawn_env(),
            worktree: None,
            hidden: false,
            ..Default::default()
        };
        let mut got = self.client.spawn(spec.clone()).await;
        if got.is_err() && !local && spec.cwd.is_some() {
            spec.cwd = None;
            got = self.client.spawn(spec).await;
        }
        match got {
            Ok(info) => {
                self.refresh().await;
                self.attach(info.id).await;
            }
            Err(e) => self.say(format!("spawn failed: {e:#}")),
        }
    }

    /// A click on the tab strip: switch to that session or start a new shell; a
    /// double click renames, a right click opens the tab's menu.
    async fn tab_click(&mut self, tabs: Rect, m: Mouse) {
        // While dragging, only along the strip matters: the pointer may stray off it.
        let (x, y) = match (self.tab_drag.is_some(), self.settings.tab_side) {
            (false, _) => (m.x, m.y),
            (true, TabSide::Top) => (m.x, tabs.y),
            (true, _) => (tabs.x + tabs.width / 2, m.y),
        };
        let hit = self.tab_hit(tabs, x, y);
        if m.kind == MouseKind::Press {
            self.tab_drag = match hit {
                Some(TabHit::Session(id)) => Some(id),
                _ => None,
            };
        }
        match (m.kind, hit) {
            (MouseKind::Drag, Some(TabHit::Session(over))) => {
                if let Some(id) = self.tab_drag
                    && let Some(to) = self.tab_of(over)
                {
                    self.move_tab(id, to).await;
                }
            }
            (MouseKind::Release, _) => self.tab_drag = None,
            (MouseKind::Press, Some(TabHit::Home)) => {
                self.tab_mode = false;
                self.detach().await;
            }
            (MouseKind::Press, Some(TabHit::Session(id))) => {
                self.tab_mode = false;
                // Terminals don't report double clicks: two presses close together are one.
                let double = self
                    .tab_press
                    .is_some_and(|(last, at)| last == id && at.elapsed() < DOUBLE_CLICK);
                self.tab_press = (!double).then(|| (id, Instant::now()));
                if double {
                    return self.start_rename(id);
                }
                // A click on the attached tab keeps the pane you were in.
                if !self.pane_ids().contains(&id) {
                    self.switch_to(id).await;
                }
            }
            (MouseKind::Press, Some(TabHit::New)) => {
                self.tab_mode = false;
                self.new_shell(self.attached_cwd()).await;
            }
            (MouseKind::Press, Some(TabHit::More)) => self.open_switcher(),
            (MouseKind::RightPress, Some(TabHit::Session(id))) => {
                self.tab_mode = false;
                self.open_menu(id, MENU_RENAME);
            }
            _ => {}
        }
    }

    /// The bar under `view`, the attached session.
    fn bar(&self, view: &Attached) -> Bar {
        let mode = if self.renaming.is_some() {
            BarMode::Renaming
        } else if self.menu.is_some() {
            BarMode::Menu
        } else if self.reviewing.is_some() {
            BarMode::Reviewing
        } else if self.tab_mode {
            BarMode::Tabs
        } else {
            BarMode::Session
        };
        attached_bar(
            view,
            &self.place_of(view.id),
            self.bar_panes(view.id),
            mode,
            self.need_you(),
            self.bar_cols.get(),
            self.settings.theme,
            &self.settings.keys,
        )
    }

    /// Where a session works, as its bar says it: `api · fix/login · #4` (its
    /// repository, then its backlog item's branch and number, if it's on one).
    fn place_of(&self, id: SessionId) -> String {
        let mut place = Vec::new();
        if let Some(s) = self.sessions.iter().find(|s| s.id == id) {
            place.extend(s.cwd.file_name().map(|n| n.to_string_lossy().into_owned()));
        }
        if let Some(item) = self.open_item_on(id) {
            place.extend(item.branch.clone());
            place.push(format!("#{}", item.number));
        }
        place.join(" · ")
    }

    /// The backlog item session `id` is on (the one it joined last), if it isn't closed.
    fn open_item_on(&self, id: SessionId) -> Option<&valkyrie_proto::Item> {
        valkyrie_proto::session_work(&self.items, self.boot(), id)
            .item
            .filter(|i| !i.closed())
    }

    /// What `X` in the panel over session `id` does: `ship #4`, or once pressed, the
    /// confirm, and under it what shipping leaves behind (backlog #792).
    fn ship_row(&self, id: SessionId) -> Option<(String, String)> {
        let item = self.open_item_on(id)?;
        if self.session_ship != Some(item.id) {
            return Some((format!("ship #{}", item.number), String::new()));
        }
        let s = self.sessions.iter().find(|s| s.id == id)?;
        let left =
            valkyrie_proto::ship_warnings(item, &self.items, s.status.state, s.work.as_ref());
        let asks = format!("ship #{}? X again", item.number);
        Some((asks, left.join(" · ")))
    }

    /// Ships item `id` from its session, which stays; says how to close it.
    async fn ship_here(&mut self, id: u32) {
        let ship = ItemChange::Status {
            status: valkyrie_proto::ItemStatus::Shipped,
        };
        let said = match self.client.change_item(id, ship).await {
            Ok((item, _)) => {
                let close = self.settings.keys.get(Action::Close).map(Key::label);
                let close = close.map(|k| format!(" · {k} closes the tab"));
                format!("shipped #{}{}", item.number, close.unwrap_or_default())
            }
            Err(e) => format!("can't ship it: {e:#}"),
        };
        self.say(said);
    }

    /// Ends session `id`. On an item that shipped, its worktree goes too if it's
    /// clean and merged (backlog #792); says what happened to it.
    async fn end_session(&self, id: SessionId) -> Result<Option<String>> {
        if valkyrie_proto::shipped_checkout(&self.items, self.boot(), id) {
            let said = self.client.close_out(id, CloseAct::Close).await?;
            return Ok(Some(said));
        }
        self.client.kill(id).await?;
        Ok(None)
    }

    /// The feature the item `id` is on is a piece of (backlog #752).
    fn feature_of(&self, id: SessionId) -> Option<u32> {
        let work = valkyrie_proto::session_work(&self.items, self.boot(), id);
        Some(work.parent?.id)
    }

    /// The item `id` is on, when it's under way and so in Flow (backlog #752).
    fn flowing_on(&self, id: SessionId) -> Option<u32> {
        let item = valkyrie_proto::session_work(&self.items, self.boot(), id).item?;
        let flags = self.flag_reasons();
        let seen = backlog::seen(&self.items, &self.sessions, self.boot(), &flags);
        valkyrie_proto::flow::in_flow(item, seen).then_some(item.id)
    }

    /// Where `id` is among the attached tab's panes (from 1), how many there are,
    /// and whether it is zoomed; `None` for a tab of one pane.
    fn bar_panes(&self, id: SessionId) -> Option<BarPanes> {
        let order = self.layout.as_ref()?.sessions();
        let at = order.iter().position(|&p| p == id)?;
        Some(BarPanes {
            at: at + 1,
            of: order.len(),
            zoomed: self.is_zoomed(),
        })
    }

    /// A click on the bar under a session: a key's chip does what the key does, and
    /// `◇ N to review` lists the decisions.
    async fn bar_click(&mut self, x: u16) {
        let Some(view) = &self.view else { return };
        let bar = self.bar(view);
        let Some(&(_, _, click)) = bar
            .clicks
            .iter()
            .find(|&&(from, to, _)| (from..to).contains(&x))
        else {
            return;
        };
        match click {
            BarClick::Action(Action::Tabs) => {
                self.open_actions();
            }
            BarClick::Action(action) => self.on_direct(action).await,
            BarClick::Help => self.help = true,
        }
    }

    /// Moves a tab to place `to`: here at once, so a drag follows the pointer, and
    /// in the daemon, which keeps the order for every client.
    async fn move_tab(&mut self, id: SessionId, to: usize) {
        let mut tabs = self.tabs();
        let Some(from) = self.tab_of(id) else {
            return;
        };
        let to = to.min(tabs.len() - 1);
        if from == to {
            return;
        }
        let tab = tabs.remove(from);
        tabs.insert(to, tab);
        let mut old: Vec<Option<SessionInfo>> = std::mem::take(&mut self.sessions)
            .into_iter()
            .map(Some)
            .collect();
        self.sessions = tabs
            .iter()
            .flatten()
            .filter_map(|&i| old[i].take())
            .collect();
        if let Err(e) = self.client.move_session(id, to).await {
            self.say(format!("move failed: {e:#}"));
        }
    }

    /// Moves the session selected under Sessions past the next tab listed there, the
    /// cursor with it: one an agent started among those of the same agent, and what
    /// it started stays under it (#668). Tabs without a row (a chat's) keep their place.
    async fn move_row(&mut self, down: bool) {
        let Some(InboxRow::Session(id)) = self.row() else {
            return self.say("< and > move a session under Sessions".into());
        };
        let Some(from) = self.tab_of(id) else {
            return;
        };
        let tabs = self.listed_tabs();
        let nested = nest(&tabs);
        let own = |n: &&Nested| tabs[n.tab].iter().any(|s| s.id == id);
        let under = nested.iter().find(own).and_then(|n| n.under);
        let mut beside = nested
            .iter()
            .filter(|n| n.under == under)
            .filter_map(|n| self.tab_of(tabs[n.tab][0].id));
        let to = if down {
            beside.find(|&t| t > from)
        } else {
            beside.rfind(|&t| t < from)
        };
        let Some(to) = to else {
            return self.say(format!("already {}", if down { "last" } else { "first" }));
        };
        let anchor = self.anchor();
        self.cursor_moved = true;
        self.move_tab(id, to).await;
        self.restore(anchor);
    }

    /// Opens a tab's menu under the tab (beside it, for a column), the cursor on
    /// `item`.
    fn open_menu(&mut self, id: SessionId, item: usize) {
        let tabs = self.tabs_area().unwrap_or(Rect::new(
            0,
            0,
            MENU_WIDTH,
            self.settings.tabs.rows(self.settings.minimal_tabs),
        ));
        let index = self.tab_of(id);
        let tab = self
            .tab_layout(tabs)
            .tabs
            .iter()
            .find(|(i, _)| Some(*i) == index)
            .map_or(tabs, |&(_, r)| r);
        let (x, y) = match self.settings.tab_side {
            TabSide::Top => (
                tab.x.min(tabs.right().saturating_sub(MENU_WIDTH)),
                tabs.bottom(),
            ),
            TabSide::Left => (tabs.right(), tab.y),
            TabSide::Right => (tabs.x.saturating_sub(MENU_WIDTH), tab.y),
        };
        let mut menu = Menu {
            kind: MenuKind::Tab,
            session: id,
            x,
            y,
            cursor: item,
            confirm: false,
        };
        // Beside a column, kept above the bar.
        if self.settings.tab_side != TabSide::Top {
            menu.y = y.min(tabs.bottom().saturating_sub(menu.rect().height));
        }
        self.menu = Some(menu);
    }

    /// Keys while a tab's menu is open: move, pick (`r`/`x` pick directly), Esc.
    async fn menu_keys(&mut self, mut keys: &[u8]) {
        while let Some(menu) = &mut self.menu
            && !keys.is_empty()
        {
            let key = next_key(keys);
            let whole = key.len() == keys.len();
            keys = &keys[key.len()..];
            match key {
                b"k" | b"\x1b[A" | b"\x1bOA" => menu.cursor = menu.cursor.saturating_sub(1),
                b"j" | b"\x1b[B" | b"\x1bOB" => {
                    menu.cursor = (menu.cursor + 1).min(menu.items().len() - 1)
                }
                b"\r" | b"\n" => {
                    let item = menu.cursor;
                    self.pick(item).await;
                }
                b"r" if menu.kind == MenuKind::Tab => self.pick(MENU_RENAME).await,
                b"x" | b"c" => {
                    let close = menu.items().len() - 1;
                    self.pick(close).await
                }
                b"q" => self.menu = None,
                k if self.is_tabs_key(k) => self.menu = None,
                b"\x1b" if whole => self.menu = None,
                _ => {}
            }
        }
    }

    /// A click while a menu is open: on an item picks it; anywhere else closes the
    /// menu (a right click on another tab opens that tab's).
    async fn menu_click(&mut self, m: Mouse) {
        let Some(menu) = &self.menu else { return };
        let rect = menu.rect();
        let at = Position::new(m.x, m.y);
        match m.kind {
            MouseKind::Press if rect.contains(at) => {
                let row = m.y.saturating_sub(rect.y + 1) as usize;
                if row < menu.items().len() && m.y > rect.y {
                    self.pick(row).await;
                }
            }
            MouseKind::Press => self.menu = None,
            MouseKind::RightPress if !rect.contains(at) => {
                self.menu = None;
                if let Some(tabs) = self.tabs_area()
                    && tabs.contains(Position::new(m.x, m.y))
                {
                    Box::pin(self.tab_click(tabs, m)).await;
                }
            }
            _ => {}
        }
    }

    /// Opens the rename prompt on a tab, starting from its name.
    fn start_rename(&mut self, id: SessionId) {
        let name = self
            .sessions
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.name.clone());
        self.renaming = Some((id, edit::LineEdit::new(name.unwrap_or_default())));
    }

    /// Does what a menu item says. Closing a session that runs an agent asks first.
    async fn pick(&mut self, item: usize) {
        let Some(menu) = &mut self.menu else { return };
        let id = menu.session;
        let close = item + 1 == menu.items().len();
        if menu.kind == MenuKind::Pane && !close {
            return self.pick_pane(id, item).await;
        }
        if menu.kind == MenuKind::Tab && item == MENU_RENAME {
            self.menu = None;
            return self.start_rename(id);
        }
        // Closing a tab closes every pane in it.
        let ids = match menu.kind {
            MenuKind::Tab => self.tab_ids(id),
            MenuKind::Pane => vec![id],
        };
        let agent = self
            .sessions
            .iter()
            .filter(|s| ids.contains(&s.id))
            .any(|s| s.exited.is_none() && is_agent(s));
        let Some(menu) = &mut self.menu else { return };
        if agent && !menu.confirm {
            menu.confirm = true;
            menu.cursor = item;
            return;
        }
        let kind = menu.kind;
        self.menu = None;
        match kind {
            MenuKind::Pane => self.close_session(id).await,
            MenuKind::Tab => self.close_tab(id).await,
        }
    }

    /// The sessions in `id`'s tab.
    fn tab_ids(&self, id: SessionId) -> Vec<SessionId> {
        match self.layouts.iter().find(|p| p.contains(id)) {
            Some(p) => p.sessions(),
            None => vec![id],
        }
    }

    /// Kills every pane of `id`'s tab. Closing the attached tab moves to the tab
    /// beside it, or home when it was the last.
    async fn close_tab(&mut self, id: SessionId) {
        let ids = self.tab_ids(id);
        if ids.len() == 1 {
            return self.close_session(id).await;
        }
        let attached = self.pane_ids().contains(&id);
        let next = self.beside(id);
        let mut said = Vec::new();
        for &pane in &ids {
            match self.end_session(pane).await {
                Ok(s) => said.extend(s),
                Err(e) => return self.say(format!("close failed: {e:#}")),
            }
        }
        if attached {
            match next {
                Some(next) => self.attach(next).await,
                None => self.detach().await,
            }
        }
        self.refresh().await;
        if !said.is_empty() {
            self.say(said.join("; "));
        }
    }

    /// Kills a session. Closing the attached one moves to the tab beside it, or
    /// home when it was the last.
    async fn close_session(&mut self, id: SessionId) {
        // A pane of a split tab: the tab stays, and a neighbor takes the room.
        let attached = self.pane_ids().contains(&id) && self.others.is_empty();
        let next = self.beside(id);
        let said = match self.end_session(id).await {
            Ok(said) => said,
            Err(e) => return self.say(format!("close failed: {e:#}")),
        };
        if attached {
            self.leave(id, next).await;
        }
        self.refresh().await;
        if let Some(said) = said {
            self.say(said);
        }
    }

    /// The attached session ended. One that leaves the tabs (a shell, anything that
    /// exited 0) goes as if closed; a failure stays on screen until a key.
    async fn on_ended(&mut self, id: SessionId) {
        // One pane of several: refreshing takes it out of the layout.
        let alone = self.others.is_empty();
        let next = self.beside(id);
        self.refresh().await;
        // Your editor on a doc: back to the doc, saved.
        if let Some(e) = self.editing.as_mut().filter(|e| e.session == id) {
            // It ended, so it ran.
            e.seen = true;
            if self.view.as_ref().is_some_and(|v| v.id == id) {
                self.detach().await;
            }
            return self.finish_edit().await;
        }
        if alone && !self.sessions.iter().any(|s| s.id == id) {
            self.leave(id, next).await;
        }
    }

    /// The tab to the right of `id`'s, else the one to its left.
    fn beside(&self, id: SessionId) -> Option<SessionId> {
        let i = self.tab_of(id)?;
        let right = self.tab_session(i + 1);
        let left = i.checked_sub(1).and_then(|l| self.tab_session(l));
        right.or(left).map(|s| s.id)
    }

    /// Moves off the attached `id`: to `next`, or home.
    async fn leave(&mut self, id: SessionId, next: Option<SessionId>) {
        if let Some(next) = next {
            self.attach(next).await;
        }
        // No tab beside it, or that one is this TUI's own session.
        if self.view.as_ref().is_some_and(|v| v.id == id) {
            self.detach().await;
        }
    }

    /// Takes the scrollback keys from the front of `keys` and returns the rest, which
    /// goes to the program: the first other key ends scroll mode. Scroll keys after
    /// the page reached the live screen are dropped, not typed (a held `j`).
    async fn scroll_keys<'a>(&mut self, mut keys: &'a [u8], page: i64) -> &'a [u8] {
        let mut live = false;
        while !keys.is_empty() {
            let key = next_key(keys);
            // A lone Esc is a key; Esc with more after it is Alt plus that key.
            let whole = key.len() == keys.len();
            let action = match key {
                b"\x1b[A" | b"\x1bOA" | b"k" => Some(Some(-1)),
                b"\x1b[B" | b"\x1bOB" | b"j" => Some(Some(1)),
                b"\x1b[5~" | b"\x1b[5;2~" | b"b" | b"\x02" | b"\x15" => Some(Some(-page)),
                b"\x1b[6~" | b"\x1b[6;2~" | b" " | b"\x06" | b"\x04" => Some(Some(page)),
                b"g" | b"\x1b[H" | b"\x1b[1~" | b"\x1bOH" => Some(Some(i64::MIN / 2)),
                b"q" | b"G" | b"\x1b[F" | b"\x1b[4~" | b"\x1bOF" => Some(None),
                b"\x1b" if whole => Some(None),
                _ => None,
            };
            let Some(delta) = action else { break };
            keys = &keys[key.len()..];
            if live {
                continue;
            }
            match delta {
                Some(delta) => self.scroll_by(delta).await,
                None => {
                    if let Some(view) = &mut self.view {
                        view.scroll = None;
                    }
                }
            }
            live = self.view.as_ref().is_none_or(|v| v.scroll.is_none());
        }
        if let Some(view) = &mut self.view
            && !keys.is_empty()
        {
            view.scroll = None;
        }
        keys
    }

    /// Asks, off the UI thread, whether a newer release is out, unless the Updates
    /// setting is off or an answer is already coming.
    fn look_for_updates(&mut self) {
        let Some(&check) = UPDATE_CHECK.get() else {
            return;
        };
        if !self.settings.updates || self.newer_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(check());
        });
        self.newer_rx = Some(rx);
    }

    fn shipping_tx(&self) -> Result<mpsc::UnboundedSender<Shipping>> {
        self.shipping
            .clone()
            .ok_or_else(|| anyhow::anyhow!("not ready to ship yet"))
    }

    /// What the backlog's `S` found, or shipped. Found, it waits on a second `S`
    /// to ship exactly what was shown.
    fn on_shipping(&mut self, done: Shipping) {
        self.ship_busy = false;
        let (shipped, kept) = match done.result {
            Ok(found) => found,
            Err(e) => return self.say(e),
        };
        let open = self.backlog.is_some();
        // Asking, a filtered page offers only the items it shows.
        let (shipped, kept) = match self.backlog.as_ref() {
            Some(page) if done.asking => {
                let shown = |id: u32| self.items.iter().any(|i| i.id == id && page.holds(i));
                (
                    shipped.into_iter().filter(|s| shown(s.id)).collect(),
                    kept.into_iter().filter(|k| shown(k.id)).collect(),
                )
            }
            _ => (shipped, kept),
        };
        let (arm, said) = backlog::answer(done.asking, open, &shipped, &kept, done.unfetched);
        if let (Some(ids), Some(page)) = (arm, &mut self.backlog) {
            page.ship_armed = Some(ids);
        }
        self.say(said);
    }

    /// Steps a setting, keeps it, and lays the screen out again if the tabs moved.
    fn change(&mut self, field: Field, by: isize) {
        let before = self.settings;
        self.settings.cycle(field, by);
        self.settings.save_field(field, &self.settings_file);
        if field == Field::Updates {
            self.look_for_updates();
        }
        if matches!(field, Field::Theme | Field::SessionColors) {
            self.report_colors(None);
            for id in self.pane_ids() {
                self.report_colors(Some(id));
            }
        }
        // So you hear what you picked.
        if field == Field::Sound && self.settings.sound {
            ping::play(self.settings.noise, Kind::Request);
        }
        let strip = |s: &Settings| (s.tabs, s.tab_side, s.minimal_tabs);
        if strip(&before) != strip(&self.settings) {
            self.relayout();
        }
        self.status = format!(
            "{}: {}",
            field.label().to_lowercase(),
            self.settings.value(field)
        );
    }

    /// Keys while the settings panel is open: ↑/↓ pick a setting, ←/→ change it,
    /// Esc (or `,` or `q`) closes. Anything else, mouse reports too, is ignored.
    async fn settings_keys(&mut self, mut keys: &[u8]) {
        while let Some(cursor) = self.settings_cursor
            && !keys.is_empty()
        {
            let key = next_key(keys);
            let whole = key.len() == keys.len();
            keys = &keys[key.len()..];
            // Not keys: a legacy mouse report's three bytes, and pasted text.
            if key == b"\x1b[M" {
                keys = &keys[keys.len().min(3)..];
                continue;
            }
            if key == b"\x1b[200~" {
                let end = keys.windows(6).position(|w| w == b"\x1b[201~");
                keys = &keys[end.map_or(keys.len(), |i| i + 6)..];
                continue;
            }
            let last = Field::ALL.len() - 1;
            match key {
                b"k" | b"\x1b[A" | b"\x1bOA" => {
                    self.settings_cursor = Some(cursor.saturating_sub(1))
                }
                b"j" | b"\x1b[B" | b"\x1bOB" => self.settings_cursor = Some((cursor + 1).min(last)),
                // The daemon's settings, kept on its machine (backlog #317).
                b"h" | b"\x1b[D" | b"\x1bOD" | b"l" | b"\x1b[C" | b"\x1bOC" | b" "
                    if matches!(
                        Field::ALL[cursor],
                        Field::Context | Field::WebServer | Field::FollowMain | Field::PieceReviews
                    ) =>
                {
                    self.change_daemons(Field::ALL[cursor]).await
                }
                b"\r"
                    if matches!(
                        Field::ALL[cursor],
                        Field::Context | Field::FollowMain | Field::PieceReviews
                    ) =>
                {
                    self.change_daemons(Field::ALL[cursor]).await
                }
                b"h" | b"\x1b[D" | b"\x1bOD" => self.change(Field::ALL[cursor], -1),
                // The user's other machines.
                b"\r" | b"l" | b"\x1b[C" | b"\x1bOC" | b" "
                    if Field::ALL[cursor] == Field::Connections =>
                {
                    self.settings_cursor = None;
                    self.open_connections().await;
                    return;
                }
                // The web server has a page of its own (backlog #321).
                b"\r" if Field::ALL[cursor] == Field::WebServer => {
                    self.settings_cursor = None;
                    self.web_page = Some(webserver::Page::default());
                    self.load_web(None, None, None).await;
                    return;
                }
                b"l" | b"\x1b[C" | b"\x1bOC" | b"\r" | b" " => self.change(Field::ALL[cursor], 1),
                b"\x1b" if whole => self.settings_cursor = None,
                b"," | b"q" | [0x03] => self.settings_cursor = None,
                b"." => {
                    self.settings_cursor = None;
                    self.keys_page = Some(KeysPage::default());
                    return;
                }
                _ => {}
            }
        }
    }

    /// Flips Context, Web server, Auto-update or PR reviews through the daemon, which keeps
    /// them on its own machine: under `--remote`, this machine's file isn't the
    /// one it reads.
    async fn change_daemons(&mut self, field: Field) {
        match field {
            Field::WebServer => {
                self.load_web(Some(!self.settings.web_server), None, None)
                    .await;
            }
            Field::Context => {
                let asked = tokio::time::timeout(
                    PREVIEW_WAIT * 4,
                    self.client.context(Some(!self.settings.context)),
                )
                .await;
                match asked {
                    Ok(Ok(on)) => self.settings.context = on,
                    Ok(Err(e)) => self.say(format!("Context: {e:#}")),
                    Err(_) => self.say("Context: the daemon didn't answer".into()),
                }
            }
            Field::PieceReviews => {
                let asked = tokio::time::timeout(
                    PREVIEW_WAIT * 4,
                    self.client
                        .piece_reviews(Some(!self.settings.piece_reviews)),
                )
                .await;
                match asked {
                    Ok(Ok(on)) => {
                        self.settings.piece_reviews = on;
                        self.say(match on {
                            true => {
                                "PR reviews: a second agent checks each piece, using more quota"
                                    .into()
                            }
                            false => "PR reviews: off".into(),
                        });
                    }
                    Ok(Err(e)) => self.say(format!("PR reviews: {e:#}")),
                    Err(_) => self.say("PR reviews: the daemon didn't answer".into()),
                }
            }
            Field::FollowMain => {
                let asked = tokio::time::timeout(
                    PREVIEW_WAIT * 4,
                    self.client.follow_main(Some(!self.settings.follow_main)),
                )
                .await;
                match asked {
                    Ok(Ok(state)) => {
                        self.settings.follow_main = state.on;
                        if state.on {
                            let how = match state.install.as_deref() {
                                Some("stable") => "downloads each new release",
                                Some("edge") => "downloads each edge release",
                                _ => "pulls main and builds it",
                            };
                            self.say(format!(
                                "Auto-update: {how}, then switches once no agent is mid-turn"
                            ));
                        }
                    }
                    Ok(Err(e)) => self.say(format!("Auto-update: {e:#}")),
                    Err(_) => self.say("Auto-update: the daemon didn't answer".into()),
                }
            }
            _ => {}
        }
    }

    /// What the daemon's machine has for Context and Web server, when that isn't
    /// this one (`--remote`); here the file says the same.
    async fn read_daemons(&mut self) {
        // Its status is the daemon's alone, wherever it runs.
        if let Ok(Ok(state)) =
            tokio::time::timeout(PREVIEW_WAIT, self.client.follow_main(None)).await
        {
            self.settings.follow_main = state.on;
            self.follow_status = state.status.filter(|_| state.install.is_some());
        }
        let far = remote().is_some();
        if let Ok(Ok(state)) = tokio::time::timeout(
            PREVIEW_WAIT,
            self.client.web_server_config(None, None, None),
        )
        .await
        {
            self.pushes_refused = !state.push_refused.is_empty();
            if far {
                self.settings.web_server = state.on;
            }
        }
        if !far {
            return;
        }
        if let Ok(Ok(on)) = tokio::time::timeout(PREVIEW_WAIT, self.client.context(None)).await {
            self.settings.context = on;
        }
        if let Ok(Ok(on)) =
            tokio::time::timeout(PREVIEW_WAIT, self.client.piece_reviews(None)).await
        {
            self.settings.piece_reviews = on;
        }
    }

    /// Sets what's `Some` of the daemon's web server and reads back what it's
    /// doing, for its page. The settings panel's Web server row follows.
    async fn load_web(&mut self, on: Option<bool>, listen: Option<String>, url: Option<String>) {
        let asked = tokio::time::timeout(
            PREVIEW_WAIT * 4,
            self.client.web_server_config(on, listen, url),
        )
        .await;
        self.web_loaded(asked);
    }

    /// Turns the host listener on or off, for the web server page.
    async fn load_web_host(&mut self, on: bool) {
        let asked = tokio::time::timeout(PREVIEW_WAIT * 4, self.client.web_server_host(on)).await;
        self.web_loaded(asked);
    }

    /// What the daemon said about its web server, onto the page and the settings
    /// panel's Web server row.
    fn web_loaded(
        &mut self,
        asked: Result<anyhow::Result<valkyrie_proto::WebServerState>, tokio::time::error::Elapsed>,
    ) {
        let state = match asked {
            Ok(Ok(state)) => Ok(state),
            Ok(Err(e)) => Err(format!("{e:#}")),
            Err(_) => Err("the daemon didn't answer".into()),
        };
        if let Ok(state) = &state {
            self.settings.web_server = state.on;
            self.pushes_refused = !state.push_refused.is_empty();
        }
        if let Some(page) = &mut self.web_page {
            page.loaded(state);
        }
    }

    /// Keys while the web server page is open; Esc goes back to the settings
    /// panel, on the Web server row.
    async fn web_page_keys(&mut self, mut keys: &[u8]) {
        while let Some(page) = &mut self.web_page
            && !keys.is_empty()
        {
            let key = next_key(keys);
            let whole = key.len() == keys.len();
            keys = &keys[key.len()..];
            // Not keys: a legacy mouse report's three bytes, and pasted text.
            if key == b"\x1b[M" {
                keys = &keys[keys.len().min(3)..];
                continue;
            }
            if key == b"\x1b[200~" {
                let end = keys.windows(6).position(|w| w == b"\x1b[201~");
                keys = &keys[end.map_or(keys.len(), |i| i + 6)..];
                continue;
            }
            match page.key(key, whole) {
                webserver::Do::Nothing => {}
                webserver::Do::Close => {
                    self.web_page = None;
                    self.settings_cursor = Field::ALL.iter().position(|&f| f == Field::WebServer);
                    return;
                }
                webserver::Do::Set { on, listen, url } => self.load_web(on, listen, url).await,
                webserver::Do::Host(on) => self.load_web_host(on).await,
            }
        }
    }

    /// Opens the connections page: the daemon's `hosts`, where the web app is,
    /// then a check of each host.
    async fn open_connections(&mut self) {
        let mut page = connections::Page {
            seen: self.hosts_seen.clone(),
            remote: remote().map(str::to_owned),
            ..Default::default()
        };
        if let Ok(Ok(state)) = tokio::time::timeout(
            PREVIEW_WAIT,
            self.client.web_server_config(None, None, None),
        )
        .await
        {
            page.web_url = Some(state.url.unwrap_or(state.default_url));
        }
        self.conn_page = Some(page);
        self.load_hosts(None).await;
    }

    /// Sets `hosts` if `Some`, reads it back onto the page, and checks the hosts.
    async fn load_hosts(&mut self, set: Option<Vec<String>>) {
        let asked = tokio::time::timeout(PREVIEW_WAIT * 4, self.client.hosts(set)).await;
        let hosts = match asked {
            Ok(Ok(hosts)) => Ok(hosts),
            Ok(Err(e)) => Err(format!("{e:#}")),
            Err(_) => Err("the daemon didn't answer".into()),
        };
        if let Ok(hosts) = &hosts {
            self.follow_hosts(hosts.clone());
        }
        if let Some(page) = &mut self.conn_page {
            page.listed(hosts);
        }
        self.probe_hosts();
    }

    /// Asks each listed host what it runs, on a thread of its own; `conn_tick`
    /// picks up the answer. Not under `--remote`: the list is that machine's,
    /// and this one's tailnet isn't where it looks.
    fn probe_hosts(&mut self) {
        let Some(page) = &mut self.conn_page else {
            return;
        };
        let (Some(hosts), None, Some(probe)) = (&page.hosts, &page.remote, PROBE_HOSTS.get())
        else {
            return;
        };
        if hosts.is_empty() {
            return;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let hosts = hosts.clone();
        let probe = *probe;
        std::thread::spawn(move || {
            let _ = tx.send(probe(&hosts));
        });
        page.checking = true;
        self.probe_rx = Some(rx);
        self.probed_at = Some(Instant::now());
    }

    /// Each second while the connections page is open: the hosts' answers when
    /// they come, and a new check every `PROBE_EVERY`.
    fn conn_tick(&mut self) {
        let Some(page) = &mut self.conn_page else {
            self.probe_rx = None;
            return;
        };
        if let Some(rx) = &mut self.probe_rx {
            match rx.try_recv() {
                Ok(probes) => {
                    page.probed(probes, now_ms());
                    self.hosts_seen.clone_from(&page.seen);
                    self.probe_rx = None;
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {}
                Err(_) => {
                    page.checking = false;
                    self.probe_rx = None;
                }
            }
            return;
        }
        if self.probed_at.is_none_or(|at| at.elapsed() >= PROBE_EVERY) {
            self.probe_hosts();
        }
    }

    /// Opens Jobs: this machine's jobs, then the other hosts' (#521, #532).
    async fn open_jobs(&mut self) {
        self.read_hosts().await;
        let mut page = jobs::Page::list();
        page.hosts_now(&self.far.hosts);
        self.load_repos().await;
        page.repos_now(self.compose_defaults().0);
        self.jobs_page = Some(page);
    }

    /// Reads `hosts` and follows them, if they aren't the ones followed. Not
    /// under `--remote`: that machine's `hosts` aren't this one's to open.
    async fn read_hosts(&mut self) {
        if remote().is_some() {
            return;
        }
        self.far_read = Some(Instant::now());
        // No answer changes nothing.
        if let Ok(Ok(hosts)) = tokio::time::timeout(PREVIEW_WAIT, self.client.hosts(None)).await {
            self.follow_hosts(hosts);
        }
    }

    fn follow_hosts(&mut self, hosts: Vec<String>) {
        if remote().is_some() || self.far.follows(&hosts) {
            return;
        }
        let anchor = self.anchor();
        self.far = if hosts.is_empty() {
            far::Far::default()
        } else {
            far::Far::follow(hosts, FOLLOW_HOSTS.get().copied())
        };
        self.restore(anchor);
        if let Some(page) = &mut self.jobs_page {
            page.hosts_now(&self.far.hosts);
        }
    }

    /// News of another host: Needs you and the Jobs page show it, the cursor
    /// kept on what it was on.
    fn on_far(&mut self, news: valkyrie_proto::HostNews) {
        let anchor = self.anchor();
        self.far.take(news);
        self.restore(anchor);
        if let Some(page) = &mut self.jobs_page {
            page.hosts_now(&self.far.hosts);
        }
    }

    /// Each second: `hosts` read again every `HOSTS_EVERY`, as the web app or
    /// the CLI may have changed it.
    async fn far_tick(&mut self) {
        if self.far_read.is_none_or(|at| at.elapsed() >= HOSTS_EVERY) {
            self.read_hosts().await;
        }
    }

    /// Opens host `name`'s sessions: `valk --remote NAME` in a session of its
    /// own, or the one already open for it.
    async fn open_host(&mut self, name: String) {
        self.open_remote(name.clone(), format!("on {name}"), &[])
            .await
    }

    /// `valk --remote NAME` with `args` in the session called `title`, or the
    /// one already open for it.
    async fn open_remote(&mut self, name: String, title: String, args: &[&str]) {
        let running = self
            .sessions
            .iter()
            .find(|s| s.name == title && s.exited.is_none())
            .map(|s| s.id);
        if let Some(id) = running {
            self.conn_page = None;
            return self.attach_from_dialog(id).await;
        }
        let exe = match std::env::current_exe() {
            Ok(exe) => exe.display().to_string(),
            Err(e) => return self.say(format!("couldn't find this valk: {e}")),
        };
        let size = self.session_size().unwrap_or(Size { cols: 80, rows: 24 });
        let spec = SpawnSpec {
            command: [exe.as_str(), "--remote", name.as_str()]
                .iter()
                .chain(args)
                .map(|a| (*a).to_owned())
                .collect(),
            cwd: None,
            name: Some(title),
            size,
            env: spawn_env(),
            ..Default::default()
        };
        match self.client.spawn(spec).await {
            Ok(info) => {
                self.conn_page = None;
                self.refresh().await;
                self.attach_from_dialog(info.id).await;
            }
            Err(e) => self.say(format!("couldn't open {name}: {e:#}")),
        }
    }

    /// Keys while the connections page is open; Esc goes back to the settings
    /// panel, on the Connections row.
    async fn conn_page_keys(&mut self, mut keys: &[u8]) {
        while let Some(page) = &mut self.conn_page
            && !keys.is_empty()
        {
            let key = next_key(keys);
            let whole = key.len() == keys.len();
            keys = &keys[key.len()..];
            // Not keys: a legacy mouse report's three bytes, and pasted text.
            if key == b"\x1b[M" {
                keys = &keys[keys.len().min(3)..];
                continue;
            }
            if key == b"\x1b[200~" {
                let end = keys.windows(6).position(|w| w == b"\x1b[201~");
                keys = &keys[end.map_or(keys.len(), |i| i + 6)..];
                continue;
            }
            match page.key(key, whole) {
                connections::Do::Nothing => {}
                connections::Do::Close => {
                    self.conn_page = None;
                    self.settings_cursor = Field::ALL.iter().position(|&f| f == Field::Connections);
                    return;
                }
                connections::Do::Set(hosts) => self.load_hosts(Some(hosts)).await,
                connections::Do::Open(name) => return self.open_host(name).await,
            }
        }
    }

    /// Keys while the keys page is open: ↑/↓ pick an action; Enter waits for the
    /// key to give it (Esc gives up); Backspace clears it; `r` puts back its
    /// default and `R`, pressed twice, every default; Esc (or `q`) closes.
    fn keys_page_keys(&mut self, mut keys: &[u8]) {
        while let Some(page) = &mut self.keys_page
            && !keys.is_empty()
        {
            let action = Action::ALL[page.cursor];
            if page.capturing {
                // The whole read is the key: Alt sends Esc and it at once.
                page.capturing = false;
                if keys == b"\x1b" {
                    return;
                }
                // A mouse report, an arrow, a paste: not a key to map; keep waiting.
                if keys.starts_with(b"\x1b[") || keys.starts_with(b"\x1bO") {
                    page.capturing = true;
                    return;
                }
                match Key::from_bytes(keys) {
                    Some(key) => self.rebind(action, Some(key)),
                    None => self.say(
                        "that key stays the program's: try Alt and a key, or Ctrl and a letter"
                            .into(),
                    ),
                }
                return;
            }
            let key = next_key(keys);
            let whole = key.len() == keys.len();
            keys = &keys[key.len()..];
            let last = Action::ALL.len() - 1;
            if key != b"R" {
                page.reset_armed = false;
            }
            match key {
                b"k" | b"\x1b[A" | b"\x1bOA" => page.cursor = page.cursor.saturating_sub(1),
                b"j" | b"\x1b[B" | b"\x1bOB" => page.cursor = (page.cursor + 1).min(last),
                b"\r" | b"\n" | b" " => {
                    page.capturing = true;
                    let text = format!("press the key for {}", action.label().to_lowercase());
                    self.say(text);
                }
                [0x7f] | [0x08] | b"\x1b[3~" => self.rebind(action, None),
                b"r" => {
                    let had = self.settings.keys.reset(action);
                    self.keys_changed(action, had);
                }
                b"R" if page.reset_armed => {
                    page.reset_armed = false;
                    self.settings.keys = Keymap::default();
                    self.settings.save_keys(&self.settings_file);
                    self.say("every key is back to its default".into());
                }
                b"R" => {
                    page.reset_armed = true;
                    self.say("R again puts every key back to its default".into());
                }
                b"\x1b" if whole => self.keys_page = None,
                b"q" | b"." | [0x03] => self.keys_page = None,
                _ => {}
            }
        }
    }

    fn rebind(&mut self, action: Action, key: Option<Key>) {
        let had = self.settings.keys.bind(action, key);
        self.keys_changed(action, had);
    }

    /// Saves the map and says what changed, and what lost its key to it.
    fn keys_changed(&mut self, action: Action, had: Option<Action>) {
        self.settings.save_keys(&self.settings_file);
        let key = self
            .settings
            .keys
            .get(action)
            .map_or("no key".into(), Key::label);
        let mut text = format!("{}: {key}", action.label().to_lowercase());
        if let Some(had) = had {
            text += &format!(
                " (taken from {}, which has none now)",
                had.label().to_lowercase()
            );
        }
        self.say(text);
    }

    async fn on_mouse(&mut self, m: Mouse) {
        if self.menu.is_some() {
            return self.menu_click(m).await;
        }
        if m.kind == MouseKind::Press && self.screen().is_ok_and(|s| m.y == s.rows) {
            return self.bar_click(m.x).await;
        }
        if m.kind == MouseKind::Press
            && self.ask_row()
            && self.screen().is_ok_and(|s| m.y + 1 == s.rows)
        {
            self.open_ask_here().await;
            return;
        }
        let tabs = self.tabs_area();
        let on_strip = tabs.filter(|tabs| tabs.contains(Position::new(m.x, m.y)));
        // On the rail it opens; anywhere else it shuts.
        if self.rail() {
            self.rail_hover = on_strip.is_some();
        }
        // Resting on a tab peeks at it, after a moment, so a quick click doesn't
        // flash one; anything else, or anywhere else, ends that.
        let hover = on_strip.filter(|_| m.is_motion()).and_then(|tabs| {
            match self.tab_hit(tabs, m.x, m.y) {
                Some(TabHit::Session(id)) => self.tab_of(id),
                _ => None,
            }
        });
        if hover != self.hover_tab.map(|(i, _)| i) {
            self.hover_tab = hover.map(|i| (i, Instant::now()));
        }
        let Some(view) = &self.view else { return };
        if let Some(tabs) = tabs {
            // A drag that strays over the strip still selects (or moves a divider).
            let dragging =
                self.tab_drag.is_some() && matches!(m.kind, MouseKind::Drag | MouseKind::Release);
            let busy = view.selecting || self.mouse_owner.is_some() || self.divider_drag.is_some();
            if (tabs.contains(Position::new(m.x, m.y)) || dragging) && !busy {
                return self.tab_click(tabs, m).await;
            }
        }
        let picture = self.beside.as_ref().and_then(|b| b.picture.as_ref());
        let picture = picture.filter(|_| self.beside_shown() && !self.diff_shown());
        let big = picture.is_some_and(picture_view::View::is_big);
        let over = self
            .beside_area()
            .is_some_and(|a| a.contains(Position::new(m.x, m.y)));
        // A picture takes no clicks, and at full size it's over the session.
        if big || picture.is_some() && over {
            return;
        }
        // Over the docs beside the session: theirs.
        if let Some(area) = self.beside_area()
            && area.contains(Position::new(m.x, m.y))
        {
            if let Some(d) = self.beside.as_mut().and_then(|b| b.diff.as_mut()) {
                match m.kind {
                    MouseKind::WheelUp | MouseKind::WheelDown => {
                        d.wheel(m.kind == MouseKind::WheelDown, WHEEL_ROWS)
                    }
                    MouseKind::Press => d.click(m.x, m.y),
                    _ => {}
                }
                return;
            }
            self.docs_on = DocsOn::Beside;
            return self.docs_mouse(m).await;
        }
        // Below the strip: a pane's, a divider's, or the pane menu's.
        let Some(m) = self.pane_mouse(m).await else {
            return;
        };
        let Some(view) = &mut self.view else { return };
        let bottom = view.rows.len().saturating_sub(1) as u16;
        let right = view.cols.saturating_sub(1);
        let at = (m.x.min(right), m.y.min(bottom));
        match m.kind {
            MouseKind::WheelUp | MouseKind::WheelDown => {
                let id = view.id;
                self.wheel(id, m.kind).await;
            }
            MouseKind::Press => {
                view.selection = Some(Selection {
                    anchor: at,
                    head: at,
                });
                view.selecting = true;
            }
            MouseKind::Drag => {
                if view.selecting
                    && let Some(sel) = &mut view.selection
                {
                    sel.head = at;
                }
            }
            MouseKind::Release => {
                if !std::mem::replace(&mut view.selecting, false) {
                    return;
                }
                let Some(sel) = view.selection.filter(|s| !s.is_empty()) else {
                    // A click, not a drag: on a link, it opens.
                    view.selection = None;
                    let (id, url) = (view.id, links::url_at(view.shown(), view.cols, at.0, at.1));
                    if let Some(url) = url {
                        self.open_link(id, &url);
                    } else if let Some(doc) = links::doc_at(view.shown(), at.0, at.1) {
                        // A doc it mentions, read beside it (backlog #311).
                        self.open_beside(Some(doc.to_string())).await;
                    } else if let Some(path) = links::file_at(view.shown(), at.0, at.1) {
                        // A file of its own it mentions, once the daemon passes it.
                        let passed = self.client.session_files(id, vec![path]).await;
                        match passed.map(|(_, p)| p.into_iter().next()) {
                            Ok(Some(m)) => self.open_beside(Some(beside_key(&m))).await,
                            Ok(None) => {
                                self.say("that file isn't one this session's pane shows".into())
                            }
                            Err(e) => self.say(format!("couldn't check that file: {e}")),
                        }
                    }
                    return;
                };
                let text = sel.text(view.shown(), view.cols);
                if text.is_empty() {
                    return;
                }
                let n = text.chars().count();
                match mouse::copy_to_clipboard(&text) {
                    Ok(()) => view.notice(format!("copied {n} chars")),
                    Err(e) => view.notice(format!("copy failed: {e}")),
                }
            }
            MouseKind::RightPress | MouseKind::Other => {}
        }
    }

    /// Opens `url` from pane `id`, and says so in its bar.
    fn open_link(&mut self, id: SessionId, url: &str) {
        let said = match links::open(url) {
            Ok(links::Opened::Browser) => format!("opened {url}"),
            Ok(links::Opened::Copied) => format!("copied {url} (no browser over SSH)"),
            Err(e) => format!("couldn't open {url}: {e}"),
        };
        if let Some(pane) = self.pane_mut(id) {
            pane.notice(said);
        }
    }

    /// The wheel over pane `id`, whose program doesn't want the mouse: its
    /// scrollback, or arrow keys for a full-screen program.
    async fn wheel(&mut self, id: SessionId, kind: MouseKind) {
        let Some(pane) = self.pane_mut(id) else {
            return;
        };
        let up = kind == MouseKind::WheelUp;
        if pane.modes.alt_screen {
            // Full-screen programs have no scrollback; like other terminals, the
            // wheel becomes arrow keys (mode 1007).
            if pane.modes.alt_scroll {
                let key: &[u8] = match (up, pane.modes.app_cursor) {
                    (true, true) => b"\x1bOA",
                    (true, false) => b"\x1b[A",
                    (false, true) => b"\x1bOB",
                    (false, false) => b"\x1b[B",
                };
                let _ = self.client.input(id, key.repeat(WHEEL_LINES as usize));
            }
            return;
        }
        let delta = if up { -WHEEL_LINES } else { WHEEL_LINES };
        self.scroll_pane(id, delta).await;
    }

    /// Scrolls `delta` lines (negative is up, into history). Scrolling down past the
    /// live screen returns to it.
    async fn scroll_by(&mut self, delta: i64) {
        if let Some(id) = self.view.as_ref().map(|v| v.id) {
            self.scroll_pane(id, delta).await;
        }
    }

    /// `scroll_by` for any pane on screen.
    async fn scroll_pane(&mut self, id: SessionId, delta: i64) {
        let Some(view) = self.pane_mut(id) else {
            return;
        };
        let anchor = match &view.scroll {
            None if delta >= 0 => return,
            None => ScrollAnchor::Up((-delta).min(u32::MAX as i64) as u32),
            Some(page) => {
                let top = page.from_top as i64 + delta;
                if top >= page.history as i64 {
                    view.scroll = None;
                    view.selection = None;
                    return;
                }
                ScrollAnchor::FromTop(top.max(0) as u32)
            }
        };
        // The text under a selection moves.
        view.selection = None;
        let id = view.id;
        self.fetch_scroll(id, anchor).await;
    }

    async fn fetch_scroll(&mut self, id: SessionId, anchor: ScrollAnchor) {
        let result = self.client.scrollback(id, anchor).await;
        let Some(view) = self.pane_mut(id) else {
            return;
        };
        match result {
            Ok((from_top, history, _)) if from_top >= history => {
                if view.scroll.is_none() {
                    view.notice("no scrollback".into());
                }
                view.scroll = None;
            }
            Ok((from_top, history, rows)) => {
                if view.scroll.is_none() {
                    view.selection = None;
                }
                view.scroll = Some(Scrolled {
                    from_top,
                    history,
                    rows,
                });
            }
            Err(e) => view.notice(format!("scrollback failed: {e:#}")),
        }
    }

    fn rows(&self) -> usize {
        self.inbox_rows().len()
    }

    /// The Inbox's rows in the order they're drawn: what waits on you: a low
    /// disk or memory, the sessions and moves (`waiting_rows`), then the records by
    /// kind, home's before the other hosts' (backlog #541) within each, then New session
    /// and the orchestrator (#687), then reports, then every session in tab order, the waiting ones too (spec: Inbox,
    /// backlog #387), each under the one whose agent started it (#668).
    fn inbox_rows(&self) -> Vec<InboxRow> {
        use far::Kind;
        let mut rows = Vec::new();
        let far = |rows: &mut Vec<InboxRow>, kind: Kind| {
            for (i, h) in self.far.hosts.iter().enumerate() {
                rows.extend(h.needs.rows(kind).into_iter().map(|r| InboxRow::Far(i, r)));
            }
        };
        // First: with the disk full, nothing else gets done.
        if !self.disk.is_empty() {
            rows.push(InboxRow::Disk);
        }
        far(&mut rows, Kind::Disk);
        if self.low_memory.is_some() {
            rows.push(InboxRow::Memory);
        }
        far(&mut rows, Kind::Memory);
        rows.extend(self.waiting_rows());
        rows.extend(self.failed_reports().map(|r| InboxRow::Failed(r.id)));
        far(&mut rows, Kind::Failed);
        if !self.proposals.is_empty() {
            rows.push(InboxRow::Decide);
        }
        far(&mut rows, Kind::Decide);
        rows.extend(self.job_proposals.iter().map(|p| InboxRow::Job(p.id)));
        far(&mut rows, Kind::Job);
        if !self.filed().is_empty() {
            rows.push(InboxRow::Filed);
        }
        far(&mut rows, Kind::Filed);
        // This machine's own upkeep, under everything someone waits for (#373).
        if !self.doctor.is_empty() {
            rows.push(InboxRow::Doctor);
        }
        // What nothing waits on, under all of it (#747).
        rows.extend(self.quiet_rows());
        rows.push(InboxRow::Compose);
        // Offered while none runs (#584); running, it's a row under Sessions.
        if !self.orchestrator_runs() {
            rows.push(InboxRow::Orchestrator);
        }
        // Reports (backlog #450): beside Needs you, never in it.
        rows.extend(self.unread_reports().map(|r| InboxRow::Report(r.id)));
        rows.extend(self.nested().iter().map(|(s, _)| InboxRow::Session(s.id)));
        rows
    }

    /// The sessions and moves waiting on you, home's and the other hosts' as one
    /// list: what holds other work up, then sessions, then moves, each by who has
    /// waited longest (backlog #758). On a tie home's come first.
    fn waiting_rows(&self) -> Vec<InboxRow> {
        use valkyrie_proto::needs_order;
        let session = |q: &QueueItem| needs_order(q.holds, true, q.status.since_ms);
        let a_move = |m: &valkyrie_proto::Move| needs_order(m.holds, false, m.since());
        let queue = self.queue.iter().enumerate();
        let moves = self.moves.iter().enumerate().filter(|(_, m)| !m.quiet);
        let mut rows: Vec<((u8, u64), InboxRow)> = queue
            .map(|(i, q)| (session(q), InboxRow::Queue(i)))
            .chain(moves.map(|(i, m)| (a_move(m), InboxRow::Move(i))))
            .collect();
        for (h, host) in self.far.hosts.iter().enumerate() {
            let needs = &host.needs;
            let queue = needs.queue.iter();
            rows.extend(
                queue.map(|q| (session(q), InboxRow::Far(h, far::Row::Session(q.session)))),
            );
            let moves = needs.moves.iter().enumerate().filter(|(_, m)| !m.quiet);
            rows.extend(moves.map(|(i, m)| (a_move(m), InboxRow::Far(h, far::Row::Move(i)))));
        }
        rows.sort_by_key(|(at, _)| *at);
        rows.into_iter().map(|(_, row)| row).collect()
    }

    /// The moves nothing waits on, home's then the other hosts' (`Move::quiet`).
    fn quiet_rows(&self) -> impl Iterator<Item = InboxRow> {
        let quiet = |moves: &[valkyrie_proto::Move]| -> Vec<usize> {
            let moves = moves.iter().enumerate();
            moves.filter(|(_, m)| m.quiet).map(|(i, _)| i).collect()
        };
        let home = quiet(&self.moves).into_iter().map(InboxRow::Move);
        let hosts = self.far.hosts.iter().enumerate();
        let far = hosts.flat_map(move |(h, host)| {
            let its = quiet(&host.needs.moves).into_iter();
            its.map(move |i| InboxRow::Far(h, far::Row::Move(i)))
        });
        home.chain(far)
    }

    /// Whether the orchestrator, the one session over all the others, runs
    /// (`SessionInfo::supervisor`).
    fn orchestrator_runs(&self) -> bool {
        self.sessions
            .iter()
            .any(|s| s.supervisor && s.exited.is_none())
    }

    /// Unattended runs' project reports nobody has opened yet, newest first,
    /// but for the failed runs waiting in Needs you (`failed_reports`).
    /// Personal ones are Chat's (backlog #526).
    fn unread_reports(&self) -> impl Iterator<Item = &RunReport> {
        self.reports
            .iter()
            .filter(|r| !r.read && r.place != valkyrie_proto::Place::Personal && !report_waits(r))
    }

    /// Jobs' latest failed runs, waiting in Needs you until their report is
    /// opened or a later run of the job ends (backlog #527), oldest first.
    /// This daemon's; another host's are in `far` (#541).
    fn failed_reports(&self) -> impl Iterator<Item = &RunReport> {
        self.reports.iter().rev().filter(|r| report_waits(r))
    }

    /// The run's session while it's still there: after a daemon restart
    /// another session may have its id (`RunReport::started`).
    fn report_session(&self, r: &RunReport) -> Option<SessionId> {
        self.sessions
            .iter()
            .find(|s| s.id == r.session && (r.started == 0 || s.created_unix == r.started))
            .map(|s| s.id)
    }

    /// The section on screen: the one whose page is open, else the Inbox.
    fn section(&self) -> Section {
        if self.chats_page.is_some() {
            Section::Chat
        } else if self.jobs_page.is_some() && self.reports_page.is_none() {
            Section::Jobs
        } else if self.watch.is_some() {
            Section::Inbox
        } else if self
            .backlog
            .as_ref()
            .is_some_and(|p| p.filter == backlog::Filter::Flow)
        {
            Section::Flow
        } else if self.backlog.is_some() || self.prs.is_some() {
            Section::Backlog
        } else if self.docs_shown() || self.wiki.is_some() || self.memory.is_some() {
            Section::Memory
        } else if self.digest.is_some() || self.reports_page.is_some() {
            Section::History
        } else {
            Section::Inbox
        }
    }

    /// Whether `g` and `[ ]` are the sections' now: no dialog or prompt over home,
    /// and the section's page on its list, not typing or reading.
    fn sections_listen(&self) -> bool {
        self.view.is_none()
            && self.keys_page.is_none()
            && self.settings_cursor.is_none()
            && self.renaming.is_none()
            && self.reviewing.is_none()
            && self.run.is_none()
            && !self.composing()
            && self.batch.is_none()
            && self.supervisor.is_none()
            && self.reports_page.is_none()
            && self.watch.as_ref().is_none_or(watch::Page::at_list)
            && self.jobs_page.as_ref().is_none_or(jobs::Page::at_list)
            && self.chats_page.as_ref().is_none_or(chats::Page::at_list)
            && self.backlog.as_ref().is_none_or(backlog::Page::at_list)
            && self.docs.as_ref().is_none_or(docs::Page::at_list)
            && self.wiki.as_ref().is_none_or(wiki::Page::at_list)
            && self.memory.as_ref().is_none_or(memory::Page::at_list)
            && self.digest.as_ref().is_none_or(digest::Page::at_list)
            && self.prs.as_ref().is_none_or(prs::Page::at_list)
    }

    /// The key sheet, or settings with the pages it opens, is up: over home or a
    /// section's page, it has the keyboard.
    fn dialog_open(&self) -> bool {
        self.help
            || self.keys_open
            || self.settings_cursor.is_some()
            || self.keys_page.is_some()
            || self.web_page.is_some()
            || self.conn_page.is_some()
            || self.ask.is_some()
    }

    /// Whether `,` and `?` are the app's over the open page: it isn't being typed
    /// into, nor asking something. Reading counts, unlike for `sections_listen`.
    fn dialogs_listen(&self) -> bool {
        // Over a session only the backlog opens; the other pages wait behind it.
        (self.view.is_none() || self.backlog.is_some())
            && self.page_open()
            && !self.dialog_open()
            && !self.searching()
            && self.backlog.as_ref().is_none_or(|p| p.typing.is_none())
            && self.docs.as_ref().is_none_or(|p| !p.typing())
            && self.wiki.as_ref().is_none_or(|p| !p.typing())
            && self.jobs_page.as_ref().is_none_or(|p| !p.typing())
            && self.chats_page.as_ref().is_none_or(chats::Page::at_list)
            && self.watch.as_ref().is_none_or(watch::Page::at_list)
            && self.digest.as_ref().is_none_or(digest::Page::at_list)
    }

    /// `,` or `?` over a section's page: settings or the page's keys, as on Home
    /// (rule 9, backlog #671). Chat's `,` stays its own settings. Whether it was one.
    async fn dialog_key(&mut self, key: &[u8]) -> bool {
        let chats = self.chats_page.is_some() && self.reports_page.is_none();
        if !(key == b"?" || key == b"," && !chats) || !self.dialogs_listen() {
            return false;
        }
        self.drop_g();
        // The page has no use for it, but any other key disarms a delete there.
        Box::pin(self.page_keys(key)).await;
        if key == b"?" {
            self.open_keys();
        } else {
            self.open_settings().await;
        }
        true
    }

    async fn open_settings(&mut self) {
        self.read_daemons().await;
        self.settings_cursor = Some(0);
    }

    /// Attaches from a dialog over a section's page: the page waits for you to
    /// come back, or closes if it's one that doesn't.
    async fn attach_from_dialog(&mut self, id: SessionId) {
        self.park();
        self.supervisor = None;
        self.reports_page = None;
        self.jobs_page = None;
        self.attach(id).await;
        self.unpark_unless_attached();
    }

    /// `g i/w/b/c/j/m/h` go to a section and `[ ]` cycle the section's tabs, before
    /// the page has the keys; `g g` is the page's own `g` (to the top). Returns
    /// the keys left for the page, from the first one that isn't these.
    async fn section_keys(&mut self, bytes: Vec<u8>) -> Option<Vec<u8>> {
        if !self.sections_listen() {
            self.drop_g();
        }
        let mut rest: &[u8] = &bytes;
        while !rest.is_empty() {
            let key = next_key(rest);
            if self.dialog_key(key).await {
                rest = &rest[key.len()..];
                break;
            }
            if !self.sections_listen() {
                break;
            }
            if std::mem::take(&mut self.g_pending) {
                self.status.clear();
                match Section::ALL.iter().find(|s| s.key() == key) {
                    Some(&section) => self.go_section(section).await,
                    // `g g`, or `g` then anything: the page's `g`, then the key.
                    None => {
                        let mut out = b"g".to_vec();
                        if key != b"g" {
                            out.extend_from_slice(rest);
                        } else {
                            out.extend_from_slice(&rest[key.len()..]);
                        }
                        return Some(out);
                    }
                }
            } else if key == b"g" {
                self.g_pending = true;
                self.status =
                    "g: i home · w flow · b backlog · c chat · j jobs · m memory · h history"
                        .into();
            } else if (key == b"[" || key == b"]") && !self.page_tabs().is_empty() {
                self.cycle_tab(key == b"]").await;
            } else {
                return Some(rest.to_vec());
            }
            rest = &rest[key.len()..];
        }
        (!rest.is_empty()).then(|| rest.to_vec())
    }

    /// The popup of this screen's keys, from its top.
    fn open_keys(&mut self) {
        self.keys_open = true;
        self.keys_top = 0;
    }

    /// Text is being typed on the screen that has the keyboard: `?` is text there.
    fn typing_text(&self) -> bool {
        if self.switcher.is_some() {
            return true;
        }
        if self.ask.is_some() {
            return self.noting_ask();
        }
        if self.settings_cursor.is_some() || self.needing_over() {
            return false;
        }
        if let Some(page) = &self.keys_page {
            return page.capturing;
        }
        if let Some(page) = &self.web_page {
            return page.typing();
        }
        if let Some(page) = &self.conn_page {
            return page.typing();
        }
        self.renaming.is_some()
            || self.searching()
            || self.composing()
            || self.run.as_ref().is_some_and(review_run::Run::typing)
            || self.backlog.as_ref().is_some_and(|p| p.typing.is_some())
            || self.docs.as_ref().is_some_and(docs::Page::writing)
            || self.jobs_page.as_ref().is_some_and(|p| p.typing())
            || self.chats_page.as_ref().is_some_and(chats::Page::typing)
            || self.watch.as_ref().is_some_and(|p| !p.at_list())
            || self.digest.as_ref().is_some_and(digest::Page::typing)
    }

    /// Whether the keyboard is Valkyrie's, not a session's program's: at home, or in
    /// something open over the session.
    fn keyboard_ours(&self) -> bool {
        self.view.is_none()
            || self.switcher.is_some()
            || self.backlog.is_some()
            || self.dialog_open()
            || self.reviewing.is_some()
    }

    /// `bytes` when they don't ask for this screen's keys. They do with `?`, where it
    /// isn't text; with the actions key (`^\`) anywhere the keyboard is ours; and
    /// with a click on the footer's pointer.
    async fn keys_asked(&mut self, bytes: Vec<u8>) -> Option<Vec<u8>> {
        if self.mini_open() && self.switcher.is_none() {
            return Some(bytes);
        }
        let clicked = matches!(mouse::split(&bytes)[..], [Input::Mouse(m)]
            if m.kind == MouseKind::Press && self.shown_keys.pointer_at(m.x, m.y));
        if clicked {
            self.kill_armed = None;
            self.open_keys();
            return None;
        }
        let beside = self.beside_shown()
            && !self.tab_mode
            && self.menu.is_none()
            && self.renaming.is_none()
            && self
                .beside
                .as_ref()
                .is_some_and(|b| b.diff.is_some() || !b.page.writing());
        if !self.keyboard_ours() {
            // The docs beside a session have the keyboard, but for the actions key.
            if beside && bytes.starts_with(b"?") {
                self.open_keys();
                return self.keys_rest(&bytes[1..]).await;
            }
            return Some(bytes);
        }
        let actions = self.settings.keys.get(Action::Tabs).map(Key::bytes);
        // It ends a rename or the decisions over a session, and can be mapped anew.
        let takes_actions = self.renaming.is_none()
            && self.reviewing.is_none()
            && self.keys_page.is_none_or(|p| !p.capturing);
        let len = match actions {
            Some(a) if takes_actions && bytes.starts_with(&a) => a.len(),
            _ if bytes.starts_with(b"?") && !self.typing_text() => 1,
            _ => return Some(bytes),
        };
        self.drop_g();
        self.kill_armed = None;
        if len == 1
            && bytes[0] == b'?'
            && self.section_open()
            && !self.needing_over()
            && !self.dialog_open()
        {
            // The page has no use for it, but any other key disarms a delete there.
            Box::pin(self.page_keys(b"?")).await;
        }
        self.open_keys();
        self.keys_rest(&bytes[len..]).await
    }

    /// What came in the same read as the key that opened the popup is the popup's.
    async fn keys_rest(&mut self, rest: &[u8]) -> Option<Vec<u8>> {
        if !rest.is_empty() {
            Box::pin(self.on_input(rest.to_vec())).await;
        }
        None
    }

    /// Keys and clicks while the keys popup is open. Esc and `q` close it, `?` goes on
    /// to every key, and any other key closes it and does what it does on the screen.
    async fn popup_input(&mut self, mut bytes: Vec<u8>) {
        if let Some(cut) = mouse::unfinished(&bytes) {
            self.partial = bytes.split_off(cut);
        }
        let typing = self.shown_keys.keys.is_typing();
        let over = self.shown_keys.over;
        for input in mouse::split(&bytes) {
            let keys = match input {
                Input::Mouse(m) => match m.kind {
                    MouseKind::WheelDown => {
                        self.scroll_keys_popup(1);
                        continue;
                    }
                    MouseKind::WheelUp => {
                        self.scroll_keys_popup(-1);
                        continue;
                    }
                    MouseKind::Press => match self.shown_keys.row_at(m.x, m.y) {
                        Some(keys) => keys,
                        // On a line that's no one key, it stays.
                        None if self.shown_keys.in_popup(m.x, m.y) => continue,
                        None => {
                            self.keys_open = false;
                            return;
                        }
                    },
                    _ => continue,
                },
                Input::Bytes(keys) => {
                    let key = next_key(&keys);
                    let whole = key.len() == keys.len();
                    let step = match key {
                        b"j" | b"k" if typing => 0,
                        _ => keysheet::scroll_step(key),
                    };
                    let closes = self.is_tabs_key(key)
                        || !typing && (matches!(key, b"q" | [0x03]) || key == b"\x1b" && whole);
                    let rest = keys[key.len()..].to_vec();
                    if step != 0 && over > 0 {
                        self.scroll_keys_popup(step);
                    } else if closes {
                        self.keys_open = false;
                    } else if key == b"?" && !typing {
                        self.keys_open = false;
                        self.help = true;
                    } else {
                        self.keys_open = false;
                        return Box::pin(self.on_input(keys)).await;
                    }
                    if !rest.is_empty() {
                        return Box::pin(self.on_input(rest)).await;
                    }
                    continue;
                }
            };
            self.keys_open = false;
            return Box::pin(self.on_input(keys)).await;
        }
    }

    /// Keys and clicks while the sheet of every key is open: a press closes it.
    async fn help_input(&mut self, mut bytes: Vec<u8>) {
        if let Some(cut) = mouse::unfinished(&bytes) {
            self.partial = bytes.split_off(cut);
        }
        for input in mouse::split(&bytes) {
            match input {
                Input::Bytes(keys) if self.help => self.help_keys(&keys).await,
                Input::Mouse(m) if m.kind == MouseKind::Press => self.help = false,
                _ => {}
            }
        }
    }

    /// Keys over the sheet of every key: `t` starts the tutor; Esc, `q` or `?` close it.
    async fn help_keys(&mut self, bytes: &[u8]) {
        match next_key(bytes) {
            b"t" => {
                self.help = false;
                // It may be over settings or a page of theirs.
                self.settings_cursor = None;
                self.keys_page = None;
                self.web_page = None;
                self.conn_page = None;
                self.start_tutor().await;
            }
            b"\x1b" | b"q" | b"?" | [0x03] => self.help = false,
            _ => {}
        }
    }

    /// The sheet of every key: each key, by what it does on every screen (spec: One key
    /// grammar), the old keys that still work, and the tutor at its foot. A
    /// dialog: what's behind it dims.
    fn draw_help(&self, frame: &mut ratatui::Frame) {
        let t = self.settings.theme;
        let area = frame.area();
        dim(frame, area, t);
        let rows: &[(&str, &str)] = &[
            ("j k · ↩ · esc", "move · open or attach · back"),
            ("tab", "the next thing that waits on you (alt n attached)"),
            ("1-9", "answer the selected ask with that choice"),
            ("a · d", "accept or allow · reject or deny"),
            ("x", "close, after a second x"),
            (
                "r · I · H",
                "rename · edit a backlog item's intent · refine it",
            ),
            (
                "f · F",
                "watch a session or stop · Watch: them side by side",
            ),
            ("< · >", "move a session or a backlog item up · down"),
            ("n · s", "new session, typed · start the top ready item"),
            ("O", "the orchestrator: one agent over all your sessions"),
            ("# · ^f", "a backlog item to start · file what you typed"),
            (
                "/ · [ ] · t",
                "search · a section's tabs · Board filter, tiles",
            ),
            ("g i · w · b · c", "Home · Flow · Backlog · Chat"),
            ("g j · m · h", "Jobs (or J) · Memory · History"),
            (", · ?", "settings (. there: the keys) · this screen's keys"),
            ("alt h · ctrl ]", "home, from a session"),
            ("alt /", "find a session: type, ↩ attach"),
            ("q", "quit"),
        ];
        // Blank lines for air, where the terminal has the rows; 80x24 doesn't.
        let roomy = area.height >= 28;
        let mut lines = Vec::new();
        if roomy {
            lines.push(Line::default());
        }
        for (keys, does) in rows {
            lines.push(Line::from(vec![
                format!("  {keys:<22}").fg(t.accent).bold(),
                does.to_string().fg(t.secondary()),
            ]));
        }
        lines.push(Line::default());
        for old in [
            "  Still work for now: b backlog · D docs · W wiki · w h history",
            "                      s supervisor · u reports · . keys",
        ] {
            lines.push(Line::from(old.fg(t.muted)));
        }
        if roomy {
            lines.push(Line::default());
        }
        lines.push(Line::from(vec![
            "  t".fg(t.accent).bold(),
            " starts the tutor, a walk through all of it".fg(t.secondary()),
        ]));
        let width = 78.min(area.width);
        let height = (lines.len() as u16 + 2 + u16::from(roomy)).min(area.height);
        let rect = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        frame.render_widget(ratatui::widgets::Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).block(
                panel(Line::from(" Every key ".fg(t.fg).bold()), t, true).title_bottom(
                    Line::from(vec![" esc ".fg(t.accent).bold(), "close ".fg(t.dim())]).centered(),
                ),
            ),
            rect,
        );
    }

    /// `^\`'s panel over a session: what each key does there, then the keys that need
    /// no `^\` first; the session dims behind (spec: Attached). Says how many rows
    /// didn't fit.
    fn draw_which_key(&self, frame: &mut ratatui::Frame, main: Rect) -> u16 {
        let on_item = (self.view.as_ref()).is_some_and(|v| self.open_item_on(v.id).is_some());
        let session = self.view.as_ref().map(|v| v.id);
        let in_feature = session.is_some_and(|s| self.feature_of(s).is_some());
        let in_flow = session.is_some_and(|s| self.flowing_on(s).is_some());
        let (ship, leaves) = session.and_then(|s| self.ship_row(s)).unwrap_or_default();
        let own = |rows: &[(&str, &str)]| -> Vec<(String, String)> {
            rows.iter()
                .filter(|(k, _)| match *k {
                    "I" => on_item,
                    "X" => !ship.is_empty(),
                    "" => !leaves.is_empty(),
                    "a" => self.ask_row(),
                    "f F" => in_feature && in_flow,
                    "f" => in_feature && !in_flow,
                    "F" => in_flow && !in_feature,
                    _ => true,
                })
                .map(|(k, d)| (k.to_string(), d.to_string()))
                .collect()
        };
        let label = |a: Action| self.settings.keys.get(a).map(Key::label);
        let actions = label(Action::Tabs).unwrap_or_default();
        let direct = [
            (Action::Home, "home"),
            (Action::Needing, "next that needs you"),
            (Action::Sessions, "find a session"),
        ]
        .into_iter()
        .filter_map(|(a, does)| Some((label(a)?, does.to_string())))
        .collect();
        let groups = [
            (
                "In this session".to_string(),
                own(&[
                    ("a", "read what waits to be accepted"),
                    ("s v", "split below · beside"),
                    ("z", "zoom"),
                    ("p", "pane menu"),
                    ("r", "rename"),
                    ("I", "the item's intent, in your editor"),
                    ("X", &ship),
                    ("", &leaves),
                    // One row for both: at 80x24 the panel has no room for two.
                    ("f F", "its feature · see it in Flow"),
                    ("f", "its feature, in Features"),
                    ("F", "see it in Flow"),
                    ("D", "its docs and files, beside it"),
                    ("C", "its changes, beside it"),
                    ("b", "backlog"),
                    ("d", "decisions"),
                    ("m", "minimal tabs"),
                    (",", "settings"),
                ]),
            ),
            (format!("Without {actions} first"), direct),
        ];
        let ends = [("esc", "back"), ("?", "every key")];
        let (_, _, over) = keysheet::panel(
            frame,
            main,
            &groups,
            &ends,
            self.keys_top,
            self.settings.theme,
        );
        over
    }

    /// Forgets a pending `g`, and the hint it put up.
    fn drop_g(&mut self) {
        if std::mem::take(&mut self.g_pending) {
            self.status.clear();
        }
    }

    /// Opens `section`'s page in place of whatever section is open (its first
    /// tab), or closes them all for the Inbox. From another of its tabs too.
    async fn go_section(&mut self, section: Section) {
        if section == self.section() && self.page_tabs().first().copied() == self.tab_on() {
            return;
        }
        self.backlog = None;
        self.prs = None;
        self.docs = None;
        self.wiki = None;
        self.memory = None;
        self.digest = None;
        self.watch = None;
        self.jobs_page = None;
        self.chats_page = None;
        match section {
            Section::Inbox => {}
            Section::Chat => self.open_chats().await,
            Section::Backlog => self.open_backlog().await,
            Section::Flow => self.open_flow().await,
            Section::Jobs => self.open_jobs().await,
            Section::Memory => self.open_memory(memory::Tab::Decisions).await,
            Section::History => self.open_digest().await,
        }
    }

    /// `]` (forward) or `[`: the section's next or last tab, and round again.
    /// History's are its window, which its page keeps.
    async fn cycle_tab(&mut self, forward: bool) {
        let mut tabs = self.page_tabs();
        let on = self.tab_on();
        // The wiki is a repository's: with none to show, step past it.
        tabs.retain(|&tab| {
            tab != PageTab::Memory(MemoryTab::Wiki) || on == Some(tab) || self.wiki_repo().is_some()
        });
        let n = tabs.len();
        let Some(at) = tabs.iter().position(|&tab| Some(tab) == on) else {
            return;
        };
        let next = if forward { at + 1 } else { at + n - 1 } % n;
        self.open_tab(tabs[next]).await;
    }

    /// The tabs of the section on screen, in the order `]` goes through them; none
    /// for one that's a single page, or under a page that isn't the section's.
    fn page_tabs(&self) -> Vec<PageTab> {
        if self.supervisor.is_some() || self.reports_page.is_some() {
            return Vec::new();
        }
        match self.section() {
            Section::Inbox => vec![PageTab::Sessions, PageTab::Watch],
            Section::Backlog => vec![PageTab::Board, PageTab::Features, PageTab::PullRequests],
            Section::Memory => MEMORY_TABS.map(PageTab::Memory).to_vec(),
            Section::Flow | Section::Chat | Section::Jobs | Section::History => Vec::new(),
        }
    }

    /// The tab on screen, in a section that has them.
    fn tab_on(&self) -> Option<PageTab> {
        Some(match self.section() {
            Section::Inbox if self.watch.is_some() => PageTab::Watch,
            Section::Inbox => PageTab::Sessions,
            Section::Backlog if self.prs.is_some() => PageTab::PullRequests,
            Section::Backlog
                if self
                    .backlog
                    .as_ref()
                    .is_some_and(|p| p.filter == backlog::Filter::Features) =>
            {
                PageTab::Features
            }
            Section::Backlog => PageTab::Board,
            Section::Memory => PageTab::Memory(self.memory_tab()),
            Section::Flow | Section::Chat | Section::Jobs | Section::History => return None,
        })
    }

    /// Opens one of a section's tabs in place of the page open.
    async fn open_tab(&mut self, tab: PageTab) {
        // The wiki is a repository's: with none to show, stay, and say so.
        let selected = self.selection().0;
        if tab == PageTab::Memory(MemoryTab::Wiki) && self.wiki_repo_for(selected).is_none() {
            return self.open_wiki(selected).await;
        }
        self.backlog = None;
        self.prs = None;
        self.watch = None;
        self.docs = None;
        self.wiki = None;
        let kept = self.memory.take();
        match tab {
            PageTab::Sessions => {}
            PageTab::Watch => self.open_watch().await,
            PageTab::Board => self.open_backlog().await,
            PageTab::Features => self.open_features(None).await,
            PageTab::PullRequests => self.open_prs().await,
            PageTab::Memory(MemoryTab::Docs) => self.open_docs().await,
            PageTab::Memory(MemoryTab::Wiki) => self.open_wiki(selected).await,
            PageTab::Memory(MemoryTab::Page(tab)) => match kept {
                // The same data, another tab: no need to ask again.
                Some(mut page) => {
                    page.tab = tab;
                    self.memory = Some(page);
                }
                None => self.open_memory(tab).await,
            },
        }
    }

    /// What a tab is called, with its count where it has one.
    fn tab_name(&self, tab: PageTab, counts: bool) -> String {
        let (name, n) = match tab {
            PageTab::Sessions => ("Sessions", None),
            PageTab::Watch => ("Watch", Some(self.watch_ids().len()).filter(|n| *n > 0)),
            PageTab::Board => ("Board", None),
            PageTab::Features => ("Features", None),
            PageTab::PullRequests => (
                "Pull requests",
                self.prs.as_ref().and_then(prs::Page::count),
            ),
            PageTab::Memory(MemoryTab::Docs) => ("Docs", None),
            PageTab::Memory(MemoryTab::Wiki) => ("Wiki", None),
            PageTab::Memory(MemoryTab::Page(tab)) => (
                match tab {
                    memory::Tab::Decisions => "Decisions",
                    memory::Tab::Review => "Check-up",
                    memory::Tab::Skills => "Skills",
                    memory::Tab::Lessons => "Lessons",
                },
                self.memory
                    .as_ref()
                    .and_then(|p| p.count(tab, &self.proposals)),
            ),
        };
        match n.filter(|_| counts || self.tab_on() == Some(tab)) {
            Some(n) => format!("{name} {n}"),
            None => name.into(),
        }
    }

    /// The section's tabs on a row of their own under the strip (backlog #750), the
    /// one open filled, and where each is. Too long for `width`, the air in them goes
    /// first, then the `[ ]`, then the counts of the ones not open.
    fn tabs_line(&self, width: u16) -> (Line<'static>, Vec<(u16, u16, PageTab)>) {
        let t = self.settings.theme;
        let on = self.tab_on();
        let row = |pad: usize, keys: bool, counts: bool| {
            let mut spans: Vec<Span<'static>> = vec![" ".into()];
            let mut places = Vec::new();
            let mut at = 1;
            for tab in self.page_tabs() {
                let air = " ".repeat(pad);
                let name = format!("{air}{}{air}", self.tab_name(tab, counts));
                let to = at + name.width() as u16;
                places.push((at, to, tab));
                at = to;
                spans.push(if Some(tab) == on {
                    name.fg(t.bg).bg(t.accent).bold()
                } else {
                    name.fg(t.fg)
                });
            }
            if keys {
                spans.push("  [ ]".fg(t.accent).bold());
            }
            (Line::from(spans), places)
        };
        [(2, true, true), (1, true, true), (1, false, true)]
            .into_iter()
            .map(|(pad, keys, counts)| row(pad, keys, counts))
            .find(|(line, _)| line.width() <= width as usize)
            .unwrap_or_else(|| row(1, false, false))
    }

    /// Which of Memory's tabs is open.
    fn memory_tab(&self) -> MemoryTab {
        match &self.memory {
            Some(page) => MemoryTab::Page(page.tab),
            None if self.wiki.is_some() => MemoryTab::Wiki,
            None => MemoryTab::Docs,
        }
    }

    /// Section pages are live (#273): the open one loads again every
    /// `PAGE_RELOAD`, keeping its cursor, so there's no reload key. Backlog
    /// items and proposals come pushed. Not while a session is attached over it.
    async fn reload_page(&mut self) {
        self.page_loaded = Instant::now();
        // The docs beside a session show only while attached, so they reload then.
        if self.diff_shown() {
            self.load_beside().await;
        } else if self.beside_shown()
            && let Some(b) = &mut self.beside
        {
            let acts = b.page.refresh();
            self.load_beside().await;
            for act in acts {
                self.docs_on = DocsOn::Beside;
                Box::pin(self.docs_do(act)).await;
            }
        }
        if self.view.is_some() {
            return;
        }
        if self.memory.is_some() {
            self.load_memory().await;
        }
        if self.prs.is_some() {
            self.load_prs().await;
        }
        self.load_flow().await;
        if self.supervisor.is_some() {
            self.load_supervisor().await;
        }
        if self.wiki.is_some() {
            self.load_wiki().await;
        }
        if self.digest.is_some() {
            self.fetch_digest(true).await;
        }
        if let Some(page) = &mut self.docs {
            let acts = page.refresh();
            self.fetch_docs(false).await;
            for act in acts {
                self.docs_on = DocsOn::Home;
                Box::pin(self.docs_do(act)).await;
            }
        }
        // Home, on the composer: its supervisor line and repositories.
        if self.section() == Section::Inbox && self.row() == Some(InboxRow::Compose) {
            self.load_glance().await;
            self.load_repos().await;
        }
    }

    async fn open_prs(&mut self) {
        // Just loaded: the next live reload is a full `PAGE_RELOAD` away.
        self.page_loaded = Instant::now();
        self.prs = Some(prs::Page::default());
        self.load_prs().await;
        self.read_prs_now();
    }

    /// Has the daemon read the open pull requests from GitHub again, off the key loop,
    /// while a page that shows them is open: it opened, or the terminal is back in
    /// focus (backlog #800).
    fn read_prs_now(&self) {
        let flow = self
            .backlog
            .as_ref()
            .is_some_and(|p| p.filter == backlog::Filter::Flow);
        let Some(tx) = self.run_done.clone() else {
            return;
        };
        if self.view.is_some() || !(flow || self.prs.is_some() || self.supervisor.is_some()) {
            return;
        }
        let client = self.client.clone();
        tokio::spawn(async move {
            let got = client.supervisor_watch(true).await;
            let _ = tx.send(RunDone::Watched(got.map_err(|e| format!("{e:#}"))));
        });
    }

    /// A fresh read came in. One that failed leaves what the pages have: they load
    /// again on their own, and say why then.
    fn watched(&mut self, got: Result<valkyrie_proto::supervisor::Watch, String>) {
        let Ok(watch) = got else { return };
        if let Some(page) = &mut self.backlog {
            page.prs = watch.prs.clone();
        }
        if let Some(page) = &mut self.supervisor {
            page.watched(Ok(watch.clone()));
        }
        if let Some(page) = &mut self.prs {
            page.loaded(Ok(watch));
        }
    }

    async fn load_prs(&mut self) {
        let got = self
            .client
            .supervisor_watch(false)
            .await
            .map_err(|e| format!("{e:#}"));
        if let Some(page) = &mut self.prs {
            page.loaded(got);
        }
    }

    async fn prs_keys(&mut self, bytes: &[u8]) {
        let Some(page) = &mut self.prs else { return };
        for act in page.keys(bytes) {
            match act {
                prs::Do::Close => self.prs = None,
                prs::Do::Open(url) => self.open_url(&url),
            }
        }
    }

    /// Item id to the number its repository calls it, for what shows item ids.
    fn item_numbers(&self) -> std::collections::HashMap<u32, u32> {
        self.items.iter().map(|i| (i.id, i.number)).collect()
    }

    async fn open_memory(&mut self, tab: memory::Tab) {
        // Just loaded: the next live reload is a full `PAGE_RELOAD` away.
        self.page_loaded = Instant::now();
        self.memory = Some(memory::Page::new(tab));
        self.load_memory().await;
    }

    /// Every project's decisions, with the policies' override tallies, and
    /// the retro's lessons.
    async fn load_memory(&mut self) {
        let got = self
            .client
            .decisions(None)
            .await
            .map_err(|e| format!("{e:#}"));
        let overrides = self.client.overrides().await.map_err(|e| format!("{e:#}"));
        let lessons = self.client.lessons().await.map_err(|e| format!("{e:#}"));
        let cards = self
            .client
            .decision_cards(None)
            .await
            .map_err(|e| format!("{e:#}"));
        if let Some(page) = &mut self.memory {
            page.overrides_loaded(overrides);
            page.loaded(got);
            page.lessons_loaded(lessons);
            page.cards_loaded(cards);
        }
    }

    /// `x` twice on a lesson: forgotten, with a tombstone so the retro doesn't
    /// write it again.
    async fn forget_lesson(&mut self, project: PathBuf, moment: String) {
        match self.client.forget_label(project, moment).await {
            Ok(t) => self.say(format!(
                "forgot the lesson on {}",
                valkyrie_proto::Label::moment_ref(&t.conversation, &t.call)
            )),
            Err(e) => self.say(format!("couldn't forget it: {e:#}")),
        }
        let lessons = self.client.lessons().await.map_err(|e| format!("{e:#}"));
        if let Some(page) = &mut self.memory {
            page.lessons_loaded(lessons);
        }
    }

    async fn memory_keys(&mut self, bytes: &[u8]) {
        let Some(page) = &mut self.memory else { return };
        for act in page.keys(bytes, &self.proposals) {
            match act {
                memory::Do::Close => self.memory = None,
                memory::Do::Review { index, accept } => {
                    self.last_answer = None;
                    if let Some(said) = self.review_at(index, accept).await {
                        self.status = said;
                    }
                    if let (Some(undo), Some(page)) = (self.last_answer.take(), &mut self.memory) {
                        page.undo = undo;
                    }
                    self.reload_memory_decisions().await;
                }
                memory::Do::Edit { index } => self.edit_proposal(index).await,
                memory::Do::Reword(d) => self.reword_policy(&d).await,
                memory::Do::Undo => self.undo_review().await,
                memory::Do::Act {
                    project,
                    id,
                    title,
                    seen,
                    action,
                } => self.act_on_card(project, id, title, seen, action).await,
                memory::Do::KeepAll(cards) => self.keep_all(cards).await,
                memory::Do::Forget { project, moment } => self.forget_lesson(project, moment).await,
                memory::Do::Say(text) => self.say(text),
            }
        }
    }

    /// After an answer: an accepted one joins its kind's group; the notes stay.
    async fn reload_memory_decisions(&mut self) {
        if self.memory.is_none() {
            return;
        }
        let got = self
            .client
            .decisions(None)
            .await
            .map_err(|e| format!("{e:#}"));
        let overrides = self.client.overrides().await.map_err(|e| format!("{e:#}"));
        let cards = self
            .client
            .decision_cards(None)
            .await
            .map_err(|e| format!("{e:#}"));
        if let Some(page) = &mut self.memory {
            page.decisions_loaded(got);
            page.overrides_loaded(overrides);
            page.cards_loaded(cards);
        }
    }

    /// `e` on a proposal: its words in your editor, accepted as you leave them
    /// (`accept_edited`).
    async fn edit_proposal(&mut self, i: usize) {
        let Some(d) = self.proposals.get(i) else {
            return;
        };
        // A flagged decision or a proposed scope is in use already: `a` or `d`.
        if d.status != valkyrie_proto::DecisionStatus::Proposed {
            return self.say(format!(
                "#{} is in use already: e rewrites a proposal",
                d.id
            ));
        }
        let was = memory::Wording::of(d);
        let (text, title) = (was.text(), d.title.clone());
        let what = Edited::Proposal {
            project: d.project.clone(),
            id: d.id,
            seen: d.updated,
            habit: memory::is_habit(d),
            was,
        };
        self.start_edit(what, text, title).await;
    }

    /// `e` on an accepted policy: its words in your editor, saved in place as
    /// you leave them (`reword`), so a policy you keep overriding is reworded on
    /// the evidence its detail quotes (backlog #309).
    async fn reword_policy(&mut self, d: &valkyrie_proto::Decision) {
        let was = memory::Wording::of(d);
        let what = Edited::Reword {
            project: d.project.clone(),
            id: d.id,
            seen: d.updated,
            habit: memory::is_habit(d),
        };
        self.start_edit(what, was.text(), d.title.clone()).await;
    }

    /// Saves a policy as you reworded it, then confirms it, so its override count
    /// starts over from the new words. Your file goes only once it's saved.
    async fn reword(&mut self, what: Edited, text: String, path: PathBuf) {
        let Edited::Reword {
            project,
            id,
            seen,
            habit,
        } = what
        else {
            return;
        };
        let w = match memory::Wording::parse(&text, habit) {
            Ok(w) => w,
            Err(why) => {
                return self.say(format!("not saved, yours is in {}: {why}", path.display()));
            }
        };
        let action = ReviewAction::Edit {
            title: w.title,
            body: w.body,
            kind: w.kind,
            scope: w.scope,
        };
        let edited = match self
            .client
            .review(project.clone(), id, action, Some(seen))
            .await
        {
            Ok(d) => d,
            Err(e) => {
                return self.say(format!("not saved, yours is in {}: {e:#}", path.display()));
            }
        };
        let _ = std::fs::remove_file(&path);
        let confirmed = self
            .client
            .review(project, id, ReviewAction::Confirm, Some(edited.updated))
            .await;
        self.say(match confirmed {
            Ok(d) => format!("reworded #{id} {}; its override count starts over", d.title),
            Err(e) => format!(
                "reworded #{id} {}, but its override count still runs from before: {e:#}",
                edited.title
            ),
        });
        self.reload_memory_decisions().await;
    }

    /// Accepts a proposal as you rewrote it. Your file goes only once it's
    /// accepted; otherwise the message says where it is.
    async fn accept_edited(&mut self, what: Edited, text: String, path: PathBuf) {
        let Edited::Proposal {
            project,
            id,
            seen,
            habit,
            was,
        } = what
        else {
            return;
        };
        let mut w = match memory::Wording::parse(&text, habit) {
            Ok(w) => w,
            Err(why) => {
                return self.say(format!(
                    "not accepted, yours is in {}: {why}",
                    path.display()
                ));
            }
        };
        // A scope sent settles it: only one you changed goes, and
        // only then does `z` put the old one back. No `scope:` line: left as is.
        let mut was = was;
        if w.scope.is_none() || w.scope == was.scope {
            w.scope = None;
            was.scope = None;
        }
        let action = ReviewAction::Revise {
            title: w.title,
            body: w.body,
            kind: w.kind,
            scope: w.scope,
        };
        match self
            .client
            .review(project.clone(), id, action, Some(seen))
            .await
        {
            Ok(d) => {
                let _ = std::fs::remove_file(&path);
                if let Some(page) = &mut self.memory {
                    page.undo = Some(memory::Undo {
                        project,
                        id,
                        title: d.title.clone(),
                        seen: d.updated,
                        how: memory::Reverse::Reopen(Some(was)),
                    });
                }
                self.say(format!("accepted #{id} {}, as you wrote it", d.title));
                self.reload_memory_decisions().await;
            }
            Err(e) => self.say(format!(
                "not accepted, yours is in {}: {e:#}",
                path.display()
            )),
        }
    }

    /// A key on a Review card (backlog #550): keep (confirmed as of now, so
    /// its review date starts over), retire (`z` brings it back), pin or unpin.
    async fn act_on_card(
        &mut self,
        project: PathBuf,
        id: u32,
        title: String,
        seen: u64,
        action: ReviewAction,
    ) {
        let what = match action {
            ReviewAction::Confirm => "kept",
            ReviewAction::Retire => "retired",
            ReviewAction::Pin => "pinned",
            ReviewAction::Unpin => "unpinned",
            _ => "changed",
        };
        let retire = action == ReviewAction::Retire;
        match self
            .client
            .review(project.clone(), id, action, Some(seen))
            .await
        {
            Ok(d) => {
                if retire && let Some(page) = &mut self.memory {
                    page.undo = Some(memory::Undo {
                        project,
                        id,
                        title: d.title.clone(),
                        seen: d.updated,
                        how: memory::Reverse::Reopen(None),
                    });
                }
                let more = match retire {
                    true => "; z brings it back",
                    false => "",
                };
                self.say(format!("{what} #{id} {}{more}", d.title));
            }
            Err(e) => self.say(format!("#{id} {title} wasn't {what}: {e:#}")),
        }
        self.reload_memory_decisions().await;
    }

    /// `A` on Review: keeps every card of the selected card's batched group.
    async fn keep_all(&mut self, cards: Vec<(PathBuf, u32, u64)>) {
        let (mut kept, mut failed) = (0usize, Vec::new());
        for (project, id, seen) in cards {
            match self
                .client
                .review(project, id, ReviewAction::Confirm, Some(seen))
                .await
            {
                Ok(_) => kept += 1,
                Err(e) => failed.push(format!("#{id}: {e:#}")),
            }
        }
        self.say(match failed.first() {
            None => format!("kept {kept}"),
            Some(why) => format!("kept {kept}; {} weren't: {why}", failed.len()),
        });
        self.reload_memory_decisions().await;
    }

    /// `z` on Memory: takes back the last answer given there. An accept or a
    /// reject goes back to review (in its own words, if you rewrote it on the
    /// way in); a retire comes back into use.
    async fn undo_review(&mut self) {
        let Some(u) = self.memory.as_mut().and_then(|p| p.undo.take()) else {
            return self.say("nothing to undo".into());
        };
        let id = u.id;
        let action = ReviewAction::Reopen;
        let said = match self
            .client
            .review(u.project.clone(), id, action, Some(u.seen))
            .await
        {
            Err(e) => format!("couldn't undo: {e:#}"),
            Ok(d) => match u.how {
                memory::Reverse::Reopen(None)
                    if d.status == valkyrie_proto::DecisionStatus::Active =>
                {
                    format!("#{id} {} is in use again", d.title)
                }
                memory::Reverse::Reopen(None) => {
                    format!("#{id} {} is up for review again", d.title)
                }
                memory::Reverse::Reopen(Some(was)) => {
                    let back = ReviewAction::Edit {
                        title: was.title,
                        body: was.body,
                        kind: was.kind,
                        scope: was.scope,
                    };
                    match self
                        .client
                        .review(u.project, id, back, Some(d.updated))
                        .await
                    {
                        Ok(d) => format!(
                            "#{id} {} is up for review again, as it was proposed",
                            d.title
                        ),
                        Err(e) => format!("#{id} is up for review again, but in your words: {e:#}"),
                    }
                }
            },
        };
        self.say(said);
        self.reload_memory_decisions().await;
    }

    /// Sets the open section page aside for the session it attaches to.
    fn park(&mut self) {
        // What was waiting on the daemon is answered by the attach itself.
        if let Some(p) = &mut self.wiki {
            p.starting = false;
        }
        if let Some(p) = &mut self.digest {
            p.resuming = false;
        }
        let page = if let Some(p) = self.backlog.take() {
            Some(Parked::Backlog(Box::new(p)))
        } else if let Some(p) = self.watch.take() {
            Some(Parked::Watch(Box::new(p)))
        } else if let Some(p) = self.wiki.take() {
            Some(Parked::Wiki(Box::new(p)))
        } else if let Some(mut p) = self.chats_page.take() {
            p.starting = false;
            Some(Parked::Chats(Box::new(p)))
        } else {
            self.digest.take().map(|p| Parked::Digest(Box::new(p)))
        };
        if page.is_some() {
            self.parked = page;
        }
    }

    /// After an attach from a page: if it didn't attach after all, the page
    /// comes straight back rather than waiting to surface on a later detach.
    fn unpark_unless_attached(&mut self) {
        if self.view.is_none() {
            self.unpark();
        }
    }

    /// Back home: the page you attached from, as you left it, unless one is open.
    fn unpark(&mut self) {
        let open = self.backlog.is_some()
            || self.wiki.is_some()
            || self.digest.is_some()
            || self.chats_page.is_some()
            || self.watch.is_some();
        match self.parked.take() {
            _ if open => {}
            Some(Parked::Backlog(p)) => self.backlog = Some(*p),
            Some(Parked::Watch(p)) => self.watch = Some(*p),
            Some(Parked::Wiki(p)) => self.wiki = Some(*p),
            Some(Parked::Digest(p)) => self.digest = Some(*p),
            Some(Parked::Chats(p)) => self.chats_page = Some(*p),
            None => {}
        }
    }

    /// The strip on top of home: `ᛒ  Home 5   Backlog   Memory   History`, the
    /// one on screen bold and underlined, Home's count in the ask color. Under
    /// 100 columns the others are a letter, but Home is always spelled out: the
    /// lone `H` is History, as in `g h` (#581). Also where each name is.
    fn strip_line(&self, width: u16, now: u64) -> (Line<'static>, Vec<(u16, u16, Section)>) {
        let t = self.settings.theme;
        // The rune as an accent chip, then the name where there's room (#286).
        let rune = match &t.rain {
            Some(colors) => rain::glitch(" ᛒ ", now, colors.glyphs),
            None => " ᛒ ".to_string(),
        };
        let mut spans = vec![rune.fg(t.bg).bg(t.accent).bold()];
        let narrow = width < 100;
        if !narrow {
            spans.push(WORDMARK.fg(t.accent).bold());
        }
        let here = self.section();
        let mut places = Vec::new();
        for section in Section::ALL {
            spans.push(if narrow { " " } else { "  " }.into());
            let from = Line::from(spans.clone()).width() as u16;
            let on = section == here;
            let name = match (narrow && !on, section) {
                (true, Section::Inbox) => "Home".to_string(),
                (true, s) => s.name()[..1].to_string(),
                (false, s) => s.name().to_string(),
            };
            // The one on screen is a chip on the selection color.
            let chip = |s: Span<'static>| if on { s.bg(t.selection) } else { s };
            spans.push(chip(" ".into()));
            spans.push(chip(if on {
                name.fg(t.fg).bold()
            } else {
                name.fg(t.dim())
            }));
            if section == Section::Inbox && self.need_you() > 0 {
                spans.push(chip(format!(" {}", self.need_you()).fg(t.needs).bold()));
            }
            spans.push(chip(" ".into()));
            let to = Line::from(spans.clone()).width() as u16;
            places.push((from, to, section));
        }
        (Line::from(spans), places)
    }

    /// The Inbox frame's title: ` Home · 2 need you `, or all clear.
    fn inbox_title(&self) -> Line<'static> {
        let t = self.settings.theme;
        let need = self.need_you();
        let title = vec![
            " Home".fg(t.fg).bold(),
            " · ".fg(t.dim()),
            if need == 0 {
                "all clear ".fg(t.muted)
            } else {
                format!("{need} need{} you ", if need == 1 { "s" } else { "" }).fg(t.needs)
            },
        ];
        Line::from(title)
    }

    /// The strip's right end, longest first: the host, how many are running and
    /// the time; then without the host, which can be long (a CI runner's is).
    fn strip_places(&self) -> [Vec<Span<'static>>; 2] {
        let t = self.settings.theme;
        let host = remote().map_or_else(valkyrie_proto::hostname, str::to_string);
        let running = self.sessions.iter().filter(|s| is_running(s)).count();
        let clock = jiff::ZonedDateTime::now().strftime("%H:%M").to_string();
        [
            vec![format!(" {host} · {running} running · {clock} ").fg(t.muted)],
            vec![format!(" {running} running · {clock} ").fg(t.muted)],
        ]
    }

    /// Whether home shows a session's detail as its own screen: narrow, opened
    /// with Enter, and a session still selected.
    fn narrow_detail(&self) -> bool {
        self.home_detail
            && self.home_cols.get() < 100
            && matches!(self.row(), Some(InboxRow::Queue(_) | InboxRow::Session(_)))
    }

    /// The row under the cursor.
    fn row(&self) -> Option<InboxRow> {
        self.inbox_rows().get(self.selected).copied()
    }

    /// Backlog items agents filed that nobody has kept or dropped yet, oldest
    /// first. One an agent filed and took itself is its own work, under way.
    fn filed(&self) -> Vec<&Item> {
        far::filed(&self.items)
    }

    /// The one count of what waits on you: every Needs-you row, a batched row
    /// counting its items. The header, the ⌂ and the status line all show it.
    /// What the supervisor offers to start is on its own page, not here (#794).
    fn need_you(&self) -> usize {
        // A step the quota holds waits for its reset, not for you (backlog #306).
        self.queue.iter().filter(|q| !step_held(q)).count()
            + valkyrie_proto::Move::count(&self.moves)
            + self.proposals.len()
            + self.job_proposals.len()
            + self.failed_reports().count()
            + self.filed().len()
            + usize::from(!self.disk.is_empty())
            + usize::from(self.low_memory.is_some())
            + self.far.need_you()
    }

    /// The other host whose row is under the cursor.
    fn far_host(&self) -> Option<&far::Host> {
        match self.row()? {
            InboxRow::Far(i, _) => self.far.hosts.get(i),
            _ => None,
        }
    }

    /// ` · box not heard from`, for a line that says nothing waits: what waits on a
    /// host that isn't heard from isn't known.
    fn unheard(&self) -> String {
        match self.far.unheard()[..] {
            [] => String::new(),
            ref names => format!(" · {} not heard from", names.join(", ")),
        }
    }

    /// What a pack's avatar shows: formed while something needs you, gathering
    /// since the longest-running agent started, else latent.
    fn avatar_mood(&self) -> avatar::Mood {
        if self.need_you() > 0 {
            return avatar::Mood::Formed;
        }
        self.sessions
            .iter()
            .filter(|s| is_running(s))
            .map(|s| s.status.since_ms)
            .min()
            .map_or(avatar::Mood::Latent, |since_ms| avatar::Mood::Gathering {
                since_ms,
            })
    }

    /// The sessions the Inbox lists under Sessions: every one, the ones in Needs
    /// you too, so its count is how many you have going and never drops when one
    /// asks (backlog #387). Tab order whatever their state, so a row never moves;
    /// the panes of a split tab sit together.
    fn listed(&self) -> Vec<&SessionInfo> {
        self.listed_tabs().into_iter().flatten().collect()
    }

    /// `listed`, by tab.
    fn listed_tabs(&self) -> Vec<Vec<&SessionInfo>> {
        let kept = |tab: Vec<usize>| -> Vec<&SessionInfo> {
            tab.into_iter()
                .map(|i| &self.sessions[i])
                // Chats have a section of their own (backlog #452).
                .filter(|s| !s.kind.is_chat())
                // So do personal jobs' runs, there too (backlog #529).
                .filter(|s| !personal_run(s))
                .collect()
        };
        let tabs = self.tabs().into_iter().map(kept);
        tabs.filter(|tab| !tab.is_empty()).collect()
    }

    /// `listed` as Home draws it, each under the one whose agent started it
    /// (#668), with how many it's under.
    fn nested(&self) -> Vec<(&SessionInfo, usize)> {
        let tabs = self.listed_tabs();
        nest(&tabs)
            .iter()
            .flat_map(|n| tabs[n.tab].iter().map(|&s| (s, n.depth)))
            .collect()
    }

    /// The selection's row in the queue, if it is there.
    fn queue_index(&self) -> Option<usize> {
        match self.row()? {
            InboxRow::Queue(i) => Some(i),
            _ => None,
        }
    }

    /// Scrolls the shown proposal's text by `pages` (a page less a row, so the
    /// last row stays in sight).
    fn scroll_proposal(&self, pages: i32) {
        let page = i32::from(self.proposal_scroll.get().rows.saturating_sub(1).max(1));
        self.scroll_proposal_rows(pages * page);
    }

    fn scroll_proposal_rows(&self, rows: i32) {
        let mut at = self.proposal_scroll.get();
        at.top = (i32::from(at.top) + rows).clamp(0, i32::from(u16::MAX)) as u16;
        self.proposal_scroll.set(at);
    }

    /// The wheel over a proposal's text scrolls it, and a click on a link in it
    /// opens the link. Anything else is not for it.
    fn on_proposal_mouse(&mut self, m: Mouse) {
        let at = self.proposal_scroll.get();
        if !at.area.contains(ratatui::layout::Position::new(m.x, m.y)) {
            return;
        }
        match m.kind {
            MouseKind::WheelUp => self.scroll_proposal_rows(-WHEEL_ROWS),
            MouseKind::WheelDown => self.scroll_proposal_rows(WHEEL_ROWS),
            MouseKind::Press => {
                if let Some(url) = self.proposal_link_at(m.x, m.y) {
                    self.open_url(&url);
                }
            }
            _ => {}
        }
    }

    /// The link drawn at screen cell (`x`, `y`) of the proposal's text, if any.
    fn proposal_link_at(&self, x: u16, y: u16) -> Option<String> {
        let at = self.proposal_scroll.get();
        if !at.area.contains(ratatui::layout::Position::new(x, y)) {
            return None;
        }
        let row = usize::from(y - at.area.y + at.top);
        let col = x - at.area.x;
        self.proposal_links
            .borrow()
            .iter()
            .find(|l| l.row == row && (l.from..l.to).contains(&col))
            .and_then(|l| match &l.target {
                markdown::Target::Url(url) => Some(url.clone()),
                markdown::Target::Doc(_) => None,
            })
    }

    /// Enter on a move (backlog #359): what it's about, opened. A merge is the
    /// pull request, a plan its doc, an item its card, anything else the session.
    async fn open_move(&mut self, i: usize) {
        use valkyrie_proto::Door;
        let Some(m) = self.moves.get(i) else { return };
        if let Some(of) = m.ask.as_ref().map(|a| a.of) {
            return self.open_ask(of).await;
        }
        match m.door.clone() {
            Door::Session { id } => self.attach(id).await,
            Door::Pr { url } => self.open_url(&url),
            Door::Doc { id } => {
                self.open_docs().await;
                self.docs_on = DocsOn::Home;
                Box::pin(self.docs_do(docs::Do::Open(id.to_string()))).await;
            }
            Door::Item { id } => self.open_backlog_at(id).await,
            Door::Resume { .. } => self.say("that session has ended".into()),
        }
    }

    /// `a` on a move (backlog #359): does it, where the Inbox can. A plan gets an
    /// approving comment its agent hears, an item is shipped or accepted.
    async fn do_move(&mut self, i: usize) {
        use valkyrie_proto::{Door, ItemStatus, MoveKind};
        let Some(m) = self.moves.get(i).cloned() else {
            return;
        };
        // Read first: it's accepted in there.
        if m.ask.is_some() {
            return self.open_move(i).await;
        }
        let said = match (m.kind, &m.door) {
            (MoveKind::Approve, Door::Doc { id }) => {
                match self
                    .client
                    .comment_doc(id.to_string(), None, APPROVE_COMMENT.into())
                    .await
                {
                    Ok((_, Some(to))) => format!("approved doc {id}; {to} hears it next"),
                    Ok((_, None)) => format!("approved doc {id}"),
                    Err(e) => format!("can't approve doc {id}: {e:#}"),
                }
            }
            (MoveKind::Ship | MoveKind::Accept, Door::Item { id }) => {
                let (status, did) = if m.kind == MoveKind::Ship {
                    (ItemStatus::Shipped, "shipped")
                } else {
                    (ItemStatus::Open, "accepted")
                };
                match self
                    .client
                    .change_item(*id, ItemChange::Status { status })
                    .await
                {
                    Ok((item, _)) => format!("{did} #{} {}", item.number, item.title),
                    Err(e) => format!("can't: {e:#}"),
                }
            }
            _ => return self.open_move(i).await,
        };
        self.say(said);
    }

    /// `↩` on a `merge PR` row (backlog #365): a review run over every merge
    /// move's PR, in the merge order the PR poll worked out, unknown ones last.
    async fn start_run(&mut self) {
        use valkyrie_proto::{Door, MoveKind};
        let mut urls: Vec<String> = self
            .moves
            .iter()
            .filter(|m| m.kind == MoveKind::Merge)
            .filter_map(|m| match &m.door {
                Door::Pr { url } => Some(url.clone()),
                _ => None,
            })
            .collect();
        urls.dedup();
        let order: std::collections::HashMap<String, u32> =
            match tokio::time::timeout(PREVIEW_WAIT, self.client.supervisor_watch(false)).await {
                Ok(Ok(w)) => w
                    .prs
                    .into_iter()
                    .filter_map(|p| Some((p.url, p.order?)))
                    .collect(),
                _ => std::collections::HashMap::new(),
            };
        urls.sort_by_key(|u| order.get(u).copied().unwrap_or(u32::MAX));
        self.run = review_run::Run::new(urls);
        self.run_load();
    }

    /// Reads the run's PR on show, off the key loop: `gh` takes a while.
    fn run_load(&mut self) {
        let (Some(url), Some(tx)) = (
            self.run.as_ref().and_then(|r| r.url()).map(str::to_owned),
            self.run_done.clone(),
        ) else {
            return;
        };
        let client = self.client.clone();
        tokio::spawn(async move {
            let got = client.review_pr(url.clone()).await;
            let _ = tx.send(RunDone::Loaded(
                url,
                got.map(Box::new).map_err(|e| format!("{e:#}")),
            ));
        });
    }

    /// Keys while the review run is open.
    fn run_keys(&mut self, bytes: &[u8]) {
        let Some(run) = self.run.as_mut() else { return };
        let Some(d) = run.keys(bytes) else { return };
        self.run_do(d);
    }

    fn run_do(&mut self, d: review_run::Do) {
        use review_run::Do;
        match d {
            Do::Leave => {
                if let Some(run) = self.run.take() {
                    self.say(run.summary());
                }
            }
            Do::Load(_) => self.run_load(),
            Do::Open(url) => self.open_url(&url),
            Do::Picture(url, shot) => self.open_picture(&url, shot, !picture_view::draws_here()),
            Do::Merge(url) => {
                let Some(tx) = self.run_done.clone() else {
                    return;
                };
                if let Some(run) = self.run.as_mut() {
                    run.set_busy(Some(format!("merging {}…", prs::number(&url))));
                }
                let client = self.client.clone();
                tokio::spawn(async move {
                    let got = client.merge_pr(url.clone()).await;
                    let _ = tx.send(RunDone::Merged(url, got.map_err(|e| format!("{e:#}"))));
                });
            }
            Do::Comment(url, text) => {
                let Some(tx) = self.run_done.clone() else {
                    return;
                };
                let client = self.client.clone();
                tokio::spawn(async move {
                    let got = client.comment_pr(url, text).await;
                    let _ = tx.send(RunDone::Commented(got.map_err(|e| format!("{e:#}"))));
                });
            }
        }
    }

    /// Opens a picture from `url`'s proof in the desktop's viewer, or draws it here;
    /// `viewer`: there is one in front of you, with the daemon's files on this machine.
    fn open_picture(&mut self, url: &str, shot: picture_view::Kept, viewer: bool) {
        if !viewer {
            let (about, cant) = (prs::number(url), check_proof::elsewhere(url));
            if let Some(w) = picture_view::Window::proof(shot, about, cant) {
                self.ask_window(w);
            }
            return;
        }
        let picture_view::Kept { item, name, .. } = shot;
        let Some(tx) = self.run_done.clone() else {
            return;
        };
        let client = self.client.clone();
        tokio::spawn(async move {
            let got = match client.step_image(item, name.clone()).await {
                Ok(path) => links::open_file(&path).await,
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(RunDone::Picture(match got {
                Ok(()) => format!("opened {name} in your picture viewer"),
                Err(e) => format!("couldn't open {name}: {e}"),
            }));
        });
    }

    /// A review run's request came back. A merge goes on to the next PR, read
    /// again now that the merge may have changed what it collides with.
    fn on_run_done(&mut self, done: RunDone) {
        match done {
            RunDone::Loaded(url, got) => {
                if let Some(run) = self.run.as_mut() {
                    run.loaded(&url, got.map(|r| *r));
                }
            }
            RunDone::Merged(url, Ok(said)) => {
                self.say(said);
                let next = self.run.as_mut().and_then(|r| r.merged(&url));
                match next {
                    Some(d) => self.run_do(d),
                    None => {
                        if let Some(run) = self.run.take() {
                            self.say(run.summary());
                        }
                    }
                }
            }
            RunDone::Merged(_, Err(e)) => {
                if let Some(run) = self.run.as_mut() {
                    run.set_busy(None);
                }
                self.say(e);
            }
            RunDone::Watched(got) => self.watched(got),
            RunDone::Picture(said) => self.say(said),
            RunDone::Fitted(got) => self.picture_fitted(got),
            RunDone::Mockup {
                id,
                step,
                got,
                draw,
            } => self.mockup_opened(id, step, got, draw),
            RunDone::Commented(Ok(said)) => self.say(format!("comment {said}")),
            RunDone::Commented(Err(e)) => self.say(format!("can't send it: {e}")),
        }
    }

    /// Opens `url` from the home screen, and says so.
    fn open_url(&mut self, url: &str) {
        let said = match links::open(url) {
            Ok(links::Opened::Browser) => format!("opened {url}"),
            Ok(links::Opened::Copied) => format!("copied {url} (no browser over SSH)"),
            Err(e) => format!("couldn't open {url}: {e}"),
        };
        self.say(said);
    }

    /// A proposal's text in `area`, scrolled as `proposal_scroll` says, with how
    /// much is left below.
    /// `head` (plain lines) comes first, then the body as markdown.
    fn draw_proposal_text(
        &self,
        frame: &mut ratatui::Frame,
        area: Rect,
        d: &Decision,
        head: Vec<Line<'static>>,
    ) {
        let t = self.settings.theme;
        let body = markdown::render(&d.body, area.width, t);
        let mut lines = head;
        if !body.lines.is_empty() {
            // A row between the head and the body.
            lines.push(Line::default());
        }
        // The head may wrap; the body comes back wrapped to fit, so its links'
        // rows only move down by the rows above it.
        let shift = Paragraph::new(lines.clone())
            .wrap(Wrap { trim: false })
            .line_count(area.width.max(1));
        *self.proposal_links.borrow_mut() = body
            .links
            .into_iter()
            .map(|l| markdown::Link {
                row: l.row + shift,
                ..l
            })
            .collect();
        lines.extend(body.lines);
        let mut at = self.proposal_scroll.get();
        // Another proposal, or a new version of this one, starts at its top.
        let whose = (fnv_path(&d.project), d.id, d.updated);
        if at.whose != Some(whose) {
            at = ProposalScroll {
                whose: Some(whose),
                ..Default::default()
            };
        }
        if area.width == 0 || area.height == 0 {
            // Nothing shows, so nothing is read.
            return;
        }
        let text = Paragraph::new(lines).wrap(Wrap { trim: false });
        let total = u16::try_from(text.line_count(area.width)).unwrap_or(u16::MAX);
        let last = total.saturating_sub(area.height);
        at.top = at.top.min(last);
        at.rows = area.height;
        at.area = area;
        self.proposal_scroll.set(at);
        frame.render_widget(text.scroll((at.top, 0)), area);
        if at.top < last && area.height > 0 {
            let more = format!(" ↓ {} more rows · PgDn / wheel ", last - at.top);
            let width = (more.chars().count() as u16).min(area.width);
            let row = Rect::new(
                area.x + area.width - width,
                area.y + area.height - 1,
                width,
                1,
            );
            frame.render_widget(
                Paragraph::new(more.fg(t.accent).bold()).style(style::Style::new().bg(t.panel)),
                row,
            );
        }
    }

    /// The proposal the cursor answers: the oldest, on the Decide row.
    /// The selected session's close-out, while it offers one (backlog #362).
    fn close_offer(&self) -> Option<(SessionId, CloseOut)> {
        let (Some(id), _) = self.selection() else {
            return None;
        };
        let s = self.sessions.iter().find(|s| s.id == id)?;
        valkyrie_proto::wrap::close_out(s.status.state, s.work.as_ref()).map(|c| (id, c.clone()))
    }

    /// Acts on the selected session's close-out, and says how it went.
    async fn close_act(&mut self, act: CloseAct) {
        let Some((id, _)) = self.close_offer() else {
            return;
        };
        self.status = match self.client.close_out(id, act).await {
            Ok(said) => said,
            Err(e) => format!("couldn't: {e:#}"),
        };
        self.refresh().await;
    }

    fn proposal(&self) -> Option<&Decision> {
        match self.row()? {
            InboxRow::Decide => self.proposals.first(),
            _ => None,
        }
    }

    /// What the cursor is on, so it can follow that item when rows above it come or
    /// go (else `x` would kill the wrong session, `a` accept the wrong decision).
    fn anchor(&self) -> Anchor {
        match self.row() {
            Some(InboxRow::Queue(i)) => Anchor::Session(Some(self.queue[i].session)),
            Some(InboxRow::Move(i)) => Anchor::Move(self.moves[i].kind, self.moves[i].text.clone()),
            Some(InboxRow::Far(h, far::Row::Move(i))) => {
                let m = &self.far.hosts[h].needs.moves[i];
                Anchor::FarMove(h, m.kind, m.text.clone())
            }
            Some(InboxRow::Session(id)) => Anchor::Listed(id),
            Some(row) => Anchor::Record(row),
            None => Anchor::Session(None),
        }
    }

    fn restore(&mut self, anchor: Anchor) {
        if !self.cursor_moved {
            self.selected = self.resting_row();
            return;
        }
        let rows = self.inbox_rows();
        // A session's ask comes and goes in Needs you: on it, the cursor follows
        // the session to its row under Sessions once it's answered. On a row under
        // Sessions, it stays there, since those never move (backlog #387).
        let found = match anchor {
            Anchor::Record(row) => rows.iter().position(|r| *r == row),
            Anchor::Listed(id) => rows.iter().position(|r| *r == InboxRow::Session(id)),
            Anchor::Move(kind, text) => rows.iter().position(|r| match *r {
                InboxRow::Move(i) => self.moves[i].kind == kind && self.moves[i].text == text,
                _ => false,
            }),
            Anchor::FarMove(host, kind, text) => rows.iter().position(|r| match *r {
                InboxRow::Far(h, far::Row::Move(i)) if h == host => {
                    let m = &self.far.hosts[h].needs.moves[i];
                    m.kind == kind && m.text == text
                }
                _ => false,
            }),
            Anchor::Session(id) => rows.iter().position(|r| match *r {
                InboxRow::Queue(i) => Some(self.queue[i].session) == id,
                InboxRow::Session(s) => Some(s) == id,
                _ => false,
            }),
        };
        if let Some(i) = found {
            self.selected = i;
        }
        self.clamp_selection();
    }

    /// Where the cursor rests until it's moved: the first row that waits on
    /// you, else the composer, so inbox zero is the composer (backlog #276).
    fn resting_row(&self) -> usize {
        self.inbox_rows()
            .iter()
            .position(|r| waits(r) && !upkeep(r))
            .unwrap_or_else(|| self.compose_at())
    }

    /// The composer's row, under what waits on you.
    fn compose_at(&self) -> usize {
        self.inbox_rows()
            .iter()
            .position(|r| *r == InboxRow::Compose)
            .unwrap_or(0)
    }

    fn clamp_selection(&mut self) {
        self.selected = self.selected.min(self.rows().saturating_sub(1));
    }

    /// The session under the cursor, and the queue item if the cursor is in the queue.
    /// Neither on a proposal.
    fn selection(&self) -> (Option<SessionId>, Option<&QueueItem>) {
        match self.row() {
            Some(InboxRow::Queue(i)) => (Some(self.queue[i].session), Some(&self.queue[i])),
            Some(InboxRow::Session(id)) => (Some(id), None),
            _ => (None, None),
        }
    }

    /// Accepts or rejects the proposal under the cursor. The daemon pushes the
    /// shorter list, and the cursor lands on the next one.
    /// `a`/`d` on the selected row: accept or reject a proposal, or say an active
    /// decision flagged as maybe out of date still holds, or retire it.
    async fn review(&mut self, yes: bool) {
        if self.proposal().is_none() {
            return;
        }
        if let Some(said) = self.review_at(0, yes).await {
            self.status = said;
        }
    }

    /// Reviews proposal `i` (see `review`), and says how it went.
    async fn review_at(&mut self, i: usize, yes: bool) -> Option<String> {
        let d = self.proposals.get(i)?;
        let (project, id, title, seen) = (d.project.clone(), d.id, d.title.clone(), d.updated);
        // A scope proposed for an active decision: `a` takes it,
        // `d` leaves the decision where it was, everywhere.
        if let Some(scope) = scoping(d) {
            let scope = scope.to_vec();
            let (action, done) = match yes {
                true => (ReviewAction::Scope { scope }, "scoped"),
                false => (ReviewAction::DeclineScope, "kept everywhere:"),
            };
            let said = match self.client.review(project, id, action, Some(seen)).await {
                Ok(_) => {
                    // A scope answer isn't one `z` takes back.
                    self.answered(None);
                    format!("{done} #{id} {title}")
                }
                Err(e) => format!("review failed: {e:#}"),
            };
            return Some(said);
        }
        let flagged = d.status == valkyrie_proto::DecisionStatus::Active;
        let armed = self.retire_armed.take() == Some((project.clone(), id));
        if flagged && !yes && !armed {
            self.retire_armed = Some((project, id));
            return Some(format!("d again to retire #{id}; agents stop getting it"));
        }
        let (action, done, how) = match (flagged, yes) {
            (false, true) => (
                ReviewAction::Accept,
                "accepted",
                Some(memory::Reverse::Reopen(None)),
            ),
            (false, false) => (
                ReviewAction::Reject,
                "rejected",
                Some(memory::Reverse::Reopen(None)),
            ),
            // It holds as of now: there's nothing to take back.
            (true, true) => (ReviewAction::Confirm, "still holds:", None),
            (true, false) => (
                ReviewAction::Retire,
                "retired",
                Some(memory::Reverse::Reopen(None)),
            ),
        };
        let said = match self
            .client
            .review(project.clone(), id, action, Some(seen))
            .await
        {
            Ok(d) => {
                self.answered(how.map(|how| memory::Undo {
                    project,
                    id,
                    title: title.clone(),
                    seen: d.updated,
                    how,
                }));
                format!("{done} #{id} {title}")
            }
            Err(e) => format!("review failed: {e:#}"),
        };
        Some(said)
    }

    /// What the last answer would take back (`None`: it can't be). Memory
    /// keeps it for `z` when the answer was given there.
    fn answered(&mut self, undo: Option<memory::Undo>) {
        self.last_answer = Some(undo);
    }

    /// Keys over the decisions opened from a session: move, `a`/`d` as at home, and
    /// Esc back to the session. Keys after that go to the session.
    async fn review_keys(&mut self, mut keys: &[u8]) {
        let toggle = self.settings.keys.get(Action::Tabs).map(Key::bytes);
        while let Some(cursor) = self.reviewing
            && !keys.is_empty()
        {
            // As in tab mode, its key gives the keyboard back.
            if let Some(toggle) = &toggle
                && keys.starts_with(toggle)
            {
                keys = &keys[toggle.len()..];
                self.reviewing = None;
                continue;
            }
            let key = next_key(keys);
            let whole = key.len() == keys.len();
            keys = &keys[key.len()..];
            let last = self.proposals.len().saturating_sub(1);
            match key {
                b"k" | b"\x1b[A" | b"\x1bOA" => self.reviewing = Some(cursor.saturating_sub(1)),
                b"j" | b"\x1b[B" | b"\x1bOB" => self.reviewing = Some((cursor + 1).min(last)),
                b"\x1b[6~" | b" " => self.scroll_proposal(1),
                b"\x1b[5~" => self.scroll_proposal(-1),
                b"a" | b"d" => {
                    let said = self.review_at(cursor, key == b"a").await;
                    match (said, &mut self.view) {
                        (Some(said), Some(view)) => view.notice(said),
                        (Some(said), None) => self.status = said,
                        _ => {}
                    }
                }
                [DETACH_KEY] | b"q" => self.reviewing = None,
                b"\x1b" if whole => self.reviewing = None,
                _ => {}
            }
        }
        if !keys.is_empty() && self.view.is_some() {
            Box::pin(self.on_keys(keys.to_vec())).await;
        }
    }

    async fn on_home_key(&mut self, key: HomeKey) {
        let (selected, _) = self.selection();
        if matches!(
            key,
            HomeKey::Up | HomeKey::Down | HomeKey::NextWaiting | HomeKey::Enter
        ) {
            self.cursor_moved = true;
        }
        // Any other key keeps the session a first `x` asked about.
        if key != HomeKey::Kill {
            self.kill_armed = None;
        }
        match key {
            HomeKey::Up => {
                self.selected = self.selected.saturating_sub(1);
                self.update_preview().await;
            }
            HomeKey::Down => {
                self.selected += 1;
                self.clamp_selection();
                self.update_preview().await;
            }
            HomeKey::Settings => self.open_settings().await,
            HomeKey::Rename => {
                if let Some(id) = selected {
                    let name = self
                        .sessions
                        .iter()
                        .find(|s| s.id == id)
                        .map(|s| s.name.clone());
                    self.renaming = Some((id, edit::LineEdit::new(name.unwrap_or_default())));
                }
            }
            HomeKey::Quit => self.quit = true,
            HomeKey::Enter => {
                match self.row() {
                    Some(InboxRow::Compose) => self.compose_focus("").await,
                    Some(InboxRow::Orchestrator) => {
                        self.open_orchestrator().await;
                    }
                    // Narrow, Enter shows the session's detail first; Enter there
                    // attaches.
                    Some(InboxRow::Queue(_) | InboxRow::Session(_))
                        if self.home_cols.get() < 100 && !self.home_detail =>
                    {
                        self.home_detail = true;
                    }
                    _ if selected.is_some() => {
                        let id = selected.unwrap();
                        let chat = self.sessions.iter().any(|s| s.id == id && s.kind.is_chat());
                        if chat {
                            // A chat's question is Chat's: detaching lands there
                            // (backlog #530).
                            self.open_chats().await;
                            self.park();
                        }
                        self.attach(id).await;
                        if chat {
                            self.unpark_unless_attached();
                        }
                    }
                    Some(InboxRow::Move(i))
                        if self.moves[i].kind == valkyrie_proto::MoveKind::Merge
                            && matches!(self.moves[i].door, valkyrie_proto::Door::Pr { .. }) =>
                    {
                        self.start_run().await
                    }
                    Some(InboxRow::Move(i)) => self.open_move(i).await,
                    // The proposals one at a time, a/d on each.
                    Some(InboxRow::Decide) => self.reviewing = Some(0),
                    // In the Jobs dialog, filled in: saving approves it.
                    Some(InboxRow::Job(id)) => {
                        if let Some(p) = self.job_proposals.iter().find(|p| p.id == id) {
                            let mut page = jobs::Page::answer(p);
                            page.repos_now(self.compose_defaults().0);
                            self.jobs_page = Some(page);
                        }
                    }
                    // Answered there: its own Inbox, over `valk --remote`.
                    Some(InboxRow::Far(..)) => {
                        if let Some(name) = self.far_host().map(|h| h.name().to_owned()) {
                            self.open_host(name).await;
                        }
                    }
                    Some(InboxRow::Disk) => self.free_disk(),
                    Some(InboxRow::Report(id) | InboxRow::Failed(id)) => {
                        self.open_report(id).await;
                    }
                    // Triage in the backlog, from the oldest.
                    Some(InboxRow::Filed) => {
                        if let Some(id) = self.filed().first().map(|i| i.id) {
                            self.open_backlog_at(id).await;
                        }
                    }
                    _ => {}
                }
            }
            // Another host's: nothing here can answer it.
            HomeKey::Accept | HomeKey::Reject | HomeKey::Answer(_) if self.far_host().is_some() => {
                let name = self.far_host().map(|h| h.name().to_owned());
                let name = name.unwrap_or_default();
                self.say(format!("that waits on {name}: ↩ opens {name} to answer it"));
            }
            HomeKey::Accept | HomeKey::Reject | HomeKey::Other if self.offered().is_some() => {
                self.take_step(key).await
            }
            HomeKey::Accept | HomeKey::Reject if matches!(self.row(), Some(InboxRow::Job(_))) => {
                if let Some(InboxRow::Job(id)) = self.row() {
                    self.answer_job(id, key == HomeKey::Accept, None).await;
                }
            }
            HomeKey::Reject if self.row() == Some(InboxRow::Doctor) => self.hide_findings(),
            HomeKey::Accept if matches!(self.row(), Some(InboxRow::Move(_))) => {
                if let Some(InboxRow::Move(i)) = self.row() {
                    self.do_move(i).await;
                }
            }
            // On a session whose close-out names a next piece: go on to it.
            HomeKey::Accept
                if self.proposal().is_none()
                    && matches!(
                        self.close_offer(),
                        Some((_, CloseOut::Left { next: Some(_), .. }))
                    ) =>
            {
                self.close_act(CloseAct::Continue).await
            }
            HomeKey::ReturnItem => match self.close_offer() {
                Some((_, CloseOut::Left { back: Some(_), .. })) => {
                    self.close_act(CloseAct::Return).await
                }
                _ => self.say("B puts back an item whose session has nothing in the way".into()),
            },
            HomeKey::Accept => self.review(true).await,
            HomeKey::Reject => self.review(false).await,
            HomeKey::Other => {}
            HomeKey::PageDown => self.scroll_proposal(1),
            HomeKey::PageUp => self.scroll_proposal(-1),
            HomeKey::Kill => {
                let Some(id) = selected else { return };
                // All clear (backlog #362): one `x` closes it. Else a second
                // confirms, as ever.
                let offer = self.close_offer();
                let clear = matches!(offer, Some((_, CloseOut::Clear)));
                if !clear && self.kill_armed != Some(id) {
                    self.kill_armed = Some(id);
                    return;
                }
                self.kill_armed = None;
                if offer.is_some() {
                    // Its shipped items' clean worktrees go with it.
                    return self.close_act(CloseAct::Close).await;
                }
                match self.end_session(id).await {
                    Ok(Some(said)) => self.status = said,
                    Ok(None) => {}
                    Err(e) => self.status = format!("close failed: {e:#}"),
                }
                self.refresh().await;
            }
            HomeKey::NextWaiting => {
                // The next waiting row after the cursor, round to the first.
                let rows = self.inbox_rows();
                if rows.is_empty() {
                    return self.say("nothing waits on you".into());
                }
                let next = (self.selected + 1..rows.len())
                    .chain(0..=self.selected.min(rows.len().saturating_sub(1)))
                    .find(|&i| waits(&rows[i]));
                match next {
                    Some(i) => {
                        self.selected = i;
                        self.update_preview().await;
                    }
                    None => self.say("nothing waits on you".into()),
                }
            }
            HomeKey::Answer(n) => match self.selection() {
                (Some(id), Some(q)) if answerable(q) => {
                    let name = q.name.clone();
                    match self.client.input(id, vec![b'0' + n]) {
                        Ok(()) => self.status = format!("answered {name} with {n}"),
                        Err(e) => self.status = format!("couldn't answer: {e:#}"),
                    }
                }
                _ => self.say("1-9 answer a session that asks".into()),
            },
            HomeKey::Help => self.open_keys(),
            HomeKey::Back => self.home_detail = false,
            HomeKey::NewShell => self.new_shell(None).await,
            HomeKey::Compose => self.compose_focus("").await,
            HomeKey::ComposeItem => self.compose_focus("#").await,
            HomeKey::Direct(action) => self.on_direct(action).await,
            HomeKey::Keys => self.keys_page = Some(KeysPage::default()),
            HomeKey::AddDevice => self.add_device().await,
            HomeKey::Backlog => match self.toast_proposal() {
                Some(id) => self.open_backlog_at(id).await,
                None => self.open_backlog().await,
            },
            HomeKey::Toast => {
                if let Some(id) = self.toast_proposal() {
                    self.open_backlog_at(id).await;
                }
            }
            HomeKey::Digest => self.open_digest().await,
            HomeKey::Follow => match selected {
                Some(id) => self.toggle_watch(id).await,
                None => self.say("f watches the selected session".into()),
            },
            HomeKey::Watch => self.open_watch().await,
            HomeKey::MoveUp => self.move_row(false).await,
            HomeKey::MoveDown => self.move_row(true).await,
            // On the composer, `s` starts the top ready item (spec: n · s).
            HomeKey::Supervisor if self.row() == Some(InboxRow::Compose) => {
                self.start_ready().await
            }
            HomeKey::Supervisor => self.open_supervisor().await,
            HomeKey::Orchestrator => {
                self.open_orchestrator().await;
            }
            HomeKey::Reports => self.reports_page = Some(reports::Page::list()),
            HomeKey::Jobs => self.go_section(Section::Jobs).await,
            // `h`, as it was: History, which now holds the past sessions too.
            HomeKey::Past => self.open_digest().await,
            HomeKey::Docs => self.open_docs().await,
            HomeKey::Wiki => self.open_wiki(selected).await,
            HomeKey::Adopt => self.adopt(selected).await,
        }
    }

    /// The selected queue row's flag and the step the supervisor offers on it.
    fn offered(&self) -> Option<(SessionId, u64, valkyrie_proto::Step)> {
        let q = self.queue.get(self.queue_index()?)?;
        let flag = q.flag.as_ref()?;
        Some((q.session, flag.seq, flag.step.clone()?))
    }

    /// The conflict between agents the selected flagged session waits on.
    fn offered_conflict(&self) -> Option<&valkyrie_proto::Conflict> {
        let q = self.queue.get(self.queue_index()?)?;
        q.flag.as_ref()?.conflict.as_ref()
    }

    /// `a` takes the step offered on the selected flagged session, `o` the other
    /// one, `d` leaves the flag for later.
    async fn take_step(&mut self, key: HomeKey) {
        use valkyrie_proto::StepAction;
        let Some((session, seq, step)) = self.offered() else {
            return;
        };
        let action = match key {
            HomeKey::Accept => step.action,
            HomeKey::Reject => StepAction::Leave,
            _ => match step.alt {
                Some(alt) => alt,
                None => return,
            },
        };
        self.status = match self.client.take_step(session, seq, action).await {
            Ok(said) => said,
            Err(e) => format!("{} failed: {e:#}", action.as_str()),
        };
        self.refresh().await;
    }

    /// Whether `A` can adopt the selected session into the backlog: a live session
    /// of a hooked agent (`valkyrie_proto::agent::HOOKED`) not on an item already.
    fn adoptable(&self) -> Option<SessionId> {
        let id = self.selection().0?;
        let session = self.sessions.iter().find(|s| s.id == id)?;
        let agent = valkyrie_proto::agent::HOOKED.contains(&session.status.agent.as_str());
        let on_item = self.items.iter().any(|i| {
            i.boot == self.boot()
                && i.sessions.contains(&id)
                && matches!(
                    i.status,
                    valkyrie_proto::ItemStatus::Open | valkyrie_proto::ItemStatus::Proposed
                )
        });
        (session.exited.is_none() && agent && !on_item).then_some(id)
    }

    /// `A` at home: writes the selected agent session down as a backlog item, its
    /// card following that session (`valk todo adopt`).
    async fn adopt(&mut self, selected: Option<SessionId>) {
        if selected.is_none() {
            return;
        }
        let Some(id) = self.adoptable() else {
            self.status = format!(
                "only a live {} session not on an item yet",
                valkyrie_proto::agent::hooked_list()
            );
            return;
        };
        self.status = match self
            .client
            .adopt_session(id, None, valkyrie_proto::ItemKind::Feature)
            .await
        {
            Ok(item) => format!("adopted as #{} {}", item.number, item.title),
            Err(e) => format!("adopt failed: {e:#}"),
        };
    }

    /// The daemon's boot, to tell this daemon's sessions from a restarted one's.
    fn boot(&self) -> u64 {
        self.daemon.as_ref().map_or(0, |d| d.boot)
    }

    /// The open page's rows: the items of the repository and kind it shows.
    fn backlog_rows(&self) -> Vec<(backlog::Lane, Item)> {
        let page = self.backlog.as_ref();
        let items: Vec<Item> = self
            .items
            .iter()
            .filter(|i| page.is_none_or(|p| p.holds(i)))
            .cloned()
            .collect();
        if let Some(p) = page.filter(|p| p.filter == backlog::Filter::Flow) {
            return p.flow_rows(&self.items, &self.sessions, self.boot());
        }
        if let Some(p) = page.filter(|p| p.filter == backlog::Filter::Features) {
            return p.feature_rows(&self.items, &self.sessions, self.boot());
        }
        let mut rows = backlog::rows_of(&items, &self.items, &self.sessions, self.boot(), |i| {
            page.is_some_and(|p| p.names(i))
        });
        if let Some(p) = page {
            rows.retain(|(lane, item)| p.filter.shows(*lane, item));
        }
        rows
    }

    async fn open_digest(&mut self) {
        // Just loaded: the next live reload is a full `PAGE_RELOAD` away.
        self.page_loaded = Instant::now();
        self.digest = Some(digest::Page::default());
        self.load_digest().await;
    }

    /// Asks the daemon for the digest the page's window and grouping want.
    async fn load_digest(&mut self) {
        self.fetch_digest(false).await;
    }

    /// The digest for the page's window: `live` is a reload that keeps the
    /// rows on screen until the answer comes (`reload_page`).
    async fn fetch_digest(&mut self, live: bool) {
        let Some(page) = &mut self.digest else {
            return;
        };
        if !live {
            page.loading();
        }
        let tz = jiff::tz::TimeZone::system();
        let since = page.win.since(now_ms(), &tz);
        // The sessions, what the supervisor did, and what ended (for `R`).
        let text = |e: anyhow::Error| format!("{e:#}");
        let digest = self
            .client
            .digest(since, valkyrie_proto::DigestGroup::Day)
            .await
            .map_err(text);
        let steps = self
            .client
            .supervisor_log()
            .await
            .map(|(log, _)| log)
            .map_err(text);
        let past = self.client.history().await.map_err(text);
        if let Some(page) = &mut self.digest {
            if live {
                page.refreshed(digest, steps, past, &tz);
            } else {
                page.loaded(digest, steps, past, &tz);
            }
        }
    }

    /// Keys while the away digest is open.
    async fn digest_keys(&mut self, bytes: &[u8]) {
        let Some(page) = &mut self.digest else {
            return;
        };
        for act in page.keys(bytes, &jiff::tz::TimeZone::system()) {
            match act {
                digest::Do::Close => self.digest = None,
                digest::Do::Load => self.load_digest().await,
                digest::Do::Open(id) => {
                    self.park();
                    self.attach(id).await;
                    self.unpark_unless_attached();
                    return;
                }
                digest::Do::Copy(text) => match mouse::copy_to_clipboard(&text) {
                    Ok(()) => self.say("copied the summary as markdown".into()),
                    Err(e) => self.say(format!("couldn't copy: {e}")),
                },
                digest::Do::Say(text) => self.say(text),
                digest::Do::Url(url) => self.open_url(&url),
                // A plan doc or an item a move is about (backlog #358): its page
                // in place of History, as a section key would.
                digest::Do::Doc(id) => {
                    self.digest = None;
                    self.open_docs().await;
                    self.docs_on = DocsOn::Home;
                    Box::pin(self.docs_do(docs::Do::Open(id.to_string()))).await;
                    return;
                }
                digest::Do::Item(id) => {
                    self.digest = None;
                    self.open_backlog_at(id).await;
                    return;
                }
                digest::Do::Resume(key) => {
                    let size = self.session_size().unwrap_or(Size { cols: 80, rows: 24 });
                    match self.client.resume(&key, size).await {
                        Ok(info) => {
                            self.park();
                            self.refresh().await;
                            self.attach(info.id).await;
                            self.unpark_unless_attached();
                            return;
                        }
                        Err(e) => {
                            if let Some(page) = &mut self.digest {
                                page.resuming = false;
                            }
                            self.say(format!("resume failed: {e:#}"));
                        }
                    }
                }
            }
        }
    }

    /// What the supervisor waits on you for, from what the app holds.
    fn waiting(&self) -> Vec<supervisor::Wait> {
        supervisor::waiting(&self.queue, &self.launches, &self.proposals)
    }

    /// Attaches the orchestrator, starting it if none runs; whether it did.
    async fn open_orchestrator(&mut self) -> bool {
        let size = self.session_size().unwrap_or(Size { cols: 80, rows: 24 });
        // Another machine's daemon starts it in its own default.
        let (cwd, env) = match remote() {
            Some(_) => (std::path::PathBuf::new(), Vec::new()),
            None => (
                std::env::current_dir().unwrap_or_default(),
                valkyrie_proto::login_env(),
            ),
        };
        match self.client.supervisor_session(cwd, size, env).await {
            Ok(info) => {
                self.supervisor = None;
                self.refresh().await;
                self.attach(info.id).await;
                true
            }
            Err(e) => {
                self.say(format!("orchestrator: {e:#}"));
                false
            }
        }
    }

    async fn open_supervisor(&mut self) {
        // Just loaded: the next live reload is a full `PAGE_RELOAD` away.
        self.page_loaded = Instant::now();
        self.supervisor = Some(supervisor::Page::default());
        self.refresh_numbers();
        self.load_supervisor().await;
        self.read_prs_now();
    }

    async fn load_supervisor(&mut self) {
        let got = self
            .client
            .supervisor_log()
            .await
            .map_err(|e| e.to_string());
        let watch = self
            .client
            .supervisor_watch(false)
            .await
            .map_err(|e| e.to_string());
        if let Some(page) = &mut self.supervisor {
            page.loaded(got);
            page.watched(watch);
        }
    }

    /// Opens report `id` from the Inbox, and marks it read: it leaves the
    /// Inbox for `u`'s list (backlog #450).
    async fn open_report(&mut self, id: u64) {
        self.reports_page = Some(reports::Page::reading(id));
        self.read_report(id).await;
        self.read_report_run().await;
    }

    /// Reply on a report (backlog #526): Chat, asking the first message of a
    /// new chat that opens with the report quoted.
    async fn reply_to_report(&mut self, id: u64) {
        let Some(r) = self.reports.iter().find(|r| r.id == id).cloned() else {
            return;
        };
        self.reports_page = None;
        if self.chats_page.is_none() {
            self.open_chats().await;
        }
        let seed = chats::reply_seed(&r, &jiff::tz::TimeZone::system());
        if let Some(page) = &mut self.chats_page {
            page.reply(r.job, seed);
        }
    }

    async fn read_report(&mut self, id: u64) {
        if let Some(r) = self.reports.iter_mut().find(|r| r.id == id) {
            // At once; the daemon's push says the same.
            r.read = true;
        }
        if let Err(e) = self.client.mark_report_read(id).await {
            self.say(format!("couldn't mark it read: {e:#}"));
        }
    }

    /// Reads the run the open report is of, for its length, trigger and tokens:
    /// the job's last one when it's that, else from its history. A run started
    /// by hand has none, and a daemon that doesn't answer leaves them out.
    async fn read_report_run(&mut self) {
        let Some(id) = self.reports_page.as_ref().and_then(|p| p.wants_run()) else {
            return;
        };
        let jobs = self.jobs.as_deref();
        let r = self.reports.iter().find(|r| r.id == id);
        let Some(name) = r.and_then(|r| reports::report_job(r, jobs)) else {
            return;
        };
        let is_it = |r: &valkyrie_proto::JobRunRecord| r.report == Some(id) && r.ended_ms.is_some();
        let last = jobs
            .unwrap_or_default()
            .iter()
            .find(|v| v.job.name == name)
            .and_then(|v| v.last.clone())
            .filter(is_it);
        let run = match last {
            Some(run) => Some(run),
            None => {
                let action = valkyrie_proto::JobAction::History { name: Some(name) };
                match tokio::time::timeout(PREVIEW_WAIT, self.client.jobs(action)).await {
                    Ok(Ok(valkyrie_proto::Reply::JobRuns { runs })) => runs.into_iter().find(is_it),
                    _ => None,
                }
            }
        };
        if let Some(page) = &mut self.reports_page {
            page.run_read(id, run);
        }
    }

    /// Keys while the reports page is open.
    async fn reports_keys(&mut self, bytes: &[u8]) {
        let live: std::collections::HashMap<u64, SessionId> = self
            .reports
            .iter()
            .filter_map(|r| self.report_session(r).map(|s| (r.id, s)))
            .collect();
        let jobs = self.jobs.as_deref();
        let Some(page) = &mut self.reports_page else {
            return;
        };
        let acts = page.keys(
            bytes,
            &self.reports,
            |r| live.get(&r.id).copied(),
            |r| reports::report_job(r, jobs),
        );
        for act in acts {
            match act {
                reports::Do::Close => {
                    self.reports_page = None;
                    // What was read is gone from the Inbox: keep the cursor in it.
                    self.clamp_selection();
                }
                reports::Do::Read(id) => self.read_report(id).await,
                reports::Do::Say(text) => self.say(text),
                reports::Do::Attach(id) => {
                    self.reports_page = None;
                    self.attach(id).await;
                    return;
                }
                reports::Do::Reply(id) => {
                    self.reply_to_report(id).await;
                    return;
                }
                // Jobs, on the report's job (backlog #528).
                reports::Do::OpenJob(name) => {
                    self.reports_page = None;
                    self.go_section(Section::Jobs).await;
                    let jobs = self.jobs.clone().unwrap_or_default();
                    if let Some(page) = &mut self.jobs_page {
                        page.open_on(&name, &jobs);
                        self.jobs_do(jobs::Do::Runs(name)).await;
                    }
                    return;
                }
                // As the job page's `r` does: running a job is the user's (#479).
                reports::Do::RunJob(name) => {
                    self.jobs_do(jobs::Do::Run { name, retry: false }).await;
                }
            }
        }
        self.read_report_run().await;
    }

    /// A job run's session, while it's there: the same id, started when the run did.
    fn job_run_session(&self, r: &valkyrie_proto::JobRunRecord) -> Option<SessionId> {
        let (id, created) = r.session?;
        self.sessions
            .iter()
            .find(|s| s.id == id && s.created_unix == created)
            .map(|s| s.id)
    }

    /// Opens Chat: its settings and the past chats, read from the daemon.
    async fn open_chats(&mut self) {
        self.chats_page = Some(chats::Page::default());
        self.load_chats().await;
    }

    async fn load_chats(&mut self) {
        let settings = self.client.chat_settings(None).await;
        let past = self.client.history().await;
        // Not under `--remote`: that machine's chat host is its own user's
        // choice for there, and you're already on the one you picked. An
        // older daemon knows none.
        let (hosts, chat_host) = match remote() {
            None => self.client.chat_host(None).await.unwrap_or_default(),
            Some(_) => Default::default(),
        };
        let live = self.live_chats();
        let Some(page) = &mut self.chats_page else {
            return;
        };
        page.live_at = live;
        page.set_hosts(&hosts, chat_host);
        match settings {
            Ok(s) => page.settings = Some(s),
            Err(e) => self.status = format!("couldn't read the chat settings: {e:#}"),
        }
        match past {
            Ok(p) => page.past = Some(p),
            Err(e) => {
                page.past = Some(Vec::new());
                self.status = format!("couldn't read the past chats: {e:#}");
            }
        }
    }

    fn live_chats(&self) -> Vec<(SessionId, u64)> {
        self.sessions
            .iter()
            .filter(|s| s.kind.is_chat() && s.exited.is_none())
            .map(|s| (s.id, s.created_unix))
            .collect()
    }

    /// Before a draw: a chat started or ended, so the past ones again.
    async fn chats_follow(&mut self) {
        let live = self.live_chats();
        if self.chats_page.as_ref().is_some_and(|p| p.live_at != live) {
            self.load_chats().await;
        }
    }

    /// Keys while Chat is open (backlog #452).
    async fn chats_keys(&mut self, bytes: &[u8]) {
        let size = self.session_size().unwrap_or(Size { cols: 80, rows: 24 });
        let Some(page) = &mut self.chats_page else {
            return;
        };
        // Move to a project owns the keys while it's open (backlog #497).
        if let Some(d) = &mut page.moving {
            for act in d.keys(bytes, &self.items, &self.repo_list.profiles, size) {
                self.move_do(act).await;
            }
            return;
        }
        let tz = jiff::tz::TimeZone::system();
        for act in page.keys(bytes, &self.sessions, &self.reports, &tz) {
            if !self.chats_do(act).await {
                return;
            }
        }
    }

    /// Does what the Chat page asked. False when it left the page.
    async fn chats_do(&mut self, act: chats::Do) -> bool {
        match act {
            chats::Do::Close => {
                self.chats_page = None;
                return false;
            }
            chats::Do::Say(text) => self.say(text),
            chats::Do::Attach(id) => {
                self.park();
                self.attach(id).await;
                self.unpark_unless_attached();
                return false;
            }
            chats::Do::Resume(key) => {
                let size = self.session_size().unwrap_or(Size { cols: 80, rows: 24 });
                let got = self.client.resume(&key, size).await;
                return self.chat_started(got, "couldn't resume that chat").await;
            }
            chats::Do::Start { text, model } => {
                let size = self.session_size().unwrap_or(Size { cols: 80, rows: 24 });
                let got = self.client.start_chat(text, model, size).await;
                return self.chat_started(got, "couldn't start a chat").await;
            }
            chats::Do::Search(query) => {
                match self
                    .client
                    .search(query.clone(), None, None, Some(300))
                    .await
                {
                    Ok(found) => {
                        if let Some(page) = &mut self.chats_page {
                            page.hits_read(&query, found.hits);
                        }
                    }
                    Err(e) => self.say(format!("search failed: {e:#}")),
                }
            }
            chats::Do::OpenMove { chat, name } => self.open_chat_move(chat, name).await,
            // Over Chat: Esc comes back to it (backlog #526).
            chats::Do::OpenReport(id) => self.open_report(id).await,
            chats::Do::OnHost(name) => {
                self.park();
                let title = format!("chat on {name}");
                self.open_remote(name, title, &["--chat"]).await;
                self.unpark_unless_attached();
                return false;
            }
            chats::Do::Save(settings, host) => match self.save_chats(settings, host).await {
                Ok(s) => {
                    if let Some(page) = &mut self.chats_page {
                        page.saved(s);
                    }
                    self.say("saved the chat settings; new chats use them".into());
                }
                Err(e) => {
                    if let Some(page) = &mut self.chats_page {
                        page.refused(format!("{e:#}"));
                    }
                }
            },
        }
        true
    }

    /// Saves the chat settings, and the chat host when it changed (#530).
    async fn save_chats(
        &mut self,
        settings: valkyrie_proto::ChatSettings,
        host: Option<String>,
    ) -> Result<valkyrie_proto::ChatSettings> {
        let saved = self.client.chat_settings(Some(settings)).await?;
        if host.is_some() {
            let (hosts, chat_host) = self.client.chat_host(host).await?;
            if let Some(page) = &mut self.chats_page {
                page.set_hosts(&hosts, chat_host);
            }
        }
        Ok(saved)
    }

    /// Opens Move to a project on chat `chat` (backlog #497), and has the
    /// chat's own agent write the summary, off the key loop.
    async fn open_chat_move(&mut self, chat: SessionId, name: String) {
        self.load_repos().await;
        let (repos, _) = self.compose_defaults();
        let mut dialog = move_chat::Dialog::new(chat, name, repos);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let client = self.client.clone();
        tokio::spawn(async move {
            let got = client.draft_move(chat).await.map_err(|e| format!("{e:#}"));
            let _ = tx.send(got);
        });
        dialog.draft = Some(rx);
        if let Some(page) = &mut self.chats_page {
            page.moving = Some(dialog);
        }
    }

    /// The Move dialog, open on Chat or parked with it while your editor runs.
    fn move_dialog(&mut self) -> Option<&mut move_chat::Dialog> {
        match (&mut self.chats_page, &mut self.parked) {
            (Some(page), _) => page.moving.as_mut(),
            (None, Some(Parked::Chats(page))) => page.moving.as_mut(),
            _ => None,
        }
    }

    /// Each second: the summary, once the chat's agent wrote it.
    fn move_tick(&mut self) {
        if let Some(d) = self.move_dialog() {
            d.poll();
        }
    }

    /// Does what the Move dialog asked (backlog #497).
    async fn move_do(&mut self, act: move_chat::Do) {
        match act {
            move_chat::Do::Cancel => {
                if let Some(page) = &mut self.chats_page {
                    page.moving = None;
                }
            }
            move_chat::Do::Say(text) => self.say(text),
            move_chat::Do::Edit(summary) => {
                let Some(chat) = self.move_dialog().map(|d| d.chat) else {
                    return;
                };
                self.park();
                self.start_edit(Edited::MoveSummary { chat }, summary, "move summary".into())
                    .await;
                self.unpark_unless_attached();
            }
            move_chat::Do::Start(chat, to) => {
                let repo = to.cwd.clone();
                match self.client.move_chat(chat, to).await {
                    Ok(info) => {
                        if let Some(page) = &mut self.chats_page {
                            page.moving = None;
                        }
                        self.refresh().await;
                        let place = repo.file_name().map_or_else(
                            || repo.display().to_string(),
                            |n| n.to_string_lossy().into_owned(),
                        );
                        self.say(format!(
                            "moved to {place}: session {} starts on the summary; the chat keeps running",
                            info.id
                        ));
                    }
                    Err(e) => {
                        if let Some(d) = self.move_dialog() {
                            d.refused(format!("{e:#}"));
                        }
                    }
                }
            }
        }
    }

    /// A chat started or resumed: attach to it, Chat waiting for the detach.
    async fn chat_started(&mut self, got: Result<SessionInfo>, failed: &str) -> bool {
        match got {
            Ok(info) => {
                if let Some(page) = &mut self.chats_page {
                    page.ask_done();
                }
                self.park();
                self.refresh().await;
                self.attach(info.id).await;
                self.unpark_unless_attached();
                false
            }
            Err(e) => {
                if let Some(page) = &mut self.chats_page {
                    page.not_started();
                }
                self.say(format!("{failed}: {e:#}"));
                true
            }
        }
    }

    /// What a burst of pushes leaves to read: `ended` is a session of the open tab that
    /// exited in it, `changed` is whether `on_push` said so of any of them.
    async fn after_pushes(&mut self, ended: Option<SessionId>, changed: bool) {
        self.mini_reap().await;
        self.jobs_follow().await;
        if let Some(id) = ended {
            self.on_ended(id).await;
        } else if changed {
            self.refresh().await;
        }
        // The selected item may have changed with no key pressed (backlog #814).
        if changed {
            self.follow_tile();
            self.backlog_facts().await;
        }
    }

    /// After a push: the open job's runs again, if its last run moved.
    async fn jobs_follow(&mut self) {
        let (Some(page), Some(jobs)) = (&mut self.jobs_page, &self.jobs) else {
            return;
        };
        if let Some(act) = page.jobs_moved(jobs) {
            self.jobs_do(act).await;
        }
    }

    /// Keys while Jobs is open (backlog #477).
    async fn jobs_keys(&mut self, bytes: &[u8]) {
        let jobs = self.jobs.clone().unwrap_or_default();
        let live: Vec<(SessionId, u64)> = self
            .sessions
            .iter()
            .map(|s| (s.id, s.created_unix))
            .collect();
        let Some(page) = &mut self.jobs_page else {
            return;
        };
        let session = |r: &valkyrie_proto::JobRunRecord| {
            r.session.filter(|run| live.contains(run)).map(|(id, _)| id)
        };
        for act in page.keys(bytes, &jobs, session) {
            if !self.jobs_do(act).await {
                return;
            }
        }
    }

    /// Does what the Jobs page asked. False when it left the page.
    async fn jobs_do(&mut self, act: jobs::Do) -> bool {
        use valkyrie_proto::{JobAction, Reply};
        match act {
            jobs::Do::Close => {
                self.jobs_page = None;
                return false;
            }
            jobs::Do::Say(text) => self.say(text),
            jobs::Do::OpenHost(name) => {
                self.jobs_page = None;
                self.open_host(name).await;
                return false;
            }
            jobs::Do::Runs(name) => {
                match self
                    .client
                    .jobs(JobAction::History {
                        name: Some(name.clone()),
                    })
                    .await
                {
                    Ok(Reply::JobRuns { runs }) => {
                        if let Some(page) = &mut self.jobs_page {
                            page.runs_read(&name, runs);
                        }
                    }
                    Ok(_) => {}
                    Err(e) => self.say(format!("couldn't read {name}'s runs: {e:#}")),
                }
            }
            // Over the job, which Esc on the report comes back to.
            jobs::Do::Report(id) => {
                self.open_report(id).await;
                return false;
            }
            jobs::Do::Attach(id) => {
                self.jobs_page = None;
                self.attach(id).await;
                return false;
            }
            jobs::Do::Run { name, retry } => {
                match self
                    .client
                    .jobs(JobAction::Run {
                        name: name.clone(),
                        retry,
                    })
                    .await
                {
                    Ok(_) => self.say(format!(
                        "{name} started{}",
                        if retry { " again" } else { "" }
                    )),
                    Err(e) => self.say(format!("{e:#}")),
                }
            }
            jobs::Do::Pause { name, paused } => {
                match self
                    .client
                    .jobs(JobAction::Pause {
                        name: name.clone(),
                        paused,
                    })
                    .await
                {
                    Ok(reply) => {
                        self.take_jobs(reply);
                        self.say(format!(
                            "{name} {}",
                            if paused { "paused" } else { "resumed" }
                        ));
                    }
                    Err(e) => self.say(format!("{e:#}")),
                }
            }
            jobs::Do::Remove(name) => {
                match self
                    .client
                    .jobs(JobAction::Remove { name: name.clone() })
                    .await
                {
                    Ok(reply) => {
                        self.take_jobs(reply);
                        self.say(format!("{name} removed; its runs and reports stay"));
                    }
                    Err(e) => self.say(format!("{e:#}")),
                }
            }
            jobs::Do::Answer { id, job } => {
                let name = job.name.clone();
                if self.answer_job(id, true, Some(job)).await {
                    let jobs = self.jobs.clone().unwrap_or_default();
                    let next = self.jobs_page.as_mut().and_then(|p| p.saved(&name, &jobs));
                    if let Some(next) = next {
                        Box::pin(self.jobs_do(next)).await;
                    }
                }
            }
            jobs::Do::Put { job, replace } => {
                let name = job.name.clone();
                match self.client.jobs(JobAction::Put { job, replace }).await {
                    Ok(reply) => {
                        self.take_jobs(reply);
                        let jobs = self.jobs.clone().unwrap_or_default();
                        let next = self.jobs_page.as_mut().and_then(|p| p.saved(&name, &jobs));
                        self.say(format!("{name} saved"));
                        if let Some(next) = next {
                            Box::pin(self.jobs_do(next)).await;
                        }
                    }
                    Err(e) => {
                        if let Some(page) = &mut self.jobs_page {
                            page.refused(format!("{e:#}"));
                        }
                    }
                }
            }
        }
        true
    }

    /// The job proposals as they stand, the cursor kept on what it was on.
    fn set_job_proposals(&mut self, proposals: Vec<valkyrie_proto::JobProposal>) {
        if proposals == self.job_proposals {
            return;
        }
        let anchor = self.anchor();
        self.job_proposals = proposals;
        self.restore(anchor);
    }

    /// Approves or rejects a proposed job (backlog #522), as `job` when the
    /// dialog changed it. True when the daemon took it.
    async fn answer_job(
        &mut self,
        id: u64,
        approve: bool,
        job: Option<Box<valkyrie_proto::Job>>,
    ) -> bool {
        use valkyrie_proto::JobAction;
        let name = job
            .as_ref()
            .map(|j| j.name.clone())
            .or_else(|| {
                self.job_proposals
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| p.job.name.clone())
            })
            .unwrap_or_default();
        match self
            .client
            .jobs(JobAction::Answer { id, approve, job })
            .await
        {
            Ok(reply) => {
                self.take_jobs(reply);
                self.say(if approve {
                    format!("{name} approved: it's scheduled")
                } else {
                    format!("{name} rejected")
                });
                true
            }
            Err(e) => {
                let why = format!("{e:#}");
                match &mut self.jobs_page {
                    Some(page) if approve => page.refused(why),
                    _ => self.say(why),
                }
                false
            }
        }
    }

    /// A `Jobs` reply is the list as it stands: shown at once, as the push will.
    fn take_jobs(&mut self, reply: valkyrie_proto::Reply) {
        if let valkyrie_proto::Reply::Jobs { jobs, proposals } = reply {
            self.jobs = Some(jobs);
            self.set_job_proposals(proposals);
        }
    }

    /// Keys while the supervisor page is open.
    async fn supervisor_keys(&mut self, bytes: &[u8]) {
        let waits = self.waiting();
        let Some(page) = &mut self.supervisor else {
            return;
        };
        for act in page.keys(bytes, &waits) {
            match act {
                supervisor::Do::Close => self.supervisor = None,
                supervisor::Do::Say(text) => self.say(text),
                supervisor::Do::OpenSession => {
                    if self.open_orchestrator().await {
                        return;
                    }
                }
                supervisor::Do::TakeStep {
                    session,
                    seq,
                    action,
                } => {
                    let said = match self.client.take_step(session, seq, action).await {
                        Ok(said) => said,
                        Err(e) => format!("{} failed: {e:#}", action.as_str()),
                    };
                    self.say(said);
                    self.refresh().await;
                    self.load_supervisor().await;
                }
                supervisor::Do::AnswerLaunch {
                    project,
                    id,
                    launch,
                } => {
                    let said = match self.client.answer_launch(project, id, launch).await {
                        Ok(Some(s)) => format!("started session #{}", s.id),
                        Ok(None) => "left it: the next ready item is offered instead".into(),
                        Err(e) => format!("{e:#}"),
                    };
                    self.say(said);
                    self.refresh().await;
                    self.load_supervisor().await;
                }
                supervisor::Do::Review {
                    project,
                    id,
                    seen,
                    accept,
                } => {
                    let action = if accept {
                        ReviewAction::Accept
                    } else {
                        ReviewAction::Reject
                    };
                    let said = match self.client.review(project, id, action, Some(seen)).await {
                        Ok(d) => format!(
                            "{} policy #{id} {}",
                            if accept { "accepted" } else { "rejected" },
                            d.title
                        ),
                        Err(e) => format!("review failed: {e:#}"),
                    };
                    self.say(said);
                    self.refresh().await;
                }
            }
        }
    }

    /// Opens the wiki of the selected session's repository, else the one the TUI
    /// started in.
    /// The repository a wiki opens for: the selected session's, else the one
    /// the TUI runs in, if either is one.
    fn wiki_repo_for(&self, selected: Option<SessionId>) -> Option<PathBuf> {
        selected
            .and_then(|id| self.sessions.iter().find(|s| s.id == id))
            .map(|s| s.cwd.clone())
            .or_else(|| std::env::current_dir().ok())
            .filter(|d| remote().is_some() || in_repository(d))
    }

    /// The repository `]` would open Memory's Wiki tab for.
    fn wiki_repo(&self) -> Option<PathBuf> {
        self.wiki_repo_for(self.selection().0)
    }

    async fn open_wiki(&mut self, selected: Option<SessionId>) {
        // Just loaded: the next live reload is a full `PAGE_RELOAD` away.
        self.page_loaded = Instant::now();
        let Some(cwd) = self.wiki_repo_for(selected) else {
            self.say("the wiki is a repository's: select a session in one".into());
            return;
        };
        self.wiki = Some(wiki::Page::new(cwd));
        self.load_wiki().await;
    }

    async fn load_wiki(&mut self) {
        let Some(repo) = self.wiki.as_ref().map(|p| p.repo.clone()) else {
            return;
        };
        let got = self.client.wiki(repo).await.map_err(|e| format!("{e:#}"));
        if let Some(page) = &mut self.wiki {
            if let Ok(l) = &got {
                page.repo = l.root.clone();
            }
            page.loaded(got);
        }
    }

    /// Starts the agent that teaches Valkyrie (backlog #226), or opens the one
    /// already teaching.
    async fn start_tutor(&mut self) {
        let size = self.session_size().unwrap_or(Size { cols: 80, rows: 24 });
        match self.client.tutor("claude".into(), size, spawn_env()).await {
            Ok(info) => {
                self.refresh().await;
                self.attach_from_dialog(info.id).await;
            }
            Err(e) => self.say(format!("couldn't start the tutor: {e:#}")),
        }
    }

    /// Keys while the wiki is open: an exploration opens the session it started.
    async fn wiki_keys(&mut self, bytes: &[u8]) {
        let Some(page) = &mut self.wiki else {
            return;
        };
        for act in page.keys(bytes) {
            match act {
                wiki::Do::Close => self.wiki = None,
                wiki::Do::Read(slug) => {
                    let Some(repo) = self.wiki.as_ref().map(|p| p.repo.clone()) else {
                        return;
                    };
                    match self.client.wiki_page(repo, slug).await {
                        Ok(full) => {
                            if let Some(page) = &mut self.wiki {
                                page.read(full);
                            }
                        }
                        Err(e) => self.say(format!("couldn't read it: {e:#}")),
                    }
                }
                wiki::Do::Explore { stale } => {
                    let Some(repo) = self.wiki.as_ref().map(|p| p.repo.clone()) else {
                        return;
                    };
                    let size = self.session_size().unwrap_or(Size { cols: 80, rows: 24 });
                    match self
                        .client
                        .wiki_explore(repo, stale, "claude".into(), size, spawn_env())
                        .await
                    {
                        Ok(info) => {
                            self.park();
                            self.refresh().await;
                            self.attach(info.id).await;
                            self.unpark_unless_attached();
                            return;
                        }
                        Err(e) => {
                            if let Some(page) = &mut self.wiki {
                                page.starting = false;
                            }
                            self.say(format!("couldn't start the wiki agent: {e:#}"));
                        }
                    }
                }
                wiki::Do::Say(text) => self.say(text),
            }
        }
    }

    /// Whether the Docs page is on screen: it's open, and you're home, not in a
    /// session (your editor on a doc, say).
    fn docs_shown(&self) -> bool {
        self.docs.is_some() && self.view.is_none()
    }

    /// Whether the docs beside a session are on screen: open on a pane of the
    /// attached tab, whichever pane has focus.
    fn beside_shown(&self) -> bool {
        self.beside
            .as_ref()
            .is_some_and(|b| self.pane_ids().contains(&b.session))
    }

    /// The docs page a `docs::Do` answers (`docs_on`).
    fn docs_page(&mut self) -> Option<&mut docs::Page> {
        match self.docs_on {
            DocsOn::Home => self.docs.as_mut(),
            DocsOn::Beside => self.beside.as_mut().map(|b| &mut b.page),
        }
    }

    /// Opens the docs the attached session wrote beside it, reading `key` if
    /// given (a click on a mention of it). Open on that session already, it
    /// stays as it is, but for `key`.
    async fn open_beside(&mut self, key: Option<String>) {
        let Some(session) = self.view.as_ref().map(|v| v.id) else {
            return;
        };
        // Open on another pane of the tab, it moves to this one's docs.
        if self.beside.as_ref().is_none_or(|b| b.session != session) {
            let mut page = docs::Page::default();
            page.beside = true;
            page.numbers = self.items.iter().map(|i| (i.id, i.number)).collect();
            self.beside = Some(Beside {
                session,
                page,
                diff: None,
                picture: None,
            });
            self.relayout();
            self.load_beside().await;
        } else if let Some(b) = &mut self.beside
            && b.diff.take().is_some()
        {
            // From its changes back to its docs, asked for again.
            self.load_beside().await;
        }
        // A doc asked for is read, not left behind the picture that's open.
        if let Some(b) = self.beside.as_mut().filter(|_| key.is_some()) {
            b.picture = None;
        }
        let act = key.and_then(|key| self.beside.as_mut()?.page.read(&key));
        if let Some(act) = act {
            self.docs_on = DocsOn::Beside;
            self.docs_do(act).await;
        }
    }

    /// Whether the column beside the session shows its changes.
    fn diff_shown(&self) -> bool {
        self.beside_shown() && self.beside.as_ref().is_some_and(|b| b.diff.is_some())
    }

    /// Opens the attached session's changes beside it, in the column its docs
    /// use: on its docs already, they give way.
    async fn open_diff(&mut self) {
        let Some(session) = self.view.as_ref().map(|v| v.id) else {
            return;
        };
        match &mut self.beside {
            Some(b) if b.session == session => b.diff = Some(diff::Page::default()),
            _ => {
                let mut page = docs::Page::default();
                page.beside = true;
                self.beside = Some(Beside {
                    session,
                    page,
                    diff: Some(diff::Page::default()),
                    picture: None,
                });
                self.relayout();
            }
        }
        self.load_beside().await;
    }

    /// The diff of the session beside, read again. Git runs off the runtime's
    /// threads, through the hardened helper the web app's Review page uses.
    async fn load_diff(&mut self, session: SessionId) {
        let Some(cwd) = self
            .sessions
            .iter()
            .find(|s| s.id == session)
            .map(|s| s.cwd.clone())
        else {
            return;
        };
        let got = tokio::task::spawn_blocking(move || valkyrie_context::review::review(&cwd))
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r.map_err(|e| format!("{e:#}")));
        if let Some(page) = self.beside.as_mut().and_then(|b| b.diff.as_mut())
            && (got.is_ok() || !page.listed())
        {
            page.loaded(got);
        }
    }

    /// The docs the session beside wrote, asked for again, and every doc for
    /// wikilinks to reach, as on the Docs page. Listing them marks nothing
    /// read: the Docs page does that. Showing its changes, those instead.
    async fn load_beside(&mut self) {
        let Some(session) = self.beside.as_ref().map(|b| b.session) else {
            return;
        };
        if self.diff_shown() {
            return self.load_diff(session).await;
        }
        if let Ok((all, _)) = self.client.docs().await
            && let Some(b) = &mut self.beside
        {
            b.page.named(all);
        }
        let mut got = self.client.session_docs(session).await;
        if let Ok(listing) = &mut got {
            let on = self.item_on(session);
            let shown = pictures::rows(&self.client, session, on).await;
            listing.docs.splice(0..0, shown);
        }
        // Its markdown and text files after its docs.
        if let Ok(listing) = &mut got {
            match self.client.session_files(session, Vec::new()).await {
                Ok((files, _)) => listing
                    .docs
                    .extend(files.iter().map(|f| docs::file_doc(f, None))),
                Err(e) => self.say(format!("couldn't list its files: {e}")),
            }
        }
        // A live reload that failed keeps the list it had.
        if let Some(b) = &mut self.beside
            && (got.is_ok() || !b.page.listed())
        {
            b.page.loaded(got.map_err(|e| e.to_string()));
        }
    }

    fn close_beside(&mut self) {
        if self.beside.take().is_some() {
            self.relayout();
        }
    }

    /// Keys while the docs beside a session are open.
    async fn beside_keys(&mut self, bytes: &[u8]) {
        let Some(b) = &mut self.beside else { return };
        if let Some(d) = &mut b.diff {
            if d.keys(bytes) {
                self.close_beside();
            }
            return;
        }
        if let Some(p) = &mut b.picture {
            if !p.keys(bytes) {
                b.picture = None;
            }
            return;
        }
        let acts = b.page.keys(bytes);
        for act in acts {
            self.docs_on = DocsOn::Beside;
            Box::pin(self.docs_do(act)).await;
        }
    }

    async fn open_docs(&mut self) {
        // Just loaded: the next live reload is a full `PAGE_RELOAD` away.
        self.page_loaded = Instant::now();
        self.docs = Some(docs::Page::default());
        self.refresh_numbers();
        self.load_docs().await;
    }

    /// Asks the daemon for the docs list. Opening it marks what agents wrote
    /// until now read, as the web app's list does; this list still shows them
    /// as new.
    async fn load_docs(&mut self) {
        self.fetch_docs(true).await;
    }

    /// The docs list; `seen` marks what agents wrote until now read. A live
    /// reload doesn't: you opened the list, not what arrived since.
    async fn fetch_docs(&mut self, seen: bool) {
        let got = self.client.docs_listing().await.map_err(|e| e.to_string());
        // A live reload that failed keeps the list it had.
        if !seen && got.is_err() {
            return;
        }
        let at = got.as_ref().ok().map(|l| l.at).filter(|_| seen);
        if let Some(page) = &mut self.docs {
            page.loaded(got);
        }
        if let Some(at) = at
            && let Err(e) = self.client.docs_seen(at).await
        {
            self.say(format!("couldn't mark docs read: {e}"));
        }
    }

    /// Keys while the Docs page is open.
    async fn docs_keys(&mut self, bytes: &[u8]) {
        let Some(page) = &mut self.docs else {
            return;
        };
        for act in page.keys(bytes) {
            self.docs_on = DocsOn::Home;
            Box::pin(self.docs_do(act)).await;
        }
    }

    /// Does what the Docs page asked.
    async fn docs_do(&mut self, act: docs::Do) {
        match act {
            docs::Do::Close => match self.docs_on {
                DocsOn::Home => self.docs = None,
                DocsOn::Beside => self.close_beside(),
            },
            docs::Do::Url(url) => self.open_url(&url),
            docs::Do::Show(key) => {
                if let Some(session) = self.beside.as_ref().map(|b| b.session) {
                    self.open_shot(session, &key);
                }
            }
            docs::Do::Open(key) => {
                let got = match (docs::file_path(&key), &self.beside) {
                    // A session's file, read through the daemon's checks.
                    (Some(path), Some(b)) => self
                        .client
                        .read_session_file(b.session, path)
                        .await
                        .map(|(file, text)| docs::file_doc(&file, Some(text)))
                        .map_err(|e| e.to_string()),
                    (Some(_), None) => Err("its session is gone".to_string()),
                    (None, _) => self
                        .client
                        .open_doc(key.clone())
                        .await
                        .map_err(|e| e.to_string()),
                };
                let next = self.docs_page().and_then(|page| page.opened(&key, got));
                if let Some(next) = next {
                    Box::pin(self.docs_do(next)).await;
                }
            }
            docs::Do::Comments(key) => {
                let got = self
                    .client
                    .doc_comments(key.clone())
                    .await
                    .map_err(|e| e.to_string());
                if let Some(page) = self.docs_page() {
                    page.comments(&key, got, false);
                }
            }
            docs::Do::Comment { key, quote, text } => {
                match self.client.comment_doc(key.clone(), quote, text).await {
                    Ok((list, to)) => {
                        if let Some(page) = self.docs_page() {
                            page.comments(&key, Ok(list), true);
                        }
                        // As the web app says it.
                        self.say(match to {
                                Some(to) => format!("{to} hears it at its next prompt."),
                                None => "The session that wrote it isn't running: the comment stays open here.".into(),
                            });
                    }
                    // The comment stays in its box, to send again.
                    Err(e) => {
                        if let Some(page) = self.docs_page() {
                            page.comments(&key, Err(e.to_string()), true);
                        }
                        self.say(format!("couldn't comment: {e}"));
                    }
                }
            }
            docs::Do::Resolve { key, id } => {
                match self.client.resolve_comment(key.clone(), id).await {
                    Ok(list) => {
                        if let Some(page) = self.docs_page() {
                            page.comments(&key, Ok(list), false);
                        }
                    }
                    Err(e) => self.say(format!("couldn't close it: {e}")),
                }
            }
            docs::Do::Edit {
                key,
                base,
                body,
                title,
            } => {
                self.start_edit(Edited::Doc { key, base }, body, title)
                    .await
            }
            docs::Do::Save { key, base, body } => self.save_doc(key, base, body, None).await,
            docs::Do::History(key) => {
                let got = self.client.doc_history(key.clone(), None).await;
                if let Some(page) = self.docs_page() {
                    page.history(&key, got.map(|(v, _)| v).map_err(|e| e.to_string()));
                }
            }
            docs::Do::Peek { key, version } => {
                match self
                    .client
                    .doc_history(key.clone(), Some(version.clone()))
                    .await
                {
                    Ok((_, Some(text))) => {
                        if let Some(page) = self.docs_page() {
                            page.peeked(&key, &version, text);
                        }
                    }
                    Ok((_, None)) => self.say("that version is gone".into()),
                    Err(e) => self.say(format!("couldn't open it: {e}")),
                }
            }
            docs::Do::Restore { key, base, version } => {
                match self.client.restore_doc(key.clone(), base, version).await {
                    Ok((doc, false)) => {
                        if let Some(page) = self.docs_page() {
                            page.changed(&key, doc);
                        }
                        // As the web app says it.
                        self.say("Restored. What it replaced is in its history.".into());
                    }
                    Ok((doc, true)) => {
                        if let Some(page) = self.docs_page() {
                            page.changed(&key, doc);
                        }
                        self.say("It changed since you opened it: this is the new version.".into());
                    }
                    Err(e) => self.say(format!("couldn't restore it: {e}")),
                }
            }
            docs::Do::Delete { key, base, title } => {
                match self.client.delete_doc(key.clone(), base).await {
                    Ok(Ok(token)) => {
                        if let Some(page) = self.docs_page() {
                            page.deleted(&key, token, title.clone());
                        }
                        self.say(format!("Deleted “{title}”: z puts it back."));
                        self.reload_docs_page().await;
                    }
                    Ok(Err(now)) => {
                        if let Some(page) = self.docs_page() {
                            page.changed(&key, now);
                        }
                        self.say("It changed since you opened it. This is the new version: d d to delete it.".into());
                    }
                    Err(e) => self.say(format!("couldn't delete it: {e}")),
                }
            }
            docs::Do::Undelete(token) => match self.client.undelete_doc(token.clone()).await {
                Ok(doc) => {
                    let next = self
                        .docs_page()
                        .and_then(|page| page.undeleted(&token, &doc));
                    self.say(format!("Put back as {}.", doc.path));
                    self.reload_docs_page().await;
                    if let Some(next) = next {
                        Box::pin(self.docs_do(next)).await;
                    }
                }
                Err(e) => {
                    if let Some(page) = self.docs_page() {
                        page.undo_failed(&token);
                    }
                    self.say(format!("couldn't put it back: {e}"));
                }
            },
            docs::Do::Deleted => {
                let got = self.client.deleted_docs().await.map_err(|e| e.to_string());
                if let Some(page) = self.docs_page() {
                    page.trash(got);
                }
            }
            docs::Do::Copy(text) => match mouse::copy_to_clipboard(&text) {
                Ok(()) => self.say("copied the doc as markdown".into()),
                Err(e) => self.say(format!("couldn't copy: {e}")),
            },
            docs::Do::Say(text) => self.say(text),
        }
    }

    /// The list `docs_on` names, loaded again after a delete or a put-back.
    async fn reload_docs_page(&mut self) {
        let on = self.docs_on;
        match on {
            DocsOn::Home => self.load_docs().await,
            DocsOn::Beside => self.load_beside().await,
        }
        self.docs_on = on;
    }

    /// Opens a doc's body (or a proposal's words) in your editor (`$VISUAL`,
    /// else `$EDITOR`, else `vi`), in a session of its own, and attaches to it.
    /// When it ends, what you wrote is saved, or accepted (`finish_edit`).
    async fn start_edit(&mut self, what: Edited, body: String, title: String) {
        if self.editing.is_some() {
            return self.say("something is already open in your editor".into());
        }
        // The file to edit would be on this machine, the editor on the other.
        if let Some(host) = remote() {
            return self.say(format!(
                "editing needs {host}'s own valk: `ssh -t {host} valk`"
            ));
        }
        let path = match edit_file(&body) {
            Ok(path) => path,
            Err(e) => return self.say(format!("couldn't make a file to edit: {e}")),
        };
        let mut command = editor_command();
        command.push(path.display().to_string());
        let size = self.session_size().unwrap_or(Size { cols: 80, rows: 24 });
        let spec = SpawnSpec {
            command,
            cwd: None,
            name: Some(format!("edit {}", fit(&title, 30))),
            size,
            env: spawn_env(),
            worktree: None,
            hidden: false,
            ..Default::default()
        };
        match self.client.spawn(spec).await {
            Ok(info) => {
                self.editing = Some(Editing {
                    session: info.id,
                    what,
                    path,
                    body,
                    seen: false,
                });
                self.refresh().await;
                let listed = self.sessions.iter().any(|s| s.id == info.id);
                if let Some(e) = &mut self.editing {
                    e.seen |= listed;
                }
                self.attach(info.id).await;
            }
            Err(e) => {
                let _ = std::fs::remove_file(&path);
                self.say(format!("couldn't start your editor: {e:#}"));
            }
        }
    }

    /// Once the editor's session has ended: saves what you wrote, if anything.
    /// It has to have been seen running first, so a list that missed it (a failed
    /// refresh) doesn't end it while you're still typing.
    async fn finish_edit(&mut self) {
        let sessions = &self.sessions;
        let Some(e) = &mut self.editing else { return };
        let running = sessions
            .iter()
            .any(|s| s.id == e.session && s.exited.is_none());
        if running {
            e.seen = true;
            return;
        }
        if !e.seen && sessions.iter().all(|s| s.id != e.session) {
            return;
        }
        let Some(e) = self.editing.take() else { return };
        match std::fs::read_to_string(&e.path) {
            Ok(text) if text == e.body => {
                let _ = std::fs::remove_file(&e.path);
                let still = match e.what {
                    Edited::Doc { .. } | Edited::MoveSummary { .. } => "",
                    Edited::Proposal { .. } => ", so it's still up for review",
                    Edited::Intent { draft: Some(_), .. } => ", so the draft still waits",
                    Edited::Intent { draft: None, .. } => "",
                    Edited::Reword { .. } => ", so it reads as it did",
                };
                // An editor that forks into the background ends at once, unchanged.
                self.say(format!("no changes{still} (if your editor runs in the background, make it wait, as `code -w` does)"));
            }
            Ok(text) => match e.what {
                Edited::Doc { key, base } => self.save_doc(key, base, text, Some(e.path)).await,
                what @ Edited::Proposal { .. } => self.accept_edited(what, text, e.path).await,
                what @ Edited::Reword { .. } => self.reword(what, text, e.path).await,
                Edited::Intent {
                    id,
                    number,
                    draft,
                    pieces,
                } => {
                    self.save_intent(id, number, draft, pieces, text, e.path)
                        .await
                }
                Edited::MoveSummary { chat } => {
                    let _ = std::fs::remove_file(&e.path);
                    match self.move_dialog().filter(|d| d.chat == chat) {
                        Some(d) => d.edited(text),
                        None => {
                            self.say("the move was closed; the summary you wrote is gone".into())
                        }
                    }
                }
            },
            Err(err) => self.say(format!(
                "couldn't read what you wrote in {}: {err}",
                e.path.display()
            )),
        }
    }

    /// Saves `body` over the version `base` names. `file` holds it too (your
    /// editor's), and goes only once it's saved: on a conflict or an error the
    /// message says where yours is, so it's never only on screen.
    async fn save_doc(&mut self, key: String, base: String, body: String, file: Option<PathBuf>) {
        let saved = self.client.save_doc(key.clone(), base, body.clone()).await;
        if let (Ok((_, false)), Some(f)) = (&saved, &file) {
            let _ = std::fs::remove_file(f);
        }
        let kept = || match &file {
            Some(f) => Ok(f.clone()),
            None => edit_file(&body),
        };
        match saved {
            Ok((doc, false)) => {
                // Either page may have it open: each takes only its own doc.
                if let Some(b) = &mut self.beside {
                    b.page.saved(&key, doc.clone());
                }
                if let Some(page) = &mut self.docs {
                    page.saved(&key, doc);
                }
                self.say("Saved.".into());
            }
            // The path first: a narrow bar cuts the end off.
            Ok((theirs, true)) => {
                let kept = kept();
                let beside = self
                    .beside
                    .as_mut()
                    .is_some_and(|b| b.page.conflict(&key, body.clone(), theirs.clone()));
                let home = self
                    .docs
                    .as_mut()
                    .is_some_and(|page| page.conflict(&key, body, theirs));
                let shown = beside || home;
                let why = if shown {
                    "it changed since you opened it: t, e or s"
                } else {
                    "it changed since you opened it"
                };
                self.say(match kept {
                    Ok(f) => format!("not saved, yours is in {}: {why}", f.display()),
                    Err(_) => format!("not saved: {why}"),
                });
            }
            Err(err) => match kept() {
                Ok(f) => self.say(format!("not saved, yours is in {}: {err}", f.display())),
                Err(_) => self.say(format!("couldn't save: {err}")),
            },
        }
    }

    /// The wheel scrolls the doc being read; a click on a link in it opens it,
    /// and on a wikilink reads that doc.
    async fn on_docs_mouse(&mut self, m: Mouse) {
        self.docs_on = DocsOn::Home;
        self.docs_mouse(m).await;
    }

    /// The mouse over the docs `docs_on` names.
    async fn docs_mouse(&mut self, m: Mouse) {
        let Some(page) = self.docs_page() else { return };
        match m.kind {
            MouseKind::WheelUp | MouseKind::WheelDown => {
                page.wheel(m.kind == MouseKind::WheelDown, WHEEL_ROWS)
            }
            MouseKind::Press => {
                page.pressed();
                match page.link_at(m.x, m.y) {
                    Some(markdown::Target::Url(url)) => self.open_url(&url),
                    Some(markdown::Target::Doc(key)) => {
                        if let Some(act) = page.follow(&key) {
                            Box::pin(self.docs_do(act)).await;
                        }
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }

    async fn open_backlog(&mut self) {
        let mut page = backlog::Page::default();
        page.launches = self.launches.clone();
        self.backlog = Some(page);
        self.load_reviews().await;
        self.backlog_facts().await;
    }

    /// Flow (backlog #538), a section of its own (#750), in place of the page open.
    async fn open_flow(&mut self) {
        self.open_backlog().await;
        if let Some(page) = &mut self.backlog {
            page.filter = backlog::Filter::Flow;
            page.tiles = self.settings.flow_tiles;
        }
        self.load_flow().await;
        self.read_prs_now();
    }

    /// Flow on the item `id`, the tile of `session` when it shows tiles (backlog #752).
    async fn open_flow_at(&mut self, id: u32, session: SessionId) {
        self.open_flow().await;
        let rows = self.backlog_rows();
        if let Some(page) = &mut self.backlog {
            page.show_in_flow(id, session, &rows);
        }
    }

    /// The Backlog's Features (backlog #408), on the feature item `at` is in.
    async fn open_features(&mut self, at: Option<u32>) {
        self.open_backlog().await;
        if let Some(page) = &mut self.backlog {
            page.filter = backlog::Filter::Features;
        }
        self.load_flow().await;
        let boot = self.boot();
        if let (Some(page), Some(id)) = (&mut self.backlog, at) {
            page.show_feature(id, &self.items, &self.sessions, boot);
        }
    }

    /// What the backlog shows besides the items and sessions: the supervisor's flags,
    /// and on its Flow stop the PRs' state. A daemon slow to answer leaves the PRs as
    /// they were; one never read shows as open and no more.
    async fn load_flow(&mut self) {
        let flags = self.flag_reasons();
        let Some(page) = &mut self.backlog else {
            return;
        };
        page.flags = flags;
        if page.filter != backlog::Filter::Flow {
            return;
        }
        let asked = self.client.supervisor_watch(false);
        if let Ok(Ok(watch)) = tokio::time::timeout(PREVIEW_WAIT, asked).await {
            page.prs = watch.prs;
        }
    }

    /// Why the supervisor flagged each session on the queue.
    fn flag_reasons(&self) -> std::collections::HashMap<SessionId, String> {
        self.queue
            .iter()
            .filter_map(|q| Some((q.session, q.flag.as_ref()?.reason.clone())))
            .collect()
    }

    /// The stage of the item each session is on (backlog #751), for its row at home:
    /// none for one on no item, or driving a feature.
    fn stages(&self) -> std::collections::HashMap<SessionId, FlowStage> {
        let flags = self.flag_reasons();
        let seen = backlog::seen(&self.items, &self.sessions, self.boot(), &flags);
        self.sessions
            .iter()
            .filter_map(|s| Some((s.id, valkyrie_proto::tiles::on_item(s, &seen)?.1?)))
            .collect()
    }

    /// The daemon's list of repositories, for an edit to move an item to: asked
    /// for as an edit opens, not to hold up the page. A daemon slow to answer
    /// leaves the list as it was, the items' own repositories at least.
    async fn load_repos(&mut self) {
        let asked = self.client.repos();
        if let Ok(Ok(list)) = tokio::time::timeout(Duration::from_millis(500), asked).await {
            self.repo_list = list;
        }
    }

    /// The repositories an edit can move an item to, by name.
    fn edit_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = self
            .items
            .iter()
            .filter_map(|i| i.project.clone())
            .chain(self.repo_list.repos.iter().map(|r| r.path.clone()))
            .collect();
        roots.sort_by(|a, b| a.file_name().cmp(&b.file_name()).then(a.cmp(b)));
        roots.dedup();
        roots
    }

    /// The backlog, its cursor on item `id` (a proposal's toast).
    async fn open_backlog_at(&mut self, id: u32) {
        self.toast = None;
        let mut page = backlog::Page::default();
        page.launches = self.launches.clone();
        // Its row said "see mockup" or "read intent": on a narrow screen too, that's the
        // item, not the list.
        let here = self.items.iter().find(|i| i.id == id);
        page.reading =
            here.is_some_and(|i| i.mockup_waiting().is_some() || i.intent_draft.is_some());
        self.backlog = Some(page);
        self.load_reviews().await;
        let at = self.backlog_rows().iter().position(|(_, i)| i.id == id);
        match (&mut self.backlog, at) {
            (Some(page), Some(at)) => page.cursor = at,
            _ => self.say(format!("#{} isn't on the board", self.item_no(id))),
        }
        self.backlog_facts().await;
    }

    /// The backlog proposal the toast up now is about.
    fn toast_proposal(&self) -> Option<u32> {
        self.toast().and_then(|t| t.proposal)
    }

    /// Accepts (open) or declines (drops) the proposal on the toast.
    async fn answer_proposal(&mut self, accept: bool) {
        let Some(id) = self.toast_proposal() else {
            return self.say("no backlog proposal to answer".into());
        };
        self.toast = None;
        // Answered elsewhere meanwhile (the web, the backlog page): leave it be.
        let proposed = self
            .items
            .iter()
            .any(|i| i.id == id && i.status == valkyrie_proto::ItemStatus::Proposed);
        if !proposed {
            return self.say(format!("#{} was already answered", self.item_no(id)));
        }
        let status = if accept {
            valkyrie_proto::ItemStatus::Open
        } else {
            valkyrie_proto::ItemStatus::Dropped
        };
        let said = match self
            .client
            .change_item(id, ItemChange::Status { status })
            .await
        {
            Ok((item, _)) if accept => format!("accepted #{} {}", item.number, item.title),
            Ok((item, _)) => format!("declined #{} {}", item.number, item.title),
            Err(e) => format!("can't answer #{}: {e:#}", self.item_no(id)),
        };
        self.say(said);
    }

    /// Whether the daemon reviews pieces' pull requests, for the features that
    /// don't say themselves.
    async fn load_reviews(&mut self) {
        let mut on = self.settings.piece_reviews;
        if self.items.iter().any(|i| i.parent.is_some() && !i.closed()) {
            let asked = self.client.piece_reviews(None);
            if let Ok(Ok(now)) = tokio::time::timeout(PREVIEW_WAIT, asked).await {
                on = now;
            }
        }
        if let Some(page) = &mut self.backlog {
            page.reviews_on = on;
        }
    }

    /// Reads the selected item's steps and its facts from git, unless they're for it
    /// already.
    async fn backlog_facts(&mut self) {
        let rows = self.backlog_rows();
        let Some(page) = &mut self.backlog else {
            return;
        };
        page.cursor = page.cursor.min(rows.len().saturating_sub(1));
        let Some((_, item)) = rows.get(page.cursor) else {
            return;
        };
        // Asked only of a daemon that keeps some; what can't be read stays unsaid.
        let want = work_steps::key(item);
        if page.steps.as_ref().map(|l| l.key) != want {
            let read = match want {
                Some(key) => self.client.item_steps(key.0).await.ok().map(|r| (key, r)),
                None => None,
            };
            page.steps = read.map(|(key, (steps, answers, moved))| work_steps::Loaded {
                key,
                steps,
                answers,
                moved,
            });
        }
        let fresh = page
            .facts
            .as_ref()
            .is_some_and(|(id, updated, _)| *id == item.id && *updated == item.updated);
        if fresh {
            return;
        }
        let (id, updated) = (item.id, item.updated);
        let facts = match item.checkout {
            Some(_) => self.client.item_facts(id).await.ok().flatten(),
            None => None,
        };
        if let Some(page) = &mut self.backlog {
            page.facts = Some((id, updated, facts));
        }
    }

    /// Keeps the cursor on its tile, before what's drawn or typed next.
    fn follow_tile(&mut self) {
        if self.backlog.as_ref().is_none_or(|p| !p.tiles) {
            return;
        }
        let rows = self.backlog_rows();
        if let Some(page) = &mut self.backlog {
            page.follow_tile(&rows);
        }
    }

    async fn backlog_keys(&mut self, bytes: &[u8]) {
        self.follow_tile();
        let rows = self.backlog_rows();
        let boot = self.boot();
        let roots = self.edit_roots();
        let Some(page) = &mut self.backlog else {
            return;
        };
        let mut bytes = bytes;
        // The capture key on the open page starts a new item, as `n` does.
        if page.typing.is_none()
            && let Some((Action::Capture, len)) = self.settings.keys.at(bytes)
        {
            page.typing = Some(backlog::Typing::add());
            bytes = &bytes[len..];
        }
        let editing = matches!(page.typing, Some(backlog::Typing::Edit { .. }));
        page.roots = roots;
        let setting = page.reviews_on;
        let on = |i: &Item| Some((i.id, backlog::reviewed(i, &self.items, setting)?));
        page.features = self.items.iter().filter_map(on).collect();
        let searched = page.search.clone();
        let todo = page.keys(bytes, &rows, &self.sessions, boot);
        // A search that names an item by its number lands on it (#580).
        if page.search != searched && !page.search.query.is_empty() {
            let rows = self.backlog_rows();
            if let Some(page) = &mut self.backlog {
                page.land(&rows);
            }
        }
        for act in todo {
            // An item that couldn't be added goes back in the prompt, not lost.
            let retry = match &act {
                backlog::Do::Add { kind, text, .. } => Some(backlog::Typing::Add {
                    kind: *kind,
                    text: edit::LineEdit::new(text.clone()),
                }),
                _ => None,
            };
            let choice = matches!(act, backlog::Do::Reviews(..));
            if let Err(e) = self.backlog_do(act).await {
                self.say(format!("{e:#}"));
                // Never launched on another choice than the one picked.
                if choice {
                    break;
                }
                if let (Some(page), Some(retry)) = (&mut self.backlog, retry)
                    && page.typing.is_none()
                {
                    page.typing = Some(retry);
                }
            }
        }
        // A capture is done once its item is added or cancelled: back where it began.
        if self
            .backlog
            .as_ref()
            .is_some_and(|p| p.capture && p.typing.is_none())
        {
            self.backlog = None;
        }
        // An edit just opened: the daemon's list, for Shift-Tab to step through.
        if !editing
            && self
                .backlog
                .as_ref()
                .is_some_and(|p| matches!(p.typing, Some(backlog::Typing::Edit { .. })))
        {
            self.load_repos().await;
            let roots = self.edit_roots();
            if let Some(page) = &mut self.backlog {
                page.roots = roots;
            }
        }
        self.backlog_facts().await;
    }

    async fn backlog_do(&mut self, act: backlog::Do) -> Result<()> {
        use backlog::Do;
        match act {
            Do::Close => self.backlog = None,
            Do::Tiles(on) => {
                self.settings.flow_tiles = on;
                self.settings.save_flow(&self.settings_file);
            }
            Do::Fold(root) => {
                if let Some(page) = &mut self.backlog {
                    page.fold(root, &self.items);
                }
            }
            Do::Feature(id) => {
                let feats = valkyrie_proto::features(&self.items);
                if feats
                    .iter()
                    .any(|f| f.nodes.iter().any(|(_, i)| i.id == id))
                {
                    self.open_features(Some(id)).await;
                } else if let Some(item) = self.items.iter().find(|i| i.id == id) {
                    self.say(format!("#{} isn't part of a feature", item.number));
                }
            }
            Do::Say(text) => self.say(text),
            Do::Early { id, key } => {
                let boot = self.boot();
                if let Some(says) = backlog::early_says(id, key, &self.items, &self.sessions, boot)
                {
                    self.say(says);
                }
            }
            Do::AddRepo { path, back } => {
                let mut back = *back;
                let edit = valkyrie_proto::RepoEdit::Add {
                    path: PathBuf::from(&path),
                };
                match self.client.repo_edit(edit).await {
                    Ok(list) => {
                        let root = added_repo(&self.repo_list, &list, &path);
                        if let (Some(root), backlog::Typing::Edit { project, .. }) =
                            (root, &mut back)
                        {
                            *project = Some(root);
                        }
                        self.repo_list = list;
                    }
                    Err(e) => self.say(format!("{e:#}")),
                }
                if let Some(page) = &mut self.backlog {
                    page.typing = Some(back);
                }
            }
            Do::Attach(id) => {
                self.park();
                self.switch_to(id).await;
                self.unpark_unless_attached();
            }
            Do::Launch {
                id,
                agent,
                model,
                worktree,
            } => {
                let size = self.session_size()?;
                let info = self
                    .client
                    .launch_item(id, agent, worktree, size, model)
                    .await?;
                self.park();
                self.refresh().await;
                self.switch_to(info.id).await;
                self.unpark_unless_attached();
            }
            Do::Status(id, status) => {
                let (item, note) = self
                    .client
                    .change_item(id, ItemChange::Status { status })
                    .await?;
                let said = format!("#{} {}", item.number, item.status.as_str());
                self.say(note.map_or(said.clone(), |n| format!("{said}: {n}")));
            }
            Do::Return(id) => {
                let (item, _) = self.client.change_item(id, ItemChange::Return).await?;
                self.say(format!("#{} back in the backlog", item.number));
            }
            Do::Mine(id, on) => {
                let change = ItemChange::Mine { on };
                let (item, _) = self.client.change_item(id, change).await?;
                self.say(match on {
                    true => format!(
                        "#{} is yours: agents leave it alone, and its PR gets no separate review",
                        item.number
                    ),
                    false => format!("#{} is the feature orchestrator's again", item.number),
                });
            }
            Do::Reviews(id, on) => {
                let change = ItemChange::Reviews { on };
                let (item, _) = self.client.change_item(id, change).await?;
                self.say(match on {
                    true => format!(
                        "a second agent reviews #{}'s pull requests: it uses more quota",
                        item.number
                    ),
                    false => format!("no second agent reviews #{}'s pull requests", item.number),
                });
            }
            Do::EditIntent(id, pieces) => self.edit_intent(id, pieces).await,
            Do::Refine { id, agent } => self.refine(id, agent).await?,
            Do::OpenMockup {
                id,
                step,
                images,
                links,
            } => self.open_mockup(id, step, images, links),
            Do::AnswerMockup {
                id,
                step,
                approved,
                comment,
            } => self.answer_mockup(id, step, approved, comment).await,
            Do::Meant { id, answer, words } => self.answer_meant(id, answer, words).await,
            Do::SettleIntent {
                id,
                draft,
                accept,
                pieces,
            } => self.settle_intent(id, draft, accept, pieces).await?,
            Do::Place(id, to) => {
                let change = ItemChange::Place { to };
                let (item, _) = self.client.change_item(id, change).await?;
                if to == valkyrie_proto::PlaceAt::Priority {
                    self.say(format!("#{} back in priority order", item.number));
                }
                // Shown now, not at the next push, and the cursor stays on it.
                for (id, place) in valkyrie_proto::place(&self.items, id, to).unwrap_or_default() {
                    if let Some(i) = self.items.iter_mut().find(|i| i.id == id) {
                        i.place = place;
                    }
                }
                let at = self.backlog_rows().iter().position(|(_, i)| i.id == id);
                if let (Some(page), Some(at)) = (&mut self.backlog, at) {
                    page.cursor = at;
                }
            }
            Do::Delete(id) => {
                let (item, _) = self.client.delete_item(id).await?;
                self.say(format!("deleted #{} {}", item.number, item.title));
            }
            Do::Note { id, text } => {
                self.client.note_item(id, text).await?;
                self.say(format!("noted on #{}", self.item_no(id)));
            }
            Do::Edit {
                id,
                kind,
                title,
                priority,
                cwd,
            } => {
                let (item, _) = self
                    .client
                    .change_item(
                        id,
                        ItemChange::Edit {
                            title,
                            body: None,
                            kind,
                            cwd,
                            priority,
                            blocked_by: None,
                            parent: None,
                        },
                    )
                    .await?;
                self.say(format!(
                    "saved #{} {} ({})",
                    item.number,
                    item.title,
                    item.priority.as_str()
                ));
            }
            Do::CheckMerged | Do::ShipMerged(_) if self.ship_busy => {
                self.say("S is already under way".into());
            }
            Do::CheckMerged => {
                // The daemon judges against `origin` as last fetched and can't fetch
                // with the user's credentials, so fetch here first. Off the event
                // loop: a fetch can take a while, and the answer comes back on
                // `shipping`.
                // What the page's search shows.
                let page = self.backlog.as_ref();
                let mut projects: Vec<PathBuf> = self
                    .items
                    .iter()
                    .filter(|i| page.is_none_or(|p| p.holds(i)))
                    .filter(|i| i.status == valkyrie_proto::ItemStatus::Open && i.branch.is_some())
                    .filter_map(|i| i.project.clone())
                    .collect();
                projects.sort();
                projects.dedup();
                let (client, tx) = (self.client.clone(), self.shipping_tx()?);
                self.ship_busy = true;
                self.say("fetching origin…".into());
                tokio::spawn(async move {
                    let unfetched = tokio::task::spawn_blocking(move || {
                        projects
                            .iter()
                            .filter(|p| p.is_dir())
                            .filter(|p| valkyrie_proto::fetch_origin(p, true).is_err())
                            .count()
                    })
                    .await
                    .unwrap_or_default();
                    let result = client.ship_merged(true, None).await;
                    let _ = tx.send(Shipping {
                        asking: true,
                        unfetched,
                        result: result.map_err(|e| format!("{e:#}")),
                    });
                });
            }
            Do::ShipMerged(ids) => {
                let (client, tx) = (self.client.clone(), self.shipping_tx()?);
                self.ship_busy = true;
                self.say("shipping…".into());
                tokio::spawn(async move {
                    let result = client.ship_merged(false, Some(ids)).await;
                    let _ = tx.send(Shipping {
                        asking: false,
                        unfetched: 0,
                        result: result.map_err(|e| format!("{e:#}")),
                    });
                });
            }
            Do::AnswerLaunch {
                project,
                id,
                item,
                launch,
            } => match self.client.answer_launch(project, id, launch).await? {
                Some(info) => {
                    self.park();
                    self.refresh().await;
                    self.switch_to(info.id).await;
                    self.unpark_unless_attached();
                }
                None => self.say(format!(
                    "left #{}: it's offered again once it changes",
                    self.item_no(item)
                )),
            },
            Do::Add { kind, text, refine } => {
                // For the attached tab's repository, else the one the TUI is in.
                // Another machine's paths can't be looked at here: the daemon
                // finds the attached tab's repository itself.
                let cwd = if remote().is_some() {
                    self.attached_cwd()
                } else {
                    self.attached_cwd()
                        .or_else(|| std::env::current_dir().ok())
                        .filter(|d| in_repository(d))
                };
                let item = self
                    .client
                    .add_item(NewItem {
                        title: String::new(),
                        body: text,
                        kind,
                        cwd,
                        ..NewItem::default()
                    })
                    .await?;
                self.say(format!("added #{} {}", item.number, item.title));
                // It's filed whatever becomes of this: the prompt mustn't come back.
                if refine && let Err(e) = self.refine(item.id, "claude").await {
                    self.say(format!("added #{}, but not refined: {e:#}", item.number));
                }
            }
        }
        Ok(())
    }

    async fn add_device(&mut self) {
        let Some(&make) = ADD_DEVICE.get() else {
            return;
        };
        // The code would pair a device with this machine's web app.
        if let Some(host) = remote() {
            self.status = format!("add a device on {host}: `ssh -t {host} valk web pair`");
            return;
        }
        // A paired device can do whatever the user can; an agent mustn't add one.
        if let Err(e) = self.client.vouch("adding a device").await {
            self.status = format!("can't add a device: {e:#}");
            return;
        }
        self.status = match make() {
            Ok(code) => format!(
                "add a device: type {code} into its Valkyrie pairing screen (works once, for 5 minutes)"
            ),
            Err(e) => format!("can't add a device: {e}"),
        };
    }

    /// Returns whether the queue or the proposals changed.
    fn on_push(&mut self, msg: ServerMsg) -> Result<bool> {
        if let ServerMsg::Proposals { items } = msg {
            let anchor = self.anchor();
            self.proposals = items;
            self.restore(anchor);
            // The reviewed one leaves, so the cursor lands on the next; the last
            // one closes the list.
            let last = self.proposals.len().checked_sub(1);
            self.reviewing = self.reviewing.zip(last).map(|(i, last)| i.min(last));
            return Ok(true);
        }
        if let ServerMsg::Items { items, launches } = msg {
            let new = self.new_proposals.on_items(&items);
            if self.settings.proposals
                && let Some(ping) = Ping::proposals(&new)
            {
                self.show_ping(ping);
            }
            let anchor = self.anchor();
            self.items = items;
            self.refresh_numbers();
            if let Some(page) = &mut self.backlog {
                page.launches = launches.clone();
            }
            self.launches = launches;
            self.restore(anchor);
            // What's behind an item, or the item itself, may be a row more or less.
            if self.view.is_some() {
                self.resize_panes();
            }
            return Ok(true);
        }
        if let ServerMsg::Quota { quota, plans } = msg {
            self.quota = quota;
            self.plans = plans;
            return Ok(true);
        }
        if let ServerMsg::Reports { items } = msg {
            let anchor = self.anchor();
            self.reports = items;
            self.restore(anchor);
            return Ok(true);
        }
        if let ServerMsg::Jobs { jobs, proposals } = msg {
            self.jobs = Some(jobs);
            self.set_job_proposals(proposals);
            return Ok(true);
        }
        if let ServerMsg::Disk { low } = msg {
            let anchor = self.anchor();
            self.disk = low;
            self.restore(anchor);
            return Ok(true);
        }
        if let ServerMsg::Doctor { findings } = msg {
            let anchor = self.anchor();
            self.doctor = findings;
            self.restore(anchor);
            return Ok(true);
        }
        if let ServerMsg::Memory { low } = msg {
            let anchor = self.anchor();
            self.low_memory = low;
            self.restore(anchor);
            return Ok(true);
        }
        if let ServerMsg::Notice { text, sound, .. } = msg {
            self.show_ping(Ping::notice(&text, sound));
            return Ok(true);
        }
        if let ServerMsg::Queue { items, moves, .. } = msg {
            let viewing = self.pane_ids();
            self.pinger.on_queue(&items, &viewing, Instant::now());
            let anchor = self.anchor();
            self.queue = items;
            self.moves = moves;
            let flags = self.flag_reasons();
            if let Some(page) = &mut self.backlog {
                page.flags = flags;
            }
            self.restore(anchor);
            self.asks_pushed();
            return Ok(true);
        }
        let session = match &msg {
            ServerMsg::Screen { session, .. }
            | ServerMsg::Graphics { session, .. }
            | ServerMsg::Clipboard { session, .. }
            | ServerMsg::Exited { session, .. } => *session,
            _ => return Ok(false),
        };
        // Each pane sits at its place below the tab strip.
        let origin = matches!(msg, ServerMsg::Graphics { .. })
            .then(|| self.main_area())
            .flatten()
            .map(|main| self.pane_layout(main).0)
            .and_then(|panes| panes.into_iter().find(|p| p.0 == session))
            .map_or((0, 0), |(_, r)| (r.x, r.y));
        // A pane hidden behind a zoom has nowhere on screen to put an image.
        let hidden = self.is_zoomed() && self.others.iter().any(|p| p.id == session);
        let Some(msg) = self.mini_push(msg)? else {
            return Ok(false);
        };
        let focused = self.view.as_ref().is_some_and(|v| v.id == session);
        let forced = self.paste_forced;
        let Some(view) = self.pane_mut(session) else {
            return Ok(false);
        };
        let mut mouse_changed = false;
        match msg {
            ServerMsg::Screen { update, .. } => {
                let before = (view.modes, view.shape);
                view.apply(update);
                if focused && before != (view.modes, view.shape) {
                    write_modes(forced_modes(view.modes, forced), Some(view.shape))?;
                }
                mouse_changed = mouse::modes(before.0) != mouse::modes(view.modes);
            }
            ServerMsg::Graphics { .. } if hidden => {}
            ServerMsg::Graphics { x, y, data, .. } => {
                // At the cell the program's cursor was on, then the cursor back where
                // ratatui left it. Unicode placeholders (yazi, `kitten icat`) are
                // ordinary cells on the screen; this only delivers the image data.
                let mut out = term::outer();
                let (col, row) = (x + 1 + origin.0, y + 1 + origin.1);
                write!(out, "\x1b7\x1b[{row};{col}H{data}\x1b8")?;
                out.flush()?;
            }
            ServerMsg::Clipboard { text, .. } => {
                let n = text.chars().count();
                let name = view.name.clone();
                let text = match mouse::copy_to_clipboard(&text) {
                    Ok(()) => format!("{name} copied {n} chars"),
                    Err(e) => format!("copy failed: {e}"),
                };
                self.say(text);
            }
            ServerMsg::Exited { code, .. } => {
                view.exited = Some(code);
                // A program that died with the mouse on: take it back, so a wheel or
                // a click scrolls or selects its last screen instead.
                mouse_changed = view.modes.wants_mouse();
                view.modes.mouse_click = false;
                view.modes.mouse_drag = false;
                view.modes.mouse_motion = false;
            }
            _ => {}
        }
        // Rewriting the mouse modes mid-drag can lose the drag, so only on change.
        if mouse_changed {
            self.update_capture();
        }
        Ok(false)
    }

    /// The attached session's state for its status bar: from the queue when it is
    /// queued (fresh), else from the last session list.
    fn sessions_status(&self, id: SessionId) -> Option<AgentStatus> {
        self.queue
            .iter()
            .find(|q| q.session == id)
            .map(|q| q.status.clone())
            .or_else(|| {
                self.sessions
                    .iter()
                    .find(|s| s.id == id)
                    .map(|s| s.status.clone())
            })
    }

    fn draw(&mut self, terminal: &mut Term) -> Result<()> {
        self.follow_tile();
        if self.view.is_none() {
            self.capture_home();
        }
        if let Some(page) = &mut self.chats_page {
            page.settle(&self.sessions, &self.reports);
        }
        self.settle_window();
        let mut shown = keysheet::Shown::default();
        terminal.draw(|frame| shown = self.draw_all(frame))?;
        self.shown_keys = shown;
        self.show_pictures()?;
        Ok(())
    }

    /// Whether nothing is open over the session, which then has the cursor.
    fn session_on_top(&self) -> bool {
        !self.tab_mode
            && self.ask.is_none()
            && self.renaming.is_none()
            && self.menu.is_none()
            && self.reviewing.is_none()
            && self.settings_cursor.is_none()
            && self.keys_page.is_none()
            && self.digest.is_none()
            && self.supervisor.is_none()
            && self.reports_page.is_none()
            && self.jobs_page.is_none()
            && self.chats_page.is_none()
            && self.wiki.is_none()
            && !self.docs_shown()
            && self.backlog.is_none()
            && !self.mini_open()
            && self.switcher.is_none()
            && !self.rail_open()
    }

    /// The whole screen: the section or session, what's open over it, then the keys
    /// popup. Says what the top one's keys are.
    fn draw_all(&self, frame: &mut ratatui::Frame) -> keysheet::Shown {
        keysheet::begin(self.settings.keys.get(Action::Tabs).map(Key::label));
        let mut actions_over = 0;
        {
            let [body, bar] =
                Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(frame.area());
            match &self.view {
                Some(view) => {
                    let (whole, tabs) = self.split_tabs(body);
                    let (main, docs_area) = self.beside_split(whole);
                    let cursor = self.session_on_top();
                    // The docs beside have the keyboard: no cursor in a pane.
                    let cursor = cursor && docs_area.is_none();
                    // Covered whole on a narrow screen, the panes aren't drawn.
                    if docs_area != Some(main) {
                        self.draw_panes(frame, main, cursor);
                    }
                    if let (Some(area), Some(b)) = (docs_area, &self.beside) {
                        self.draw_beside(frame, area, area != main, b);
                    }
                    if let Some(tabs) = tabs {
                        self.draw_tabs(frame, tabs);
                    }
                    let picture = self.beside.as_ref().and_then(|b| b.picture.as_ref());
                    if let Some(p) = picture.filter(|_| self.beside_shown() && !self.diff_shown()) {
                        p.draw_big(frame, body, self.settings.theme);
                    }
                    if let Some(session) = self.peeked() {
                        self.draw_peek(frame, main, tabs, session);
                    }
                    if self.tab_mode {
                        actions_over = self.draw_which_key(frame, main);
                    }
                    if let Some(menu) = &self.menu {
                        dim(frame, main, self.settings.theme);
                        self.draw_menu(frame, menu);
                    }
                    if let Some(cursor) = self.reviewing {
                        dim(frame, main, self.settings.theme);
                        self.draw_reviews(frame, main, cursor);
                    }
                    self.draw_session_bar(frame, view, body, bar);
                }
                None => {
                    self.draw_home(frame, body, bar);
                    if let Some(cursor) = self.reviewing {
                        dim(frame, body, self.settings.theme);
                        self.draw_reviews(frame, body, cursor);
                    }
                }
            }
            self.draw_mini(frame);
            if let Some(page) = &self.digest {
                let asks = |id| {
                    self.queue
                        .iter()
                        .any(|q| q.session == id && q.status.state == AgentState::NeedsInput)
                };
                page.draw(frame, asks, self.settings.theme);
            }
            if let Some(page) = &self.supervisor {
                page.draw(frame, &self.waiting(), now_ms(), self.settings.theme);
            }
            if let Some(page) = &self.chats_page {
                page.draw(
                    frame,
                    &self.sessions,
                    &self.reports,
                    now_ms(),
                    &jiff::tz::TimeZone::system(),
                    self.settings.theme,
                );
                if let Some(d) = &page.moving {
                    d.draw(
                        frame,
                        crate::section_rect(frame.area()),
                        &self.items,
                        &self.repo_list.profiles,
                        self.settings.theme,
                    );
                }
            }
            if let Some(page) = &self.jobs_page {
                page.draw(
                    frame,
                    self.jobs.as_deref(),
                    &self.reports,
                    |r| self.job_run_session(r).is_some(),
                    now_ms(),
                    self.settings.theme,
                );
            }
            if let Some(page) = &self.reports_page {
                page.draw(
                    frame,
                    &self.reports,
                    |r| self.report_session(r).is_some(),
                    |r| reports::report_job(r, self.jobs.as_deref()).is_some(),
                    now_ms(),
                    self.settings.theme,
                );
            }

            if let Some(page) = self.watch.as_ref().filter(|_| self.view.is_none()) {
                self.draw_watch(frame, page);
            }
            let under_tabs = self.view.is_none() && !self.page_tabs().is_empty();
            if let Some(page) = &self.wiki {
                page.under_tabs.set(under_tabs);
                page.draw(frame, self.settings.theme);
            }
            if let Some(page) = self.memory.as_ref().filter(|_| self.view.is_none()) {
                page.draw(frame, &self.proposals, self.settings.theme);
            }
            if let Some(page) = self.prs.as_ref().filter(|_| self.view.is_none()) {
                page.draw(frame, &self.item_numbers(), now_ms(), self.settings.theme);
            }
            if let Some(page) = self.docs.as_ref().filter(|_| self.view.is_none()) {
                page.draw(frame, self.settings.theme);
            }
            if let Some(page) = &self.backlog {
                let rows = self.backlog_rows();
                let t = self.settings.theme;
                page.under_tabs.set(under_tabs);
                page.draw(
                    frame,
                    &rows,
                    &self.items,
                    &self.sessions,
                    self.boot(),
                    now_ms(),
                    t,
                );
            }
            if let Some(w) = &self.window {
                // The footer's row stays, under it.
                let mut body = frame.area();
                body.height = body.height.saturating_sub(1);
                w.draw(frame, body, self.settings.theme);
            }
            if self.needing_over() {
                self.draw_needing(frame);
            }
            // Over a section's page, a toast or what a key said.
            self.draw_said(frame);
            let t = self.settings.theme;
            let area = frame.area();
            // Dialogs last, over a dimmed screen (rule 8: a box is a dialog).
            if let Some(cursor) = self.settings_cursor {
                dim(frame, area, t);
                self.draw_settings(frame, cursor);
            }
            if let Some(page) = &self.keys_page {
                dim(frame, area, t);
                self.draw_keys_page(frame, page);
            }
            if let Some(page) = &self.web_page {
                dim(frame, area, t);
                page.draw(frame, t);
            }
            if let Some(page) = &self.conn_page {
                dim(frame, area, t);
                page.draw(frame, t, now_ms());
            }
            self.draw_ask(frame);
            self.draw_switcher(frame);
        }
        let mut shown = keysheet::finish(frame);
        shown.over = actions_over;
        let t = self.settings.theme;
        if self.help {
            self.draw_help(frame);
        }
        if self.keys_open {
            // Over the footer's row, which says how to close it.
            let area = frame.area();
            let body = Rect {
                height: area.height.saturating_sub(1),
                ..area
            };
            keysheet::draw(frame, body, &mut shown, self.keys_top, t);
        }
        shown
    }
}

/// How long a preview waits for the daemon's copy of a screen.
const PREVIEW_WAIT: Duration = Duration::from_millis(300);
/// How long the mouse rests on a tab before it peeks.
const HOVER_DELAY: Duration = Duration::from_secs(1);
/// How soon a second press on a tab makes a double click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// How often an open section page loads again on its own.
const PAGE_RELOAD: Duration = Duration::from_secs(30);

/// How long a ping's toast stays in the bar.
const TOAST_FOR: Duration = Duration::from_secs(6);
/// A backlog proposal's toast stays longer: long enough to answer it.
const PROPOSAL_TOAST_FOR: Duration = Duration::from_secs(15);

impl App {
    /// Tells the daemon this terminal's cell size in pixels, for image programs (as
    /// the default for new sessions, and for `session`). Terminals that do not report
    /// pixels (some over SSH) leave the daemon's guess.
    fn report_cell(&self, session: Option<SessionId>) {
        if let Some((width, height)) = cell_pixels() {
            let _ = self.client.cell_pixels(session, width, height);
        }
        self.report_draws();
        self.report_colors(session);
    }

    /// Asks the terminal whether it draws pictures: `take_answers` hears it.
    fn ask_draws(&mut self) {
        let mut out = term::outer();
        if write!(out, "{}", kitty::ask())
            .and_then(|()| out.flush())
            .is_ok()
        {
            self.answers.asking();
        }
    }

    /// `bytes` as typed, without what the terminal answered.
    fn take_answers(&mut self, bytes: Vec<u8>) -> Vec<u8> {
        let (typed, said) = self.answers.take(bytes);
        if let Some(draws) = said {
            self.draws = said;
            self.report_draws();
            self.picture_answered(draws);
        }
        typed
    }

    /// Tells the daemon what the terminal said, for the programs in its sessions: one
    /// of them may be a valk on another machine, asking the same.
    fn report_draws(&self) {
        if let Some(draws) = self.draws {
            let _ = self.client.term_images(draws);
        }
    }

    /// Tells the daemon what colors sessions are drawn with, so a program that asks
    /// for the background (OSC 11) picks a matching light or dark palette. With the
    /// terminal's own colors it can't know them, so the daemon's dark guess stands.
    fn report_colors(&self, session: Option<SessionId>) {
        let colors = self
            .settings
            .themed_sessions
            .then(|| self.settings.theme.term_colors());
        let _ = self.client.term_colors(session, colors);
    }

    fn fire_pings(&mut self) {
        let viewing = self.pane_ids();
        let Some(ping) = self.pinger.due(&viewing, Instant::now()) else {
            return;
        };
        self.show_ping(ping);
    }

    /// A ping's sound, desktop notification and toast, as the settings allow.
    fn show_ping(&mut self, ping: Ping) {
        if ping.sound && self.settings.sound {
            ping::play(self.settings.noise, ping.kind);
        }
        if self.settings.desktop {
            ping::desktop("Valkyrie", &ping.text);
        }
        // A fresh request, or a proposal waiting on an answer, stays up over a
        // later finish; a proposal takes the bar from a request, as it pops once.
        let rank = |p: &Ping| u8::from(p.kind == Kind::Request || p.proposal.is_some());
        if self.toast().is_some_and(|t| rank(t) > rank(&ping)) {
            return;
        }
        self.toast = Some((ping, Instant::now()));
    }

    fn toast(&self) -> Option<&Ping> {
        self.toast
            .as_ref()
            .filter(|(ping, at)| {
                let lasts = match ping.proposal {
                    Some(_) => PROPOSAL_TOAST_FOR,
                    None => TOAST_FOR,
                };
                at.elapsed() < lasts
            })
            .map(|(ping, _)| ping)
    }

    /// Gives the docs and supervisor pages the number each item id goes by, for
    /// the lines that carry an id: a doc's item, a watched PR's.
    fn refresh_numbers(&mut self) {
        let numbers: std::collections::HashMap<u32, u32> =
            self.items.iter().map(|i| (i.id, i.number)).collect();
        if let Some(page) = &mut self.docs {
            page.numbers = numbers.clone();
        }
        if let Some(page) = &mut self.supervisor {
            page.numbers = numbers;
        }
    }

    /// What people call item `id`: its number in its repository.
    fn item_no(&self, id: u32) -> u32 {
        self.items
            .iter()
            .find(|i| i.id == id)
            .map_or(id, |i| i.number)
    }

    /// The keys that answer a proposal's toast: tab mode's own, once you're in it.
    /// The home screen's `a` is the decisions', so there `b` opens it to answer.
    fn toast_hint(&self, ping: &Ping) -> Option<String> {
        let id = self.item_no(ping.proposal?);
        if self.view.is_none() {
            return Some("b open".into());
        }
        let tabs = self.settings.keys.get(Action::Tabs)?.label();
        // `a` reads what the agent here asks for.
        match (self.ask_row(), self.tab_mode) {
            (true, true) => return Some("x decline · b open".into()),
            (true, false) => return Some(format!("{tabs} x decline · b open")),
            (false, true) => return Some(format!("a accept #{id} · x decline · b open")),
            (false, false) => {}
        }
        Some(format!("{tabs} a accept #{id} · x decline"))
    }

    /// The toast's spans, as the bar shows them.
    fn toast_line(&self, ping: &Ping) -> Vec<Span<'static>> {
        let t = self.settings.theme;
        let mut spans = toast_spans(ping, self.toast_summary(ping), t);
        if let Some(hint) = self.toast_hint(ping) {
            spans.insert(spans.len() - 1, format!(" {hint} ").fg(t.muted));
        }
        spans
    }

    /// What the pinged session needs or finished, as it is now: a summary can
    /// arrive after the ping.
    fn toast_summary(&self, ping: &Ping) -> Option<&str> {
        self.sessions
            .iter()
            .find(|s| Some(s.id) == ping.session)
            .and_then(|s| s.status.summary.as_deref())
    }
}

async fn sleep_until(at: Option<Instant>) {
    if let Some(at) = at {
        tokio::time::sleep_until(at.into()).await;
    }
}

/// The longest summary a toast carries.
const TOAST_SUMMARY_MAX: usize = 60;

/// ` ● api needs input ` in the ping's color, then what it asks or finished.
fn toast_spans(ping: &Ping, summary: Option<&str>, t: &Theme) -> Vec<ratatui::text::Span<'static>> {
    let (icon, color) = match (ping.proposal, ping.kind) {
        // A filed item, as its Inbox row marks it.
        (Some(_), _) => ("■", t.accent_dim()),
        (None, Kind::Request) => ("●", t.needs),
        (None, Kind::Done) => ("●", t.done),
    };
    let mut spans = vec![format!(" {icon} {} ", ping.text).fg(color).bold()];
    if let Some(summary) = summary.map(one_line).filter(|s| !s.is_empty()) {
        spans.push(format!(" {} ", fit(&summary, TOAST_SUMMARY_MAX)).fg(color));
    }
    spans.push(" ".into());
    spans
}

/// `text` with its whitespace runs (newlines too) made single spaces.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// How often the working spinner advances.
const SPIN_EVERY: Duration = Duration::from_millis(100);
/// How often the daemon hears you're at this TUI while you use it (`here`).
const HERE_EVERY: Duration = Duration::from_secs(15);

/// Whether `bytes` from the terminal are you, not a focus report (a window
/// changing hands).
fn is_you(bytes: &[u8]) -> bool {
    !matches!(bytes, b"\x1b[I" | b"\x1b[O")
}

/// Wide enough for the lists plus a preview of the selected session.
/// Rows the wheel scrolls a proposal's text by, a notch.
const WHEEL_ROWS: i32 = 3;
/// The most proposals shown at once; more scroll.
const PROPOSAL_ROWS: usize = 6;

impl App {
    fn draw_home(&self, frame: &mut ratatui::Frame, body: Rect, bar: Rect) {
        let t = self.settings.theme;
        let now = now_ms();
        let spin = (now / SPIN_EVERY.as_millis() as u64) as usize;
        frame.render_widget(
            Block::new().style(style::Style::new().bg(t.bg)),
            frame.area(),
        );

        // The notice line sits over the footer: a toast or what a key said, else a
        // faint rule. Never the hint line (rule 9).
        let tabs = u16::from(!self.page_tabs().is_empty());
        let [header, tab_row, main, notice_area] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(tabs),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(body);
        self.home_rows.borrow_mut().clear();
        let (left, places) = self.strip_line(header.width, now);
        for (from, to, section) in places {
            self.home_rows.borrow_mut().push((
                Rect::new(header.x + from, header.y, to - from, 1),
                Hit::Section(section),
            ));
        }
        // The strip is a bar on the panel color, not loose text (backlog #286).
        frame.render_widget(Block::new().style(style::Style::new().bg(t.panel)), header);
        frame.render_widget(Paragraph::new(left.clone()), header);
        if tabs > 0 {
            let (line, places) = self.tabs_line(tab_row.width);
            for (from, to, tab) in places {
                self.home_rows.borrow_mut().push((
                    Rect::new(tab_row.x + from, tab_row.y, to - from, 1).intersection(tab_row),
                    Hit::Tab(tab),
                ));
            }
            frame.render_widget(Paragraph::new(line), tab_row);
        }
        // On the right, the plan's quota and a newer release, each only where it
        // clears the counts on the left; the quota first, it's the one to act on.
        let notice = self
            .newer
            .as_ref()
            .filter(|_| self.settings.updates)
            .map(|newer| {
                vec![
                    format!(" ↑ {newer} ").fg(t.accent).bold(),
                    " valk upgrade ".fg(t.muted),
                ]
            });
        // The quota with its bars, then without them where they don't fit:
        // Claude's plan, then the others' (backlog #468).
        let quotas: Vec<Vec<Span>> = [true, false]
            .into_iter()
            .filter_map(|bars| {
                self.quota
                    .iter()
                    .map(|q| quota::line("claude", q, now, t, bars).spans)
                    .chain(
                        self.plans
                            .iter()
                            .map(|p| quota::line(&p.plan, &p.quota, now, t, bars).spans),
                    )
                    .reduce(|a, b| [a, b].concat())
            })
            .collect();
        let both = quotas.iter().filter_map(|quota| {
            notice
                .clone()
                .map(|notice| [quota.clone(), notice].concat())
        });
        // Then the host, what's running and the time, as far as there is room.
        let places = self.strip_places();
        let notices: Vec<Vec<Span>> = both
            .chain(quotas.iter().cloned())
            .chain(notice.clone())
            .collect();
        if let Some(right) = notices
            .iter()
            .flat_map(|n| places.iter().map(move |p| [n.clone(), p.clone()].concat()))
            .chain(places.iter().cloned())
            .chain([Vec::new()])
            .map(Line::from)
            .find(|right| left.width() + right.width() < header.width as usize)
        {
            frame.render_widget(Paragraph::new(right).right_aligned(), header);
        }

        // Each pane in a quiet frame, a column apart (backlog #286); the detail
        // draws its own.
        let (lists, split) = list_detail_areas(main);
        let preview = split.map(|(_, detail)| detail);
        self.home_cols.set(main.width);
        let inbox_area = lists;
        if self.narrow_detail() || (self.run.is_some() && preview.is_none()) {
            // Narrow: the selected session's detail, or the review run, is the
            // screen; Esc goes back.
            self.draw_preview(frame, inbox_area);
        } else {
            // No padding: the rows draw their own margin, the ▌ in it.
            let block = frame_block(self.inbox_title(), t).padding(Padding::ZERO);
            let inner = block.inner(inbox_area);
            frame.render_widget(block, inbox_area);
            self.draw_inbox(frame, inner, now, spin);
        }

        if let Some(area) = preview {
            self.draw_preview(frame, area);
            self.home_rows.borrow_mut().push((area, Hit::Preview));
        }
        if let Some(colors) = &t.rain {
            let inside = Margin::new(1, 1);
            let regions: Vec<Rect> = [Some(inbox_area), preview]
                .into_iter()
                .flatten()
                .filter(|r| r.height > 2)
                .map(|r| r.inner(inside))
                .collect();
            let screen = frame.area();
            // A pack's avatar takes the rows the rain may use, read before it falls.
            let avatar = avatar::of(t).and_then(|a| {
                let mut free: Vec<Vec<bool>> = regions
                    .iter()
                    .map(|r| rain::free_rows(frame.buffer_mut(), r.intersection(screen)))
                    .collect();
                let i = avatar::pick(&regions, &free)?;
                Some((a, regions[i].intersection(screen), free.swap_remove(i)))
            });
            rain::draw(frame.buffer_mut(), screen, &regions, now, colors);
            if let Some((a, region, free)) = avatar {
                let mood = self.avatar_mood();
                avatar::draw(frame.buffer_mut(), screen, (region, &free), now, t, a, mood);
            }
        }

        let (notice_line, toast_cols) = self.notice_line(notice_area.width);
        if let Some(cols) = toast_cols {
            self.home_rows.borrow_mut().push((
                Rect::new(notice_area.x, notice_area.y, cols, 1),
                Hit::Key(HomeKey::Toast),
            ));
        }
        frame.render_widget(Paragraph::new(notice_line), notice_area);

        let footer = match &self.renaming {
            Some((id, typed)) => {
                let keys = keysheet::Keys::typing("Rename")
                    .key("↩", "save")
                    .key("esc", "cancel");
                keysheet::say(&keys);
                rename_line(*id, typed, t)
            }
            None => keysheet::footer(&self.home_shown_keys(), bar, t),
        };
        frame.render_widget(
            Paragraph::new(footer).style(style::Style::new().bg(t.panel)),
            bar,
        );
        // Start agents over a dimmed home (rule 8), but not the notice row or
        // the footer: what a start said, and the dialog's keys, stay readable.
        if let Some(b) = &self.batch {
            let behind = Rect {
                height: body.height.saturating_sub(1),
                ..body
            };
            dim(frame, behind, t);
            b.draw(frame, t);
        }
    }

    /// The line over the footer: a toast for a few seconds, else what a key just
    /// said, else a faint rule. With how wide a toast is, for its click.
    fn notice_line(&self, width: u16) -> (Line<'static>, Option<u16>) {
        let t = self.settings.theme;
        if let Some(toast) = self.toast() {
            let spans = self.toast_line(toast);
            let cols = spans.iter().map(|s| s.width() as u16).sum();
            return (Line::from(spans), toast.proposal.map(|_| cols));
        }
        let said = if self.kill_armed.is_some() {
            let name = self
                .kill_armed
                .and_then(|id| self.sessions.iter().find(|s| s.id == id))
                .map_or(String::new(), |s| s.name.clone());
            format!("close {name}? x again closes it · any other key keeps it")
        } else {
            self.status.clone()
        };
        if said.is_empty() {
            // Why the supervisor offers the selected row's step, beside its keys.
            if let Some((_, _, step)) = self.offered() {
                let held = step.held.as_ref().map(|h| format!(" · {}", held_line(h)));
                let why = format!(" {}{} ", step.why, held.unwrap_or_default());
                return (Line::from(why.fg(t.muted).italic()), None);
            }
            return (Line::from("─".repeat(width as usize).fg(t.border)), None);
        }
        (Line::from(format!(" {said} ").fg(t.fg).bold()), None)
    }

    /// Home's keys: the selected row's, the one that does the most first, then the
    /// ones for getting around (spec: One key grammar).
    fn home_shown_keys(&self) -> keysheet::Keys {
        use keysheet::Keys;
        // The review run and Start agents have the keyboard while they're open.
        if let Some(run) = &self.run {
            return run.shown_keys();
        }
        if let Some(b) = &self.batch {
            return batch::shown_keys(b);
        }
        if self.composing() {
            return self.compose_shown_keys();
        }
        let name = |id: SessionId| {
            let s = self.sessions.iter().find(|s| s.id == id);
            s.map_or("this session".to_string(), |s| fit(&s.name, 28))
        };
        let (selected, asked) = self.selection();
        let mut keys = if let Some(id) = self.kill_armed {
            Keys::page(format!("On {}", name(id))).key("x", "close it: you pressed x once")
        } else if self.narrow_detail() {
            let on = selected.map_or("this session".into(), name);
            Keys::page(format!("On {on}"))
                .key("↩", "attach")
                .key("esc", "back to the list")
        } else if let Some((id, _, step)) = self.offered() {
            // For a conflict between agents, leaving it lets both run (#350).
            let leave = match self.offered_conflict() {
                Some(_) => "let both run",
                None => "leave it",
            };
            let mut keys = Keys::page(format!("On {}", name(id))).key("a", step.action.label());
            if let Some(alt) = step.alt {
                keys = keys.key("o", alt.label());
            }
            keys.key("d", leave).key("↩", "open")
        } else if let Some(d) = self.proposal() {
            let (yes, no) = if d.fresh.review.is_some() {
                ("still holds", "retire")
            } else if scoping(d).is_some() {
                ("scope it", "keep everywhere")
            } else {
                ("accept", "reject")
            };
            Keys::page(format!("On decision #{}", d.id))
                .key("a", yes)
                .key("d", no)
                .key("↩", "review all")
        } else {
            self.row_shown_keys()
        };
        if let (Some(_), false) = (selected, self.narrow_detail()) {
            let asks = asked.is_some_and(answerable);
            keys = keys
                .key_if(asks, "1-9", "answer")
                .key("x", "close")
                .key("r", "rename")
                .key_if(self.adoptable().is_some(), "A", "adopt")
                .key("f", "watch it, or stop")
                .key("< >", "move it up · down");
        }
        keys.group("On Home")
            .key("n", "new shell")
            .key("/", "type a task for an agent")
            .key("#", "find a backlog item")
            .key("tab", "next that needs you")
            .key("[ ]", "tabs")
            .moves()
            .sections()
    }

    /// The composer's keys while you type: letters are its text.
    fn compose_shown_keys(&self) -> keysheet::Keys {
        if self.composer.item_query().is_some() {
            let keys = keysheet::Keys::typing("Find a backlog item");
            let found = self.compose_found();
            return match found.get(self.composer.pick) {
                Some(f) => match f.what {
                    compose::Can::Start => keys.key("↩", format!("start {}", f.label)),
                    compose::Can::Open(..) => keys.key("↩", format!("open {}", f.label)),
                    _ => keys,
                },
                None => keys,
            }
            .key("↑ ↓", "pick")
            .key("esc", "back to text");
        }
        let task = self.composer.task();
        let lines = task.lines().filter(|l| !l.trim().is_empty()).count();
        let start = match lines {
            0 | 1 => "start".into(),
            n => format!("review and start {n}"),
        };
        keysheet::Keys::typing("New session")
            .key("↩", start)
            .key("alt ↩", "another line")
            .key("^f", "file it to the backlog")
            .key("#", "a backlog item")
            .key("tab", "change the repo")
            .key("shift-tab", "change the agent")
            .key("^t", "change the steering")
            .key("esc", "done, the draft stays")
    }

    /// The selected row's own keys, where it isn't a proposal or a supervisor's offer.
    fn row_shown_keys(&self) -> keysheet::Keys {
        use keysheet::Keys;
        let opens = |on: &str, does: &str| Keys::page(on).key("↩", does);
        match self.row() {
            Some(InboxRow::Compose) => {
                let ready = compose::ready(&self.items, &self.sessions, self.boot());
                let keys = Keys::page("On New session")
                    .key("/", "type a task for an agent")
                    .key("n", "new shell");
                match ready.first() {
                    Some(top) => keys.key("s", format!("start {}", compose::label(top))),
                    None => keys,
                }
            }
            Some(InboxRow::Move(i)) => {
                let m = &self.moves[i];
                let keys = opens("On this row", move_door_word(m));
                match move_verb(m) {
                    Some(verb) => keys.key("a", verb),
                    None => keys,
                }
            }
            Some(InboxRow::Decide) => opens("On what's to accept", "open"),
            Some(InboxRow::Job(_)) => Keys::page("On this job")
                .key("a", "approve")
                .key("↩", "edit")
                .key("d", "reject"),
            Some(InboxRow::Orchestrator) => opens("On the orchestrator", "start the orchestrator"),
            Some(InboxRow::Filed) => opens("On what agents filed", "triage"),
            Some(InboxRow::Failed(_)) => opens("On this report", "open report"),
            Some(InboxRow::Disk) => opens("On the disk", "free space"),
            Some(InboxRow::Doctor) => Keys::page("On this row").key("d", "hide"),
            // Nothing to press: they go once there's room.
            Some(InboxRow::Memory) | None => Keys::default(),
            Some(InboxRow::Far(i, _)) => {
                let name = self.far.hosts[i].name();
                opens(&format!("On {name}"), &format!("answer on {name}"))
            }
            Some(_) => {
                let (selected, _) = self.selection();
                let s = selected.and_then(|id| self.sessions.iter().find(|s| s.id == id));
                let on = s.map_or("this row".into(), |s| fit(&s.name, 28));
                let keys = Keys::page(format!("On {on}"));
                match self.close_offer() {
                    Some((_, CloseOut::Clear)) => {
                        keys.key("x", "close, all clear").key("↩", "open")
                    }
                    Some((_, CloseOut::Left { next, back, .. })) => {
                        let mut keys = keys;
                        if let Some(n) = next {
                            keys = keys.key("a", format!("continue #{n}"));
                        }
                        keys.key_if(back.is_some(), "B", "return to backlog")
                            .key("↩", "open")
                            .key("x", "close anyway")
                    }
                    None => keys.key("↩", "open"),
                }
            }
        }
    }

    /// Under 100 columns the composer is in the list, not a pane of its own.
    fn compose_inline(&self) -> bool {
        self.home_cols.get() < 100
    }

    /// The composer's lines in the Inbox list: "+ New session" beside a pane,
    /// else the band itself, its defaults and any `#` matches.
    fn compose_row_lines(&self, width: usize) -> Vec<Line<'static>> {
        let t = self.settings.theme;
        if !self.compose_inline() {
            let name = " + New session";
            let pad = width.saturating_sub(name.chars().count() + 4);
            // The first cell is the cursor's (`▌`), as on every row.
            return vec![Line::from(vec![
                " ".into(),
                "+ ".fg(t.accent).bold(),
                "New session".fg(t.fg).bold(),
                " ".repeat(pad).into(),
                "n".fg(t.muted),
            ])];
        }
        let selected = self.row() == Some(InboxRow::Compose);
        let mut lines = compose::band(&self.composer, width, 3, selected, t);
        lines.extend(self.compose_under(width));
        lines
    }

    /// Under the band: the defaults and what changes them, then the `#` matches.
    fn compose_under(&self, width: usize) -> Vec<Line<'static>> {
        let t = self.settings.theme;
        if self.composer.item_query().is_some() && self.composing() {
            return compose::match_lines(&self.compose_found(), self.composer.pick, width, t);
        }
        let (_, d) = self.compose_defaults();
        let mut spans = vec!["   ".into()];
        let profile = self.folder_profile(&compose::folder(&d));
        spans.extend(compose::defaults_line(&d, profile, t));
        let used: usize = spans.iter().map(|s| s.width()).sum();
        // As much of what changes them as fits, `^t` first to go.
        let keys = if self.composing() {
            [
                "   tab repo · shift-tab agent · ^t steering",
                "   tab repo · shift-tab agent",
                "   tab change",
            ]
            .into_iter()
            .find(|k| used + k.chars().count() < width)
        } else {
            Some("   tab change")
        };
        if let Some(keys) = keys {
            spans.push(keys.fg(t.muted));
        }
        vec![Line::from(spans)]
    }

    /// The pane beside the list on the composer: what's next, the band, the
    /// ready items `s` starts, and the supervisor on the last line.
    fn draw_composer(&self, frame: &mut ratatui::Frame, area: Rect) {
        let t = self.settings.theme;
        let now = now_ms();
        let area = area.inner(Margin::new(2, 0));
        let width = area.width as usize;
        let need = self.need_you();
        let mut lines = vec![
            Line::default(),
            Line::default(),
            Line::from("What's next?".fg(t.fg).bold()),
            Line::from(
                if need == 0 {
                    "Nothing needs you. Start an agent, or pick up the backlog.".to_owned()
                } else {
                    format!("{need} wait on you: tab goes to them. Or start something new.")
                }
                .fg(t.muted),
            ),
            Line::default(),
        ];
        lines.extend(compose::band(&self.composer, width, 4, true, t));
        lines.extend(self.compose_under(width));
        let ready = compose::ready(&self.items, &self.sessions, self.boot());
        let open = self
            .items
            .iter()
            .filter(|i| i.status == valkyrie_proto::ItemStatus::Open)
            .count();
        lines.extend([Line::default(), Line::default()]);
        let head = "Ready in the backlog";
        let count = format!("{open} in Backlog");
        lines.push(Line::from(vec![
            head.fg(t.fg).bold(),
            " ".repeat(width.saturating_sub(head.len() + count.len()))
                .into(),
            count.fg(t.muted),
        ]));
        lines.push(Line::default());
        if ready.is_empty() {
            lines.push(Line::from("nothing ready: b opens the backlog".fg(t.muted)));
        }
        for (i, item) in ready.iter().take(5).enumerate() {
            let key = if i == 0 { "s  " } else { "   " };
            let label = pad(&fit(&compose::label(item), 9), 10);
            let facts = format!("{:<8}{}", item.kind.as_str(), item.priority.as_str());
            let room = width.saturating_sub(3 + 10 + facts.len() + 2).max(8);
            lines.push(Line::from(vec![
                key.fg(t.accent).bold(),
                label.fg(t.muted),
                pad(&fit(&item.title, room), room).fg(t.fg),
                "  ".into(),
                facts.fg(t.muted),
            ]));
        }
        let [body, foot] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(2)]).areas(area);
        frame.render_widget(Paragraph::new(lines), body);
        if let Some(g) = &self.glance {
            let line = if !g.on {
                "◦ supervisor off".to_owned()
            } else {
                let mut said = format!(
                    "◦ supervisor on {} PR{}",
                    g.watching,
                    if g.watching == 1 { "" } else { "s" }
                );
                if let Some(last) = &g.last {
                    said.push_str(&format!(" · {} {}", last.said, age(last.at * 1000, now)));
                }
                said
            };
            frame.render_widget(
                Paragraph::new(Line::from(fit(&line, width).fg(t.muted))),
                foot,
            );
        }
    }

    /// The Inbox: Needs you, then Sessions: every session in tab order (spec:
    /// Inbox, backlog #342, #387). A group shows only while it has rows; its name and
    /// count head it (Needs you's in its state's mark and color), then a hairline
    /// to the frame (backlog #286). `area` is inside the frame.
    fn draw_inbox(&self, frame: &mut ratatui::Frame, area: Rect, now: u64, spin: usize) {
        let t = self.settings.theme;
        let listed = self.nested();
        let inner = area;

        let rows = self.inbox_rows();
        let quiet = |r: &InboxRow| matches!(r, InboxRow::Compose | InboxRow::Orchestrator);
        if rows.iter().all(quiet) {
            let calm = if t.rain.is_some() {
                Line::from(vec![
                    "> ".fg(t.accent).bold(),
                    "all clear".fg(t.fg).bold(),
                    format!(" · nothing needs you{} ", self.unheard()).fg(t.muted),
                    rain::cursor(now).fg(t.accent),
                ])
            } else {
                Line::from(vec![
                    "✓ ".fg(t.done).bold(),
                    "all clear".fg(t.fg).bold(),
                    format!("  ·  nothing needs you{}", self.unheard()).fg(t.muted),
                ])
            }
            .centered();
            // Nothing running at all: most likely someone new, so say where to learn.
            let lines = vec![
                calm,
                Line::default(),
                Line::from(vec![
                    "new here? ".fg(t.muted),
                    "press ".fg(t.muted),
                    "? ?".fg(t.accent).bold(),
                    " then ".fg(t.muted),
                    "t".fg(t.accent).bold(),
                    " for the tutor".fg(t.muted),
                ])
                .centered(),
            ];
            let mut start = self.compose_row_lines(inner.width as usize);
            let composer = start.len() as u16;
            // Nothing runs, so neither does the orchestrator.
            start.push(orchestrator_row(inner.width as usize, t));
            let [_, head, _, band, row] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(lines.len() as u16),
                Constraint::Length(1),
                Constraint::Length(composer),
                Constraint::Length(1),
            ])
            .areas(inner);
            if self.row() == Some(InboxRow::Orchestrator)
                && let Some(line) = start.last_mut()
            {
                *line = picked_row(std::mem::take(line), t);
            }
            self.home_rows
                .borrow_mut()
                .extend([(band, Hit::Row(0)), (row, Hit::Row(1))]);
            frame.render_widget(Paragraph::new(lines), head);
            frame.render_widget(Paragraph::new(start), band.union(row));
            return;
        }

        // Each drawn line, and the selection row it is (none for labels).
        let width = inner.width as usize;
        let mut lines: Vec<(Option<usize>, Line<'static>)> = Vec::new();
        let label = |lines: &mut Vec<(Option<usize>, Line<'static>)>, name: &str, n: usize| {
            if !lines.is_empty() {
                lines.push((None, Line::default()));
            }
            // Color means state (rule 4): Needs you's, on its mark and name.
            // Sessions holds every state, so it has neither.
            let (mark, color) = match name {
                "Needs you" => ("● ", t.needs),
                _ => ("", t.muted),
            };
            let head = format!(" {mark}{name} {n} ");
            let rule = width.saturating_sub(head.chars().count() + 1);
            lines.push((
                None,
                Line::from(vec![
                    format!(" {mark}{name} ").fg(color).bold(),
                    n.to_string().fg(t.dim()),
                    " ".into(),
                    "─".repeat(rule).fg(t.border),
                ]),
            ));
        };
        if self.need_you() == 0 {
            lines.push((
                None,
                Line::from(vec![
                    " ✓ ".fg(t.done).bold(),
                    format!("nothing needs you{}", self.unheard()).fg(t.muted),
                ]),
            ));
        } else {
            label(&mut lines, "Needs you", self.need_you());
        }
        // A session's row has its item's stage in a column before the age (backlog
        // #751); with no session on an item, there's no column.
        let stages = self.stages();
        let column = if stages.is_empty() { 0 } else { STAGE_CELLS };
        let staged = |id: SessionId, mut line: Line<'static>| {
            if column > 0 {
                let age = line.spans.len() - 1;
                line.spans.insert(age, stage_cells(stages.get(&id), t));
            }
            line
        };
        for (i, row) in rows.iter().enumerate() {
            let line = match *row {
                // Its own lines, apart from what waits above.
                InboxRow::Compose => {
                    lines.push((None, Line::default()));
                    let band = self.compose_row_lines(width);
                    lines.extend(band.into_iter().map(|line| (Some(i), line)));
                    continue;
                }
                InboxRow::Orchestrator => orchestrator_row(width, t),
                InboxRow::Queue(q) => {
                    let id = self.queue[q].session;
                    let (tab, room) = (self.tab_of(id), width.saturating_sub(column));
                    staged(
                        id,
                        inbox_queue_row(None, &self.queue[q], tab, now, spin, room, t),
                    )
                }
                InboxRow::Move(m) => move_row(None, &self.moves[m], now, width, t),
                InboxRow::Decide => decide_row(None, &self.proposals, now, width, t),
                InboxRow::Job(id) => {
                    let p = self.job_proposals.iter().find(|p| p.id == id);
                    p.map_or_else(Line::default, |p| job_row(None, p, now, width, t))
                }
                InboxRow::Failed(id) => {
                    let r = self.reports.iter().find(|r| r.id == id);
                    r.map_or_else(Line::default, |r| failed_row(None, r, now, width, t))
                }
                InboxRow::Filed => filed_row(None, &self.filed(), now, width, t),
                InboxRow::Disk => disk_row(None, &self.disk, width, t),
                InboxRow::Doctor => doctor_row(&self.doctor, width, t),
                InboxRow::Memory => memory_row(None, self.low_memory.as_ref(), now, width, t),
                InboxRow::Far(h, row) => {
                    let h = &self.far.hosts[h];
                    h.needs.line(row, h.name(), now, spin, width, t)
                }
                InboxRow::Report(id) => {
                    // The group's label before its first row: beside Needs
                    // you, never under it (backlog #450).
                    if i == 0 || !matches!(rows[i - 1], InboxRow::Report(_)) {
                        label(&mut lines, "Reports", self.unread_reports().count());
                    }
                    let r = self.reports.iter().find(|r| r.id == id).expect("listed");
                    reports::row(r, false, now, width, t)
                }
                InboxRow::Session(id) => {
                    let &(s, depth) = listed.iter().find(|(s, _)| s.id == id).expect("listed");
                    // The group's label before its first row.
                    if i == 0 || !matches!(rows[i - 1], InboxRow::Session(_)) {
                        label(&mut lines, "Sessions", listed.len());
                    }
                    let step = "  ".repeat(depth.min(MAX_INDENT));
                    let room = width.saturating_sub(step.len() + column);
                    let row = inbox_session_row(s, self.tab_of(id), now, spin, room, t);
                    let mut line = staged(id, row);
                    // After the gutter and the tab number, which keep their column.
                    line.spans.insert(2, step.into());
                    line
                }
            };
            lines.push((Some(i), line));
        }

        // Keep the cursor's row in sight.
        let height = inner.height as usize;
        let at = lines
            .iter()
            .rposition(|(row, _)| *row == Some(self.selected));
        let offset = match at {
            Some(at) if at + 1 > height => at + 1 - height,
            _ => 0,
        };
        let mut hits = self.home_rows.borrow_mut();
        let shown: Vec<Line> = lines
            .into_iter()
            .skip(offset)
            .take(height)
            .enumerate()
            .map(|(y, (row, line))| {
                let Some(row) = row else { return line };
                let rect = Rect::new(inner.x, inner.y + y as u16, inner.width, 1);
                hits.push((rect, Hit::Row(row)));
                // The composer in the list draws its own selection: a band.
                if rows[row] == InboxRow::Compose && self.compose_inline() {
                    return line;
                }
                if row == self.selected {
                    picked_row(line, t)
                } else {
                    line
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(shown), inner);
    }

    /// Takes the install's findings off home until there's another.
    fn hide_findings(&mut self) {
        let Some(said) = self.said.clone() else {
            return;
        };
        let client = self.client.clone();
        tokio::spawn(async move {
            let line = match client.hide_findings().await {
                Ok(()) => {
                    "hidden until something else turns up; `valk doctor` still says it".into()
                }
                Err(e) => format!("couldn't hide it: {e:#}"),
            };
            let _ = said.send(line);
        });
    }

    /// Deletes the idle build output of every worktree, off the draw loop: it
    /// can take a while with tens of gigabytes. Says what it freed.
    fn free_disk(&mut self) {
        let Some(said) = self.said.clone() else {
            return;
        };
        let client = self.client.clone();
        self.say("deleting idle build output…".into());
        tokio::spawn(async move {
            let line = match client.free_disk().await {
                Ok(text) => text,
                Err(e) => format!("couldn't free space: {e:#}"),
            };
            let _ = said.send(line);
        });
    }

    /// The selected session: its full summary, then the bottom of its screen.
    fn draw_preview(&self, frame: &mut ratatui::Frame, area: Rect) {
        let t = self.settings.theme;
        if let Some(run) = &self.run {
            return run.draw(frame, area, t);
        }
        if self.row() == Some(InboxRow::Compose) {
            let block = frame_block(
                Line::from(vec![
                    " + ".fg(t.accent).bold(),
                    "New session ".fg(t.fg).bold(),
                ]),
                t,
            );
            let inner = block.inner(area);
            frame.render_widget(block, area);
            return self.draw_composer(frame, inner);
        }
        if self.row() == Some(InboxRow::Orchestrator) {
            let block = frame_block(Line::from(" orchestrator ".fg(t.fg).bold()), t);
            let inner = block.inner(area);
            frame.render_widget(block, area);
            let lines = vec![
                Line::from("One agent that oversees all your sessions.".fg(t.fg)),
                Line::default(),
                Line::from(
                    "It sees what every agent is doing, in every repository, says who is stuck, and prompts the idle ones when you tell it to. It never types into one that's working or waiting on you, and merging, shipping and accepting stay yours."
                        .fg(t.secondary()),
                ),
                Line::default(),
                Line::from("It costs tokens only while you talk to it. Claude only, for now.".fg(t.muted)),
                Line::default(),
                Line::from("↩ start it · O from any row on Home".fg(t.muted)),
            ];
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
            return;
        }
        if let Some(d) = self.proposal() {
            let title = Line::from(vec![
                " ■ ".fg(t.accent).bold(),
                d.title.clone().fg(t.fg).bold(),
                format!(" #{} ", d.id).fg(t.muted),
            ]);
            let lines = vec![Line::from(
                format!(
                    "{}  ·  {} · {}{}",
                    d.kind.as_str(),
                    proposer(d),
                    scope_name(&d.project, short_path),
                    d.supersedes
                        .map(|n| format!(" · replaces #{n}"))
                        .unwrap_or_default()
                )
                .fg(t.muted),
            )];
            let block = frame_block(title, t);
            let inner = block.inner(area);
            frame.render_widget(block, area);
            self.draw_proposal_text(frame, inner, d, lines);
            return;
        }
        if let Some(InboxRow::Far(h, row)) = self.row() {
            let host = &self.far.hosts[h];
            let (title, mut lines) = host.needs.detail(row, t);
            let name = host.name();
            lines.push(Line::default());
            lines.push(Line::from(
                format!("↩ answer it on {name}, over valk --remote").fg(t.muted),
            ));
            let title = Line::from(vec![
                format!(" {title} ").fg(t.fg).bold(),
                format!("on {name} ").fg(t.muted),
            ]);
            let block = frame_block(title, t);
            let inner = block.inner(area);
            frame.render_widget(block, area);
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
            return;
        }
        if let (Some(InboxRow::Memory), Some(low)) = (self.row(), &self.low_memory) {
            let block = frame_block(Line::from(format!(" {} ", low.title()).fg(t.fg).bold()), t);
            let inner = block.inner(area);
            frame.render_widget(block, area);
            let lines = memory_lines(low, t);
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
            return;
        }
        if let Some(row @ (InboxRow::Filed | InboxRow::Disk | InboxRow::Doctor)) = self.row() {
            let (title, mut lines, key) = match row {
                InboxRow::Disk => (
                    "disk low",
                    disk_lines(&self.disk, t),
                    "↩ delete every worktree's target/ nothing built in for an hour",
                ),
                InboxRow::Doctor => (
                    "install needs a look",
                    doctor_lines(&self.doctor, t),
                    "`valk doctor` in a shell looks again · d hides this until there's more",
                ),
                _ => (
                    "filed by agents, not accepted yet",
                    filed_lines(&self.filed(), t),
                    "↩ triage in the backlog",
                ),
            };
            lines.push(Line::default());
            lines.push(key.fg(t.muted).into());
            let block = frame_block(Line::from(format!(" {title} ").fg(t.fg).bold()), t);
            let inner = block.inner(area);
            frame.render_widget(block, area);
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
            return;
        }
        if let Some(InboxRow::Failed(id)) = self.row()
            && let Some(r) = self.reports.iter().find(|r| r.id == id)
        {
            let mut lines = reports::failed_lines(r, t);
            lines.push(Line::default());
            lines.push(Line::from(
                "↩ open the report · it waits here until you open it or the job's next run ends"
                    .fg(t.muted),
            ));
            let title = format!(" {} failed ", r.job);
            let block = frame_block(Line::from(title.fg(t.fg).bold()), t);
            let inner = block.inner(area);
            frame.render_widget(block, area);
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
            return;
        }
        if let Some(InboxRow::Job(id)) = self.row()
            && let Some(p) = self.job_proposals.iter().find(|p| p.id == id)
        {
            let mut lines = job_proposals::lines(p, t);
            lines.push(Line::from(
                "a approve · ↩ edit, then approve · d reject".fg(t.muted),
            ));
            let title = format!(" {} ", job_proposals::title(p));
            let block = frame_block(Line::from(title.fg(t.fg).bold()), t);
            let inner = block.inner(area);
            frame.render_widget(block, area);
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
            return;
        }
        if let Some(InboxRow::Move(i)) = self.row() {
            let m = &self.moves[i];
            let mut lines = move_lines(m, t);
            lines.push(Line::default());
            let mut keys = format!("↩ {}", move_door_word(m));
            if let Some(verb) = move_verb(m) {
                keys.push_str(&format!(" · a {verb}"));
            }
            lines.push(Line::from(keys.fg(t.muted)));
            let block = frame_block(Line::from(" your move ".fg(t.fg).bold()), t);
            let inner = block.inner(area);
            frame.render_widget(block, area);
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
            return;
        }
        let (selected, _) = self.selection();
        let session = selected.and_then(|id| self.sessions.iter().find(|s| s.id == id));
        let Some(session) = session else {
            return;
        };
        self.draw_session_preview(frame, area, session, false);
    }

    /// The most rows of each side's version a conflict shows in a detail.
    const CONFLICT_ROWS: usize = 8;

    /// Two agents' versions of the lines they conflict on, side by side (backlog
    /// #350): the owner's on the left. Text only, no box: a rule between them.
    fn conflict_lines(c: &valkyrie_proto::Conflict, width: usize, t: &Theme) -> Vec<Line<'static>> {
        let col = width.saturating_sub(3) / 2;
        let mut lines = vec![Line::from(vec![
            "conflict in ".fg(t.muted),
            fit(&c.file, width.saturating_sub(12)).fg(t.fg).bold(),
        ])];
        let [Some(a), Some(b)] = [c.sides.first(), c.sides.get(1)] else {
            return lines;
        };
        let head = |s: &valkyrie_proto::ConflictSide| {
            let owns = if s.session == c.owner {
                " · owner"
            } else {
                ""
            };
            let at = if s.lines.is_empty() {
                String::new()
            } else {
                format!(" · {}", s.lines)
            };
            format!("#{} {}{owns}{at}", s.session, s.name)
        };
        let row = |l: String, r: String, style: fn(String, &Theme) -> Span<'static>| {
            Line::from(vec![
                style(pad(&fit(&l, col), col), t),
                " │ ".fg(t.border),
                style(fit(&r, col), t),
            ])
        };
        lines.push(row(head(a), head(b), |s, t| s.fg(t.muted)));
        let text = |s: &valkyrie_proto::ConflictSide| -> Vec<String> {
            if s.text.is_empty() {
                return vec!["(removed, or not kept)".into()];
            }
            s.text.lines().map(|l| l.replace('\t', "    ")).collect()
        };
        let (left, right) = (text(a), text(b));
        let n = left.len().max(right.len());
        for i in 0..n.min(Self::CONFLICT_ROWS) {
            let at = |v: &[String]| v.get(i).cloned().unwrap_or_default();
            lines.push(row(at(&left), at(&right), |s, t| s.fg(t.fg)));
        }
        if n > Self::CONFLICT_ROWS {
            lines.push(Line::from(
                format!("  +{} more lines", n - Self::CONFLICT_ROWS).fg(t.muted),
            ));
        }
        lines
    }

    /// The most rows of a session's work its detail lists before `+N more`.
    const WORK_ROWS: usize = 5;

    /// A session's work in its detail (backlog #346): the item it's on and its
    /// state, the parent it's a piece of, then each required and related item with
    /// its state, and what's left. Kinds are words; only states are colored.
    fn work_lines(&self, id: SessionId, width: usize) -> Vec<Line<'static>> {
        let t = self.settings.theme;
        let boot = self.boot();
        let work = valkyrie_proto::session_work(&self.items, boot, id);
        if work.is_empty() {
            return Vec::new();
        }
        let flags = self.flag_reasons();
        let seen = backlog::seen(&self.items, &self.sessions, boot, &flags);
        let state = |i: &Item| backlog::work_state(i, &seen, t);
        let mut lines = Vec::new();
        if let Some(item) = work.item {
            let (word, color) = state(item);
            let lead = format!("#{} ", item.number);
            let tail = format!(" · {word}");
            let room = width.saturating_sub(lead.width() + tail.width());
            lines.push(Line::from(vec![
                lead.fg(t.muted),
                fit(&item.title, room).fg(t.fg).bold(),
                tail.fg(color),
            ]));
        }
        let asks = self.queue.iter().find(|q| q.session == id);
        lines.extend(asks.and_then(|q| holding_line(q.holds, t)));
        if let Some(parent) = work.parent {
            let (done, of) = parent.progress(&self.items);
            let lead = format!("part of #{} ", parent.number);
            let tail = format!(" · {done} of {of} done");
            let room = width.saturating_sub(lead.width() + tail.width());
            lines.push(Line::from(vec![
                lead.fg(t.muted),
                fit(&parent.title, room).fg(t.secondary()),
                tail.fg(t.muted),
            ]));
        }
        let more = work.rows.len().saturating_sub(Self::WORK_ROWS);
        let shown = if more > 0 {
            Self::WORK_ROWS - 1
        } else {
            work.rows.len()
        };
        for (role, item) in &work.rows[..shown] {
            let (word, color) = state(item);
            let mark = if item.closed() { "✓" } else { "·" };
            let lead = format!("  {mark} #{:<4} {:<9}", item.number, role.as_str());
            let tail = format!("  {word}");
            let room = width.saturating_sub(lead.width() + tail.width());
            let title = fit(&item.title, room);
            lines.push(Line::from(vec![
                lead.fg(t.muted),
                if item.closed() {
                    title.fg(t.muted)
                } else {
                    title.fg(t.fg)
                },
                tail.fg(color),
            ]));
        }
        if more > 0 {
            lines.push(Line::from(
                format!("  +{} more in the backlog", work.rows.len() - shown).fg(t.muted),
            ));
        }
        let left = work.left();
        let tally = work.tally();
        lines.push(Line::from(
            if left == 0 && work.item.is_none_or(|i| i.closed()) {
                tally.fg(t.done).bold()
            } else {
                tally.fg(t.secondary())
            },
        ));
        lines
    }

    /// A session's state, full summary, then the bottom of its screen, in a panel.
    fn draw_session_preview(
        &self,
        frame: &mut ratatui::Frame,
        area: Rect,
        session: &SessionInfo,
        focused: bool,
    ) {
        let t = self.settings.theme;
        let name = session.name.clone().fg(t.fg).bold();
        let name = if session.auto_name {
            name.italic()
        } else {
            name
        };
        let title = Line::from(vec![
            " ▸ ".fg(t.accent).bold(),
            name,
            format!(" #{} ", session.id).fg(t.muted),
        ]);
        // The accent panel over a session, where it's a dialog; at home, a quiet frame.
        let block = if focused {
            panel(title, t, true)
        } else {
            frame_block(title, t)
        };
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let status = &session.status;
        let stand = session.stands();
        let color = t.stand(stand);
        let mut head = vec![Line::from(vec![
            format!(
                "{} {}",
                stand_icon(stand, 0),
                stand_word(stand, status.state)
            )
            .fg(color)
            .bold(),
            format!("  {}  ·  {}", where_from(session), short_path(&session.cwd)).fg(t.muted),
        ])];
        if let Some(summary) = &status.summary {
            head.push(Line::from(summary.clone().fg(t.fg)));
        }
        let summary_room = u16::from(status.summary.is_some()); // room to wrap
        // A conflict with another agent it waits on you for: both versions.
        let conflict = self
            .queue
            .iter()
            .find(|q| q.session == session.id)
            .and_then(|q| q.flag.as_ref()?.conflict.as_ref());
        if let Some(c) = conflict {
            head.push(Line::default());
            head.extend(Self::conflict_lines(c, inner.width as usize, t));
        }
        // What's left of its work (backlog #346), under a gap, when it has any.
        let work = self.work_lines(session.id, inner.width as usize);
        if !work.is_empty() {
            head.push(Line::default());
            head.extend(work);
        }
        let head_height = head.len() as u16 + 1 + summary_room; // a gap
        let [top, screen] =
            Layout::vertical([Constraint::Length(head_height), Constraint::Fill(1)]).areas(inner);
        frame.render_widget(Paragraph::new(head).wrap(Wrap { trim: true }), top);

        // The screen sits in a recessed inset, out to the frame's padding, so an
        // agent's own prompt reads as its screen and not as more of ours.
        let surface = if focused { t.panel } else { t.bg };
        let inset = Rect {
            x: screen.x.saturating_sub(1).max(area.x + 1),
            width: (screen.width + 2).min(area.width.saturating_sub(2)),
            ..screen
        };
        if inset.height == 0 {
            return;
        }
        let bg = t.recessed(surface);
        frame.render_widget(Block::new().style(style::Style::new().bg(bg)), inset);
        let [label, screen] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(Rect {
                x: inset.x + 1,
                width: inset.width.saturating_sub(2),
                ..inset
            });

        let text = match &self.preview {
            Some((id, text)) if *id == session.id => text.as_str(),
            _ => "",
        };
        let lines: Vec<&str> = text.lines().collect();
        let end = lines
            .iter()
            .rposition(|l| !l.trim().is_empty())
            .map_or(0, |i| i + 1);
        let start = end.saturating_sub(screen.height as usize);
        let shown = end - start;
        let mut left = vec![
            "screen".fg(t.dim()).bold(),
            if session.exited.is_some() {
                " · ended".fg(t.muted)
            } else {
                " · live".fg(t.muted)
            },
        ];
        if shown > 0 {
            left.push(
                format!(" · last {shown} line{}", if shown == 1 { "" } else { "s" }).fg(t.muted),
            );
        }
        frame.render_widget(Paragraph::new(Line::from(left)), label);
        // At home Enter attaches; the peek says what a click does itself.
        if !focused {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    "↩".fg(t.accent).bold(),
                    " attach".fg(t.muted),
                ]))
                .alignment(ratatui::layout::Alignment::Right),
                label,
            );
        }
        let body: Vec<Line> = lines[start..end]
            .iter()
            .map(|l| Line::from(l.to_string().fg(t.muted)))
            .collect();
        frame.render_widget(Paragraph::new(body), screen);
    }
}

impl App {
    /// A look at the tab the mouse rests on, over the attached session, next to
    /// that tab, saying what a click does.
    fn draw_peek(
        &self,
        frame: &mut ratatui::Frame,
        main: Rect,
        strip: Option<Rect>,
        session: &SessionInfo,
    ) {
        let width = (main.width * 3 / 5).max(PEEK_MIN_WIDTH).min(main.width);
        let height = (main.height / 2).max(PEEK_MIN_HEIGHT).min(main.height);
        let tab = strip.and_then(|strip| {
            let layout = self.tab_layout(strip);
            let tab = layout
                .tabs
                .iter()
                .find(|&&(i, _)| Some(i) == self.peek_tab());
            tab.map(|&(_, r)| r)
        });
        let (x, y) = match (self.settings.tab_side, tab) {
            (TabSide::Top, Some(r)) => (r.x.min(main.right() - width), main.y),
            // Beside the strip, which an open rail lays over the session.
            (TabSide::Left, Some(r)) => (r.right() + 1, r.y.min(main.bottom() - height)),
            (TabSide::Right, Some(r)) => (
                r.x.saturating_sub(width + 1).min(main.right() - width),
                r.y.min(main.bottom() - height),
            ),
            _ => (main.x, main.y),
        };
        let rect = Rect::new(x.max(main.x), y.max(main.y), width, height).intersection(main);
        frame.render_widget(ratatui::widgets::Clear, rect);
        self.draw_session_preview(frame, rect, session, true);
        if rect.height < 3 {
            return;
        }
        let t = self.settings.theme;
        let keys = [("click", "switch"), ("right-click", "rename · close")];
        let hints = Line::from(
            keys.iter()
                .flat_map(|(key, what)| {
                    [
                        format!(" {key} ").fg(t.accent).bold(),
                        format!("{what} ").fg(t.muted),
                    ]
                })
                .collect::<Vec<_>>(),
        );
        let bottom = Rect::new(
            rect.x + 1,
            rect.bottom() - 1,
            rect.width.saturating_sub(2),
            1,
        );
        frame.render_widget(Paragraph::new(hints.centered()), bottom);
    }

    /// The decisions to review, over the attached session: the list, then the one
    /// under the cursor in full.
    fn draw_reviews(&self, frame: &mut ratatui::Frame, area: Rect, cursor: usize) {
        let t = self.settings.theme;
        let Some(d) = self.proposals.get(cursor) else {
            return;
        };
        let rows = self.proposals.len().min(PROPOSAL_ROWS) as u16;
        let width = area.width.min(REVIEWS_MAX_WIDTH);
        let height = (rows + REVIEWS_BODY_ROWS + 3).min(area.height);
        let rect = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let title = Line::from(vec![
            " ■ ".fg(t.accent).bold(),
            "decisions to review ".fg(t.fg).bold(),
            format!("{} ", self.proposals.len()).fg(t.muted),
        ]);
        let (yes, no) = if d.fresh.review.is_some() {
            ("still holds", "retire")
        } else if scoping(d).is_some() {
            ("scope it", "keep everywhere")
        } else {
            ("accept", "reject")
        };
        let keys = keysheet::Keys::dialog(format!("On decision #{}", d.id))
            .key("a", yes)
            .key("d", no)
            .moves()
            .key("pgup pgdn", "scroll")
            .key("esc", "back");
        let block = keysheet::on_border(panel(title, t, true), &keys, rect, t);
        let inner = block.inner(rect);
        frame.render_widget(ratatui::widgets::Clear, rect);
        frame.render_widget(block, rect);

        let [list, rule, body] = Layout::vertical([
            Constraint::Length(rows),
            Constraint::Length(1),
            Constraint::Fill(1),
        ])
        .areas(inner);
        let mut state = TableState::default().with_selected(Some(cursor));
        frame.render_stateful_widget(
            proposal_table(self.proposals.iter().map(|d| proposal_row(d, t)), t),
            list,
            &mut state,
        );
        frame.render_widget(
            Paragraph::new("─".repeat(rule.width as usize).fg(t.border)),
            rule,
        );
        let mut lines = vec![Line::from(
            format!(
                "{}  ·  {} · {}",
                d.kind.as_str(),
                proposer(d),
                scope_name(&d.project, short_path)
            )
            .fg(t.muted),
        )];
        if let Some(why) = &d.fresh.review {
            lines.push(Line::from(
                format!("may be out of date: {why}").fg(t.accent),
            ));
        } else if let Some(scope) = scoping(d) {
            lines.push(Line::from(
                format!(
                    "scope it to {}? agents get it when they open these",
                    scope.join(", ")
                )
                .fg(t.accent),
            ));
        } else if !d.scope.is_empty() {
            // Accepting it takes its scope too, so that's shown before you do.
            lines.push(Line::from(
                format!("applies to {}", d.scope.join(", ")).fg(t.muted),
            ));
        }
        self.draw_proposal_text(frame, body, d, lines);
    }
}

/// Where a proposal's text is scrolled to (`App::proposal_scroll`).
#[derive(Clone, Copy, Default)]
struct ProposalScroll {
    /// Its project (hashed, to stay `Copy`), id and version; another resets it.
    whose: Option<(u64, u32, u64)>,
    top: u16,
    rows: u16,
    /// Where the text was drawn, so the wheel knows when it is over it.
    area: Rect,
}

fn fnv_path(path: &std::path::Path) -> u64 {
    path.as_os_str()
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf29ce484222325, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
        })
}

/// A peek's smallest size, when the session leaves room for it.
const PEEK_MIN_WIDTH: u16 = 50;
const PEEK_MIN_HEIGHT: u16 = 12;
/// The decisions list over a session: its widest, and the rows for the body.
const REVIEWS_MAX_WIDTH: u16 = 100;
const REVIEWS_BODY_ROWS: u16 = 8;
/// Shorter terminals leave the session every row.
const TABS_MIN_ROWS: u16 = 12;
/// The column of tabs beside the session: the widest tab, its rule and a margin.
const SIDE_WIDTH: u16 = TAB_MAX + 2;
/// The column of minimal tabs: a short name, its icon and number. Beside the
/// session only on top; at the side it is the rail, open.
const MINIMAL_SIDE_WIDTH: u16 = 18;
/// The rail, shut: each tab's number and icon, and the rule.
const RAIL_WIDTH: u16 = 6;
/// Narrower terminals leave the session every column.
const SIDE_MIN_COLS: u16 = 70;
/// A tab's width bounds, padding included; a minimal tab can be narrower.
const TAB_MIN: u16 = 10;
const MINIMAL_TAB_MIN: u16 = 6;
const TAB_MAX: u16 = 24;
/// The ` + new` card at the end of the strip.
const PLUS_WIDTH: u16 = 7;
/// The home card at the start, ` ⌂ home` over ` ● 3`, and a gap.
const HOME_WIDTH: u16 = 9;
/// Longest name the rename prompt takes.
const NAME_MAX: usize = 40;

/// A tab's menu (Rename, Close), or a pane's (the splits, Close pane).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Menu {
    kind: MenuKind,
    session: SessionId,
    /// Its top-left corner, under the tab.
    x: u16,
    y: u16,
    cursor: usize,
    /// Close was picked once on a session running an agent; the next pick closes.
    confirm: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuKind {
    /// Opened on a tab: the whole tab.
    Tab,
    /// Opened on a pane, with a right click on it.
    Pane,
}

const MENU_RENAME: usize = 0;
const MENU_CLOSE: usize = 1;
const MENU_WIDTH: u16 = 20;

impl Menu {
    /// The items, Close always last.
    fn items(&self) -> &'static [&'static str] {
        match self.kind {
            MenuKind::Tab => &["Rename", "Close"],
            MenuKind::Pane => &[
                "Split right",
                "Split down",
                "Split left",
                "Split up",
                "Zoom / unzoom",
                "Close pane",
            ],
        }
    }

    /// The items inside a border.
    fn rect(&self) -> Rect {
        Rect::new(self.x, self.y, MENU_WIDTH, self.items().len() as u16 + 2)
    }
}

/// What a click on the tab strip landed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabHit {
    Home,
    Session(SessionId),
    New,
    /// A mark for tabs that didn't fit: it opens Find a session.
    More,
}

/// Where each visible tab is drawn, and where the marks for tabs left off either
/// end go (before: left or above; after: right or below).
struct TabLayout {
    home: Rect,
    tabs: Vec<(usize, Rect)>,
    plus: Rect,
    more_before: Option<Rect>,
    more_after: Option<Rect>,
    /// What the marks say: how many tabs each side left off, and whether one of
    /// them waits on you.
    hidden_before: Hidden,
    hidden_after: Hidden,
}

/// Tabs the strip left off on one side: how many, and whether one waits on you.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Hidden {
    count: usize,
    needs: bool,
}

impl Hidden {
    /// The top strip's mark: `‹3` before, `3›` after, a `●` by the count when
    /// one waits on you.
    fn top_mark(self, before: bool) -> String {
        let needs = if self.needs { "●" } else { "" };
        if before {
            format!("‹{needs}{}", self.count)
        } else {
            format!("{needs}{}›", self.count)
        }
    }

    fn top_width(self, before: bool) -> u16 {
        if self.count == 0 {
            0
        } else {
            self.top_mark(before).width() as u16
        }
    }
}

impl App {
    /// The attached session's area and, when shown, the tab strip's, within `body`.
    fn split_body(&self, body: Rect) -> (Rect, Option<Rect>) {
        let (main, tabs) = self.split_tabs(body);
        (self.beside_split(main).0, tabs)
    }

    /// The session's area and the docs column beside it (backlog #311), while
    /// one is open on the attached session. On a narrow screen the docs take it
    /// all, and the panes keep their size under them.
    fn beside_split(&self, main: Rect) -> (Rect, Option<Rect>) {
        if !self.beside_shown() {
            return (main, None);
        }
        if main.width < BESIDE_MIN_COLS {
            return (main, Some(main));
        }
        let [panes, docs] =
            Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)])
                .areas(main);
        (panes, Some(docs))
    }

    /// The docs beside a session: a hairline to the panes when they share the
    /// screen (a frame, not a dialog: nothing behind it dims), then the page.
    fn draw_beside(&self, frame: &mut ratatui::Frame, area: Rect, beside: bool, b: &Beside) {
        let t = self.settings.theme;
        let area = match beside {
            true => {
                let rule = Rect { width: 1, ..area };
                frame.render_widget(ratatui::widgets::Clear, rule);
                let line: Vec<Line> = (0..area.height).map(|_| "│".fg(t.dim()).into()).collect();
                frame.render_widget(Paragraph::new(line), rule);
                Rect {
                    x: area.x + 1,
                    width: area.width.saturating_sub(1),
                    ..area
                }
            }
            false => area,
        };
        match &b.diff {
            Some(d) => d.draw_in(frame, area, t),
            None => match &b.picture {
                Some(p) => p.draw(frame, area, t),
                None => b.page.draw_in(frame, area, t),
            },
        }
    }

    /// The docs column on screen now, if one is open.
    fn beside_area(&self) -> Option<Rect> {
        let full = self.screen().ok()?;
        let (main, _) = self.split_tabs(Rect::new(0, 0, full.cols, full.rows));
        self.beside_split(main).1
    }

    /// The body split into the session's area and, when shown, the tab strip's.
    fn split_tabs(&self, body: Rect) -> (Rect, Option<Rect>) {
        // An ask's line has the last row, so it hides nothing of the program's.
        let body = Rect {
            height: body.height.saturating_sub(self.ask_row().into()),
            ..body
        };
        let side = |at| Layout::horizontal(at).areas::<2>(body);
        let width = match (self.rail(), self.settings.minimal_tabs) {
            (true, _) => RAIL_WIDTH,
            (false, true) => MINIMAL_SIDE_WIDTH,
            (false, false) => SIDE_WIDTH,
        };
        // An open rail lies over the session, which keeps its size.
        let open = |tabs: Rect| {
            if !self.rail_open() {
                return tabs;
            }
            let width = MINIMAL_SIDE_WIDTH.min(body.width);
            match self.settings.tab_side {
                TabSide::Right => Rect {
                    x: tabs.right() - width,
                    width,
                    ..tabs
                },
                _ => Rect { width, ..tabs },
            }
        };
        match self.settings.tab_side {
            TabSide::Top if body.height >= TABS_MIN_ROWS => {
                let rows = self.settings.tabs.rows(self.settings.minimal_tabs);
                let [tabs, main] =
                    Layout::vertical([Constraint::Length(rows), Constraint::Fill(1)]).areas(body);
                (main, Some(tabs))
            }
            TabSide::Left if body.width >= SIDE_MIN_COLS && body.height >= TABS_MIN_ROWS => {
                let [tabs, main] = side([Constraint::Length(width), Constraint::Fill(1)]);
                (main, Some(open(tabs)))
            }
            TabSide::Right if body.width >= SIDE_MIN_COLS && body.height >= TABS_MIN_ROWS => {
                let [main, tabs] = side([Constraint::Fill(1), Constraint::Length(width)]);
                (main, Some(open(tabs)))
            }
            _ => (body, None),
        }
    }

    /// Minimal tabs in a column are a rail of icons, as a browser's vertical tabs
    /// are when collapsed.
    pub(crate) fn rail(&self) -> bool {
        self.settings.minimal_tabs && self.settings.tab_side != TabSide::Top
    }

    /// The rail opens to names over the session while the mouse is on it, and
    /// while a drag or a rename works on the tabs.
    fn rail_open(&self) -> bool {
        self.rail()
            && (self.rail_hover
                || self.tab_drag.is_some()
                || (self.renaming.is_some() && self.view.is_some()))
    }

    /// The rail shut: icons only.
    fn rail_shut(&self) -> bool {
        self.rail() && !self.rail_open()
    }

    /// The attached session's area and, when shown, the tab strip's, on screen now.
    fn body_areas(&self) -> Option<(Rect, Option<Rect>)> {
        let full = self.screen().ok()?;
        Some(self.split_body(Rect::new(0, 0, full.cols, full.rows)))
    }

    /// Where the tab strip is on screen now, if shown.
    fn tabs_area(&self) -> Option<Rect> {
        self.body_areas()?.1
    }

    /// The terminal minus the bar and, when shown, the tab strip.
    fn session_size(&self) -> Result<Size> {
        let full = self.screen()?;
        let (main, _) = self.split_body(Rect::new(0, 0, full.cols, full.rows));
        Ok(Size {
            cols: main.width.max(1),
            rows: main.height.max(1),
        })
    }

    /// The terminal minus the bar.
    fn screen(&self) -> Result<Size> {
        self.fixed_size.map_or_else(session_size, Ok)
    }

    /// Tells the attached session its size, after the window changed.
    fn relayout(&mut self) {
        self.resize_panes();
    }

    /// Whether each tab, in order, has a pane that waits on you.
    fn tabs_needing(&self) -> Vec<bool> {
        self.tabs()
            .iter()
            .map(|tab| {
                tab.iter().any(|&i| {
                    let s = &self.sessions[i];
                    s.lit(self.queue.iter().any(|q| q.session == s.id))
                })
            })
            .collect()
    }

    /// Tabs keep the order sessions were made in, so each stays where you left it.
    /// When they don't all fit, the strip slides to keep the cursor (else the
    /// attached tab) in view.
    fn tab_layout(&self, strip: Rect) -> TabLayout {
        if self.settings.tab_side != TabSide::Top {
            return self.column_layout(strip);
        }
        // Home first, where the queue lives; the tabs after it.
        let home = Rect::new(strip.x, strip.y, HOME_WIDTH.min(strip.width), strip.height);
        let area = Rect::new(
            home.right(),
            strip.y,
            strip.width.saturating_sub(home.width),
            strip.height,
        );
        let widths: Vec<u16> = self
            .tabs()
            .iter()
            .map(|tab| {
                tab_width(
                    &self.sessions[self.face(tab)],
                    tab.len(),
                    self.settings.minimal_tabs,
                )
            })
            .collect();
        let focus = self.attached_index().unwrap_or(0);
        let needing = self.tabs_needing();
        let hidden = |range: std::ops::Range<usize>| Hidden {
            count: range.len(),
            needs: needing[range].iter().any(|&n| n),
        };
        let n = widths.len();
        // One column between tabs; the marks take what they say when shown.
        let fits = |start: usize, end: usize| {
            let marks = hidden(0..start).top_width(true) + hidden(end..n).top_width(false);
            let used: u16 = widths[start..end].iter().map(|w| w + 1).sum();
            used + marks + PLUS_WIDTH <= area.width
        };
        let (start, end) = window(n, focus, fits);
        let (before, after) = (hidden(0..start), hidden(end..n));
        let mut x = area.x + before.top_width(true);
        let mut tabs = Vec::new();
        for (i, &w) in widths.iter().enumerate().take(end).skip(start) {
            let w = w.min(area.right().saturating_sub(x + PLUS_WIDTH));
            tabs.push((i, Rect::new(x, area.y, w, area.height)));
            x += w + 1;
        }
        let after_w = after.top_width(false);
        let plus_x = (x + after_w).min(area.right().saturating_sub(PLUS_WIDTH));
        TabLayout {
            home,
            tabs,
            plus: Rect::new(plus_x, area.y, PLUS_WIDTH, area.height),
            more_before: (start > 0)
                .then(|| Rect::new(home.right(), area.y, before.top_width(true), 1)),
            more_after: (end < n)
                .then(|| Rect::new(plus_x.saturating_sub(after_w), area.y, after_w, 1)),
            hidden_before: before,
            hidden_after: after,
        }
    }

    /// Tabs in a column beside the session: home on top, then a tab of two rows per
    /// session with a row between (minimal: one row each, back to back), then "+".
    /// The column's edge toward the session is left for underlined tabs' rule.
    fn column_layout(&self, strip: Rect) -> TabLayout {
        let minimal = self.settings.minimal_tabs;
        let (height, step) = if minimal { (1, 1) } else { (2, 3) };
        let x = match self.settings.tab_side {
            TabSide::Right => strip.x + 1,
            _ => strip.x,
        };
        let width = strip.width.saturating_sub(1);
        let row = |y: u16, height: u16| Rect::new(x, y, width, height).intersection(strip);
        let home = row(strip.y, height);
        let first = home.bottom() + 1;
        let n = self.tabs().len();
        let focus = self.attached_index().unwrap_or(0);
        // Each tab and the row after it; the marks and "+" a row each.
        let room = strip.bottom().saturating_sub(first);
        let fits = |start: usize, end: usize| {
            let marks = u16::from(start > 0) + u16::from(end < n);
            (end - start) as u16 * step + marks < room
        };
        let (start, end) = window(n, focus, fits);
        let needing = self.tabs_needing();
        let hidden = |range: std::ops::Range<usize>| Hidden {
            count: range.len(),
            needs: needing[range].iter().any(|&n| n),
        };
        let mut y = first;
        let more_before = (start > 0).then(|| {
            y += 1;
            row(first, 1)
        });
        let mut tabs = Vec::new();
        for i in start..end {
            tabs.push((i, row(y, height)));
            y += step;
        }
        let more_after = (end < n).then(|| {
            y += 1;
            row(y - 1, 1)
        });
        TabLayout {
            home,
            tabs,
            plus: row(y.min(strip.bottom().saturating_sub(1)), 1),
            more_before,
            more_after,
            hidden_before: hidden(0..start),
            hidden_after: hidden(end..n),
        }
    }

    fn tab_hit(&self, area: Rect, x: u16, y: u16) -> Option<TabHit> {
        let layout = self.tab_layout(area);
        let at = Position::new(x, y);
        if layout.home.contains(at) {
            return Some(TabHit::Home);
        }
        if layout.plus.contains(at) {
            return Some(TabHit::New);
        }
        if [layout.more_before, layout.more_after]
            .iter()
            .flatten()
            .any(|r| r.contains(at))
        {
            return Some(TabHit::More);
        }
        let (i, _) = layout.tabs.iter().find(|(_, r)| r.contains(at))?;
        Some(TabHit::Session(self.tab_session(*i)?.id))
    }

    /// One tab per session: its name, then what runs in it and its state.
    fn draw_tabs(&self, frame: &mut ratatui::Frame, area: Rect) {
        if self.rail_open() {
            frame.render_widget(ratatui::widgets::Clear, area);
        }
        match self.settings.tabs {
            TabStyle::Cards => self.draw_cards(frame, area),
            TabStyle::Underline | TabStyle::Folder => self.draw_underlined(frame, area),
        }
    }

    /// Marks for tabs that did not fit, before the first shown and after the
    /// last: how many, and a `●` in the needs-you color when one of them waits
    /// on you, so it isn't out of sight. A click on one finds a session.
    fn draw_more(&self, frame: &mut ratatui::Frame, layout: &TabLayout) {
        let t = self.settings.theme;
        let marks = [
            (layout.more_before, layout.hidden_before, true),
            (layout.more_after, layout.hidden_after, false),
        ];
        for (rect, hidden, before) in marks {
            let Some(rect) = rect else { continue };
            let needs = || {
                if hidden.needs {
                    "●".fg(t.needs).bold()
                } else {
                    "".into()
                }
            };
            let count = hidden.count.to_string().fg(t.muted);
            let line = match self.settings.tab_side {
                TabSide::Top if before => Line::from(vec!["‹".fg(t.muted), needs(), count]),
                TabSide::Top => Line::from(vec![needs(), count, "›".fg(t.muted)]),
                _ => {
                    // The shut rail has five columns: ` ▲●12`.
                    let (arrow, more) = match (self.rail_shut(), before) {
                        (true, true) => (" ▲", ""),
                        (true, false) => (" ▼", ""),
                        (false, true) => ("  ▲ ", " more"),
                        (false, false) => ("  ▼ ", " more"),
                    };
                    Line::from(vec![arrow.fg(t.muted), needs(), count, more.fg(t.muted)])
                }
            };
            frame.render_widget(Paragraph::new(line), rect);
        }
    }

    /// Down a column, a card reaches half a row into the gap under it, so cards
    /// are set apart by a thin line of the strip rather than a whole row.
    fn card_edge(&self, frame: &mut ratatui::Frame, area: Rect, card: Rect, color: style::Color) {
        let y = card.bottom();
        // Minimal tabs in a column sit back to back: the row under is the next one.
        if self.settings.tab_side == TabSide::Top
            || self.settings.minimal_tabs
            || y >= area.bottom()
        {
            return;
        }
        let buf = frame.buffer_mut();
        for x in card.left()..card.right() {
            buf[(x, y)]
                .set_symbol("▀")
                .set_fg(color)
                .set_bg(self.settings.theme.strip);
        }
    }

    /// Tabs as cards on a darker strip, the attached one marked with a bar.
    fn draw_cards(&self, frame: &mut ratatui::Frame, area: Rect) {
        let t = self.settings.theme;
        let spin = (now_ms() / SPIN_EVERY.as_millis() as u64) as usize;
        let buf = frame.buffer_mut();
        buf.set_style(area, style::Style::new().bg(t.strip));
        let layout = self.tab_layout(area);
        let minimal = self.settings.minimal_tabs;
        let shut = self.rail_shut();
        // Every clickable thing is a card on the darker strip; the cursor's is lit.
        let lit = style::Style::new().bg(t.accent).fg(t.bg);
        let attached = self.attached_index();
        let tabs = self.tabs();
        for &(i, rect) in &layout.tabs {
            let tab = &tabs[i];
            let s = &self.sessions[self.face(tab)];
            let here = Some(i) == attached;
            let cursor = self.tab_mode && here;
            let stand = s.stands();
            let label = match s.exited {
                None => stand_word(stand, s.status.state),
                Some(_) => "exited",
            };
            let color = t.stand(stand);
            let queued = s.lit(self.queue.iter().any(|q| q.session == s.id));
            // A split tab says how many panes it has, and `⊡` once zoomed here.
            let panes = if tab.len() > 1 {
                let mark = if here && self.is_zoomed() {
                    '⊡'
                } else {
                    '⊞'
                };
                format!("{mark}{} ", tab.len())
            } else {
                String::new()
            };
            let bg = if here { t.selection } else { t.card };
            let width = rect.width as usize;
            let mark = if here { "▌" } else { " " };
            let number = if i < 9 {
                format!("{} ", i + 1)
            } else {
                String::new()
            };
            let top = match &self.renaming {
                Some((id, typed)) if *id == s.id => Line::from(
                    [mark.fg(t.accent).bold(), "✎ ".fg(t.accent)]
                        .into_iter()
                        .chain(typed.spans(width.saturating_sub(3), t))
                        .collect::<Vec<_>>(),
                ),
                _ => {
                    let name_color = if queued { color } else { t.fg };
                    let icon = if minimal {
                        format!("{} ", stand_icon(stand, spin))
                    } else {
                        String::new()
                    };
                    let panes = if minimal && !shut {
                        panes.trim_end()
                    } else {
                        ""
                    };
                    let room =
                        width.saturating_sub(1 + number.width() + icon.width() + panes.width());
                    let (name, tail) = name_and_report(s, room, minimal && !shut);
                    let mut name = name.fg(name_color);
                    if here || queued {
                        name = name.bold();
                    }
                    if s.auto_name {
                        name = name.italic();
                    }
                    Line::from(vec![
                        mark.fg(t.accent).bold(),
                        number.fg(t.muted),
                        icon.fg(color),
                        name,
                        tail.fg(t.secondary()),
                        format!(" {panes}").trim_end().to_string().fg(t.muted),
                    ])
                }
            };
            let mut bottom = vec![mark.fg(t.accent).bold()];
            bottom.extend(detail_spans(
                &format!(
                    "{panes}{}",
                    s.report.clone().unwrap_or_else(|| self.program_from(s))
                ),
                s.report.is_some(),
                label,
                stand_icon(stand, spin),
                color,
                width - 1,
                t,
            ));
            let lines = if minimal {
                vec![top]
            } else {
                vec![top, Line::from(bottom)]
            };
            frame.render_widget(
                Paragraph::new(lines).style(style::Style::new().bg(bg)),
                rect,
            );
            if cursor {
                frame.buffer_mut().set_style(rect, lit);
            }
            self.card_edge(frame, area, rect, if cursor { t.accent } else { bg });
        }
        // Home: the way back to the whole picture, with how many need you.
        let need_you = self.need_you();
        let mut needs = if need_you == 0 {
            Line::default()
        } else {
            Line::from(format!(" ● {need_you}").fg(t.needs).bold())
        };
        // On top the home card ends a column early, like the gap after a tab.
        let home = match self.settings.tab_side {
            TabSide::Top => Rect {
                width: layout.home.width.saturating_sub(1),
                ..layout.home
            },
            _ => layout.home,
        };
        let home_lines = if !minimal {
            vec![
                Line::from(vec![" ⌂ ".fg(t.accent).bold(), "home".fg(t.fg).bold()]),
                needs,
            ]
        } else if shut {
            vec![rail_home(need_you, t)]
        } else if need_you == 0 {
            vec![Line::from(vec![
                " ⌂ ".fg(t.accent).bold(),
                "home".fg(t.fg).bold(),
            ])]
        } else {
            needs.spans.insert(0, " ⌂".fg(t.accent).bold());
            vec![needs]
        };
        frame.render_widget(
            Paragraph::new(home_lines).style(style::Style::new().bg(t.card)),
            home,
        );
        self.card_edge(frame, area, home, t.card);
        self.draw_more(frame, &layout);
        let new = if shut { "" } else { "new" };
        let plus = Paragraph::new(Line::from(vec![" + ".fg(t.accent).bold(), new.fg(t.fg)]))
            .style(style::Style::new().bg(t.card));
        frame.render_widget(plus, layout.plus);
    }

    /// Flat tabs on the page over a thin rule; the attached tab is bright and
    /// underlined in the accent, the rest muted. The tab cursor lifts its tab and
    /// underlines it in the second accent. Folder tabs on top mark the attached tab
    /// with a bar over it instead, and break the rule under it.
    /// Behind a session: the theme's background when sessions take its colors,
    /// else the terminal's own.
    fn page_bg(&self) -> style::Color {
        if self.settings.themed_sessions {
            self.settings.theme.bg
        } else {
            style::Color::Reset
        }
    }

    fn draw_underlined(&self, frame: &mut ratatui::Frame, area: Rect) {
        let t = self.settings.theme;
        let spin = (now_ms() / SPIN_EVERY.as_millis() as u64) as usize;
        let layout = self.tab_layout(area);
        // The session's own background, so the tabs sit on the same page.
        let page = style::Style::new().bg(self.page_bg());
        // The rule runs along the strip's edge toward the session: under a strip on
        // top, beside a column. A tab is underlined where it meets the rule.
        let folder = self.settings.tabs == TabStyle::Folder;
        let minimal = self.settings.minimal_tabs;
        let shut = self.rail_shut();
        let mut bar = None;
        let (rule, text) = match self.settings.tab_side {
            TabSide::Top if folder => {
                let [top, text, rule] = Layout::vertical([
                    Constraint::Length(1),
                    Constraint::Fill(1),
                    Constraint::Length(1),
                ])
                .areas(area);
                bar = Some(top);
                (rule, text)
            }
            TabSide::Top => {
                let [text, rule] =
                    Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(area);
                (rule, text)
            }
            TabSide::Left => {
                let [text, rule] =
                    Layout::horizontal([Constraint::Fill(1), Constraint::Length(1)]).areas(area);
                (rule, text)
            }
            TabSide::Right => {
                let [rule, text] =
                    Layout::horizontal([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
                (rule, text)
            }
        };
        let (thin, thick) = if rule.height == 1 {
            ("─", "━")
        } else {
            ("│", "┃")
        };
        let buf = frame.buffer_mut();
        buf.set_style(area, page);
        for at in rule.positions() {
            buf[at].set_symbol(thin).set_fg(t.border);
        }
        let underline = |frame: &mut ratatui::Frame, rect: Rect, color| {
            let buf = frame.buffer_mut();
            if let Some(bar) = bar {
                // A bar along the tab's top, and the rule open under it, cornered.
                for x in rect.left()..rect.right() {
                    buf[(x, bar.y)].set_symbol("▂").set_fg(color);
                    buf[(x, rule.y)].set_symbol(" ");
                }
                if rect.x > area.x {
                    buf[(rect.x - 1, rule.y)].set_symbol("┘").set_fg(t.border);
                }
                if rect.right() < area.right() {
                    buf[(rect.right(), rule.y)].set_symbol("└").set_fg(t.border);
                }
                return;
            }
            for at in rule.positions() {
                let along = if rule.height == 1 {
                    (rect.left()..rect.right()).contains(&at.x)
                } else {
                    (rect.top()..rect.bottom()).contains(&at.y)
                };
                if along {
                    buf[at].set_symbol(thick).set_fg(color);
                }
            }
        };
        let lift = |frame: &mut ratatui::Frame, rect: Rect| {
            let rect = rect.intersection(text);
            frame
                .buffer_mut()
                .set_style(rect, style::Style::new().bg(t.selection));
        };
        let attached = self.attached_index();
        let tabs = self.tabs();
        for &(i, rect) in &layout.tabs {
            let tab = &tabs[i];
            let s = &self.sessions[self.face(tab)];
            let here = Some(i) == attached;
            // A split tab says how many panes it has, and `⊡` once zoomed here.
            let panes = if tab.len() > 1 {
                let mark = if here && self.is_zoomed() {
                    '⊡'
                } else {
                    '⊞'
                };
                format!("{mark}{} ", tab.len())
            } else {
                String::new()
            };
            let stand = s.stands();
            let label = match s.exited {
                None => stand_word(stand, s.status.state),
                Some(_) => "exited",
            };
            let color = t.stand(stand);
            let queued = s.lit(self.queue.iter().any(|q| q.session == s.id));
            let width = rect.width as usize;
            let number = if i < 9 {
                format!("{} ", i + 1)
            } else {
                String::new()
            };
            let top = match &self.renaming {
                Some((id, typed)) if *id == s.id => Line::from(
                    std::iter::once(" ✎ ".fg(t.accent))
                        .chain(typed.spans(width.saturating_sub(3), t))
                        .collect::<Vec<_>>(),
                ),
                _ => {
                    let icon = if minimal {
                        format!("{} ", stand_icon(stand, spin))
                    } else {
                        String::new()
                    };
                    let panes = if minimal && !shut {
                        panes.trim_end()
                    } else {
                        ""
                    };
                    let room =
                        width.saturating_sub(1 + number.width() + icon.width() + panes.width());
                    // Bright when attached, the state's color when it needs you.
                    let (name, tail) = name_and_report(s, room, minimal && !shut);
                    let name = match (here, queued) {
                        (_, true) => name.fg(color).bold(),
                        (true, false) => name.fg(t.fg).bold(),
                        (false, false) => name.fg(t.muted),
                    };
                    let name = if s.auto_name { name.italic() } else { name };
                    let number = if here {
                        number.fg(t.accent)
                    } else {
                        number.fg(t.border)
                    };
                    Line::from(vec![
                        " ".into(),
                        number,
                        icon.fg(color),
                        name,
                        tail.fg(t.secondary()),
                        format!(" {panes}").trim_end().to_string().fg(t.muted),
                    ])
                }
            };
            let mut bottom = vec![Span::raw(" ")];
            bottom.extend(detail_spans(
                &format!(
                    "{panes}{}",
                    s.report.clone().unwrap_or_else(|| self.program_from(s))
                ),
                s.report.is_some(),
                label,
                stand_icon(stand, spin),
                color,
                width - 1,
                t,
            ));
            let lines = if minimal {
                vec![top]
            } else {
                vec![top, Line::from(bottom)]
            };
            frame.render_widget(Paragraph::new(lines), rect.intersection(text));
            if self.tab_mode && here {
                lift(frame, rect);
                underline(frame, rect, t.accent);
            } else if here {
                underline(frame, rect, t.accent);
            }
        }
        // A faint rule between tabs meets the edge's, so each tab reads as its own:
        // a column down the gap after each tab on top, a row across it in a column.
        if rule.height == 1 {
            let buf = frame.buffer_mut();
            let gaps = std::iter::once(layout.home.right().saturating_sub(1))
                .chain(layout.tabs.iter().map(|&(_, r)| r.right()));
            for x in gaps {
                let mark = layout
                    .more_after
                    .is_some_and(|m| (m.x..m.right()).contains(&x));
                if x >= layout.plus.x || mark {
                    continue;
                }
                for y in text.top()..text.bottom() {
                    buf[(x, y)].set_symbol("│").set_fg(t.border);
                }
                // Where an open tab's corner already meets it, the corner stays.
                let at = &mut buf[(x, rule.y)];
                if !matches!(at.symbol(), "┘" | "└") {
                    at.set_symbol("┴").set_fg(t.border);
                }
            }
        }
        if rule.width == 1 {
            let join = if rule.x > text.x { "┤" } else { "├" };
            let buf = frame.buffer_mut();
            // Minimal tabs sit back to back: only home has a rule under it.
            let tabs_below = layout.tabs.iter().map(|&(_, r)| r).filter(|_| !minimal);
            let below = std::iter::once(layout.home).chain(tabs_below);
            for r in below {
                let y = r.bottom();
                if y >= area.bottom() {
                    continue;
                }
                for x in r.left()..r.right() {
                    buf[(x, y)].set_symbol("─").set_fg(t.border);
                }
                buf[(rule.x, y)].set_symbol(join).set_fg(t.border);
            }
        }
        // Home: the way back to the whole picture, with how many need you.
        let need_you = self.need_you();
        let mut needs = if need_you == 0 {
            Line::default()
        } else {
            Line::from(format!(" ● {need_you}").fg(t.needs).bold())
        };
        let home_lines = if !minimal {
            vec![
                Line::from(vec![" ⌂ ".fg(t.accent), "home".fg(t.muted)]),
                needs,
            ]
        } else if shut {
            vec![rail_home(need_you, t)]
        } else if need_you == 0 {
            vec![Line::from(vec![" ⌂ ".fg(t.accent), "home".fg(t.muted)])]
        } else {
            needs.spans.insert(0, " ⌂".fg(t.accent));
            vec![needs]
        };
        frame.render_widget(Paragraph::new(home_lines), layout.home.intersection(text));
        self.draw_more(frame, &layout);
        let new = if shut { "" } else { "new" };
        frame.render_widget(
            Paragraph::new(Line::from(vec![" + ".fg(t.accent), new.fg(t.muted)])),
            layout.plus.intersection(text),
        );
    }
}

impl App {
    fn draw_menu(&self, frame: &mut ratatui::Frame, menu: &Menu) {
        let t = self.settings.theme;
        let rect = menu.rect().intersection(frame.area());
        let program = self
            .sessions
            .iter()
            .find(|s| s.id == menu.session)
            .map(program)
            .unwrap_or_default();
        let labels = menu.items();
        let last = labels.len() - 1;
        let close = if menu.confirm {
            format!("Close {program}? ↩")
        } else {
            labels[last].into()
        };
        let items = labels[..last]
            .iter()
            .map(|l| (l.to_string(), t.fg))
            .chain([(close, t.blocked)])
            .enumerate()
            .map(|(i, (label, color))| {
                let line = Line::from(format!(" {label}").fg(color));
                if i == menu.cursor {
                    line.style(style::Style::new().bg(t.selection)).bold()
                } else {
                    line
                }
            })
            .collect::<Vec<_>>();
        frame.render_widget(ratatui::widgets::Clear, rect);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(style::Style::new().fg(t.accent))
            .style(style::Style::new().bg(t.panel).fg(t.fg));
        frame.render_widget(Paragraph::new(items).block(block), rect);
    }

    /// The settings panel, in the middle of the screen: one row per setting with
    /// its value between arrows, and where the settings are kept.
    fn draw_settings(&self, frame: &mut ratatui::Frame, cursor: usize) {
        let t = self.settings.theme;
        let file = &self.settings_file;
        let file = short_path(file);
        let width = (file.width() as u16 + 6).max(48);
        let height = Field::ALL.len() as u16 + 5;
        let area = frame.area();
        let rect = Rect::new(
            area.x + area.width.saturating_sub(width) / 2,
            area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        )
        .intersection(area);
        let mut lines = vec![Line::default()];
        for (i, &field) in Field::ALL.iter().enumerate() {
            let here = i == cursor;
            let arrow = |a: &'static str| if here { a.fg(t.accent) } else { "  ".into() };
            let value = self.settings.value(field);
            let mut line = Line::from(vec![
                format!("  {:<12}", field.label()).fg(if here { t.fg } else { t.muted }),
                arrow("‹ "),
                if here {
                    value.fg(t.accent).bold()
                } else {
                    value.fg(t.fg)
                },
                arrow(" ›"),
            ]);
            if field == Field::WebServer && self.pushes_refused {
                line.push_span("  pushes refused".fg(t.blocked));
            }
            // Across the panel, so the cursor's row is lit edge to edge.
            let pad = (width as usize).saturating_sub(2 + line.width());
            line.spans.push(" ".repeat(pad).into());
            lines.push(if here {
                line.style(style::Style::new().bg(t.selection))
            } else {
                line
            });
        }
        lines.push(Line::default());
        // On Auto-update, what it's doing stands where the file's name is; on PR
        // reviews, what they cost.
        let under = match (Field::ALL.get(cursor), &self.follow_status) {
            (Some(Field::FollowMain), Some(status)) => status
                .chars()
                .take((width as usize).saturating_sub(4))
                .collect(),
            (Some(Field::PieceReviews), _) => "a second agent per piece: uses more quota".into(),
            _ => file.to_string(),
        };
        lines.push(Line::from(format!("  {under}").fg(t.muted)));
        // The web server's address and URL are on a page of their own.
        let more = matches!(
            Field::ALL.get(cursor),
            Some(&Field::WebServer | &Field::Connections)
        );
        let on = Field::ALL.get(cursor).map_or("Settings", |f| f.label());
        let keys = keysheet::Keys::dialog(format!("On {on}"))
            .key_if(more, "↩", "more")
            .key("← →", "change")
            .group("In settings")
            .moves()
            .key(".", "change the direct keys")
            .key("esc", "done");
        frame.render_widget(ratatui::widgets::Clear, rect);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(style::Style::new().fg(t.accent))
            .title(" Settings ".fg(t.fg).bold())
            .style(style::Style::new().bg(t.panel).fg(t.fg));
        let block = keysheet::on_border(block, &keys, rect, t);
        frame.render_widget(Paragraph::new(lines).block(block), rect);
    }
}

impl App {
    /// The keys page, in the middle of the screen: one row per action with its key,
    /// and the default beside a key that was changed.
    fn draw_keys_page(&self, frame: &mut ratatui::Frame, page: &KeysPage) {
        let t = self.settings.theme;
        let map = &self.settings.keys;
        let width = 52;
        let area = frame.area();
        // Rows for the actions: what fits, sliding to keep the cursor in view.
        let room = area.height.saturating_sub(7).max(1) as usize;
        let shown = Action::ALL.len().min(room);
        let start = page.cursor.saturating_sub(shown - 1);
        let height = shown as u16 + 6;
        let rect = Rect::new(
            area.x + area.width.saturating_sub(width) / 2,
            area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        )
        .intersection(area);
        let mut lines = vec![Line::default()];
        for (i, &action) in Action::ALL.iter().enumerate().skip(start).take(shown) {
            let here = i == page.cursor;
            let key = if here && page.capturing {
                "press a key…".fg(t.accent).bold()
            } else {
                match map.get(action) {
                    Some(k) if here => k.label().fg(t.accent).bold(),
                    Some(k) => k.label().fg(t.fg),
                    None => "—".fg(t.muted),
                }
            };
            let mut line = Line::from(vec![
                format!("  {:<20}", action.label()).fg(if here { t.fg } else { t.muted }),
                key,
            ]);
            if !map.is_default(action) {
                let default = Keymap::default()
                    .get(action)
                    .map_or("none".into(), Key::label);
                line.spans
                    .push(format!("  (default {default})").fg(t.muted));
            }
            let pad = (width as usize).saturating_sub(2 + line.width());
            line.spans.push(" ".repeat(pad).into());
            lines.push(if here {
                line.style(style::Style::new().bg(t.selection))
            } else {
                line
            });
        }
        lines.push(Line::default());
        lines.push(Line::from("  ^]  home, always".fg(t.muted)));
        let keys = if page.capturing {
            keysheet::Keys::typing("Press the new key").key("esc", "cancel")
        } else {
            let on = Action::ALL[page.cursor].label();
            keysheet::Keys::dialog(format!("On {on}"))
                .key("↩", "change")
                .key("⌫", "clear")
                .key("r", "back to its default")
                .group("In keys")
                .key("R", "every key back to its default")
                .moves()
                .key("esc", "done")
        };
        frame.render_widget(ratatui::widgets::Clear, rect);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(style::Style::new().fg(t.accent))
            .title(" Keys ".fg(t.fg).bold())
            .style(style::Style::new().bg(t.panel).fg(t.fg));
        let block = keysheet::on_border(block, &keys, rect, t);
        frame.render_widget(Paragraph::new(lines).block(block), rect);
    }
}

/// The keys page: its cursor, whether it waits for a key, and whether `R` was
/// pressed once.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct KeysPage {
    cursor: usize,
    capturing: bool,
    reset_armed: bool,
}

/// Whether an agent (not a shell or another program) runs in the session.
fn is_agent(s: &SessionInfo) -> bool {
    !matches!(s.status.agent.as_str(), "generic" | "unknown" | "")
}

/// The run of `n` tabs to show: from the first, sliding just far enough that
/// `focus` is in it, as many as `fits(start, end)` allows (at least one).
fn window(n: usize, focus: usize, fits: impl Fn(usize, usize) -> bool) -> (usize, usize) {
    if n == 0 {
        return (0, 0);
    }
    let mut start = 0;
    loop {
        let mut end = start;
        while end < n && fits(start, end + 1) {
            end += 1;
        }
        if focus < end || start >= focus {
            return (start, end.max(start + 1).min(n));
        }
        start += 1;
    }
}

/// Home on the shut rail: how many need you, else the house.
fn rail_home(needing: usize, t: &Theme) -> Line<'static> {
    if needing == 0 {
        Line::from(" ⌂".fg(t.accent))
    } else {
        Line::from(format!(" ●{needing}").fg(t.needs).bold())
    }
}

/// A tab wide enough for its name and its program line (minimal: its name, icon
/// and pane count), within bounds.
fn tab_width(s: &SessionInfo, panes: usize, minimal: bool) -> u16 {
    // Mark and number before the name; mark, " · ", icon and state after the program,
    // and `⊞2 ` before it on a split tab.
    let name = 3 + s.name.width();
    let split = if panes > 1 {
        2 + panes.to_string().len()
    } else {
        0
    };
    if minimal {
        // Mark, number, icon and a space, the name, then ` ⊞2` on a split tab.
        // and ` · tests 41/50` while it shows a status.
        let report = s.report.as_ref().map_or(0, |r| 3 + r.width());
        return ((5 + s.name.width() + report + split) as u16 + 1).clamp(MINIMAL_TAB_MIN, TAB_MAX);
    }
    let lead = s
        .report
        .as_ref()
        .map_or_else(|| program(s).width(), |r| r.width());
    let detail = 1 + split + lead + 5 + stand_word(s.stands(), s.status.state).width();
    (name.max(detail) as u16 + 1).clamp(TAB_MIN, TAB_MAX)
}

/// A tab's second line, `claude · ⠋ working` in `width`: the program muted, the
/// icon and state in the state's color.
/// A one-line tab's name cut to `room`, and, when `inline`, the status it
/// published after it (` · tests 41/50`), the name keeping a few columns.
fn name_and_report(s: &SessionInfo, room: usize, inline: bool) -> (String, String) {
    let Some(report) = s.report.as_ref().filter(|_| inline) else {
        return (fit(&s.name, room), String::new());
    };
    let keep = s.name.width().min(6);
    let tail = fit(&format!(" · {report}"), room.saturating_sub(keep));
    (fit(&s.name, room.saturating_sub(tail.width())), tail)
}

/// A tab card's second line: what runs there, or the status it published
/// (`report`, in the second accent), then its state.
fn detail_spans(
    program: &str,
    report: bool,
    label: &str,
    icon: &str,
    color: style::Color,
    width: usize,
    t: &Theme,
) -> Vec<Span<'static>> {
    let detail = fit(&format!("{program} · {icon} {label}"), width);
    // Where the program ends, or where `fit` cut it short.
    let mut split = program.len().min(detail.len());
    while !detail.is_char_boundary(split) {
        split -= 1;
    }
    let lead = if report { t.secondary() } else { t.muted };
    vec![
        detail[..split].to_string().fg(lead),
        detail[split..].to_string().fg(color),
    ]
}

impl App {
    /// [`program`], and the chat it was moved out of (backlog #497).
    fn program_from(&self, s: &SessionInfo) -> String {
        match move_chat::from_line(s, &self.sessions) {
            Some(from) => format!("{} · {from}", program(s)),
            None => program(s),
        }
    }
}

/// What runs in a session: its agent, else its program (`fish`).
fn program(s: &SessionInfo) -> String {
    match s.status.agent.as_str() {
        _ if !is_agent(s) => s
            .command
            .first()
            .and_then(|p| std::path::Path::new(p).file_name())
            .map_or_else(|| "?".into(), |n| n.to_string_lossy().into_owned()),
        agent => agent.to_string(),
    }
}

/// A session's re-entry card (backlog #360) over the top rows of its pane `r`:
/// plain text on the page's background, a muted label then the line, no box
/// (TUI rule 8). Over the bottom rows instead when the program's cursor sits
/// in the top ones, so the card never hides where you'd type.
fn draw_reentry(
    buf: &mut ratatui::buffer::Buffer,
    r: Rect,
    card: &valkyrie_proto::Reentry,
    cursor_row: Option<u16>,
    bg: style::Color,
    t: &Theme,
) {
    let lines = card.lines();
    let n = lines.len() as u16;
    if n == 0 || r.height <= n || r.width < 12 {
        return;
    }
    let top = if cursor_row.is_some_and(|y| y < n) {
        r.bottom() - n
    } else {
        r.y
    };
    const LABEL: usize = 8;
    for (i, (label, text)) in lines.into_iter().enumerate() {
        let row = Rect::new(r.x, top + i as u16, r.width, 1);
        buf.set_style(row, style::Style::new().bg(bg));
        let room = (r.width as usize).saturating_sub(LABEL + 1);
        let line = Line::from(vec![
            format!(" {label:<width$}", width = LABEL - 1).fg(t.muted),
            fit(text, room).fg(t.fg),
        ]);
        buf.set_line(row.x, row.y, &line, row.width);
    }
}

/// `text` cut to `max` columns, with `…` when cut.
fn fit(text: &str, max: usize) -> String {
    if text.width() <= max {
        return text.to_string();
    }
    let mut out = String::new();
    for c in text.chars() {
        if out.width() + c.width().unwrap_or(0) + 1 > max {
            break;
        }
        out.push(c);
    }
    if max > 0 {
        out.push('…');
    }
    out
}

/// A quiet frame around a home pane: rounded, in the border color, its title on
/// the top edge. Not a dialog: nothing behind it dims and the footer stays
/// (decision #86, amending rule 8).
pub(crate) fn frame_block(title: Line<'static>, t: &Theme) -> Block<'static> {
    // `╭─ Home ─…`: a step of rule before the title, off the corner.
    let mut spans = vec!["─".fg(t.border)];
    spans.extend(title.spans);
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(style::Style::new().fg(t.border))
        .style(style::Style::new().bg(t.bg).fg(t.fg))
        .title(Line::from(spans))
        .padding(Padding::horizontal(1))
}

/// A section's page: the whole screen under the strip, down to the footer's
/// row (spec: sections are full screens; rule 8, no box for grouping).
pub(crate) fn section_rect(area: Rect) -> Rect {
    Rect::new(
        area.x,
        area.y + 1,
        area.width,
        area.height.saturating_sub(1),
    )
}

/// `section_rect` in a section with tabs: under their row too (backlog #750).
pub(crate) fn tabbed_rect(area: Rect) -> Rect {
    let rect = section_rect(area);
    Rect::new(
        rect.x,
        rect.y + 1,
        rect.width,
        rect.height.saturating_sub(1),
    )
}

/// A section page's frame: no border, its title on its first row and its keys
/// on its last, where the footer is (they're the page's footer).
pub(crate) fn section_block(t: &Theme) -> Block<'static> {
    // A quiet row over the keys, as home has: where a toast goes, never over
    // the page's own text.
    Block::new()
        .padding(Padding::new(1, 1, 0, 1))
        .style(style::Style::new().bg(t.bg).fg(t.fg))
}

/// How many rows a section page has for its own text: `rect` less its frame's
/// title, keys and the quiet row over them.
pub(crate) fn section_room(rect: Rect, t: &Theme) -> usize {
    let framed = section_block(t).title(" ").title_bottom(" ");
    framed.inner(rect).height.into()
}

/// The detail beside a list, by the width there is (spec: Layout by width):
/// none under 100 columns (the list alone; a detail is its own screen), a list
/// of 56 columns up to 139, 62 up to 199, and 72 from 200 with the detail at
/// most 110, left-aligned. A single rule between them. The list, and the
/// detail if any.
pub(crate) fn list_and_detail(
    frame: &mut ratatui::Frame,
    area: Rect,
    t: &Theme,
) -> (Rect, Option<Rect>) {
    let (list, split) = list_detail_areas(area);
    let Some((rule, detail)) = split else {
        return (list, None);
    };
    let bar = vec![Line::from("│".fg(t.border)); rule.height as usize];
    frame.render_widget(Paragraph::new(bar), rule);
    (list, Some(detail))
}

/// Where a section page's list rows landed on screen, for the mouse (backlog
/// #281). Each row is kept with its place against the cursor, so a click turns
/// into the j/k and ↩ every list already takes (rule 7), and a page's own
/// handling of a move (facts to load, an armed delete to drop) still runs.
/// Recorded at each draw; a page showing no list records none.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct RowHits(std::cell::RefCell<Vec<(Rect, isize)>>);

impl RowHits {
    pub(crate) fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    /// The rows drawn in `area`, scrolled by `skip` lines: each selectable
    /// row's line in the list, and its place against the cursor.
    pub(crate) fn record(&self, area: Rect, skip: usize, rows: &[(usize, isize)]) {
        let mut hits = self.0.borrow_mut();
        hits.clear();
        for &(line, from) in rows {
            let Some(y) = line.checked_sub(skip) else {
                continue;
            };
            if y < area.height as usize {
                hits.push((Rect::new(area.x, area.y + y as u16, area.width, 1), from));
            }
        }
    }

    /// Adds rows several of which share a line: each one's line, first column, width
    /// and place against the cursor.
    pub(crate) fn record_places(
        &self,
        area: Rect,
        skip: usize,
        places: &[(usize, u16, u16, isize)],
    ) {
        let seen = places.iter().filter_map(|&(line, x, w, from)| {
            let y = line.checked_sub(skip)?;
            let on = Rect::new(area.x + x, area.y + y as u16, w, 1);
            (y < area.height as usize).then_some((on, from))
        });
        self.0.borrow_mut().extend(seen);
    }

    /// The keys a press at `x`,`y` stands for: ↩ on the cursor's row, else the
    /// j or k that bring the cursor to it.
    pub(crate) fn click(&self, x: u16, y: u16) -> Option<Vec<u8>> {
        let hits = self.0.borrow();
        let &(_, from) = hits.iter().find(|(r, _)| r.contains(Position::new(x, y)))?;
        Some(match from {
            0 => b"\r".to_vec(),
            n if n > 0 => b"j".repeat(n.unsigned_abs()),
            n => b"k".repeat(n.unsigned_abs()),
        })
    }
}

/// `list_and_detail`'s areas without drawing: the list, and the column between
/// and the detail when there's room for one.
fn list_detail_areas(area: Rect) -> (Rect, Option<(Rect, Rect)>) {
    let list = match area.width {
        0..100 => return (area, None),
        100..140 => 56,
        140..200 => 62,
        _ => 72,
    };
    let [list, between, detail] = Layout::horizontal([
        Constraint::Length(list),
        Constraint::Length(1),
        Constraint::Max(110),
    ])
    .areas(area);
    (list, Some((between, detail)))
}

/// Dims what's under a dialog (rule 8: a box is a dialog, and what's behind it
/// steps back).
pub(crate) fn dim(frame: &mut ratatui::Frame, area: Rect, t: &Theme) {
    frame.buffer_mut().set_style(
        area,
        style::Style::new()
            .fg(t.muted)
            .add_modifier(Modifier::DIM)
            .remove_modifier(Modifier::BOLD),
    );
}

/// A rounded panel; the focused one gets the accent border.
fn panel(title: Line<'static>, t: &Theme, focused: bool) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(style::Style::new().fg(if focused { t.accent } else { t.border }))
        .style(style::Style::new().bg(t.panel).fg(t.fg))
        .title(title)
        .padding(Padding::horizontal(1))
}

/// `#id  kind  title`, then who proposed it and in which project, muted.
/// Who proposed a decision, as the lists say it.
fn proposer(d: &Decision) -> &str {
    match d.provenance.by.as_str() {
        "human" => "you",
        "valkyrie" => "your correction",
        by => by,
    }
}

fn proposal_row(d: &Decision, t: &Theme) -> TableRow<'static> {
    let project = scope_name(&d.project, |p| {
        p.file_name().map_or_else(
            || p.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
    });
    // An active decision here may be out of date, or have a scope proposed.
    let kind = if d.fresh.review.is_some() {
        "review?".fg(t.accent)
    } else if scoping(d).is_some() {
        "scope?".fg(t.accent)
    } else {
        d.kind.as_str().fg(t.muted)
    };
    TableRow::new([
        Cell::from(format!("#{}", d.id).fg(t.muted)),
        Cell::from(kind),
        Cell::from(d.title.clone().fg(t.fg).bold()),
        Cell::from(format!("{} · {project}", proposer(d)).fg(t.muted)),
    ])
}

fn proposal_table<'a>(rows: impl IntoIterator<Item = TableRow<'a>>, t: &Theme) -> Table<'a> {
    Table::new(
        rows,
        [
            Constraint::Length(5),
            Constraint::Length(10),
            Constraint::Fill(3),
            Constraint::Fill(1),
        ],
    )
    .column_spacing(1)
    .row_highlight_style(style::Style::new().bg(t.selection))
    .highlight_symbol(Line::from("▌".fg(t.accent)))
    .highlight_spacing(HighlightSpacing::Always)
}

/// The scope proposed for `d`, when that's what it waits on: an
/// active decision not also flagged as out of date, which comes first.
fn scoping(d: &Decision) -> Option<&[String]> {
    if d.status != valkyrie_proto::DecisionStatus::Active || d.fresh.review.is_some() {
        return None;
    }
    d.proposed_scope.as_deref()
}

/// The detail's word for what runs there: the agent, and the program when it
/// isn't the agent (an Inbox row shows neither).
fn where_from(s: &SessionInfo) -> String {
    let program = program(s);
    match s.status.agent.as_str() {
        agent if agent == program || !is_agent(s) => program,
        agent => format!("{agent} · {program}"),
    }
}

/// Whether a digit answers this queued session: it asks with a menu of choices
/// (a permission, a question, a prompt seen on screen). Not a bell from a plain
/// program, nor a prompt waiting for text: a digit there would be typed in.
fn answerable(q: &QueueItem) -> bool {
    use valkyrie_proto::AskKind;
    q.status.state == AgentState::NeedsInput
        && matches!(
            q.status.ask,
            Some(AskKind::Permission | AskKind::Question | AskKind::Screen)
        )
}

/// Working and still running: the strip's running count.
fn is_running(s: &SessionInfo) -> bool {
    s.exited.is_none() && s.status.state == AgentState::Working
}

/// `text` padded with spaces to `cells` columns wide (wide characters count two).
fn pad(text: &str, cells: usize) -> String {
    format!("{text}{}", " ".repeat(cells.saturating_sub(text.width())))
}

/// A record's row in Needs you (a batched decisions or filed row): its square
/// marker, a count for a name, no repo, what's in it, and how long it's waited.
/// What `a` posts on a plan to approve it: a comment the lifecycle counts as an
/// approval (`lifecycle::approves`) and its agent hears at its next prompt.
const APPROVE_COMMENT: &str = "lgtm";

/// Whose a Needs-you row is, before its text: nothing for home's, `box · ` for
/// another host's (backlog #541).
fn on_host(host: Option<&str>, t: &Theme) -> Vec<Span<'static>> {
    host.map(|h| format!("{h} · ").fg(t.muted))
        .into_iter()
        .collect()
}

/// `on_host`, then the row's text.
fn hosted(host: Option<&str>, text: String, t: &Theme) -> Vec<Span<'static>> {
    let mut spans = on_host(host, t);
    spans.push(text.fg(t.secondary()));
    spans
}

/// The Decide row: `■ 3 decisions`, then what they are, each with its kind
/// (`constraint: Use sqlx`).
fn decide_row(
    host: Option<&str>,
    proposals: &[Decision],
    now: u64,
    width: usize,
    t: &Theme,
) -> Line<'static> {
    let n = proposals.len();
    let what: Vec<String> = proposals
        .iter()
        .map(|d| format!("{}: {}", d.kind.as_str(), d.title))
        .collect();
    let since = proposals.iter().map(|d| d.created).min();
    record_row(
        "■".fg(t.accent),
        &format!("{n} decision{}", if n == 1 { "" } else { "s" }),
        hosted(host, what.join(" · "), t),
        age(since.unwrap_or_default() * 1000, now),
        width,
        t,
    )
}

/// A proposed job's row: `■ job proposed`, then its name and who asked.
fn job_row(
    host: Option<&str>,
    p: &valkyrie_proto::JobProposal,
    now: u64,
    width: usize,
    t: &Theme,
) -> Line<'static> {
    let (name, text) = job_proposals::row_text(p);
    record_row(
        "■".fg(t.accent),
        &name,
        hosted(host, text, t),
        age(p.made_ms, now),
        width,
        t,
    )
}

/// A Home row under the cursor: its first cell is the mark.
fn picked_row(line: Line<'static>, t: &Theme) -> Line<'static> {
    let mut spans = vec!["▌".fg(t.accent)];
    spans.extend(line.spans.into_iter().skip(1));
    t.lift_faint(Line::from(spans))
        .style(style::Style::new().bg(t.selection))
}

/// The row that starts the orchestrator, `O` at its end like the composer's `n`.
fn orchestrator_row(width: usize, t: &Theme) -> Line<'static> {
    let name = " ◈ Start the orchestrator";
    let about = "one agent over all your sessions";
    let room = width.saturating_sub(name.chars().count() + 4);
    // The first cell is the cursor's (`▌`), as on every row.
    let mut line = vec![
        " ".into(),
        "◈ ".fg(t.accent).bold(),
        "Start the orchestrator".fg(t.fg).bold(),
    ];
    let said = match room > about.len() + 2 {
        true => format!("  {about}"),
        false => String::new(),
    };
    line.push(pad(&said, room).fg(t.muted));
    line.push("O".fg(t.muted));
    Line::from(line)
}

/// A job's failed run (backlog #527): `■ failed`, its job, how it went
/// and its first line. The blocked color: it's a state.
fn failed_row(
    host: Option<&str>,
    r: &RunReport,
    now: u64,
    width: usize,
    t: &Theme,
) -> Line<'static> {
    let text = [reports::outcome(r), r.headline()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    record_row(
        "■".fg(t.blocked),
        &format!("failed {}", r.job),
        hosted(host, text, t),
        age(r.at_ms, now),
        width,
        t,
    )
}

/// The low-disk row: `■ disk low`, then what's free on each.
fn disk_row(
    host: Option<&str>,
    low: &[valkyrie_proto::LowDisk],
    width: usize,
    t: &Theme,
) -> Line<'static> {
    let text = low
        .iter()
        .map(|d| {
            format!(
                "{} free · {}",
                valkyrie_proto::disk::bytes(d.free),
                short_path(&d.path)
            )
        })
        .collect::<Vec<_>>()
        .join(" · ");
    record_row(
        "■".fg(t.blocked),
        "disk low",
        hosted(host, text, t),
        String::new(),
        width,
        t,
    )
}

/// The install's row (backlog #373): muted, since nothing is blocked on it.
fn doctor_row(findings: &[valkyrie_proto::Finding], width: usize, t: &Theme) -> Line<'static> {
    record_row(
        "■".fg(t.muted),
        "install",
        hosted(None, valkyrie_proto::doctor::summary(findings), t),
        String::new(),
        width,
        t,
    )
}

/// What's wrong with the install in full, for the preview.
fn doctor_lines(findings: &[valkyrie_proto::Finding], t: &Theme) -> Vec<Line<'static>> {
    let mut lines: Vec<Line> = Vec::new();
    for f in findings {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(f.title.clone().fg(t.fg).bold().into());
        lines.extend(f.lines.iter().map(|l| l.clone().fg(t.secondary()).into()));
        lines.extend(f.todo.iter().map(|l| l.clone().fg(t.muted).into()));
        if f.fixable {
            lines.push("`valk doctor --fix` puts it right".fg(t.muted).into());
        }
    }
    lines
}

/// The row of agents waiting for memory: `■ memory low`, how many, then what's
/// free; not a warning when it's only set aside for others that just started.
fn memory_row(
    host: Option<&str>,
    low: Option<&valkyrie_proto::LowMemory>,
    now: u64,
    width: usize,
    t: &Theme,
) -> Line<'static> {
    let Some(low) = low else {
        return Line::default();
    };
    let waiting = low.held.len();
    let (mark, text) = if low.only_set_aside() {
        let text = format!("{waiting} waiting for agents that just started");
        ("■".fg(t.muted), text)
    } else {
        let free = valkyrie_proto::disk::bytes(low.available);
        (
            "■".fg(t.blocked),
            format!("{waiting} waiting · {free} free"),
        )
    };
    let since = low.held.iter().map(|h| h.since_ms).min();
    record_row(
        mark,
        low.title(),
        hosted(host, text, t),
        age(since.unwrap_or_default(), now),
        width,
        t,
    )
}

/// Why agents wait for memory and which, for the preview.
fn memory_lines(low: &valkyrie_proto::LowMemory, t: &Theme) -> Vec<Line<'static>> {
    let shown = valkyrie_proto::disk::bytes;
    let (why, then) = if low.only_set_aside() {
        (
            format!(
                "{} of memory is free, {} of it set aside for agents that just started.",
                shown(low.available),
                shown(low.reserved)
            ),
            "These start shortly, once those have settled. What you start yourself isn't held.",
        )
    } else {
        (
            format!("{}.", low.why()),
            "Close something to make room. What you start yourself isn't held.",
        )
    };
    let mut lines: Vec<Line> = vec![why.fg(t.fg).into(), Line::default()];
    lines.extend(low.held.iter().map(|h| h.what.clone().fg(t.fg).into()));
    lines.push(Line::default());
    lines.push(then.fg(t.secondary()).into());
    lines
}

/// The Filed row: `■ 8 to accept`, then how many in each repo (#435).
fn filed_row(
    host: Option<&str>,
    filed: &[&Item],
    now: u64,
    width: usize,
    t: &Theme,
) -> Line<'static> {
    let mut repos: Vec<(String, usize)> = Vec::new();
    for item in filed {
        let repo = item.project.as_deref().map_or("no repo".into(), base_name);
        match repos.iter_mut().find(|(r, _)| *r == repo) {
            Some((_, n)) => *n += 1,
            None => repos.push((repo, 1)),
        }
    }
    let text = repos
        .iter()
        .map(|(r, n)| format!("{r} {n}"))
        .collect::<Vec<_>>()
        .join(" · ");
    let since = filed.first().map_or(0, |i| i.created);
    record_row(
        "■".fg(t.accent_dim()),
        &format!("{} to accept", filed.len()),
        hosted(host, text, t),
        age(since * 1000, now),
        width,
        t,
    )
}

/// The low disks in full, for the preview.
fn disk_lines(low: &[valkyrie_proto::LowDisk], t: &Theme) -> Vec<Line<'static>> {
    low.iter()
        .map(|d| {
            Line::from(vec![
                format!(
                    "{} free of {}  ",
                    valkyrie_proto::disk::bytes(d.free),
                    valkyrie_proto::disk::bytes(d.total)
                )
                .fg(t.fg),
                short_path(&d.path).fg(t.muted),
            ])
        })
        .chain([
            Line::default(),
            "Agents' worktrees build their own target/, up to 24 GB each."
                .fg(t.secondary())
                .into(),
        ])
        .collect()
}

/// The filed items, a line each, for the preview.
fn filed_lines(filed: &[&Item], t: &Theme) -> Vec<Line<'static>> {
    filed
        .iter()
        .map(|i| {
            let repo = i.project.as_deref().map_or("no repo".into(), base_name);
            Line::from(vec![
                format!("{repo}#{}  ", i.number).fg(t.muted),
                i.title.clone().fg(t.fg),
            ])
        })
        .collect()
}

/// Whether the step offered on `q` waits for the plan's quota (backlog #306).
pub(crate) fn step_held(q: &QueueItem) -> bool {
    let step = q.flag.as_ref().and_then(|f| f.step.as_ref());
    step.is_some_and(|s| s.held.is_some())
}

/// `held: the week's quota is at 100%, resets Thu 08:00`.
pub(crate) fn held_line(held: &valkyrie_proto::QuotaHeld) -> String {
    held_at(held, now_ms() / 1000, &jiff::tz::TimeZone::system())
}

/// When what's held resets, in local time.
pub(crate) fn held_until(held: &valkyrie_proto::QuotaHeld) -> Option<String> {
    let tz = jiff::tz::TimeZone::system();
    let at = held.resets_at?;
    Some(reset_time(at, now_ms() / 1000, &tz))
}

fn held_at(held: &valkyrie_proto::QuotaHeld, now_secs: u64, tz: &jiff::tz::TimeZone) -> String {
    match held.resets_at {
        Some(at) => format!(
            "held: {}, resets {}",
            held.why,
            reset_time(at, now_secs, tz)
        ),
        None => format!("held: {}", held.why),
    }
}

/// `said` after what it holds up (backlog #758): first, so a narrow row keeps it.
fn holding_first(holds: u32, said: String) -> String {
    match valkyrie_proto::holding_up(holds) {
        Some(holding) if said.is_empty() => holding,
        Some(holding) => format!("{holding} · {said}"),
        None => said,
    }
}

/// `holding up 2 pieces` on a line of its own, for a detail pane.
fn holding_line(holds: u32, t: &Theme) -> Option<Line<'static>> {
    valkyrie_proto::holding_up(holds).map(|h| Line::from(h.fg(t.fg)))
}

/// A move in full, for the preview.
fn move_lines(m: &valkyrie_proto::Move, t: &Theme) -> Vec<Line<'static>> {
    let mut lines = vec![
        Line::from(m.text.clone().fg(t.fg).bold()),
        Line::from(m.what.clone().fg(t.secondary())),
    ];
    lines.extend(holding_line(m.holds, t));
    if m.from.len() > 1 {
        lines.push(Line::from(
            format!("said by {} sessions", m.from.len()).fg(t.muted),
        ));
    }
    lines.extend(m.marks.iter().map(|k| Line::from(k.clone().fg(t.needs))));
    lines
}

/// A move's row (backlog #359): the verb and its object as the name, then what
/// the work is and any ⚠ the facts raised.
fn move_row(
    host: Option<&str>,
    m: &valkyrie_proto::Move,
    now: u64,
    width: usize,
    t: &Theme,
) -> Line<'static> {
    let mut text = hosted(host, holding_first(m.holds, m.what.clone()), t);
    if m.from.len() > 1 {
        text.push(format!(" · {} sessions", m.from.len()).fg(t.muted));
    }
    for mark in &m.marks {
        text.push(format!(" {mark}").fg(t.needs));
    }
    record_row(
        match m.quiet {
            true => "■".fg(t.accent),
            false => "●".fg(t.needs),
        },
        &m.text,
        text,
        age(m.since(), now),
        width,
        t,
    )
}

/// What Enter on a move opens, for its hint.
fn move_door_word(m: &valkyrie_proto::Move) -> &'static str {
    use valkyrie_proto::{Door, MoveKind};
    if let Some(ask) = &m.ask {
        return asks::reads(ask.of);
    }
    match m.door {
        Door::Pr { .. } if m.kind == MoveKind::Merge => "review run",
        Door::Pr { .. } => "open PR",
        Door::Doc { .. } => "read plan",
        Door::Item { .. } if m.quiet => "answer",
        Door::Item { .. } if m.is_mockup() => "see mockup",
        Door::Item { .. } if m.kind == MoveKind::Approve => "read intent",
        Door::Item { .. } => "show item",
        Door::Session { .. } | Door::Resume { .. } => "open",
    }
}

/// What `a` does on a move, when the Inbox can do it itself.
fn move_verb(m: &valkyrie_proto::Move) -> Option<&'static str> {
    use valkyrie_proto::{Door, MoveKind};
    if m.ask.is_some() {
        return None;
    }
    match (m.kind, &m.door) {
        (MoveKind::Approve, Door::Doc { .. }) => Some("approve"),
        (MoveKind::Ship, Door::Item { .. }) => Some("ship"),
        (MoveKind::Accept, Door::Item { .. }) => Some("accept"),
        _ => None,
    }
}

fn record_row(
    mark: Span<'static>,
    name: &str,
    text: Vec<Span<'static>>,
    age: String,
    width: usize,
    t: &Theme,
) -> Line<'static> {
    let mut line = inbox_row(
        (Stand::Resting, 0),
        (None, name, false),
        Path::new(""),
        text,
        age,
        width,
        t,
    );
    line.spans[2] = Span::styled(format!("{} ", mark.content), mark.style);
    line
}

/// A repository's folder name: `api` for `~/repos/api`.
fn base_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// The name most of `names` are, when more than half are: a list says it once, at the
/// top, and its rows name only the others (#686).
fn usual(names: impl Iterator<Item = String>) -> Option<String> {
    let mut counts = std::collections::BTreeMap::<String, usize>::new();
    let mut all = 0;
    for name in names {
        *counts.entry(name).or_default() += 1;
        all += 1;
    }
    let (name, most) = counts.into_iter().max_by_key(|(_, n)| *n)?;
    (most * 2 > all).then_some(name)
}

/// The app's name on the strip.
const WORDMARK: &str = " VALKYRIE";

/// What an Inbox row's text keeps, in cells, beside a name too long for both.
const INBOX_TEXT: usize = 16;
/// The same when it starts with `holding up 2 pieces` (#758): enough for that whole.
const HOLDING_TEXT: usize = 20;

/// What a row's stage takes, in cells: the gap before it, and one for each stage.
const STAGE_CELLS: usize = 2 + FlowStage::ALL.len();

/// How far a session's item is, as four small squares; blank without one.
fn stage_cells(stage: Option<&FlowStage>, t: &Theme) -> Span<'static> {
    let Some(at) = stage else {
        return " ".repeat(STAGE_CELLS).into();
    };
    let squares = FlowStage::ALL.map(|s| if s <= *at { '▪' } else { '▫' });
    format!("  {}", squares.iter().collect::<String>()).fg(t.dim())
}

/// An Inbox row: a gutter for the cursor, a session's tab number (faint; the
/// Alt+digit that goes to it, 1–9), the marker, the name (bold, italic when it's the agent's
/// topic), then one line and the age, both right-aligned. The name takes what the
/// line leaves (#686); the repo (faint) goes before the line where it all fits. The
/// path, command and adapter are the detail's, not the row's.
fn inbox_row(
    (stand, spin): (Stand, usize),
    (tab, name, auto): (Option<usize>, &str, bool),
    cwd: &Path,
    text: Vec<Span<'static>>,
    age: String,
    width: usize,
    t: &Theme,
) -> Line<'static> {
    let repo = cwd
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Alt+1–9 reach the first nine tabs; past them the column stays blank.
    let tab = tab
        .filter(|&i| i < 9)
        .map_or(" ".into(), |i| (i + 1).to_string());
    let mut spans = vec![
        " ".into(),
        format!("{tab} ").fg(t.dim()),
        format!("{} ", stand_icon(stand, spin)).fg(t.stand(stand)),
    ];
    let used: usize = spans.iter().map(Span::width).sum();
    let age = format!(" {age:>4} ");
    let room = width.saturating_sub(used + age.width());
    let mut text = text;
    // A line can start with what set it off from something before it.
    if let Some(first) = text.first_mut() {
        first.content = first.content.trim_start().to_string().into();
    }
    let said: usize = text.iter().map(Span::width).sum();
    // The repo, whole or not at all: cut to a few letters it says nothing.
    let gap = if said == 0 { 0 } else { " · ".width() };
    if !repo.is_empty() && name.width() + 2 + repo.width() + gap + said <= room {
        if gap > 0 {
            text.insert(0, " · ".fg(t.muted));
        }
        text.insert(0, repo.fg(t.muted));
    }
    let said: usize = text.iter().map(Span::width).sum();
    let keep = if said == 0 {
        0
    } else {
        let holding = text.iter().any(|s| s.content.starts_with("holding up "));
        said.min(if holding { HOLDING_TEXT } else { INBOX_TEXT }) + 2
    };
    let name = fit(name, room.saturating_sub(keep));
    let mut left = room.saturating_sub(name.width());
    let name = name.fg(t.fg).bold();
    spans.push(if auto { name.italic() } else { name });
    // At least two cells between the name and the line, which ends at the age.
    let gap = left.saturating_sub(said).max(2).min(left);
    spans.push(" ".repeat(gap).into());
    left -= gap;
    for span in text {
        if left == 0 {
            break;
        }
        let cut = fit(&span.content, left);
        left -= cut.width();
        spans.push(Span::styled(cut, span.style));
    }
    spans.push(" ".repeat(left).into());
    spans.push(age.fg(t.muted));
    Line::from(spans)
}

fn inbox_queue_row(
    host: Option<&str>,
    q: &QueueItem,
    tab: Option<usize>,
    now: u64,
    spin: usize,
    width: usize,
    t: &Theme,
) -> Line<'static> {
    let s = &q.status;
    // Its agent's wrap-up, once its turn ended, says more than the guessed summary.
    let said = valkyrie_proto::wrap::shown(s.state, q.wrap.as_ref(), q.work.as_ref())
        .or_else(|| s.summary.clone())
        .unwrap_or_default();
    let mut text = hosted(host, holding_first(q.holds, said), t);
    // The supervisor's offer on a flag: `a` takes it, here only.
    if host.is_none()
        && let Some(step) = q.flag.as_ref().and_then(|f| f.step.as_ref())
    {
        text.push("  → ".fg(t.muted));
        match &step.held {
            Some(_) => text.push(format!("held: {}", step.action.label()).fg(t.muted)),
            None => text.push(step.action.label().fg(t.accent).bold()),
        }
    }
    if let Some(report) = &q.report {
        text.push("  ▸ ".fg(t.muted));
        text.push(report.clone().fg(t.secondary()));
    }
    inbox_row(
        (Stand::of(s.state), spin),
        (tab, &q.name, q.auto_name),
        &q.cwd,
        text,
        age(s.since_ms, now),
        width,
        t,
    )
}

/// A personal job's run (backlog #529): Chat lists it while it goes, never the
/// Inbox. The daemon that owns the job decided the place (#526).
pub(crate) fn personal_run(s: &SessionInfo) -> bool {
    s.unattended
        .as_ref()
        .is_some_and(|run| run.place == valkyrie_proto::Place::Personal)
}

fn inbox_session_row(
    s: &SessionInfo,
    tab: Option<usize>,
    now: u64,
    spin: usize,
    width: usize,
    t: &Theme,
) -> Line<'static> {
    let mut text = Vec::new();
    let state = match s.exited {
        None => s.status.state,
        Some(code) => {
            let word = code.map_or("exited".into(), |c| format!("exited {c}"));
            text.push(format!("{word} ").fg(t.muted));
            AgentState::Exited
        }
    };
    if s.clients > 0 {
        text.push("◉ ".fg(t.muted));
    }
    // A project job's run (backlog #529); a scheduled one's name says it already.
    if let Some(run) = &s.unattended
        && !s.name.starts_with("job: ")
    {
        text.push(format!("job {}", run.job).fg(t.muted));
        if s.status.summary.is_some() || s.wrap.is_some() {
            text.push(" · ".fg(t.muted));
        }
    }
    let summary = if state == AgentState::Paused {
        Some(paused_line(
            &s.status,
            now / 1000,
            &jiff::tz::TimeZone::system(),
        ))
    } else {
        // Its agent's wrap-up, once its turn ended, says more than the guessed one.
        valkyrie_proto::wrap::shown(s.status.state, s.wrap.as_ref(), s.work.as_ref())
            .or_else(|| s.status.summary.clone())
    };
    if let Some(summary) = summary {
        if !text.is_empty() && s.exited.is_some() {
            text.push("  ".into());
        }
        text.push(summary.fg(t.secondary()));
    }
    // What it published on its tab with `valk status`.
    if let Some(report) = &s.report {
        text.push("  ▸ ".fg(t.muted));
        text.push(report.clone().fg(t.secondary()));
    }
    if s.status.agent != "generic" && !s.status.hooked {
        text.push("  no hooks yet".fg(t.secondary()).italic());
    }
    // A cheap model's second look at it while it's stuck (backlog #352): words,
    // in the text's own color, since it says nothing of its state.
    if let Some(ghost) = &s.ghost {
        text.push("  · ".fg(t.muted));
        text.push(ghost.clone().fg(t.secondary()));
    }
    // Another live agent's work conflicts with this one's. Being
    // untangled carries its own ⇄ (backlog #349); a bare overlap gets ⚠.
    if let Some(overlap) = &s.overlap {
        // A warning, not a state: the glyph says so, the stuck color would lie.
        let glyph = if overlap.starts_with('⇄') {
            "  "
        } else {
            "  ⚠ "
        };
        text.push(glyph.fg(t.secondary()));
        text.push(overlap.clone().fg(t.secondary()));
    }
    inbox_row(
        (s.stands(), spin),
        (tab, &s.name, s.auto_name),
        &s.cwd,
        text,
        age(s.status.since_ms, now),
        width,
        t,
    )
}

/// The home screen's rename prompt.
fn rename_line(id: SessionId, typed: &edit::LineEdit, t: &Theme) -> Line<'static> {
    let mut spans = vec![format!(" rename #{id} ").fg(t.accent).bold(), " ".into()];
    spans.extend(typed.spans(NAME_MAX + 1, t));
    if typed.text().is_empty() {
        spans.push(" blank: its folder's name ".fg(t.muted));
    }
    for (key, what) in [("↩", "save"), ("esc", "cancel")] {
        spans.push(" ".into());
        spans.push(format!(" {key} ").fg(t.accent).bold());
        spans.push(format!(" {what}").fg(t.dim()));
    }
    Line::from(spans).style(style::Style::new().bg(t.panel))
}

/// What the attached bar's key hints are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BarMode {
    Session,
    Tabs,
    Menu,
    Renaming,
    Reviewing,
}

/// What a click on the bar under a session does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BarClick {
    Action(Action),
    /// The `keys` chip: the sheet of every key.
    Help,
}

/// The bar under a session, and the columns (from, to) its chips are clicked in.
struct Bar {
    line: Line<'static>,
    clicks: Vec<(u16, u16, BarClick)>,
}

/// The attached pane's place in a split tab, for the bar.
#[derive(Debug, Clone, Copy)]
struct BarPanes {
    at: usize,
    of: usize,
    zoomed: bool,
}

/// The bar under an attached session: its one key says where the rest are, until
/// you're in tab mode, a menu or a rename.
#[allow(clippy::too_many_arguments)]
fn attached_bar(
    view: &Attached,
    place: &str,
    panes: Option<BarPanes>,
    mode: BarMode,
    need_you: usize,
    cols: u16,
    t: &Theme,
    map: &Keymap,
) -> Bar {
    let width = |spans: &[Span]| spans.iter().map(|s| s.width() as u16).sum::<u16>();
    let mut clicks = Vec::new();
    // Left: the name, its state, and where it works (spec: Attached).
    let name = format!(" {} ", view.name).fg(t.fg).bold();
    let mut spans = vec![if view.auto_name { name.italic() } else { name }];
    match (view.exited, &view.status) {
        (Some(code), _) => {
            let code = code.map(|c| format!(" {c}")).unwrap_or_default();
            spans.push(
                format!(" × exited{code} · any key returns ")
                    .fg(t.blocked)
                    .bold(),
            );
        }
        (None, Some(s)) => {
            let stand = view.stand.unwrap_or_else(|| Stand::of(s.state));
            let color = t.stand(stand);
            spans.push(
                format!(" {} {} ", stand_icon(stand, 0), stand_word(stand, s.state))
                    .fg(color)
                    .bold(),
            );
        }
        (None, None) => {}
    }
    // Where it works gives way first when the bar is short of room.
    let place_at = (!place.is_empty()).then(|| {
        spans.push(format!(" {place} ").fg(t.muted));
        spans.len() - 1
    });
    // Zoomed, the bar says so, and which pane it is; a click shows the split.
    if let Some(p) = panes.filter(|p| p.zoomed) {
        let from = width(&spans);
        spans.push(format!(" ⊡ zoomed {}/{} ", p.at, p.of).fg(t.accent).bold());
        clicks.push((from, width(&spans), BarClick::Action(Action::Zoom)));
        spans.push(" ".into());
    }
    if let Some(page) = &view.scroll {
        let up = page.history - page.from_top;
        spans.push(
            format!(" ↑ {up}/{} lines back ", page.history)
                .fg(t.accent)
                .bold(),
        );
        spans.push(" q live ".fg(t.muted));
    }
    if let Some((notice, until)) = &view.notice
        && Instant::now() < *until
    {
        spans.push(format!(" {notice} ").fg(t.done).bold());
    }
    // Right: the one count and how to answer it, then the way to everything
    // else and the way home, as plain hints: no chips (spec: Attached). A
    // prompt's keys (rename, the pane menu) take their place while it's open.
    let label = |action: Action| map.get(action).map(|k| k.label());
    let mut right: Vec<(Span, Option<BarClick>)> = Vec::new();
    let key = |k: String| format!("{k} ").fg(t.accent).bold();
    let what = |w: &str| format!("{w}   ").fg(t.dim());
    match mode {
        BarMode::Session | BarMode::Tabs => {
            if need_you > 0 {
                right.push((
                    format!("● {need_you} need you ").fg(t.needs).bold(),
                    Some(BarClick::Action(Action::Home)),
                ));
                right.push(("  ".into(), None));
            }
            if mode == BarMode::Tabs {
                right.push((key("esc".into()), None));
                right.push((what("back"), None));
            } else if let Some(k) = label(Action::Tabs) {
                // Only where every key is, tab mode's key then `?` (a bare `?` is
                // the session's). A click opens it.
                right.push((key(format!("{k} ?")), Some(BarClick::Help)));
                right.push((what("keys"), Some(BarClick::Help)));
            }
        }
        BarMode::Menu | BarMode::Renaming => {
            let keys: &[(&str, &str)] = if mode == BarMode::Menu {
                &[("↩", "pick"), ("esc", "close menu")]
            } else {
                &[("↩", "save"), ("esc", "cancel")]
            };
            for (k, w) in keys {
                right.push((key(k.to_string()), None));
                right.push((what(w), None));
            }
        }
        // The list's own border has its keys.
        BarMode::Reviewing => {}
    }
    let right_width: u16 = right.iter().map(|(s, _)| s.width() as u16).sum();
    // Short of room, the place is cut so the right side (the count and the way
    // out) stays on the bar (backlog #284).
    let over = (width(&spans) + right_width).saturating_sub(cols);
    if over > 0
        && let Some(at) = place_at
    {
        let room = (spans[at].width() as u16).saturating_sub(over + 2) as usize;
        spans[at] = match room {
            0 => "".into(),
            room => format!(" {} ", fit(place, room)).fg(t.muted),
        };
    }
    let pad = cols.saturating_sub(width(&spans) + right_width);
    spans.push(" ".repeat(pad as usize).into());
    for (span, click) in right {
        let from = width(&spans);
        spans.push(span);
        if let Some(click) = click {
            clicks.push((from, width(&spans), click));
        }
    }
    Bar {
        line: Line::from(spans).style(style::Style::new().bg(t.panel)),
        clicks,
    }
}

/// `~/repos/x` for paths under `$HOME`.
/// The user scope's root: habits that hold in every project, not a
/// directory. Matches `valkyrie_context::project::USER`.
const USER_SCOPE: &str = "~user";

/// How a decision's scope is named in a review: "your habits" for the user's,
/// else `path` named by `project`.
fn scope_name(path: &std::path::Path, project: fn(&std::path::Path) -> String) -> String {
    match path.as_os_str() == USER_SCOPE {
        true => "your habits".into(),
        false => project(path),
    }
}

fn short_path(path: &std::path::Path) -> String {
    let home = valkyrie_proto::home_dir();
    if path.starts_with(&home) && home.as_os_str().len() > 1 {
        let rest = path.strip_prefix(&home).unwrap();
        if rest.as_os_str().is_empty() {
            return "~".into();
        }
        return format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display());
    }
    path.display().to_string()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// `42s`, `5m`, `3h`, `2d`.
/// A rate-limited session's line: `paused · 5-hour limit · resets 00:20`, the day
/// too when the reset is a day or more off (`resets Thu 08:00`).
fn paused_line(s: &AgentStatus, now_secs: u64, tz: &jiff::tz::TimeZone) -> String {
    let window = s.summary.as_deref().unwrap_or("rate limit");
    let Some(at) = s.resets_at else {
        return format!("paused · {window}");
    };
    format!(
        "paused · {window} · resets {}",
        reset_time(at, now_secs, tz)
    )
}

/// When a quota window resets: `00:20`, the day too when it's a day or more off
/// (`Thu 08:00`).
fn reset_time(at: u64, now_secs: u64, tz: &jiff::tz::TimeZone) -> String {
    jiff::Timestamp::from_second(at as i64)
        .map(|ts| {
            let format = if at.saturating_sub(now_secs) >= 86_400 {
                "%a %H:%M"
            } else {
                "%H:%M"
            };
            ts.to_zoned_datetime(tz.clone())
                .strftime(format)
                .to_string()
        })
        .unwrap_or_default()
}

fn age(since_ms: u64, now_ms: u64) -> String {
    let s = now_ms.saturating_sub(since_ms) / 1000;
    match s {
        // Not seconds: a label that changes every second keeps the TUI writing.
        0..60 => "<1m".into(),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

impl Attached {
    fn apply(&mut self, update: ScreenUpdate) {
        let height = update.size.rows as usize;
        self.cols = update.size.cols;
        if update.full || self.rows.len() != height {
            self.rows = (0..height as u16)
                .map(|y| Row {
                    y,
                    spans: Vec::new(),
                    wrapped: false,
                })
                .collect();
        }
        for row in update.rows {
            let y = row.y as usize;
            if y < self.rows.len() {
                self.rows[y] = row;
            }
        }
        self.cursor = update
            .cursor
            .visible
            .then_some((update.cursor.x, update.cursor.y));
        self.shape = update.cursor.shape;
        self.modes = update.modes;
        self.title = update.title;
    }
}

/// Draws a session's rows in `area`: with `theme`, its default and ANSI colors are
/// the theme's (blank cells too), else the outer terminal's.
fn render_rows(rows: &[Row], area: Rect, buf: &mut ratatui::buffer::Buffer, theme: Option<&Theme>) {
    if let Some(t) = theme {
        buf.set_style(area, style::Style::new().fg(t.fg).bg(t.bg));
    }
    for row in rows {
        if row.y >= area.height {
            continue;
        }
        for span in &row.spans {
            if span.x >= area.width {
                continue;
            }
            let max = (area.width - span.x) as usize;
            buf.set_stringn(
                area.x + span.x,
                area.y + row.y,
                &span.text,
                max,
                to_style(span.style, theme),
            );
        }
    }
}

/// Shows a mouse selection as reversed cells.
fn highlight(sel: &Selection, area: Rect, buf: &mut ratatui::buffer::Buffer) {
    for y in 0..area.height {
        for x in 0..area.width {
            if sel.contains(x, y) {
                let cell = &mut buf[(area.x + x, area.y + y)];
                cell.modifier.toggle(Modifier::REVERSED);
            }
        }
    }
}

fn to_style(s: Style, theme: Option<&Theme>) -> style::Style {
    let mut out = style::Style::new()
        .fg(to_color(s.fg, theme.map(|t| t.fg), theme))
        .bg(to_color(s.bg, theme.map(|t| t.bg), theme));
    for (flag, m) in [
        (Style::BOLD, Modifier::BOLD),
        (Style::ITALIC, Modifier::ITALIC),
        (Style::UNDERLINE, Modifier::UNDERLINED),
        (Style::INVERSE, Modifier::REVERSED),
        (Style::DIM, Modifier::DIM),
        (Style::HIDDEN, Modifier::HIDDEN),
        (Style::STRIKEOUT, Modifier::CROSSED_OUT),
    ] {
        if s.flags & flag != 0 {
            out = out.add_modifier(m);
        }
    }
    out
}

/// `default` stands in for the program's default color, and `theme` supplies the
/// 16 ANSI colors; without them the outer terminal's are used.
fn to_color(c: Color, default: Option<style::Color>, theme: Option<&Theme>) -> style::Color {
    match c {
        Color::Default => default.unwrap_or(style::Color::Reset),
        Color::Indexed(i) => match theme {
            Some(t) if i < 16 => t.ansi[i as usize],
            _ => style::Color::Indexed(i),
        },
        Color::Rgb(r, g, b) => style::Color::Rgb(r, g, b),
    }
}

/// This terminal's cell size in pixels, if it reports its pixel size (Ghostty does,
/// and SSH forwards it).
pub fn cell_pixels() -> Option<(u16, u16)> {
    let ws = ratatui::crossterm::terminal::window_size().ok()?;
    (ws.width > 0 && ws.height > 0 && ws.columns > 0 && ws.rows > 0)
        .then(|| (ws.width / ws.columns, ws.height / ws.rows))
}

/// The session gets the whole terminal minus the status bar.
pub fn session_size() -> Result<Size> {
    let (cols, rows) = ratatui::crossterm::terminal::size()?;
    Ok(Size {
        cols,
        rows: rows.saturating_sub(1).max(1),
    })
}

/// What `sync_paste` writes for bracketed paste (`h` or `l`), if anything: it only
/// acts when a prompt opens or closes, and leaves paste on when the program wants it.
fn paste_change(want: bool, forced: bool, program: bool) -> Option<char> {
    (want != forced).then_some(if want || program { 'h' } else { 'l' })
}

/// `m` with bracketed paste on when a backlog prompt forces it.
fn forced_modes(mut m: Modes, forced: bool) -> Modes {
    m.bracketed_paste |= forced;
    m
}

/// Mirrors the program's input modes.
fn write_modes(m: Modes, shape: Option<CursorShape>) -> Result<()> {
    let flag = |on: bool| if on { 'h' } else { 'l' };
    let mut out = term::outer();
    write!(
        out,
        "\x1b[?1{}\x1b[?2004{}\x1b[?1004{}{}",
        flag(m.app_cursor),
        flag(m.bracketed_paste),
        flag(m.focus_events),
        if m.app_keypad { "\x1b=" } else { "\x1b>" },
    )?;
    if let Some(shape) = shape {
        let style = match shape {
            CursorShape::Block => SetCursorStyle::SteadyBlock,
            CursorShape::Underline => SetCursorStyle::SteadyUnderScore,
            CursorShape::Beam => SetCursorStyle::SteadyBar,
        };
        execute!(out, style)?;
    }
    out.flush()?;
    Ok(())
}

/// The mouse off, for leaving. Valkyrie takes it on the home screen
/// (`App::capture_home`) and, while attached, first (`App::update_capture`).
fn release_mouse() -> Result<()> {
    let mut out = term::outer();
    write!(out, "{}", mouse::CAPTURE_OFF)?;
    out.flush()?;
    Ok(())
}

/// Back to what a plain shell expects: no mirrored input modes, the user's cursor shape.
fn reset_terminal_modes() -> Result<()> {
    write_modes(Modes::default(), None)?;
    release_mouse()?;
    // The session's images must not stay over the home screen (or the shell).
    write!(term::outer(), "{CLEAR_IMAGES}")?;
    execute!(term::outer(), SetCursorStyle::DefaultUserShape)?;
    Ok(())
}

/// `bytes` without the terminal's focus reports, and whether one said it's back in
/// focus. A paste keeps its bytes.
fn take_focus(bytes: Vec<u8>) -> (Vec<u8>, bool) {
    const BACK: &[u8] = b"\x1b[I";
    const AWAY: &[u8] = b"\x1b[O";
    let has = |what: &[u8]| bytes.windows(what.len()).any(|w| w == what);
    if has(b"\x1b[200~") || !(has(BACK) || has(AWAY)) {
        return (bytes, false);
    }
    let (mut typed, mut back) = (Vec::new(), false);
    let mut rest = &bytes[..];
    while !rest.is_empty() {
        let key = next_key(rest);
        rest = &rest[key.len()..];
        match key {
            BACK => back = true,
            AWAY => {}
            key => typed.extend_from_slice(key),
        }
    }
    (typed, back)
}

/// The first key in `bytes`: a CSI or SS3 sequence, a lone Esc, or one byte.
fn next_key(bytes: &[u8]) -> &[u8] {
    match bytes {
        [0x1b, b'[', rest @ ..] => {
            // A final byte ends it, an embedded Esc cuts it short (that Esc is the
            // next key), and nothing else does: a stray `ESC [` can't swallow what follows.
            let end = rest
                .iter()
                .position(|b| (0x40..=0x7e).contains(b) || *b == 0x1b)
                .map_or(bytes.len(), |i| if rest[i] == 0x1b { i + 2 } else { i + 3 });
            &bytes[..end]
        }
        [0x1b, b'O', _, ..] => &bytes[..3],
        [] => bytes,
        _ => &bytes[..1],
    }
}

/// Window size changes: SIGWINCH on unix. Windows sends none to a program reading
/// VT input, so there the size is looked at a few times a second.
struct Resizes {
    #[cfg(unix)]
    signal: tokio::signal::unix::Signal,
    #[cfg(windows)]
    every: tokio::time::Interval,
    #[cfg(windows)]
    last: Option<(u16, u16)>,
}

impl Resizes {
    fn new() -> Result<Self> {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            Ok(Self {
                signal: signal(SignalKind::window_change())?,
            })
        }
        #[cfg(windows)]
        {
            let mut every = tokio::time::interval(Duration::from_millis(200));
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            Ok(Self {
                every,
                last: ratatui::crossterm::terminal::size().ok(),
            })
        }
    }

    async fn recv(&mut self) -> Option<()> {
        #[cfg(unix)]
        return self.signal.recv().await;
        #[cfg(windows)]
        loop {
            self.every.tick().await;
            let now = ratatui::crossterm::terminal::size().ok();
            if now != self.last {
                self.last = now;
                return Some(());
            }
        }
    }
}

/// Keys as the VT sequences a unix terminal sends (Windows Terminal and conhost
/// translate them), so input passes through to sessions the same way. Raw mode
/// is crossterm's; this adds VT input, and VT output for the escapes written
/// directly.
#[cfg(windows)]
fn vt_input() {
    use windows_sys::Win32::System::Console::{
        DISABLE_NEWLINE_AUTO_RETURN, ENABLE_VIRTUAL_TERMINAL_INPUT,
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE, SetConsoleMode,
    };
    // SAFETY: console mode calls on our own standard handles.
    unsafe {
        for (handle, add) in [
            (STD_INPUT_HANDLE, ENABLE_VIRTUAL_TERMINAL_INPUT),
            (
                STD_OUTPUT_HANDLE,
                ENABLE_VIRTUAL_TERMINAL_PROCESSING | DISABLE_NEWLINE_AUTO_RETURN,
            ),
        ] {
            let handle = GetStdHandle(handle);
            let mut mode = 0;
            if GetConsoleMode(handle, &mut mode) != 0 {
                SetConsoleMode(handle, mode | add);
            }
        }
    }
}

/// Blocking stdin reader on its own thread; raw mode means each read is what the
/// terminal sent, so escape sequences arrive whole in practice.
fn stdin_bytes() -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel(64);
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut buf = [0u8; 4096];
        while let Ok(n) = stdin.read(&mut buf) {
            if n == 0 || tx.blocking_send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    rx
}

/// Where the home screen's cursor is, by item rather than row (`App::anchor`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Anchor {
    /// The Decide or Filed row.
    Record(InboxRow),
    /// A session, by its ask in Needs you, else its row under Sessions.
    Session(Option<SessionId>),
    /// A session's row under Sessions.
    Listed(SessionId),
    /// A move, by its kind and text (backlog #359).
    Move(valkyrie_proto::MoveKind, String),
    /// Another host's move: which host, and as `Move`.
    FarMove(usize, valkyrie_proto::MoveKind, String),
}

/// A row of the Inbox (spec: Inbox).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InboxRow {
    /// "+ New session": the composer (backlog #276), under what waits on you (#687).
    Compose,
    /// Starts the orchestrator (backlog #584), under the composer while none runs.
    Orchestrator,
    /// A disk running low on space (backlog #300), every such disk as one row.
    Disk,
    /// Agents held back for want of memory (backlog #593), as one row.
    Memory,
    /// What's wrong with the install (backlog #373), as one row: listed last and
    /// never counted.
    Doctor,
    /// A session waiting on you, by its place in the queue.
    Queue(usize),
    /// Something only you can do that a session's work leaves (backlog #359), by
    /// its place in the moves.
    Move(usize),
    /// Decisions agents proposed, as one row.
    Decide,
    /// A job an agent proposed (backlog #522), by its id: a row each, since
    /// each is approved on its own spec.
    Job(u64),
    /// A job's latest failed run (backlog #527), by its report's id: it
    /// waits on you until the report is opened or the job runs again.
    Failed(u64),
    /// Items agents filed, not triaged, as one row.
    Filed,
    /// An unattended run's unread report (backlog #450), by its id: listed
    /// apart from Needs you, never waiting on you.
    Report(u64),
    /// A session not waiting on you.
    Session(SessionId),
    /// What waits on you on another host (backlog #541), by its place in `far`:
    /// read here, answered there over `valk --remote`.
    Far(usize, far::Row),
}

/// Whether a report is a failed run waiting in Needs you (backlog #527).
pub(crate) fn report_waits(r: &RunReport) -> bool {
    r.waiting && !r.read && !r.ok
}

/// A row that waits on you: Needs you's rows, not the composer or a session
/// below them.
fn waits(row: &InboxRow) -> bool {
    !matches!(
        row,
        InboxRow::Session(_) | InboxRow::Compose | InboxRow::Orchestrator | InboxRow::Report(_)
    )
}

/// The install's upkeep: in Needs you, but nothing is blocked on it (#373).
fn upkeep(row: &InboxRow) -> bool {
    matches!(row, InboxRow::Doctor)
}

/// The supervisor at a glance (`App::glance`).
#[derive(Debug, Clone, PartialEq)]
struct Glance {
    on: bool,
    watching: usize,
    last: Option<valkyrie_proto::SupervisorEntry>,
}

/// What a place on the home screen is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    /// A row of the selection (proposals, queue, sessions).
    Row(usize),
    /// A chip or panel that does what this key does.
    Key(HomeKey),
    /// The preview panel: the wheel scrolls a proposal's text there.
    Preview,
    /// A section's name on the strip.
    Section(Section),
    /// One of its tabs, on the row under it.
    Tab(PageTab),
}

/// The sections of home (spec: Four sections; Chat, Jobs and Flow came later), each a page; the Inbox,
/// which people see as "Home" (#581), is home itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Inbox,
    /// How what's under way is going (backlog #538).
    Flow,
    Backlog,
    Chat,
    Jobs,
    Memory,
    History,
}

impl Section {
    const ALL: [Section; 7] = [
        Section::Inbox,
        Section::Flow,
        Section::Backlog,
        Section::Chat,
        Section::Jobs,
        Section::Memory,
        Section::History,
    ];

    fn name(self) -> &'static str {
        match self {
            Section::Inbox => "Home",
            Section::Chat => "Chat",
            Section::Backlog => "Backlog",
            Section::Flow => "Flow",
            Section::Jobs => "Jobs",
            Section::Memory => "Memory",
            Section::History => "History",
        }
    }

    /// The key after `g` that goes there, as on the web.
    fn key(self) -> &'static [u8] {
        match self {
            Section::Inbox => b"i",
            Section::Chat => b"c",
            Section::Backlog => b"b",
            Section::Flow => b"w",
            Section::Jobs => b"j",
            Section::Memory => b"m",
            Section::History => b"h",
        }
    }
}

/// One of a section's tabs (backlog #750). Board and Features are the backlog page's
/// rows drawn their own way; the others are pages of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageTab {
    Sessions,
    Watch,
    Board,
    Features,
    PullRequests,
    Memory(MemoryTab),
}

/// One of Memory's tabs: Decisions and Skills are the memory page's;
/// Docs and Wiki are pages of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemoryTab {
    Page(memory::Tab),
    Docs,
    Wiki,
}

/// Memory's tabs in the order `]` goes through them (spec: Memory).
const MEMORY_TABS: [MemoryTab; 6] = [
    MemoryTab::Page(memory::Tab::Decisions),
    MemoryTab::Page(memory::Tab::Review),
    MemoryTab::Page(memory::Tab::Skills),
    MemoryTab::Docs,
    MemoryTab::Wiki,
    MemoryTab::Page(memory::Tab::Lessons),
];

/// A section page set aside while you're in a session you opened from it. Each
/// is boxed: the pages differ a lot in size, more so on some platforms.
enum Parked {
    Backlog(Box<backlog::Page>),
    Watch(Box<watch::Page>),
    Wiki(Box<wiki::Page>),
    Digest(Box<digest::Page>),
    Chats(Box<chats::Page>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HomeKey {
    Up,
    Down,
    Enter,
    /// `n`: a blank shell, attached, as quick as a new tab.
    NewShell,
    /// `/`: the composer, typing (backlog #276).
    Compose,
    /// `#`: the composer, finding a backlog item to start.
    ComposeItem,
    Kill,
    /// Puts the selected session's item back in the backlog, from its
    /// close-out (backlog #362): `B`, as on the backlog page.
    ReturnItem,
    /// Open the settings panel.
    Settings,
    Rename,
    /// A key that works the same attached (`keys::Action`).
    Direct(Action),
    /// Open the keys page.
    Keys,
    /// Accept the selected proposal.
    Accept,
    /// Reject the selected proposal.
    Reject,
    /// Scroll the shown proposal's text.
    PageUp,
    PageDown,
    /// A short code that pairs another device with the web app.
    AddDevice,
    /// Open the backlog page.
    Backlog,
    /// The backlog proposal's toast: opens the backlog on it.
    Toast,
    /// Open the away digest.
    Digest,
    /// Open the supervisor page.
    Supervisor,
    /// `O`: the orchestrator, started if none runs (backlog #584).
    Orchestrator,
    /// `u`: every unattended run's report, read ones too (backlog #450).
    Reports,
    /// `J`: Jobs (backlog #477).
    Jobs,
    /// Open past sessions, to resume one.
    Past,
    /// Open the Docs page.
    Docs,
    /// Open the repository wiki.
    Wiki,
    /// Write the selected agent session down as a backlog item.
    Adopt,
    /// Take the other step offered on the selected flagged session.
    Other,
    /// `tab`: the next row that waits on you.
    NextWaiting,
    /// `1`-`9`: answer the selected ask with that choice.
    Answer(u8),
    /// `?`: every key, the tutor at its foot.
    Help,
    /// Esc: back from a session's detail screen.
    Back,
    /// `f`: watch the selected session, or stop.
    Follow,
    /// `F`: Watch, the sessions you watch side by side.
    Watch,
    /// `<` and `>`: the selected session's tab one place up or down (backlog #638).
    MoveUp,
    MoveDown,
    Quit,
}

#[cfg(test)]
fn home_keys(bytes: &[u8], map: &Keymap) -> Vec<HomeKey> {
    home_keys_at(bytes, map)
        .into_iter()
        .map(|(k, _)| k)
        .collect()
}

/// The home screen's keys in `bytes`, each with where it ends.
fn home_keys_at(bytes: &[u8], map: &Keymap) -> Vec<(HomeKey, usize)> {
    let mut keys = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        // The terminal's late answer to an image command (`ESC _ G ... ESC \`).
        if rest.starts_with(b"\x1b_") {
            i += rest
                .windows(2)
                .position(|w| w == b"\x1b\\")
                .map_or(rest.len(), |end| end + 2);
            continue;
        }
        if rest.len() >= 2 && (rest.starts_with(b"\x1b[") || rest.starts_with(b"\x1bO")) {
            // Whole sequences, so a stray mouse report (`ESC[<0;5;3m`) is not read as
            // keys; an X10 report (`ESC[M` + 3 raw bytes) has no final byte at all.
            let key = next_key(rest);
            let len = if key == b"\x1b[M" { 6 } else { key.len() };
            match key {
                b"\x1b[A" | b"\x1bOA" => keys.push((HomeKey::Up, i + len)),
                b"\x1b[B" | b"\x1bOB" => keys.push((HomeKey::Down, i + len)),
                b"\x1b[6~" => keys.push((HomeKey::PageDown, i + len)),
                b"\x1b[5~" => keys.push((HomeKey::PageUp, i + len)),
                _ => {}
            }
            i += len;
            continue;
        }
        if let Some((action, len)) = map.at(rest) {
            keys.push((HomeKey::Direct(action), i + len));
            i += len;
            continue;
        }
        let key = match rest[0] {
            b'k' => Some(HomeKey::Up),
            b'j' => Some(HomeKey::Down),
            b'\r' | b'\n' => Some(HomeKey::Enter),
            b'n' => Some(HomeKey::NewShell),
            b'/' => Some(HomeKey::Compose),
            b'#' => Some(HomeKey::ComposeItem),
            b'x' => Some(HomeKey::Kill),
            b',' => Some(HomeKey::Settings),
            b'r' => Some(HomeKey::Rename),
            b'.' => Some(HomeKey::Keys),
            b'a' => Some(HomeKey::Accept),
            b'd' => Some(HomeKey::Reject),
            b'p' => Some(HomeKey::AddDevice),
            b'b' => Some(HomeKey::Backlog),
            b'w' => Some(HomeKey::Digest),
            b's' => Some(HomeKey::Supervisor),
            b'O' => Some(HomeKey::Orchestrator),
            b'u' => Some(HomeKey::Reports),
            b'J' => Some(HomeKey::Jobs),
            b'h' => Some(HomeKey::Past),
            b'D' => Some(HomeKey::Docs),
            b'W' => Some(HomeKey::Wiki),
            b'?' => Some(HomeKey::Help),
            b'\t' => Some(HomeKey::NextWaiting),
            d @ b'1'..=b'9' => Some(HomeKey::Answer(d - b'0')),
            b'A' => Some(HomeKey::Adopt),
            b'B' => Some(HomeKey::ReturnItem),
            b'o' => Some(HomeKey::Other),
            b'f' => Some(HomeKey::Follow),
            b'F' => Some(HomeKey::Watch),
            b'<' => Some(HomeKey::MoveUp),
            b'>' => Some(HomeKey::MoveDown),
            b'q' | 0x03 => Some(HomeKey::Quit),
            // A lone Esc: sequences and Alt keys were taken above.
            0x1b if rest.len() == 1 => Some(HomeKey::Back),
            _ => None,
        };
        if let Some(key) = key {
            keys.push((key, i + 1));
        }
        i += 1;
    }
    keys
}

/// A doc or a proposal open in your editor (`App::start_edit`).
#[derive(Debug)]
struct Editing {
    session: SessionId,
    what: Edited,
    path: PathBuf,
    /// The body as it went in, to tell whether you changed it.
    body: String,
    /// Its session has been seen running.
    seen: bool,
}

/// The docs page beside a session (backlog #311): the docs it wrote, in a column
/// of its own beside the panes. It has the keyboard while open; esc on its list
/// closes it.
struct Beside {
    session: SessionId,
    page: docs::Page,
    /// Its diff, shown in the column instead of its docs (`^\ C`, backlog #314).
    diff: Option<diff::Page>,
    /// The picture drawn over its docs (backlog #771).
    picture: Option<picture_view::View>,
}

/// Which docs page an action is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DocsOn {
    Home,
    Beside,
}

/// Narrower than this, the docs beside a session take its whole area.
const BESIDE_MIN_COLS: u16 = 100;

/// What's open in your editor, and where what you write goes.
#[derive(Debug)]
enum Edited {
    /// A doc, saved over the version `base` (its hash) names.
    Doc { key: String, base: String },
    /// A proposal, accepted as you leave it unless it changed since `seen`.
    Proposal {
        project: PathBuf,
        id: u32,
        seen: u64,
        habit: bool,
        /// Its words before, which `z` puts back.
        was: memory::Wording,
    },
    /// An accepted policy, saved in place as you leave it unless it changed
    /// since `seen` (backlog #309).
    Reword {
        project: PathBuf,
        id: u32,
        seen: u64,
        habit: bool,
    },
    /// The summary a chat's move starts on (backlog #497), back into its
    /// dialog.
    MoveSummary { chat: SessionId },
    /// An item's intent (backlog #731), saved as you leave it. `draft`: the agent's
    /// that it opened with, which that settles.
    Intent {
        id: u32,
        number: u32,
        draft: Option<Box<valkyrie_proto::Intent>>,
        /// The pieces proposed with that draft, accepted with it (backlog #732).
        pieces: Option<Vec<valkyrie_proto::SeenPiece>>,
    },
}

/// Your editor as a command, the file to come after it: `$VISUAL`, else
/// `$EDITOR`, else `vi`. Either may carry arguments or quotes (`code -w`), so on
/// Unix it runs through the shell, as git runs it.
fn editor_command() -> Vec<String> {
    let editor = ["VISUAL", "EDITOR"]
        .into_iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "vi".into());
    editor_command_for(&editor)
}

fn editor_command_for(editor: &str) -> Vec<String> {
    if cfg!(unix) {
        vec![
            "sh".into(),
            "-c".into(),
            format!("{editor} \"$@\""),
            "sh".into(),
        ]
    } else {
        editor.split_whitespace().map(String::from).collect()
    }
}

/// A new file holding `body`, readable only by you, for your editor.
fn edit_file(body: &str) -> std::io::Result<PathBuf> {
    use std::io::Write;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let path = std::env::temp_dir().join(format!("valk-doc-{}-{nanos}.md", std::process::id()));
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    open.open(&path)?.write_all(body.as_bytes())?;
    Ok(path)
}

/// Whether `dir` is in a git repository (as the CLI and daemon see it).
fn in_repository(dir: &Path) -> bool {
    valkyrie_context::project::in_git(dir)
}

/// `dir`, else the nearest directory above it that's still there.
fn nearest_dir(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find(|d| d.is_dir()).map(Path::to_path_buf)
}

/// Which repository adding `typed` gave (backlog #240): the daemon keeps a
/// worktree's main checkout, resolved, so it may not read as typed. The one added
/// by hand that wasn't before, else the one that reads as typed.
fn added_repo(
    before: &valkyrie_proto::RepoList,
    after: &valkyrie_proto::RepoList,
    typed: &str,
) -> Option<PathBuf> {
    let was = |p: &PathBuf| before.repos.iter().any(|r| r.added && r.path == *p);
    after
        .repos
        .iter()
        .find(|r| r.added && !was(&r.path))
        .or_else(|| {
            after
                .repos
                .iter()
                .find(|r| r.path == std::path::Path::new(typed) || r.label == typed)
        })
        .map(|r| r.path.clone())
}

/// What the column beside a session opens for a mention the daemon passed: the
/// doc a docs-folder path is, by its key (backlog #385), or a file of the
/// session's by its path.
fn beside_key(m: &valkyrie_proto::FileMention) -> String {
    match &m.doc {
        Some(key) => key.clone(),
        None => format!("{}{}", docs::FILE, m.path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use valkyrie_proto::{Cursor, Span};

    #[test]
    fn focus_reports_are_taken_out_of_what_was_typed() {
        let take = |b: &[u8]| take_focus(b.to_vec());
        assert_eq!(take(b"\x1b[I"), (vec![], true));
        assert_eq!(take(b"\x1b[O"), (vec![], false));
        assert_eq!(take(b"j\x1b[O\x1b[Ik\x1b[A"), (b"jk\x1b[A".to_vec(), true));
        for kept in [&b"jk"[..], b"\x1bOA", b"\x1b[200~a\x1b[Ib\x1b[201~"] {
            assert_eq!(take(kept), (kept.to_vec(), false));
        }
    }

    #[test]
    fn a_hold_says_why_and_until_when() {
        let tz = jiff::tz::TimeZone::UTC;
        let mut held = valkyrie_proto::QuotaHeld {
            why: "the week's quota is at 100%".into(),
            resets_at: Some(1_798_762_800),
        };
        assert_eq!(
            held_at(&held, 1_798_759_200, &tz),
            "held: the week's quota is at 100%, resets 00:20"
        );
        assert_eq!(
            held_at(&held, 1_798_762_800 - 6 * 86_400, &tz),
            "held: the week's quota is at 100%, resets Fri 00:20"
        );
        held.resets_at = None;
        assert_eq!(held_at(&held, 0, &tz), "held: the week's quota is at 100%");
    }

    #[test]
    fn a_paused_row_names_its_window_and_reset() {
        let tz = jiff::tz::TimeZone::UTC;
        let mut s = AgentStatus::new("claude", 0);
        s.state = AgentState::Paused;
        s.summary = Some("5-hour limit".into());
        assert_eq!(paused_line(&s, 0, &tz), "paused · 5-hour limit");
        // 2027-01-01 00:20 UTC, an hour off, then six days off.
        s.resets_at = Some(1_798_762_800);
        assert_eq!(
            paused_line(&s, 1_798_759_200, &tz),
            "paused · 5-hour limit · resets 00:20"
        );
        s.summary = Some("weekly limit".into());
        assert_eq!(
            paused_line(&s, 1_798_762_800 - 6 * 86_400, &tz),
            "paused · weekly limit · resets Fri 00:20"
        );
    }

    /// A conflict that went to the user shows both versions side by side, the
    /// owner's on the left, cut to the rows it has (backlog #350).
    #[test]
    fn a_conflict_shows_both_versions_side_by_side() {
        use valkyrie_proto::{Conflict, ConflictSide};
        let side = |session, name: &str, text: &str| ConflictSide {
            session,
            name: name.into(),
            branch: format!("feat/{name}"),
            lines: "line 3".into(),
            text: text.into(),
        };
        let more: String = (0..12).map(|n| format!("web {n}\n")).collect();
        let c = Conflict {
            file: "src/a.rs".into(),
            owner: 1,
            sides: vec![side(1, "api", "api 3\n"), side(2, "web", &more)],
        };
        // 25 columns each, a rule between.
        let text: Vec<String> = App::conflict_lines(&c, 53, &theme::DRACULA)
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert_eq!(text[0], "conflict in src/a.rs");
        assert_eq!(
            text[1],
            format!("{:<25} │ #2 web · line 3", "#1 api · owner · line 3")
        );
        assert_eq!(text[2], format!("{:<25} │ web 0", "api 3"));
        assert_eq!(text[3], format!("{:<25} │ web 1", ""));
        // Too narrow for a side: it's cut, not wrapped.
        let narrow = App::conflict_lines(&c, 23, &theme::DRACULA);
        let row: String = narrow[1].spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(
            row.starts_with("#1 api · …") && row.contains(" │ "),
            "{row}"
        );
        assert_eq!(text.len(), 2 + App::CONFLICT_ROWS + 1);
        assert_eq!(text.last().unwrap(), "  +4 more lines");
    }

    /// A session being untangled from another (backlog #349) shows its ⇄ note as
    /// it comes; a bare overlap is marked as a warning.
    #[test]
    fn an_untangling_note_keeps_its_own_glyph() {
        let shown = |overlap: &str| {
            let mut s = info(1);
            s.overlap = Some(overlap.into());
            let line = inbox_session_row(&s, None, 0, 0, 200, &theme::DRACULA);
            line.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>()
        };
        let untangling = shown("⇄ untangling src/a.rs line 3 with #2 web (#2 owns it)");
        assert!(
            untangling.contains("  ⇄ untangling src/a.rs line 3 with #2 web (#2 owns it)")
                && !untangling.contains('⚠'),
            "{untangling}"
        );
        assert!(shown("overlaps session web on src/a.rs").contains("⚠ overlaps session web"));
    }

    /// `$VISUAL` may quote a path with spaces and carry arguments: it runs
    /// through the shell, the file after it.
    #[cfg(unix)]
    #[test]
    fn the_editor_runs_through_the_shell() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("valk tui editor {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("my ed");
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf '%s:%s' \"$1\" \"$(basename \"$2\")\" > \"$2\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let file = dir.join("doc file.md");
        std::fs::write(&file, "").unwrap();
        let mut cmd = editor_command_for(&format!("'{}' -w", script.display()));
        cmd.push(file.display().to_string());
        let ok = std::process::Command::new(&cmd[0])
            .args(&cmd[1..])
            .status()
            .unwrap();
        assert!(ok.success());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "-w:doc file.md");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A stray empty `.git` above the cwd isn't a repository, so `n` mustn't file
    /// the item under it (backlog #13).
    #[test]
    fn a_stray_empty_git_dir_is_not_a_repository() {
        let base = std::env::temp_dir().join(format!("valk-tui-stray-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join(".git")).unwrap();
        std::fs::create_dir_all(base.join("y")).unwrap();
        let real = base.join("repo");
        std::fs::create_dir_all(real.join(".git")).unwrap();
        std::fs::write(real.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::create_dir_all(real.join("src")).unwrap();
        let strays_above = base.ancestors().skip(1).any(in_repository);
        let (stray, filed) = (
            in_repository(&base.join("y")),
            in_repository(&real.join("src")),
        );
        std::fs::remove_dir_all(&base).unwrap();
        assert!(filed, "a real repository still counts");
        if !strays_above {
            assert!(!stray, "an empty .git is not a repository");
        }
    }

    /// The default map's keys go past the program; Esc before `[` or `O` is a
    /// sequence, and an Alt key no one here claims is the program's.
    #[test]
    fn finds_direct_keys() {
        let map = Keymap::default();
        let at = |b: &[u8]| map.at(b);
        assert_eq!(at(b"\x1b3"), Some((Action::Tab(2), 2)));
        assert_eq!(at(b"\x1bh"), Some((Action::Home, 2)));
        assert_eq!(at(b"\x1bt"), Some((Action::NewTab, 2)));
        assert_eq!(at(&[0x1e]), None, "Ctrl-^ is the program's again");
        assert_eq!(at(&[DETACH_KEY]), Some((Action::Home, 1)));
        assert_eq!(at(&[TABS_KEY]), Some((Action::Tabs, 1)));
        assert_eq!(at(b"\x1bk"), Some((Action::PrevTab, 2)));
        assert_eq!(at(b"\x1bp"), Some((Action::Last, 2)));
        assert_eq!(at(b"\x1b[A"), None);
        assert_eq!(at(b"\x1bOA"), None);
        assert_eq!(at(b"\x1bl"), None, "fish's ls");
        assert_eq!(at(b"\x1b"), None, "a lone Esc");
        assert_eq!(at(b"n"), None);
        assert_eq!(
            find_direct(b"ls\x1b[D\x1bnx", &map),
            Some((5, Action::Needing, 2))
        );
        assert_eq!(find_direct(b"\x1b[1;3A plain", &map), None);
        // Home takes them too.
        assert_eq!(
            home_keys(b"\x1b2j\x1bn", &map),
            vec![
                HomeKey::Direct(Action::Tab(1)),
                HomeKey::Down,
                HomeKey::Direct(Action::Needing)
            ]
        );
    }

    fn home_keys_default(bytes: &[u8]) -> Vec<HomeKey> {
        home_keys(bytes, &Keymap::default())
    }

    #[test]
    fn n_is_a_blank_shell_and_slash_the_composer() {
        // home → n → z repo → claude: `n` stays a new tab, not the composer.
        assert_eq!(
            home_keys_default(b"n/#"),
            vec![HomeKey::NewShell, HomeKey::Compose, HomeKey::ComposeItem]
        );
    }

    #[test]
    fn a_key_or_the_mouse_is_you_and_a_focus_report_is_not() {
        assert!(is_you(b"j"));
        assert!(is_you(b"\x1b[<0;10;5M"), "a click");
        assert!(is_you(b"\x1b[I\x1b[A"), "focus, then a key, in one read");
        assert!(!is_you(b"\x1b[I"));
        assert!(!is_you(b"\x1b[O"));
    }

    #[test]
    fn parses_home_keys() {
        assert_eq!(
            home_keys_default(b"j\x1b[Ak\x1bOB\r.q"),
            vec![
                HomeKey::Down,
                HomeKey::Up,
                HomeKey::Up,
                HomeKey::Down,
                HomeKey::Enter,
                HomeKey::Keys,
                HomeKey::Quit
            ]
        );
        // Mouse reports arriving after a detach are not keys (an X10 report's raw
        // bytes could be `q` or `x`).
        assert_eq!(home_keys_default(b"\x1b[<0;5;3m\x1b[Mqxj"), []);
        assert_eq!(home_keys_default(b"\x1b[<0;5;3mj"), [HomeKey::Down]);
        // Nor is the terminal's answer to an image command.
        assert_eq!(
            home_keys_default(b"\x1b_Gi=1;EINVAL:q\x1b\\j"),
            [HomeKey::Down]
        );
        assert_eq!(home_keys_default(b"ad"), [HomeKey::Accept, HomeKey::Reject]);
        assert_eq!(home_keys_default(b"p"), [HomeKey::AddDevice]);
        // Shifted: `a` accepts a proposal, `A` adopts a session.
        assert_eq!(home_keys_default(b"aA"), [HomeKey::Accept, HomeKey::Adopt]);
        // `?` is every key; tab the next waiting row; a digit answers an ask.
        assert_eq!(home_keys_default(b"?"), [HomeKey::Help]);
        assert_eq!(
            home_keys_default(b"\t3"),
            [HomeKey::NextWaiting, HomeKey::Answer(3)]
        );
    }

    /// With `VALK_SNAPSHOT_DIR` set, writes a render's cells (symbol, fg, bg, bold)
    /// as `<name>.json` there, for eyeballing a theme as an image.
    fn snapshot(buffer: &ratatui::buffer::Buffer, name: &str) {
        let Some(out) = std::env::var_os("VALK_SNAPSHOT_DIR") else {
            return;
        };
        let color = |c: style::Color| match c {
            style::Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
            _ => String::new(),
        };
        let rows: Vec<Vec<serde_json::Value>> = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| {
                        let c = &buffer[(x, y)];
                        serde_json::json!([
                            c.symbol(),
                            color(c.fg),
                            color(c.bg),
                            c.modifier.contains(Modifier::BOLD)
                        ])
                    })
                    .collect()
            })
            .collect();
        let path = PathBuf::from(out).join(format!("{name}.json"));
        std::fs::write(path, serde_json::to_string(&rows).unwrap()).unwrap();
    }

    fn update(full: bool, rows: Vec<Row>) -> ScreenUpdate {
        ScreenUpdate {
            full,
            size: Size { cols: 10, rows: 3 },
            rows,
            cursor: Cursor {
                x: 1,
                y: 2,
                visible: true,
                shape: CursorShape::Beam,
            },
            modes: Modes {
                bracketed_paste: true,
                ..Modes::default()
            },
            title: Some("t".into()),
        }
    }

    fn row(y: u16, text: &str) -> Row {
        Row {
            y,
            spans: vec![Span {
                x: 0,
                text: text.into(),
                style: Style::default(),
            }],
            wrapped: false,
        }
    }

    pub(crate) fn info(id: SessionId) -> SessionInfo {
        SessionInfo {
            id,
            name: String::new(),
            auto_name: false,
            command: vec![],
            cwd: "/".into(),
            pid: None,
            created_unix: 0,
            title: None,
            clients: 0,
            exited: None,
            status: AgentStatus::default(),
            last_input_ms: 0,
            chat: None,
            overlap: None,
            report: None,
            ghost: None,
            wrap: None,
            work: None,
            goal: None,
            supervisor: false,
            board: None,
            profile: Default::default(),
            unattended: None,
            kind: Default::default(),
            origin: None,
            moved_to: Vec::new(),
            started_by: None,
            stand: None,
            shown: None,
            merge_confirm: None,
        }
    }

    pub(crate) fn queued(id: SessionId) -> QueueItem {
        QueueItem {
            holds: 0,
            session: id,
            name: String::new(),
            auto_name: false,
            cwd: "/".into(),
            status: AgentStatus::default(),
            flag: None,
            report: None,
            wrap: None,
            work: None,
        }
    }

    #[test]
    fn the_users_habits_are_named_as_such_in_a_review() {
        assert_eq!(
            scope_name(std::path::Path::new("~user"), short_path),
            "your habits"
        );
        assert_eq!(
            scope_name(std::path::Path::new("/r/app"), short_path),
            "/r/app"
        );
    }

    fn proposed(project: &str, id: u32, title: &str) -> Decision {
        Decision {
            id,
            project: project.into(),
            title: title.into(),
            body: String::new(),
            kind: valkyrie_proto::DecisionKind::Decision,
            status: valkyrie_proto::DecisionStatus::Proposed,
            created: 0,
            updated: 0,
            supersedes: None,
            superseded_by: None,
            pinned: false,
            scope: Vec::new(),
            proposed_scope: None,
            scope_asked: false,
            provenance: valkyrie_proto::Provenance {
                by: "claude".into(),
                ..Default::default()
            },
            fresh: Default::default(),
        }
    }

    /// Memory's `z` takes back the last answer given there: an accept goes back
    /// to review, then there's nothing left to undo. One rewritten on the way in
    /// (`e`) goes back in its own words, and a scope you left alone is never sent.
    #[tokio::test]
    async fn memory_undoes_its_last_answer_and_an_edit_too() {
        use std::sync::{Arc, Mutex};
        use valkyrie_proto::codec::{read_frame, write_frame};
        use valkyrie_proto::{ClientMsg, DecisionStatus, Reply};
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-undo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        #[cfg_attr(unix, allow(unused_mut))]
        let mut listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        // A daemon with one decision, reviewed as the real one would, refusing
        // what was read before it changed.
        let mut first = proposed("/r/app", 4, "Keep it short");
        first.body = "Why.".into();
        first.scope = vec!["src/**".into()];
        first.updated = 1;
        let held = Arc::new(Mutex::new(first.clone()));
        let sent: Arc<Mutex<Vec<ReviewAction>>> = Arc::default();
        let (d, kept) = (held.clone(), sent.clone());
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (mut rd, mut wr) = tokio::io::split(stream);
            while let Ok(Some(msg)) = read_frame::<_, ClientMsg>(&mut rd).await {
                let answer = match msg {
                    ClientMsg::Review {
                        req, action, seen, ..
                    } => {
                        kept.lock().unwrap().push(action.clone());
                        let mut d = d.lock().unwrap();
                        if seen != Some(d.updated) {
                            ServerMsg::Err {
                                req,
                                message: "changed since you read it".into(),
                            }
                        } else {
                            match action {
                                ReviewAction::Accept => d.status = DecisionStatus::Active,
                                ReviewAction::Reopen => d.status = DecisionStatus::Proposed,
                                ReviewAction::Revise {
                                    title, body, kind, ..
                                } => {
                                    (d.title, d.body, d.kind) = (title, body, kind);
                                    d.status = DecisionStatus::Active;
                                }
                                ReviewAction::Edit {
                                    title, body, kind, ..
                                } => (d.title, d.body, d.kind) = (title, body, kind),
                                _ => {}
                            }
                            d.updated += 1;
                            let reply = Reply::Decision {
                                decision: Box::new(d.clone()),
                            };
                            ServerMsg::Ok { req, reply }
                        }
                    }
                    ClientMsg::Decisions { req, .. } => ServerMsg::Ok {
                        req,
                        reply: Reply::Decisions {
                            decisions: vec![d.lock().unwrap().clone()],
                        },
                    },
                    ClientMsg::Overrides { req } => ServerMsg::Ok {
                        req,
                        reply: Reply::Overrides {
                            policies: Vec::new(),
                        },
                    },
                    ClientMsg::DecisionCards { req, .. } => ServerMsg::Ok {
                        req,
                        reply: Reply::DecisionCards { cards: Vec::new() },
                    },
                    _ => continue,
                };
                if write_frame(&mut wr, &answer).await.is_err() {
                    break;
                }
            }
        });
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        app.memory = Some(memory::Page::new(memory::Tab::Decisions));
        app.proposals = vec![first.clone()];

        app.memory_keys(b"a").await;
        assert_eq!(app.status, "accepted #4 Keep it short");
        app.proposals.clear();
        app.memory_keys(b"z").await;
        assert_eq!(app.status, "#4 Keep it short is up for review again");
        app.memory_keys(b"z").await;
        assert_eq!(app.status, "nothing to undo");
        assert_eq!(
            *sent.lock().unwrap(),
            [ReviewAction::Accept, ReviewAction::Reopen]
        );

        // Rewritten in your editor, scope untouched: accepted as written.
        let now = held.lock().unwrap().clone();
        app.proposals = vec![now.clone()];
        let was = memory::Wording::of(&now);
        let path = dir.join("edit.md");
        std::fs::write(&path, "x").unwrap();
        let text = was.text().replace("# Keep it short", "# Keep it shorter");
        let what = Edited::Proposal {
            project: now.project.clone(),
            id: 4,
            seen: now.updated,
            habit: false,
            was,
        };
        app.accept_edited(what, text, path.clone()).await;
        assert_eq!(app.status, "accepted #4 Keep it shorter, as you wrote it");
        assert!(!path.exists(), "accepted, your file goes");
        app.memory_keys(b"z").await;
        assert_eq!(
            app.status,
            "#4 Keep it short is up for review again, as it was proposed"
        );
        let sent = sent.lock().unwrap();
        let kind = valkyrie_proto::DecisionKind::Decision;
        assert_eq!(
            sent[2..],
            [
                ReviewAction::Revise {
                    title: "Keep it shorter".into(),
                    body: "Why.".into(),
                    kind,
                    scope: None,
                },
                ReviewAction::Reopen,
                ReviewAction::Edit {
                    title: "Keep it short".into(),
                    body: "Why.".into(),
                    kind,
                    scope: None,
                },
            ]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The whole screen as it's drawn, dialogs and the keys popup with it.
    pub(crate) fn whole(app: &mut App, width: u16, height: u16) -> Vec<String> {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut shown = keysheet::Shown::default();
        terminal.draw(|frame| shown = app.draw_all(frame)).unwrap();
        app.shown_keys = shown;
        let buffer = terminal.backend().buffer();
        let rows = buffer.content().chunks(width as usize);
        rows.map(|row| row.iter().map(|c| c.symbol()).collect())
            .collect()
    }

    /// An App over a socket nobody answers: enough for state and drawing.
    async fn idle_app(dir: &std::path::Path) -> (App, valkyrie_proto::ipc::Listener) {
        let _ = std::fs::remove_dir_all(dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(dir).unwrap();
        let listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        // Not whatever this machine's settings.toml says.
        app.settings = Settings::default();
        (app, listener)
    }

    /// What a fake daemon was sent, in order.
    pub(crate) type Sent = std::sync::Arc<std::sync::Mutex<Vec<valkyrie_proto::ClientMsg>>>;

    /// An App over a fake daemon that answers every request, so a test can go
    /// through attach and kill: `List` gets `sessions` (less the ones killed
    /// since), everything else `Done`. The App starts with those sessions and a
    /// fixed 120x30 terminal. `idle_app`'s listener never answers, and a request
    /// to it waits forever.
    pub(crate) async fn answering_app(
        dir: &std::path::Path,
        sessions: Vec<SessionInfo>,
    ) -> (App, Sent) {
        use valkyrie_proto::codec::{read_frame, write_frame};
        use valkyrie_proto::{ClientMsg, Reply};
        let _ = std::fs::remove_dir_all(dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(dir).unwrap();
        // Windows' accept takes `&mut`.
        #[cfg_attr(unix, allow(unused_mut))]
        let mut listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let sent: Sent = Default::default();
        let (kept, mut listed) = (sent.clone(), sessions.clone());
        let mut chat_host: Option<String> = None;
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (mut rd, mut wr) = tokio::io::split(stream);
            while let Ok(Some(msg)) = read_frame::<_, ClientMsg>(&mut rd).await {
                kept.lock().unwrap().push(msg.clone());
                // Every request carries a `req`; input and resizes don't.
                let Some(req) = serde_json::to_value(&msg).unwrap()["req"].as_u64() else {
                    continue;
                };
                let reply = match msg {
                    ClientMsg::List { .. } => Reply::Sessions {
                        sessions: listed.clone(),
                        layouts: Vec::new(),
                    },
                    ClientMsg::Kill { session, .. } => {
                        listed.retain(|s| s.id != session);
                        Reply::Done
                    }
                    ClientMsg::CloseOut { session, act, .. } => {
                        if act == valkyrie_proto::CloseAct::Close {
                            listed.retain(|s| s.id != session);
                        }
                        Reply::Text {
                            text: format!("{act:?}"),
                        }
                    }
                    // Session 1 wrote doc 8; the rest wrote none.
                    ClientMsg::Docs {
                        session: Some(id), ..
                    } => Reply::Docs {
                        docs: (id == 1).then(|| fake_doc(false)).into_iter().collect(),
                        root: "/docs".into(),
                        unread: 0,
                        at: 1,
                    },
                    ClientMsg::OpenDoc { key, .. } if key == "8" => Reply::Doc {
                        doc: Box::new(fake_doc(true)),
                    },
                    ClientMsg::WebServerConfig { on, .. } => Reply::WebServerState {
                        state: valkyrie_proto::WebServerState {
                            on: on.unwrap_or(true),
                            listen: "127.0.0.1:8790".into(),
                            url: None,
                            default_url: "http://127.0.0.1:8790".into(),
                            run: valkyrie_proto::WebRun::Running,
                            host: Default::default(),
                            push_refused: vec![valkyrie_proto::PushRefusals {
                                device: "iPhone".into(),
                                count: 2,
                                since_ms: 1,
                                last_ms: 2,
                                why: "400 Bad Request".into(),
                            }],
                        },
                    },
                    ClientMsg::ChatSettings { set, .. } => Reply::ChatSettings {
                        settings: set.unwrap_or_else(|| {
                            valkyrie_proto::ChatSettings::default_in(std::path::Path::new(
                                "/home/u",
                            ))
                        }),
                    },
                    // A chat starts as session 7.
                    ClientMsg::StartChat { .. } => {
                        let mut chat = info(7);
                        chat.kind = valkyrie_proto::SessionKind::Chat;
                        listed.push(chat.clone());
                        Reply::Session {
                            info: Box::new(chat),
                        }
                    }
                    ClientMsg::ReadAsk { of, .. } => Reply::Ask {
                        shown: Box::new(asks::tests::fake(of, "m1")),
                    },
                    // It changed since it was read as `m1`.
                    ClientMsg::AnswerAsk { of, mark, .. } => {
                        let changed = (mark == "m1").then(|| asks::tests::fake(of, "m2"));
                        Reply::AskAnswered {
                            note: changed.is_none().then(|| "claude is being told.".into()),
                            changed: changed.map(Box::new),
                        }
                    }
                    ClientMsg::ItemSteps { .. } => Reply::ItemSteps {
                        steps: vec![valkyrie_proto::WorkStep {
                            id: 1,
                            kind: valkyrie_proto::StepKind::Tests,
                            note: "by hand".into(),
                            ..Default::default()
                        }],
                        answers: Vec::new(),
                        moved: Vec::new(),
                    },
                    // Session 2's agent showed a picture.
                    ClientMsg::Pictures { session, .. } => Reply::Pictures {
                        pictures: (session == 2)
                            .then(|| valkyrie_proto::Picture {
                                id: 3,
                                kind: valkyrie_proto::PictureKind::Picture,
                                label: "after the fix".into(),
                                ..Default::default()
                            })
                            .into_iter()
                            .collect(),
                    },
                    // A picture is any file that's there.
                    ClientMsg::StepImage { name, .. } => Reply::Text {
                        text: match name.as_str() {
                            "gone.png" => "/nowhere/gone.png".into(),
                            _ => std::env::current_exe().unwrap().display().to_string(),
                        },
                    },
                    // No to a mockup is refused, as one for an older mockup is.
                    ClientMsg::AnswerStep {
                        approved: false, ..
                    } => {
                        let refused = ServerMsg::Err {
                            req,
                            message: "there's a newer mockup".into(),
                        };
                        if write_frame(&mut wr, &refused).await.is_err() {
                            break;
                        }
                        continue;
                    }
                    ClientMsg::AnswerStep { id, .. } => Reply::Item {
                        item: Box::new(backlog::tests::item(id, 2)),
                        note: Some("claude is being told.".into()),
                    },
                    // Its number is on its screen.
                    ClientMsg::Dump { session, .. } => Reply::Text {
                        text: format!("top line\n\n$ session {session} runs\n\n"),
                    },
                    ClientMsg::History { .. } => Reply::History {
                        sessions: Vec::new(),
                    },
                    // Move to a project (#497): one repo, a summary, and the
                    // move starts session 8 there.
                    ClientMsg::Repos { .. } => Reply::Repos {
                        list: valkyrie_proto::RepoList {
                            repos: vec![valkyrie_proto::KnownRepo {
                                path: "/r/app".into(),
                                label: "~/r/app".into(),
                                added: false,
                            }],
                            folders: Vec::new(),
                            hidden: Vec::new(),
                            profiles: Vec::new(),
                        },
                    },
                    ClientMsg::DraftMove { .. } => Reply::MoveDraft {
                        summary: "- wants a trips CLI".into(),
                        fallback: None,
                    },
                    ClientMsg::MoveChat { session, cwd, .. } => {
                        let mut moved = info(8);
                        moved.origin = Some(valkyrie_proto::Origin {
                            session,
                            kind: valkyrie_proto::OriginKind::Chat,
                            name: "weekend plans".into(),
                        });
                        if let Some(chat) = listed.iter_mut().find(|s| s.id == session) {
                            chat.moved_to
                                .push(valkyrie_proto::Moved { session: 8, cwd });
                        }
                        listed.push(moved.clone());
                        Reply::Session {
                            info: Box::new(moved),
                        }
                    }
                    ClientMsg::Hosts { set, .. } => Reply::Hosts {
                        hosts: set.unwrap_or_else(|| vec!["box".into()]),
                        chat_host: None,
                    },
                    ClientMsg::ChatHost { set, .. } => {
                        if let Some(set) = set {
                            chat_host = Some(set).filter(|h| !h.is_empty());
                        }
                        Reply::Hosts {
                            hosts: vec!["box:7900".into()],
                            chat_host: chat_host.clone(),
                        }
                    }
                    ClientMsg::PieceReviews { on, .. } => Reply::Text {
                        text: if on == Some(false) { "off" } else { "on" }.into(),
                    },
                    ClientMsg::FollowMain { on, .. } => Reply::FollowMain {
                        state: valkyrie_proto::FollowMainState {
                            on: on.unwrap_or(false),
                            install: Some("source".into()),
                            status: Some("on main abc1234".into()),
                        },
                    },
                    _ if serde_json::to_value(&msg).unwrap()["t"] == "context" => Reply::Text {
                        text: if serde_json::to_value(&msg).unwrap()["on"] == false {
                            "off"
                        } else {
                            "on"
                        }
                        .into(),
                    },
                    _ => Reply::Done,
                };
                if write_frame(&mut wr, &ServerMsg::Ok { req, reply })
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        app.fixed_size = Some(Size {
            cols: 120,
            rows: 29,
        });
        app.sessions = sessions;
        (app, sent)
    }

    /// A personal job's run is Chat's, not one of the Inbox's Sessions; a
    /// project's stays, saying its job (backlog #529).
    #[tokio::test]
    async fn personal_job_runs_leave_the_inbox() {
        let dir = std::env::temp_dir().join(format!("valk-tui-runs-{}", std::process::id()));
        let run = |id, name: &str, place| {
            let mut s = info(id);
            s.name = name.into();
            s.unattended = Some(valkyrie_proto::Unattended {
                job: "disk".into(),
                place,
                ..Default::default()
            });
            s
        };
        use valkyrie_proto::Place;
        let sessions = vec![
            run(1, "job: news", Place::Personal),
            run(2, "job: disk", Place::Project),
            run(3, "claude", Place::Project),
        ];
        let (app, _) = answering_app(&dir, sessions).await;
        assert_eq!(
            app.listed().iter().map(|s| s.id).collect::<Vec<_>>(),
            [2, 3]
        );
        let line = |i: usize| {
            inbox_session_row(&app.sessions[i], None, 0, 0, 100, &theme::DRACULA).to_string()
        };
        assert!(line(1).contains("job: disk") && !line(1).contains("job disk"));
        assert!(line(2).contains("job disk"), "{}", line(2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Chat (backlog #452): `g c` opens it; chats aren't the Inbox's Sessions
    /// rows but are Chat's; `n`, a message and ↩ start one there.
    #[tokio::test]
    async fn g_c_opens_chat_which_starts_a_chat_and_keeps_chats_off_the_inbox() {
        use valkyrie_proto::ClientMsg;
        let dir = std::env::temp_dir().join(format!("valk-tui-chat-{}", std::process::id()));
        let mut chat = info(2);
        chat.kind = valkyrie_proto::SessionKind::Chat;
        chat.name = "weekend plans".into();
        let (mut app, sent) = answering_app(&dir, vec![info(1), chat]).await;
        assert_eq!(app.listed().iter().map(|s| s.id).collect::<Vec<_>>(), [1]);

        app.on_input(b"gc".to_vec()).await;
        assert_eq!(app.section(), Section::Chat);
        let page = app.chats_page.as_ref().unwrap();
        assert_eq!(
            page.settings.as_ref().unwrap().folder,
            PathBuf::from("/home/u/assistant")
        );
        let rows = page.shown(&app.sessions, &app.reports);
        assert_eq!(
            rows.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(),
            ["weekend plans"]
        );

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
        terminal
            .draw(|frame| {
                app.chats_page.as_ref().unwrap().draw(
                    frame,
                    &app.sessions,
                    &app.reports,
                    0,
                    &jiff::tz::TimeZone::UTC,
                    app.settings.theme,
                )
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let all: String = (0..20)
            .map(|y| {
                (0..100)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect();
        assert!(all.contains("weekend plans"), "{all}");
        assert!(
            // The folder's separator is the platform's.
            all.contains("chat · claude sonnet · lean · /home/u") && all.contains("assistant"),
            "{all}"
        );
        assert!(keysheet::said().contains("n new chat"));

        app.on_input(b"nhello there\r".to_vec()).await;
        let started: Vec<(String, Option<String>)> = sent
            .lock()
            .unwrap()
            .iter()
            .filter_map(|m| match m {
                ClientMsg::StartChat { text, model, .. } => Some((text.clone(), model.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(started, [("hello there".to_owned(), None)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The chat host (backlog #530): picked in Chat's settings, `n` then opens
    /// that host's Chat in a session of its own, and only one of them.
    #[tokio::test]
    async fn a_far_chat_host_opens_its_chat_over_remote() {
        use valkyrie_proto::ClientMsg;
        let dir = std::env::temp_dir().join(format!("valk-tui-chathost-{}", std::process::id()));
        let (mut app, sent) = answering_app(&dir, vec![info(1)]).await;
        app.on_input(b"gc".to_vec()).await;
        // The dialog opens on the host: one right is box, by name alone.
        app.on_input(b", \r".to_vec()).await;
        assert!(
            sent.lock()
                .unwrap()
                .iter()
                .any(|m| matches!(m, ClientMsg::ChatHost { set: Some(h), .. } if h == "box"))
        );
        let page = app.chats_page.as_ref().unwrap();
        assert_eq!(page.chat_host.as_deref(), Some("box"));
        app.on_input(b"n".to_vec()).await;
        let command = sent.lock().unwrap().iter().find_map(|m| match m {
            ClientMsg::Spawn { spec, .. } => Some((spec.command[1..].to_vec(), spec.name.clone())),
            _ => None,
        });
        let (args, name) = command.expect("n opened box");
        assert_eq!(args, ["--remote", "box", "--chat"]);
        assert_eq!(name.as_deref(), Some("chat on box"));
        assert!(
            !sent
                .lock()
                .unwrap()
                .iter()
                .any(|m| matches!(m, ClientMsg::StartChat { .. })),
            "nothing started here"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A chat's row in Needs you opens it through Chat: detaching lands there
    /// (backlog #530).
    #[tokio::test]
    async fn a_waiting_chat_opens_through_chat() {
        let dir = std::env::temp_dir().join(format!("valk-tui-askchat-{}", std::process::id()));
        let mut chat = info(2);
        chat.kind = valkyrie_proto::SessionKind::Chat;
        let (mut app, _) = answering_app(&dir, vec![info(1), chat]).await;
        app.home_cols.set(140);
        app.queue = vec![queued(2)];
        app.cursor_moved = true;
        app.selected = 0;
        assert_eq!(app.selection().0, Some(2));
        app.on_home_key(HomeKey::Enter).await;
        assert!(app.chats_page.is_some() || matches!(app.parked, Some(Parked::Chats(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Move to a project (backlog #497): `m` on a live chat opens the dialog
    /// over Chat, the summary arrives off the key loop, ↩ moves it, and both
    /// ends say so: the chat's row and the new session's detail line.
    #[tokio::test]
    async fn m_moves_a_chat_to_a_project_and_both_ends_show_it() {
        use valkyrie_proto::ClientMsg;
        let dir = std::env::temp_dir().join(format!("valk-tui-move-{}", std::process::id()));
        let mut chat = info(2);
        chat.kind = valkyrie_proto::SessionKind::Chat;
        chat.name = "weekend plans".into();
        let (mut app, sent) = answering_app(&dir, vec![chat]).await;
        app.on_input(b"gc".to_vec()).await;
        app.on_input(b"m".to_vec()).await;
        assert!(!app.sections_listen(), "the dialog owns the keys");
        // The summary comes back on its own; the tick takes it.
        let start = std::time::Instant::now();
        while app.move_dialog().unwrap().summary.is_none() && start.elapsed().as_secs() < 5 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            app.move_tick();
        }

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        terminal
            .draw(|frame| {
                let page = app.chats_page.as_ref().unwrap();
                page.draw(
                    frame,
                    &app.sessions,
                    &app.reports,
                    0,
                    &jiff::tz::TimeZone::UTC,
                    app.settings.theme,
                );
                page.moving.as_ref().unwrap().draw(
                    frame,
                    crate::section_rect(frame.area()),
                    &app.items,
                    &app.repo_list.profiles,
                    app.settings.theme,
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let all: String = (0..30)
            .map(|y| {
                (0..100)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect();
        assert!(all.contains("Move 'weekend plans' to a project"), "{all}");
        assert!(
            all.contains("› app") && all.contains("- wants a trips CLI"),
            "{all}"
        );
        assert!(
            all.contains("↩ start") && all.contains("esc cancel"),
            "{all}"
        );
        assert!(all.contains("whole chat as a file: on"), "{all}");

        app.on_input(b"\r".to_vec()).await;
        let moved: Vec<(SessionId, PathBuf, String, bool)> = sent
            .lock()
            .unwrap()
            .iter()
            .filter_map(|m| match m {
                ClientMsg::MoveChat {
                    session,
                    cwd,
                    summary,
                    transcript,
                    ..
                } => Some((*session, cwd.clone(), summary.clone(), *transcript)),
                _ => None,
            })
            .collect();
        assert_eq!(
            moved,
            [(
                2,
                PathBuf::from("/r/app"),
                "- wants a trips CLI".to_owned(),
                true
            )]
        );
        assert!(app.chats_page.as_ref().unwrap().moving.is_none());
        let rows = app
            .chats_page
            .as_ref()
            .unwrap()
            .shown(&app.sessions, &app.reports);
        assert_eq!(rows[0].line, "moved to app · session 8");
        let new = app.sessions.iter().find(|s| s.id == 8).unwrap();
        assert!(
            app.program_from(new)
                .ends_with("from chat 'weekend plans' (#2)"),
            "{}",
            app.program_from(new)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A passed mention opens a file of the session's by its path, or the doc a
    /// docs-folder path is by its key (backlog #385).
    #[test]
    fn a_passed_mention_opens_its_file_or_its_doc() {
        let m = |doc: Option<&str>| valkyrie_proto::FileMention {
            given: "/home/me/docs/repos/x/retro.md".into(),
            path: "/home/me/docs/repos/x/retro.md".into(),
            doc: doc.map(Into::into),
        };
        assert_eq!(beside_key(&m(Some("16"))), "16");
        assert_eq!(
            beside_key(&m(None)),
            format!("{}/home/me/docs/repos/x/retro.md", docs::FILE)
        );
    }

    /// Doc 8, as `answering_app` has it: with its text when read.
    fn fake_doc(text: bool) -> valkyrie_proto::Doc {
        valkyrie_proto::Doc {
            id: 8,
            kind: valkyrie_proto::DocKind::Plan,
            title: "Rollout plan".into(),
            path: "repos/app/2026-11-26-rollout-plan.md".into(),
            key: "8".into(),
            unread: false,
            by: "claude".into(),
            created: "2026-11-26T10:00:00Z".into(),
            session: Some("app".into()),
            commit: None,
            item: None,
            repo: None,
            edited: vec![],
            hash: text.then(|| "abc".into()),
            text: text
                .then(|| "---\nvalk-id: 8\n---\n# Rollout\n\nShip the canary first.\n".into()),
        }
    }

    /// A TUI never attaches the session it runs inside, and that session is the
    /// one set on the App, not whatever `$VALK_SESSION` the test runs under
    /// (backlog #412).
    #[tokio::test]
    async fn attach_refuses_only_the_tuis_own_session() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-own-{}", std::process::id()));
        let (mut app, _sent) = answering_app(&dir, vec![info(1), info(2)]).await;
        app.own_session = Some(2);
        app.attach(2).await;
        assert!(app.view.is_none());
        assert_eq!(app.status, "session 2 is this TUI");
        app.attach(1).await;
        assert_eq!(app.view.as_ref().map(|v| v.id), Some(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Attaching to a session whose turn ended since anyone looked shows its
    /// re-entry card over the top of its screen (backlog #360): plain text,
    /// no box, gone at the first key. One already seen shows none.
    #[tokio::test]
    async fn a_reentry_card_shows_until_you_type() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-reentry-{}", std::process::id()));
        let mut ended = info(1);
        ended.status.state = AgentState::ReviewReady;
        ended.status.seen = false;
        ended.goal = Some("add a re-entry card".into());
        ended.wrap = Some(valkyrie_proto::Wrap {
            stage: Some(valkyrie_proto::Stage::InPr),
            done: "phase 1 done".into(),
            you: vec!["merge PR #381".into()],
            ..Default::default()
        });
        let mut seen = ended.clone();
        seen.id = 2;
        seen.status.seen = true;
        let (mut app, _sent) = answering_app(&dir, vec![ended, seen]).await;
        app.attach(1).await;
        let card = app.view.as_ref().and_then(|v| v.reentry.clone());
        assert!(card.is_some(), "a card for a turn ended unseen");

        let mut terminal = Terminal::new(TestBackend::new(120, 29)).unwrap();
        let draw = |app: &App, terminal: &mut Terminal<TestBackend>| {
            terminal
                .draw(|frame| app.draw_panes(frame, Rect::new(0, 0, 120, 29), true))
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..3)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol().to_string())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let screen = draw(&app, &mut terminal);
        assert!(screen.contains(" Goal   add a re-entry card"), "{screen}");
        assert!(screen.contains(" Got to in-pr · phase 1 done"), "{screen}");
        assert!(screen.contains(" Needs  you: merge PR #381"), "{screen}");
        assert!(
            !screen.contains('│') && !screen.contains('─'),
            "no box: {screen}"
        );

        // The first key takes it down.
        app.on_keys(b"x".to_vec()).await;
        assert_eq!(app.view.as_ref().and_then(|v| v.reentry.clone()), None);
        assert!(!draw(&app, &mut terminal).contains("Goal"));

        // Already looked at: no card.
        app.attach(2).await;
        assert_eq!(app.view.as_ref().map(|v| v.id), Some(2));
        assert_eq!(app.view.as_ref().and_then(|v| v.reentry.clone()), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The docs a session wrote open beside its panes (backlog #311): `D` in tab
    /// mode, or a click on a mention of one. They take the keyboard, read a doc
    /// with ↩, and esc goes back to the list, then closes them.
    #[tokio::test]
    async fn a_sessions_docs_open_beside_it() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-beside-{}", std::process::id()));
        let (mut app, sent) = answering_app(&dir, vec![info(1), info(2)]).await;
        let mut view = Attached::new(1, "app".into(), None);
        view.apply(update(true, vec![row(0, "doc 8 written: /docs/x.md")]));
        app.view = Some(view);
        let full = Rect::new(0, 0, 120, 29);
        let whole = app.split_body(full).0;

        app.on_keys(vec![TABS_KEY, b'D']).await;
        assert!(app.beside_shown() && !app.tab_mode);
        let (panes, _) = app.split_body(full);
        let docs = app.beside_area().unwrap();
        assert!(
            panes.width < whole.width && docs.x >= panes.right(),
            "{panes:?} {docs:?}"
        );
        assert!(
            sent.lock().unwrap().iter().any(|m| matches!(
                m,
                valkyrie_proto::ClientMsg::Docs {
                    session: Some(1),
                    ..
                }
            )),
            "asks for this session's docs only"
        );

        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        let draw = |app: &App, terminal: &mut Terminal<TestBackend>| {
            terminal
                .draw(|frame| {
                    let b = app.beside.as_ref().unwrap();
                    app.draw_beside(frame, app.beside_area().unwrap(), true, b);
                })
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol().to_string())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let screen = draw(&app, &mut terminal);
        assert!(screen.contains("1 doc from this session"), "{screen}");
        assert!(screen.contains("Rollout plan"), "{screen}");

        // Keys are the docs', not the program's: ↩ reads it.
        app.on_keys(b"\r".to_vec()).await;
        let screen = draw(&app, &mut terminal);
        assert!(screen.contains("Ship the canary first."), "{screen}");
        assert!(
            !sent
                .lock()
                .unwrap()
                .iter()
                .any(|m| matches!(m, valkyrie_proto::ClientMsg::Input { .. })),
            "nothing typed into the session"
        );
        // Esc back to the list, and again closes it; the panes get their room back.
        app.on_keys(b"\x1b".to_vec()).await;
        assert!(app.beside_shown());
        app.on_keys(b"\x1b".to_vec()).await;
        assert!(app.beside.is_none());
        assert_eq!(app.split_body(full).0, whole);

        // A mention of it in the session reads it there at once.
        app.open_beside(Some("8".into())).await;
        let screen = draw(&app, &mut terminal);
        assert!(screen.contains("Ship the canary first."), "{screen}");
        // Focus on another pane of the same tab keeps them.
        let docs_pane = app.view.take();
        app.view = Some(Attached::new(2, "other".into(), None));
        app.others = docs_pane.into_iter().collect();
        assert!(app.beside_shown(), "still this tab's");
        // Another session's tab doesn't show them.
        app.others.clear();
        assert!(!app.beside_shown());
        assert_eq!(app.split_body(full).0, whole);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What its agent showed is listed there too (backlog #744), and over SSH says
    /// where it can be seen.
    #[tokio::test]
    async fn a_sessions_pictures_are_beside_it() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-shown-{}", std::process::id()));
        let (mut app, _) = answering_app(&dir, vec![info(2)]).await;
        app.view = Some(Attached::new(2, "app".into(), None));
        app.on_keys(vec![TABS_KEY, b'D']).await;
        links::OVER_SSH.with(|s| s.set(true));
        let said = |app: &App| {
            let said = app.view.as_ref().and_then(|v| v.notice.clone());
            said.map(|(text, _)| text).unwrap_or_default()
        };
        // The terminal is asked, and says only what it is: it draws none.
        app.on_keys(b"\r".to_vec()).await;
        assert!(!said(&app).contains("open it on"), "{}", said(&app));
        assert_eq!(app.take_answers(b"\x1b[?6cj".to_vec()), b"j");
        assert!(said(&app).contains("open it on the web or phone"));
        // One that never answers is taken for the same, after a moment.
        app.view.as_mut().unwrap().notice = None;
        app.on_keys(b"\r".to_vec()).await;
        links::OVER_SSH.with(|s| s.set(false));
        app.picture_tick();
        assert!(!said(&app).contains("open it on"), "{}", said(&app));
        app.picture_asked.as_mut().unwrap().long_ago();
        app.picture_tick();
        assert!(said(&app).contains("open it on the web or phone"));
        let picture = app.beside.as_ref().unwrap().picture.is_some();
        assert!(app.beside_shown() && !picture, "the list stays");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `^\ C` shows a session's changes in the column its docs use, read from
    /// its repository; `^\ D` swaps back to its docs, and `^\ C` twice closes.
    #[tokio::test]
    async fn a_sessions_changes_open_beside_it() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-diff-{}", std::process::id()));
        let repo = dir.join("repo");
        let mut one = info(1);
        one.cwd = repo.clone();
        // It clears `dir`, so the repository comes after.
        let (mut app, sent) = answering_app(&dir, vec![one, info(2)]).await;
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        git(&["add", "a.txt"]);
        git(&["commit", "-q", "-m", "first"]);
        std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
        app.view = Some(Attached::new(1, "app".into(), None));
        let full = Rect::new(0, 0, 120, 29);
        let whole = app.split_body(full).0;
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        let mut draw = |app: &App| {
            terminal
                .draw(|frame| {
                    let b = app.beside.as_ref().unwrap();
                    app.draw_beside(frame, app.beside_area().unwrap(), true, b);
                })
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol().to_string())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };

        app.on_keys(vec![TABS_KEY, b'C']).await;
        assert!(app.diff_shown() && !app.tab_mode);
        assert!(app.split_body(full).0.width < whole.width);
        let screen = draw(&app);
        assert!(screen.contains("main · 1 file +1 −0"), "{screen}");
        app.on_keys(b"\r".to_vec()).await;
        let screen = draw(&app);
        assert!(screen.contains("    2 + two"), "{screen}");
        assert!(
            !sent
                .lock()
                .unwrap()
                .iter()
                .any(|m| matches!(m, valkyrie_proto::ClientMsg::Input { .. })),
            "nothing typed into the session"
        );

        // Its docs take the column; its changes take it back, then close.
        app.on_keys(vec![TABS_KEY, b'D']).await;
        assert!(app.beside_shown() && !app.diff_shown());
        app.on_keys(vec![TABS_KEY, b'C']).await;
        assert!(app.diff_shown());
        app.on_keys(vec![TABS_KEY, b'C']).await;
        assert!(app.beside.is_none());
        assert_eq!(app.split_body(full).0, whole);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Steps are asked for once per change, and never of an item without any (#733).
    #[tokio::test]
    async fn the_backlog_reads_the_selected_items_steps() {
        let dir = std::env::temp_dir().join(format!("valk-tui-steps-{}", std::process::id()));
        let (mut app, sent) = answering_app(&dir, vec![]).await;
        app.items = vec![backlog::tests::item(1, 1)];
        app.backlog = Some(backlog::Page::default());
        let asked = || {
            let sent = sent.lock().unwrap();
            let steps = |m: &&_| matches!(m, valkyrie_proto::ClientMsg::ItemSteps { .. });
            sent.iter().filter(steps).count()
        };
        app.backlog_facts().await;
        assert_eq!(asked(), 0);
        app.items[0].steps = Some(valkyrie_proto::ItemSteps {
            count: 1,
            ..Default::default()
        });
        app.backlog_facts().await;
        app.backlog_facts().await;
        assert_eq!(asked(), 1);
        let steps = |app: &App| app.backlog.as_ref().unwrap().steps.clone();
        assert_eq!(steps(&app).unwrap().steps[0].note, "by hand");
        app.items[0].steps.as_mut().unwrap().count = 2;
        app.backlog_facts().await;
        assert_eq!(asked(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A pushed list that changes the selected item has its steps read again, with no
    /// key pressed: accepting it, or an agent recording one (backlog #814).
    #[tokio::test]
    async fn a_pushed_list_rereads_the_selected_items_steps() {
        let dir = std::env::temp_dir().join(format!("valk-tui-reread-{}", std::process::id()));
        let (mut app, sent) = answering_app(&dir, vec![]).await;
        let mut item = backlog::tests::item(1, 1);
        item.steps = Some(valkyrie_proto::ItemSteps {
            count: 1,
            ..Default::default()
        });
        app.items = vec![item.clone()];
        app.backlog = Some(backlog::Page::default());
        app.backlog_facts().await;
        let asked = || {
            let sent = sent.lock().unwrap();
            let steps = |m: &&_| matches!(m, valkyrie_proto::ClientMsg::ItemSteps { .. });
            sent.iter().filter(steps).count()
        };
        assert_eq!(asked(), 1);

        let mut accepted = item.clone();
        accepted.updated += 1;
        let mut recorded = accepted.clone();
        recorded.steps.as_mut().unwrap().count = 2;
        // The last one changes nothing of it: nothing to ask.
        for (now, asks) in [(&accepted, 2), (&recorded, 3), (&recorded, 3)] {
            let push = ServerMsg::Items {
                items: vec![now.clone()],
                launches: vec![],
            };
            let changed = app.on_push(push).unwrap();
            app.after_pushes(None, changed).await;
            let page = app.backlog.as_ref().unwrap();
            let read = page.steps.as_ref().map(|l| l.key);
            assert_eq!(
                read,
                work_steps::key(now),
                "what was read is of the item now"
            );
            assert_eq!(asked(), asks);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An agent's new backlog proposal pops up as a toast that names how to answer
    /// it; `b` in tab mode opens the backlog on it. The setting turns it off.
    #[tokio::test]
    async fn a_new_backlog_proposal_pops_up() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-pop-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.settings.sound = false;
        app.settings.desktop = false;
        let item = |id: u32, status: &str, by: &str| -> Item {
            serde_json::from_value(serde_json::json!({
                "id": id, "number": id, "title": format!("item {id}"), "status": status, "by": by,
                "project": "/r/app", "created": 0, "updated": 0,
            }))
            .unwrap()
        };
        let mut items = vec![item(1, "open", "human"), item(2, "proposed", "claude")];
        let push = |items: &[Item]| ServerMsg::Items {
            items: items.to_vec(),
            launches: vec![],
        };
        app.on_push(push(&items)).unwrap();
        assert!(
            app.toast().is_none(),
            "what was there on connecting isn't news"
        );

        items.push(item(3, "proposed", "claude"));
        app.on_push(push(&items)).unwrap();
        let toast = app.toast().expect("the new proposal shows as a toast");
        assert_eq!(toast.proposal, Some(3));
        let line: String = app
            .toast_line(toast)
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(line.contains("■ claude proposed #3 item 3"), "{line}");
        // The home screen's `a` is the decisions': there `b` opens it.
        assert!(line.contains("b open"), "{line}");

        app.view = Some(Attached::new(1, "proj1".into(), None));
        let toast = app.toast().unwrap();
        let hint = app.toast_hint(toast).unwrap();
        assert!(hint.ends_with("a accept #3 · x decline"), "{hint}");
        // With something to accept in this session, `a` reads that, and says so: a
        // toast that pops as you press it accepts nothing (backlog #745).
        let of = valkyrie_proto::AskOf::Item { id: 9 };
        app.moves = vec![asks::tests::asks(of, "accept #9", 1)];
        let hint = app.toast_hint(app.toast().unwrap()).unwrap();
        assert!(
            hint.ends_with("x decline · b open") && !hint.contains("accept"),
            "{hint}"
        );
        app.moves.clear();
        app.on_keys(vec![TABS_KEY, b'b']).await;
        let rows = app.backlog_rows();
        let cursor = app.backlog.as_ref().expect("the backlog opened").cursor;
        assert_eq!(rows[cursor].1.id, 3, "on the proposal");
        assert!(app.toast().is_none(), "opening it answers the toast");

        // Off: no toast.
        app.backlog = None;
        app.settings.proposals = false;
        items.push(item(4, "proposed", "codex"));
        app.on_push(push(&items)).unwrap();
        assert!(app.toast().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `A` adopts a live session of any hooked agent, pi and copilot included
    /// (backlog #459), and never a shell, whose turns nothing reports.
    #[tokio::test]
    async fn a_adopts_any_hooked_agent_but_not_a_shell() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-adopt-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        let agents = ["claude", "codex", "pi", "copilot", "generic"];
        app.sessions = (1..=agents.len() as SessionId)
            .map(|id| {
                let mut s = info(id);
                s.status.agent = agents[id as usize - 1].into();
                s
            })
            .collect();
        app.cursor_moved = true;
        let adoptable: Vec<_> = (0..app.rows())
            .filter_map(|i| {
                app.selected = i;
                app.selection().0.map(|id| (id, app.adoptable().is_some()))
            })
            .collect();
        assert_eq!(
            adoptable,
            [(1, true), (2, true), (3, true), (4, true), (5, false)]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// One selection runs over the Inbox: the queue, then one row for every
    /// proposal, then every session, the queued one too (backlog #387). It stays
    /// on its row as the rows above it come and go.
    #[tokio::test]
    async fn selection_runs_over_queue_decisions_and_sessions() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-prop-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.sessions = vec![info(1), info(2)];
        app.queue = vec![queued(2)];
        app.cursor_moved = true;
        app.selected = 3; // session 1, under the queue's row, the composer and the orchestrator
        assert!(
            app.on_push(ServerMsg::Proposals {
                items: vec![proposed("/r/a", 1, "one"), proposed("/r/b", 1, "two")],
            })
            .unwrap()
        );
        // The decisions' row above moved the cursor down with its session.
        assert_eq!((app.selected, app.selection().0), (4, Some(1)));
        assert_eq!(app.need_you(), 3, "the queue's one and both proposals");

        let walk: Vec<_> = (0..app.rows())
            .map(|i| {
                app.selected = i;
                (
                    app.proposal().map(|d| d.title.clone()),
                    app.queue_index(),
                    app.selection().0,
                )
            })
            .collect();
        assert_eq!(
            walk,
            [
                (None, Some(0), Some(2)),
                // a/d answer the oldest proposal, the one the detail shows.
                (Some("one".into()), None, None),
                // The composer and the orchestrator, under what waits.
                (None, None, None),
                (None, None, None),
                (None, None, Some(1)),
                (None, None, Some(2)),
            ]
        );

        // On the decisions' row: it stays there as they're answered...
        app.selected = 1;
        app.on_push(ServerMsg::Proposals {
            items: vec![proposed("/r/b", 1, "two")],
        })
        .unwrap();
        assert_eq!(app.proposal().unwrap().title, "two");
        // ...and once none are left, the cursor stays where it was: on the next row.
        app.on_push(ServerMsg::Proposals { items: vec![] }).unwrap();
        assert_eq!((app.selected, app.row()), (1, Some(InboxRow::Compose)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Jobs (backlog #477): `J` opens the section, the pushed list shows each
    /// job's line and what it runs, ↩ reads a job's runs, and `r` and `p` go to
    /// the daemon as `valk jobs run` and `pause` do. Esc goes back, then home.
    #[tokio::test]
    async fn jobs_open_with_j_list_what_was_pushed_and_send_their_actions() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use valkyrie_proto::{ClientMsg, Job, JobAction, JobEnv, JobRun, JobView};
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-jobs-{}", std::process::id()));
        let (mut app, sent) = answering_app(&dir, vec![info(1)]).await;
        let job = Job {
            name: "mail".into(),
            cron: "0 7 * * *".into(),
            folder: "/home/u".into(),
            profile: None,
            push: Default::default(),
            timeout_secs: None,
            paused: false,
            quiet: true,
            reports: None,
            run: JobRun::Agent {
                agent: "claude".into(),
                model: "haiku".into(),
                fallback_model: None,
                prompt: "hi".into(),
                env: JobEnv::Inherit,
                permission: None,
                allowed_tools: Vec::new(),
                mcp_config: None,
            },
        };
        app.on_push(ServerMsg::Jobs {
            jobs: vec![JobView {
                job,
                next_ms: None,
                held: None,
                last: None,
            }],
            proposals: Vec::new(),
        })
        .unwrap();
        assert_eq!(home_keys(b"J", &Keymap::default()), [HomeKey::Jobs]);
        app.on_home_key(HomeKey::Jobs).await;
        assert_eq!(app.section(), Section::Jobs);

        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        terminal
            .draw(|frame| {
                let page = app.jobs_page.as_ref().unwrap();
                page.draw(
                    frame,
                    app.jobs.as_deref(),
                    &[],
                    |_| false,
                    0,
                    app.settings.theme,
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: Vec<String> = (0..20)
            .map(|y| (0..100).map(|x| buffer[(x, y)].symbol()).collect())
            .collect();
        let all = text.join("\n");
        assert!(
            all.contains("Every day at 07:00 · no next run · hasn't run yet"),
            "{all}"
        );
        assert!(keysheet::said().contains("n new job"));

        app.on_input(b"\rrp".to_vec()).await;
        let asked: Vec<JobAction> = sent
            .lock()
            .unwrap()
            .iter()
            .filter_map(|m| match m {
                ClientMsg::Jobs { action, .. } => Some(action.clone()),
                _ => None,
            })
            .collect();
        let mail = || "mail".to_owned();
        assert_eq!(
            asked,
            [
                JobAction::History { name: Some(mail()) },
                JobAction::Run {
                    name: mail(),
                    retry: false
                },
                JobAction::Pause {
                    name: mail(),
                    paused: true
                },
            ]
        );
        app.on_input(b"\x1b".to_vec()).await;
        assert_eq!(app.section(), Section::Jobs);
        app.on_input(b"\x1b".to_vec()).await;
        assert_eq!(app.section(), Section::Inbox);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Another host's news reaches the Jobs page while it's open (#532).
    #[tokio::test]
    async fn the_jobs_page_follows_other_hosts_while_its_open() {
        use valkyrie_proto::{HostNews, HostSaid};
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-farjobs-{}", std::process::id()));
        let (mut app, sent) = answering_app(&dir, vec![info(1)]).await;
        app.far = far::Far::follow(
            vec!["box".into()],
            Some(|hosts| {
                let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
                for said in [
                    HostSaid::Linked,
                    HostSaid::Push(Box::new(ServerMsg::Jobs {
                        jobs: vec![jobs::tests::view("backup", None)],
                        proposals: Vec::new(),
                    })),
                ] {
                    let entry = hosts[0].clone();
                    tx.send(HostNews { entry, said }).unwrap();
                }
                rx
            }),
        );
        let mut page = jobs::Page::list();
        page.hosts_now(&app.far.hosts);
        app.jobs_page = Some(page);
        for _ in 0..2 {
            let news = app.far.next().await;
            app.on_far(news);
        }
        app.on_input(b"\r".to_vec()).await;
        assert_eq!(
            app.jobs_page.as_ref().and_then(jobs::Page::open_job),
            Some("backup")
        );
        app.on_input(b"rpexx".to_vec()).await;
        assert!(
            !sent
                .lock()
                .unwrap()
                .iter()
                .any(|m| matches!(m, valkyrie_proto::ClientMsg::Jobs { .. })),
            "home's daemon is asked nothing of it"
        );
        app.on_input(b"\x1b".to_vec()).await;
        app.on_input(b"\x1b".to_vec()).await;
        assert!(app.jobs_page.is_none());
        assert_eq!(app.far.hosts.len(), 1, "Needs you follows it still");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The cases the web app is tested on too (`attention.test.ts`).
    #[tokio::test]
    async fn needs_you_goes_by_what_it_holds_up_then_the_longest_wait() {
        use valkyrie_proto::{HostNews, HostSaid};
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-order-{}", std::process::id()));
        let (mut app, _) = answering_app(&dir, Vec::new()).await;
        app.follow_hosts(vec!["box:7900".into()]);
        app.on_far(HostNews {
            entry: "box:7900".into(),
            said: HostSaid::Linked,
        });
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../valkyrie-proto/tests/fixtures/needs_order.json"
        ))
        .unwrap();
        for case in cases {
            let push = |far: bool| {
                let (mut items, mut moves) = (Vec::new(), Vec::new());
                for (n, r) in (1..).zip(case["rows"].as_array().unwrap()) {
                    if r["far"].as_bool().unwrap_or_default() != far {
                        continue;
                    }
                    let or = |k: &str, or: &str| r[k].as_str().unwrap_or(or).to_owned();
                    let holds = r["holds"].as_u64().unwrap_or(0) as u32;
                    if r["session"].as_bool().unwrap_or_default() {
                        let mut q = queued(n);
                        q.name = or("key", "");
                        q.status.state =
                            serde_json::from_value(or("state", "needs_input").into()).unwrap();
                        (q.status.since_ms, q.holds) = (r["since"].as_u64().unwrap(), holds);
                        items.push(q);
                    } else {
                        let m = serde_json::json!({"kind": or("kind", "ship"), "text": r["key"],
                            "what": "w", "door": {"to": "item", "id": n}, "from": [],
                            "last_ms": r["since"], "since_ms": r["first"], "holds": holds});
                        moves.push(serde_json::from_value(m).unwrap());
                    }
                }
                ServerMsg::Queue {
                    items,
                    moves,
                    replies: Vec::new(),
                }
            };
            app.on_push(push(false)).unwrap();
            app.on_far(HostNews {
                entry: "box:7900".into(),
                said: HostSaid::Push(Box::new(push(true))),
            });
            let far = &app.far.hosts[0].needs;
            let name = |list: &[QueueItem], id| {
                let q = list.iter().find(|q| q.session == id);
                q.unwrap().name.clone()
            };
            let got: Vec<String> = app
                .inbox_rows()
                .into_iter()
                .filter_map(|r| match r {
                    InboxRow::Queue(i) => Some(app.queue[i].name.clone()),
                    InboxRow::Move(i) => Some(app.moves[i].text.clone()),
                    InboxRow::Far(_, far::Row::Session(id)) => Some(name(&far.queue, id)),
                    InboxRow::Far(_, far::Row::Move(i)) => Some(far.moves[i].text.clone()),
                    _ => None,
                })
                .collect();
            assert_eq!(serde_json::json!(got), case["want"], "{}", case["name"]);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_row_says_what_it_holds_up_before_what_it_says() {
        let t = &theme::DRACULA;
        let text = |l: Line| {
            l.spans
                .iter()
                .map(|s| s.content.to_string())
                .collect::<String>()
        };
        let mut q = queued(1);
        q.status.summary = Some("which port?".into());
        q.holds = 2;
        let row = text(inbox_queue_row(None, &q, None, 0, 0, 80, t));
        assert!(row.contains("holding up 2 pieces · which port?"), "{row}");
        let mut m: valkyrie_proto::Move = serde_json::from_value(serde_json::json!({
            "kind": "merge", "text": "merge PR #7", "what": "login", "from": ["a", "b"],
            "door": {"to": "pr", "url": "https://x/7"}, "last_ms": 600_000, "since_ms": 0, "holds": 1}))
        .unwrap();
        let row = text(move_row(None, &m, 7_200_000, 80, t));
        assert!(row.contains("holding up 1 piece · login"), "{row}");
        assert!(
            row.trim_end().ends_with("2h"),
            "since the first said it: {row}"
        );
        assert!(
            move_lines(&m, t)
                .into_iter()
                .any(|l| text(l) == "holding up 1 piece")
        );
        // A name too long for both leaves it whole.
        (m.text, m.holds) = ("approve the new checkout copy before Friday".into(), 2);
        let row = text(move_row(None, &m, 0, 60, t));
        assert!(row.contains("holding up 2 pieces"), "{row}");
        m.holds = 0;
        assert!(!text(move_row(None, &m, 0, 80, t)).contains("holding"));
    }

    /// What waits on you on another host is in Needs you (#541): a row a kind
    /// beside home's, counted, naming its host and read in the preview. No key
    /// answers it from here, the cursor stays on it as pushes come, and it goes
    /// with its link.
    #[tokio::test]
    async fn another_hosts_needs_you_is_listed_read_only() {
        use valkyrie_proto::{HostNews, HostSaid};
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-farneed-{}", std::process::id()));
        let (mut app, sent) = answering_app(&dir, vec![info(1)]).await;
        app.follow_hosts(vec!["box:7900".into()]);
        fn hear(app: &mut App, said: HostSaid) {
            app.on_far(HostNews {
                entry: "box:7900".into(),
                said,
            });
        }
        fn push(app: &mut App, msg: serde_json::Value) {
            let msg = serde_json::from_value(msg).unwrap();
            hear(app, HostSaid::Push(Box::new(msg)));
        }
        let mv = |text: &str| {
            serde_json::json!({"kind": "merge", "text": text, "what": "login",
                "door": {"to": "pr", "url": "https://x/1"}, "from": ["a"], "last_ms": 1})
        };
        let report = |id: u64, waiting: bool| {
            serde_json::json!({"id": id, "job": "mail", "session": 7, "cwd": "/h",
                "agent": "claude", "ok": false, "why": "exit 1", "message": "no route to imap",
                "at_ms": 1, "waiting": waiting, "push": "always"})
        };
        hear(&mut app, HostSaid::Linked);
        app.on_push(ServerMsg::Queue {
            items: vec![queued(1)],
            moves: Vec::new(),
            replies: Vec::new(),
        })
        .unwrap();
        // The same session id as home's: another session.
        hear(
            &mut app,
            HostSaid::Push(Box::new(ServerMsg::Queue {
                items: vec![QueueItem {
                    name: "deploy".into(),
                    ..queued(1)
                }],
                moves: vec![serde_json::from_value(mv("merge PR #7")).unwrap()],
                replies: Vec::new(),
            })),
        );
        push(
            &mut app,
            serde_json::json!({"t": "reports", "items": [report(4, true), report(3, false)]}),
        );
        push(
            &mut app,
            serde_json::json!({"t": "jobs", "jobs": [], "proposals": [{"id": 5, "by": "claude",
                "made_ms": 1, "job": {"name": "backup", "cron": "@daily", "folder": "/h",
                "run": {"kind": "command", "argv": ["restic"]}}}]}),
        );
        push(
            &mut app,
            serde_json::json!({"t": "items", "items": [], "launches": [{"id": 1,
                "project": "/r/api", "item": 9, "number": 9, "title": "Fix login",
                "agent": "claude", "why": "next", "made": 1}]}),
        );
        push(
            &mut app,
            serde_json::json!({"t": "disk", "low": [{"path": "/srv", "free": 8_240_000_000u64,
                "total": 1_800_000_000_000u64}]}),
        );
        let far = |row| InboxRow::Far(0, row);
        assert_eq!(
            app.inbox_rows(),
            [
                far(far::Row::Disk),
                InboxRow::Queue(0),
                far(far::Row::Session(1)),
                far(far::Row::Move(0)),
                far(far::Row::Failed(4)),
                far(far::Row::Job(5)),
                InboxRow::Compose,
                InboxRow::Orchestrator,
                InboxRow::Session(1),
            ]
        );
        assert_eq!(app.need_you(), 6);
        for (row, listed, detail) in [
            (0, "box · 8.2 GB free", "8.2 GB free of 1.8 TB"),
            (2, "deploy", "claude"),
            (3, "box · login", "merge PR #7"),
            (4, "box · exit 1", "no route to imap"),
            (5, "box · backup", "restic"),
        ] {
            app.selected = row;
            app.cursor_moved = true;
            let screen = home_screen(&app, 140);
            for want in [listed, detail, "answer it on box, over valk --remote"] {
                assert!(
                    screen.iter().any(|r| r.contains(want)),
                    "{want}: {screen:#?}"
                );
            }
            assert!(keysheet::said().starts_with("↩ answer on box"));
            // Nothing here answers it.
            let before = sent.lock().unwrap().len();
            for key in [HomeKey::Accept, HomeKey::Reject, HomeKey::Answer(1)] {
                app.on_home_key(key).await;
                assert!(app.status.contains("waits on box"), "{}", app.status);
            }
            app.on_home_key(HomeKey::Kill).await;
            assert_eq!(sent.lock().unwrap().len(), before);
        }
        // A move above it, and home's own disk: the cursor stays on its row.
        app.selected = 3;
        hear(
            &mut app,
            HostSaid::Push(Box::new(ServerMsg::Queue {
                items: Vec::new(),
                moves: ["merge PR #8", "merge PR #7"]
                    .map(|m| serde_json::from_value(mv(m)).unwrap())
                    .into(),
                replies: Vec::new(),
            })),
        );
        assert_eq!(app.row(), Some(far(far::Row::Move(1))));
        // Enter goes there, in a session of its own.
        app.on_home_key(HomeKey::Enter).await;
        let spawned = sent.lock().unwrap().iter().find_map(|m| match m {
            valkyrie_proto::ClientMsg::Spawn { spec, .. } => Some(spec.command[1..].to_vec()),
            _ => None,
        });
        assert_eq!(spawned.unwrap(), ["--remote", "box"]);
        // Gone with its link; the calm line doesn't speak for it.
        hear(&mut app, HostSaid::Away("asleep".into()));
        app.on_push(ServerMsg::Queue {
            items: Vec::new(),
            moves: Vec::new(),
            replies: Vec::new(),
        })
        .unwrap();
        assert_eq!(app.need_you(), 0);
        assert!(
            home_screen(&app, 140)
                .iter()
                .any(|r| r.contains("nothing needs you · box not heard from"))
        );
        // The same list again keeps the link; a changed one is followed anew.
        app.follow_hosts(vec!["box:7900".into()]);
        assert_eq!(app.far.unheard(), ["box"]);
        app.follow_hosts(vec!["lap".into()]);
        assert_eq!(app.far.hosts.len(), 1);
        assert!(app.far.unheard().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A job an agent proposed (backlog #522) is a row of its own in Needs you,
    /// counted there; its preview shows the spec with what it hands the run
    /// marked ⚠ and the env file as a path. `a` approves it, `d` rejects it,
    /// and ↩ opens it in the Jobs dialog, where saving approves it as edited and
    /// Esc goes back to the Inbox.
    #[tokio::test]
    async fn a_proposed_job_waits_in_needs_you_for_a_d_or_an_edit() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use valkyrie_proto::{ClientMsg, Job, JobAction, JobEnv, JobProposal, JobRun};
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-jobprop-{}", std::process::id()));
        let (mut app, sent) = answering_app(&dir, vec![info(1)]).await;
        let job = Job {
            name: "mail".into(),
            cron: "0 7 * * *".into(),
            folder: "/home/u".into(),
            profile: None,
            push: Default::default(),
            timeout_secs: None,
            paused: false,
            quiet: false,
            reports: None,
            run: JobRun::Agent {
                agent: "claude".into(),
                model: "haiku".into(),
                fallback_model: None,
                prompt: "sum up my mail".into(),
                env: JobEnv::File("/home/u/.config/valk/mail.env".into()),
                permission: None,
                allowed_tools: vec!["mcp__gmail".into()],
                mcp_config: None,
            },
        };
        let proposal = |id| JobProposal {
            id,
            job: job.clone(),
            was: None,
            by: "claude".into(),
            session: Some((4, 1)),
            session_name: Some("assistant".into()),
            made_ms: 0,
        };
        let before = app.need_you();
        app.on_push(ServerMsg::Jobs {
            jobs: Vec::new(),
            proposals: vec![proposal(3), proposal(5)],
        })
        .unwrap();
        assert_eq!(app.need_you(), before + 2, "each counts");
        let at = app
            .inbox_rows()
            .iter()
            .position(|r| *r == InboxRow::Job(3))
            .expect("listed");
        app.selected = at;
        app.cursor_moved = true;

        let mut terminal = Terminal::new(TestBackend::new(160, 30)).unwrap();
        terminal
            .draw(|frame| {
                let [body, bar] = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                    .areas(frame.area());
                app.draw_home(frame, body, bar);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let all: String = (0..30)
            .map(|y| {
                (0..160)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect();
        assert!(all.contains("job proposed"), "{all}");
        assert!(
            all.contains("New job mail · from claude in assistant"),
            "{all}"
        );
        assert!(all.contains("⚠ allow      mcp__gmail"), "{all}");
        assert!(
            all.contains("⚠ env        /home/u/.config/valk/mail.env"),
            "{all}"
        );

        app.on_home_key(HomeKey::Accept).await;
        // The second, edited in the dialog: a new name, then ↩ approves it.
        app.selected = app
            .inbox_rows()
            .iter()
            .position(|r| *r == InboxRow::Job(5))
            .unwrap();
        app.on_home_key(HomeKey::Enter).await;
        assert!(app.jobs_page.as_ref().is_some_and(jobs::Page::typing));
        app.on_input(b"\x7f\x7f\x7f\x7finbox\r".to_vec()).await;
        app.on_input(b"\x1b".to_vec()).await;
        assert!(app.jobs_page.is_none() || !app.jobs_page.as_ref().unwrap().typing());
        let asked: Vec<JobAction> = sent
            .lock()
            .unwrap()
            .iter()
            .filter_map(|m| match m {
                ClientMsg::Jobs { action, .. } => Some(action.clone()),
                _ => None,
            })
            .collect();
        let mut renamed = job.clone();
        renamed.name = "inbox".into();
        assert_eq!(
            asked[..2],
            [
                JobAction::Answer {
                    id: 3,
                    approve: true,
                    job: None
                },
                JobAction::Answer {
                    id: 5,
                    approve: true,
                    job: Some(Box::new(renamed))
                },
            ]
        );
        // Esc out of a proposal's dialog goes back to the Inbox.
        app.jobs_page = Some(jobs::Page::answer(&proposal(5)));
        app.on_input(b"\x1b".to_vec()).await;
        assert!(app.jobs_page.is_none());
        // `d` rejects.
        app.on_push(ServerMsg::Jobs {
            jobs: Vec::new(),
            proposals: vec![proposal(5)],
        })
        .unwrap();
        app.selected = app
            .inbox_rows()
            .iter()
            .position(|r| *r == InboxRow::Job(5))
            .unwrap();
        app.on_home_key(HomeKey::Reject).await;
        let last = sent.lock().unwrap().iter().rev().find_map(|m| match m {
            ClientMsg::Jobs { action, .. } => Some(action.clone()),
            _ => None,
        });
        assert_eq!(
            last,
            Some(JobAction::Answer {
                id: 5,
                approve: false,
                job: None
            })
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Unattended runs' reports (backlog #450): unread ones are listed under
    /// Reports, between Needs you and Sessions, and never count as needing you.
    /// ↩ opens one and marks it read, which takes it off the Inbox; `u` lists
    /// them all, read ones too.
    #[tokio::test]
    async fn reports_sit_beside_needs_you_and_leave_once_read() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-reports-{}", std::process::id()));
        let (mut app, sent) = answering_app(&dir, vec![info(1)]).await;
        let report = |id: u64, ok: bool, read: bool| RunReport {
            id,
            job: "mail".into(),
            job_name: None,
            session: 1,
            started: 0,
            cwd: "/home/u".into(),
            agent: "claude".into(),
            ok,
            why: (!ok).then(|| "asked a question".into()),
            message: format!("report {id} says hi"),
            at_ms: 0,
            read,
            push: Default::default(),
            place: Default::default(),
            waiting: false,
        };
        app.queue = vec![queued(1)];
        // A personal job's report is Chat's, not the Inbox's (backlog #526).
        let personal = RunReport {
            place: valkyrie_proto::Place::Personal,
            ..report(4, true, false)
        };
        app.on_push(ServerMsg::Reports {
            items: vec![
                personal,
                report(3, true, false),
                report(2, false, false),
                report(1, true, true),
            ],
        })
        .unwrap();
        assert_eq!(app.need_you(), 1, "a report never needs you");
        let rows = app.inbox_rows();
        assert_eq!(
            rows,
            [
                InboxRow::Queue(0),
                InboxRow::Compose,
                InboxRow::Orchestrator,
                InboxRow::Report(3),
                InboxRow::Report(2),
                InboxRow::Session(1)
            ]
        );
        // The cursor rests on what needs you, never on a report.
        assert_eq!(app.inbox_rows()[app.resting_row()], InboxRow::Queue(0));

        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal
            .draw(|frame| {
                let [body, bar] = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                    .areas(frame.area());
                app.draw_home(frame, body, bar);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: Vec<String> = (0..30)
            .map(|y| (0..100).map(|x| buffer[(x, y)].symbol()).collect())
            .collect();
        let find = |what: &str| text.iter().position(|r| r.contains(what));
        let (needs, reports, sessions) = (
            find("Needs you 1").expect("Needs you"),
            find("Reports 2").expect("Reports"),
            find("Sessions 1").expect("Sessions"),
        );
        assert!(needs < reports && reports < sessions, "{}", text.join("\n"));
        assert!(
            text[reports + 1].contains("mail · done") && text[reports + 1].contains("report 3")
        );
        assert!(text[reports + 2].contains("mail · asked a question"));
        assert!(
            find("report 1 says hi").is_none(),
            "a read one isn't listed"
        );
        assert!(
            find("report 4 says hi").is_none(),
            "a personal one is Chat's"
        );

        // ↩ on the first report opens it and marks it read.
        app.selected = 3;
        app.cursor_moved = true;
        app.on_home_key(HomeKey::Enter).await;
        assert_eq!(app.reports_page.as_ref().and_then(|p| p.read_id()), Some(3));
        assert!(
            sent.lock()
                .unwrap()
                .iter()
                .any(|m| matches!(m, valkyrie_proto::ClientMsg::MarkReportRead { id: 3, .. }))
        );
        assert_eq!(app.section(), Section::History);
        app.on_input(b"\x1b".to_vec()).await;
        assert!(app.reports_page.is_none());
        assert_eq!(app.unread_reports().count(), 1);

        // u lists them all, read ones too.
        assert_eq!(home_keys(b"u", &Keymap::default()), [HomeKey::Reports]);
        app.on_home_key(HomeKey::Reports).await;
        assert_eq!(app.reports_page.as_ref().and_then(|p| p.read_id()), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A scheduled job's report runs it again (`r`, as the job page's `r`
    /// does) and opens it on the Jobs page (`o`), backlog #528. A report from
    /// a run started by hand offers neither.
    #[tokio::test]
    async fn a_job_report_runs_its_job_again_and_opens_it() {
        use valkyrie_proto::{ClientMsg, JobAction};
        let dir =
            std::env::temp_dir().join(format!("valkyrie-tui-report-job-{}", std::process::id()));
        let (mut app, sent) = answering_app(&dir, vec![info(1)]).await;
        let report = |id: u64, job: &str, job_name: Option<&str>| RunReport {
            id,
            job: job.into(),
            job_name: job_name.map(Into::into),
            session: 1,
            started: 0,
            cwd: "/home/u".into(),
            agent: "claude".into(),
            ok: false,
            why: Some("exited 1".into()),
            message: "no mail server".into(),
            at_ms: 0,
            read: true,
            push: Default::default(),
            place: Default::default(),
            waiting: false,
        };
        app.on_push(ServerMsg::Reports {
            items: vec![
                report(2, "mail (fallback haiku)", Some("mail")),
                report(1, "by-hand", None),
            ],
        })
        .unwrap();
        app.on_push(ServerMsg::Jobs {
            jobs: vec![crate::jobs::tests::view("mail", None)],
            proposals: Vec::new(),
        })
        .unwrap();
        let asked = || -> Vec<JobAction> {
            sent.lock()
                .unwrap()
                .iter()
                .filter_map(|m| match m {
                    ClientMsg::Jobs { action, .. } => Some(action.clone()),
                    _ => None,
                })
                .collect()
        };

        // The hand-started one: nothing goes to the daemon.
        app.open_report(1).await;
        app.on_input(b"r".to_vec()).await;
        assert!(asked().is_empty());
        app.on_input(b"\x1b".to_vec()).await;

        app.open_report(2).await;
        app.on_input(b"r".to_vec()).await;
        assert_eq!(
            asked(),
            [
                // Its run, for the page's facts: looked for once.
                JobAction::History {
                    name: Some("mail".into())
                },
                JobAction::Run {
                    name: "mail".into(),
                    retry: false
                }
            ]
        );
        assert!(app.reports_page.is_some(), "r stays on the report");
        app.on_input(b"o".to_vec()).await;
        assert!(app.reports_page.is_none());
        assert_eq!(app.section(), Section::Jobs);
        assert_eq!(
            app.jobs_page.as_ref().and_then(jobs::Page::open_job),
            Some("mail")
        );
        assert_eq!(
            asked().last(),
            Some(&JobAction::History {
                name: Some("mail".into())
            })
        );
        // Esc goes to the list, as from a job opened there.
        app.on_input(b"\x1b".to_vec()).await;
        assert!(app.jobs_page.as_ref().is_some_and(jobs::Page::at_list));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A job's failed run that waits (backlog #527) is a Needs-you row,
    /// counted, not a Reports row; its preview shows what went wrong, and ↩
    /// opens the report, which marks it read.
    #[tokio::test]
    async fn a_waiting_failure_is_in_needs_you_until_opened() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-failed-{}", std::process::id()));
        let (mut app, sent) = answering_app(&dir, vec![info(1)]).await;
        let report = |id: u64, ok: bool, waiting: bool| RunReport {
            id,
            job: format!("job{id}"),
            job_name: None,
            session: 1,
            started: 0,
            cwd: "/home/u".into(),
            agent: "generic".into(),
            ok,
            why: (!ok).then(|| "exited 3".into()),
            message: format!("disk {id} is full"),
            at_ms: 0,
            read: false,
            push: Default::default(),
            place: Default::default(),
            waiting,
        };
        app.on_push(ServerMsg::Reports {
            items: vec![
                report(3, false, true),
                report(2, false, false),
                report(1, true, false),
            ],
        })
        .unwrap();
        assert_eq!(app.need_you(), 1, "the waiting failure counts");
        assert_eq!(
            app.inbox_rows(),
            [
                InboxRow::Failed(3),
                InboxRow::Compose,
                InboxRow::Orchestrator,
                InboxRow::Report(2),
                InboxRow::Report(1),
                InboxRow::Session(1)
            ]
        );
        assert_eq!(app.inbox_rows()[app.resting_row()], InboxRow::Failed(3));
        app.selected = 0;
        app.cursor_moved = true;

        let mut terminal = Terminal::new(TestBackend::new(160, 30)).unwrap();
        terminal
            .draw(|frame| {
                let [body, bar] = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                    .areas(frame.area());
                app.draw_home(frame, body, bar);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let all: String = (0..30)
            .map(|y| {
                (0..160)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect();
        assert!(all.contains("Needs you 1"), "{all}");
        assert!(all.contains("Reports 2"), "{all}");
        assert!(all.contains("failed job3"), "{all}");
        assert!(all.contains("job3 failed"), "the preview: {all}");
        assert!(keysheet::said().starts_with("↩ open report"));

        app.on_home_key(HomeKey::Enter).await;
        assert_eq!(app.reports_page.as_ref().and_then(|p| p.read_id()), Some(3));
        assert!(
            sent.lock()
                .unwrap()
                .iter()
                .any(|m| matches!(m, valkyrie_proto::ClientMsg::MarkReportRead { id: 3, .. }))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A row at home has its item's stage in squares before the age (backlog #751),
    /// and so has its card in Needs you; without an item, or driving a feature, none.
    #[tokio::test]
    async fn home_rows_show_the_stage_of_the_item_they_are_on() {
        let dir = std::env::temp_dir().join(format!("valk-tui-stage-{}", std::process::id()));
        let (mut app, _) = answering_app(&dir, vec![info(1), info(2), info(3), info(4)]).await;
        let rows = |app: &App| -> Vec<String> {
            home_screen(app, 140)
                .into_iter()
                .filter(|l| l.contains('▪') || l.contains('▫'))
                .collect()
        };
        assert_eq!(rows(&app), Vec::<String>::new(), "no items, no column");
        let on = |id: u32, session: SessionId| {
            let mut i = backlog::tests::item(id, 1);
            i.boot = app.boot();
            i.sessions = vec![session];
            i
        };
        let mut piece = on(12, 2);
        piece.parent = Some(13);
        piece.pr = Some("https://github.com/o/r/pull/9".into());
        app.items = vec![on(11, 1), piece, on(13, 3)];
        let drawn = rows(&app);
        assert_eq!(drawn.len(), 2, "{drawn:#?}");
        assert!(drawn[0].contains("  ▪▪▫▫ "), "{drawn:#?}");
        assert!(drawn[1].contains("  ▪▪▪▫ "), "{drawn:#?}");
        app.queue = vec![queued(1)];
        assert_eq!(rows(&app).len(), 3, "its card in Needs you has it too");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The Inbox is one list, Needs you then Sessions. Sessions lists every
    /// session, waiting or not, so its count is how many you have going and never
    /// drops when one asks (backlog #387). It keeps tab order whatever each one's
    /// state, and each row shows its tab number (Alt+digit). Rows carry no path,
    /// command or adapter column.
    #[tokio::test]
    async fn angle_brackets_move_the_selected_session_on_home() {
        use valkyrie_proto::ClientMsg;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-order-{}", std::process::id()));
        let mut chat = info(2);
        chat.kind = valkyrie_proto::SessionKind::Chat;
        let (mut app, sent) =
            answering_app(&dir, vec![info(1), chat, info(3), info(4), info(5)]).await;
        let leaf = |session| Box::new(Pane::Leaf { session });
        app.layouts = vec![Pane::Split {
            axis: valkyrie_proto::Axis::Rows,
            ratio: 500,
            a: leaf(3),
            b: leaf(4),
        }];
        let select = |app: &mut App, id| {
            app.selected = app
                .inbox_rows()
                .iter()
                .position(|r| *r == InboxRow::Session(id))
                .unwrap();
        };
        // By tab: past the chat, which has no row, and past both panes of a split.
        select(&mut app, 1);
        for (key, order, to) in [
            (HomeKey::MoveDown, [2, 3, 4, 1, 5], Some(2)),
            (HomeKey::MoveDown, [2, 3, 4, 5, 1], Some(3)),
            (HomeKey::MoveDown, [2, 3, 4, 5, 1], None),
            (HomeKey::MoveUp, [2, 3, 4, 1, 5], Some(2)),
            (HomeKey::MoveUp, [2, 1, 3, 4, 5], Some(1)),
            (HomeKey::MoveUp, [2, 1, 3, 4, 5], None),
        ] {
            sent.lock().unwrap().clear();
            app.on_home_key(key).await;
            let ids: Vec<_> = app.sessions.iter().map(|s| s.id).collect();
            assert_eq!(ids, order);
            assert_eq!(app.row(), Some(InboxRow::Session(1)), "the cursor follows");
            let asked = sent.lock().unwrap().iter().find_map(|m| match m {
                ClientMsg::Move { session: 1, to, .. } => Some(*to),
                _ => None,
            });
            assert_eq!(asked, to);
        }
        // Not on a row that isn't a session's.
        app.selected = 0;
        sent.lock().unwrap().clear();
        app.on_home_key(HomeKey::MoveDown).await;
        assert!(sent.lock().unwrap().is_empty());
        assert_eq!(
            home_keys(b"<>", &Keymap::default()),
            [HomeKey::MoveUp, HomeKey::MoveDown]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Backlog #668: a session an agent started is drawn under that agent's, and
    /// `<` and `>` move it among the others there. Tab numbers stay the tabs'.
    #[tokio::test]
    async fn sessions_an_agent_started_sit_under_it_and_move_among_themselves() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-nest-{}", std::process::id()));
        let session = |id, name: &str, by| {
            let mut s = info(id);
            s.name = name.into();
            s.started_by = by;
            s
        };
        let sessions = vec![
            session(1, "lead", None),
            session(2, "mine", None),
            session(3, "first", Some(1)),
            session(4, "second", Some(1)),
            session(5, "deeper", Some(3)),
            session(6, "deepest", Some(5)),
        ];
        let (mut app, _sent) = answering_app(&dir, sessions).await;
        let ids = |app: &App| app.nested().iter().map(|(s, _)| s.id).collect::<Vec<_>>();
        assert_eq!(ids(&app), [1, 3, 5, 6, 4, 2]);
        // Find a session keeps the tabs' order.
        assert_eq!(app.listed()[1].id, 2);

        let home = home_screen(&app, 100);
        let col = |name: &str, tab: &str| {
            let row = home.iter().find(|r| r.contains(name)).unwrap();
            let at = row.find(name).unwrap();
            assert!(row[..at].contains(tab), "{name} isn't tab {tab}: {row}");
            row[..at].chars().count()
        };
        let lead = col("lead", "1");
        assert_eq!(col("mine", "2"), lead);
        assert_eq!(col("first", "3"), lead + 2);
        assert_eq!(col("second", "4"), lead + 2);
        assert_eq!(col("deeper", "5"), lead + 4);
        assert_eq!(col("deepest", "6"), lead + 4, "steps in twice at most");

        let pick = |app: &mut App, id| {
            let rows = app.inbox_rows();
            app.selected = rows
                .iter()
                .position(|r| *r == InboxRow::Session(id))
                .unwrap();
        };
        // What it started comes along, and the cursor stays on it.
        pick(&mut app, 3);
        app.move_row(true).await;
        assert_eq!(ids(&app), [1, 4, 3, 5, 6, 2]);
        assert_eq!(app.selection().0, Some(3));
        // Not out of its group, either way.
        app.move_row(true).await;
        assert_eq!(ids(&app), [1, 4, 3, 5, 6, 2]);
        pick(&mut app, 1);
        app.move_row(true).await;
        assert_eq!(ids(&app), [2, 1, 4, 3, 5, 6]);

        // Its starter closed, it's on its own.
        app.sessions.retain(|s| s.id != 1);
        assert_eq!(app.nested().iter().filter(|(_, d)| *d == 0).count(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn inbox_sessions_list_every_session_in_tab_order() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-inbox-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        let session = |id, name: &str, state, cwd: &str| {
            let mut s = info(id);
            s.name = name.into();
            s.cwd = cwd.into();
            s.command = vec!["/usr/bin/fish".into()];
            s.status.state = state;
            s.status.summary = Some(format!("{name} says hi"));
            s
        };
        // Tab order puts the quiet shell before the working builder, and Sessions
        // keeps it: working or quiet is the mark, not the place.
        app.sessions = vec![
            session(3, "shell", AgentState::Idle, "/home/u/repos/web"),
            session(1, "builder", AgentState::Working, "/home/u/repos/api"),
            session(2, "asker", AgentState::NeedsInput, "/home/u/repos/api"),
        ];
        let mut q = queued(2);
        q.name = "asker".into();
        q.cwd = "/home/u/repos/api".into();
        q.status.state = AgentState::NeedsInput;
        q.status.summary = Some("asker says hi".into());
        app.queue = vec![q];

        let ids: Vec<_> = (0..app.rows())
            .map(|i| {
                app.selected = i;
                app.selection().0
            })
            .collect();
        assert_eq!(
            ids,
            [Some(2), None, None, Some(3), Some(1), Some(2)],
            "the ask, the composer, the orchestrator, then every session in tab order"
        );

        for (width, height) in [(80, 24), (100, 30), (140, 40)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    let [body, bar] =
                        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                            .areas(frame.area());
                    app.draw_home(frame, body, bar);
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            let rows: Vec<String> = (0..height)
                .map(|y| {
                    (0..width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect();
            let text = rows.join("\n");
            let find = |what: &str| rows.iter().position(|r| r.contains(what));
            let (needs, sessions) = (
                find("Needs you 1").expect("Needs you"),
                find("Sessions 3").expect("Sessions"),
            );
            assert!(needs < sessions, "{text}");
            assert!(
                find(" Running ").is_none() && find(" Quiet ").is_none(),
                "{text}"
            );
            // The list (left of any preview) names every session under Sessions,
            // the waiting one too.
            let list: String = rows
                .iter()
                .map(|r| r.chars().take(70).collect::<String>())
                .collect();
            let below: String = rows[sessions..]
                .iter()
                .map(|r| r.chars().take(70).collect::<String>())
                .collect();
            for name in ["asker says hi", "builder says hi", "shell says hi"] {
                assert_eq!(below.matches(name).count(), 1, "{name} at {width}: {text}");
            }
            assert!(
                (needs..sessions).any(|y| rows[y].contains(" 3 ● asker")),
                "{text}"
            );
            let (shell, builder) = (&rows[sessions + 1], &rows[sessions + 2]);
            assert!(
                shell.contains(" 1 ○ shell") && shell.contains("web"),
                "{text}"
            );
            let at = builder.find("builder").expect("builder");
            // The spinner's frame follows the clock: its tab number, then any.
            let before: Vec<char> = builder[..at].trim_end().chars().rev().take(3).collect();
            assert_eq!(before[1..], [' ', '2'], "{text}");
            assert!(
                !list.contains("fish") && !list.contains("~/repos"),
                "{text}"
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// #584: Home offers the orchestrator under New session while none runs; running,
    /// it's a session like the others, drawn once. It never counts as waiting on you.
    #[tokio::test]
    async fn home_offers_the_orchestrator_until_one_runs() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-orch-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        for sessions in [vec![], vec![info(1)]] {
            app.sessions = sessions;
            assert_eq!(app.inbox_rows()[1], InboxRow::Orchestrator);
            assert_eq!((app.need_you(), app.resting_row()), (0, 0));
            for width in [40, 80, 140] {
                let home = home_screen(&app, width);
                let row = home.iter().find(|l| l.contains("Start the orchestrator"));
                assert!(row.is_some_and(|l| l.contains('O')), "{home:#?}");
            }
        }
        app.selected = 1;
        let home = home_screen(&app, 140).join("\n");
        assert!(home.contains("oversees all your sessions"), "{home}");
        assert!(keysheet::said().starts_with("↩ start the orchestrator"));

        app.sessions[0].supervisor = true;
        assert!(!app.inbox_rows().contains(&InboxRow::Orchestrator));
        app.sessions[0].exited = Some(Some(0));
        assert!(app.inbox_rows().contains(&InboxRow::Orchestrator));
        assert_eq!(home_keys(b"O", &Keymap::default()), [HomeKey::Orchestrator]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// #794: the supervisor doesn't know the real build order or priority, so what
    /// it offers to start is no row in Needs you, home's or another host's. Its own
    /// page still has it.
    #[tokio::test]
    async fn offers_to_start_are_not_in_needs_you() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-ready-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        let offer = serde_json::json!({"t": "items", "items": [], "launches": [{"id": 5,
            "project": "/r/app", "item": 2, "number": 2, "title": "Fix login",
            "agent": "claude", "why": "next in the backlog", "made": 1}]});
        app.on_push(serde_json::from_value(offer).unwrap()).unwrap();
        assert_eq!(app.need_you(), 0);
        assert_eq!(
            app.inbox_rows(),
            [InboxRow::Compose, InboxRow::Orchestrator]
        );
        let home = home_screen(&app, 140);
        assert!(!home.iter().any(|l| l.contains("1 to start")), "{home:#?}");
        assert_eq!(app.waiting().len(), 1, "on the supervisor's page");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// #687: what waits on you is first on Home, New session and the orchestrator
    /// right under it; offers to start aren't on it (#794).
    #[tokio::test]
    async fn needs_you_is_first_without_offers() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-first-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        let order = |app: &App, width: u16, names: &[&str]| {
            let home = home_screen(app, width);
            let list: Vec<String> = (home.iter().skip(1))
                .map(|r| r.chars().take(usize::from(width) * 2 / 5).collect())
                .collect();
            let at: Vec<_> = names
                .iter()
                .map(|n| list.iter().position(|r| r.contains(n)))
                .collect();
            assert!(
                at.iter().all(Option::is_some) && at.is_sorted(),
                "{names:?} {at:?}: {home:#?}"
            );
        };
        order(&app, 140, &["all clear", "New session", "Start the orch"]);
        assert_eq!(app.row(), Some(InboxRow::Compose));

        // Offers alone, with nothing running: nothing needs you.
        let offer = serde_json::json!({"t": "items", "items": [], "launches": [{"id": 1,
            "project": "/r/api", "item": 9, "number": 9, "title": "Fix login",
            "agent": "claude", "why": "next", "made": 1}]});
        app.on_push(serde_json::from_value(offer).unwrap()).unwrap();
        assert_eq!(app.need_you(), 0);
        assert_eq!(app.row(), Some(InboxRow::Compose));
        for sessions in [vec![], vec![info(1)]] {
            app.sessions = sessions;
            order(
                &app,
                140,
                &["nothing needs you", "New session", "Start the"],
            );
        }

        app.queue = vec![queued(1)];
        app.restore(Anchor::Session(None));
        assert_eq!((app.need_you(), app.selected), (1, 0));
        order(
            &app,
            140,
            &["Needs you 1", "New session", "Start the", "Sessions 1"],
        );

        // The composer in the list, under what waits: `/` still goes to it.
        app.on_input(b"/".to_vec()).await;
        app.on_input(b"hi there".to_vec()).await;
        assert_eq!(app.row(), Some(InboxRow::Compose));
        order(&app, 80, &["Needs you 1", "› hi there", "Start the"]);
        // Rows coming in above, an ask or a filed item, leave the typing where it was.
        let filed = serde_json::json!({"t": "items", "launches": [], "items": [{"id": 1,
            "number": 1, "title": "Flaky test", "status": "proposed", "by": "claude",
            "project": "/r/api", "created": 1, "updated": 0}]});
        app.on_push(serde_json::from_value(filed).unwrap()).unwrap();
        assert_eq!(app.row(), Some(InboxRow::Compose));
        app.on_push(ServerMsg::Queue {
            items: vec![queued(1), queued(2)],
            moves: vec![],
            replies: Vec::new(),
        })
        .unwrap();
        app.on_input(b"!".to_vec()).await;
        assert_eq!(app.composer.text, "hi there!");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// One count of what waits on you: the queue, each proposal and each item
    /// agents filed (not one an agent filed and took, nor an open one). The header,
    /// the Inbox and the attached status line all say the same number.
    #[tokio::test]
    async fn one_count_is_shown_the_same_everywhere() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-count-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.sessions = vec![info(1), info(2)];
        app.queue = vec![queued(1)];
        app.on_push(ServerMsg::Proposals {
            items: vec![proposed("/r/a", 1, "one"), proposed("/r/b", 2, "two")],
        })
        .unwrap();
        let item = |id: u32, status: &str, project: &str, taken: &[u32]| -> Item {
            serde_json::from_value(serde_json::json!({
                "id": id, "number": id, "title": format!("item {id}"), "status": status,
                "by": "claude", "project": project, "created": id, "updated": 0,
                "filed_by": [0, 2], "taken": taken,
            }))
            .unwrap()
        };
        app.on_push(ServerMsg::Items {
            items: vec![
                item(1, "proposed", "/r/api", &[]),
                item(2, "proposed", "/r/web", &[]),
                // Its own work, under way: not for triage.
                item(3, "proposed", "/r/web", &[2]),
                item(4, "open", "/r/web", &[]),
            ],
            launches: vec![],
        })
        .unwrap();
        assert_eq!(app.need_you(), 5);
        assert_eq!(
            app.inbox_rows(),
            [
                InboxRow::Queue(0),
                InboxRow::Decide,
                InboxRow::Filed,
                InboxRow::Compose,
                InboxRow::Orchestrator,
                InboxRow::Session(1),
                InboxRow::Session(2)
            ]
        );

        let home = home_screen(&app, 100).join("\n");
        for want in [
            "Home 5",
            "Needs you 5",
            "2 decisions",
            "2 to accept",
            "api 1 · web 1",
        ] {
            assert!(home.contains(want), "lacks {want:?}: {home}");
        }
        assert!(!home.contains("backlog 2 waiting"), "no box of its own");

        let view = Attached::new(2, "two".into(), None);
        let bar = attached_bar(
            &view,
            "",
            None,
            BarMode::Session,
            app.need_you(),
            100,
            app.settings.theme,
            &app.settings.keys,
        );
        let line: String = bar.line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(line.contains("● 5 need you"), "{line}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Memory's six tabs fit 80 columns with counts on them (backlog #750), and a
    /// screen too narrow for that keeps the names.
    #[tokio::test]
    async fn memorys_tabs_fit_eighty_columns() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-tabs-{}", std::process::id()));
        let (mut app, _sent) = answering_app(&dir, vec![]).await;
        app.on_input(b"gm".to_vec()).await;
        assert_eq!(app.section(), Section::Memory);
        let decided = |id| {
            let mut d = proposed("/r/x", id, "kept");
            d.status = valkyrie_proto::DecisionStatus::Active;
            d
        };
        let page = app.memory.as_mut().unwrap();
        page.loaded(Ok((0..147).map(decided).collect()));
        page.cards_loaded(Ok(Vec::new()));
        page.lessons_loaded(Ok(Vec::new()));
        assert!(app.tabs_line(80).0.to_string().contains("Decisions 147"));
        for width in [200, 80, 70, 56] {
            let (line, places) = app.tabs_line(width);
            assert!(line.width() <= width as usize, "{width}: {line}");
            assert_eq!(places.len(), 6);
            let said = line.to_string();
            for name in ["Decisions", "Check-up", "Skills", "Docs", "Wiki", "Lessons"] {
                assert!(said.contains(name), "{width}: {said}");
            }
        }
    }

    /// The strip names the six sections, the one on screen marked, and `g` then
    /// a letter goes to one from home or any section's list; `g g` is still the
    /// page's own top, and a page taking text keeps `g` as a letter.
    #[tokio::test]
    async fn g_goes_to_a_section_and_the_strip_says_which() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-sect-{}", std::process::id()));
        let (mut app, _sent) = answering_app(&dir, vec![info(1)]).await;
        app.queue = vec![queued(1)];
        app.sessions = vec![info(1)];
        let strip = |app: &App, width: u16| home_screen(app, width)[0].clone();

        assert_eq!(app.section(), Section::Inbox);
        let wide = strip(&app, 120);
        assert!(wide.contains("ᛒ") && wide.contains("Home 1"), "{wide}");
        assert!(
            wide.contains(
                "VALKYRIE   Home 1    Flow    Backlog    Chat    Jobs    Memory    History"
            ),
            "{wide}"
        );
        assert!(
            // The host may not fit (a CI runner's name is long); the rest does.
            wide.contains(" running · "),
            "{wide}"
        );
        // Narrow, the others are a letter; the one on screen keeps its name.
        let narrow = strip(&app, 80);
        assert!(
            narrow.contains("Home 1   F   B   C   J   M   H"),
            "{narrow}"
        );
        assert!(
            !narrow.contains("VALKYRIE"),
            "no room for the name: {narrow}"
        );

        // `g b` from home: the backlog, which the strip now names in full.
        app.on_input(b"gb".to_vec()).await;
        assert_eq!(app.section(), Section::Backlog);
        // Home stays spelled out, so the lone H is History (#581).
        let away = strip(&app, 80);
        assert!(
            away.contains("Home 1   F   Backlog   C   J   M   H"),
            "{away}"
        );
        // `g g` is the list's top, not a section, with an item's facts loaded.
        app.backlog.as_mut().unwrap().cursor = 3;
        app.backlog.as_mut().unwrap().facts = Some((1, 0, None));
        app.on_input(b"gg".to_vec()).await;
        assert_eq!(
            (app.section(), app.backlog.as_ref().unwrap().cursor),
            (Section::Backlog, 0)
        );
        // `g j`: Jobs (backlog #477), a section of its own; `g b` goes back.
        app.on_input(b"gj".to_vec()).await;
        assert_eq!(app.section(), Section::Jobs);
        assert!(app.backlog.is_none());
        app.on_input(b"gb".to_vec()).await;
        assert_eq!(app.section(), Section::Backlog);
        // `g w`: Flow (backlog #538), a section with no tabs, so `]` is nothing there.
        app.on_input(b"gw".to_vec()).await;
        assert_eq!((app.section(), app.tab_on()), (Section::Flow, None));
        assert_eq!(app.backlog.as_ref().unwrap().filter, backlog::Filter::Flow);
        app.on_input(b"]".to_vec()).await;
        assert_eq!(app.section(), Section::Flow);
        // The Backlog's tabs, each on its row, and round (backlog #750).
        app.on_input(b"gb".to_vec()).await;
        for tab in [PageTab::Features, PageTab::PullRequests, PageTab::Board] {
            app.on_input(b"]".to_vec()).await;
            assert_eq!((app.section(), app.tab_on()), (Section::Backlog, Some(tab)));
        }
        let row = |app: &App, width| home_screen(app, width)[1].trim_end().to_string();
        assert_eq!(
            row(&app, 80),
            "   Board    Features    Pull requests    [ ]"
        );
        app.on_input(b"[[".to_vec()).await;
        assert_eq!(app.tab_on(), Some(PageTab::Features));
        // The section's own key goes to its first tab.
        app.on_input(b"gb".to_vec()).await;
        assert_eq!(app.tab_on(), Some(PageTab::Board));
        // Home's: its sessions, and Watch.
        app.on_input(b"gi]".to_vec()).await;
        assert_eq!(
            (app.section(), app.tab_on()),
            (Section::Inbox, Some(PageTab::Watch))
        );
        assert_eq!(row(&app, 80), "   Sessions    Watch    [ ]");
        app.on_input(b"gi".to_vec()).await;
        assert_eq!(app.tab_on(), Some(PageTab::Sessions));
        assert!(app.watch.is_none());
        // A click on a tab opens it.
        let click = |app: &App, tab| {
            home_screen(app, 80);
            let rows = app.home_rows.borrow();
            let (at, _) = rows.iter().find(|(_, h)| *h == Hit::Tab(tab)).unwrap();
            press(0, at.x + 1, at.y)
        };
        let watch = click(&app, PageTab::Watch);
        app.on_input(watch).await;
        assert!(app.watch.is_some());
        app.on_input(b"gb".to_vec()).await;
        assert_eq!(app.section(), Section::Backlog, "from Watch too");
        assert!(app.watch.is_none());
        assert_eq!(app.backlog.as_ref().unwrap().filter, backlog::Filter::All);
        // Across reads: `g`, then `i`, goes home.
        app.on_input(b"g".to_vec()).await;
        assert!(app.g_pending);
        app.on_input(b"i".to_vec()).await;
        assert_eq!((app.section(), app.g_pending), (Section::Inbox, false));

        // A `g` left pending is dropped by a click, not kept for a later key.
        app.on_input(b"g".to_vec()).await;
        app.on_home_mouse(Mouse {
            kind: MouseKind::Press,
            code: 0,
            x: 5,
            y: 20,
            release: false,
        })
        .await;
        assert!(!app.g_pending && app.status.is_empty());

        // Typing in the backlog, `g` is a letter.
        app.on_input(b"gb".to_vec()).await;
        app.on_input(b"n".to_vec()).await;
        assert!(
            app.backlog.as_ref().unwrap().typing.is_some(),
            "n adds an item"
        );
        app.on_input(b"gi".to_vec()).await;
        assert_eq!(app.section(), Section::Backlog, "typed, not a section");

        // History and Memory are their pages' sections.
        app.backlog = None;
        app.digest = Some(digest::Page::default());
        assert_eq!(app.section(), Section::History);
        app.on_input(b"gi".to_vec()).await;
        assert!(app.digest.is_none());
        app.docs = Some(docs::Page::default());
        assert_eq!(app.section(), Section::Memory);
        assert_eq!(
            row(&app, 80),
            "   Decisions    Check-up    Skills    Docs    Wiki    Lessons    [ ]"
        );
        // Its tabs are on their own row, so counts on them move no section (#686).
        let named = strip(&app, 100);
        for name in Section::ALL.map(Section::name) {
            assert!(named.contains(name), "{name}: {named}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Backlog #686: a name is cut only for what its row says, and never for blanks.
    #[test]
    fn a_home_rows_name_takes_what_its_line_leaves() {
        let t = &theme::DRACULA;
        let row = |name: &str, repo: &str, text: &str, width: usize| {
            let text = match text {
                "" => vec![],
                text => vec![text.to_string().into()],
            };
            let state = (AgentState::Working, 0);
            let cwd = Path::new("/r").join(repo);
            let line = inbox_row(
                (Stand::of(state.0), state.1),
                (Some(0), name, false),
                &cwd,
                text,
                "2m".into(),
                width,
                t,
            );
            assert_eq!(line.width(), width, "{line}");
            line.to_string()
        };
        let name = "#669 Lots of new features have been introduced";
        // Home's list at 100, 140 and 80 columns.
        for width in [47, 60, 78] {
            // Nothing to say: the whole room, and the repo where it fits.
            assert!(row(name, "app", "", width).contains(&name[..34]), "{width}");
            let short = row("second reviewer", "valkyrie", "", width);
            assert!(
                short.contains("second reviewer") && short.ends_with("valkyrie   2m "),
                "{short}"
            );
            // Both long: the line keeps its start, the name has the rest.
            let long = row(
                name,
                "app",
                "Permission: Bash cargo test -p valkyrie-web",
                width,
            );
            assert!(long.contains("Permission: Bas"), "{long}");
            assert!(long.contains(&name[..17]), "{long}");
            assert!(!long.contains("app"), "no room for the repo: {long}");
        }
        assert!(row("deploy", "app", "done", 78).contains("app · done"));
        // Wide characters are two cells each, and too narrow is still a row.
        row(
            "修复登录页面的问题修复登录页面的问题",
            "app",
            "完成了所有的测试",
            47,
        );
        for width in 12..30 {
            row(name, "app", "Permission", width);
        }
    }

    #[test]
    fn a_list_has_a_usual_name_when_most_share_it() {
        let of = |names: &[&str]| usual(names.iter().map(|n| n.to_string()));
        assert_eq!(of(&["a", "b", "a"]).as_deref(), Some("a"));
        assert_eq!(of(&["a", "b"]), None);
        assert_eq!(of(&[]), None);
    }

    /// Attaching from a section's page sets it aside; coming home puts it back
    /// as it was, so home is the section and row you left.
    #[tokio::test]
    async fn home_is_the_section_and_row_you_attached_from() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-park-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        let mut page = backlog::Page::default();
        page.cursor = 2;
        app.backlog = Some(page);
        app.park();
        assert!(app.backlog.is_none(), "the session has the screen");
        app.unpark();
        assert_eq!(app.backlog.as_ref().map(|p| p.cursor), Some(2));
        assert!(app.parked.is_none());

        // Nothing open: parking keeps what's parked.
        app.park();
        app.backlog = None;
        app.park();
        assert!(app.parked.is_some());
        app.unpark();
        app.backlog = None;
        // A resume in flight is over once its session is up: no frozen page.
        let mut history = digest::Page::default();
        history.resuming = true;
        app.digest = Some(history);
        app.park();
        app.unpark();
        assert!(app.digest.as_ref().is_some_and(|p| !p.resuming));
        app.digest = None;

        // A section opened meanwhile isn't replaced.
        app.backlog = Some(backlog::Page::default());
        app.park();
        app.digest = Some(digest::Page::default());
        app.unpark();
        assert!(app.backlog.is_none() && app.digest.is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Layout by width (spec): the list alone under 100 columns; a list of 56,
    /// 62 or 72 columns beside a detail of at most 110 above that. Narrow,
    /// Enter shows a session's detail as its own screen, Esc goes back.
    #[tokio::test]
    async fn the_layout_follows_the_width() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        for (width, list, detail) in [
            (80, 80, None),
            (120, 56, Some(63)),
            (160, 62, Some(97)),
            (240, 72, Some(110)),
        ] {
            let mut terminal = Terminal::new(TestBackend::new(width, 10)).unwrap();
            let mut got = None;
            terminal
                .draw(|f| got = Some(list_and_detail(f, f.area(), &theme::DRACULA)))
                .unwrap();
            let (l, d) = got.unwrap();
            assert_eq!((l.width, d.map(|d| d.width)), (list, detail), "{width}");
        }

        let dir = std::env::temp_dir().join(format!("valkyrie-tui-narrow-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.sessions = vec![info(1)];
        let rows = home_screen(&app, 80);
        assert_eq!(
            rows[2].matches('╭').count(),
            1,
            "no detail at 80: {rows:#?}"
        );
        app.selected = 2;
        app.on_input(b"\r".to_vec()).await;
        assert!(app.narrow_detail(), "Enter shows the detail, not attaches");
        home_screen(&app, 80);
        assert!(keysheet::said().starts_with("↩ attach · esc back"));
        app.on_input(b"\x1b".to_vec()).await;
        assert!(!app.narrow_detail());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Sections are full screens (spec: rule 8): a section's page draws no box
    /// and runs edge to edge under the strip, its keys on the screen's last row,
    /// where the footer is.
    #[test]
    fn section_pages_fill_the_screen_with_their_keys_at_the_foot() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let t = &theme::DRACULA;
        type Draw<'a> = Box<dyn Fn(&mut ratatui::Frame) + 'a>;
        let items: Vec<Item> = (1..=3)
            .map(|id| {
                serde_json::from_value(serde_json::json!({
                    "id": id, "number": id, "title": format!("Item number {id}"), "status": "open",
                    "by": "human", "project": "/r/app", "created": 0, "updated": 0,
                }))
                .unwrap()
            })
            .collect();
        let rows = backlog::rows_of(&items, &items, &[], 0, |_| false);
        let mut ready = backlog::Page::default();
        ready.filter = backlog::Filter::Ready;
        let screens: Vec<(&str, Draw)> = vec![
            (
                "backlog",
                Box::new(|f| backlog::Page::default().draw(f, &[], &[], &[], 0, 0, t)),
            ),
            (
                "backlog, ready",
                Box::new(|f| ready.draw(f, &rows, &items, &[], 0, 0, t)),
            ),
            ("docs", Box::new(|f| docs::Page::default().draw(f, t))),
            (
                "wiki",
                Box::new(|f| wiki::Page::new("/r/app".into()).draw(f, t)),
            ),
            (
                "supervisor",
                Box::new(|f| supervisor::Page::default().draw(f, &[], 0, t)),
            ),
            (
                "history",
                Box::new(|f| digest::Page::default().draw(f, |_| false, t)),
            ),
            (
                "memory",
                Box::new(|f| memory::Page::new(memory::Tab::Decisions).draw(f, &[], t)),
            ),
            (
                "pull requests",
                Box::new(|f| prs::Page::default().draw(f, &Default::default(), 0, t)),
            ),
        ];
        // The spec's three sizes (T5b, backlog #273).
        for (name, draw) in &screens {
            for (w, h) in [(80u16, 24u16), (100, 30), (140, 40)] {
                let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
                terminal.draw(|f| draw(f)).unwrap();
                let buffer = terminal.backend().buffer();
                let rows: Vec<String> = (0..h)
                    .map(|y| (0..w).map(|x| buffer[(x, y)].symbol()).collect())
                    .collect();
                let text = rows.join("\n");
                // A single rule between list and detail is no box (spec:
                // Layout by width); corners are.
                assert!(
                    !text
                        .chars()
                        .any(|c| "╭╮╰╯".contains(c) && !rows[0].contains(c)),
                    "{name} draws a box:\n{text}"
                );
                assert!(
                    rows[h as usize - 1].trim() == "? keys",
                    "{name}'s pointer at the foot, {w}x{h}:\n{text}"
                );
                if *name == "backlog, ready" {
                    assert!(
                        rows[1].contains("Backlog All · Ready · Running · Review  t    3 open"),
                        "{text}"
                    );
                }
            }
        }
    }

    /// Color is state, in every theme (spec: Marks and color): home frames its
    /// panes quietly but draws no dialog's box and dims nothing, no filled chip
    /// below the strip, and stuck-ish states share the stuck color.
    #[tokio::test]
    async fn home_frames_its_panes_but_never_a_dialog_in_any_theme() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-skin-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        let mut ask = info(1);
        ask.status.state = AgentState::NeedsInput;
        let mut working = info(2);
        working.status.state = AgentState::Working;
        app.sessions = vec![ask, working, info(3)];
        let mut q = queued(1);
        q.status.state = AgentState::NeedsInput;
        app.queue = vec![q];
        app.on_push(ServerMsg::Proposals {
            items: vec![proposed("/r/a", 1, "one")],
        })
        .unwrap();
        for theme in theme::THEMES {
            app.settings.theme = theme;
            assert_eq!(
                theme.state(AgentState::Stale),
                theme.blocked,
                "{}",
                theme.name
            );
            assert_eq!(theme.state(AgentState::Interrupted), theme.blocked);
            assert_eq!(theme.state(AgentState::Idle), theme.muted);
            for width in [100, 140] {
                let mut terminal = Terminal::new(TestBackend::new(width, 20)).unwrap();
                terminal
                    .draw(|frame| {
                        let [body, bar] =
                            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                                .areas(frame.area());
                        app.draw_home(frame, body, bar);
                    })
                    .unwrap();
                let buffer = terminal.backend().buffer();
                // Under the section's tabs, whose open one is a chip.
                for y in 2..20 {
                    for x in 0..width {
                        let cell = &buffer[(x, y)];
                        assert!(
                            !"┌┐└┘".contains(cell.symbol()),
                            "{} {width}: a dialog's box at {x},{y}",
                            theme.name
                        );
                        assert_ne!(
                            cell.bg, theme.accent,
                            "{} {width}: a chip at {x},{y}",
                            theme.name
                        );
                    }
                }
                // From 100 the detail sits beside the list, each in a quiet
                // frame on the border color (decision #86), nothing dimmed.
                let corners: Vec<u16> = (0..width)
                    .filter(|&x| buffer[(x, 2)].symbol() == "╭")
                    .collect();
                assert_eq!(corners.len(), 2, "{} {width}", theme.name);
                for x in corners {
                    assert_eq!(buffer[(x, 2)].fg, theme.border, "{}", theme.name);
                }
                assert!(
                    (0..width).all(|x| !buffer[(x, 4)].modifier.contains(Modifier::DIM)),
                    "{} {width}: frames aren't a dialog",
                    theme.name
                );
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Backlog #286: the strip is a bar with the rune and the open section as
    /// chips, the Inbox frame says how many need you, and each group's head is
    /// a hairline after its name: Needs you in its state's mark and color,
    /// Sessions muted with no mark, as its rows are of every state.
    #[tokio::test]
    async fn home_marks_its_groups_and_brands_its_strip() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-brand-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.settings = Settings::default();
        let t = app.settings.theme;
        let mut working = info(2);
        working.status.state = AgentState::Working;
        app.sessions = vec![info(1), working, info(3)];
        let mut q = queued(1);
        q.status.state = AgentState::NeedsInput;
        app.queue = vec![q];
        let mut terminal = Terminal::new(TestBackend::new(140, 24)).unwrap();
        terminal
            .draw(|frame| {
                let [body, bar] = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                    .areas(frame.area());
                app.draw_home(frame, body, bar);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let row = |y: u16| -> String { (0..140).map(|x| buffer[(x, y)].symbol()).collect() };
        let at = |y: u16, s: &str| -> u16 {
            let r = row(y);
            r[..r.find(s).unwrap_or_else(|| panic!("{s:?} in {r:?}"))]
                .chars()
                .count() as u16
        };

        // The strip: a bar, the rune an accent chip, the open section a chip.
        assert!(row(0).starts_with(" ᛒ  VALKYRIE"), "{}", row(0));
        assert_eq!(buffer[(1, 0)].bg, t.accent, "the rune's chip");
        assert_eq!(
            buffer[(at(0, "Home"), 0)].bg,
            t.selection,
            "the open section"
        );
        assert_eq!(
            buffer[(at(0, "Backlog"), 0)].bg,
            t.panel,
            "the rest on the bar"
        );

        // The Inbox frame says how many need you.
        assert!(row(2).starts_with("╭─ Home · 1 needs you"), "{}", row(2));
        // Its tabs, the open one filled (backlog #750).
        assert_eq!(buffer[(at(1, "Sessions"), 1)].bg, t.accent);
        assert_ne!(buffer[(at(1, "Watch"), 1)].bg, t.accent);

        // Each group's head: its mark and name in its state's color, a hairline.
        let rows: Vec<String> = (0..24).map(row).collect();
        let head = |name: &str| rows.iter().position(|r| r.contains(name)).unwrap() as u16;
        let y = head("Needs you");
        assert!(row(y).contains("● Needs you"), "{}", row(y));
        assert_eq!(buffer[(at(y, "Needs you"), y)].fg, t.needs);
        let y = head("Sessions 3");
        assert_eq!(buffer[(at(y, "Sessions"), y)].fg, t.muted);
        assert!(!row(y).contains('○') && !row(y).contains('◐'), "{}", row(y));
        for y in [head("Needs you"), y] {
            assert!(row(y).contains("──────"), "a hairline: {}", row(y));
        }
        assert!(
            !rows
                .iter()
                .any(|r| r.contains(" Running ") || r.contains(" Quiet "))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Proposals are one Needs-you row, with their keys in the bar and the oldest
    /// one's body in the preview.
    #[tokio::test]
    async fn home_screen_batches_proposals_into_one_row() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-review-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.sessions = vec![info(1)];
        let mut d = proposed("/home/u/repos/api", 7, "Use sqlx, not diesel");
        d.kind = valkyrie_proto::DecisionKind::Constraint;
        d.body = "Async all the way down.\nDiesel blocks.".into();
        app.on_push(ServerMsg::Proposals {
            items: (0..9)
                .map(|i| proposed("/r/x", 10 + i, "more"))
                .chain([d])
                .collect(),
        })
        .unwrap();
        let render = |app: &App| {
            let mut terminal = Terminal::new(TestBackend::new(160, 24)).unwrap();
            terminal
                .draw(|frame| {
                    let [body, bar] =
                        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                            .areas(frame.area());
                    app.draw_home(frame, body, bar);
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            buffer
                .content()
                .iter()
                .map(|c| c.symbol())
                .chain([keysheet::said().as_str()])
                .collect::<String>()
        };

        // One row for them all, counted; the detail reads the oldest, which a/d
        // answer.
        app.selected = 0;
        let text = render(&app);
        for want in ["Home 10", "10 decisions", "#10", "claude · /r/x", "accept"] {
            assert!(text.contains(want), "lacks {want:?}");
        }
        assert!(!text.contains("decisions to review"), "no box of its own");
        assert!(!text.contains("sqlx"));

        // On a session, its own keys again.
        app.selected = 3;
        let text = render(&app);
        assert!(text.contains("open") && !text.contains("accept"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A session's detail lists what's left of its work (backlog #346): the item
    /// it's on, the parent it's a piece of, the required and related items each
    /// with its state, and a tally.
    #[tokio::test]
    async fn a_sessions_detail_lists_whats_left_of_its_work() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-work-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        app.sessions = vec![info(1), info(2)];
        app.sessions[1].status.state = AgentState::Working;
        let item = |id: u32, title: &str, status: &str| -> Item {
            serde_json::from_value(serde_json::json!({
                "id": id, "number": id + 300, "title": title, "status": status,
                "created": 0, "updated": 0,
            }))
            .unwrap()
        };
        let mut on = item(46, "Show a session's work", "open");
        on.sessions = vec![1];
        on.parent = Some(40);
        let mut web = item(24, "Add UI to web", "open");
        web.parent = Some(46);
        // Another session is working it.
        web.sessions = vec![2];
        let mut api = item(25, "Add the api call", "shipped");
        api.parent = Some(46);
        let mut bug = item(65, "Daemon answers an empty request badly", "proposed");
        bug.filed_by = Some((0, 1));
        let mut sibling = item(41, "Another piece", "shipped");
        sibling.parent = Some(40);
        app.items = vec![
            item(40, "Chains of work", "open"),
            sibling,
            on,
            web,
            api,
            bug,
        ];
        // Rows for the backlog come first: find the session's.
        let pick = |app: &mut App, id| {
            app.cursor_moved = true;
            let row = (0..30).find(|&n| {
                app.selected = n;
                app.selection().0 == Some(id)
            });
            app.selected = row.expect("the session's row");
        };
        pick(&mut app, 1);
        let screen = home_screen(&app, 140).join("\n");
        for want in [
            "#346 Show a session's work · ",
            "part of #340 Chains of work · 1 of 2 done",
            "· #324  required Add UI to web  running",
            "· #365  related  Daemon answers an empty request badly  to accept",
            "✓ #325  required Add the api call  shipped",
            // Its parent's other pieces are its chain too (#362).
            "✓ #341  required Another piece  shipped",
            // What it filed is listed, but doesn't hold its chain open.
            "1 left",
        ] {
            assert!(screen.contains(want), "lacks {want:?}:\n{screen}");
        }
        // Open ones first, the shipped one after.
        let at = |s: &str| screen.find(s).unwrap();
        assert!(at("#365") < at("#325"), "{screen}");

        // All done: the tally says so.
        for i in &mut app.items {
            if i.id != 40 {
                i.status = valkyrie_proto::ItemStatus::Shipped;
            }
        }
        let screen = home_screen(&app, 140).join("\n");
        assert!(screen.contains("all clear"), "{screen}");
        // A session with no item and nothing filed shows no work at all.
        pick(&mut app, 2);
        app.items.iter_mut().for_each(|i| i.sessions.clear());
        let screen = home_screen(&app, 140).join("\n");
        assert!(
            !screen.contains("#346") && !screen.contains("part of"),
            "{screen}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn cursor_follows_its_session_when_the_queue_changes() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-{}", std::process::id()));
        // A client is needed to build an App; this one is never used.
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        // Not whatever this machine's settings.toml says.
        app.settings = Settings::default();
        app.sessions = vec![info(1), info(2), info(3)];
        // Before the cursor is put anywhere, pushes leave it on the first row
        // that waits on you, else on the composer (backlog #276).
        app.selected = 3;
        app.on_push(ServerMsg::Queue {
            items: vec![queued(1)],
            moves: vec![],
            replies: Vec::new(),
        })
        .unwrap();
        assert_eq!(app.selected, 0, "the TUI opens on what waits");
        app.on_push(ServerMsg::Queue {
            items: vec![],
            moves: vec![],
            replies: Vec::new(),
        })
        .unwrap();
        assert_eq!(
            app.row(),
            Some(InboxRow::Compose),
            "inbox zero: the composer"
        );
        // Once it's been put somewhere, it follows its session.
        app.cursor_moved = true;
        app.selected = 4; // session 3
        app.on_push(ServerMsg::Queue {
            items: vec![queued(1)],
            moves: vec![],
            replies: Vec::new(),
        })
        .unwrap();
        // Session 1's ask came in above; Sessions still lists all three, so the
        // cursor moves down one with its row (backlog #387).
        assert_eq!((app.selected, app.selection().0), (5, Some(3)));
        app.selected = 0; // queue row for session 1
        app.on_push(ServerMsg::Queue {
            items: vec![queued(2), queued(1)],
            moves: vec![],
            replies: Vec::new(),
        })
        .unwrap();
        assert_eq!(app.selection(), (Some(1), app.queue.get(1)));
        // On a row under Sessions, the cursor stays on it when that session
        // starts asking: the row doesn't leave Sessions.
        app.selected = 6; // session 3, under the queue's two rows and S1, S2
        assert_eq!(app.selection(), (Some(3), None));
        app.on_push(ServerMsg::Queue {
            items: vec![queued(3), queued(2), queued(1)],
            moves: vec![],
            replies: Vec::new(),
        })
        .unwrap();
        assert_eq!((app.selected, app.selection()), (7, (Some(3), None)));
        // On its ask, the cursor follows the session down to its row under
        // Sessions once it's answered.
        app.selected = 0;
        assert_eq!(app.selection().0, Some(3));
        app.on_push(ServerMsg::Queue {
            items: vec![queued(2), queued(1)],
            moves: vec![],
            replies: Vec::new(),
        })
        .unwrap();
        assert_eq!((app.selected, app.selection()), (6, (Some(3), None)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The home screen with a realistic mix of sessions, in each theme. With
    /// `VALK_SNAPSHOT_DIR` set, also writes each render's cells (symbol, fg, bg,
    /// bold) as JSON there, for eyeballing a theme as an image.
    #[tokio::test]
    async fn home_screen_renders_queue_sessions_and_preview() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        // Not whatever this machine's settings.toml says.
        app.settings = Settings::default();
        let now = now_ms();
        let home = std::env::var("HOME").unwrap_or_default();
        let session = |id, name: &str, state, summary: Option<&str>, ago: u64, cwd: &str| {
            let mut s = info(id);
            s.name = name.into();
            s.command = vec![name.into()];
            s.cwd = format!("{home}/repos/{cwd}").into();
            s.status = AgentStatus {
                agent: "claude".into(),
                state,
                summary: summary.map(Into::into),
                since_ms: now - ago * 1000,
                hooked: true,
                ..AgentStatus::default()
            };
            s
        };
        app.sessions = vec![
            session(
                1,
                "api-auth",
                AgentState::NeedsInput,
                Some("Permission: Bash cargo test -p auth"),
                42,
                "api",
            ),
            session(2, "web-ui", AgentState::Working, None, 380, "web"),
            session(
                3,
                "migrations",
                AgentState::ReviewReady,
                Some("Done: backfill script added · uncommitted: 3 files +120 -8"),
                900,
                "api",
            ),
            session(
                4,
                "infra",
                AgentState::Blocked,
                Some("exited with code 101"),
                3600,
                "infra",
            ),
            session(5, "docs", AgentState::Idle, None, 7200, "docs"),
        ];
        app.sessions[1].clients = 1;
        app.queue = [0, 3, 2]
            .iter()
            .map(|&i| {
                let s = &app.sessions[i];
                QueueItem {
                    holds: 0,
                    session: s.id,
                    name: s.name.clone(),
                    auto_name: false,
                    cwd: s.cwd.clone(),
                    status: s.status.clone(),
                    flag: None,
                    report: None,
                    wrap: None,
                    work: None,
                }
            })
            .collect();
        // The longest waiting first: infra, migrations, then api-auth.
        app.selected = 2;
        app.preview = Some((
            1,
            "● Running the auth tests\n  ⎿  $ cargo test -p auth\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. No".into(),
        ));
        for theme in theme::THEMES {
            app.settings.theme = theme;
            let mut terminal = Terminal::new(TestBackend::new(160, 22)).unwrap();
            terminal
                .draw(|frame| {
                    let [body, bar] =
                        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                            .areas(frame.area());
                    app.draw_home(frame, body, bar);
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            let text: String = buffer.content().iter().map(|c| c.symbol()).collect();
            for want in [
                "Backlog",
                "Home ",
                "cargo test -p auth",
                "backfill",
                "web-ui",
                "Do you want to proceed?",
                "? keys",
            ] {
                // The logos of themes with rain glitch a letter now and then.
                if theme.rain.is_some() && want == "ᛒ" {
                    continue;
                }
                assert!(text.contains(want), "{} theme lacks {want:?}", theme.name);
            }
            // The screen is a recessed inset with its own label, not a rule.
            let row_of = |want: &str| {
                (0..buffer.area.height).find_map(|y| {
                    let row: String = (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect();
                    row.find(want).map(|i| (row[..i].chars().count() as u16, y))
                })
            };
            assert!(!text.contains("── screen"), "{}", theme.name);
            let (x, y) = row_of("screen · live · last 6 lines").expect(theme.name);
            assert!(
                row_of("↩ attach").is_some_and(|(_, ay)| ay == y),
                "{}",
                theme.name
            );
            let (px, py) = row_of("Do you want to proceed?").unwrap();
            assert!(py > y, "{}", theme.name);
            let well = theme.recessed(theme.bg);
            assert_ne!(well, theme.bg, "{}", theme.name);
            for (cx, cy) in [(x, y), (px, py), (x - 1, py)] {
                assert_eq!(buffer[(cx, cy)].bg, well, "{} at {cx},{cy}", theme.name);
            }
            snapshot(buffer, theme.name);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A flagged session's row says what the supervisor offers, and with it
    /// selected the footer names the keys that take it.
    #[tokio::test]
    async fn a_flagged_row_offers_its_step_on_a_key() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use valkyrie_proto::{Flag, Step, StepAction};
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-flag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        let mut s = info(4);
        s.name = "item-98".into();
        s.status = AgentStatus {
            agent: "claude".into(),
            state: AgentState::Blocked,
            summary: Some("CI red on PR #98: windows".into()),
            seq: 3,
            ..AgentStatus::default()
        };
        let mut row = queued(4);
        row.name = s.name.clone();
        row.status = s.status.clone();
        row.flag = Some(Flag {
            reason: "CI red on PR #98: windows".into(),
            pr: "https://github.com/o/r/pull/98".into(),
            seq: 3,
            step: Some(Step {
                action: StepAction::Rerun,
                why: "ci / windows matches #17".into(),
                alt: Some(StepAction::CiFix),
                held: None,
            }),
            working: false,
            conflict: None,
        });
        app.sessions = vec![s];
        app.queue = vec![row];
        app.selected = 0;
        let (session, seq, step) = app.offered().unwrap();
        assert_eq!((session, seq, step.action), (4, 3, StepAction::Rerun));
        let mut terminal = Terminal::new(TestBackend::new(160, 14)).unwrap();
        terminal
            .draw(|frame| {
                let [body, bar] = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                    .areas(frame.area());
                app.draw_home(frame, body, bar);
            })
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        let text = format!("{text} {}", keysheet::said());
        // The row's own "→ rerun" may be cut at the list's width; the keys say it.
        for want in [
            "a rerun failed jobs · ",
            "o ask its agent to fix CI · ",
            "d leave it · ",
            "ci / windows matches #17",
        ] {
            assert!(text.contains(want), "lacks {want:?}");
        }
        // Held for the quota (backlog #306), it's there to take and isn't counted.
        assert_eq!(app.need_you(), 1);
        let step = app.queue[0].flag.as_mut().unwrap().step.as_mut();
        step.unwrap().held = Some(valkyrie_proto::QuotaHeld {
            why: "the week's quota is at 100%".into(),
            resets_at: None,
        });
        assert_eq!(app.need_you(), 0);
        assert!(app.offered().is_some());
        let home = home_screen(&app, 200).join("\n");
        assert!(home.contains("held: the week's quota is at 100%"), "{home}");
        // Without a step yet, nothing to take.
        app.queue[0].flag.as_mut().unwrap().step = None;
        assert!(app.offered().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The README's demo: an agent stops on a permission prompt, rises to the top of
    /// the queue, is answered and leaves it, and another finishes. With
    /// `VALK_SNAPSHOT_DIR` set, each step is written as `demo-<n>.json` for
    /// docs/demo/frames.py.
    #[tokio::test]
    async fn demo_walks_a_prompt_through_the_queue() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-demo-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        let now = now_ms();
        let home = std::env::var("HOME").unwrap_or_default();
        let session = |id, name: &str, cwd: &str| {
            let mut s = info(id);
            s.name = name.into();
            s.command = vec!["claude".into()];
            s.cwd = format!("{home}/repos/{cwd}").into();
            s.status = AgentStatus {
                agent: "claude".into(),
                state: AgentState::Working,
                since_ms: now - 300_000,
                hooked: true,
                ..AgentStatus::default()
            };
            s
        };
        app.sessions = vec![
            session(1, "fix-login", "shop"),
            session(2, "checkout-ui", "shop"),
            session(3, "docs-pass", "shop"),
            session(4, "db-migrate", "api"),
        ];
        let set = |app: &mut App, id: SessionId, state, summary: Option<&str>, ago: u64| {
            let s = app.sessions.iter_mut().find(|s| s.id == id).unwrap();
            s.status.state = state;
            s.status.summary = summary.map(Into::into);
            s.status.since_ms = now - ago * 1000;
        };
        let queue = |app: &mut App, ids: &[SessionId]| {
            app.queue = ids
                .iter()
                .map(|&id| {
                    let s = app.sessions.iter().find(|s| s.id == id).unwrap();
                    QueueItem {
                        holds: 0,
                        session: s.id,
                        name: s.name.clone(),
                        auto_name: false,
                        cwd: s.cwd.clone(),
                        status: s.status.clone(),
                        flag: None,
                        report: None,
                        wrap: None,
                        work: None,
                    }
                })
                .collect();
        };
        let render = |app: &App, name: &str| {
            let mut terminal = Terminal::new(TestBackend::new(160, 22)).unwrap();
            terminal
                .draw(|frame| {
                    let [body, bar] =
                        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                            .areas(frame.area());
                    app.draw_home(frame, body, bar);
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            snapshot(buffer, name);
            buffer
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
        };
        let working =
            "● Adding a test for the login redirect\n  ⎿  Wrote tests/login.test.js (+18)";
        let docs = "● Fixed 4 typos in README.md\n\n  Nothing else to change.";

        // 1. Everyone working; one finished earlier waits in the queue.
        set(
            &mut app,
            3,
            AgentState::ReviewReady,
            Some("Done: fixed 4 typos in README.md"),
            240,
        );
        queue(&mut app, &[3]);
        app.selected = 0;
        app.preview = Some((3, docs.into()));
        let text = render(&app, "demo-1");
        assert!(text.contains("docs-pass") && text.contains("fixed 4 typos"));
        assert!(text.contains("Home 1") && !text.contains("asks"));

        // 2. fix-login, which a piece waits behind, stops on a permission prompt and
        // goes to the top.
        set(
            &mut app,
            1,
            AgentState::NeedsInput,
            Some("Permission: Bash npm test"),
            2,
        );
        queue(&mut app, &[1, 3]);
        app.queue[0].holds = 1;
        app.selected = 0;
        app.preview = Some((
            1,
            format!(
                "{working}\n\n● Bash(npm test)\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. No"
            ),
        ));
        let text = render(&app, "demo-2");
        assert!(text.contains("Home 2") && text.contains("npm test"));
        assert!(text.contains("Do you want to proceed?"));

        // 3. Answered: back to work, out of the queue.
        set(&mut app, 1, AgentState::Working, None, 1);
        queue(&mut app, &[3]);
        app.selected = 0;
        app.preview = Some((3, docs.into()));
        let text = render(&app, "demo-3");
        assert!(text.contains("Home 1") && !text.contains("Permission"));

        // 4. checkout-ui finishes and joins the queue.
        set(
            &mut app,
            2,
            AgentState::ReviewReady,
            Some("Done: cart totals update live"),
            1,
        );
        queue(&mut app, &[2, 3]);
        app.selected = 0;
        app.preview = Some((
            2,
            "● Cart totals now update as items change\n  ⎿  2 files changed, 64 insertions, 9 deletions".into(),
        ));
        let text = render(&app, "demo-4");
        assert!(text.contains("cart totals update") && text.contains("Home 2"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// An attached session under the tab strip: the session gets the rows left
    /// over, tabs show name then program and state, clicks land on the tabs drawn,
    /// and the keys move, jump, and rename.
    #[tokio::test]
    async fn tab_strip_lists_sessions_above_the_attached_one() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-tabs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        // Not whatever this machine's settings.toml says.
        app.settings = Settings::default();
        app.sessions = (1..=3)
            .map(|id| {
                let mut s = info(id);
                s.name = format!("proj{id}");
                s.command = vec!["/usr/bin/fish".into()];
                s
            })
            .collect();
        app.sessions[1].status.agent = "claude".into();
        app.sessions[1].status.state = AgentState::Working;
        app.sessions[2].status.agent = "codex".into();
        app.sessions[2].status.state = AgentState::NeedsInput;
        app.queue = vec![queued(3)];
        let mut view = Attached::new(2, "proj2".into(), None);
        view.apply(update(true, vec![row(0, "inside session 2")]));
        view.title = Some("user@host:~/repos/proj2".into());
        app.view = Some(view);
        app.settings.tabs = TabStyle::Cards;

        let body = Rect::new(0, 0, 120, 23);
        let (main, tabs) = app.split_body(body);
        let tabs = tabs.expect("tall enough for the strip");
        assert_eq!((tabs.y, tabs.height), (0, 2));
        assert_eq!((main.y, main.width), (2, 120));
        assert!(
            app.split_body(Rect::new(0, 0, 120, 8)).1.is_none(),
            "too short"
        );

        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
        let draw = |app: &App, terminal: &mut Terminal<TestBackend>| {
            terminal
                .draw(|frame| {
                    let [body, bar] =
                        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                            .areas(frame.area());
                    let (main, tabs) = app.split_body(body);
                    let view = app.view.as_ref().unwrap();
                    render_rows(view.shown(), main, frame.buffer_mut(), None);
                    app.draw_tabs(frame, tabs.unwrap());
                    frame.render_widget(
                        Paragraph::new(
                            attached_bar(
                                view,
                                "",
                                app.bar_panes(view.id),
                                BarMode::Session,
                                0,
                                bar.width,
                                app.settings.theme,
                                &app.settings.keys,
                            )
                            .line,
                        ),
                        bar,
                    );
                })
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect()
                })
                .collect::<Vec<String>>()
        };
        for theme in theme::THEMES {
            app.settings.theme = theme;
            draw(&app, &mut terminal);
            snapshot(terminal.backend().buffer(), &format!("tabs-{}", theme.name));
            app.tab_mode = true;
            draw(&app, &mut terminal);
            snapshot(
                terminal.backend().buffer(),
                &format!("tabs-cursor-{}", theme.name),
            );
            app.tab_mode = false;
        }
        app.settings.theme = theme::THEMES[0];
        let lines = draw(&app, &mut terminal);
        assert!(
            lines[0].contains("1 proj1") && lines[0].contains("2 proj2"),
            "{}",
            lines[0]
        );
        assert!(lines[1].contains("fish · ○ quiet"), "{}", lines[1]);
        assert!(lines[1].contains("claude · ") && lines[1].contains("working"));
        assert!(lines[1].contains("codex · ● asks"));
        assert!(lines[0].trim_end().ends_with("+ new"), "{}", lines[0]);
        assert!(
            lines[2].starts_with("inside session 2"),
            "the session sits below"
        );
        // The attached tab is marked; the window title is gone from the bar.
        let layout = app.tab_layout(tabs);
        let attached = layout.tabs[1].1;
        assert_eq!(lines[0].chars().nth(attached.x as usize), Some('▌'));
        assert!(!lines[23].contains("user@host"), "{}", lines[23]);

        let (first, third) = (layout.tabs[0].1, layout.tabs[2].1);
        assert_eq!(app.tab_hit(tabs, first.x + 2, 1), Some(TabHit::Session(1)));
        assert_eq!(
            app.tab_hit(tabs, third.right() - 1, 0),
            Some(TabHit::Session(3))
        );
        assert_eq!(app.tab_hit(tabs, layout.plus.x + 1, 0), Some(TabHit::New));
        // Home comes first, with how many need you under it.
        assert_eq!(app.tab_hit(tabs, 1, 1), Some(TabHit::Home));
        assert!(lines[0].starts_with(" ⌂ home"), "{}", lines[0]);
        assert!(lines[1].starts_with(" ● 1"), "{}", lines[1]);
        assert!(first.x >= HOME_WIDTH);
        assert_eq!(app.tab_hit(tabs, 119, 0), None, "past the +");

        // ^\ is tab mode; getting around is the direct keys', so h/l, ↩ and the
        // digits do nothing there, and Esc hands the keyboard back.
        app.on_keys(vec![TABS_KEY]).await;
        assert!(app.tab_mode);
        app.on_keys(b"l2\r".to_vec()).await;
        assert!(app.tab_mode);
        assert_eq!(app.view.as_ref().map(|v| v.id), Some(2));
        app.on_keys(b"\x1b".to_vec()).await;
        assert!(!app.tab_mode);

        // r renames the attached tab; typing edits, Esc cancels.
        app.on_keys(vec![TABS_KEY, b'r']).await;
        assert_eq!(renaming(&app), Some((2, "proj2".into())));
        app.on_keys(b"\x7f\x7f\x7f\x7f\x7fapi \xc3\xa9".to_vec())
            .await;
        assert_eq!(renaming(&app), Some((2, "api é".into())));
        let lines = draw(&app, &mut terminal);
        assert!(lines[0].contains("✎ api é▏"), "{}", lines[0]);
        // The cursor moves: ← twice, then typing goes in before the é.
        app.on_keys(b"\x1b[D\x1b[Dx\x1b[F!".to_vec()).await;
        assert_eq!(renaming(&app), Some((2, "apix é!".into())));
        app.on_keys(b"\x1b[H\x1b[3~\x1b[F".to_vec()).await;
        assert_eq!(renaming(&app), Some((2, "pix é!".into())));
        app.on_keys(b"\x15".to_vec()).await;
        assert_eq!(renaming(&app), Some((2, String::new())));
        app.on_keys(b"\x1b".to_vec()).await;
        assert_eq!(app.renaming, None);
        // A right click on a tab starts the same prompt.
        let right = Mouse::at(MouseKind::RightPress, third.x + 1, 0);
        // A right click opens the tab's menu; Rename is first.
        app.tab_click(tabs, right).await;
        let menu = app.menu.expect("menu open");
        assert_eq!((menu.session, menu.cursor), (3, MENU_RENAME));
        let lines = draw_menu_lines(&app);
        assert!(lines.iter().any(|l| l.contains(" Rename")), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains(" Close")));
        // Clicking Rename starts the prompt.
        let rect = menu.rect();
        app.on_mouse(Mouse::at(MouseKind::Press, rect.x + 3, rect.y + 1))
            .await;
        assert_eq!(app.menu, None);
        assert_eq!(renaming(&app), Some((3, "proj3".into())));
        app.on_keys(b"\x1b".to_vec()).await;
        // Close on an agent's tab asks first; Esc keeps the session.
        app.tab_click(tabs, right).await;
        app.on_keys(b"[B".to_vec()).await;
        let menu = app.menu.expect("the menu, on Close");
        assert_eq!(
            (menu.session, menu.cursor, menu.confirm),
            (3, MENU_CLOSE, false)
        );
        app.on_keys(b"\r".to_vec()).await;
        assert!(app.menu.expect("still open").confirm);
        assert!(
            draw_menu_lines(&app)
                .iter()
                .any(|l| l.contains("Close codex?"))
        );
        app.on_keys(b"\x1b".to_vec()).await;
        assert_eq!(app.menu, None);
        // A click outside closes the menu without doing anything.
        app.tab_click(tabs, right).await;
        app.on_mouse(Mouse::at(MouseKind::Press, 100, 15)).await;
        assert_eq!((app.menu, app.renaming.is_none()), (None, true));
        // A double click on a tab starts the prompt too; one too slow doesn't. The
        // attached tab, since switching would wait on a daemon this test lacks.
        let left = Mouse::at(MouseKind::Press, attached.x + 1, 0);
        app.tab_click(tabs, left).await;
        app.tab_press = app.tab_press.map(|(id, at)| (id, at - DOUBLE_CLICK));
        app.tab_click(tabs, left).await;
        assert_eq!(app.renaming, None);
        app.tab_click(tabs, left).await;
        assert_eq!(renaming(&app), Some((2, "proj2".into())));
        app.on_keys(b"\x1b".to_vec()).await;
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Option-h from a Mac terminal that doesn't send Option as Meta says how to fix
    /// it; once an Alt key has come through, it no longer does.
    #[tokio::test]
    async fn option_typed_as_a_character_says_how_to_fix_it() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-option-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        app.sessions = (1..=2).map(info).collect();
        app.view = Some(Attached::new(2, "two".into(), None));
        let notice = |app: &App| app.view.as_ref().unwrap().notice.clone().map(|n| n.0);

        // `ø` is a letter, not a key: no hint.
        app.on_keys("ø".as_bytes().to_vec()).await;
        assert_eq!(notice(&app), None);
        app.on_keys("˙".as_bytes().to_vec()).await;
        assert!(notice(&app).unwrap().starts_with("⌥ isn't alt"));

        app.view.as_mut().unwrap().notice = None;
        app.on_keys(b"\x1b9".to_vec()).await;
        app.view.as_mut().unwrap().notice = None;
        app.on_keys("˙".as_bytes().to_vec()).await;
        assert_eq!(notice(&app), None, "Alt works here");

        // On the home screen it goes in the status line.
        app.view = None;
        app.alt_works = false;
        app.on_input("∆".as_bytes().to_vec()).await;
        assert!(app.status.starts_with("⌥ isn't alt"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Direct keys that need no switch: Alt-w opens the menu on Close, a missing
    /// tab or no last tab says so, and the bytes before a direct key reach nobody
    /// else's tab.
    #[tokio::test]
    async fn direct_keys_without_a_switch() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-direct-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        app.sessions = (1..=2).map(info).collect();
        app.view = Some(Attached::new(2, "two".into(), None));

        app.on_keys(b"\x1bw".to_vec()).await;
        let menu = app.menu.expect("Alt-w opens the menu");
        assert_eq!((menu.session, menu.cursor), (2, MENU_CLOSE));
        app.on_keys(b"\x1b".to_vec()).await;
        assert_eq!(app.menu, None);

        let notice = |app: &App| app.view.as_ref().unwrap().notice.clone().map(|n| n.0);
        app.on_keys(b"\x1b9".to_vec()).await;
        assert_eq!(notice(&app).as_deref(), Some("no tab 9"));
        app.on_keys(b"\x1bp".to_vec()).await;
        assert_eq!(notice(&app).as_deref(), Some("no tab to go back to"));
        // Nothing needs you and the run started here: stay.
        app.on_keys(b"\x1bn".to_vec()).await;
        assert_eq!(notice(&app).as_deref(), Some("no agent needs you"));
        assert_eq!(app.view.as_ref().map(|v| v.id), Some(2));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The Inbox lists the moves the daemon pushes with the queue (backlog #359):
    /// each its own Needs-you row, counted, with its verb on `a`; `a` on a ship
    /// ships the item, and a refusal is said.
    #[tokio::test]
    async fn moves_are_inbox_rows_and_a_does_them() {
        use std::sync::{Arc, Mutex};
        use valkyrie_proto::codec::{read_frame, write_frame};
        use valkyrie_proto::{ClientMsg, Door, ItemStatus, Move, MoveKind};
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-moves-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        #[cfg_attr(unix, allow(unused_mut))]
        let mut listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        // A daemon that refuses every change and keeps what it was sent.
        let seen: Arc<Mutex<Vec<ClientMsg>>> = Arc::default();
        let kept = seen.clone();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (mut rd, mut wr) = tokio::io::split(stream);
            while let Ok(Some(msg)) = read_frame::<_, ClientMsg>(&mut rd).await {
                kept.lock().unwrap().push(msg.clone());
                let answer = match msg {
                    ClientMsg::ChangeItem { req, .. } | ClientMsg::CommentDoc { req, .. } => {
                        ServerMsg::Err {
                            req,
                            message: "no changes here".into(),
                        }
                    }
                    _ => continue,
                };
                if write_frame(&mut wr, &answer).await.is_err() {
                    break;
                }
            }
        });
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        let mv = |kind, text: &str, door| Move {
            since_ms: None,
            holds: 0,
            ask: None,
            kind,
            text: text.into(),
            what: "lifecycle 5/6".into(),
            door,
            quiet: false,
            from: vec!["k1".into()],
            sessions: Vec::new(),
            marks: Vec::new(),
            last_ms: 0,
        };
        app.on_push(ServerMsg::Queue {
            items: vec![],
            moves: vec![
                mv(
                    MoveKind::Merge,
                    "merge PR #12",
                    Door::Pr {
                        url: "https://github.com/o/r/pull/12".into(),
                    },
                ),
                mv(MoveKind::Ship, "ship #359", Door::Item { id: 41 }),
            ],
            replies: Vec::new(),
        })
        .unwrap();
        assert_eq!(app.need_you(), 2);
        let rows = app.inbox_rows();
        assert_eq!(&rows[..2], &[InboxRow::Move(0), InboxRow::Move(1)]);
        // It rests on the first: a merge opens the review run (#365), nothing to do with `a`.
        assert_eq!(app.row(), Some(InboxRow::Move(0)));
        let footer = |app: &App| app.home_shown_keys().said();
        assert!(footer(&app).contains("review run"), "{}", footer(&app));
        assert!(!footer(&app).contains("ship"), "{}", footer(&app));
        app.cursor_moved = true;
        app.selected = 1;
        assert_eq!(app.row(), Some(InboxRow::Move(1)));
        assert!(footer(&app).contains("ship"), "{}", footer(&app));
        app.on_home_key(HomeKey::Accept).await;
        let sent = seen.lock().unwrap().clone();
        assert!(
            sent.iter().any(|m| matches!(
                m,
                ClientMsg::ChangeItem {
                    id: 41,
                    change: ItemChange::Status {
                        status: ItemStatus::Shipped
                    },
                    ..
                }
            )),
            "{sent:?}"
        );
        assert_eq!(app.status, "can't: no changes here");
        // Done elsewhere: the daemon's next push takes it away.
        app.on_push(ServerMsg::Queue {
            items: vec![],
            moves: vec![],
            replies: Vec::new(),
        })
        .unwrap();
        assert_eq!(app.need_you(), 0);
        // One nothing waits on (#747) goes under the rest, uncounted.
        let mut ask = mv(
            MoveKind::Other,
            "is #8 what you meant?",
            Door::Item { id: 8 },
        );
        ask.quiet = true;
        let ship = mv(MoveKind::Ship, "ship #359", Door::Item { id: 41 });
        app.on_push(ServerMsg::Queue {
            items: vec![],
            moves: vec![ask, ship],
            replies: Vec::new(),
        })
        .unwrap();
        assert_eq!(app.need_you(), 1);
        let rows = app.inbox_rows();
        assert_eq!(&rows[..2], &[InboxRow::Move(1), InboxRow::Move(0)]);
        app.cursor_moved = true;
        app.selected = 1;
        assert!(footer(&app).contains("answer"), "{}", footer(&app));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Backlog #579: `<` tells the daemon which item to go before, and the cursor
    /// stays on the one moved, before the daemon's next push.
    #[tokio::test]
    async fn a_moved_item_keeps_the_cursor_and_tells_the_daemon_its_neighbour() {
        use valkyrie_proto::codec::{read_frame, write_frame};
        use valkyrie_proto::{ClientMsg, ItemChange, PlaceAt, Reply};
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-move-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        // Windows' accept takes `&mut`.
        #[cfg_attr(unix, allow(unused_mut))]
        let mut listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let items: Vec<Item> = (1..=4)
            .map(|id| {
                serde_json::from_value(serde_json::json!({
                    "id": id, "number": id, "title": format!("Item {id}"), "status": "open",
                    "by": "human", "project": "/r/app", "created": 0, "updated": 0,
                }))
                .unwrap()
            })
            .collect();
        let (tx, mut asked) = tokio::sync::mpsc::unbounded_channel();
        let theirs = items.clone();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (mut rd, mut wr) = tokio::io::split(stream);
            while let Ok(Some(msg)) = read_frame::<_, ClientMsg>(&mut rd).await {
                let ClientMsg::ChangeItem { req, id, change } = msg else {
                    continue;
                };
                tx.send((id, change)).unwrap();
                let item = theirs.iter().find(|i| i.id == id).unwrap().clone();
                let reply = Reply::Item {
                    item: Box::new(item),
                    note: None,
                };
                let ok = ServerMsg::Ok { req, reply };
                if write_frame(&mut wr, &ok).await.is_err() {
                    break;
                }
            }
        });
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        app.items = items;
        let mut page = backlog::Page::default();
        page.cursor = 3;
        app.backlog = Some(page);
        let ids = |app: &App| -> Vec<u32> { app.backlog_rows().iter().map(|r| r.1.id).collect() };
        for (keys, to, order, cursor) in [
            (&b"<"[..], PlaceAt::Before { id: 3 }, [1, 2, 4, 3], 2),
            (b"<<", PlaceAt::Top, [4, 1, 2, 3], 0),
            (b">>>", PlaceAt::After { id: 3 }, [1, 2, 3, 4], 3),
            (b"P", PlaceAt::Priority, [1, 2, 3, 4], 3),
        ] {
            app.backlog_keys(keys).await;
            assert_eq!(asked.recv().await, Some((4, ItemChange::Place { to })));
            assert_eq!(ids(&app), order);
            assert_eq!(app.backlog.as_ref().unwrap().cursor, cursor);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Alt-a opens the backlog page typing a new bug, from a session, tab mode or
    /// home; ↩ adds it and Esc or ^C cancels, and either goes back where it began.
    /// Nothing after the ↩ in the same read runs as a page command, a pasted line
    /// break is a space, and an item the daemon refused stays in the prompt.
    #[tokio::test]
    async fn capture_key_adds_an_item_and_goes_back() {
        use std::sync::{Arc, Mutex};
        use valkyrie_proto::codec::{read_frame, write_frame};
        use valkyrie_proto::{ClientMsg, ItemKind, NewItem, Reply};
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-capture-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        // Windows' accept takes `&mut`.
        #[cfg_attr(unix, allow(unused_mut))]
        let mut listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        // A daemon that adds items, refuses one titled "fail" and every change, and
        // keeps what it was sent.
        let seen: Arc<Mutex<Vec<ClientMsg>>> = Arc::default();
        let kept = seen.clone();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (mut rd, mut wr) = tokio::io::split(stream);
            while let Ok(Some(msg)) = read_frame::<_, ClientMsg>(&mut rd).await {
                kept.lock().unwrap().push(msg.clone());
                let refused = |req, message: &str| ServerMsg::Err {
                    req,
                    message: message.into(),
                };
                let answer = match msg {
                    ClientMsg::AddItem { req, item: new, .. } if new.body == "fail" => {
                        refused(req, "the daemon said no")
                    }
                    ClientMsg::AddItem { req, item: new, .. } => {
                        let id = kept
                            .lock()
                            .unwrap()
                            .iter()
                            .filter(|m| matches!(m, ClientMsg::AddItem { item, .. } if item.body != "fail"))
                            .count() as u32;
                        let item = Item {
                            steps: None,
                            place: None,
                            parent: None,
                            pr_merged: false,
                            priority: Default::default(),
                            blocked_by: Vec::new(),
                            id,
                            number: id,
                            title: new.body.clone(),
                            body: String::new(),
                            kind: new.kind,
                            status: valkyrie_proto::ItemStatus::Open,
                            project: None,
                            attachments: Vec::new(),
                            by: "human".into(),
                            sessions: Vec::new(),
                            boot: 0,
                            taken: Vec::new(),
                            branch: None,
                            branch_taken: false,
                            checkout: None,
                            pr: None,
                            filed_by: None,
                            unaccepted: false,
                            via_plan: None,
                            intent: None,
                            intent_draft: None,
                            intent_answer: None,
                            refining: None,
                            ship_due: false,
                            meant: None,
                            lands: None,
                            not_meant: None,
                            mine: false,
                            reviews: None,
                            pr_closed: false,
                            stopped: None,
                            joined: Default::default(),
                            notes: Vec::new(),
                            launch: None,
                            created: 0,
                            updated: 0,
                        };
                        let reply = Reply::Item {
                            item: Box::new(item),
                            note: None,
                        };
                        ServerMsg::Ok { req, reply }
                    }
                    ClientMsg::ChangeItem { req, .. } => refused(req, "no changes here"),
                    _ => continue,
                };
                if write_frame(&mut wr, &answer).await.is_err() {
                    break;
                }
            }
        });
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        app.sessions = (1..=2).map(info).collect();
        app.view = Some(Attached::new(2, "two".into(), None));
        // An open item, selected when the page opens.
        app.on_push(ServerMsg::Items {
            launches: Vec::new(),
            items: vec![Item {
                steps: None,
                place: None,
                parent: None,
                pr_merged: false,
                priority: Default::default(),
                blocked_by: Vec::new(),
                id: 9,
                number: 9,
                title: "Already here".into(),
                body: String::new(),
                kind: ItemKind::Bug,
                status: valkyrie_proto::ItemStatus::Open,
                project: Some("/r/app".into()),
                attachments: Vec::new(),
                by: "human".into(),
                sessions: Vec::new(),
                boot: 0,
                taken: Vec::new(),
                branch: None,
                branch_taken: false,
                checkout: None,
                pr: None,
                filed_by: None,
                unaccepted: false,
                via_plan: None,
                intent: None,
                intent_draft: None,
                intent_answer: None,
                refining: None,
                ship_due: false,
                meant: None,
                lands: None,
                not_meant: None,
                mine: false,
                reviews: None,
                pr_closed: false,
                stopped: None,
                joined: Default::default(),
                notes: Vec::new(),
                launch: None,
                created: 0,
                updated: 1,
            }],
        })
        .unwrap();
        let typing = |app: &App| match &app.backlog {
            Some(backlog::Page {
                typing: Some(backlog::Typing::Add { kind, text }),
                ..
            }) => Some((*kind, text.text().to_string())),
            _ => None,
        };
        let capturing = |app: &App| app.backlog.as_ref().is_some_and(|p| p.capture);
        let notice = |app: &App| app.view.as_ref().unwrap().notice.clone().map(|n| n.0);
        let added = |seen: &Arc<Mutex<Vec<ClientMsg>>>| -> Vec<NewItem> {
            let seen = seen.lock().unwrap();
            let added = seen.iter().filter_map(|m| match m {
                ClientMsg::AddItem { item, .. } if item.body != "fail" => Some(item.clone()),
                _ => None,
            });
            added.collect()
        };
        let changed = |seen: &Arc<Mutex<Vec<ClientMsg>>>| {
            let seen = seen.lock().unwrap();
            seen.iter()
                .any(|m| matches!(m, ClientMsg::ChangeItem { .. }))
        };

        // A Mac's Option-a types `å`, a letter in its own right: no hint, and it
        // goes to the program.
        app.on_keys("å".as_bytes().to_vec()).await;
        assert_eq!(notice(&app), None);
        assert!(app.backlog.is_none());

        // From a session: what follows Alt-a in the same read is the item's text.
        app.on_keys(b"\x1batab eats".to_vec()).await;
        assert!(capturing(&app));
        assert_eq!(typing(&app), Some((ItemKind::Bug, "tab eats".into())));
        // Keys after ↩ in the same read are dropped: `s` doesn't ship #9.
        app.on_input(b" a letter\rs".to_vec()).await;
        assert!(app.backlog.is_none(), "back to the session");
        assert!(!changed(&seen), "nothing shipped");
        assert_eq!(app.view.as_ref().map(|v| v.id), Some(2));
        assert_eq!(notice(&app).as_deref(), Some("added #1 tab eats a letter"));
        let first = added(&seen)[0].clone();
        assert_eq!(
            (first.kind, first.body.as_str()),
            (ItemKind::Bug, "tab eats a letter")
        );

        // A bracketed paste across reads is one item, its line breaks spaces.
        app.on_keys(b"\x1ba\x1b[200~error: boom\r\n".to_vec()).await;
        app.on_input(b"  at main.rs:3\n\x1b[201~\r".to_vec()).await;
        assert!(app.backlog.is_none());
        assert_eq!(added(&seen)[1].body, "error: boom at main.rs:3");

        // A paste's end marker split across reads is still seen.
        app.on_keys(b"\x1ba\x1b[200~abc\x1b[20".to_vec()).await;
        app.on_input(b"1~\r".to_vec()).await;
        assert!(app.backlog.is_none());
        assert_eq!(added(&seen)[2].body, "abc");
        // A paste that never ends: Esc still cancels.
        app.on_keys(b"\x1ba\x1b[200~lost\r".to_vec()).await;
        assert_eq!(typing(&app), Some((ItemKind::Bug, "lost ".into())));
        app.on_input(b"\x1b".to_vec()).await;
        assert!(app.backlog.is_none());
        assert_eq!(added(&seen).len(), 3);

        // Esc and ^C cancel, back to the session, nothing added.
        for cancel in [b"\x1b", b"\x03"] {
            app.on_keys(b"\x1ba".to_vec()).await;
            assert_eq!(typing(&app), Some((ItemKind::Bug, String::new())));
            app.on_input(b"half a thought".to_vec()).await;
            app.on_input(cancel.to_vec()).await;
            assert!(app.backlog.is_none());
            assert_eq!(app.view.as_ref().map(|v| v.id), Some(2));
        }
        assert_eq!(added(&seen).len(), 3);

        // Refused: the prompt comes back as it was, the reason in the bar.
        app.on_keys(b"\x1ba\tfail\r".to_vec()).await;
        assert_eq!(typing(&app), Some((ItemKind::Feature, "fail".into())));
        assert!(capturing(&app));
        assert_eq!(notice(&app).as_deref(), Some("the daemon said no"));
        app.on_input(b"\x1b".to_vec()).await;
        assert!(app.backlog.is_none());

        // From tab mode too, which it leaves; Tab cycles the kind.
        app.tab_mode = true;
        app.on_keys(b"\x1ba\t".to_vec()).await;
        assert!(!app.tab_mode);
        assert_eq!(typing(&app), Some((ItemKind::Feature, String::new())));
        app.on_input(b"\x1b".to_vec()).await;
        assert!(app.backlog.is_none());

        // From home, in one read: the page closes and home stays.
        app.view = None;
        app.on_input(b"\x1baidea\r".to_vec()).await;
        assert!(app.backlog.is_none());
        assert_eq!(app.status, "added #4 idea");

        // `n` on a page opened with `b` keeps the page open after adding, and so
        // does Alt-a there.
        app.on_input(b"bnx\r".to_vec()).await;
        assert!(app.backlog.as_ref().is_some_and(|p| p.typing.is_none()));
        app.on_input(b"\x1bay\r".to_vec()).await;
        assert!(app.backlog.is_some() && !capturing(&app));
        assert_eq!(added(&seen).len(), 6);
        app.on_input(b"q".to_vec()).await;

        // Unbound, Alt-a goes to the program.
        app.settings.keys.bind(Action::Capture, None);
        app.view = Some(Attached::new(2, "two".into(), None));
        app.on_keys(b"\x1ba".to_vec()).await;
        assert!(app.backlog.is_none());
        let sent = || {
            seen.lock()
                .unwrap()
                .iter()
                .any(|m| matches!(m, ClientMsg::Input { session: 2, data } if data == b"\x1ba"))
        };
        for _ in 0..200 {
            if sent() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(sent(), "Alt-a reached the program");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `.` on the home screen opens the keys page. Enter waits for a key and maps
    /// it, taking it from whoever had it; the map is kept in the settings file, and
    /// `r`, Backspace and `R R` reset, clear and reset everything.
    #[tokio::test]
    async fn backlog_opens_with_b_and_shows_what_waits_on_the_home_screen() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-backlog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        let item = |id: u32, title: &str, status: valkyrie_proto::ItemStatus| Item {
            steps: None,
            place: None,
            parent: None,
            pr_merged: false,
            priority: Default::default(),
            blocked_by: Vec::new(),
            id,
            number: id,
            title: title.into(),
            body: String::new(),
            kind: valkyrie_proto::ItemKind::Bug,
            status,
            project: Some("/r/app".into()),
            attachments: Vec::new(),
            by: "claude".into(),
            sessions: Vec::new(),
            boot: 0,
            taken: Vec::new(),
            branch: None,
            branch_taken: false,
            checkout: None,
            pr: None,
            filed_by: None,
            unaccepted: false,
            via_plan: None,
            intent: None,
            intent_draft: None,
            intent_answer: None,
            refining: None,
            ship_due: false,
            meant: None,
            lands: None,
            not_meant: None,
            mine: false,
            reviews: None,
            pr_closed: false,
            stopped: None,
            joined: Default::default(),
            notes: Vec::new(),
            launch: None,
            created: 0,
            updated: u64::from(id),
        };
        use valkyrie_proto::ItemStatus::{Open, Proposed};
        app.on_push(ServerMsg::Items {
            launches: Vec::new(),
            items: vec![
                item(1, "Tab rename eats a letter", Open),
                item(2, "Flaky exit test", Proposed),
            ],
        })
        .unwrap();
        let text = |terminal: &Terminal<TestBackend>| -> String {
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect()
        };

        // Home: only the filed item waits on the user, as one row, and the
        // cursor rests on it.
        app.restore(Anchor::Session(None));
        assert_eq!(app.row(), Some(InboxRow::Filed));
        let mut terminal = Terminal::new(TestBackend::new(110, 30)).unwrap();
        terminal
            .draw(|f| {
                let [body, bar] =
                    Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(f.area());
                app.draw_home(f, body, bar)
            })
            .unwrap();
        let home = text(&terminal);
        assert!(
            home.contains("Home 1") && home.contains("1 to accept"),
            "{home}"
        );
        assert!(!home.contains("Tab rename"), "{home}");

        // Keys after `b` in the same read go to the page, not the home screen.
        app.on_input(b"bj".to_vec()).await;
        let page = app.backlog.clone().unwrap();
        assert_eq!(page.cursor, 1);
        terminal
            .draw(|f| {
                page.draw(
                    f,
                    &app.backlog_rows(),
                    &app.items,
                    &app.sessions,
                    0,
                    0,
                    app.settings.theme,
                )
            })
            .unwrap();
        let shown = text(&terminal);
        for want in [
            "Backlog",
            "2 open",
            "to accept",
            "ready",
            "Tab rename eats a letter",
        ] {
            assert!(shown.contains(want), "{want}: {shown}");
        }
        assert!(keysheet::said().contains("↩ launch"));

        // `/` narrows it to one repository's items, the search over the list; a
        // check then offers only those to ship.
        app.on_push(ServerMsg::Items {
            launches: Vec::new(),
            items: vec![
                item(1, "Tab rename eats a letter", Open),
                item(2, "Flaky exit test", Proposed),
                Item {
                    project: Some("/r/lib".into()),
                    ..item(3, "Lib leaks a socket", Open)
                },
            ],
        })
        .unwrap();
        assert_eq!(app.backlog_rows().len(), 3);
        app.on_input(b"/app\r".to_vec()).await;
        let page = app.backlog.clone().unwrap();
        assert_eq!(page.search.query, "app");
        assert!(!page.search.typing, "↩ keeps it and goes back to the list");
        let rows: Vec<u32> = app.backlog_rows().iter().map(|(_, i)| i.id).collect();
        assert_eq!(rows.len(), 2);
        assert!(!rows.contains(&3));
        terminal
            .draw(|f| {
                page.draw(
                    f,
                    &app.backlog_rows(),
                    &app.items,
                    &app.sessions,
                    0,
                    0,
                    app.settings.theme,
                )
            })
            .unwrap();
        assert!(
            text(&terminal).contains(" / app  esc clears"),
            "{}",
            text(&terminal)
        );
        let merged = |id: u32| valkyrie_proto::ShippedItem {
            id,
            number: id,
            title: String::new(),
            branch: format!("fix/{id}"),
            branch_taken: false,
            filed: false,
            against: "origin/main".into(),
            note: None,
        };
        app.on_shipping(Shipping {
            asking: true,
            unfetched: 0,
            result: Ok((vec![merged(1), merged(3)], Vec::new())),
        });
        assert_eq!(app.backlog.as_ref().unwrap().ship_armed, Some(vec![1]));

        app.on_input(b"q".to_vec()).await;
        assert!(app.backlog.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn keys_page_remaps_and_resets() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        app.settings_file = dir.join("settings.toml");

        app.on_input(b".".to_vec()).await;
        assert_eq!(app.keys_page, Some(KeysPage::default()));
        // Home is the second row: give it Alt-p, which Last had.
        app.on_input(b"j\r".to_vec()).await;
        assert!(app.keys_page.unwrap().capturing);
        app.on_input(b"\x1bp".to_vec()).await;
        assert_eq!(app.settings.keys.get(Action::Home), Some(Key::Alt(b'p')));
        assert_eq!(app.settings.keys.get(Action::Last), None);
        assert!(app.status.contains("taken from last tab"), "{}", app.status);
        assert_eq!(Settings::kept(&app.settings_file).keys, app.settings.keys);
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal
            .draw(|f| app.draw_keys_page(f, app.keys_page.as_ref().unwrap()))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("alt p  (default alt h)"), "{text}");
        assert!(text.contains("Last tab"));

        // A key the program needs is refused; an arrow while waiting is ignored.
        app.on_input(b"\r\x1b[A".to_vec()).await;
        assert!(app.keys_page.unwrap().capturing, "still waiting");
        app.on_input(b"\x03".to_vec()).await;
        assert!(app.status.contains("stays the program's"));
        assert_eq!(app.settings.keys.get(Action::Home), Some(Key::Alt(b'p')));
        // Ctrl and a letter is fine.
        app.on_input(b"\r".to_vec()).await;
        app.on_input(b"\x07".to_vec()).await;
        assert_eq!(app.settings.keys.get(Action::Home), Some(Key::Ctrl(0x07)));

        app.on_input(b"\x7f".to_vec()).await;
        assert_eq!(app.settings.keys.get(Action::Home), None);
        app.on_input(b"r".to_vec()).await;
        assert_eq!(app.settings.keys.get(Action::Home), Some(Key::Alt(b'h')));
        app.on_input(b"kR".to_vec()).await;
        assert_eq!(
            app.settings.keys.get(Action::Last),
            None,
            "one R does nothing"
        );
        app.on_input(b"R".to_vec()).await;
        assert_eq!(app.settings.keys, Keymap::default());
        assert_eq!(Settings::kept(&app.settings_file).keys, Keymap::default());
        app.on_input(b"\x1b".to_vec()).await;
        assert_eq!(app.keys_page, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The tab being renamed, and its name so far.
    fn renaming(app: &App) -> Option<(SessionId, String)> {
        app.renaming
            .as_ref()
            .map(|(id, name)| (*id, name.text().to_owned()))
    }

    fn draw_menu_lines(app: &App) -> Vec<String> {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
        terminal
            .draw(|frame| app.draw_menu(frame, app.menu.as_ref().unwrap()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect()
            })
            .collect()
    }

    /// Many sessions: the strip slides to keep the cursor's tab in view.
    /// Underlined tabs: names, then programs, then a rule that is thick under the
    /// attached tab; the session starts below the rule.
    #[tokio::test]
    async fn underlined_tabs_rule_off_the_session() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-under-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        // Not whatever this machine's settings.toml says.
        app.settings = Settings::default();
        app.settings.tabs = TabStyle::Underline;
        app.sessions = (1..=3)
            .map(|id| {
                let mut s = info(id);
                s.name = format!("proj{id}");
                s.command = vec!["/usr/bin/fish".into()];
                s
            })
            .collect();
        app.sessions[2].status.agent = "codex".into();
        app.sessions[2].status.state = AgentState::NeedsInput;
        app.queue = vec![queued(3)];
        let mut view = Attached::new(2, "proj2".into(), None);
        view.apply(update(true, vec![row(0, "inside session 2")]));
        app.view = Some(view);

        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        let mut draw = |app: &App| {
            terminal
                .draw(|frame| {
                    let (main, tabs) = app.split_body(frame.area());
                    render_rows(
                        app.view.as_ref().unwrap().shown(),
                        main,
                        frame.buffer_mut(),
                        None,
                    );
                    app.draw_tabs(frame, tabs.unwrap());
                })
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            snapshot(&buffer, "tabs-underline");
            (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect()
                })
                .collect::<Vec<String>>()
        };
        let lines = draw(&app);
        assert!(lines[0].starts_with(" ⌂ home"), "{}", lines[0]);
        assert!(lines[0].contains("2 proj2"), "{}", lines[0]);
        assert!(lines[1].contains("codex · ● asks"), "{}", lines[1]);
        assert!(lines[3].starts_with("inside session 2"), "{}", lines[3]);
        let layout = app.tab_layout(app.split_body(Rect::new(0, 0, 100, 20)).1.unwrap());
        let attached = layout.tabs[1].1;
        let rule: Vec<char> = lines[2].chars().collect();
        assert!(
            rule[attached.x as usize..attached.right() as usize]
                .iter()
                .all(|&c| c == '━')
        );
        let first = layout.tabs[0].1;
        assert_eq!(
            rule[first.x as usize], '─',
            "only the attached tab is underlined"
        );
        // A divider down the gap after each tab, meeting the rule.
        let gap = first.right() as usize;
        assert_eq!(lines[0].chars().nth(gap), Some('│'), "{}", lines[0]);
        assert_eq!(rule[gap], '┴');

        // Folder tabs: a bar over the attached tab and the rule open under it.
        app.settings.tabs = TabStyle::Folder;
        let lines = draw(&app);
        let layout = app.tab_layout(app.split_body(Rect::new(0, 0, 100, 20)).1.unwrap());
        let attached = layout.tabs[1].1;
        let (bar, rule): (Vec<char>, Vec<char>) =
            (lines[0].chars().collect(), lines[3].chars().collect());
        let span = attached.x as usize..attached.right() as usize;
        assert!(bar[span.clone()].iter().all(|&c| c == '▂'), "{}", lines[0]);
        assert!(rule[span].iter().all(|&c| c == ' '), "{}", lines[3]);
        assert_eq!(rule[attached.x as usize - 1], '┘');
        assert_eq!(rule[attached.right() as usize], '└');
        assert!(lines[1].contains("2 proj2") && lines[4].starts_with("inside session 2"));

        // The strip sits on the session's background: the theme's, or with
        // session_colors = terminal, the terminal's.
        for (themed, bg) in [(true, app.settings.theme.bg), (false, style::Color::Reset)] {
            app.settings.themed_sessions = themed;
            let mut strip = Terminal::new(TestBackend::new(100, 20)).unwrap();
            strip
                .draw(|frame| {
                    let tabs = app.split_body(frame.area()).1.unwrap();
                    app.draw_tabs(frame, tabs);
                })
                .unwrap();
            assert_eq!(strip.backend().buffer()[(99, 2)].bg, bg, "themed: {themed}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Backlog #767: "read intent" shows the draft on a narrow screen too, where `a`
    /// then accepts it; an item with nothing to read opens on the list.
    #[tokio::test]
    async fn an_item_with_a_draft_intent_opens_on_it() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-draft-{}", std::process::id()));
        let (mut app, _) = answering_app(&dir, vec![]).await;
        let mut drafted = backlog::tests::item(1, 1);
        drafted.intent_draft = Some(valkyrie_proto::Intent {
            why: "gifts look nicer wrapped".into(),
            ..Default::default()
        });
        app.items = vec![drafted, backlog::tests::item(2, 1)];
        for (id, reads) in [(1, true), (2, false)] {
            app.open_backlog_at(id).await;
            assert_eq!(app.backlog.as_ref().unwrap().reading, reads, "#{id}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Backlog #736: a picture opens here, or says where it can be seen.
    #[tokio::test]
    async fn a_picture_in_a_review_runs_proof_opens_or_says_where_to_look() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-pic-{}", std::process::id()));
        let (mut app, sent) = answering_app(&dir, vec![info(1)]).await;
        let (tx, mut done) = mpsc::unbounded_channel();
        app.run_done = Some(tx);
        let opened = || links::OPENED.with(|o| std::mem::take(&mut *o.borrow_mut()));
        let url = "https://github.com/o/r/pull/41";
        opened();
        let shot = || picture_view::Kept {
            item: 4,
            name: "4-1.png".into(),
            title: "after".into(),
        };
        app.open_picture(url, shot(), false);
        app.picture_answered(false);
        assert!(app.status.contains("on Home under \"merge PR #41\""));
        assert!(sent.lock().unwrap().is_empty() && opened().is_empty());
        app.open_picture(url, shot(), true);
        app.on_run_done(done.recv().await.unwrap());
        assert_eq!(app.status, "opened 4-1.png in your picture viewer");
        let kept = std::env::current_exe().unwrap().display().to_string();
        assert_eq!(opened(), [kept], "the path the daemon gave");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A click on a link opens it; a drag across one only selects. Ctrl+click opens
    /// it over a program that takes the mouse.
    #[tokio::test]
    async fn clicking_a_link_opens_it() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        // Match the layout used below without depending on a host console.
        app.fixed_size = Some(Size {
            cols: 100,
            rows: 20,
        });
        app.settings = Settings::default();
        app.sessions = vec![info(1)];
        let mut view = Attached::new(1, "proj1".into(), None);
        let mut screen = update(true, vec![row(0, "see https://example.com/x now")]);
        screen.size = Size { cols: 80, rows: 10 };
        view.apply(screen);
        app.view = Some(view);
        let main = app.split_body(Rect::new(0, 0, 100, 20)).0;
        let (x, y) = (main.x + 8, main.y);
        let opened = || links::OPENED.with(|o| std::mem::take(&mut *o.borrow_mut()));

        app.on_mouse(Mouse::at(MouseKind::Press, x, y)).await;
        app.on_mouse(Mouse::at(MouseKind::Release, x, y)).await;
        assert_eq!(opened(), ["https://example.com/x"]);
        assert!(app.view.as_ref().unwrap().selection.is_none());

        app.on_mouse(Mouse::at(MouseKind::Press, x, y)).await;
        app.on_mouse(Mouse::at(MouseKind::Drag, x + 3, y)).await;
        app.on_mouse(Mouse::at(MouseKind::Release, x + 3, y)).await;
        assert!(opened().is_empty(), "a drag selects");

        app.on_mouse(Mouse::at(MouseKind::Press, main.x + 1, y))
            .await;
        app.on_mouse(Mouse::at(MouseKind::Release, main.x + 1, y))
            .await;
        assert!(opened().is_empty(), "not on the link");

        app.view.as_mut().unwrap().modes.mouse_click = true;
        app.on_mouse(Mouse::at(MouseKind::Press, x, y)).await;
        app.on_mouse(Mouse::at(MouseKind::Release, x, y)).await;
        assert!(opened().is_empty(), "the program's click");
        let ctrl = Mouse {
            code: 16,
            ..Mouse::at(MouseKind::Press, x, y)
        };
        app.on_mouse(ctrl).await;
        assert_eq!(opened(), ["https://example.com/x"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The bar under a session (spec: Attached): its name, state and where it
    /// works on the left; the one count and the ways out on the right, plain
    /// words, no chips: the count, and where every key is, which a click opens.
    /// Tab mode says esc.
    #[test]
    fn the_session_bar_is_name_state_place_then_count_and_ways_out() {
        let view = Attached::new(2, "proj2".into(), None);
        let settings = Settings::default();
        let bar = |mode, need| {
            let b = attached_bar(
                &view,
                "api · fix/login · #4",
                None,
                mode,
                need,
                100,
                settings.theme,
                &settings.keys,
            );
            let text = b
                .line
                .spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>();
            (text, b.clicks)
        };
        let (on, clicks) = bar(BarMode::Session, 5);
        assert!(on.starts_with(" proj2  api · fix/login · #4"), "{on}");
        assert!(!on.contains("#2") && !on.contains("alt 1-9"), "{on}");
        assert_eq!(on.chars().count(), 100, "right-aligned to the width");
        assert!(on.trim_end().ends_with("● 5 need you   ^\\ ? keys"), "{on}");
        assert!(!on.contains("actions"), "{on}");
        assert!(clicks.iter().any(|c| c.2 == BarClick::Help));
        let (quiet, _) = bar(BarMode::Session, 0);
        assert!(quiet.trim_end().ends_with("^\\ ? keys"), "{quiet}");
        let (tabs, _) = bar(BarMode::Tabs, 0);
        assert!(tabs.trim_end().ends_with("esc back"), "{tabs}");
    }

    /// At 80 columns a long place (a long item branch) gives way, not the right
    /// side: the bar fits the width and still ends with its way out (backlog #284).
    #[test]
    fn a_long_place_never_pushes_the_way_out_off_the_bar() {
        let view = Attached::new(1, "work".into(), None);
        let settings = Settings::default();
        let place = "valkyrie · feat/294-keybinds-in-valk-are-not-displayed-by-default · #283";
        for (mode, need, end) in [
            (BarMode::Tabs, 0, "esc back"),
            (BarMode::Session, 3, "? keys"),
            (BarMode::Renaming, 0, "esc cancel"),
        ] {
            let text = attached_bar(
                &view,
                place,
                None,
                mode,
                need,
                80,
                settings.theme,
                &settings.keys,
            )
            .line
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect::<String>();
            assert!(text.chars().count() <= 80, "{mode:?} overflows: {text}");
            assert!(text.trim_end().ends_with(end), "{mode:?}: {text}");
            assert!(text.starts_with(" work "), "{mode:?}: {text}");
            assert!(text.contains('…'), "{mode:?} cuts the place: {text}");
        }
    }

    /// Minimal tabs, in every style. On top: one row each, the number, the state's
    /// icon and the name, no program or state word. In a column: a rail of numbers
    /// and icons that opens over the session, which keeps its size, under the
    /// mouse. Clicks find the tabs either way; `m` in tab mode switches.
    #[tokio::test]
    async fn minimal_tabs_are_one_row_and_a_rail_at_the_side() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-mini-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings_file = dir.join("settings.toml");
        app.settings = Settings::default();
        app.settings.minimal_tabs = true;
        app.sessions = (1..=3)
            .map(|id| {
                let mut s = info(id);
                s.name = format!("proj{id}");
                s.command = vec!["/usr/bin/fish".into()];
                s
            })
            .collect();
        app.sessions[1].status.agent = "claude".into();
        app.sessions[1].status.state = AgentState::Working;
        app.sessions[2].status.agent = "codex".into();
        app.sessions[2].status.state = AgentState::NeedsInput;
        app.queue = vec![queued(3)];
        let mut view = Attached::new(2, "proj2".into(), None);
        view.apply(update(true, vec![row(0, "inside session 2")]));
        app.view = Some(view);

        let body = Rect::new(0, 0, 100, 20);
        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        for side in TabSide::ALL.iter().copied() {
            for style in TabStyle::ALL.iter().copied() {
                for open in [false, true] {
                    if open && side == TabSide::Top {
                        continue;
                    }
                    app.settings.tab_side = side;
                    app.settings.tabs = style;
                    app.rail_hover = open;
                    let (main, tabs) = app.split_body(body);
                    let tabs = tabs.expect("room for the strip");
                    match side {
                        TabSide::Top => assert_eq!(tabs.height, style.rows(false) - 1),
                        _ => {
                            let width = if open { MINIMAL_SIDE_WIDTH } else { RAIL_WIDTH };
                            assert_eq!(tabs.width, width);
                            assert_eq!(main.width, 100 - RAIL_WIDTH, "the session keeps its size");
                        }
                    }
                    terminal
                        .draw(|frame| {
                            render_rows(
                                app.view.as_ref().unwrap().shown(),
                                main,
                                frame.buffer_mut(),
                                None,
                            );
                            app.draw_tabs(frame, tabs);
                        })
                        .unwrap();
                    let buffer = terminal.backend().buffer().clone();
                    let open_name = if open { "-open" } else { "" };
                    snapshot(
                        &buffer,
                        &format!("minimal-tabs-{}-{}{open_name}", side.name(), style.name()),
                    );
                    let at = |x: u16, y: u16| buffer[(x, y)].symbol().to_string();
                    let text =
                        |r: Rect, y: u16| (r.x..r.right()).map(|x| at(x, y)).collect::<String>();
                    let strip: String = (tabs.y..tabs.bottom())
                        .map(|y| text(tabs, y) + "\n")
                        .collect();
                    let what = format!("{side:?} {style:?} open={open}\n{strip}");
                    let layout = app.tab_layout(tabs);
                    let rects: Vec<Rect> = layout.tabs.iter().map(|&(_, r)| r).collect();
                    assert_eq!(rects.len(), 3, "{what}");
                    if side != TabSide::Top {
                        assert_eq!(rects[1].y, rects[0].y + 1, "back to back: {what}");
                    }
                    let name_row = |r: Rect| {
                        if style == TabStyle::Folder && side == TabSide::Top {
                            r.y + 1
                        } else {
                            r.y
                        }
                    };
                    let third = text(rects[2], name_row(rects[2]));
                    if side == TabSide::Top || open {
                        assert!(third.contains("3 ● proj3"), "{what}");
                        assert!(strip.contains("⌂"), "{what}");
                    } else {
                        assert!(third.contains("3 ●") && !strip.contains("proj"), "{what}");
                        assert!(strip.contains("●1"), "home says one needs you: {what}");
                    }
                    for gone in ["codex", "claude", "needs input", "working", "fish"] {
                        assert!(!strip.contains(gone), "{gone}: {what}");
                    }
                    assert_eq!(
                        app.tab_hit(tabs, rects[2].x + 2, name_row(rects[2])),
                        Some(TabHit::Session(3)),
                        "{what}"
                    );
                }
            }
        }

        // The mouse on the rail opens it, and off it shuts it.
        app.settings.tab_side = TabSide::Left;
        app.rail_hover = false;
        app.fixed_size = Some(Size {
            cols: 100,
            rows: 20,
        });
        let motion = |x, y| Mouse {
            kind: MouseKind::Other,
            code: 35,
            x,
            y,
            release: false,
        };
        app.on_mouse(motion(2, 5)).await;
        assert!(app.rail_hover && app.rail_open());
        app.on_mouse(motion(12, 5)).await;
        assert!(app.rail_hover, "still on the open rail");
        app.on_mouse(motion(40, 5)).await;
        assert!(!app.rail_open());
        // Tab mode leaves it shut: it no longer moves along the tabs.
        app.tab_mode = true;
        assert!(!app.rail_open());

        app.tab_keys(b"m").await;
        assert!(!app.settings.minimal_tabs);
        assert!(app.tab_mode, "still in tab mode");
        let saved = std::fs::read_to_string(dir.join("settings.toml")).unwrap();
        assert!(saved.contains("tab_detail = \"full\""), "{saved}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Tabs in a column on either side: the session beside it, each tab two rows
    /// with one between, the rule on the edge toward the session thick along the
    /// attached tab, and clicks finding the tab they land on.
    #[tokio::test]
    async fn tabs_stand_in_a_column_on_either_side() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-side-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        app.sessions = (1..=3)
            .map(|id| {
                let mut s = info(id);
                s.name = format!("proj{id}");
                s.command = vec!["/usr/bin/fish".into()];
                s
            })
            .collect();
        app.sessions[1].status.agent = "claude".into();
        app.sessions[1].status.state = AgentState::Working;
        app.sessions[2].status.agent = "codex".into();
        app.sessions[2].status.state = AgentState::NeedsInput;
        app.queue = vec![queued(3)];
        let mut view = Attached::new(2, "proj2".into(), None);
        view.apply(update(true, vec![row(0, "inside session 2")]));
        app.view = Some(view);

        let body = Rect::new(0, 0, 100, 20);
        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        for (side, style) in [
            (TabSide::Left, TabStyle::Underline),
            (TabSide::Right, TabStyle::Underline),
            (TabSide::Left, TabStyle::Cards),
            (TabSide::Right, TabStyle::Cards),
        ] {
            app.settings.tab_side = side;
            app.settings.tabs = style;
            let (main, tabs) = app.split_body(body);
            let tabs = tabs.expect("wide enough for a column");
            assert_eq!(
                (tabs.width, tabs.height, main.width),
                (SIDE_WIDTH, 20, 100 - SIDE_WIDTH)
            );
            assert_eq!(main.x, if side == TabSide::Left { SIDE_WIDTH } else { 0 });
            terminal
                .draw(|frame| {
                    render_rows(
                        app.view.as_ref().unwrap().shown(),
                        main,
                        frame.buffer_mut(),
                        None,
                    );
                    app.draw_tabs(frame, tabs);
                })
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            snapshot(&buffer, &format!("tabs-{}-{}", side.name(), style.name()));
            let at = |x: u16, y: u16| buffer[(x, y)].symbol().to_string();
            let text = |r: Rect, y: u16| (r.x..r.right()).map(|x| at(x, y)).collect::<String>();

            let layout = app.tab_layout(tabs);
            assert!(text(layout.home, 0).contains("home"), "{side:?}");
            let rects: Vec<Rect> = layout.tabs.iter().map(|&(_, r)| r).collect();
            assert_eq!(rects.len(), 3);
            assert_eq!(rects[1].y, rects[0].y + 3, "two rows and a gap");
            assert!(text(rects[1], rects[1].y).contains("2 proj2"));
            assert!(text(rects[2], rects[2].y + 1).contains("codex · ● asks"));
            assert!(
                text(main, main.y).starts_with("inside session 2"),
                "{side:?} {style:?}"
            );
            if style == TabStyle::Underline {
                let rule_x = if side == TabSide::Left {
                    tabs.right() - 1
                } else {
                    tabs.x
                };
                assert_eq!(at(rule_x, rects[1].y), "┃", "{side:?}: attached tab marked");
                assert_eq!(at(rule_x, rects[0].y), "│", "{side:?}: others not");
            }
            assert_eq!(
                app.tab_hit(tabs, rects[2].x + 3, rects[2].y + 1),
                Some(TabHit::Session(3))
            );
            assert_eq!(
                app.tab_hit(tabs, layout.plus.x + 1, layout.plus.y),
                Some(TabHit::New)
            );
            assert_eq!(app.tab_hit(tabs, layout.home.x + 1, 0), Some(TabHit::Home));
        }

        // Too narrow for a column: the session gets the whole width.
        app.settings.tab_side = TabSide::Left;
        assert!(app.split_body(Rect::new(0, 0, 60, 20)).1.is_none());
        assert!(
            app.split_body(Rect::new(0, 0, 100, 8)).1.is_none(),
            "too short"
        );

        // A short column slides to keep the attached tab in view.
        app.sessions = (1..=12).map(info).collect();
        app.view = Some(Attached::new(11, "eleven".into(), None));
        let layout = app.tab_layout(Rect::new(0, 0, SIDE_WIDTH, 16));
        assert!(layout.more_before.is_some());
        assert!(layout.tabs.iter().any(|&(i, _)| i == 10));
        for &(_, r) in &layout.tabs {
            assert!(r.bottom() <= layout.plus.y, "tabs overlap the +");
        }
        assert!(layout.plus.bottom() <= 16);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The settings panel: arrows change the setting under the cursor, Esc closes.
    #[tokio::test]
    async fn settings_panel_changes_what_it_shows() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        // Short enough that the panel shows the whole settings path: macOS's temp dir
        // alone is about 50 bytes.
        let base = if cfg!(target_os = "macos") {
            PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        };
        let dir = base.join(format!("valkyrie-tui-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        // Saves go to a throwaway file, not this machine's.
        app.settings_file = dir.join("valkyrie/settings.toml");
        app.on_home_key(HomeKey::Settings).await;
        assert_eq!(app.settings_cursor, Some(0));
        // Down three times to "Tabs on", right: left. Mouse reports (SGR, and legacy with a
        // space and `l` for bytes) and pasted text are not keys.
        app.on_input(b"jjj\x1b[C\x1b[<0;5;5M\x1b[M lj\x1b[200~ll,q\x1b[201~".to_vec())
            .await;
        assert_eq!(app.settings.tab_side, TabSide::Left);
        assert_eq!(app.settings.theme.name, "dracula");
        let saved = std::fs::read_to_string(dir.join("valkyrie/settings.toml")).unwrap();
        assert!(saved.contains("tab_side = \"left\""), "{saved}");

        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        terminal.draw(|frame| app.draw_settings(frame, 3)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        snapshot(&buffer, "settings");
        let screen: String = (0..24)
            .map(|y| {
                (0..100)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect();
        assert!(
            screen.contains("Settings") && screen.contains("‹ left ›"),
            "{screen}"
        );
        assert!(screen.contains("settings.toml"), "{screen}");

        app.on_input(b"\x1b".to_vec()).await;
        assert_eq!(app.settings_cursor, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Backlog #317: Context and Web server are the daemon's settings, read on its
    /// machine. Over `--remote` that's another machine, so the panel asks the
    /// daemon to change them and leaves this machine's file alone.
    #[tokio::test]
    async fn the_daemons_settings_go_to_the_daemon_not_this_machines_file() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-317-{}", std::process::id()));
        let (mut app, sent) = answering_app(&dir, Vec::new()).await;
        let file = dir.join("valkyrie/settings.toml");
        app.settings_file = file.clone();
        let row = |f: Field| Field::ALL.iter().position(|&x| x == f).unwrap();
        app.on_home_key(HomeKey::Settings).await;
        app.on_input(b"j".repeat(row(Field::Context))).await;
        app.on_input(b"l".to_vec()).await;
        assert!(
            !app.settings.context,
            "the panel shows what the daemon said"
        );
        let down = row(Field::WebServer) - row(Field::Context);
        app.on_input(b"j".repeat(down)).await;
        app.on_input(b" ".to_vec()).await;
        assert!(!app.settings.web_server);
        // Backlog #377: Auto-update is the daemon's too, and says what it's doing.
        app.on_input(b"j".repeat(row(Field::FollowMain) - row(Field::WebServer)))
            .await;
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        terminal
            .draw(|frame| app.draw_settings(frame, row(Field::FollowMain)))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let screen: String = (0..30)
            .flat_map(|y| (0..100).map(move |x| (x, y)))
            .map(|(x, y)| buffer[(x, y)].symbol().to_string())
            .collect();
        assert!(screen.contains("on main abc1234"), "{screen}");
        // Backlog #622: nor do lost notifications wait for you to open the page.
        assert!(screen.contains("pushes refused"), "{screen}");
        app.on_input(b"l".to_vec()).await;
        assert!(app.settings.follow_main);
        // Backlog #571: so are the reviews of pieces.
        app.on_input(b"j".to_vec()).await;
        // Backlog #634: they cost quota, which the panel says before you turn them on.
        terminal
            .draw(|frame| app.draw_settings(frame, row(Field::PieceReviews)))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let screen: String = (0..30)
            .flat_map(|y| (0..100).map(move |x| (x, y)))
            .map(|(x, y)| buffer[(x, y)].symbol().to_string())
            .collect();
        assert!(screen.contains("uses more quota"), "{screen}");
        app.on_input(b"l".to_vec()).await;
        assert!(app.settings.piece_reviews);
        let asked: Vec<serde_json::Value> = sent
            .lock()
            .unwrap()
            .iter()
            .map(|m| serde_json::to_value(m).unwrap())
            .collect();
        assert!(
            asked
                .iter()
                .any(|m| m["t"] == "context" && m["on"] == false),
            "{asked:?}"
        );
        assert!(
            asked
                .iter()
                .any(|m| m["t"] == "web_server_config" && m["on"] == false),
            "{asked:?}"
        );
        assert!(
            asked
                .iter()
                .any(|m| m["t"] == "follow_main" && m["on"] == true),
            "{asked:?}"
        );
        let saved = std::fs::read_to_string(&file).unwrap_or_default();
        assert!(
            !saved.contains("context")
                && !saved.contains("web_server")
                && !saved.contains("follow_main")
                && !saved.contains("piece_reviews"),
            "wrote the daemon's settings here: {saved}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_web_server_row_opens_its_page_and_esc_comes_back() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-web-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        // A daemon that never answers: the page says so and still closes.
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        app.settings_file = dir.join("valkyrie/settings.toml");
        app.on_home_key(HomeKey::Settings).await;
        let row = Field::ALL
            .iter()
            .position(|&f| f == Field::WebServer)
            .unwrap();
        app.on_input(b"j".repeat(row)).await;
        app.on_input(b"\r".to_vec()).await;
        assert_eq!(app.settings_cursor, None);
        let page = app
            .web_page
            .as_ref()
            .expect("Enter opens the web server page");
        assert_eq!(page.error.as_deref(), Some("the daemon didn't answer"));
        // Enter didn't flip the setting, as it does on the other rows.
        assert!(app.settings.web_server);

        app.web_page
            .as_mut()
            .unwrap()
            .loaded(Ok(valkyrie_proto::WebServerState {
                on: true,
                listen: "0.0.0.0:8790".into(),
                url: None,
                default_url: "https://thor.tail1.ts.net".into(),
                run: valkyrie_proto::WebRun::Taken,
                host: Default::default(),
                push_refused: Vec::new(),
            }));
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| {
                app.web_page
                    .as_ref()
                    .unwrap()
                    .draw(frame, app.settings.theme)
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        snapshot(&buffer, "web-server");
        let screen: String = (0..24)
            .map(|y| (0..80).map(|x| buffer[(x, y)].symbol()).collect::<String>() + "\n")
            .collect();
        for want in [
            "Web server",
            "port taken",
            "‹ on ›",
            "all interfaces",
            "https://thor.tail1.ts.net (default)",
            "can try to pair",
        ] {
            assert!(screen.contains(want), "{want}: {screen}");
        }

        app.on_input(b"\x1b".to_vec()).await;
        assert!(app.web_page.is_none());
        assert_eq!(app.settings_cursor, Some(row));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn the_connections_row_opens_its_page_and_esc_comes_back() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use valkyrie_proto::{HostAnswer, HostProbe};
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-conn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        // A daemon that never answers: the page says so and still closes.
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        app.settings_file = dir.join("valkyrie/settings.toml");
        app.on_home_key(HomeKey::Settings).await;
        let row = Field::ALL
            .iter()
            .position(|&f| f == Field::Connections)
            .unwrap();
        app.on_input(b"j".repeat(row)).await;
        app.on_input(b"\r".to_vec()).await;
        assert_eq!(app.settings_cursor, None);
        let page = app
            .conn_page
            .as_mut()
            .expect("Enter opens the connections page");
        assert_eq!(page.error.as_deref(), Some("the daemon didn't answer"));

        page.web_url = Some("https://thor.tail1.ts.net".into());
        page.listed(Ok(vec!["box".into(), "laptop:7900".into()]));
        page.probed(
            vec![
                HostProbe {
                    entry: "box".into(),
                    answer: HostAnswer::Hello {
                        version: "0.9.1".into(),
                        protocol: valkyrie_proto::PROTOCOL,
                    },
                    pushes: true,
                },
                HostProbe {
                    entry: "laptop:7900".into(),
                    answer: HostAnswer::Hello {
                        version: "0.8.0".into(),
                        protocol: valkyrie_proto::PROTOCOL - 1,
                    },
                    pushes: false,
                },
            ],
            now_ms(),
        );
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| {
                app.conn_page
                    .as_ref()
                    .unwrap()
                    .draw(frame, app.settings.theme, now_ms())
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let screen: String = (0..24)
            .map(|y| (0..80).map(|x| buffer[(x, y)].symbol()).collect::<String>() + "\n")
            .collect();
        for want in [
            "Connections",
            "This machine",
            "box",
            "reachable",
            "0.9.1 · seen <1m ago · pushes through home",
            "valk --remote box",
            "laptop :7900",
            "outdated",
            "upgrade one of them",
            "no pushes from it yet",
            "https://thor.tail1.ts.net",
            "open",
        ] {
            assert!(screen.contains(want), "{want}: {screen}");
        }

        app.on_input(b"\x1b".to_vec()).await;
        assert!(app.conn_page.is_none());
        assert_eq!(app.settings_cursor, Some(row));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn tab_strip_slides_to_the_cursor() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-slide-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        // Not whatever this machine's settings.toml says.
        app.settings = Settings::default();
        app.sessions = (1..=20).map(info).collect();
        let area = Rect::new(0, 0, 80, 2);
        let layout = app.tab_layout(area);
        assert_eq!(layout.tabs[0].0, 0);
        assert!(layout.more_after.is_some() && layout.more_before.is_none());
        app.view = Some(Attached::new(18, "proj18".into(), None));
        let layout = app.tab_layout(area);
        assert!(layout.tabs.iter().any(|(i, _)| *i == 17));
        assert!(layout.more_before.is_some());
        assert!(layout.plus.right() <= area.right());
        for (_, r) in &layout.tabs {
            assert!(r.right() <= layout.plus.x, "tabs overlap the +");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Marks for tabs the strip left off say how many, and show a `●` when one
    /// of them waits on you; a click on one finds a session (backlog #420).
    #[tokio::test]
    async fn overflow_marks_count_and_flag_hidden_tabs_that_need_you() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-marks-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.sessions = (1..=20).map(info).collect();
        app.view = Some(Attached::new(1, "proj1".into(), None));
        let area = Rect::new(0, 0, 80, 2);
        let layout = app.tab_layout(area);
        let after = layout.hidden_after;
        assert!(layout.hidden_before.count == 0 && layout.more_before.is_none());
        assert_eq!(after.count, 20 - layout.tabs.len());
        assert!(!after.needs);
        // One's finished turn waits on you (backlog #757), then another asks.
        app.sessions[18].stand = Some(Stand::NeedsYou);
        assert!(app.tab_layout(area).hidden_after.needs);
        app.sessions[18].stand = None;
        app.queue = vec![queued(19)];
        let layout = app.tab_layout(area);
        assert!(layout.hidden_after.needs);
        let mark = layout.more_after.unwrap();
        assert!(mark.right() <= layout.plus.x, "{mark:?} {:?}", layout.plus);
        for (_, r) in &layout.tabs {
            assert!(r.right() <= mark.x, "a tab under the mark");
        }
        let mut terminal = Terminal::new(TestBackend::new(80, 2)).unwrap();
        terminal.draw(|frame| app.draw_tabs(frame, area)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let text: String = (mark.x..mark.right())
            .map(|x| buf[(x, 0)].symbol())
            .collect();
        assert_eq!(text, format!("●{}›", after.count));
        assert_eq!(buf[(mark.x, 0)].fg, app.settings.theme.needs);
        assert_eq!(app.tab_hit(area, mark.x, 0), Some(TabHit::More));
        // Attached at the far end: the count is on the left now.
        app.view = Some(Attached::new(20, "proj20".into(), None));
        let layout = app.tab_layout(area);
        assert_eq!(layout.hidden_before.count, layout.tabs[0].0);
        assert!(layout.hidden_before.needs || layout.tabs.iter().any(|(i, _)| *i == 18));
        // In a column too, and on the shut rail.
        for (side, minimal) in [(TabSide::Left, false), (TabSide::Left, true)] {
            app.settings.tab_side = side;
            app.settings.minimal_tabs = minimal;
            app.view = Some(Attached::new(1, "proj1".into(), None));
            let strip = Rect::new(0, 0, if minimal { RAIL_WIDTH } else { SIDE_WIDTH }, 12);
            let layout = app.tab_layout(strip);
            assert!(layout.hidden_after.count > 0 && layout.hidden_after.needs);
            let mut terminal = Terminal::new(TestBackend::new(strip.width, 12)).unwrap();
            terminal.draw(|frame| app.draw_tabs(frame, strip)).unwrap();
            let buf = terminal.backend().buffer().clone();
            let r = layout.more_after.unwrap();
            let text: String = (r.x..r.right()).map(|x| buf[(x, r.y)].symbol()).collect();
            let count = layout.hidden_after.count;
            if minimal {
                assert_eq!(text.trim_end(), format!(" ▼●{count}"));
            } else {
                assert!(text.contains(&format!("▼ ●{count} more")), "{text:?}");
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Alt-/ finds a session: every one in tab order, the attached one picked;
    /// typing narrows them, the arrows move, Enter attaches, Esc goes back. A
    /// dialog: it takes every key, and the footer is its own (backlog #420).
    #[tokio::test]
    async fn find_a_session_filters_and_attaches() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-find-{}", std::process::id()));
        let named = |id, name: &str, cwd: &str| SessionInfo {
            name: name.into(),
            cwd: cwd.into(),
            ..info(id)
        };
        let sessions = vec![
            named(1, "login", "/r/api"),
            named(2, "styles", "/r/web"),
            named(3, "deploy", "/r/infra"),
            named(4, "signup", "/r/api"),
        ];
        let (mut app, _sent) = answering_app(&dir, sessions).await;
        app.view = Some(Attached::new(2, "styles".into(), None));

        app.on_input(b"\x1b/".to_vec()).await;
        let sw = app.switcher.as_ref().expect("open");
        assert_eq!(sw.cursor, 1, "on the attached session");
        let names = |app: &App| -> Vec<String> {
            app.switcher_shown()
                .iter()
                .map(|s| s.name.clone())
                .collect()
        };
        assert_eq!(names(&app), ["login", "styles", "deploy", "signup"]);
        // Letters type, so j and k are text here; nothing reaches the session.
        app.on_input(b"api".to_vec()).await;
        assert_eq!(names(&app), ["login", "signup"]);
        assert_eq!(app.switcher.as_ref().unwrap().cursor, 0);

        for (cols, rows) in [(80, 24), (100, 30), (140, 40)] {
            let mut terminal = Terminal::new(TestBackend::new(cols, rows)).unwrap();
            terminal.draw(|frame| app.draw_switcher(frame)).unwrap();
            let buf = terminal.backend().buffer().clone();
            let lines: Vec<String> = (0..rows)
                .map(|y| (0..cols).map(|x| buf[(x, y)].symbol()).collect())
                .collect();
            let screen = lines.join("\n");
            assert!(screen.contains("find a session"), "{screen}");
            assert!(screen.contains("2 of 4"), "{screen}");
            assert!(screen.contains("› api"), "{screen}");
            assert!(screen.contains("signup") && !screen.contains("styles"));
            let footer = &lines[rows as usize - 1];
            assert!(footer.contains("↩ attach") && footer.contains("esc back"));
            for line in &lines {
                assert!(line.width() <= cols as usize);
            }
        }

        app.on_input(b"\x1b[B\r".to_vec()).await;
        assert!(app.switcher.is_none());
        assert_eq!(app.view.as_ref().map(|v| v.id), Some(4));

        // Esc goes back where you were; so does the key again.
        app.on_input(b"\x1b/".to_vec()).await;
        app.on_input(b"\x1b".to_vec()).await;
        assert!(app.switcher.is_none());
        app.on_keys(vec![TABS_KEY, b'/']).await;
        assert!(
            app.switcher.is_some() && !app.tab_mode,
            "^\\ / opens it too"
        );
        app.on_input(b"\x1b/".to_vec()).await;
        assert!(app.switcher.is_none());
        assert_eq!(app.view.as_ref().map(|v| v.id), Some(4));

        // Nothing matches: Enter just closes.
        app.on_input(b"\x1b/zzz\r".to_vec()).await;
        assert!(app.switcher.is_none());
        assert_eq!(app.view.as_ref().map(|v| v.id), Some(4));

        // From home too.
        app.detach().await;
        app.on_input(b"\x1b/deploy\r".to_vec()).await;
        assert_eq!(app.view.as_ref().map(|v| v.id), Some(3));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A long skill's text is a preview, not a gate: `a` takes it unread, and
    /// the wheel scrolls it in the review overlay.
    #[tokio::test]
    async fn a_long_skill_scrolls_by_wheel_and_is_not_gated() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir =
            std::env::temp_dir().join(format!("valkyrie-tui-skill-wheel-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        let mut skill = proposed("/r/api", 1, "Cut a release");
        skill.kind = valkyrie_proto::DecisionKind::Skill;
        skill.body = (1..=40).map(|i| format!("{i}. step {i}\n")).collect();
        app.proposals = vec![skill];
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        let mut draw = |app: &App| {
            terminal
                .draw(|frame| app.draw_reviews(frame, frame.area(), 0))
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<String>>()
                .join("\n")
        };
        assert!(draw(&app).contains("1. step 1"));
        // Unread, and `a` is not blocked: the first answer is the daemon's, not a gate's.
        // The fake daemon never answers, so reaching it (timing out) is the proof.
        let asked = tokio::time::timeout(
            std::time::Duration::from_millis(300),
            app.review_at(0, true),
        )
        .await;
        assert!(
            asked.is_err(),
            "refused before asking the daemon: {asked:?}"
        );
        // The wheel over the review overlay's text (the home screen's is tested
        // with the home mouse).
        let over = app.proposal_scroll.get().area;
        let wheel = |y: u16| format!("\x1b[<65;{};{}M", over.x + 2, y + 1).into_bytes();
        app.view = Some(Attached::new(1, "p".into(), None));
        app.reviewing = Some(0);
        for _ in 0..20 {
            app.on_input(wheel(over.y + 1)).await;
            draw(&app);
        }
        assert!(draw(&app).contains("40. step 40"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What the home screen says, while attached: a peek at the tab under the
    /// strip's cursor, the decisions to review over the session, and what a ping
    /// is about.
    #[tokio::test]
    async fn a_session_shows_what_the_home_screen_would() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-peek-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.sessions = (1..=2)
            .map(|id| {
                let mut s = info(id);
                s.name = format!("proj{id}");
                s
            })
            .collect();
        app.sessions[0].status.agent = "claude".into();
        app.sessions[0].status.state = AgentState::ReviewReady;
        app.sessions[0].status.summary = Some("Fixed the login\nredirect".into());
        app.preview = Some((1, "cargo test\nall 41 passed\n\n".into()));
        app.proposals = vec![
            proposed("/r/api", 1, "Use pnpm"),
            proposed("/r/api", 2, "Never pkill by pattern"),
        ];
        app.proposals[1].body = "It killed tool shells.".into();
        let mut view = Attached::new(2, "proj2".into(), None);
        view.apply(update(true, vec![row(0, "inside session 2")]));
        app.view = Some(view);

        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
        let draw = |app: &App, terminal: &mut Terminal<TestBackend>| {
            terminal
                .draw(|frame| {
                    let [body, bar] =
                        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                            .areas(frame.area());
                    let (main, tabs) = app.split_body(body);
                    let view = app.view.as_ref().unwrap();
                    render_rows(view.shown(), main, frame.buffer_mut(), None);
                    app.draw_tabs(frame, tabs.unwrap());
                    if let Some(session) = app.peeked() {
                        app.draw_peek(frame, main, tabs, session);
                    }
                    if let Some(cursor) = app.reviewing {
                        app.draw_reviews(frame, main, cursor);
                    }
                    let line = attached_bar(
                        view,
                        "",
                        app.bar_panes(view.id),
                        BarMode::Session,
                        app.proposals.len(),
                        bar.width,
                        app.settings.theme,
                        &app.settings.keys,
                    )
                    .line;
                    frame.render_widget(Paragraph::new(line), bar);
                })
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<String>>()
        };

        // The bar says decisions wait, though home is out of sight.
        let lines = draw(&app, &mut terminal);
        assert!(lines[23].contains("● 2 need you"), "{}", lines[23]);
        assert!(!lines.join("\n").contains("all 41 passed"));

        // The mouse resting on another tab peeks at it: its state, its summary and
        // the bottom of its screen, and what a click does. Not at once, so a quick
        // click doesn't flash one.
        app.fixed_size = Some(Size {
            cols: 120,
            rows: 23,
        });
        let tabs = app.tabs_area().unwrap();
        let (_, first) = app.tab_layout(tabs).tabs[0];
        let motion = |x, y| Mouse {
            kind: MouseKind::Other,
            code: 35,
            x,
            y,
            release: false,
        };
        let rested = |app: &mut App| {
            app.hover_tab = app.hover_tab.map(|(i, at)| (i, at - HOVER_DELAY));
        };
        app.on_mouse(motion(first.x + 2, first.y)).await;
        assert!(app.peeked().is_none() && app.peek_due().is_some());
        // Moving along the same tab doesn't start the wait over.
        let since = app.hover_tab;
        app.on_mouse(motion(first.x + 3, first.y)).await;
        assert_eq!(app.hover_tab, since);
        rested(&mut app);
        assert_eq!(app.peeked().map(|s| s.id), Some(1));
        assert!(app.peek_due().is_none());
        let screen = draw(&app, &mut terminal).join("\n");
        assert!(screen.contains("proj1 #1"), "{screen}");
        assert!(screen.contains("Fixed the login"), "{screen}");
        assert!(screen.contains("all 41 passed"), "{screen}");
        assert!(screen.contains("click switch"), "{screen}");
        // Its own tab peeks at nothing: you're looking at it.
        let (_, own) = app.tab_layout(tabs).tabs[1];
        app.on_mouse(motion(own.x + 2, own.y)).await;
        rested(&mut app);
        assert!(app.peeked().is_none());
        // Off the strip it closes, and so does a key.
        app.on_mouse(motion(first.x + 2, first.y)).await;
        rested(&mut app);
        app.on_mouse(motion(first.x + 2, 15)).await;
        assert!(app.peeked().is_none());
        app.on_mouse(motion(first.x + 2, first.y)).await;
        rested(&mut app);
        assert!(app.peeked().is_some());
        app.on_input(b"x".to_vec()).await;
        assert!(app.peeked().is_none());

        // The bar's chips click as their keys press.
        let click = |x| Mouse {
            kind: MouseKind::Press,
            code: 0,
            x,
            y: 23,
            release: false,
        };
        let chip = |app: &App, want: BarClick| {
            let bar = app.bar(app.view.as_ref().unwrap());
            let lead = bar
                .line
                .spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>();
            assert!(lead.contains("need you   ^\\ ? keys"), "{lead}");
            bar.clicks
                .iter()
                .find(|c| c.2 == want)
                .map(|c| c.0 + 1)
                .unwrap()
        };
        app.on_mouse(click(chip(&app, BarClick::Help))).await;
        assert!(app.help);
        app.on_input(b"\x1b".to_vec()).await;
        app.on_mouse(click(0)).await;
        assert_eq!(
            (app.reviewing, app.tab_mode),
            (None, false),
            "the name isn't a chip"
        );

        // `d` in tab mode lists the decisions over the session, the first one open.
        app.on_keys(vec![TABS_KEY, b'd']).await;
        assert_eq!((app.tab_mode, app.reviewing), (false, Some(0)));
        let screen = draw(&app, &mut terminal).join("\n");
        assert!(screen.contains("decisions to review"), "{screen}");
        assert!(
            screen.contains("Use pnpm") && screen.contains("Never pkill"),
            "{screen}"
        );
        assert!(!screen.contains("It killed tool shells"), "{screen}");
        app.on_keys(b"jjj".to_vec()).await;
        assert_eq!(app.reviewing, Some(1), "stops at the last");
        let screen = draw(&app, &mut terminal).join("\n");
        assert!(screen.contains("It killed tool shells"), "{screen}");
        // Esc goes back to the session; what follows goes to the program.
        app.on_keys(b"\x1b".to_vec()).await;
        assert_eq!(app.reviewing, None);

        // Reviewed away: the cursor stays in the list, and the last one closes it.
        app.reviewing = Some(1);
        app.on_push(ServerMsg::Proposals {
            items: vec![proposed("/r/api", 1, "Use pnpm")],
        })
        .unwrap();
        assert_eq!(app.reviewing, Some(0));
        app.on_push(ServerMsg::Proposals { items: vec![] }).unwrap();
        assert_eq!(app.reviewing, None);
        // With none, `d` says so rather than opening an empty list.
        app.on_keys(vec![TABS_KEY, b'd']).await;
        assert_eq!(app.reviewing, None);
        assert!(app.view.as_ref().unwrap().notice.is_some());

        // A ping says what the session finished, on one line, and short.
        let ping = Ping {
            kind: Kind::Done,
            session: Some(1),
            text: "proj1 finished".into(),
            sound: false,
            proposal: None,
        };
        let toast: String = toast_spans(&ping, app.toast_summary(&ping), app.settings.theme)
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(toast, " ● proj1 finished  Fixed the login redirect  ");
        app.sessions[0].status.summary = Some("x".repeat(200));
        let toast = toast_spans(&ping, app.toast_summary(&ping), app.settings.theme);
        assert_eq!(toast[1].content.width(), TOAST_SUMMARY_MAX + 2);

        // A `valk notify` is a toast with no session behind it, and no summary.
        app.settings.sound = false;
        app.settings.desktop = false;
        app.on_push(ServerMsg::Notice {
            text: "deploy done".into(),
            sound: Some(valkyrie_proto::NoticeSound::Request),
            disk: false,
        })
        .unwrap();
        let notice = app.toast().expect("the notice shows as a toast");
        assert_eq!((notice.kind, notice.session), (Kind::Request, None));
        assert_eq!(app.toast_summary(notice), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A tab split in two: one tab on the strip, each pane drawn in its own area
    /// with a divider between, and the mouse goes to the pane under it.
    #[tokio::test]
    async fn split_tab_draws_its_panes_and_routes_the_mouse() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-split-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        let _listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        // Not whatever this machine's settings.toml says: the two-row cards.
        app.settings = Settings::default();
        app.settings.tabs = TabStyle::Cards;
        app.fixed_size = Some(Size { cols: 81, rows: 23 });
        app.sessions = (1..=3)
            .map(|id| {
                let mut s = info(id);
                s.name = format!("proj{id}");
                s.command = vec!["/usr/bin/fish".into()];
                s
            })
            .collect();
        let mut layout = Pane::leaf(1);
        layout.split(1, 2, Side::Right);
        app.layouts = vec![layout.clone()];
        app.layout = Some(layout);
        let mut left = Attached::new(1, "proj1".into(), None);
        left.apply(update(true, vec![row(0, "left pane")]));
        let mut right = Attached::new(2, "proj2".into(), None);
        right.apply(update(true, vec![row(0, "right pane")]));
        app.view = Some(left);
        app.others = vec![right];

        assert_eq!(app.tabs(), vec![vec![0, 1], vec![2]]);
        assert_eq!(
            app.tab_session(0).map(|s| s.id),
            Some(1),
            "the focused pane"
        );
        assert_eq!(app.attached_index(), Some(0));

        let mut terminal = Terminal::new(TestBackend::new(81, 24)).unwrap();
        let mut draw = |app: &App| {
            terminal
                .draw(|frame| {
                    let [body, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                        .areas(frame.area());
                    let (main, tabs) = app.split_body(body);
                    app.draw_panes(frame, main, true);
                    app.draw_tabs(frame, tabs.unwrap());
                })
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect()
                })
                .collect::<Vec<String>>()
        };
        let lines = draw(&app);
        assert!(lines[1].contains("⊞2 fish"), "{}", lines[1]);
        assert!(
            !lines[0].contains("proj2"),
            "one tab for both panes: {}",
            lines[0]
        );
        assert!(lines[0].contains("proj3"), "{}", lines[0]);
        assert!(lines[2].starts_with("left pane"), "{}", lines[2]);
        // 80 columns of room: 40 each, the divider between.
        assert_eq!(lines[2].chars().nth(40), Some('│'));
        assert_eq!(
            &lines[2].chars().skip(41).take(10).collect::<String>(),
            "right pane"
        );
        assert_eq!(lines[22].chars().nth(40), Some('│'));

        // A click in the right pane focuses it and, the program not wanting the
        // mouse, starts a selection in its own cells.
        app.on_mouse(Mouse::at(MouseKind::Press, 45, 3)).await;
        let view = app.view.as_ref().unwrap();
        assert_eq!(view.id, 2);
        assert_eq!(view.selection.map(|s| s.anchor), Some((4, 1)));
        assert_eq!(app.mouse_owner, Some(2));
        // A drag that strays into the other pane still belongs to this one.
        app.on_mouse(Mouse::at(MouseKind::Drag, 10, 3)).await;
        assert_eq!(app.view.as_ref().unwrap().selection.unwrap().head, (0, 1));
        app.on_mouse(Mouse::at(MouseKind::Release, 10, 3)).await;
        assert_eq!(app.mouse_owner, None);
        assert_eq!(app.view.as_ref().unwrap().id, 2);

        // A program that wants the mouse gets the click; Valkyrie doesn't select.
        app.others[0].modes.mouse_click = true;
        app.others[0].modes.mouse_sgr = true;
        app.on_mouse(Mouse::at(MouseKind::Press, 3, 4)).await;
        let view = app.view.as_ref().unwrap();
        assert_eq!((view.id, view.selection), (1, None));
        app.on_mouse(Mouse::at(MouseKind::Release, 3, 4)).await;

        // A right click opens the pane menu there, even over a mouse program.
        app.on_mouse(Mouse::at(MouseKind::RightPress, 5, 6)).await;
        let menu = app.menu.expect("pane menu");
        assert_eq!(
            (menu.kind, menu.session, (menu.x, menu.y)),
            (MenuKind::Pane, 1, (5, 6))
        );
        assert_eq!(menu.items()[0], "Split right");
        let lines = draw_menu_lines(&app);
        assert!(lines.iter().any(|l| l.contains("Split down")), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("Close pane")));
        app.on_keys(b"\x1b".to_vec()).await;
        assert_eq!(app.menu, None);
        // With Ctrl held, a right click goes to a program that wants the mouse.
        let ctrl_right = Mouse {
            code: 2 | 16,
            ..Mouse::at(MouseKind::RightPress, 5, 6)
        };
        app.on_mouse(ctrl_right).await;
        assert_eq!(app.menu, None);
        // A release lost outside the window leaves pane 1 owning the mouse; the next
        // press, over pane 2, is a new gesture there.
        app.on_mouse(Mouse::at(MouseKind::Press, 3, 4)).await;
        assert_eq!(app.mouse_owner, Some(1));
        app.on_mouse(Mouse::at(MouseKind::Press, 45, 3)).await;
        assert_eq!(
            (app.mouse_owner, app.view.as_ref().unwrap().id),
            (Some(2), 2)
        );
        app.on_mouse(Mouse::at(MouseKind::Release, 45, 3)).await;
        app.focus(1);
        // Near the bottom right it stays on screen.
        app.on_mouse(Mouse::at(MouseKind::RightPress, 79, 22)).await;
        let rect = app.menu.unwrap().rect();
        assert!(rect.right() <= 81 && rect.bottom() <= 24, "{rect:?}");
        app.menu = None;

        // Dragging the divider moves it; each pane gets its new size.
        app.on_mouse(Mouse::at(MouseKind::Press, 40, 10)).await;
        assert!(app.divider_drag.is_some());
        app.on_mouse(Mouse::at(MouseKind::Drag, 20, 10)).await;
        let main = app.main_area().unwrap();
        let (panes, _) = app.pane_layout(main);
        assert_eq!((panes[0].1.width, panes[1].1.width), (20, 60));
        assert_eq!(app.pane_mut(2).unwrap().size, Size { cols: 60, rows: 21 });
        assert_eq!(app.pane_mut(1).unwrap().size, Size { cols: 20, rows: 21 });
        // The daemon's layout, still at the old ratio, doesn't undo a drag under way.
        app.sync_panes().await;
        assert_eq!(app.pane_mut(1).unwrap().size, Size { cols: 20, rows: 21 });
        app.divider_drag = None;

        // Alt-o cycles focus through the panes (the right click above focused 2).
        app.focus(1);
        app.on_keys(b"\x1bo".to_vec()).await;
        assert_eq!(app.view.as_ref().unwrap().id, 2);
        app.on_keys(b"\x1bo".to_vec()).await;
        assert_eq!(app.view.as_ref().unwrap().id, 1);
        // Tab mode leaves getting around to the direct keys.
        app.on_keys(vec![TABS_KEY, b'o', b'\x1b']).await;
        assert_eq!(app.view.as_ref().unwrap().id, 1);

        // Alt-z zooms the focused pane: drawn alone over the whole area, with all
        // its room; the other keeps its split size and runs on, hidden.
        let bar_text = |app: &App| -> String {
            let view = app.view.as_ref().unwrap();
            app.bar(view)
                .line
                .spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect()
        };
        // Zoom is ^\\'s, not a chip on the slim bar.
        assert!(!bar_text(&app).contains("zoom"), "no key chips on the bar");
        let split = app.pane_sizes();
        let hidden = app.pane_mut(2).unwrap().size;
        app.on_keys(b"\x1bz".to_vec()).await;
        assert!(app.is_zoomed());
        let full = Size { cols: 81, rows: 21 };
        assert_eq!(app.pane_mut(1).unwrap().size, full);
        assert_eq!(app.pane_mut(2).unwrap().size, hidden);
        let lines = draw(&app);
        assert!(lines[1].contains("⊡2 fish"), "{}", lines[1]);
        assert!(lines[2].starts_with("left pane"), "{}", lines[2]);
        assert!(
            lines[2..23]
                .iter()
                .all(|l| !l.contains('│') && !l.contains("right pane")),
            "{lines:?}"
        );
        assert!(
            bar_text(&app).contains("⊡ zoomed 1/2"),
            "{}",
            bar_text(&app)
        );
        // Both panes are still watched, at the sizes the daemon gets.
        assert_eq!(app.pane_ids().len(), 2);
        // A click anywhere lands in the zoomed pane.
        app.on_mouse(Mouse::at(MouseKind::Press, 60, 5)).await;
        app.on_mouse(Mouse::at(MouseKind::Release, 60, 5)).await;
        assert_eq!(app.view.as_ref().unwrap().id, 1);

        // The zoom follows Alt-o: the next pane fills the screen, the last one goes
        // back to its split size.
        app.on_keys(b"\x1bo".to_vec()).await;
        assert_eq!(app.view.as_ref().unwrap().id, 2);
        assert!(app.is_zoomed());
        assert_eq!(app.pane_mut(2).unwrap().size, full);
        assert_eq!(
            Some(app.pane_mut(1).unwrap().size),
            split.iter().find(|p| p.0 == 1).map(|p| p.1)
        );
        assert!(draw(&app)[2].starts_with("right pane"));
        assert!(bar_text(&app).contains("⊡ zoomed 2/2"));

        // Alt-z again brings the split back, as it was.
        app.on_keys(b"\x1bz".to_vec()).await;
        assert!(!app.is_zoomed());
        assert_eq!(app.pane_sizes(), split);
        let lines = draw(&app);
        assert!(lines[1].contains("⊞2 fish"), "{}", lines[1]);
        assert!(lines[2].contains("right pane"), "{}", lines[2]);

        // `z` in tab mode and the pane menu's item toggle it too.
        app.on_keys(vec![TABS_KEY, b'z']).await;
        assert!(app.is_zoomed() && !app.tab_mode);
        app.open_focused_pane_menu();
        assert_eq!(app.menu.unwrap().items()[4], "Zoom / unzoom");
        app.pick(4).await;
        assert!(!app.is_zoomed() && app.menu.is_none());

        // A tab of one pane has nothing to zoom.
        app.toggle_zoom();
        app.layout = None;
        assert!(!app.is_zoomed());
        app.zoomed = false;
        app.toggle_zoom();
        assert!(!app.zoomed);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn fit_cuts_with_an_ellipsis() {
        assert_eq!(fit("api-auth", 8), "api-auth");
        assert_eq!(fit("api-auth", 5), "api-…");
        assert_eq!(fit("日本語", 4), "日…");
    }

    #[test]
    fn applies_full_then_partial_updates() {
        let mut view = Attached::new(1, "x".into(), None);
        view.apply(update(true, vec![row(0, "a"), row(1, "b"), row(2, "c")]));
        view.apply(update(false, vec![row(1, "B"), row(9, "ignored")]));
        let texts: Vec<&str> = view.rows.iter().map(|r| r.spans[0].text.as_str()).collect();
        assert_eq!(texts, ["a", "B", "c"]);
        assert_eq!(view.cursor, Some((1, 2)));
        assert_eq!(view.shape, CursorShape::Beam);
        assert!(view.modes.bracketed_paste);
    }

    #[test]
    fn renders_spans_into_buffer() {
        let mut view = Attached::new(1, "x".into(), None);
        view.apply(update(
            true,
            vec![Row {
                y: 1,
                spans: vec![Span {
                    x: 2,
                    text: "日x".into(),
                    style: Style {
                        flags: Style::BOLD,
                        ..Style::default()
                    },
                }],
                wrapped: false,
            }],
        ));
        let area = Rect::new(0, 0, 10, 3);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        render_rows(&view.rows, area, &mut buf, None);
        assert_eq!(buf[(2, 1)].symbol(), "日");
        assert_eq!(buf[(4, 1)].symbol(), "x");
        assert!(buf[(4, 1)].modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn a_new_shell_beside_a_removed_worktree_starts_above_it() {
        let root = std::env::temp_dir().join(format!("valk-nearest-{}", std::process::id()));
        let gone = root.join("repo-feat-x/crates/a");
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(nearest_dir(&gone), Some(root.clone()));
        assert_eq!(nearest_dir(&root), Some(root.clone()));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_theme_colors_defaults_and_ansi_but_not_exact_colors() {
        let span = |x, fg| Span {
            x,
            text: "x".into(),
            style: Style {
                fg,
                ..Style::default()
            },
        };
        let rows = [Row {
            y: 0,
            spans: vec![
                span(0, Color::Default),
                span(1, Color::Indexed(1)),
                span(2, Color::Indexed(100)),
                span(3, Color::Rgb(1, 2, 3)),
            ],
            wrapped: false,
        }];
        let t = &theme::BLACKOUT;
        let area = Rect::new(0, 0, 6, 2);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        render_rows(&rows, area, &mut buf, Some(t));
        assert_eq!(buf[(0, 0)].fg, t.fg);
        assert_eq!(buf[(1, 0)].fg, t.ansi[1]);
        assert_eq!(buf[(2, 0)].fg, style::Color::Indexed(100));
        assert_eq!(buf[(3, 0)].fg, style::Color::Rgb(1, 2, 3));
        assert_eq!(buf[(0, 0)].bg, t.bg);
        assert_eq!(
            buf[(5, 1)].bg,
            t.bg,
            "blank cells take the theme's background"
        );

        let mut plain = ratatui::buffer::Buffer::empty(area);
        render_rows(&rows, area, &mut plain, None);
        assert_eq!(plain[(0, 0)].fg, style::Color::Reset);
        assert_eq!(plain[(1, 0)].fg, style::Color::Indexed(1));
    }

    /// Alt-m opens the mini terminal over a session or home and Alt-m again puts it
    /// away: while it is open the shell gets every other key, the daemon watches
    /// it beside the tab's panes, and an exited shell closes the box.
    #[tokio::test]
    async fn mini_terminal_opens_takes_keys_and_hides() {
        use std::sync::{Arc, Mutex};
        use valkyrie_proto::codec::{read_frame, write_frame};
        use valkyrie_proto::{ClientMsg, Reply};
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-minibox-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        #[cfg_attr(unix, allow(unused_mut))]
        let mut listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let seen: Arc<Mutex<Vec<ClientMsg>>> = Arc::default();
        let kept = seen.clone();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (mut rd, mut wr) = tokio::io::split(stream);
            while let Ok(Some(msg)) = read_frame::<_, ClientMsg>(&mut rd).await {
                kept.lock().unwrap().push(msg.clone());
                let answer = match msg {
                    ClientMsg::Spawn { req, .. } => ServerMsg::Ok {
                        req,
                        reply: Reply::Session {
                            info: Box::new(info(7)),
                        },
                    },
                    ClientMsg::AttachPanes { req, .. } => ServerMsg::Ok {
                        req,
                        reply: Reply::Done,
                    },
                    _ => continue,
                };
                if write_frame(&mut wr, &answer).await.is_err() {
                    break;
                }
            }
        });
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        app.fixed_size = Some(Size {
            cols: 100,
            rows: 30,
        });
        app.sessions = vec![info(2)];
        app.view = Some(Attached::new(2, "two".into(), None));
        let sent = || seen.lock().unwrap().clone();
        // The client sends from a task and the fake daemon reads from another.
        let typed = || -> Vec<Vec<u8>> {
            sent()
                .into_iter()
                .filter_map(|m| match m {
                    ClientMsg::Input { session: 7, data } => Some(data),
                    _ => None,
                })
                .collect()
        };

        app.on_keys(b"\x1bm".to_vec()).await;
        assert!(app.mini_open());
        // Hidden: spawned for the mini's size, in the session's directory.
        let spawn = sent()
            .into_iter()
            .find_map(|m| match m {
                ClientMsg::Spawn { spec, .. } => Some(spec),
                _ => None,
            })
            .expect("spawned a shell");
        assert!(spawn.hidden);
        assert_eq!(spawn.cwd, Some(PathBuf::from("/")));
        // Watched beside the attached pane.
        let panes = sent().into_iter().rev().find_map(|m| match m {
            ClientMsg::AttachPanes { panes, .. } => Some(panes),
            _ => None,
        });
        let ids: Vec<_> = panes.unwrap().iter().map(|p| p.0).collect();
        assert_eq!(ids, vec![2, 7]);

        // Keys go to the shell, Alt-m included only as the way out; the rest of the
        // read after it goes back to the session underneath.
        app.on_input(b"ls\r".to_vec()).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(typed(), vec![b"ls\r".to_vec()]);
        app.on_input(b"\x1b[<0;5;5M".to_vec()).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(typed().len(), 1, "the mouse isn't the shell's");
        app.on_input(b"x\x1bm".to_vec()).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!app.mini_open());
        assert_eq!(typed().last(), Some(&b"x".to_vec()));
        let panes = sent().into_iter().rev().find_map(|m| match m {
            ClientMsg::AttachPanes { panes, .. } => Some(panes),
            _ => None,
        });
        assert_eq!(
            panes.unwrap().iter().map(|p| p.0).collect::<Vec<_>>(),
            vec![2]
        );

        // Back again: the same shell, no second spawn.
        app.on_input(b"\x1bm".to_vec()).await;
        assert!(app.mini_open());
        let spawns = sent()
            .iter()
            .filter(|m| matches!(m, ClientMsg::Spawn { .. }))
            .count();
        assert_eq!(spawns, 1);

        // It draws as a box over the screen, with the key to put it away.
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 31)).unwrap();
        terminal.draw(|frame| app.draw_mini(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = (0..31)
            .flat_map(|y| (0..100).map(move |x| (x, y)))
            .map(|(x, y)| buffer[(x, y)].symbol())
            .collect();
        assert!(text.contains("mini terminal"), "{text}");
        assert!(text.contains("alt m puts it away"), "{text}");

        // The shell exiting closes the box and drops the shell.
        app.mini.as_mut().unwrap().pane.exited = Some(Some(0));
        app.mini_reap().await;
        assert!(!app.mini_open() && app.mini.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The box is centered, and never smaller than a usable shell when the
    /// terminal has room.
    #[test]
    fn mini_box_is_centered_and_bounded() {
        let r = mini::mini_rect(Rect::new(0, 0, 100, 30));
        assert_eq!((r.width, r.height), (80, 18));
        assert_eq!((r.x, r.y), (10, 6));
        let small = mini::mini_rect(Rect::new(0, 0, 44, 12));
        assert_eq!((small.width, small.height), (40, 10));
        let tiny = mini::mini_rect(Rect::new(0, 0, 30, 6));
        assert_eq!((tiny.width, tiny.height), (30, 6));
    }

    #[test]
    fn a_csi_ends_at_an_embedded_esc() {
        assert_eq!(next_key(b"\x1b[\x1b"), b"\x1b[");
        assert_eq!(next_key(b"\x1b[1;\x1bx"), b"\x1b[1;");
        assert_eq!(next_key(b"\x1b[Ax"), b"\x1b[A");
        assert_eq!(next_key(b"\x1b[1;"), b"\x1b[1;");
    }

    #[test]
    fn paste_changes_only_when_the_prompt_opens_or_closes() {
        assert_eq!(paste_change(true, false, false), Some('h'));
        assert_eq!(paste_change(false, true, false), Some('l'));
        assert_eq!(
            paste_change(false, true, true),
            Some('h'),
            "the program wants it"
        );
        assert_eq!(paste_change(true, true, false), None);
        assert_eq!(paste_change(false, false, true), None);
    }

    #[test]
    fn forced_modes_turn_paste_on_and_leave_the_rest() {
        let m = Modes {
            app_cursor: true,
            ..Modes::default()
        };
        let f = forced_modes(m, true);
        assert!(f.bracketed_paste && f.app_cursor);
        assert_eq!(forced_modes(m, false), m);
    }

    /// A click on a row of the home screen selects it, and a click on the selected
    /// row does what Enter does. Mouse reports used to be thrown away there (#96).
    #[tokio::test]
    async fn clicking_a_home_row_selects_it_and_a_second_click_opens_it() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-click-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.sessions = ["alpha", "bravo", "charlie"]
            .into_iter()
            .zip(1..)
            .map(|(name, id)| SessionInfo {
                name: name.into(),
                ..info(id)
            })
            .collect();
        app.queue = vec![queued(3)];
        app.proposals = vec![proposed("/r/a", 1, "one")];
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        let screen = |app: &App, terminal: &mut Terminal<TestBackend>| -> Vec<String> {
            terminal
                .draw(|frame| {
                    let [body, bar] =
                        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                            .areas(frame.area());
                    app.draw_home(frame, body, bar);
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            buffer
                .content()
                .chunks(buffer.area.width as usize)
                .map(|row| row.iter().map(|c| c.symbol()).collect())
                .collect()
        };
        let rows = screen(&app, &mut terminal);
        // The sessions list, not the queue's row for the same session.
        let y = rows.iter().rposition(|r| r.contains("bravo")).unwrap() as u16;
        let x = rows[y as usize].find("bravo").unwrap() as u16;
        let click =
            |x: u16, y: u16| format!("\x1b[<0;{};{}M\x1b[<0;{};{}m", x + 1, y + 1, x + 1, y + 1);

        assert_eq!(app.selected, 0);
        app.on_input(click(x, y).into_bytes()).await;
        assert_eq!(app.selection().0, Some(2), "the click selected bravo");
        assert_eq!(app.status, "");
        // The border and the blank space under the rows select nothing.
        let before = app.selected;
        app.on_input(click(x, 0).into_bytes()).await;
        app.on_input(click(x, 28).into_bytes()).await;
        assert_eq!(app.selected, before);
        // The decisions' one row: the first click selects it, the second is Enter,
        // which opens them to review (a session's attaches: the test after this).
        screen(&app, &mut terminal);
        let y = rows.iter().position(|r| r.contains("decision")).unwrap() as u16;
        let x = rows[y as usize].find("decision").unwrap() as u16;
        app.on_input(click(x, y).into_bytes()).await;
        assert_eq!((app.row(), app.reviewing), (Some(InboxRow::Decide), None));
        screen(&app, &mut terminal);
        app.on_input(click(x, y).into_bytes()).await;
        assert_eq!(app.reviewing, Some(0));
        // Open over home, it takes the keys: `q` closes it rather than quitting,
        // and the rows behind don't move.
        let behind = app.selected;
        app.on_input(b"k".to_vec()).await;
        assert_eq!((app.selected, app.reviewing), (behind, Some(0)));
        app.on_input(b"q".to_vec()).await;
        assert_eq!((app.reviewing, app.quit), (None, false));
        app.on_input(click(x, y).into_bytes()).await;
        assert_eq!(app.reviewing, Some(0));
        app.on_input(b"\x1b".to_vec()).await;
        assert_eq!((app.reviewing, app.quit), (None, false));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A second click on a session's row attaches it, as Enter does; back home,
    /// `x` twice closes the selected one and it leaves the list (backlog #106).
    #[tokio::test]
    async fn a_second_click_on_a_session_attaches_and_x_x_closes_one() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use valkyrie_proto::ClientMsg;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-open-{}", std::process::id()));
        let sessions = ["alpha", "bravo", "charlie"]
            .into_iter()
            .zip(9001..)
            .map(|(name, id)| SessionInfo {
                name: name.into(),
                ..info(id)
            })
            .collect();
        let (mut app, sent) = answering_app(&dir, sessions).await;
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        let mut screen = |app: &App| -> Vec<String> {
            terminal
                .draw(|frame| {
                    let [body, bar] =
                        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                            .areas(frame.area());
                    app.draw_home(frame, body, bar);
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            buffer
                .content()
                .chunks(buffer.area.width as usize)
                .map(|row| row.iter().map(|c| c.symbol()).collect())
                .collect()
        };
        let click =
            |x: u16, y: u16| format!("\x1b[<0;{};{}M\x1b[<0;{};{}m", x + 1, y + 1, x + 1, y + 1);
        let rows = screen(&app);
        let y = rows.iter().rposition(|r| r.contains("bravo")).unwrap() as u16;
        let x = rows[y as usize].find("bravo").unwrap() as u16;
        app.on_input(click(x, y).into_bytes()).await;
        assert_eq!(app.selection().0, Some(9002));
        assert!(app.view.is_none(), "the first click only selects");
        screen(&app);
        app.on_input(click(x, y).into_bytes()).await;
        assert_eq!(
            app.view.as_ref().map(|v| v.id),
            Some(9002),
            "{}",
            app.status
        );
        assert!(
            sent.lock().unwrap().iter().any(
                |m| matches!(m, ClientMsg::AttachPanes { panes, .. } if panes.len() == 1 && panes[0].0 == 9002)
            ),
            "it asked the daemon to watch bravo"
        );
        // Attached, the mouse's motion too; written where a test can read it,
        // not to the terminal running the tests (backlog #303).
        let written = term::take_written();
        assert!(
            written.contains(&format!("{}{}", mouse::CAPTURE_ON, mouse::MOTION_ON)),
            "{written:?}"
        );

        app.detach().await;
        assert!(app.view.is_none());
        screen(&app);
        assert_eq!(app.selection().0, Some(9002), "home, still on bravo");
        app.on_input(b"x".to_vec()).await;
        assert!(
            app.sessions.iter().any(|s| s.id == 9002),
            "one x only arms it"
        );
        app.on_input(b"x".to_vec()).await;
        assert!(
            sent.lock()
                .unwrap()
                .iter()
                .any(|m| matches!(m, ClientMsg::Kill { session: 9002, .. }))
        );
        let left: Vec<_> = app.sessions.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(left, ["alpha", "charlie"], "{}", app.status);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Backlog #362: a session that reads all clear closes on one `x`; one with
    /// pieces left offers to go on (`a`), to return its item (`B`), or to close
    /// anyway (`x` twice).
    #[tokio::test]
    async fn an_all_clear_session_closes_on_one_x() {
        use valkyrie_proto::{ClientMsg, Work};
        let dir =
            std::env::temp_dir().join(format!("valkyrie-tui-closeout-{}", std::process::id()));
        let idle = AgentStatus {
            state: AgentState::Idle,
            ..AgentStatus::default()
        };
        let work = |close| {
            Some(Work {
                line: "x".into(),
                close: Some(close),
                ..Work::default()
            })
        };
        let sessions = vec![
            SessionInfo {
                name: "alpha".into(),
                status: idle.clone(),
                work: work(CloseOut::Clear),
                ..info(9001)
            },
            SessionInfo {
                name: "bravo".into(),
                status: idle.clone(),
                work: work(CloseOut::Left {
                    left: vec![348, 349],
                    next: Some(348),
                    back: Some(7),
                }),
                ..info(9002)
            },
        ];
        let (mut app, sent) = answering_app(&dir, sessions).await;
        let pick = |app: &mut App, id| {
            app.selected = app
                .inbox_rows()
                .iter()
                .position(|r| *r == InboxRow::Session(id))
                .unwrap();
        };
        let footer = |app: &App| -> String { app.home_shown_keys().said() };
        let closes = |sent: &Sent, id, want| {
            sent.lock()
                .unwrap()
                .iter()
                .filter(|m| matches!(m, ClientMsg::CloseOut { session, act, .. } if *session == id && *act == want))
                .count()
        };

        pick(&mut app, 9001);
        assert!(
            footer(&app).contains("x close, all clear"),
            "{}",
            footer(&app)
        );
        app.on_input(b"x".to_vec()).await;
        assert_eq!(closes(&sent, 9001, CloseAct::Close), 1, "{}", app.status);
        assert!(app.sessions.iter().all(|s| s.id != 9001));

        pick(&mut app, 9002);
        let hints = footer(&app);
        for want in ["a continue #348", "B return to backlog", "x close anyway"] {
            assert!(hints.contains(want), "{hints}");
        }
        app.on_input(b"a".to_vec()).await;
        assert_eq!(closes(&sent, 9002, CloseAct::Continue), 1);
        // Set by hand above, the cursor doesn't follow its row through a refresh.
        pick(&mut app, 9002);
        app.on_input(b"B".to_vec()).await;
        assert_eq!(closes(&sent, 9002, CloseAct::Return), 1, "{}", app.status);
        pick(&mut app, 9002);
        app.on_input(b"x".to_vec()).await;
        assert_eq!(
            closes(&sent, 9002, CloseAct::Close),
            0,
            "one x only arms it"
        );
        app.on_input(b"x".to_vec()).await;
        assert_eq!(closes(&sent, 9002, CloseAct::Close), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What a key says on a page shows on the page, in the row over its keys,
    /// and goes with the next key (backlog #277).
    #[tokio::test]
    async fn a_pages_message_shows_over_its_keys() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-said-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        let screen = |app: &App| -> Vec<String> {
            let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
            terminal
                .draw(|f| {
                    app.memory
                        .as_ref()
                        .unwrap()
                        .draw(f, &app.proposals, app.settings.theme);
                    app.draw_said(f);
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            buffer
                .content()
                .chunks(100)
                .map(|r| r.iter().map(|c| c.symbol()).collect())
                .collect()
        };
        app.status = "said at home".into();
        app.memory = Some(memory::Page::new(memory::Tab::Decisions));
        // A key on the page: what was said before it is gone.
        app.on_input(b"j".to_vec()).await;
        assert!(!screen(&app).join("\n").contains("said at home"));
        app.say("review failed: that's for the user".into());
        let rows = screen(&app);
        assert!(
            rows[18].contains("review failed: that's for the user"),
            "the row over the keys: {rows:#?}"
        );
        assert!(rows[19].contains("? keys"), "the pointer stays: {rows:#?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Backlog #281: the mouse works on a section page. A click on a row moves
    /// the cursor there, the wheel moves it, and the strip's sections take a
    /// click from the backlog too, which used to read a click as keys.
    #[tokio::test]
    async fn the_mouse_works_on_section_pages() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-pmouse-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        let item = |id: u32| -> Item {
            serde_json::from_value(serde_json::json!({
                "id": id, "number": id, "title": format!("item {id}"), "status": "open",
                "by": "human", "project": "/r/app", "created": 0, "updated": 0,
            }))
            .unwrap()
        };
        app.on_push(ServerMsg::Items {
            items: vec![item(1), item(2), item(3)],
            launches: vec![],
        })
        .unwrap();
        let mut terminal = Terminal::new(TestBackend::new(140, 30)).unwrap();
        // As `App::draw` does at home: the strip and home, the page over them.
        let mut draw = |app: &App| -> Vec<String> {
            terminal
                .draw(|f| {
                    let [body, bar] =
                        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                            .areas(f.area());
                    app.draw_home(f, body, bar);
                    if let Some(page) = &app.backlog {
                        let rows = app.backlog_rows();
                        let t = app.settings.theme;
                        page.draw(f, &rows, &app.items, &app.sessions, 0, 0, t);
                    }
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            (0..30)
                .map(|y| (0..140).map(|x| buffer[(x, y)].symbol()).collect())
                .collect()
        };
        let find = |rows: &[String], s: &str| -> (u16, u16) {
            rows.iter()
                .enumerate()
                .find_map(|(y, r)| r.find(s).map(|i| (r[..i].chars().count() as u16, y as u16)))
                .unwrap_or_else(|| panic!("{s:?} on {rows:#?}"))
        };
        // An SGR press, as the terminal sends it (1-based).
        let click = |x: u16, y: u16| format!("\x1b[<0;{};{}M", x + 1, y + 1).into_bytes();
        let cursor = |app: &App| app.backlog.as_ref().unwrap().cursor;
        let at = |app: &App, id: u32| {
            app.backlog_rows()
                .iter()
                .position(|(_, i)| i.id == id)
                .unwrap()
        };

        app.on_input(b"gb".to_vec()).await;
        let rows = draw(&app);
        let (x, y) = find(&rows, "item 3");
        app.on_input(click(x, y)).await;
        assert_eq!(app.section(), Section::Backlog, "a click isn't keys");
        assert_eq!(cursor(&app), at(&app, 3), "the click's row is selected");

        // The wheel moves the cursor a row a notch.
        draw(&app);
        let before = cursor(&app);
        app.on_input(b"\x1b[<64;10;10M".to_vec()).await;
        assert_eq!(cursor(&app), before - 1);

        // On the selected row a click is ↩; elsewhere, the j/k that get there.
        let rows = draw(&app);
        let hits = &app.backlog.as_ref().unwrap().hits;
        let (x, y) = find(&rows, "item 3");
        assert_eq!(hits.click(x, y), Some(b"j".to_vec()));
        // The selected row, by its number at the list's left edge.
        let id = app.backlog_rows()[cursor(&app)].1.id;
        let y = rows
            .iter()
            .position(|r| r.starts_with(&format!("  #{id} ")))
            .unwrap() as u16;
        assert_eq!(hits.click(4, y), Some(b"\r".to_vec()));
        assert_eq!(hits.click(4, 0), None, "the strip is no row");

        // The strip takes a click from the backlog: no more trapped there.
        // (Inbox: another page would wait on a daemon this one never answers,
        // backlog #106.)
        let rows = draw(&app);
        let x = rows[0]
            .find("Home")
            .map(|i| rows[0][..i].chars().count() as u16);
        app.on_input(click(x.expect("Home on the strip"), 0)).await;
        assert_eq!(app.section(), Section::Inbox);
        assert!(app.backlog.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Backlog #203: at 80 columns the session's name can fill its
    /// bar, so a toast takes the row over it instead of falling off the end.
    #[tokio::test]
    async fn a_toast_over_a_narrow_session_bar_is_seen() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir =
            std::env::temp_dir().join(format!("valkyrie-tui-bar-toast-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.settings = Settings::default();
        app.sessions = vec![info(1)];
        let mut view = Attached::new(1, "proj1".into(), None);
        view.apply(update(true, vec![row(0, "inside session 1")]));
        app.view = Some(view);
        let screen = |app: &App| -> Vec<String> {
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
            terminal
                .draw(|f| {
                    let [body, bar] =
                        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                            .areas(f.area());
                    app.draw_session_bar(f, app.view.as_ref().unwrap(), body, bar);
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            buffer
                .content()
                .chunks(80)
                .map(|r| r.iter().map(|c| c.symbol()).collect())
                .collect()
        };
        let before = screen(&app);
        app.show_ping(Ping::notice("hi from another pane", None));
        let rows = screen(&app);
        assert!(
            rows[22].contains("hi from another pane"),
            "the row over the bar: {rows:#?}"
        );
        assert_eq!(rows[23], before[23], "the bar keeps its own");
        assert!(!rows[23].contains("hi from"), "{rows:#?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The composer (backlog #276): the top row, where the cursor rests at inbox
    /// zero; `n` types, letters never reach the Inbox, ↩ starts the agent in a
    /// worktree of the repository shown, ^f files it, `#` finds an item.
    #[tokio::test]
    async fn the_composer_starts_files_and_finds() {
        use std::sync::{Arc, Mutex};
        use valkyrie_proto::codec::{read_frame, write_frame};
        use valkyrie_proto::{ClientMsg, KnownRepo, Reply, RepoList};
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-compose-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        #[cfg_attr(unix, allow(unused_mut))]
        let mut listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let item = |id: u32, title: &str, project: &str, after: &[u32]| -> Item {
            serde_json::from_value(serde_json::json!({
                "id": id, "number": id, "title": title, "status": "open", "by": "human",
                "project": project, "created": id, "updated": 0, "blocked_by": after,
            }))
            .unwrap()
        };
        let items = vec![
            item(1, "Rate-limit retries in the client", "/r/app", &[]),
            item(2, "Rate-limit the public API", "/r/app", &[3]),
            item(3, "Pin the runner image", "/r/app", &[]),
        ];
        let sent: Arc<Mutex<Vec<ClientMsg>>> = Arc::default();
        let kept = sent.clone();
        let filed = item(7, "Add a --json flag", "/r/web", &[]);
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (mut rd, mut wr) = tokio::io::split(stream);
            while let Ok(Some(msg)) = read_frame::<_, ClientMsg>(&mut rd).await {
                kept.lock().unwrap().push(msg.clone());
                let answer = match msg {
                    ClientMsg::Repos { req } => ServerMsg::Ok {
                        req,
                        reply: Reply::Repos {
                            list: RepoList {
                                repos: ["/r/app", "/r/web"]
                                    .map(|p| KnownRepo {
                                        path: p.into(),
                                        label: p.into(),
                                        added: false,
                                    })
                                    .to_vec(),
                                folders: vec![],
                                hidden: vec![],
                                profiles: vec![],
                            },
                        },
                    },
                    ClientMsg::AddItem { req, .. } => ServerMsg::Ok {
                        req,
                        reply: Reply::Item {
                            item: Box::new(filed.clone()),
                            note: None,
                        },
                    },
                    // Not started here: attaching needs a real session.
                    ClientMsg::Spawn { req, .. } | ClientMsg::LaunchItem { req, .. } => {
                        ServerMsg::Err {
                            req,
                            message: "not in a test".into(),
                        }
                    }
                    _ => continue,
                };
                if write_frame(&mut wr, &answer).await.is_err() {
                    break;
                }
            }
        });
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        app.sessions = vec![info(1)];
        app.items = items;
        let took = |sent: &Arc<Mutex<Vec<ClientMsg>>>| std::mem::take(&mut *sent.lock().unwrap());

        // Inbox zero: the cursor rests on the composer, and the pane is it.
        app.restore(Anchor::Session(None));
        assert_eq!(app.row(), Some(InboxRow::Compose));
        let wide = home_screen(&app, 140).join("\n");
        for want in [
            "+ New session",
            "What's next?",
            "describe a task, or # for a backlog item",
            "Ready in the backlog",
            "s  app#1",
        ] {
            assert!(wide.contains(want), "lacks {want:?}:\n{wide}");
        }
        let keys = keysheet::said();
        let want = "/ type a task for an agent · n new shell · s start app#1";
        assert!(keys.starts_with(want), "{keys}");
        assert!(
            !wide.contains("app#2"),
            "a blocked item isn't ready:\n{wide}"
        );
        // Something waiting: the cursor starts there, and j goes on to the composer.
        app.queue = vec![queued(1)];
        app.restore(Anchor::Session(None));
        assert_eq!(app.row(), Some(InboxRow::Queue(0)));
        app.on_input(b"j".to_vec()).await;
        assert_eq!(app.row(), Some(InboxRow::Compose));
        app.queue.clear();

        // Typing: the Inbox's keys are letters now, and the footer is the
        // composer's alone.
        app.on_input(b"/".to_vec()).await;
        assert!(app.composer.typing);
        app.on_input(b"gx Add a --json flag".to_vec()).await;
        assert_eq!(app.section(), Section::Inbox, "g types");
        assert!(app.kill_armed.is_none() && !app.quit);
        app.on_input(vec![0x17, 0x17, 0x17, 0x17, 0x17]).await;
        app.on_input(b"Add a --json flag".to_vec()).await;
        let foot = home_screen(&app, 140).last().cloned().unwrap();
        assert!(
            foot.starts_with(" ↩ start  esc done")
                && keysheet::said().contains("^f file it to the backlog")
                && !foot.contains("j/k"),
            "{foot}"
        );

        // Nothing named, nothing picked: no repository (backlog #292). tab
        // steps to the first, then the next; ↩ starts the agent there, in a
        // worktree.
        assert!(
            home_screen(&app, 140)
                .join("\n")
                .contains("no repository · claude")
        );
        app.on_input(b"\t\t".to_vec()).await;
        assert!(home_screen(&app, 140).join("\n").contains("web · claude"));
        app.on_input(b"\r".to_vec()).await;
        let spawn = took(&sent)
            .into_iter()
            .find_map(|m| match m {
                ClientMsg::Spawn { spec, .. } => Some(spec),
                _ => None,
            })
            .expect("↩ spawns");
        assert_eq!(spawn.command, ["claude", "Add a --json flag"]);
        assert_eq!(spawn.cwd.as_deref(), Some(Path::new("/r/web")));
        assert_eq!(spawn.worktree.as_deref(), Some(""));
        assert!(
            app.status.starts_with("couldn't start it"),
            "{}",
            app.status
        );
        assert_eq!(
            app.composer.text, "Add a --json flag",
            "a failed start keeps it"
        );

        // ^f files it in that repository instead, a real item.
        app.on_input(vec![compose::FILE_KEY]).await;
        let added = took(&sent)
            .into_iter()
            .find_map(|m| match m {
                ClientMsg::AddItem { item, take, .. } => Some((item, take)),
                _ => None,
            })
            .expect("^f files it");
        assert_eq!(added.0.title, "Add a --json flag");
        assert_eq!(added.0.cwd.as_deref(), Some(Path::new("/r/web")));
        assert!(!added.1);
        assert_eq!(app.status, "filed web#7: Add a --json flag");
        assert!(!app.composer.typing && app.composer.text.is_empty());

        // `#`: the backlog by number or title, the ready one first and the
        // blocked one greyed; ↩ starts the picked item.
        app.on_input(b"#rate".to_vec()).await;
        let found = app.compose_found();
        assert_eq!(found.iter().map(|f| f.id).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(found[1].what, compose::Can::No("after app#3".into()));
        let screen = home_screen(&app, 140).join("\n");
        assert!(
            keysheet::said().starts_with("↩ start app#1") && screen.contains("after app#3"),
            "{screen}"
        );
        app.on_input(b"\r".to_vec()).await;
        assert!(
            took(&sent)
                .iter()
                .any(|m| matches!(m, ClientMsg::LaunchItem { id: 1, .. })),
            "↩ launches #1"
        );
        // Esc goes back to text, then hands the keys back.
        app.on_input(b"\x1b".to_vec()).await;
        assert!(app.composer.typing && app.composer.text.is_empty());
        app.on_input(b"\x1b".to_vec()).await;
        assert!(!app.composer.typing);

        // Under 100 columns, the band is in the list itself.
        app.on_input(b"/".to_vec()).await;
        app.on_input(b"fix the tests".to_vec()).await;
        let narrow = home_screen(&app, 80);
        assert_eq!(narrow[2].matches('╭').count(), 1, "one pane: {narrow:#?}");
        assert!(narrow[3].contains("nothing needs you"), "{narrow:#?}");
        assert!(narrow[5].contains("› fix the tests"), "{narrow:#?}");
        assert!(
            narrow[6].contains("web · claude"),
            "the repository picked stays: {narrow:#?}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Several lines in the composer (backlog #280): ↩ opens Start agents, a
    /// row each with its repository and agent; the footer is the dialog's; ↩
    /// starts every row in its own worktree, and one that fails stays to retry.
    #[tokio::test]
    async fn start_agents_starts_a_session_per_line() {
        use std::sync::{Arc, Mutex};
        use valkyrie_proto::codec::{read_frame, write_frame};
        use valkyrie_proto::{ClientMsg, KnownRepo, Reply, RepoList};
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-batch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let socket = dir.join("s.sock");
        valkyrie_proto::ensure_private_dir(&dir).unwrap();
        #[cfg_attr(unix, allow(unused_mut))]
        let mut listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let spawned: Arc<Mutex<Vec<SpawnSpec>>> = Arc::default();
        let kept = spawned.clone();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (mut rd, mut wr) = tokio::io::split(stream);
            let mut next = 10;
            while let Ok(Some(msg)) = read_frame::<_, ClientMsg>(&mut rd).await {
                let answer = match msg {
                    ClientMsg::Repos { req } => ServerMsg::Ok {
                        req,
                        reply: Reply::Repos {
                            list: RepoList {
                                repos: ["/r/api", "/r/web"]
                                    .map(|p| KnownRepo {
                                        path: p.into(),
                                        label: p.into(),
                                        added: false,
                                    })
                                    .to_vec(),
                                folders: vec![],
                                hidden: vec![],
                                profiles: vec![],
                            },
                        },
                    },
                    ClientMsg::List { req } => ServerMsg::Ok {
                        req,
                        reply: Reply::Sessions {
                            sessions: vec![info(1)],
                            layouts: vec![],
                        },
                    },
                    // The web repository refuses: its row stays, with why.
                    ClientMsg::Spawn { req, spec } => {
                        let web = spec.cwd.as_deref() == Some(Path::new("/r/web"));
                        kept.lock().unwrap().push(spec);
                        if web {
                            ServerMsg::Err {
                                req,
                                message: "web is busy".into(),
                            }
                        } else {
                            next += 1;
                            let mut s = info(next);
                            s.name = format!("agent-{next}");
                            ServerMsg::Ok {
                                req,
                                reply: Reply::Session { info: Box::new(s) },
                            }
                        }
                    }
                    _ => continue,
                };
                if write_frame(&mut wr, &answer).await.is_err() {
                    break;
                }
            }
        });
        let (client, _) = Client::connect(&socket).await.unwrap();
        let mut app = App::new(client, PathBuf::new());
        app.settings = Settings::default();
        app.sessions = vec![info(1)];
        app.restore(Anchor::Session(None));

        // A pasted list: the footer offers to review it, ↩ opens the dialog.
        app.on_input(b"/".to_vec()).await;
        app.on_input(
            b"\x1b[200~Add token expiry\nBadge count in web\nCache the release build\x1b[201~"
                .to_vec(),
        )
        .await;
        let foot = home_screen(&app, 120).last().cloned().unwrap();
        assert!(foot.contains("review and start 3"), "{foot}");
        app.on_input(b"\r".to_vec()).await;
        let b = app.batch.as_ref().expect("Start agents is open");
        assert_eq!(b.summary(), "3 tasks · no repository, web");
        let screen = home_screen(&app, 120);
        let text = screen.join("\n");
        assert!(
            text.contains("Start agents") && text.contains("Badge count in web"),
            "{text}"
        );
        let foot = screen.last().unwrap();
        assert!(
            foot.contains("start them all") && foot.contains("esc back") && !foot.contains("j/k"),
            "the dialog's keys alone: {foot}"
        );
        // Letters are the dialog's: `g` isn't a section, `q` doesn't quit.
        app.on_input(b"gq".to_vec()).await;
        assert!(app.batch.is_some() && !app.quit && app.section() == Section::Inbox);

        // Esc: back to the draft, typing, as it was.
        app.on_input(b"\x1b".to_vec()).await;
        assert!(app.batch.is_none() && app.composer.typing);
        assert_eq!(
            app.composer.text,
            "Add token expiry\nBadge count in web\nCache the release build"
        );

        // The third on codex, then ↩ starts all three; web refuses.
        app.on_input(b"\r".to_vec()).await;
        app.on_input(b"jj\x1b[Z\x1b[Z\x1b[Z".to_vec()).await;
        app.on_input(b"\r".to_vec()).await;
        let specs = std::mem::take(&mut *spawned.lock().unwrap());
        let got: Vec<(Vec<String>, Option<PathBuf>, Option<String>)> = specs
            .into_iter()
            .map(|s| (s.command, s.cwd, s.worktree))
            .collect();
        // A line that names no repository starts at home, no worktree (#292).
        let home = || Some(valkyrie_proto::home_dir());
        assert_eq!(
            got,
            [
                (
                    vec!["claude".into(), "Add token expiry".into()],
                    home(),
                    None
                ),
                (
                    vec!["claude".into(), "Badge count in web".into()],
                    Some("/r/web".into()),
                    Some(String::new())
                ),
                (
                    vec!["codex".into(), "Cache the release build".into()],
                    home(),
                    None
                ),
            ]
        );
        assert!(app.view.is_none(), "several: nothing attaches");
        let b = app.batch.as_ref().expect("the refused row stays");
        assert_eq!(b.rows.len(), 1);
        assert_eq!(b.rows[0].failed.as_deref(), Some("web is busy"));
        assert!(
            app.status
                .starts_with("started 2 sessions, 1 couldn't start"),
            "{}",
            app.status
        );
        assert!(
            home_screen(&app, 120)
                .join("\n")
                .contains("couldn't start: web is busy")
        );

        // tab moves it to none, after the last; ↩ starts it and the dialog
        // closes, the draft gone.
        app.on_input(b"\t\r".to_vec()).await;
        assert!(app.batch.is_none());
        assert_eq!(app.status, "started 1 session");
        assert!(app.composer.text.is_empty() && !app.composer.typing);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Renders the home screen to text lines.
    fn home_screen(app: &App, width: u16) -> Vec<String> {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let mut terminal = Terminal::new(TestBackend::new(width, 30)).unwrap();
        terminal
            .draw(|frame| {
                let [body, bar] = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)])
                    .areas(frame.area());
                app.draw_home(frame, body, bar);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        buffer
            .content()
            .chunks(buffer.area.width as usize)
            .map(|row| row.iter().map(|c| c.symbol()).collect())
            .collect()
    }

    fn press(code: u8, x: u16, y: u16) -> Vec<u8> {
        format!("\x1b[<{code};{};{}M", x + 1, y + 1).into_bytes()
    }

    /// The wheel moves the selection on the home screen, and scrolls a proposal's
    /// text when it is over the preview.
    #[tokio::test]
    async fn the_wheel_moves_the_home_selection_and_scrolls_a_proposal() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-wheel-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.sessions = (1..=3).map(info).collect();
        app.on_input(press(65, 5, 5)).await;
        assert_eq!(app.selected, 1, "wheel down moves down");
        app.on_input(press(65, 5, 5)).await;
        app.on_input(press(65, 5, 5)).await;
        app.on_input(press(65, 5, 5)).await;
        assert_eq!(app.selected, 4, "and stops at the last row");
        app.on_input(press(64, 5, 5)).await;
        assert_eq!(app.selected, 3, "wheel up moves up");

        let mut long = proposed("/r/a", 1, "long one");
        long.body = (0..80).map(|i| format!("line {i}\n")).collect();
        app.sessions.clear();
        app.proposals = vec![long];
        app.selected = 0;
        let width = 160;
        home_screen(&app, width);
        // The preview is the right-hand panel, past the lists' 62%.
        let (x, y) = (width - 10, 8);
        assert_eq!(app.proposal_scroll.get().top, 0);
        app.on_input(press(65, x, y)).await;
        assert!(app.proposal_scroll.get().top > 0, "wheel scrolled the text");
        app.on_input(press(64, x, y)).await;
        assert_eq!(app.proposal_scroll.get().top, 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A proposal's body shows as markdown, not its source, and a click on a
    /// link in it opens the link.
    #[tokio::test]
    async fn a_proposal_body_is_markdown_and_its_links_open() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-md-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        let mut d = proposed("/r/a", 1, "md one");
        d.body = "## Why\n\n**Bold** words, then [the ADR](https://x.dev/adr).".into();
        app.proposals = vec![d];
        app.selected = 0;
        let width = 160;
        let screen: Vec<String> = home_screen(&app, width);
        let all = screen.join("\n");
        assert!(all.contains("Why") && !all.contains("## Why"), "{all}");
        assert!(all.contains("Bold words") && !all.contains("**"), "{all}");
        let (y, row) = screen
            .iter()
            .enumerate()
            .find(|(_, r)| r.contains("the ADR"))
            .unwrap();
        let x = row
            .chars()
            .collect::<Vec<_>>()
            .windows(7)
            .position(|w| w.iter().collect::<String>() == "the ADR")
            .unwrap() as u16;
        let opened = || links::OPENED.with(|o| std::mem::take(&mut *o.borrow_mut()));
        opened();
        app.on_input(press(0, x + 1, y as u16)).await;
        assert_eq!(opened(), ["https://x.dev/adr"]);
        app.on_input(press(0, x - 3, y as u16)).await;
        assert!(opened().is_empty(), "plain text opens nothing");
        // A session selected now: the old proposal's link is gone with it.
        app.proposals.clear();
        app.sessions = vec![info(1)];
        app.selected = 2;
        app.on_input(press(0, x + 1, y as u16)).await;
        assert!(opened().is_empty(), "no stale link");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Keys that came in one read with the one that opened a page are that page's,
    /// never Home's behind it (backlog #644): `Da` opened Docs and accepted the
    /// decision it hid.
    #[tokio::test]
    async fn keys_after_one_that_opens_a_page_are_the_pages() {
        use valkyrie_proto::ClientMsg;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-ahead-{}", std::process::id()));
        // A folder each: Windows won't bind a pipe whose last holder is still open.
        let at = |n: usize| dir.join(n.to_string());
        let mut answered = Vec::new();
        // Not `gm`: Memory lists the decision itself, and `a` there accepts it. Nor
        // `?`: its popup's `a` is the decision's.
        for (n, open) in [
            "D", "W", "w", "h", "s", "u", "J", "F", "b", ",", ".", "gb", "gc", "gj", "gh", "gw",
        ]
        .into_iter()
        .enumerate()
        {
            let (mut app, sent) = answering_app(&at(n), vec![info(1)]).await;
            app.proposals = vec![proposed("/r/a", 1, "one")];
            app.selected = (0..9)
                .find(|&i| {
                    app.selected = i;
                    app.row() == Some(InboxRow::Decide)
                })
                .unwrap();
            app.on_input(format!("{open}a").into_bytes()).await;
            app.client.list().await.unwrap();
            let sent = sent.lock().unwrap();
            if sent.iter().any(|m| matches!(m, ClientMsg::Review { .. })) {
                answered.push(open);
            }
        }
        assert!(answered.is_empty(), "accepted behind: {answered:?}");

        // They do what they do there.
        let (mut app, sent) = answering_app(&at(99), vec![info(1)]).await;
        app.on_input(b",jj".to_vec()).await;
        assert_eq!(app.settings_cursor, Some(2));
        app.on_input(b"\x1b".to_vec()).await;
        app.on_input(b"?\x1b".to_vec()).await;
        assert!(!app.keys_open, "Esc closed the popup");
        // Into a session, they're its program's.
        app.selected = (0..9)
            .find(|&i| {
                app.selected = i;
                app.row() == Some(InboxRow::Session(1))
            })
            .unwrap();
        app.on_input(b"\rls".to_vec()).await;
        assert_eq!(app.view.as_ref().map(|v| v.id), Some(1));
        app.client.list().await.unwrap();
        let typed: Vec<u8> = sent
            .lock()
            .unwrap()
            .iter()
            .filter_map(|m| match m {
                ClientMsg::Input { data, .. } => Some(data.to_vec()),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(typed, b"ls");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The `?` sheet and `^\\`'s actions list show every line whole, down to an
    /// 80x24 terminal: their longest lines were cut off at any size (#643, #620).
    #[tokio::test]
    async fn the_key_sheet_and_the_actions_list_cut_nothing_off() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-uncut-{}", std::process::id()));
        let (app, _listener) = idle_app(&dir).await;
        let mut cut = Vec::new();
        for (width, height) in [(120, 30), (80, 24)] {
            let screen = |draw: &dyn Fn(&mut ratatui::Frame)| -> String {
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal.draw(|frame| draw(frame)).unwrap();
                let buffer = terminal.backend().buffer();
                buffer
                    .content()
                    .chunks(width as usize)
                    .map(|row| row.iter().map(|c| c.symbol()).collect::<String>() + "\n")
                    .collect()
            };
            let sheet = screen(&|frame| app.draw_help(frame));
            let actions = screen(&|frame| {
                app.draw_which_key(frame, frame.area());
            });
            for (screen, want) in [
                (&sheet, "move · open or attach · back"),
                (&sheet, "watch a session or stop · Watch: them side by side"),
                (&sheet, "Still work for now: b backlog"),
                (&sheet, "s supervisor"),
                (&sheet, "u reports · . keys"),
                (&sheet, "t starts the tutor, a walk through all of it"),
                (&actions, "its docs and files, beside it"),
                (&actions, "Without ^\\ first"),
                (&actions, "alt h   home"),
                (&actions, "esc back  ? every key"),
            ] {
                if !screen.contains(want) {
                    cut.push(format!("{width}x{height}: {want:?}"));
                }
            }
        }
        assert!(cut.is_empty(), "cut off: {cut:#?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `,` and `?` open settings and the key sheet from every section, not only
    /// Home; Esc goes back to the page, and one typing keeps the key (#671).
    #[tokio::test]
    async fn settings_and_the_key_sheet_open_from_every_section() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-rule9-{}", std::process::id()));
        // A folder each: Windows won't bind a pipe whose last holder is still open.
        let at = |n: usize| dir.join(n.to_string());
        let pages = ["gb", "gw", "gj", "gm", "gh", "gc", "D", "F", "s", "u"];
        for (n, open) in pages.into_iter().enumerate() {
            let (mut app, _sent) = answering_app(&at(n), vec![info(1)]).await;
            // Off the composer, where `s` starts an item.
            app.selected = 1;
            app.on_input(open.into()).await;
            assert!(app.page_open(), "{open}");
            let section = app.section();
            app.on_input(b"?".to_vec()).await;
            assert!(app.keys_open && !app.help, "{open} ?");
            app.on_input(b"\x1b".to_vec()).await;
            assert!(!app.keys_open && app.page_open(), "{open} ? esc");
            app.on_input(b"?".to_vec()).await;
            app.on_input(b"?".to_vec()).await;
            assert!(app.help && !app.keys_open, "{open} ? ?");
            // The sheet has the keys, sections' too.
            app.on_input(b"j".to_vec()).await;
            app.on_input(b"gi".to_vec()).await;
            assert!(app.help && app.section() == section, "{open} ? gi");
            app.on_input(b"\x1b".to_vec()).await;
            assert!(!app.help && app.page_open(), "{open} ? esc");

            // Chat's `,` is its own settings.
            if open != "gc" {
                app.on_input(b",jj".to_vec()).await;
                assert_eq!(app.settings_cursor, Some(2), "{open} ,jj");
                app.on_input(b"k".to_vec()).await;
                assert_eq!(app.settings_cursor, Some(1), "{open} , k");
                app.on_input(b"\x1b".to_vec()).await;
                assert_eq!(app.settings_cursor, None, "{open} , esc");
            }
            assert!(app.page_open() && app.section() == section, "{open} , esc");
        }

        // Into a search they're typed.
        for (n, open) in ["gb", "gm", "gh"].into_iter().enumerate() {
            let (mut app, _sent) = answering_app(&at(20 + n), vec![info(1)]).await;
            app.on_input(open.into()).await;
            app.on_input(b"/".to_vec()).await;
            app.on_input(b",".to_vec()).await;
            app.on_input(b"?".to_vec()).await;
            assert!(!app.dialog_open(), "{open} / ,?");
        }
        // So are they into a new backlog item.
        let (mut app, _sent) = answering_app(&at(30), vec![info(1)]).await;
        app.on_input(b"gb".to_vec()).await;
        app.on_input(b"n".to_vec()).await;
        assert!(app.backlog.as_ref().unwrap().typing.is_some());
        app.on_input(b",?".to_vec()).await;
        assert!(!app.dialog_open());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// They open over the backlog opened from a session too (`^\\` `b`): Esc goes
    /// back to the backlog, then the session, which gets none of it (#697).
    #[tokio::test]
    async fn settings_and_the_key_sheet_open_over_a_sessions_backlog() {
        use valkyrie_proto::ClientMsg;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-over-{}", std::process::id()));
        let (mut app, sent) = answering_app(&dir, vec![info(1), info(2)]).await;
        app.view = Some(Attached::new(1, "app".into(), None));
        app.on_input(vec![TABS_KEY, b'b']).await;
        assert!(app.backlog.is_some() && app.view.is_some());

        app.on_input(b"??".to_vec()).await;
        assert!(app.help);
        app.on_input(b"n".to_vec()).await;
        assert!(app.help && app.backlog.as_ref().unwrap().typing.is_none());
        // A press closes the sheet and goes no further.
        app.on_input(b"\x1b[<0;5;5M".to_vec()).await;
        assert!(!app.help && app.backlog.is_some());

        app.on_input(b",jj".to_vec()).await;
        assert_eq!(app.settings_cursor, Some(2));
        app.on_input(b"\x1b[<0;5;5M".to_vec()).await;
        app.on_input(b"k".to_vec()).await;
        assert_eq!(app.settings_cursor, Some(1));
        app.on_input(b"\x1b".to_vec()).await;
        assert!(app.settings_cursor.is_none() && app.backlog.is_some());

        // Into a new item they're typed.
        app.on_input(b"n".to_vec()).await;
        app.on_input(b",?".to_vec()).await;
        assert!(!app.dialog_open());
        app.on_input(b"\x1b".to_vec()).await;
        app.on_input(b"\x1b".to_vec()).await;
        assert!(app.backlog.is_none() && app.view.is_some());

        app.on_input(vec![TABS_KEY, b'b']).await;
        app.on_input(b"??".to_vec()).await;
        // What the sheet starts is attached with the backlog out of its way.
        app.help = false;
        app.attach_from_dialog(2).await;
        assert_eq!(app.view.as_ref().map(|v| v.id), Some(2));
        assert!(app.backlog.is_none());

        app.client.list().await.unwrap();
        let sent = sent.lock().unwrap();
        assert!(!sent.iter().any(|m| matches!(m, ClientMsg::Input { .. })));
        drop(sent);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `tab` goes to the next row that waits on you, round to the first; a digit
    /// answers only a session that asks; `?` opens every key over a dimmed home,
    /// and Esc closes it.
    #[tokio::test]
    async fn tab_digits_and_the_key_sheet() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-grammar-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.sessions = vec![info(1), info(2), info(3)];
        app.queue = vec![queued(1), queued(3)];
        app.selected = 3; // session 2, below the queue
        app.on_input(b"\t".to_vec()).await;
        assert_eq!(app.selection().0, Some(1), "round to the first waiting");
        app.on_input(b"\t".to_vec()).await;
        assert_eq!(app.selection().0, Some(3));

        // Not an ask (the queue's default state): a digit says so, sends nothing.
        app.on_input(b"2".to_vec()).await;
        assert_eq!(app.status, "1-9 answer a session that asks");
        // Nor a bell from a plain program: the digit would be typed into it.
        let at = app.queue_index().unwrap();
        app.queue[at].status.state = AgentState::NeedsInput;
        app.queue[at].status.ask = Some(valkyrie_proto::AskKind::Bell);
        app.status.clear();
        app.on_input(b"2".to_vec()).await;
        assert_eq!(app.status, "1-9 answer a session that asks");

        app.on_input(b"??".to_vec()).await;
        assert!(app.help);
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|frame| app.draw_help(frame)).unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        for want in [
            "Every key",
            "the next thing that waits on you",
            "starts the tutor",
        ] {
            assert!(text.contains(want), "lacks {want:?}");
        }
        // Keys go to the sheet, not home: `j` doesn't move the cursor.
        let at = app.selected;
        app.on_input(b"j".to_vec()).await;
        assert_eq!((app.help, app.selected), (true, at));
        app.on_input(b"\x1b".to_vec()).await;
        assert!(!app.help);
        // A click over the sheet closes it, and selects nothing behind it.
        app.on_input(b"??".to_vec()).await;
        let at = app.selected;
        app.on_input(press(0, 5, 3)).await;
        assert_eq!((app.help, app.selected), (false, at));

        // An empty home: tab says so.
        app.sessions.clear();
        app.queue.clear();
        app.selected = 0;
        app.on_input(b"\t".to_vec()).await;
        assert_eq!(app.status, "nothing waits on you");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Attached, the key sheet is a click on the
    /// bar's keys chip or tab mode's `?` away; while it's open its keys and
    /// clicks are its own, and closing it leaves you in the session.
    #[tokio::test]
    async fn the_key_sheet_opens_over_a_session() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-sheet-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.settings = Settings::default();
        app.sessions = vec![info(1)];
        app.view = Some(Attached::new(1, "proj1".into(), None));
        // No terminal in CI: the bar's row comes from a fixed size.
        app.fixed_size = Some(Size {
            cols: 100,
            rows: 24,
        });

        // Tab mode's key, then `?`.
        app.on_input(b"\x1c?".to_vec()).await;
        assert!(app.help && !app.tab_mode);
        app.on_input(b"j".to_vec()).await;
        assert!(app.help, "the sheet takes the keys");
        app.on_input(b"q".to_vec()).await;
        assert!(!app.help);
        assert_eq!(app.view.as_ref().map(|v| v.id), Some(1));

        // The chip on the bar, then any press closes it.
        let (from, _, _) = app
            .bar(app.view.as_ref().unwrap())
            .clicks
            .into_iter()
            .find(|c| c.2 == BarClick::Help)
            .expect("a keys chip");
        let press = |x, y| Mouse {
            kind: MouseKind::Press,
            code: 0,
            x,
            y,
            release: false,
        };
        app.on_mouse(press(from + 1, 24)).await;
        assert!(app.help);
        // A raw SGR press at (3, 3), through the input path.
        app.on_input(b"\x1b[<0;4;4M".to_vec()).await;
        assert!(!app.help);
        assert_eq!(app.view.as_ref().map(|v| v.id), Some(1));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Home's footer says only where the keys are; a click there opens them, and a
    /// click on one does it. `x` still asks before it closes.
    #[tokio::test]
    async fn the_keys_popup_opens_from_the_footer_and_its_rows_click() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-chips-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.sessions = vec![info(1)];
        app.selected = 2;
        // Where `label` is, by column: the bar's glyphs aren't all one byte.
        let find = |rows: &[String], label: &str| -> (u16, u16) {
            let found = rows.iter().enumerate().rev().find_map(|(y, row)| {
                let col = row.find(label)?;
                Some((row[..col].chars().count() as u16, y as u16))
            });
            found.unwrap_or_else(|| panic!("{label}: {rows:#?}"))
        };
        let rows = whole(&mut app, 120, 30);
        let (x, y) = find(&rows, "? keys");
        assert_eq!(y, 29);
        app.on_input(press(0, 60, y)).await;
        assert!(!app.keys_open, "blank space on the bar is no key");
        app.on_input(press(0, x, y)).await;
        assert!(app.keys_open);
        let (x, y) = find(&whole(&mut app, 120, 30), "rename");
        // A heading, or a line for two keys, does nothing.
        app.on_input(press(0, x, y - 3)).await;
        app.on_input(press(0, x, y)).await;
        assert!(app.renaming.is_some() && !app.keys_open, "rename renames");
        app.renaming = None;

        app.on_input(b"?".to_vec()).await;
        whole(&mut app, 120, 30);
        app.on_input(b"x".to_vec()).await;
        assert!(!app.keys_open);
        assert_eq!(app.kill_armed, Some(1));
        let notice = &whole(&mut app, 120, 30)[28];
        assert!(notice.contains("x again closes it"), "{notice}");
        // Any other key keeps it, `?` too; a press off the popup closes that.
        app.on_input(b"?".to_vec()).await;
        assert_eq!((app.kill_armed, app.keys_open), (None, true));
        whole(&mut app, 120, 30);
        app.on_input(press(0, 1, 1)).await;
        assert!(!app.keys_open);
        // `q` closes it and doesn't quit.
        app.on_input(b"?".to_vec()).await;
        app.on_input(b"q".to_vec()).await;
        assert!(!app.keys_open && !app.quit);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// No screen lists its keys in its footer: it says only where they are, at 80 and
    /// 140 columns, and `?` there opens them (backlog #763).
    #[tokio::test]
    async fn every_screens_footer_is_the_pointer_and_opens_its_keys() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-footers-{}", std::process::id()));
        // A folder each: Windows won't bind a pipe whose last holder is still open.
        let at = |n: usize| dir.join(n.to_string());
        let screens = [
            ("", "On Home"),
            ("gb", "On Backlog"),
            ("gb]", "On Features"),
            ("gb]]", "On Pull requests"),
            ("gw", "On Flow"),
            ("F", "On Watch"),
            ("gc", "On Chat"),
            ("gj", "On Jobs"),
            ("gm", "On Memory"),
            ("D", "On Docs"),
            ("W", "On Wiki"),
            ("gh", "On History"),
            ("s", "On Supervisor"),
            ("u", "On Reports"),
        ];
        let sizes = [(80, 24), (140, 40)];
        for (n, (open, on)) in screens.into_iter().enumerate() {
            let (mut app, _sent) = answering_app(&at(n), vec![info(1)]).await;
            // On the session, off the composer, where `s` starts an item.
            app.selected = (0..9)
                .find(|&i| {
                    app.selected = i;
                    app.row() == Some(InboxRow::Session(1))
                })
                .unwrap();
            app.on_input(open.into()).await;
            if open == "W" {
                app.wiki = Some(wiki::Page::new("/r/app".into()));
            }
            for (width, height) in sizes {
                let rows = whole(&mut app, width, height);
                let footer = rows.last().unwrap().trim();
                assert_eq!(footer, "? keys", "{open:?} at {width}");
                app.on_input(b"?".to_vec()).await;
                let rows = whole(&mut app, width, height).join("\n");
                assert!(rows.contains(" Keys ─"), "{open:?} at {width}: {rows}");
                assert!(rows.contains(on), "{open:?} at {width}: {rows}");
                assert!(rows.contains("esc close  ? every key"), "{rows}");
                // `[ ]` where the section has tabs, `t` for the Board's filter (#750).
                let keys = app.shown_keys.keys.said();
                let tabs = !app.page_tabs().is_empty();
                assert_eq!(keys.contains("[ ] tabs"), tabs, "{open:?}: {keys}");
                let filter = open == "gb";
                assert_eq!(keys.contains("t the next filter"), filter, "{open:?}");
                app.on_input(b"\x1b".to_vec()).await;
                assert!(!app.keys_open);
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A dialog keeps ↩ and esc on its border and points at the rest; the footer
    /// under it points nowhere. `?` works in each, and goes on to every key.
    #[tokio::test]
    async fn dialogs_keep_enter_and_esc_and_open_their_keys() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-dlg-{}", std::process::id()));
        let (mut app, _sent) = answering_app(&dir, vec![info(1)]).await;
        app.on_input(b",".to_vec()).await;
        let rows = whole(&mut app, 100, 30);
        let border = rows.iter().find(|r| r.contains("esc done")).unwrap();
        assert!(
            border.contains("? keys") && !border.contains("choose"),
            "{border}"
        );
        assert_eq!(rows.join("\n").matches("? keys").count(), 1, "{rows:#?}");
        app.on_input(b"?".to_vec()).await;
        let rows = whole(&mut app, 100, 30).join("\n");
        assert!(rows.contains("On Theme") && rows.contains("change the direct keys"));
        // A listed key closes it and does its thing: `.` opens the keys page.
        app.on_input(b".".to_vec()).await;
        assert!(!app.keys_open && app.keys_page.is_some());
        whole(&mut app, 100, 30);
        app.on_input(b"??".to_vec()).await;
        assert!(app.help && app.keys_page.is_some());
        assert!(whole(&mut app, 100, 30).join("\n").contains("Every key"));
        app.on_input(b"j".to_vec()).await;
        app.on_input(b"\x1b".to_vec()).await;
        assert!(!app.help);
        assert_eq!(app.keys_page.map(|p| p.cursor), Some(0));
        // Waiting for a new key, `^\\` is one to map, not the popup's.
        app.on_input(b"\r".to_vec()).await;
        app.on_input(vec![TABS_KEY]).await;
        assert!(!app.keys_open);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// While you type, `?` is text and `^\` opens the keys; typing on closes them and
    /// types.
    #[tokio::test]
    async fn while_you_type_the_actions_key_opens_the_keys() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-typed-{}", std::process::id()));
        let (mut app, _sent) = answering_app(&dir, vec![info(1)]).await;
        app.on_input(b"gb".to_vec()).await;
        app.on_input(b"n".to_vec()).await;
        app.on_input(b"why?".to_vec()).await;
        app.on_input(b"?".to_vec()).await;
        assert!(!app.keys_open);
        let rows = whole(&mut app, 100, 24);
        let footer = rows.last().unwrap();
        assert!(footer.starts_with(" ↩ add  esc cancel "), "{footer}");
        assert!(footer.trim_end().ends_with("^\\ keys"), "{footer}");
        assert!(!footer.contains("refine"), "{footer}");
        let text = |app: &App| match &app.backlog.as_ref().unwrap().typing {
            Some(backlog::Typing::Add { text, .. }) => text.text().to_string(),
            other => panic!("{other:?}"),
        };
        assert_eq!(text(&app), "why??");
        app.on_input(vec![TABS_KEY]).await;
        assert!(app.keys_open);
        let rows = whole(&mut app, 100, 24).join("\n");
        for want in ["New item", "alt ↩", "add and refine", "^\\ close"] {
            assert!(rows.contains(want), "{want}: {rows}");
        }
        app.on_input(vec![TABS_KEY]).await;
        assert!(!app.keys_open && text(&app) == "why??");
        app.on_input(vec![TABS_KEY]).await;
        whole(&mut app, 100, 24);
        app.on_input(b"? q".to_vec()).await;
        assert!(!app.keys_open);
        assert_eq!(text(&app), "why??? q");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Too short for all its keys, the popup scrolls instead of moving the list.
    #[tokio::test]
    async fn a_popup_too_tall_scrolls() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-tall-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.sessions = vec![info(1), info(2)];
        app.selected = 2;
        app.on_input(b"?".to_vec()).await;
        let rows = whole(&mut app, 80, 12).join("\n");
        assert!(
            rows.contains("↑↓ more") && !rows.contains("settings"),
            "{rows}"
        );
        for _ in 0..30 {
            app.on_input(b"j".to_vec()).await;
        }
        let rows = whole(&mut app, 80, 12).join("\n");
        assert!(
            rows.contains("settings") && !rows.contains("On proj"),
            "{rows}"
        );
        assert_eq!((app.selected, app.keys_open), (2, true));
        app.on_input(b"k".to_vec()).await;
        assert!(!whole(&mut app, 80, 12).join("\n").contains("settings"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `^\` `F` opens Flow on the session's item, in rows and tiles, and `^\` `f` its
    /// feature in Features; `esc` comes back to the session (backlog #752).
    #[tokio::test]
    async fn a_session_leads_to_flow_and_to_its_feature() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-lead-{}", std::process::id()));
        let (mut app, _sent) = answering_app(&dir, vec![info(1), info(2)]).await;
        let boot = app.boot();
        let item = |id: u32, more: serde_json::Value| -> Item {
            let mut v = serde_json::json!({
                "id": id, "number": id, "title": format!("item {id}"), "boot": boot,
                "created": id, "updated": id,
            });
            v.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            serde_json::from_value(v).unwrap()
        };
        app.items = vec![
            item(1, serde_json::json!({ "sessions": [9] })),
            item(20, serde_json::json!({})),
            item(21, serde_json::json!({ "parent": 20, "sessions": [2, 1] })),
        ];
        app.view = Some(Attached::new(1, "app".into(), None));
        app.on_input(vec![TABS_KEY]).await;
        let rows = whole(&mut app, 80, 24).join("\n");
        assert!(rows.contains("its feature · see it in Flow"), "{rows}");
        // Every key still fits.
        assert!(rows.contains("find a session"), "{rows}");
        assert!(!rows.contains("↑↓ more"), "{rows}");
        app.on_input(b"\x1b".to_vec()).await;

        for tiles in [false, true] {
            app.settings.flow_tiles = tiles;
            app.on_input(vec![TABS_KEY, b'F']).await;
            assert_eq!(app.section(), Section::Flow);
            let at = app.backlog.as_ref().unwrap().cursor;
            let on = &app.backlog_rows()[at].1;
            assert_eq!(on.id, 21, "tiles {tiles}");
            // Two agents are on it: this session's tile.
            assert!(!tiles || on.sessions == [1]);
            for (width, height) in [(80, 24), (140, 40)] {
                let rows = whole(&mut app, width, height).join("\n");
                assert!(rows.contains("#21"), "{rows}");
            }
            app.on_input(b"\x1b".to_vec()).await;
            assert!(app.backlog.is_none() && app.view.as_ref().unwrap().id == 1);
        }

        app.on_input(vec![TABS_KEY, b'f']).await;
        assert_eq!(app.tab_on(), Some(PageTab::Features));
        let at = app.backlog.as_ref().unwrap().cursor;
        assert_eq!(app.backlog_rows()[at].1.id, 20);
        app.on_input(b"\x1b".to_vec()).await;
        assert!(app.backlog.is_none() && app.view.is_some());

        // Shipped, it's in Features still and not in Flow; on no item, in neither.
        app.items[2].status = valkyrie_proto::ItemStatus::Shipped;
        app.on_input(vec![TABS_KEY]).await;
        let rows = whole(&mut app, 80, 24).join("\n");
        assert!(rows.contains("in Features") && !rows.contains("see it in Flow"));
        app.on_input(b"F".to_vec()).await;
        assert!(app.backlog.is_none());
        let said = &app.view.as_ref().unwrap().notice.as_ref().unwrap().0;
        assert!(said.contains("isn't on an item under way"), "{said}");
        app.items.clear();
        app.on_input(vec![TABS_KEY]).await;
        let rows = whole(&mut app, 80, 24).join("\n");
        assert!(!rows.contains("in Features"), "{rows}");
        app.on_input(b"f".to_vec()).await;
        assert!(app.backlog.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `^\` `I` opens the intent of the item the session is on, and is listed only
    /// for one that is.
    #[tokio::test]
    async fn i_in_the_actions_needs_an_item() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-acti-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.sessions = vec![info(1)];
        app.view = Some(Attached::new(1, "proj1".into(), None));
        app.on_input(vec![TABS_KEY]).await;
        let rows = whole(&mut app, 100, 30).join("\n");
        assert!(
            rows.contains("In this session") && !rows.contains("intent"),
            "{rows}"
        );
        app.on_input(b"I".to_vec()).await;
        assert!(!app.tab_mode);
        let said = &app.view.as_ref().unwrap().notice.as_ref().unwrap().0;
        assert!(said.contains("isn't on a backlog item"), "{said}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `^\` `I` edits the intent of the item the session joined last, which its bar
    /// names too, not that of an open one it has left (backlog #784).
    #[tokio::test]
    async fn i_in_the_actions_opens_the_item_joined_last() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-last-{}", std::process::id()));
        let (mut app, sent) = answering_app(&dir, vec![info(1)]).await;
        let item = |id: u32, joined: u64| {
            let mut item = backlog::tests::item(id, 1);
            (item.boot, item.sessions) = (app.boot(), vec![1]);
            item.joined = vec![(1, joined)];
            item
        };
        app.items = vec![item(1, 100), item(2, 200)];
        app.view = Some(Attached::new(1, "proj1".into(), None));
        app.on_input(vec![TABS_KEY, b'I']).await;
        let opened: Vec<_> = (sent.lock().unwrap().iter())
            .filter_map(|m| match m {
                valkyrie_proto::ClientMsg::Spawn { spec, .. } => spec.name.clone(),
                _ => None,
            })
            .collect();
        assert_eq!(opened, ["edit #2 intent"]);
        assert!(app.place_of(1).ends_with("#2"), "{}", app.place_of(1));

        // The last one shipped: it's on none, though the first is still open.
        app.items[1].status = valkyrie_proto::ItemStatus::Shipped;
        assert!(app.open_item_on(1).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `^\` `X` ships the item the session is on, pressed twice: the first asks, with
    /// what shipping leaves behind. The session stays (backlog #792).
    #[tokio::test]
    async fn x_twice_in_the_actions_ships_the_item() {
        use valkyrie_proto::{ClientMsg, ItemStatus};
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-ship-{}", std::process::id()));
        let mut working = info(1);
        working.status.state = AgentState::Working;
        let (mut app, sent) = answering_app(&dir, vec![working]).await;
        let ships = |sent: &Sent| {
            let sent = sent.lock().unwrap();
            let ships = sent.iter().filter(|m| {
                let ItemChange::Status { status } = (match m {
                    ClientMsg::ChangeItem { id: 4, change, .. } => change,
                    _ => return false,
                }) else {
                    return false;
                };
                *status == ItemStatus::Shipped
            });
            ships.count()
        };
        let mut item = backlog::tests::item(4, 1);
        (item.boot, item.sessions) = (app.boot(), vec![1]);
        item.pr = Some("https://github.com/o/r/pull/7".into());
        let mut piece = backlog::tests::item(5, 1);
        piece.parent = Some(4);
        app.items = vec![item, piece];
        app.view = Some(Attached::new(1, "proj1".into(), None));

        app.on_input(vec![TABS_KEY]).await;
        let rows = whole(&mut app, 80, 24).join("\n");
        assert!(
            rows.contains("ship #4") && !rows.contains("ship #4?"),
            "{rows}"
        );
        // Every row fits still.
        assert!(
            rows.contains("find a session") && !rows.contains("more"),
            "{rows}"
        );
        app.on_input(b"X".to_vec()).await;
        let rows = whole(&mut app, 80, 24).join("\n");
        let left = "PR #7 not seen merged · 1 piece open · agent still working";
        for says in ["ship #4? X again", left] {
            assert!(rows.contains(says), "{rows}");
        }
        assert_eq!(ships(&sent), 0);

        // Out of the actions and back, or another key between: it asks again.
        app.on_input(vec![TABS_KEY]).await;
        app.on_input(vec![TABS_KEY, b'X', b'm', b'X']).await;
        assert_eq!(ships(&sent), 0);
        app.on_input(b"X".to_vec()).await;
        assert_eq!(ships(&sent), 1);
        assert!(!app.tab_mode);
        assert_eq!(app.view.as_ref().unwrap().id, 1, "the session stays");

        // Shipped: nothing to ship, and the panel doesn't say so.
        app.items[0].status = ItemStatus::Shipped;
        app.on_input(vec![TABS_KEY]).await;
        assert!(!whole(&mut app, 100, 30).join("\n").contains("ship #"));
        app.on_input(b"X".to_vec()).await;
        let said = &app.view.as_ref().unwrap().notice.as_ref().unwrap().0;
        assert!(said.contains("isn't on an open backlog item"), "{said}");
        assert_eq!(ships(&sent), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Closing a session whose item shipped goes through the close-out, which takes
    /// its worktree away; any other is only killed (backlog #792).
    #[tokio::test]
    async fn closing_a_shipped_items_session_tidies_its_worktree() {
        use valkyrie_proto::{ClientMsg, ItemStatus};
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-tidy-{}", std::process::id()));
        let (mut app, sent) = answering_app(&dir, vec![info(1), info(2)]).await;
        app.sessions = vec![info(1), info(2)];
        let mut item = backlog::tests::item(4, 1);
        (item.boot, item.sessions) = (app.boot(), vec![1]);
        item.status = ItemStatus::Shipped;
        item.checkout = Some("/w/app-4".into());
        app.items = vec![item];
        app.close_tab(1).await;
        app.close_tab(2).await;
        let sent = sent.lock().unwrap();
        let ended: Vec<_> = (sent.iter())
            .filter_map(|m| match m {
                ClientMsg::CloseOut { session, .. } => Some(("tidy", *session)),
                ClientMsg::Kill { session, .. } => Some(("kill", *session)),
                _ => None,
            })
            .collect();
        assert_eq!(ended, [("tidy", 1), ("kill", 2)]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What's wrong with the install is the last Needs-you row, never counted nor
    /// rested on, and `d` hides it.
    #[tokio::test]
    async fn an_install_that_needs_a_look_is_the_last_inbox_row() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-doctor-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        let dead = valkyrie_proto::Finding {
            title: "1 dead socket".into(),
            lines: vec!["/s/Old.sock".into()],
            fixable: true,
            problem: true,
            ids: vec!["socket:/s/Old.sock".into()],
            ..Default::default()
        };
        let web = valkyrie_proto::Finding {
            title: "web runs an older build".into(),
            todo: Some("restart it".into()),
            ..dead.clone()
        };
        app.on_push(ServerMsg::Doctor {
            findings: vec![dead, web],
        })
        .unwrap();
        let rows = app.inbox_rows();
        assert_eq!(rows[..2], [InboxRow::Doctor, InboxRow::Compose]);
        assert_eq!(app.need_you(), 0);
        assert_eq!(
            app.row(),
            Some(InboxRow::Compose),
            "the cursor doesn't rest on it"
        );
        app.on_input(b"k".to_vec()).await;
        assert_eq!(app.row(), Some(InboxRow::Doctor));
        let home = home_screen(&app, 140).join("\n");
        for want in [
            "■ install",
            "1 dead socket · web runs an older build",
            "install needs a look",
            "/s/Old.sock",
            "`valk doctor --fix` puts it right",
            "restart it",
            "d hide",
        ] {
            assert!(home.contains(want), "lacks {want:?}: {home}");
        }
        app.on_push(ServerMsg::Doctor {
            findings: Vec::new(),
        })
        .unwrap();
        assert!(!app.inbox_rows().contains(&InboxRow::Doctor));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A disk running low is the first Needs-you row, its key frees space, and it
    /// goes when the daemon says the disk has room again.
    #[tokio::test]
    async fn a_low_disk_is_the_first_inbox_row() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-disk-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.sessions = vec![info(1)];
        let low = valkyrie_proto::LowDisk {
            path: "/srv".into(),
            free: 8_240_000_000,
            total: 1_800_000_000_000,
        };
        app.on_push(ServerMsg::Disk { low: vec![low] }).unwrap();
        assert_eq!(app.inbox_rows()[0], InboxRow::Disk);
        assert_eq!(app.need_you(), 1);
        app.selected = 0;
        assert_eq!(app.row(), Some(InboxRow::Disk));
        let rows = home_screen(&app, 120);
        assert!(
            rows.iter()
                .any(|r| r.contains("disk low") && r.contains("8.2 GB free")),
            "{rows:#?}"
        );
        assert!(
            rows.iter().any(|r| r.contains("8.2 GB free of 1.8 TB")),
            "{rows:#?}"
        );
        assert!(keysheet::said().starts_with("↩ free space"));
        app.on_push(ServerMsg::Disk { low: Vec::new() }).unwrap();
        assert!(!app.inbox_rows().contains(&InboxRow::Disk));
        assert_eq!(app.need_you(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Agents held back for want of memory are one Needs-you row that says why and
    /// what waits, and goes when they do (backlog #593).
    #[tokio::test]
    async fn low_memory_is_an_inbox_row_while_agents_wait() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-mem-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        app.sessions = vec![info(1)];
        let low = valkyrie_proto::LowMemory {
            available: 3_100_000_000,
            total: 32_000_000_000,
            hold: 4_000_000_000,
            reserved: 0,
            held: vec![valkyrie_proto::HeldStart {
                what: "#12 Fix login".into(),
                session: None,
                since_ms: 1,
            }],
        };
        app.on_push(ServerMsg::Memory { low: Some(low) }).unwrap();
        assert_eq!(app.inbox_rows()[0], InboxRow::Memory);
        assert_eq!(app.need_you(), 1);
        app.selected = 0;
        let rows = home_screen(&app, 120);
        for want in [
            "1 waiting · 3.1",
            "#12 Fix login",
            "agents wait under 4.0 GB",
        ] {
            assert!(rows.iter().any(|r| r.contains(want)), "{want}: {rows:#?}");
        }
        app.on_push(ServerMsg::Memory { low: None }).unwrap();
        assert!(!app.inbox_rows().contains(&InboxRow::Memory));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Items agents filed are one Needs-you row on home, a click target like any.
    #[tokio::test]
    async fn filed_items_are_one_inbox_row() {
        let dir = std::env::temp_dir().join(format!("valkyrie-tui-bpanel-{}", std::process::id()));
        let (mut app, _listener) = idle_app(&dir).await;
        let waiting = Item {
            steps: None,
            place: None,
            parent: None,
            pr_merged: false,
            priority: Default::default(),
            blocked_by: Vec::new(),
            id: 2,
            number: 2,
            title: "Flaky exit test".into(),
            body: String::new(),
            kind: valkyrie_proto::ItemKind::Bug,
            status: valkyrie_proto::ItemStatus::Proposed,
            project: Some("/r/app".into()),
            attachments: Vec::new(),
            by: "claude".into(),
            sessions: Vec::new(),
            boot: 0,
            taken: Vec::new(),
            branch: None,
            branch_taken: false,
            checkout: None,
            pr: None,
            filed_by: None,
            unaccepted: false,
            via_plan: None,
            intent: None,
            intent_draft: None,
            intent_answer: None,
            refining: None,
            ship_due: false,
            meant: None,
            lands: None,
            not_meant: None,
            mine: false,
            reviews: None,
            pr_closed: false,
            stopped: None,
            joined: Default::default(),
            notes: Vec::new(),
            launch: None,
            created: 0,
            updated: 2,
        };
        app.on_push(ServerMsg::Items {
            launches: Vec::new(),
            items: vec![waiting],
        })
        .unwrap();
        let rows = home_screen(&app, 110);
        let y = rows.iter().position(|r| r.contains("1 to accept")).unwrap() as u16;
        let filed = app.inbox_rows().iter().position(|r| *r == InboxRow::Filed);
        assert_eq!(
            app.home_hit(Position::new(10, y)).zip(filed),
            Some((Hit::Row(filed.unwrap()), filed.unwrap()))
        );
        // The blank space under it is not.
        assert_eq!(app.home_hit(Position::new(10, 28)), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
