// Generated from crates/valkyrie-proto by its `proto_ts` test: don't edit it.
// After changing a wire type, run `UPDATE_PROTO_TS=1 cargo test -p valkyrie-proto proto_ts`.
// web/src/proto.ts re-exports these and adds what only the web app sends or reads.

export type AgentState = "working" | "needs_input" | "blocked" | "paused" | "review_ready" | "idle" | "interrupted" | "stale" | "exited" | "unknown";

export type AgentStatus = { 
/**
 * Adapter name: `claude`, `codex` or `generic`.
 */
agent: string, state: AgentState, ask: AskKind | null, 
/**
 * One line: what it needs, or what it finished.
 */
summary: string | null, 
/**
 * When the session entered `state` (ms since the epoch).
 */
since_ms: number, 
/**
 * Bumped on every transition; `MarkSeen` names the transition it saw.
 */
seq: number, 
/**
 * The human has looked at this transition (attached, or marked it seen).
 */
seen: boolean, 
/**
 * At least one hook event arrived, so state isn't heuristics only.
 */
hooked: boolean, 
/**
 * For `Paused`: when the window it hit resets (seconds since the epoch), if
 * the plan's quota reading said.
 */
resets_at?: number | null, };

/**
 * Which of the user's answers `AnswerTold` asks about (backlog #762).
 */
export type AnswerOf = { "is": "mockup", id: number, }
  | { "is": "ask", of: AskOf, };

export type Approval = "draft" | "waiting" | "changes_requested" | "approved" | "not_needed";

/**
 * An ask waiting on the user.
 */
export type Ask = { of: AskOf, 
/**
 * The running session that asks, where it's shown.
 */
session?: number | null, by: string, 
/**
 * Seconds since the epoch.
 */
at: number, 
/**
 * Changes whenever what would be accepted does. An answer names the one that
 * was on screen.
 */
mark: string, };

/**
 * What a `NeedsInput` session is waiting for.
 */
export type AskKind = "permission" | "question" | "input" | "screen" | "bell" | "unknown";

/**
 * What is to be accepted. Also what names an ask: there's one for each.
 */
export type AskOf = { "is": "item", id: number, }
  | { "is": "intent", id: number, }
  | { "is": "plan", id: number, };

/**
 * An ask with the thing itself, read together, so `ask.mark` is this text's.
 */
export type AskShown = { ask: Ask, 
/**
 * The item, or the one whose draft intent it is.
 */
item?: Item | null, 
/**
 * The proposed pieces a draft intent brings with it.
 */
pieces?: Array<Item>, doc?: Doc | null, };

/**
 * Which sessions' corrections are read for decisions (DESIGN §6.3).
 */
export type AutoMode = "off" | "claude" | "all";

export type Axis = "columns" | "rows";

/**
 * Where an active decision stands in the review queue (backlog #550).
 */
export type CardGroup = "look" | "due" | "working" | "quiet";

export type Change = "modified" | "added" | "deleted" | "renamed" | "untracked";

/**
 * A chat's reply nobody has opened yet (backlog #530).
 */
export type ChatReply = { 
/**
 * The chat's history key, which outlives its session: a chat ends once it
 * idles, often before a push about it is tapped.
 */
key: string, name: string, 
/**
 * Its last line, as its row says it.
 */
text: string, 
/**
 * Which turn: each is news once.
 */
seq: number, };

/**
 * Where chats run and on what. Only the user sets it: it can name an account.
 */
export type ChatSettings = { 
/**
 * The home folder chats run in; made when the first chat starts.
 */
folder: string, 
/**
 * `claude`, `codex`, `pi` or `copilot`.
 */
agent: string, 
/**
 * The agent's own model name; empty: the agent's default.
 */
model: string, 
/**
 * The account chats run as: the agent's own login unless an env file
 * (readable by its owner only, as for jobs) is named.
 */
env: JobEnv, 
/**
 * A chat whose agent has sat idle this long is ended, to be resumed
 * when it's replied to (backlog #498); 0: never.
 */
idle_minutes: number, };

/**
 * One check and what there is to show for it.
 */
export type CheckProof = { check: string, state: CheckState, 
/**
 * The same in a few words, all of them Valkyrie's own.
 */
says: string, 
/**
 * The `WorkStep.id`s that name it: the one `says` is about, then the newest first.
 */
steps?: Array<number>, };

/**
 * Where a check stands against the pull request's head. Only `Holds` is a tick.
 */
export type CheckState = "holds" | "failed" | "stale" | "reported" | "none";

/**
 * A client that stays connected, as its `Hello` names it.
 */
export type ClientBuild = { 
/**
 * `tui` or `web`.
 */
kind: string, pid: number, 
/**
 * The protocol it speaks.
 */
protocol: number, 
/**
 * Its binary, from `binary_id`; `None` where that's unknown (Windows).
 */
binary: [number, number] | null, };

export type ClientMsg = { "t": "hello", req: number, 
/**
 * Sent by the clients that stay connected (the TUI, `valk web`), so the
 * daemon can tell `valk upgrade` which ones run an older build.
 */
client?: ClientBuild | null, }
  | { "t": "clients", req: number, }
  | { "t": "spawn", req: number, spec: SpawnSpec, }
  | { "t": "list", req: number, }
  | { "t": "kill", req: number, session: number, }
  | { "t": "attach", req: number, session: number, size: Size | null, }
  | { "t": "attach_panes", req: number, panes: Array<[number, Size]>, }
  | { "t": "detach", req: number, }
  | { "t": "split", req: number, session: number, side: Side, spec: SpawnSpec, }
  | { "t": "ratio", req: number, a: number, b: number, ratio: number, }
  | { "t": "dump", req: number, session: number, }
  | { "t": "scrollback", req: number, session: number, anchor: ScrollAnchor, }
  | { "t": "input", session: number, data: Array<number>, }
  | { "t": "here" }
  | { "t": "presence", req: number, }
  | { "t": "resize", session: number, size: Size, }
  | { "t": "cell_pixels", session: number | null, width: number, height: number, }
  | { "t": "term_images", draws: boolean, }
  | { "t": "term_colors", session: number | null, colors: TermColors | null, }
  | { "t": "hook", session: number, agent: string, 
/**
 * When the hook process sent it (µs since the epoch); orders racing hooks.
 */
sent_us: number, payload: JsonValue, }
  | { "t": "quota", quota: Quota, }
  | { "t": "watch_queue", req: number, }
  | { "t": "watch_notices", req: number, shows: boolean, }
  | { "t": "notify", req: number, text: string, sound: NoticeSound | null, }
  | { "t": "mark_report_read", req: number, id: number, }
  | { "t": "jobs", req: number, action: JobAction, }
  | { "t": "chat_settings", req: number, set?: ChatSettings | null, }
  | { "t": "start_chat", req: number, text: string, model?: string | null, size: Size, 
/**
 * The client's login environment, as `SpawnSpec::env`.
 */
env: Array<[string, string | null]>, }
  | { "t": "draft_move", req: number, session: number, }
  | { "t": "move_chat", req: number, session: number, cwd: string, agent: string, model: string, profile?: ContextProfile | null, summary: string, transcript: boolean, size: Size, 
/**
 * The client's login environment, as `SpawnSpec::env`.
 */
env: Array<[string, string | null]>, }
  | { "t": "mark_seen", req: number, session: number, seq: number, }
  | { "t": "move", req: number, session: number, to: number, }
  | { "t": "report", req: number, session: number, text: string | null, ttl_secs: number, }
  | { "t": "wrap", req: number, session: number, wrap: Wrap | null, }
  | { "t": "board", req: number, session: number, on: boolean, }
  | { "t": "rename", req: number, session: number, name: string | null, }
  | { "t": "upgrade", req: number, exe: string, }
  | { "t": "decide", req: number, decision: NewDecision, }
  | { "t": "review", req: number, project: string, id: number, action: ReviewAction, 
/**
 * The decision's `updated` as the reviewer saw it: refused if it changed
 * since, so what's accepted is what was read.
 */
seen: number | null, }
  | { "t": "decisions", req: number, cwd: string | null, }
  | { "t": "auto", req: number, mode: AutoMode | null, }
  | { "t": "siblings", req: number, session: number, }
  | { "t": "edit_check", req: number, session: number, file: string, lines?: Array<[number, number]> | null, }
  | { "t": "vouch", req: number, what: string, }
  | { "t": "add_item", req: number, item: NewItem, 
/**
 * Also take it for the caller's session, with its branch and pull request
 * (protocol 18): an agent tracking work it does that nobody planned. From
 * inside a valk session only.
 */
take?: boolean, branch?: string | null, pr?: string | null, }
  | { "t": "items", req: number, }
  | { "t": "change_item", req: number, id: number, change: ItemChange, }
  | { "t": "delete_item", req: number, id: number, }
  | { "t": "note_item", req: number, id: number, text: string, }
  | { "t": "item_facts", req: number, id: number, }
  | { "t": "record_step", req: number, id: number, step: NewStep, }
  | { "t": "item_steps", req: number, id: number, }
  | { "t": "answer_step", req: number, id: number, step: number, approved: boolean, comment: string, }
  | { "t": "ask_user", req: number, of: AskOf, }
  | { "t": "read_ask", req: number, of: AskOf, }
  | { "t": "answer_ask", req: number, of: AskOf, mark: string, accept: boolean, comment: string, }
  | { "t": "answer_told", req: number, of: AnswerOf, }
  | { "t": "step_image", req: number, id: number, name: string, }
  | { "t": "read_step_image", req: number, id: number, name: string, }
  | { "t": "answer_launch", req: number, project: string, id: number, launch: boolean, }
  | { "t": "supervisor_log", req: number, }
  | { "t": "supervisor_watch", req: number, 
/**
 * Read them from GitHub first, unless that was done seconds ago: the view
 * that shows them opened or came back into focus (backlog #800). An older
 * daemon answers with its last read.
 */
fresh?: boolean, }
  | { "t": "memory", req: number, }
  | { "t": "supervise", req: number, on: boolean | null, }
  | { "t": "web_server", req: number, on: boolean | null, }
  | { "t": "context", req: number, on: boolean | null, }
  | { "t": "web_server_config", req: number, on?: boolean | null, 
/**
 * An address like `127.0.0.1:8790` or `0.0.0.0:8790`.
 */
listen?: string | null, url?: string | null, 
/**
 * `host_listen`: the host listener for the user's other
 * machines, on this machine's tailnet addresses only. Off by default.
 */
host_listen?: boolean | null, 
/**
 * `host_port`: the host listener's port, 7879 unless set.
 */
host_port?: number | null, }
  | { "t": "web_host_bound", req: number, 
/**
 * The addresses it listens on, as `ip:port`; empty when none.
 */
addrs: Array<string>, 
/**
 * Why it doesn't listen, when it doesn't.
 */
note?: string | null, }
  | { "t": "hosts", req: number, set?: Array<string> | null, }
  | { "t": "chat_host", req: number, set?: string | null, }
  | { "t": "follow_main", req: number, on?: boolean | null, }
  | { "t": "piece_reviews", req: number, on?: boolean | null, }
  | { "t": "review_verdict", req: number, pass: boolean, text: string, }
  | { "t": "supervisor_session", req: number, cwd: string, size: Size, env: Array<[string, string | null]>, }
  | { "t": "take_step", req: number, session: number, seq: number, action: StepAction, }
  | { "t": "untangle", req: number, session: number, why: string, }
  | { "t": "take_item", req: number, id: number, branch?: string | null, pr?: string | null, steal?: boolean, 
/**
 * The linked worktree the work is in, on the item's branch, when the
 * session made it itself (backlog #411): recorded as the item's
 * checkout, so shipping takes it away as it does a launch's.
 */
checkout?: string | null, }
  | { "t": "adopt_session", req: number, session: number, title?: string | null, kind: ItemKind, }
  | { "t": "my_item", req: number, }
  | { "t": "my_turn", req: number, }
  | { "t": "close_out", req: number, session: number, act: CloseAct, }
  | { "t": "review_pr", req: number, url: string, }
  | { "t": "merge_pr", req: number, url: string, }
  | { "t": "type", req: number, session: number, data: Array<number>, }
  | { "t": "prompt", req: number, session: number, text: string, }
  | { "t": "comment_pr", req: number, url: string, text: string, }
  | { "t": "ship_merged", req: number, dry_run: boolean, only?: Array<number> | null, }
  | { "t": "launch_item", req: number, id: number, 
/**
 * `claude` or `codex`.
 */
agent: string, worktree: boolean, size: Size, env: Array<[string, string | null]>, 
/**
 * The model to run (protocol 20): `None` keeps the one the item's last
 * launch of `agent` ran, `""` is the agent's own default.
 */
model?: string | null, }
  | { "t": "refine_item", req: number, id: number, agent: string, size: Size, env: Array<[string, string | null]>, model?: string | null, }
  | { "t": "half_written", session: number, from: string, on: boolean, }
  | { "t": "free_disk", req: number, }
  | { "t": "doctor", req: number, fix: boolean, }
  | { "t": "hide_findings", req: number, }
  | { "t": "prune_worktrees", req: number, cwd: string, 
/**
 * Count `origin`'s default branch as merged into; false when the client
 * couldn't fetch it, so only the main checkout's `HEAD` counts.
 */
remote: boolean, remove: boolean, }
  | { "t": "write_doc", req: number, doc: NewDoc, }
  | { "t": "save_plan", req: number, 
/**
 * The draft's path, which tells one draft from another. Never opened.
 */
path: string, cwd: string, 
/**
 * The conversation the hook ran for: another than the session's (a
 * `claude -p` its agent ran) isn't the session's plan.
 */
conversation: string | null, body: string, 
/**
 * Sent as a turn ends, not after a write: only what the agent must act on
 * is worth keeping it going for.
 */
stop: boolean, }
  | { "t": "read_doc", req: number, which: string, }
  | { "t": "edit_doc", req: number, id: number, base: string, body: string, }
  | { "t": "docs", req: number, count_only?: boolean, session?: number | null, }
  | { "t": "session_files", req: number, session: number, check?: Array<string>, }
  | { "t": "read_session_file", req: number, session: number, path: string, }
  | { "t": "show_pictures", req: number, session: number, show: Array<NewPicture>, }
  | { "t": "pictures", req: number, session: number, }
  | { "t": "picture_file", req: number, session: number, id: number, }
  | { "t": "read_picture", req: number, session: number, id: number, }
  | { "t": "open_doc", req: number, key: string, }
  | { "t": "docs_seen", req: number, at: number, }
  | { "t": "doc_comments", req: number, key: string, }
  | { "t": "comment_doc", req: number, key: string, quote?: string | null, text: string, }
  | { "t": "resolve_comment", req: number, key: string, comment: number, }
  | { "t": "save_doc", req: number, key: string, base: string, body: string, }
  | { "t": "doc_history", req: number, key: string, version?: string | null, }
  | { "t": "restore_doc", req: number, key: string, base: string, version: string, }
  | { "t": "delete_doc", req: number, key: string, base: string, }
  | { "t": "undelete_doc", req: number, token: string, }
  | { "t": "deleted_docs", req: number, }
  | { "t": "docs_root", req: number, root?: string | null, }
  | { "t": "digest", req: number, since_ms?: number | null, by: DigestGroup, }
  | { "t": "search", req: number, query: string, since_ms?: number | null, 
/**
 * Only sessions in this repository (its folder name).
 */
repo?: string | null, limit?: number | null, }
  | { "t": "forget_label", req: number, cwd: string, moment: string, }
  | { "t": "lessons", req: number, cwd: string | null, }
  | { "t": "wiki", req: number, cwd: string, }
  | { "t": "wiki_page", req: number, cwd: string, page: string, }
  | { "t": "wiki_explore", req: number, cwd: string, stale: boolean, agent: string, size: Size, 
/**
 * As `SpawnSpec::env`.
 */
env: Array<[string, string | null]>, }
  | { "t": "tutor", req: number, agent: string, size: Size, 
/**
 * As `SpawnSpec::env`.
 */
env: Array<[string, string | null]>, }
  | { "t": "served_to", req: number, project: string, id: number, }
  | { "t": "overrides", req: number, }
  | { "t": "decision_cards", req: number, cwd?: string | null, }
  | { "t": "repos", req: number, }
  | { "t": "repo_edit", req: number, edit: RepoEdit, }
  | { "t": "history", req: number, }
  | { "t": "resume", req: number, key: string, size: Size, 
/**
 * As `SpawnSpec::env`.
 */
env: Array<[string, string | null]>, 
/**
 * A reply to an ended chat (backlog #498): the agent comes back on it
 * as its first message. Empty: none.
 */
text?: string, }
  | { "t": "past_chat", req: number, key: string, };

/**
 * What the user does with a close-out (`ClientMsg::CloseOut`).
 */
export type CloseAct = "close" | "continue" | "return";

/**
 * A session's close-out (backlog #362, doc 15 G3), offered once its git work
 * is clean, it has no open pull request and nothing is on the user.
 */
export type CloseOut = { "kind": "clear" }
  | { "kind": "left", left: Array<number>, 
/**
 * The first of them ready to start, by number: what `continue` takes.
 */
next?: number | null, 
/**
 * Its own item, by id, when that can go back to the backlog (open, no
 * pull request): what `return` puts back.
 */
back?: number | null, };

export type Color = "default" | { "indexed": number }
  | { "rgb": [number, number, number] };

/**
 * Where a comment on a doc stands.
 */
export type CommentState = "open" | "sent" | "answered" | "resolved";

/**
 * Two live agents' work conflicting on one file, as the user decides it
 * (backlog #350).
 */
export type Conflict = { 
/**
 * From the top of the checkout.
 */
file: string, 
/**
 * The session that owns the lines now.
 */
owner: number, 
/**
 * The owner's side first, then the flagged session's.
 */
sides: Array<ConflictSide>, };

/**
 * One session's side of a conflict.
 */
export type ConflictSide = { session: number, name: string, branch: string, 
/**
 * "lines 40–72" in its own copy; empty when unknown.
 */
lines: string, 
/**
 * Its version of them, cut to size; empty for lines it deleted or when
 * the last poll didn't keep it.
 */
text: string, };

export type ConnectedClient = { client: ClientBuild, 
/**
 * It speaks the daemon's protocol and runs the daemon's binary (as far as
 * either side knows its binary).
 */
current: boolean, };

/**
 * How much of Valkyrie's steering a session gets (backlog #453): what the
 * context hook and the ship policies put in front of its agent. The hooks
 * that report its state run whatever the profile: it cuts steering, not
 * observation.
 */
export type ContextProfile = "full" | "lean" | "none";

export type Cursor = { x: number, y: number, visible: boolean, shape: CursorShape, };

export type CursorShape = "block" | "underline" | "beam";

export type Decision = { 
/**
 * Numbered from 1 within its project.
 */
id: number, 
/**
 * The project's root.
 */
project: string, title: string, body: string, kind: DecisionKind, status: DecisionStatus, 
/**
 * Seconds since the epoch.
 */
created: number, updated: number, supersedes?: number | null, superseded_by?: number | null, 
/**
 * The user wants its body in every session's block. Only a
 * human sets it, as only a human accepts.
 */
pinned?: boolean, 
/**
 * Path globs relative to the project root (`crates/valkyrie-tui/**`) it
 * applies to: its body reaches an agent when it first touches
 * a file in them. Empty: it holds everywhere, and has no file of its own.
 */
scope?: Array<string>, 
/**
 * A scope proposed for it once, waiting on the user.
 */
proposed_scope?: Array<string> | null, 
/**
 * Its scope is settled: it was recorded with one, or a scope was proposed
 * for it once, so `valk decisions scope --propose` passes it over.
 */
scope_asked?: boolean, provenance: Provenance, fresh: Freshness, };

/**
 * One active decision in the review queue, with its evidence (backlog #550).
 * The queue comes sorted: what needs a look first, the quiet ones last.
 */
export type DecisionCard = { decision: Decision, group: CardGroup, 
/**
 * When the user last stood behind it (accepted or kept), seconds.
 */
accepted: number, 
/**
 * What the user said that it came from, when it was learned from them.
 */
quote?: string | null, 
/**
 * Sessions it reached in the last 90 days, and in how many it was read whole
 * on request.
 */
sessions: number, reads: number, 
/**
 * A policy's overrides since it was accepted, when it kept going.
 */
overridden?: PolicyOverrides | null, 
/**
 * Times the user said it again since accepting it, newest first.
 */
restated?: Array<Restatement>, 
/**
 * Said again in enough sessions that it isn't landing, as health counts
 * it: what puts a restated card in "Needs a look". One alone doesn't.
 */
restated_flagged?: boolean, 
/**
 * In how many sessions the failure it came from happened since.
 */
recurred?: number, 
/**
 * How the files it's about changed since it was confirmed.
 */
churn?: string | null, 
/**
 * Why it's past its review date, when it is.
 */
past_review?: string | null, 
/**
 * Days no session got it while others worked in the project.
 */
unserved?: number | null, };

/**
 * What sort of thing a decision records. Constraints rank first when injected; a
 * skill is a procedure, listed by title and read in full when needed;
 * a policy picks a template Valkyrie's hooks enforce, its body
 * settings, not prose.
 */
export type DecisionKind = "decision" | "constraint" | "pattern" | "gotcha" | "fix" | "skill" | "policy";

export type DecisionStatus = "proposed" | "active" | "rejected" | "superseded" | "retired";

/**
 * A doc the user deleted, kept so it can be put back.
 */
export type DeletedDoc = { 
/**
 * What `UndeleteDoc` takes.
 */
token: string, 
/**
 * When it was deleted, in seconds.
 */
at: number, 
/**
 * Where it was, relative to the docs folder.
 */
path: string, title: string, };

export type Digest = { 
/**
 * The window (ms since the epoch).
 */
since_ms: number, until_ms: number, 
/**
 * `since_ms` is when you were last gone, not a time you gave.
 */
away: boolean, by: DigestGroup, 
/**
 * Most urgent first, then most recent.
 */
entries: Array<DigestEntry>, 
/**
 * What only you can do (backlog #358), as `needs_order` has it.
 */
moves?: Array<Move>, 
/**
 * The same, as markdown to paste: a standup, a message.
 */
markdown: string, };

/**
 * One agent session in the window.
 */
export type DigestEntry = { 
/**
 * Its event log's name (`<created ns>-<id>`): stable across daemon restarts.
 */
key: string, 
/**
 * The live session, while it runs in this daemon.
 */
session?: number | null, 
/**
 * The repository's folder name, or the directory's outside git.
 */
repo: string, cwd?: string | null, 
/**
 * `claude`, `codex`, ...
 */
agent: string, 
/**
 * What it was about, one line: its backlog item, topic, name or first prompt.
 */
what: string, item?: number | null, branch?: string | null, pr?: string | null, outcome: Outcome, 
/**
 * Why that outcome, one line ("PR #12 merged", "CI red on PR #9: lint").
 */
detail: string, 
/**
 * The agent's own last line, when it said one.
 */
summary?: string | null, 
/**
 * Prompts it was given in the window.
 */
prompts: number, 
/**
 * First and last activity in the window (ms since the epoch).
 */
first_ms: number, last_ms: number, 
/**
 * When it ended, if it did.
 */
ended_ms?: number | null, 
/**
 * Where its work is, checked against the facts (backlog #355): its agent's
 * wrap-up with the marks, or the facts' own line without one.
 */
work?: Work | null, 
/**
 * Which of the digest's groups it's under (backlog #358).
 */
lane: Lane, 
/**
 * It was a chat (backlog #452).
 */
chat?: boolean, 
/**
 * The job it was an unattended run of, as its report names it (backlog
 * #529). Runs logged before that don't say.
 */
job?: string | null, };

/**
 * How the digest is grouped.
 */
export type DigestGroup = "repo" | "day";

/**
 * A doc as listed or read.
 */
export type Doc = { 
/**
 * Its `valk-id`; 0 for a file of the user's that hasn't been read through
 * Valkyrie yet.
 */
id: number, kind: DocKind, title: string, 
/**
 * Relative to the docs folder.
 */
path: string, 
/**
 * What the web app opens it by: its `valk-id`, or for one of the
 * user's own docs with no id, a handle the daemon made from its path. Never a
 * path itself. Only in a list or a web read.
 */
key?: string, 
/**
 * An agent wrote or edited it since the user last opened the Docs list. Only
 * in a list.
 */
unread?: boolean, 
/**
 * The agent that wrote it, or `human`.
 */
by: string, created: string, session?: string | null, commit?: string | null, item?: number | null, repo?: string | null, 
/**
 * Who edited it since, one line each.
 */
edited?: Array<string>, 
/**
 * The whole file's hash, which an edit names as its base; with `text` only.
 */
hash?: string | null, 
/**
 * The whole file, front matter and all; only when read or written.
 */
text?: string | null, };

/**
 * A comment the user left on a doc, or on one block of it.
 */
export type DocComment = { 
/**
 * Its number within the doc, from 1.
 */
id: number, 
/**
 * When it was left, in seconds.
 */
at: number, 
/**
 * The block it's about, as it read then; none for the whole doc.
 */
quote?: string | null, text: string, state: CommentState, 
/**
 * The session it was told to, by name.
 */
sent_to?: string | null, 
/**
 * When it last changed state, in seconds.
 */
changed: number, };

/**
 * What a doc is for. A front matter field, not a folder, so agents never pick one.
 */
export type DocKind = "plan" | "research" | "report" | "note";

/**
 * One of a doc's past versions: the file as it was before an edit
 * replaced it.
 */
export type DocVersion = { 
/**
 * What `DocHistory` and `RestoreDoc` name it by.
 */
version: string, 
/**
 * When it was replaced, in seconds.
 */
at: number, 
/**
 * Who wrote it: its last `edited` line, or its author.
 */
by: string, 
/**
 * Its size in bytes.
 */
size: number, };

/**
 * What a line of the digest opens (backlog #358): one tap or Enter acts on it.
 */
export type Door = { "to": "session", id: number, }
  | { "to": "resume", key: string, }
  | { "to": "pr", url: string, }
  | { "to": "doc", id: number, }
  | { "to": "item", id: number, };

export type FileDiff = { path: string, from?: string | null, status: Change, added: number, removed: number, binary: boolean, 
/**
 * The hunks, from the first `@@`.
 */
patch: string, 
/**
 * The patch was cut.
 */
cut: boolean, };

/**
 * A path mentioned in chat or a pane that passed the checks: what was written,
 * and the file it names.
 */
export type FileMention = { given: string, path: string, 
/**
 * The key of the doc it is, for a path in the docs folder (backlog #385):
 * it opens as that doc, and `path` is only what was written.
 */
doc?: string | null, };

/**
 * One thing a check found.
 */
export type Finding = { 
/**
 * In a few words, for the row: `2 dead sockets`.
 */
title: string, 
/**
 * Each thing it's about, a line each: a path, a pid.
 */
lines?: Array<string>, 
/**
 * What to do about it, when `valk doctor --fix` doesn't: a command, or a
 * sentence.
 */
todo?: string | null, 
/**
 * `valk doctor --fix` puts it right.
 */
fixable: boolean, 
/**
 * Worth the user's time. Else only said by the command (an update that
 * waits for the agents to finish), never on Home nor in its exit code.
 */
problem: boolean, 
/**
 * What it's about, stable while its numbers move: hiding the row holds
 * until one turns up that wasn't there.
 */
ids?: Array<string>, };

/**
 * A watcher's flag on an idle session: the reason the queue shows,
 * and the one step the supervisor proposes for it.
 */
export type Flag = { 
/**
 * "PR #98 conflicts with main", "CI red on PR #101: windows".
 */
reason: string, 
/**
 * The pull request it's about.
 */
pr: string, 
/**
 * The status transition the flag raised: `TakeStep` names it, so a tap on a
 * flag that has moved on does nothing.
 */
seq: number, 
/**
 * `None` while the supervisor works out which step to offer (`working`), and
 * once one was taken or the user left the flag.
 */
step?: Step | null, 
/**
 * The supervisor is still working out its step (the flake call can take a
 * while).
 */
working?: boolean, 
/**
 * For a conflict between live agents that won't settle (backlog #350): the
 * file and each side's version of the lines, to show side by side. Its step
 * is `reassign`, its alternative `combine`, and `leave` lets both run.
 */
conflict?: Conflict | null, };

/**
 * A folder whose sessions get a profile other than `Full` unless their spawn
 * names one (backlog #453).
 */
export type FolderProfile = { path: string, label: string, profile: ContextProfile, };

/**
 * Whether the daemon updates itself (backlog #377, #473), and how it's going.
 */
export type FollowMainState = { 
/**
 * `follow_main` in `settings.toml`.
 */
on: boolean, 
/**
 * How this install updates: `stable` (downloads the latest release), `edge`
 * (downloads the edge release) or `source` (pulls and builds its checkout).
 * None where it can't (Windows, or not the daemon serving this machine).
 */
install?: string | null, 
/**
 * One line on what it last did or waits for: "on main abc1234", "building
 * abc1234", "checkout is on feat/x, not main".
 */
status?: string | null, };

/**
 * Whether a decision may be out of date (DESIGN §6.4).
 */
export type Freshness = { 
/**
 * When a human last said it holds (seconds); 0: when it was made active.
 */
confirmed: number, 
/**
 * Days after `confirmed` that it's due for review again, for decisions about
 * things that change (versions, endpoints).
 */
review_every?: number | null, 
/**
 * Files it's about, relative to the project root: if they change a lot, it may
 * no longer hold.
 */
anchors?: Array<string>, 
/**
 * Why it should be looked at again, when it should; worked out by the daemon,
 * never stored.
 */
review?: string | null, };

/**
 * A start or a wake-up held back.
 */
export type HeldStart = { 
/**
 * For a person: `#12 Fix login`, `a prompt to api`.
 */
what: string, 
/**
 * The session whose typed keys wait, pressed once there's room.
 */
session?: number | null, since_ms: number, };

/**
 * The host listener for the user's other machines: `host_listen`
 * and `host_port`, and where it listens or why it doesn't.
 */
export type HostListenState = { 
/**
 * `host_listen` in `settings.toml`, off by default.
 */
on: boolean, 
/**
 * `host_port`, 7879 unless set.
 */
port: number, 
/**
 * The tailnet addresses it binds, as `ip:port`; empty when it doesn't.
 */
addrs: Array<string>, 
/**
 * Why it isn't listening while on: Tailscale missing or logged out, the
 * web server off, a development daemon.
 */
note?: string | null, };

export type Intent = { 
/**
 * The problem, and who has it.
 */
why?: string, 
/**
 * The result, in plain words.
 */
see?: string, 
/**
 * Separate checks. A check is its text: proof names it, as `same_check` compares.
 */
done_when?: Array<string>, 
/**
 * Where it stops.
 */
not_doing?: Array<string>, 
/**
 * What whoever wrote it decided for the user.
 */
assumed?: Array<string>, 
/**
 * `human`, or the agent that wrote it. The daemon fills in this and the rest,
 * whatever a client sends.
 */
by: string, 
/**
 * The agent's session on the daemon `boot`, since two can both be `claude`.
 */
session?: number | null, boot: number, 
/**
 * Seconds since the epoch.
 */
at: number, 
/**
 * Set on a draft that changes an agreed intent (backlog #746): what it changes.
 * The parts above are then the whole as it would read.
 */
edits?: Array<IntentEdit>, };

/**
 * What the user made of a change (backlog #746), kept on the item until the agent
 * that proposed it was told.
 */
export type IntentAnswer = { accepted: boolean, 
/**
 * The agent's session, on the daemon `boot`.
 */
session: number, boot: number, };

/**
 * One line added (`was` empty), dropped (`now` empty) or reworded.
 */
export type IntentEdit = { part: IntentPart, was?: string, now?: string, };

export type IntentPart = "why" | "see" | "done_when" | "not_doing" | "assumed";

export type Item = { 
/**
 * Numbered from 1 across every project, so `valk todo launch 12` needs no folder.
 * The key everything stores and sends; what people read and type is `number`.
 */
id: number, 
/**
 * The number within its repository, from 1: the `#N` a person sees. Items with
 * no repository share one count. 0 only on an item written before there were
 * numbers; the backlog fills those in when it loads them.
 */
number: number, title: string, body: string, 
/**
 * What it's for (backlog #731), the user's or accepted by them: it goes into
 * briefs beside the body, which it never rewrites.
 */
intent?: Intent | null, 
/**
 * One an agent wrote that the user hasn't accepted: in no brief, and withheld
 * from every agent but its author (ADR-0007).
 */
intent_draft?: Intent | null, 
/**
 * The user's answer to a change of its intent, until its agent hears it.
 */
intent_answer?: IntentAnswer | null, 
/**
 * The agent refining it (backlog #732), while its session lives.
 */
refining?: Refining | null, 
/**
 * Its last open piece shipped or was dropped while it was held (`held`): it ships
 * once that ends with no new intent.
 */
ship_due?: boolean, 
/**
 * Whether it's what the user meant (backlog #747): on one that shipped with an
 * accepted intent and isn't a piece.
 */
meant?: Meant | null, 
/**
 * The commit its pull request merged as, into another branch than the default
 * one, until that commit is in the default branch.
 */
lands?: string | null, 
/**
 * The item the user said wasn't what they meant, which filed this one.
 */
not_meant?: number | null, kind: ItemKind, status: ItemStatus, priority: Priority, 
/**
 * Where the user put it by hand (backlog #579), which it sorts by instead of
 * its priority; the priority stays as it is, and changing it clears this.
 */
place?: Placed | null, 
/**
 * Items to finish first. Advisory: one still open sorts this below the ready
 * ones and is named in its brief, but nothing refuses a take or launch.
 */
blocked_by?: Array<number>, 
/**
 * The item it's a piece of (backlog #235): one level deep, in the same
 * repository. A child is a whole item of its own (branch, pull request,
 * ship); the parent groups them, and ships itself once every child is shipped
 * or dropped and its own pull request, if it has one, has merged.
 */
parent?: number | null, 
/**
 * Its pull request merged while some of its children were still open: it
 * waits for them instead of shipping.
 */
pr_merged?: boolean, 
/**
 * The repository it's for; `None` until one is picked.
 */
project?: string | null, 
/**
 * Screenshots and files, copied into the backlog's own folder.
 */
attachments?: Array<string>, 
/**
 * `human`, or the agent that wrote it down.
 */
by: string, 
/**
 * Sessions started on it, oldest first. Ids are only meaningful to the daemon
 * that started them: a restarted one reuses them, so clients match on `boot`.
 */
sessions?: Array<number>, 
/**
 * The daemon `boot` that `sessions` belong to.
 */
boot: number, 
/**
 * Those of `sessions` that took it (`valk todo take`) rather than being
 * launched on it: open to any agent, so their notes stay out of the brief.
 */
taken?: Array<number>, 
/**
 * When each of `sessions` last took or was launched on it, in seconds: the
 * item a session is on is the one it joined last, which a note on an older
 * one doesn't change (`updated` does). Pairs, not a map: a map's number keys
 * are strings in JSON, which a tagged message can't read back as numbers.
 */
joined?: Array<[number, number]>, 
/**
 * The branch and checkout its first launch made, reused by later ones; or
 * the branch a take recorded (`branch_taken`), with no checkout.
 */
branch?: string | null, 
/**
 * `branch` was set by `valk todo take`, not a launch: the user may replace it.
 */
branch_taken?: boolean, checkout?: string | null, 
/**
 * The pull request, an `https://` URL, as `valk todo take --pr` recorded it.
 */
pr?: string | null, 
/**
 * The daemon last read `pr` as closed without merging: it waits for the user
 * to drop or relaunch the item. Cleared when the PR reads open again, or a
 * take records another.
 */
pr_closed?: boolean, 
/**
 * Why the last session on it ended partway ("interrupted", "uncommitted
 * changes"), kept once the session is gone (backlog #698). Cleared when a
 * session starts on it, or its last one ends with nothing left undone.
 */
stopped?: string | null, 
/**
 * The daemon `boot` and session of the agent that wrote it down (`valk todo
 * add`, with or without `--take`). That session may take it while it's still
 * proposed: its own find, which the user said to go ahead with in that
 * session, or its own work tracked.
 */
filed_by?: [number, number] | null, 
/**
 * Shipped or dropped while still proposed: the user never accepted it, so
 * reopening it makes it proposed again rather than open.
 */
unaccepted?: boolean, 
/**
 * Accepted through the plan doc with this id (backlog #364): a piece the
 * plan's session filed under the plan's item after the user approved it.
 */
via_plan?: number | null, 
/**
 * The user keeps this piece for themselves (backlog #572): no agent but the
 * one on it launches it, types into it or drops it, and Valkyrie starts and
 * reviews nothing on it. Set by the user only (`ItemChange::Mine`), on a piece
 * of a feature; read it through `kept`.
 */
mine?: boolean, 
/**
 * On a feature: whether a second agent reviews its pieces' pull requests
 * (backlog #635), over the `piece_reviews` setting, which holds without one.
 * Set by the user only (`ItemChange::Reviews`).
 */
reviews?: boolean | null, 
/**
 * Handoffs left on it, oldest first: what an agent did and what's left, or
 * the user's own.
 */
notes?: Array<ItemNote>, 
/**
 * The steps recorded on it (backlog #733), without their proof. `None` from a
 * daemon that keeps none.
 */
steps?: ItemSteps | null, 
/**
 * The agent and model its last launch ran: the next launch of that agent
 * keeps the model unless it's given another.
 */
launch?: ItemLaunch | null, 
/**
 * Seconds since the epoch.
 */
created: number, updated: number, };

export type ItemChange = { "do": "edit", title?: string | null, body?: string | null, kind?: ItemKind | null, cwd?: string | null, priority?: Priority | null, 
/**
 * The whole list, replacing the one it has; empty clears it.
 */
blocked_by?: Array<number> | null, 
/**
 * The item it's a piece of (protocol 46); `0` makes it stand alone again.
 */
parent?: number | null, }
  | { "do": "status", status: ItemStatus, }
  | { "do": "accept", mark: string, }
  | { "do": "return" }
  | { "do": "mine", on: boolean, }
  | { "do": "reviews", on: boolean, }
  | { "do": "place", to: PlaceAt, }
  | { "do": "intent", intent: Intent, draft?: Intent | null, 
/**
 * As `AcceptIntent` has it, for the draft it settles.
 */
pieces?: Array<SeenPiece> | null, }
  | { "do": "change_intent", edits: Array<IntentEdit>, }
  | { "do": "accept_intent", draft: Intent, 
/**
 * The proposed pieces on screen with it (backlog #732), accepted with it:
 * refused if they aren't the ones there now. `None` from a client that
 * shows none leaves them proposed.
 */
pieces?: Array<SeenPiece> | null, }
  | { "do": "discard_intent", draft: Intent, pieces?: Array<SeenPiece> | null, }
  | { "do": "meant", answer: MeantAnswer, words?: string, };

/**
 * What an item's checkout holds, read from git rather than taken from the agent.
 */
export type ItemFacts = { branch: string, 
/**
 * Commits on it that the repository's own checkout doesn't have.
 */
ahead: number, 
/**
 * The newest of them, `<short hash> <subject>`, at most ten.
 */
commits: Array<string>, 
/**
 * `git diff --shortstat` against where it started, e.g. `3 files changed, 40
 * insertions(+), 2 deletions(-)`; empty when nothing changed.
 */
diff: string, 
/**
 * Files changed or untracked but not committed.
 */
dirty: number, };

/**
 * What sort of work an item is; it picks the brief its agent starts with.
 */
export type ItemKind = "bug" | "feature" | "chore" | "spike" | "debt";

/**
 * What an item was last launched with.
 */
export type ItemLaunch = { 
/**
 * `claude` or `codex`.
 */
agent: string, 
/**
 * Empty for the agent's own default.
 */
model?: string, };

export type ItemNote = { 
/**
 * Seconds since the epoch.
 */
at: number, 
/**
 * `human`, or the agent that left it.
 */
by: string, text: string, 
/**
 * Left by an agent on an item it took rather than was launched for: shown,
 * but never put into a launch's brief (ADR-0007).
 */
taken?: boolean, 
/**
 * Left by an agent on an item it was neither launched for nor took, from
 * work elsewhere: shown, never in a brief, and kept out of the prompts that
 * judge the item. `taken` is set with it, so older builds keep it out of a
 * brief too.
 */
aside?: boolean, 
/**
 * For an aside, the item that agent was on, when it was on one.
 */
from?: number | null, 
/**
 * `from`'s number in its repository, as people know it; 0 on a note from
 * before numbers, which then shows the id.
 */
from_number?: number, };

export type ItemStatus = "open" | "shipped" | "dropped" | "proposed";

/**
 * What an item carries of its steps.
 */
export type ItemSteps = { 
/**
 * How many records its file holds, approvals included: another means read it
 * again.
 */
count: number, 
/**
 * Each kind recorded, in `StepKind::ALL`'s order.
 */
stands?: Array<StepStands>, 
/**
 * An agent couldn't reproduce it, and nothing was recorded since (backlog #735):
 * read it through `Item::unreproduced`.
 */
unreproduced?: Unreproduced | null, 
/**
 * The mockup that stands, answered or not (backlog #734).
 */
mockup?: Mockup | null, };

/**
 * One scheduled job, as the user defined it.
 */
export type Job = { 
/**
 * Unique among the daemon's jobs; its reports carry it.
 */
name: string, 
/**
 * Five fields (minute hour day-of-month month day-of-week) in the daemon's
 * local time, or `@hourly`, `@daily`, `@weekly`, `@monthly`, `@yearly`.
 */
cron: string, 
/**
 * Where it runs.
 */
folder: string, 
/**
 * Its session's steering (#453); `None`: the folder's default.
 */
profile?: ContextProfile | null, push: PushPolicy, 
/**
 * Seconds before a run is killed and reported as timed out; `None`:
 * `DEFAULT_TIMEOUT_SECS`.
 */
timeout_secs?: number | null, 
/**
 * Paused: its fires pass without a run, and none is owed on resume.
 */
paused?: boolean, 
/**
 * A run that exits 0 with nothing to say (empty output, trimmed; an
 * agent's final reply) files no report and pushes nothing (backlog #514).
 * Its history row still records it, marked quiet. A failure, a timeout or
 * any output reports as usual.
 */
quiet?: boolean, 
/**
 * Where its reports go, whatever its folder (backlog #526): `None`, by the
 * folder (the chat folder or outside every listed repo: Chat; inside a
 * listed repo: the Inbox).
 */
reports?: Place | null, run: JobRun, };

/**
 * What `ClientMsg::Jobs` asks.
 */
export type JobAction = { "do": "list" }
  | { "do": "put", job: Job, replace: boolean, }
  | { "do": "remove", name: string, }
  | { "do": "pause", name: string, paused: boolean, }
  | { "do": "run", name: string, retry: boolean, }
  | { "do": "history", name?: string | null, }
  | { "do": "propose", job: Job, replace: boolean, }
  | { "do": "answer", id: number, approve: boolean, job?: Job | null, };

/**
 * Where a run's credentials come from. Valkyrie never keeps them: a file is
 * read when the job fires and its values go only to the run's environment.
 */
export type JobEnv = "inherit" | { "file": string };

/**
 * A job an agent drafted (backlog #522): kept, never scheduled, until the
 * user approves it in Needs you, which is what adds or changes the job.
 * Adding or changing a job straight away stays the user's (#479).
 */
export type JobProposal = { 
/**
 * Unique and increasing, never reused.
 */
id: number, 
/**
 * The job as it would be added, or as the edit would leave it.
 */
job: Job, 
/**
 * An edit: the job as it stood when this was proposed, to show the
 * change. Approving is refused once the job is no longer this. `None`: a
 * new job.
 */
was?: Job | null, 
/**
 * The agent that proposed it: `claude`, `an unattended run`.
 */
by: string, 
/**
 * Its session and that session's `created_unix`, when known. A newer
 * proposal from the same session replaces this one.
 */
session?: [number, number] | null, 
/**
 * That session's name, as it was then.
 */
session_name?: string | null, 
/**
 * ms since the epoch.
 */
made_ms: number, };

/**
 * What a fire runs.
 */
export type JobRun = { "kind": "agent", 
/**
 * `claude`, `codex` or `pi`.
 */
agent: string, 
/**
 * Pinned per job: the agent's own model name. For pi on a local
 * server, `provider/id` from pi's own `models.json`.
 */
model: string, 
/**
 * Run once more on this model, at once, when a run fails because its
 * model server can't be reached (backlog #454). That run files its own
 * report, beside the unreachable one; it never falls back again.
 */
fallback_model?: string | null, 
/**
 * The prompt, or `@path` (relative to the folder) to read it from
 * that file when the job fires.
 */
prompt: string, 
/**
 * The account it runs as. Required: there is no default.
 */
env: JobEnv, 
/**
 * Claude's `--permission-mode`, or Codex's `--sandbox` (`read-only`
 * unless given). Never a bypass unless named.
 */
permission?: string | null, 
/**
 * The tools it may use (Claude's `--allowedTools`, pi's `--tools`).
 * Empty: none beyond the agent's read-only defaults; pi gets none.
 */
allowed_tools?: Array<string>, 
/**
 * Claude's `--mcp-config` (with `--strict-mcp-config`).
 */
mcp_config?: string | null, }
  | { "kind": "command", argv: Array<string>, env: JobEnv, };

/**
 * One run of a job: a fire that started a session, or one that couldn't.
 */
export type JobRunRecord = { 
/**
 * Unique and increasing, never reused.
 */
id: number, job: string, trigger: Trigger, 
/**
 * ms since the epoch.
 */
started_ms: number, 
/**
 * ms since the epoch; `None` while it runs.
 */
ended_ms?: number | null, 
/**
 * Its session and that session's `created_unix`; none if it never started.
 */
session?: [number, number] | null, 
/**
 * The program's exit code, if it exited with one.
 */
exit?: number | null, 
/**
 * `None` while it runs.
 */
ok?: boolean | null, 
/**
 * Why it isn't ok: "timed out after 30 min", "skipped: still running".
 */
why?: string | null, 
/**
 * The report it filed (#450).
 */
report?: number | null, 
/**
 * It ended ok with nothing to say, on a quiet job, so it filed no report
 * (backlog #514).
 */
quiet?: boolean, usage?: RunUsage | null, };

/**
 * A job with what the scheduler knows about it.
 */
export type JobView = { job: Job, 
/**
 * Its next fire (ms since the epoch); none when paused or the line never
 * fires.
 */
next_ms?: number | null, 
/**
 * A run is due but waits: the week's quota is spent (backlog #706).
 */
held?: QuotaHeld | null, 
/**
 * Its latest run.
 */
last?: JobRunRecord | null, };

export type JsonValue = number | string | boolean | Array<JsonValue> | { [key in string]: JsonValue } | null;

/**
 * An open item with a branch that `ShipMerged` left open, and why.
 */
export type KeptItem = { id: number, 
/**
 * Its number in its repository; 0 for an item that's gone.
 */
number: number, title: string, 
/**
 * `not merged`, `branch fix/x not found`, `no commits of its own`, …
 */
why: string, };

/**
 * One repository a picker offers: a main checkout's root, never a worktree.
 */
export type KnownRepo = { path: string, 
/**
 * `~/repos/valkyrie`, as it reads.
 */
label: string, 
/**
 * Added by hand, rather than found.
 */
added: boolean, };

/**
 * The retro's lesson on one past-session moment, stored in
 * `<state dir>/context/<project>/labels.json`. Keyed by the failed tool call:
 * relabelling a moment replaces its lesson, so two never sit side by side.
 */
export type Label = { 
/**
 * The Claude conversation the moment is in.
 */
conversation: string, 
/**
 * The failed call's id (`toolu_…`): what the label is keyed by.
 */
call: string, 
/**
 * The lesson: a title on the first line, then a sentence or two.
 */
text: string, 
/**
 * The failure signature of the moment, as `failures.jsonl` has it.
 */
sig: string, 
/**
 * `valkyrie` for the retro's.
 */
by: string, 
/**
 * The Valkyrie session it was written in, or `none`.
 */
session: string, 
/**
 * The checkout's `HEAD` when it was written.
 */
commit: string | null, 
/**
 * The files its text names, found when it was written.
 */
anchors: Array<string>, created: number, };

/**
 * What forgetting a label leaves in `labels-forgotten.jsonl`, so the retro
 * doesn't write it again. The text is gone: only hashes of its
 * words are kept, enough to recognise it.
 */
export type LabelTombstone = { conversation: string, call: string, sig: string, 
/**
 * Hashes of the words that carry its meaning, sorted.
 */
words: Array<string>, 
/**
 * `agent` or `user`.
 */
by: string, session: string, at: number, };

/**
 * The digest's groups under "your moves", in order (doc 14 §4).
 */
export type Lane = "in_flight" | "waiting_on_ci" | "finished";

/**
 * A ready item the supervisor offers to start: open,
 * nobody on it, its blockers shipped or dropped (or the model judged it doesn't
 * need the one left), with room under the repository's `max_running`. One per
 * repository at most. The user starts it or leaves it (`ClientMsg::AnswerLaunch`);
 * once they've started two this way, a policy can start them without asking.
 */
export type LaunchOffer = { 
/**
 * Changes whenever the repository's offer is replaced, so an answer meant for
 * an older one is refused.
 */
id: number, 
/**
 * The repository's root.
 */
project: string, item: number, 
/**
 * The item's number in its repository, as people know it.
 */
number: number, 
/**
 * The item's title, for a push or a banner.
 */
title: string, 
/**
 * The agent and model it starts on: the item's last launch, else claude on
 * its own default model.
 */
agent: string, model?: string, 
/**
 * One line: why this item, now.
 */
why: string, 
/**
 * Unfinished blockers the model judged it doesn't need first.
 */
waived?: Array<number>, 
/**
 * Seconds since the epoch.
 */
made: number, 
/**
 * No policy starts it until the quota resets; the user still can (backlog
 * #306; optional, so no protocol bump).
 */
held?: QuotaHeld | null, };

/**
 * A lesson as Memory's Lessons tab lists it (#425): the label, the project it's
 * in, and why it may be out of date.
 */
export type Lesson = { 
/**
 * The project's root, where `valk sessions forget` runs for it.
 */
project: string, label: Label, 
/**
 * A file it names was deleted or changed a lot since it was written.
 */
stale: string | null, };

/**
 * A disk running low on space.
 */
export type LowDisk = { 
/**
 * A folder on it the daemon looked at: its state folder or a repository.
 */
path: string, 
/**
 * Bytes free for an ordinary user, and the disk's size.
 */
free: number, total: number, };

/**
 * What the machine had when the daemon last held something back.
 */
export type LowMemory = { 
/**
 * Bytes the kernel says programs can still take, and the machine's memory.
 */
available: number, total: number, 
/**
 * Agents wait while less than this would be left (`memory_hold`).
 */
hold: number, 
/**
 * Bytes set aside for agents started or woken in the last few minutes, whose
 * builds haven't taken them yet.
 */
reserved: number, 
/**
 * What waits, oldest first; never empty.
 */
held: Array<HeldStart>, };

/**
 * The question on a shipped item, and what the user said. Times in seconds.
 */
export type Meant = { 
/**
 * When its work was in the default branch; `None` while some of it is still on
 * its way there.
 */
asked?: number | null, answer?: MeantAnswer | null, 
/**
 * When it was answered.
 */
at?: number | null, 
/**
 * The item a no filed, by its id.
 */
item?: number | null, };

export type MeantAnswer = "yes" | "no" | "dismissed";

/**
 * The newest mockup on an item, as the item carries it.
 */
export type Mockup = { 
/**
 * The `WorkStep.id` an answer names: refused once there's a newer one.
 */
step: number, 
/**
 * Seconds since the epoch.
 */
at: number, by: string, state: MockupState, 
/**
 * What the user said with their answer.
 */
comment?: string, 
/**
 * They answered, and no agent was told yet.
 */
unheard?: boolean, };

/**
 * Whether the user answered a mockup, and how.
 */
export type MockupState = "waiting" | "approved" | "changes" | "unknown";

/**
 * Terminal modes a client must mirror on its own terminal so that the raw input
 * bytes it forwards are encoded the way the program expects.
 */
export type Modes = { app_cursor: boolean, app_keypad: boolean, bracketed_paste: boolean, focus_events: boolean, alt_screen: boolean, 
/**
 * Mouse reporting the program asked for (1000/1002/1003) and its encoding
 * (1006 SGR, 1005 UTF-8). With none, the client may use the mouse itself.
 */
mouse_click: boolean, mouse_drag: boolean, mouse_motion: boolean, mouse_sgr: boolean, mouse_utf8: boolean, 
/**
 * 1007: the wheel scrolls by sending arrow keys in the alternate screen.
 */
alt_scroll: boolean, };

/**
 * One thing only you can do, from every session that said it (backlog #358).
 */
export type Move = { kind: MoveKind, 
/**
 * The action, a verb and its object: "merge PR #381".
 */
text: string, 
/**
 * What the work is about: the first session's `what`.
 */
what: string, door: Door, 
/**
 * Nothing waits on it, so it's listed last and counted nowhere (backlog #747).
 */
quiet?: boolean, 
/**
 * The entries (`key`) it came from, the most recent first.
 */
from: Array<string>, 
/**
 * The running sessions it waits on you in, the most recent first (backlog #760):
 * Alt-n goes to them. Only in the queue's push. Additive.
 */
sessions?: Array<number>, 
/**
 * Where the facts say otherwise: "⚠ says merge-ready, CI red".
 */
marks?: Array<string>, 
/**
 * Its most recent session's last activity (ms).
 */
last_ms: number, 
/**
 * When it began to wait (ms), if that's before `last_ms`: another session had
 * said it already (backlog #758).
 */
since_ms?: number | null, 
/**
 * How many unfinished items wait behind it (`held_up`).
 */
holds?: number, 
/**
 * Something to accept (backlog #745): it's read and answered there, never from
 * the row alone.
 */
ask?: Ask | null, };

/**
 * What kind of move is on you (doc 14 §4).
 */
export type MoveKind = "answer" | "approve" | "fix_ci" | "merge" | "ship" | "accept" | "other";

/**
 * A move out of a chat (backlog #497), as the chat keeps it: the session it
 * started and where.
 */
export type Moved = { session: number, 
/**
 * The folder it started in.
 */
cwd: string, };

/**
 * A decision as asked for by `valk decide`, the TUI or the web app.
 */
export type NewDecision = { 
/**
 * Any directory inside the project.
 */
cwd: string, title: string, body: string, kind: DecisionKind, 
/**
 * Ask for review even when a human records it.
 */
propose: boolean, supersedes?: number | null, 
/**
 * Review it again this many days after it's confirmed; `None`: chosen from
 * what it says (30 days for versions and URLs, else never).
 */
review_every?: number | null, 
/**
 * The session it was recorded from (`$VALK_SESSION`). A session running an
 * agent can only propose (ADR-0007 §4).
 */
session?: number | null, 
/**
 * Path globs it applies to; `None`: the paths its text names.
 */
scope?: Array<string> | null, };

/**
 * A doc to write. Who wrote it, and from which session and commit, the daemon
 * works out itself.
 */
export type NewDoc = { 
/**
 * Where the writer is: a doc from inside a repository goes in its folder.
 */
cwd: string, title: string, kind: DocKind, 
/**
 * Agent-level, at the top of the docs folder, wherever `cwd` is.
 */
global: boolean, body: string, };

/**
 * An image to copy into the item's folder.
 */
export type NewImage = { 
/**
 * On the daemon's machine.
 */
path: string, 
/**
 * `before`, `after`, `mockup`, or nothing.
 */
label: string, };

export type NewItem = { 
/**
 * May be empty: then the body's first line is the title.
 */
title: string, body: string, kind: ItemKind, priority?: Priority, blocked_by?: Array<number>, 
/**
 * The item it's a piece of; it goes in that item's repository, whatever `cwd` says.
 */
parent?: number | null, 
/**
 * A folder inside the repository it's for.
 */
cwd?: string | null, 
/**
 * Files to keep with it (an upload's path, or any file the daemon can read).
 */
attachments?: Array<string>, };

/**
 * One thing to show: a file's absolute path on the daemon's machine, or an
 * http(s) link.
 */
export type NewPicture = { what: string, label?: string, };

/**
 * A step as a client asks to record it; the daemon adds who, where from and when.
 */
export type NewStep = { kind: StepKind, outcome: StepOutcome, note: string, 
/**
 * Everything but images, which `images` names.
 */
proof: Array<StepProof>, images: Array<NewImage>, proves: Array<string>, commit: string | null, dirty: boolean, };

/**
 * Which ping sound a `Notify` makes, as the queue's own pings do: `request` for
 * something that needs you, `done` for something that finished.
 */
export type NoticeSound = "request" | "done";

/**
 * Where a session came from (backlog #497): the chat it was moved out of.
 * Kept across restore; both ends draw the link only while each names the
 * other, so an id a restart gave to another session never links.
 */
export type Origin = { session: number, kind: OriginKind, 
/**
 * The chat's name when it moved, so the link reads after the chat ends.
 */
name: string, };

/**
 * What a session came from.
 */
export type OriginKind = "chat" | "unknown";

/**
 * Where a session's work ended up. Declared most urgent first: lists sort by it.
 */
export type Outcome = "stuck" | "abandoned" | "waiting" | "working" | "shipped" | "done";

/**
 * One override of a policy: what the user said instead of letting it go on.
 */
export type Override = { 
/**
 * Seconds since the epoch.
 */
at: number, 
/**
 * `interrupted`, `reply` or `prompt`.
 */
how: string, 
/**
 * The repository it happened in, by its folder's name.
 */
repo: string, 
/**
 * The session's name when recorded, else its key.
 */
session: string, 
/**
 * What was said, quoted and redacted (`reply::quote`).
 */
said: string, };

export type Pane = { "t": "leaf", session: number, }
  | { "t": "split", axis: Axis, 
/**
 * `a`'s share of the room left after the divider, in `RATIO_SCALE`ths.
 */
ratio: number, a: Pane, b: Pane, };

/**
 * An agent session that has ended, as the history lists it (backlog #150).
 */
export type PastSession = { 
/**
 * When it started (ms since the epoch).
 */
started_ms: number, 
/**
 * Why it can't be resumed; `None`: it can.
 */
cannot?: string | null, 
/**
 * Its directory is gone: resuming adds its worktree back on this branch.
 */
regrow?: string | null, 
/**
 * A chat that ended on a reply nobody has opened since (backlog #498).
 */
unread?: boolean, 
/**
 * A chat Valkyrie ended after it idled (backlog #498): a reply resumes it.
 */
idled?: boolean, 
/**
 * A chat's moves out (backlog #505), oldest first, renumbered to the
 * sessions running them; `session: 0` where that session is gone.
 */
moved_to?: Array<Moved>, 
/**
 * Its event log's name (`<created ns>-<id>`): stable across daemon restarts.
 */
key: string, 
/**
 * The live session, while it runs in this daemon.
 */
session?: number | null, 
/**
 * The repository's folder name, or the directory's outside git.
 */
repo: string, cwd?: string | null, 
/**
 * `claude`, `codex`, ...
 */
agent: string, 
/**
 * What it was about, one line: its backlog item, topic, name or first prompt.
 */
what: string, item?: number | null, branch?: string | null, pr?: string | null, outcome: Outcome, 
/**
 * Why that outcome, one line ("PR #12 merged", "CI red on PR #9: lint").
 */
detail: string, 
/**
 * The agent's own last line, when it said one.
 */
summary?: string | null, 
/**
 * Prompts it was given in the window.
 */
prompts: number, 
/**
 * First and last activity in the window (ms since the epoch).
 */
first_ms: number, last_ms: number, 
/**
 * When it ended, if it did.
 */
ended_ms?: number | null, 
/**
 * Where its work is, checked against the facts (backlog #355): its agent's
 * wrap-up with the marks, or the facts' own line without one.
 */
work?: Work | null, 
/**
 * Which of the digest's groups it's under (backlog #358).
 */
lane: Lane, 
/**
 * It was a chat (backlog #452).
 */
chat?: boolean, 
/**
 * The job it was an unattended run of, as its report names it (backlog
 * #529). Runs logged before that don't say.
 */
job?: string | null, };

/**
 * One thing shown in a session.
 */
export type Picture = { 
/**
 * Counts up within the session's conversation and is never used again.
 */
id: number, kind: PictureKind, 
/**
 * What the agent called it, or the file's own name.
 */
label: string, 
/**
 * Seconds since the epoch.
 */
at: number, 
/**
 * A link's address; empty for a file.
 */
url?: string, };

export type PictureKind = "picture" | "page" | "link" | "unknown";

/**
 * The review a second agent gives a piece's green pull request (backlog #571),
 * as far as it bears on asking you to merge.
 */
export type PieceReview = { 
/**
 * You aren't asked to merge yet.
 */
holds: boolean, 
/**
 * Held, what it waits for ("review of PR #12"); else how it ended
 * ("reviewed", "not reviewed in time").
 */
note: string, 
/**
 * When that became so (ms since the epoch).
 */
since_ms: number, };

/**
 * Which half of the app a report belongs to (backlog #526, decision #107): a
 * project's reports stay in the Inbox, personal ones live in Chat. The daemon
 * that owns the run decides when it starts the run, and the report keeps it.
 */
export type Place = "project" | "personal";

/**
 * Where to put an item (`ItemChange::Place`), named by an item the user sees: the
 * daemon works out the position, so a list that's filtered or a moment old is enough.
 */
export type PlaceAt = { "at": "top" }
  | { "at": "before", id: number, }
  | { "at": "after", id: number, }
  | { "at": "priority" };

/**
 * Where an item sorts instead of by its priority and age.
 */
export type Placed = { 
/**
 * 0 above every priority, else 1 to 4: among the p0s to the p3s.
 */
band: number, 
/**
 * Lower is earlier. An unplaced item is at its id times 2^20.
 */
at: number, };

/**
 * Another agent's plan, apart from Claude's (backlog #468): `copilot` for the
 * Copilot plan, read from GitHub while a Copilot session runs.
 */
export type PlanQuota = { 
/**
 * The agent whose plan it is.
 */
plan: string, quota: Quota, };

/**
 * How often an active policy or habit was overridden since it was accepted,
 * and what the user did instead (backlog #309, protocol 59), from the
 * project's `policy.jsonl` (#308). Only policies that kept going at least once.
 */
export type PolicyOverrides = { 
/**
 * The policy's project root, `~user` for a habit.
 */
project: string, id: number, 
/**
 * Sessions that overrode it, of the sessions it kept going.
 */
overridden: number, blocked: number, 
/**
 * Overridden often enough that `valk decisions health` asks for a reword.
 */
flagged: boolean, 
/**
 * The latest overrides whose words were recorded, newest first.
 */
said: Array<Override>, 
/**
 * Older recorded overrides left out of `said`.
 */
older: number, 
/**
 * Overrides whose words weren't recorded (before #308, or not known).
 */
unsaid: number, };

/**
 * Where a pull request's review by people stands.
 */
export type PrApproval = { state: Approval, 
/**
 * Who it waits for: logins and teams. Empty when nobody was asked, and in any
 * state but `Waiting`.
 */
from?: Array<string>, 
/**
 * `Waiting` or `ChangesRequested` where the repository requires the review:
 * GitHub refuses the merge until it's given (backlog #816; optional, so no
 * protocol bump).
 */
required?: boolean, };

/**
 * The checks on a pull request's newest commit, commit statuses included.
 */
export type PrChecks = { done: number, 
/**
 * Those GitHub lists so far: a job that waits for another shows up once that
 * one is done. None: 0.
 */
total: number, 
/**
 * When the first started, seconds since the epoch; `None` while none has.
 */
started_at?: number | null, };

/**
 * The checks of the item a pull request is for, with their proof.
 */
export type PrProof = { 
/**
 * The item's id, which its images are asked for by.
 */
item: number, 
/**
 * The user hasn't accepted the item, so the checks are an agent's words.
 */
unaccepted?: boolean, 
/**
 * A change to its intent waits on the user (backlog #746): merging ships the
 * item without it. Said, and holds nothing.
 */
change_waits?: boolean, checks?: Array<CheckProof>, 
/**
 * The steps with something to show that name none of the checks, newest first.
 */
loose?: Array<number>, 
/**
 * The newest of each kind of those in a few words, Valkyrie's own.
 */
loose_says?: string, 
/**
 * Every step named above.
 */
steps?: Array<WorkStep>, 
/**
 * Why the steps couldn't be read; `checks` then say nothing of proof.
 */
error?: string | null, };

/**
 * One merge-ready pull request in a review run (backlog #365, doc 15 G4): what
 * the user reads before pressing merge, comment or skip.
 */
export type PrReview = { url: string, 
/**
 * Its title on GitHub; empty when `gh` didn't say.
 */
title: string, 
/**
 * What the PR poll last read of it: CI state, its place in the merge order
 * and the PRs it collides with.
 */
watched: WatchedPr, 
/**
 * Its session's wrap-up: what it did, what it says is left.
 */
handoff?: Wrap | null, 
/**
 * Its running session, which hears a comment; `None`: it has ended, and a
 * comment resumes it.
 */
session?: number | null, 
/**
 * Its diff against its base, as GitHub has it.
 */
files: Array<FileDiff>, 
/**
 * Files whose patch was left out to keep the reply small.
 */
omitted: number, 
/**
 * Why there's no diff (`gh` failed).
 */
diff_error?: string | null, 
/**
 * The proof for each of its item's checks (backlog #736); `None` when it has
 * no item or that has none (optional, so no protocol bump).
 */
proof?: PrProof | null, };

/**
 * An open pull request, as the poll read it.
 */
export type PrState = "green" | "pending" | "red" | "conflicting" | "unknown";

/**
 * How soon an item should be done: `P0` first. Within a lane, items are worked
 * in this order (`order`).
 */
export type Priority = "p0" | "p1" | "p2" | "p3";

/**
 * How a prompt typed into an agent went (`Prompt`).
 */
export type PromptSent = "began" | "queued" | "unsent";

/**
 * Where a decision came from.
 */
export type Provenance = { 
/**
 * `human`, or the agent that proposed it (`claude`, `codex`).
 */
by: string, 
/**
 * The session's name when it was recorded.
 */
session?: string | null, 
/**
 * The agent's own conversation id, to find the transcript.
 */
conversation?: string | null, 
/**
 * `HEAD` of the checkout it was recorded in.
 */
commit?: string | null, 
/**
 * The directory it was recorded in (a worktree, or below the root).
 */
cwd?: string | null, };

/**
 * When an unattended run's report buzzes the phone.
 */
export type PushPolicy = "always" | "on_failure" | "never" | "unknown";

/**
 * One device's pushes that its push service answered with a refusal.
 */
export type PushRefusals = { 
/**
 * The paired device's name.
 */
device: string, count: number, 
/**
 * When the first and the last were refused, in unix milliseconds.
 */
since_ms: number, last_ms: number, 
/**
 * The service's answer to the last: `400 Bad Request: BadWebPushTopic`.
 */
why: string, };

export type QueueItem = { session: number, name: string, 
/**
 * The name is the agent's topic, not one the user gave (`SessionInfo::auto_name`).
 */
auto_name?: boolean, cwd: string, status: AgentStatus, 
/**
 * What the supervisor flagged on this session's pull request after its last
 * stop, and the step it offers. Only while the session still
 * shows that flag.
 */
flag?: Flag | null, 
/**
 * The session's published status (`SessionInfo::report`).
 */
report?: string | null, 
/**
 * Its agent's last wrap-up (`SessionInfo::wrap`).
 */
wrap?: Wrap | null, 
/**
 * Where its work is, checked (`SessionInfo::work`).
 */
work?: Work | null, 
/**
 * How many unfinished items wait behind the one it's on (`held_up`).
 */
holds?: number, };

/**
 * The latest reading, from whichever Claude session last drew its status line.
 */
export type Quota = { 
/**
 * When it was read (seconds since the epoch): readings only come while a
 * Claude session, or a pi one on a Claude plan, runs, so a client shows how
 * old it is.
 */
at: number, 
/**
 * The plan's windows, shortest first.
 */
limits: Array<QuotaLimit>, };

/**
 * Work Valkyrie would start by itself that waits for the plan's quota to reset
 * (backlog #306). The user can still start it.
 */
export type QuotaHeld = { 
/**
 * One line: "the week's quota is at 100%".
 */
why: string, 
/**
 * When the window resets (seconds since the epoch), if said: a client shows
 * it in its own time zone.
 */
resets_at?: number | null, };

/**
 * One rate-limit window, e.g. the five-hour one or the week.
 */
export type QuotaLimit = { 
/**
 * Claude Code's own name for it: `five_hour`, `seven_day`, `seven_day_opus`, …;
 * for Copilot, GitHub's: `premium_interactions`, `chat`.
 */
name: string, 
/**
 * Share of the window used, 0 to 100.
 */
used: number, 
/**
 * When the window resets (seconds since the epoch), if said.
 */
resets_at?: number | null, };

/**
 * The agent refining an item. The daemon forgets it once its session is gone.
 */
export type Refining = { 
/**
 * The session, on the daemon `boot`.
 */
session: number, boot: number, 
/**
 * `claude`, or another agent an item can start.
 */
agent: string, 
/**
 * The throwaway checkout it reads the code in, on no branch.
 */
checkout: string, 
/**
 * Seconds since the epoch.
 */
at: number, 
/**
 * The user accepted, edited or discarded its draft: it closes once nobody is
 * using it. A newer draft from it takes this back.
 */
settled?: boolean, };

export type Reply = { "t": "done" }
  | { "t": "prompted", sent: PromptSent, }
  | { "t": "memory", low: LowMemory | null, }
  | { "t": "hello", protocol: number, 
/**
 * How many upgrade handoffs this daemon's sessions have been through.
 */
generation: number, 
/**
 * Identifies this daemon across handoffs: a restarted daemon (whose session
 * ids start over) has a different one.
 */
boot: number, 
/**
 * Started with `valk daemon --dev`: a throwaway daemon for development,
 * whose web server lets any browser in with the fixed `dev-token`.
 */
dev: boolean, 
/**
 * The binary the daemon runs as: a client following an upgrade restarts as
 * this one, so it ends up on the daemon's build whichever valk it started
 * from. `None` from a daemon before it.
 */
exe?: string | null, 
/**
 * The daemon's binary as `binary_id` gives it: a client with the same one
 * is its build. With `PROTOCOL` moving only on breaking changes, a match
 * there no longer means the same build. `None` from a daemon before it, or
 * where that's unknown (Windows).
 */
binary?: [number, number] | null, 
/**
 * The daemon's release, `CARGO_PKG_VERSION`: what a
 * connections screen shows for a host. `None` from a daemon before it.
 */
version?: string | null, }
  | { "t": "clients", clients: Array<ConnectedClient>, }
  | { "t": "presence", last_ms: number, }
  | { "t": "session", info: SessionInfo, }
  | { "t": "sessions", sessions: Array<SessionInfo>, 
/**
 * The tabs with more than one pane; every other session is a tab of its own.
 */
layouts: Array<Pane>, }
  | { "t": "hosts", hosts: Array<string>, 
/**
 * The machine new chats start on (backlog #530), one of `hosts` by
 * name; none is this one.
 */
chat_host?: string | null, }
  | { "t": "text", text: string, }
  | { "t": "bytes", data: string, }
  | { "t": "doctor", findings: Array<Finding>, fixed?: Array<string>, }
  | { "t": "pr_review", review: PrReview, }
  | { "t": "notified", watchers: number, }
  | { "t": "decision", decision: Decision, }
  | { "t": "decisions", decisions: Array<Decision>, }
  | { "t": "doc", doc: Doc, }
  | { "t": "doc_saved", doc: Doc, conflict?: boolean, }
  | { "t": "doc_history", versions: Array<DocVersion>, 
/**
 * The asked-for version's whole text.
 */
text?: string | null, }
  | { "t": "doc_deleted", token: string, }
  | { "t": "deleted_docs", docs: Array<DeletedDoc>, }
  | { "t": "doc_comments", comments: Array<DocComment>, 
/**
 * On a new comment: the running session it will be told to at its next
 * prompt; none when the session that wrote the doc is gone.
 */
to?: string | null, }
  | { "t": "docs", docs: Array<Doc>, 
/**
 * The docs folder.
 */
root: string, 
/**
 * How many an agent wrote or edited since the list was last opened.
 */
unread: number, 
/**
 * When it was listed, in seconds, for `DocsSeen`.
 */
at: number, }
  | { "t": "session_files", files: Array<SessionFile>, passing: Array<FileMention>, }
  | { "t": "pictures", pictures: Array<Picture>, }
  | { "t": "session_file_text", file: SessionFile, text: string, }
  | { "t": "item", item: Item, 
/**
 * What else happened, for the person who asked (a worktree taken away, or
 * why it was kept).
 */
note?: string | null, }
  | { "t": "turn", wrapped: boolean, worked: boolean, asking: boolean, }
  | { "t": "items", items: Array<Item>, 
/**
 * Ready items the supervisor offers to start (protocol 27).
 */
launches?: Array<LaunchOffer>, }
  | { "t": "supervisor_log", entries: Array<SupervisorEntry>, on: boolean, }
  | { "t": "web_server_state", state: WebServerState, }
  | { "t": "follow_main", state: FollowMainState, }
  | { "t": "supervisor_watch", prs: Array<WatchedPr>, 
/**
 * When the poll last finished, seconds since the epoch; `None` before
 * its first pass.
 */
polled_at?: number | null, 
/**
 * When it reads them next, seconds since the epoch.
 */
next_at?: number | null, on: boolean, }
  | { "t": "step_taken", said: string, }
  | { "t": "item_facts", facts: ItemFacts | null, }
  | { "t": "item_steps", steps: Array<WorkStep>, answers: Array<StepApproval>, 
/**
 * Those done on a commit the item's branch isn't at any more.
 */
moved: Array<number>, }
  | { "t": "ask", shown: AskShown, }
  | { "t": "ask_answered", 
/**
 * How its agent hears of it.
 */
note?: string | null, 
/**
 * It had changed since it was read, so nothing was answered: as it is now.
 */
changed?: AskShown | null, }
  | { "t": "told", heard: boolean, 
/**
 * Where it hasn't: why, and when it will.
 */
note?: string | null, }
  | { "t": "shipped", shipped: Array<ShippedItem>, kept: Array<KeptItem>, }
  | { "t": "worktrees", 
/**
 * What merged was judged against, e.g. `origin/main` and `main at <repo>`;
 * empty when nothing is.
 */
against: Array<string>, worktrees: Array<Worktree>, }
  | { "t": "digest", digest: Digest, }
  | { "t": "history", sessions: Array<PastSession>, }
  | { "t": "search", results: SearchResults, }
  | { "t": "label_forgotten", tombstone: LabelTombstone, }
  | { "t": "lessons", lessons: Array<Lesson>, }
  | { "t": "wiki", listing: WikiListing, }
  | { "t": "repos", list: RepoList, }
  | { "t": "served_to", sessions: Array<ServedTo>, }
  | { "t": "overrides", policies: Array<PolicyOverrides>, }
  | { "t": "decision_cards", cards: Array<DecisionCard>, }
  | { "t": "wiki_page", page: WikiPage, }
  | { "t": "jobs", jobs: Array<JobView>, 
/**
 * Jobs agents drafted, waiting on the user (backlog #522), oldest first.
 */
proposals?: Array<JobProposal>, }
  | { "t": "job_proposed", proposal: JobProposal, }
  | { "t": "chat_settings", settings: ChatSettings, }
  | { "t": "past_chat", transcript?: string | null, 
/**
 * Where it ran, to show paths in it as the live view does.
 */
cwd?: string | null, }
  | { "t": "move_draft", summary: string, fallback?: string | null, }
  | { "t": "job_runs", runs: Array<JobRunRecord>, }
  | { "t": "scrollback", 
/**
 * The first row's line, counting from the oldest line in history.
 */
from_top: number, 
/**
 * Lines of history above the screen; `from_top == history` is the live screen.
 */
history: number, 
/**
 * One screenful, `y` from 0.
 */
rows: Array<Row>, };

/**
 * A change to the list. Paths may start with `~`.
 */
export type RepoEdit = { "do": "add", path: string, }
  | { "do": "hide", path: string, }
  | { "do": "unhide", path: string, }
  | { "do": "scan", path: string, }
  | { "do": "unscan", path: string, }
  | { "do": "profile", path: string, profile: ContextProfile | null, };

/**
 * What `Repos` replies.
 */
export type RepoList = { 
/**
 * Most recently worked in first.
 */
repos: Array<KnownRepo>, 
/**
 * The folders scanned.
 */
folders: Array<ScanFolder>, 
/**
 * Repositories the user hid, to offer back.
 */
hidden: Array<ScanFolder>, 
/**
 * The folders with a default profile, and theirs (backlog #453).
 */
profiles?: Array<FolderProfile>, };

/**
 * When the user said again what a decision already says (backlog #549).
 */
export type Restatement = { 
/**
 * Seconds since the epoch.
 */
at: number, session: string, 
/**
 * What was said, quoted and redacted.
 */
said: string, };

/**
 * What a human does to a decision.
 */
export type ReviewAction = { "a": "accept" }
  | { "a": "reject" }
  | { "a": "retire" }
  | { "a": "restore" }
  | { "a": "reopen" }
  | { "a": "confirm" }
  | { "a": "pin" }
  | { "a": "unpin" }
  | { "a": "edit", title: string, body: string, kind: DecisionKind, 
/**
 * The paths it applies to; `None` leaves them as they are.
 */
scope?: Array<string> | null, }
  | { "a": "revise", title: string, body: string, kind: DecisionKind, scope?: Array<string> | null, }
  | { "a": "scope", scope: Array<string>, }
  | { "a": "propose_scope", scope: Array<string>, }
  | { "a": "decline_scope" };

export type Row = { y: number, spans: Array<Span>, 
/**
 * The line continues on the next row (soft wrap), so copied text joins them.
 */
wrapped?: boolean, };

/**
 * What one unattended run left: one per run, filed at its first turn end,
 * question, failure or exit.
 */
export type RunReport = { 
/**
 * Unique and increasing, never reused.
 */
id: number, job: string, 
/**
 * The scheduled job it's a run of, by name, as the daemon that ran it
 * knows it (backlog #528): a report's page opens it and runs it again.
 * None for a run started by hand, and on a report filed before it was set.
 */
job_name?: string | null, 
/**
 * The session the run was. It may be gone by the time the report is read,
 * and after a daemon restart another session may have its id: it's that
 * session only if its `created_unix` is `started`.
 */
session: number, started: number, cwd: string, 
/**
 * The agent's adapter name (`claude`, `codex`, `pi`, `generic`).
 */
agent: string, 
/**
 * The run finished. False: it failed, or it stopped on a question or a
 * permission that nobody was there to answer.
 */
ok: boolean, 
/**
 * Why it isn't ok, in a few words ("asked a question", "exited 1").
 */
why?: string | null, 
/**
 * The run's final message: the agent's last reply, its question, or a
 * plain command's last lines.
 */
message: string, 
/**
 * When it was filed (ms since the epoch).
 */
at_ms: number, 
/**
 * Opened by someone. Read reports leave the inbox and stay in history.
 */
read: boolean, 
/**
 * The job's push policy at the time of the run.
 */
push: PushPolicy, 
/**
 * Inbox (project) or Chat (personal), decided by the daemon that ran it
 * (backlog #526). Reports from before it are project ones.
 */
place: Place, 
/**
 * A failed run that waits in Needs you and counts on the badge (backlog
 * #527): its job's latest failure, until it's read or a later run of
 * the job ends. Set by the daemon that owns the job.
 */
waiting?: boolean, };

/**
 * Tokens a run used, where its agent's transcript says.
 */
export type RunUsage = { input_tokens: number, output_tokens: number, cache_read_tokens: number, cache_write_tokens: number, 
/**
 * Dollars, if the agent reports a cost.
 */
cost_usd?: number | null, };

/**
 * A folder whose repositories (one level down) are offered.
 */
export type ScanFolder = { path: string, label: string, };

export type ScreenUpdate = { 
/**
 * True when `rows` holds every row and the client should discard its old state.
 */
full: boolean, size: Size, rows: Array<Row>, cursor: Cursor, modes: Modes, title: string | null, };

/**
 * Where a `Scrollback` page starts.
 */
export type ScrollAnchor = { "up": number }
  | { "from_top": number };

/**
 * Where in a session a hit was found.
 */
export type SearchField = "you" | "agent" | "file" | "about";

/**
 * One session that matched, at its best line.
 */
export type SearchHit = { 
/**
 * Its event log's name (`<created ns>-<id>`): stable across daemon restarts.
 */
key: string, 
/**
 * The live session, while it runs in this daemon: open it.
 */
session?: number | null, 
/**
 * The repository's folder name, or the directory's outside git.
 */
repo: string, cwd?: string | null, 
/**
 * `cwd` is gone (a removed worktree): a resume there can't start, and the
 * agent may not find its conversation from anywhere else.
 */
gone?: boolean, 
/**
 * `claude`, `codex`, ...
 */
agent: string, 
/**
 * What it was about, one line: its backlog item, topic, name or first prompt.
 */
what: string, item?: number | null, branch?: string | null, pr?: string | null, 
/**
 * Where the best line was found, and the line, clipped around the words.
 */
field: SearchField, snippet: string, 
/**
 * When that line was said (ms since the epoch).
 */
at_ms: number, 
/**
 * Lines in the session holding every word.
 */
lines: number, 
/**
 * Its last activity, and when it ended, if it did.
 */
last_ms: number, ended_ms?: number | null, 
/**
 * A closed session: the command that resumes its conversation, to run in
 * `cwd` (`claude --resume <id>`). `None` while it runs, or when its agent
 * can't resume.
 */
resume?: Array<string> | null, 
/**
 * Its agent deleted the conversation (Claude Code keeps them about 30
 * days), so it can't be resumed (#382).
 */
forgotten?: boolean, 
/**
 * It was a chat (backlog #452).
 */
chat?: boolean, };

export type SearchResults = { query: string, 
/**
 * The window searched (ms since the epoch).
 */
since_ms: number, until_ms: number, 
/**
 * Newest first, at most the limit asked for.
 */
hits: Array<SearchHit>, 
/**
 * Sessions that matched, before the limit.
 */
total: number, };

/**
 * A proposed piece as it was on screen when its item's draft was settled.
 */
export type SeenPiece = { id: number, title: string, body: string, };

/**
 * One session a decision reached, from the project's serving log,
 * for the decision's detail (backlog #256, protocol 50). Every serve to one
 * session is one of these.
 */
export type ServedTo = { 
/**
 * What the session was about, as History names it; the log's own session
 * string when its run is too old or not a known conversation.
 */
what: string, 
/**
 * The agent that ran it, when its run is known.
 */
agent?: string | null, 
/**
 * The session still running it, to open.
 */
session?: number | null, 
/**
 * How it reached it, each layer once, first served first: `block`, `title`,
 * `prompt`, `file`, `search`, `show`.
 */
layers: Array<string>, 
/**
 * Seconds since the epoch: the first and the latest serve.
 */
first: number, last: number, };

export type ServerMsg = { "t": "ok", req: number, reply: Reply, }
  | { "t": "err", req: number, message: string, }
  | { "t": "screen", session: number, update: ScreenUpdate, }
  | { "t": "exited", session: number, code: number | null, }
  | { "t": "notice", text: string, sound: NoticeSound | null, 
/**
 * The daemon's own word that a disk started running low, which `Disk`
 * says too (backlog #542): a client that pushes from `Disk` skips it.
 */
disk?: boolean, }
  | { "t": "queue", items: Array<QueueItem>, 
/**
 * What the running sessions' work leaves on the user, deduplicated, most
 * urgent first (backlog #359): the Inbox's moves.
 */
moves?: Array<Move>, 
/**
 * Chats' replies nobody has opened (backlog #530), for a push while the
 * user is away. They wait on nobody: not in Needs you, nor on the badge.
 */
replies?: Array<ChatReply>, }
  | { "t": "proposals", items: Array<Decision>, }
  | { "t": "items", items: Array<Item>, 
/**
 * Ready items the supervisor offers to start, one per repository at most
 * (protocol 27).
 */
launches?: Array<LaunchOffer>, }
  | { "t": "quota", quota: Quota | null, 
/**
 * Other agents' plans, each its latest reading (backlog #468); older
 * clients ignore it.
 */
plans?: Array<PlanQuota>, }
  | { "t": "disk", low: Array<LowDisk>, }
  | { "t": "doctor", findings: Array<Finding>, }
  | { "t": "memory", low: LowMemory | null, }
  | { "t": "reports", items: Array<RunReport>, }
  | { "t": "jobs", jobs: Array<JobView>, 
/**
 * Jobs agents drafted, waiting on the user (backlog #522), oldest first.
 */
proposals?: Array<JobProposal>, }
  | { "t": "clipboard", session: number, text: string, }
  | { "t": "graphics", session: number, x: number, y: number, data: string, };

/**
 * A markdown or text file in a session's repository, as its side pane lists it
 * (protocol 57).
 */
export type SessionFile = { 
/**
 * Relative to the repository's top level, with `/` between folders.
 */
path: string, 
/**
 * In bytes.
 */
size: number, 
/**
 * When it last changed, in seconds; `None` if the system didn't say.
 */
modified?: number | null, };

export type SessionInfo = { id: number, name: string, 
/**
 * `name` is what the agent says it works on, not one the user gave it: clients
 * show it set apart.
 */
auto_name?: boolean, command: Array<string>, cwd: string, pid: number | null, created_unix: number, title: string | null, clients: number, 
/**
 * `None` while running; `Some(code)` once the child exited (`code` may be unknown).
 */
exited: number | null | null, status: AgentStatus, 
/**
 * When a client last typed into it (ms since the epoch; 0: never). The web
 * app's server reads it to tell someone at a keyboard from someone away.
 */
last_input_ms: number, 
/**
 * The agent's own transcript (Claude's or Codex's JSONL log), when known: the
 * web app's Chat view reads it (DESIGN §8.7).
 */
chat?: string | null, 
/**
 * One line when another live agent's work in the same repository would
 * conflict with this one's, e.g. "⇄ untangling src/foo.rs lines 40–72 with
 * #3 api (#3 owns it)" until the two merge cleanly (backlog #347, #349), or
 * "overlaps session api on src/foo.rs" when only the files are known
 * (protocol 31). Shown beside the state, which it never
 * changes; clients mark a line not starting with ⇄ as a warning.
 */
overlap?: string | null, 
/**
 * A short status the agent or a script published on it with `valk status`,
 * e.g. "tests 41/50" (backlog #117, protocol 39). Gone once its time is up.
 */
report?: string | null, 
/**
 * A second look (backlog #352): while a cheap model reads this stuck
 * agent's moment, "second look…"; then "second look: <its suggestion>",
 * until the next attempt shows whether it helped. Beside the state, which
 * it never changes.
 */
ghost?: string | null, 
/**
 * Where its agent said its work got to at the end of its last turn (`valk
 * wrap`, backlog #354, protocol 62). Kept until the next one; `was` once a
 * turn began after it.
 */
wrap?: Wrap | null, 
/**
 * Where its work is, checked against the wrap-up (backlog #355): what the
 * row shows once its turn ended. Additive: older clients ignore it.
 */
work?: Work | null, 
/**
 * The first prompt the user typed into it, quoted (backlog #360): what its
 * re-entry card calls the goal when it isn't on a backlog item.
 */
goal?: string | null, 
/**
 * The supervisor session (protocol 45): there's at most one
 * running, and clients mark its tab.
 */
supervisor?: boolean, 
/**
 * Watched: on the board, which clients show as Watch, several sessions'
 * work side by side (backlog #378, #381). Since when, in ms since the epoch,
 * which orders it. Every client watches the same sessions.
 */
board?: number | null, 
/**
 * How much steering it gets, once settled at its start (backlog #453):
 * left out when it's `Full`.
 */
profile?: ContextProfile, 
/**
 * An unattended run's job and push policy (backlog #450).
 */
unattended?: Unattended | null, 
/**
 * A chat (backlog #452); left out for work.
 */
kind?: SessionKind, 
/**
 * The chat it was moved out of (backlog #497).
 */
origin?: Origin | null, 
/**
 * A chat's moves to a project (backlog #497), oldest first.
 */
moved_to?: Array<Moved>, 
/**
 * The session whose agent started it (backlog #668), which Home lists it
 * under (`nest`). None for one the user or the daemon started; it may name
 * one that has gone since.
 */
started_by?: number | null, 
/**
 * Whose move it is (backlog #757), for its dot: only in the session list, and
 * left out for a chat. Read it with `stands`. Additive: older clients ignore it.
 */
stand?: Stand | null, 
/**
 * The newest picture shown in it since the daemon started (backlog #744): a
 * client with the list open asks again when it moves. Additive.
 */
shown?: number | null, 
/**
 * It's at the merge guard's confirm (ADR-0015 §1), whose yes merges (backlog
 * #762). `None`: its daemon is too old to say. Additive.
 */
merge_confirm?: boolean | null, };

/**
 * What a session is for.
 */
export type SessionKind = "work" | "chat" | "unknown";

/**
 * An item `ShipMerged` shipped.
 */
export type ShippedItem = { id: number, 
/**
 * Its number in its repository.
 */
number: number, title: string, 
/**
 * The branch judged, and whether a take set it rather than a launch.
 */
branch: string, branch_taken?: boolean, 
/**
 * An agent filed it and the user hasn't accepted it: shipping it is the
 * acceptance (`Item::agent_filed`).
 */
filed?: boolean, 
/**
 * What its branch was found merged into, e.g. `origin/main`.
 */
against: string, 
/**
 * What else happened (its worktree taken away, or why it was kept).
 */
note?: string | null, };

/**
 * Where a new pane goes, beside the one it splits.
 */
export type Side = "up" | "down" | "left" | "right";

export type Size = { cols: number, rows: number, };

export type Span = { x: number, text: string, style?: Style, };

/**
 * What to start. New fields take `#[serde(default)]`, and code that builds
 * one ends with `..Default::default()`, so adding one touches no caller.
 */
export type SpawnSpec = { command: Array<string>, cwd: string | null, name: string | null, size: Size, 
/**
 * The spawning client's login environment (`login_env`); `None` unsets a
 * variable the daemon inherited from whichever login started it.
 */
env: Array<[string, string | null]>, 
/**
 * Start in a new git worktree of `cwd`'s repository on this branch (DESIGN
 * §4.3); empty names the branch after the session. The daemon makes it.
 */
worktree?: string | null, 
/**
 * A session only its spawner knows: left out of lists, the queue and the
 * restore file, and killed when the connection that spawned it closes. The
 * TUI's mini terminal is one.
 */
hidden?: boolean, 
/**
 * How much steering it gets (backlog #453); `None`: its folder's default,
 * else `Full`.
 */
profile?: ContextProfile | null, 
/**
 * Nobody watches it (backlog #450): its end, or a question it asks, files
 * a report instead of waiting on the user, and it never counts toward the
 * queue or the tray. Kept across restore.
 */
unattended?: Unattended | null, 
/**
 * A chat (backlog #452): it never waits on the user but for a question,
 * and stays out of the Inbox's Sessions list. Kept across restore.
 */
kind?: SessionKind, 
/**
 * The chat it was moved out of (backlog #497). Kept across restore.
 */
origin?: Origin | null, };

/**
 * Where a piece of work is in its life (doc 14).
 */
export type Stage = "shaping" | "planning" | "building" | "verifying" | "in_pr" | "your_review" | "merged" | "shipped";

/**
 * Whose move a session is, everything known of its work read together (backlog
 * #757): the daemon works it out from Flow's tiles and the moves in Needs you
 * (`crate::tiles::stands`), and every dot shows it. `AgentState` is only what the
 * agent's program is doing.
 */
export type Stand = "needs_you" | "blocked" | "stopped" | "working" | "waiting" | "paused" | "resting" | "done" | "exited" | "unknown";

/**
 * The step offered for a flag: one action from a fixed list, why
 * it was picked, and the other one that would fit, if any. `leave` is always
 * there besides.
 */
export type Step = { action: StepAction, 
/**
 * One line: "every failed check matches #17", "conflicting".
 */
why: string, alt?: StepAction | null, 
/**
 * No policy takes it until the quota resets; the user still can (backlog
 * #306; optional, so no protocol bump).
 */
held?: QuotaHeld | null, };

/**
 * What the supervisor can do for a flagged session. Each is a fixed template;
 * no free text reaches an agent.
 */
export type StepAction = "merge-base" | "ci-fix" | "rerun" | "leave" | "launch" | "reassign" | "combine" | "continue" | "close";

/**
 * The user's answer to a step (a mockup, say): only they write one.
 */
export type StepApproval = { 
/**
 * The `WorkStep.id` it answers.
 */
step: number, 
/**
 * Else they want changes.
 */
approved: boolean, comment?: string, 
/**
 * Seconds since the epoch.
 */
at: number, };

/**
 * What was done. One a newer build added reads as `Other`.
 */
export type StepKind = "mockup" | "reproduce" | "failing-test" | "build" | "tests" | "screenshots" | "other";

/**
 * How a step ended, as whoever recorded it says.
 */
export type StepOutcome = "done" | "skipped" | "couldnt" | "unknown";

/**
 * What shows a step was done.
 */
export type StepProof = { "is": "run", command: string, 
/**
 * `None`: a signal ended it.
 */
exit: number | null, 
/**
 * Its last lines, both streams as they came.
 */
output: string, ms: number, }
  | { "is": "image", name: string, label: string, }
  | { "is": "text", text: string, }
  | { "is": "link", url: string, }
  | { "is": "unknown" };

/**
 * The session a step was recorded from. Its name and conversation: a restarted
 * daemon gives the numbers out again.
 */
export type StepSession = { name: string, conversation?: string | null, };

/**
 * Where one kind of step stands, without its proof.
 */
export type StepStands = { kind: StepKind, state: StepState, 
/**
 * The record that says so.
 */
step: number, at: number, by: string, };

/**
 * Where a record or a kind of step stands. Only `Passed` is ever a tick.
 */
export type StepState = "passed" | "failed" | "not_run" | "skipped" | "couldnt" | "reported";

export type Style = { fg?: Color, bg?: Color, flags?: number, };

/**
 * One thing the supervisor did, or offered and got an answer to.
 */
export type SupervisorEntry = { 
/**
 * Seconds since the epoch.
 */
at: number, 
/**
 * The repository it was in.
 */
project: string, 
/**
 * One line: "you took: fix CI on PR #101", "policy #12: started #45".
 */
said: string, 
/**
 * The policy that took it without asking; `None` when you answered.
 */
policy?: number | null, 
/**
 * The pull request it was about, as a URL.
 */
pr?: string | null, };

/**
 * What a program is told its terminal looks like: default text and background,
 * and the 16 ANSI colors (black to bright white), each as RGB.
 */
export type TermColors = { fg: [number, number, number], bg: [number, number, number], ansi: Array<[number, number, number]>, };

/**
 * What set a run off.
 */
export type Trigger = "schedule" | "missed" | "now" | "retry" | "fallback" | "held" | "unknown";

/**
 * A session started with nobody watching it (`SpawnSpec::unattended`): a
 * scheduled job's run (#451), or one started by hand to test with.
 */
export type Unattended = { 
/**
 * The job it's a run of, as its report names it.
 */
job: string, 
/**
 * The scheduled job's name, when it's one's run (backlog #528): `job`
 * may say more ("mail (fallback haiku)"). None for a run started by hand.
 */
job_name?: string | null, push: PushPolicy, 
/**
 * An ok end with nothing to say files no report (backlog #514).
 */
quiet?: boolean, 
/**
 * The job's `--reports` override, if it has one (backlog #526).
 */
reports?: Place | null, 
/**
 * Where its report goes. The daemon sets it as the run starts, from
 * `reports` or the folder; a client's value is ignored.
 */
place: Place, };

/**
 * A bug an agent couldn't reproduce, back with the user until something follows it.
 */
export type Unreproduced = { 
/**
 * The `WorkStep.id` that says so.
 */
step: number, 
/**
 * Seconds since the epoch.
 */
at: number, 
/**
 * What was tried, cut short.
 */
tried: string, 
/**
 * How many sessions were on the item then, and the daemon `boot` they're of: a
 * launch since is somebody trying again.
 */
sessions: number, boot: number, };

/**
 * What the PR poll last read of a pull request it watches (backlog #181,
 * protocol 44).
 */
export type WatchedPr = { url: string, 
/**
 * The repository it's in.
 */
project: string, 
/**
 * The backlog item it was read from; `None`: found from a session's branch.
 */
item?: number | null, branch?: string | null, state: PrState, 
/**
 * One line: "CI red on PR #101: lint", "checks still running".
 */
detail: string, 
/**
 * When it was read, seconds since the epoch.
 */
read_at: number, 
/**
 * Where it comes in the order to merge its repository's open PRs, from 1;
 * `None` when it's the only one there (backlog #215; optional, so no
 * protocol bump).
 */
order?: number | null, 
/**
 * One line on how it meets the repository's other open PRs: "merge after
 * #236: both change src/foo.rs"; `None` when it collides with none.
 */
merge_note?: string | null, 
/**
 * Where the review of a feature's piece is (backlog #571); `None` when it
 * gets none (optional, so no protocol bump).
 */
review?: PieceReview | null, 
/**
 * How far its checks are (backlog #800; this and the fields below are
 * optional, so no protocol bump).
 */
checks?: PrChecks | null, 
/**
 * Where its review by people stands on GitHub.
 */
approval?: PrApproval | null, 
/**
 * Somebody else opened it: it's read for the item that names it, and isn't one
 * of the user's open pull requests to list.
 */
theirs?: boolean, };

/**
 * What the daemon's web server is doing.
 */
export type WebRun = "off" | "starting" | "running" | "service" | "taken" | "unmanaged";

/**
 * The daemon's web server (backlog #321): its settings, and what it's doing.
 */
export type WebServerState = { 
/**
 * `web_server`: the daemon keeps one running.
 */
on: boolean, 
/**
 * `web_listen`, or the default `127.0.0.1:8790`.
 */
listen: string, 
/**
 * `web_url`, when one is set.
 */
url?: string | null, 
/**
 * What phones open without `web_url`: the tailnet name when Tailscale runs
 * here, else the listen address.
 */
default_url: string, run: WebRun, 
/**
 * The host listener. Off from a daemon before it.
 */
host: HostListenState, 
/**
 * Devices whose push service keeps refusing their pushes (backlog #622).
 */
push_refused?: Array<PushRefusals>, };

/**
 * A repository's pages, as `Wiki` replies.
 */
export type WikiListing = { 
/**
 * The repository the pages are for.
 */
root: string, pages: Array<WikiPage>, };

/**
 * One page. In a listing `body` is empty; `WikiPage` fills it.
 */
export type WikiPage = { slug: string, title: string, summary: string, 
/**
 * The paths it covers, relative to the repository root.
 */
scope: Array<string>, 
/**
 * The commit it was written at, short.
 */
commit: string | null, 
/**
 * When it was written, Unix seconds.
 */
updated: number, 
/**
 * Why it may be out of date, if it may.
 */
stale: string | null, body: string, };

/**
 * Where a session's work is, as the daemon reads it from git, the pull request,
 * the backlog and its plan docs, set against its wrap-up (backlog #355). The
 * facts set the stage; where the wrap-up says otherwise, `marks` say so
 * ("⚠ no PR found") and the wrap-up's own words stay.
 */
export type Work = { stage?: Stage | null, side?: WorkSide | null, 
/**
 * What only the user can do now: the wrap-up's and a plan it left out that
 * waits on approval, or the facts' without one.
 */
you?: Array<string>, 
/**
 * Where the facts contradict the wrap-up: "⚠ no PR found".
 */
marks?: Array<string>, 
/**
 * The row's text once the turn ended: the wrap-up's line with the marks, or
 * the facts' own ("asked you: pnpm or npm?", "you: merge PR #12").
 */
line: string, 
/**
 * What closing it would leave behind, once its work is clean and nothing is
 * on the user (backlog #362). `None`: not offered.
 */
close?: CloseOut | null, };

/**
 * A state on top of any stage (doc 14).
 */
export type WorkSide = "asked_you" | "stalled" | "parked";

/**
 * One step, as recorded.
 */
export type WorkStep = { 
/**
 * Counted from 1 within the item.
 */
id: number, kind: StepKind, 
/**
 * `human`, or the agent that recorded it.
 */
by: string, session?: StepSession | null, 
/**
 * Seconds since the epoch.
 */
at: number, 
/**
 * The commit checked out as it was done.
 */
commit?: string | null, 
/**
 * There were changes on top of `commit` that weren't committed.
 */
dirty?: boolean, outcome: StepOutcome, 
/**
 * Why it was skipped, what was tried, or a word on it.
 */
note?: string, proof?: Array<StepProof>, 
/**
 * The checks ("Done when" lines) it shows, by their text.
 */
proves?: Array<string>, };

/**
 * A linked worktree as `PruneWorktrees` judged it.
 */
export type Worktree = { path: string, 
/**
 * `None`: a detached `HEAD`.
 */
branch: string | null, 
/**
 * Merged, clean, and nothing runs in it or is on it: it may go.
 */
prunable: boolean, removed: boolean, 
/**
 * Why it stays, or what taking it away did.
 */
why: string, 
/**
 * Ignored files and folders in it (`target/`, `.env`), which taking it away
 * deletes too.
 */
ignored: Array<string>, };

/**
 * What an agent said at the end of a turn.
 */
export type Wrap = { stage?: Stage | null, 
/**
 * What this turn or session got done, one line.
 */
done?: string, 
/**
 * What's left: item numbers or short phrases.
 */
left?: Array<string>, 
/**
 * What only the user can do now, each a verb and its object: "merge PR #381".
 */
you?: Array<string>, 
/**
 * What the agent does next when told to go.
 */
next?: string, 
/**
 * When the daemon took it (ms since the epoch).
 */
at_ms: number, 
/**
 * A turn began after it, so it says where things were, not where they are.
 */
was?: boolean, };
