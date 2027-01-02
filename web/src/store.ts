// App state: the connection, the session list and queue as the daemon pushes them,
// the open session's screen, and the prompts waiting in the inbox.

import { create } from "zustand";
import { Conn, type Status } from "./net/conn";
import type { Mismatch } from "./lib/protocol";
import { termColors } from "./lib/theme";
import { glide, moved } from "./lib/glide";
import type {
  AnswerOf,
  AskOf,
  AskShown,
  ChatSettings,
  ContextProfile,
  CloseAct,
  Decision,
  DecisionCard,
  Lesson,
  Move,
  ServedTo,
  Digest,
  DigestGroup,
  SupervisorEntry,
  WatchedPr,
  PrReview,
  WebServerState,
  FollowMainState,
  PastSession,
  RepoEdit,
  RepoList,
  WikiListing,
  WikiPage,
  SearchResults,
  Doc,
  DeletedDoc,
  FileMention,
  Picture, SessionFile,
  DocComment,
  DocVersion,
  Item,
  ItemChange,
  ItemFacts,
  Modes,
  NewItem,
  PlaceAt,
  LaunchOffer,
  LowMemory,
  PlanQuota,
  Quota,
  RunReport,
  Job,
  JobAction,
  JobProposal,
  JobRunRecord,
  JobView,
  QueueItem,
  ReviewAction,
  Row,
  ScrollAnchor,
  ServerMsg,
  SessionId,
  SessionInfo,
  Pane,
  Size,
  StepAction,
} from "./proto";
import { applyChat, type Chat } from "./lib/chat";
import { ALL, HOME, hostName, reach, SEEN_KEY, sessionKey, tokenKey } from "./lib/fleet";
import { watchedAll, watchFull, type Watched } from "./lib/watch";
import { mergeSearch, skipReason, type HostAnswer, type MergedSearch } from "./lib/search";
import { choiceKeys, findChoices, promptContext, promptQuestion, type Choice } from "./lib/choices";
import type { StepsOf } from "./lib/workSteps";
import { getJson, shownFile, stepImage, upload, type Places } from "./lib/api";
import { itemNo, shippedSummary, wouldShip, type BriefAgent } from "./lib/backlog";
import { shrinkImage } from "./lib/shrink";
import { HASH, itemHash } from "./lib/routes";
import { diskPushed, findingsPushed, type DiskLow, type Findings } from "./lib/attention";
import { newProposals, proposalPopups, proposalToast } from "./lib/proposals";
import { placed } from "./lib/place";
import { moveTab } from "./lib/sessionOrder";
import { editPatch, landed, overlay, statusToast, type Change, type Lists, type StatusSaid } from "./lib/optimistic";
import { answeringLabel, batchSummary, choicesKey, type Answering } from "./lib/answering";
import {
  keyBytes,
  messageBytes,
  pathBytes,
  textBytes,
  type Key,
} from "./lib/keys";
import { apply, screenText, type Screen } from "./lib/screen";
import {
  clearNotifications,
  disablePush,
  enablePush,
  pushState,
  testPush,
  type PushState,
} from "./lib/push";

const TOKEN_KEY = "valk.token";
/** The list has no push of its own; the TUI polls it about as often. */
const LIST_EVERY_MS = 2_000;
/** How long a held action's toast offers Undo before the action is sent. */
export const HOLD_MS = 8_000;
/** How long a sent change is drawn over the daemon's lists at most, should its
 * push say something else (another client changed it again). */
const LAND_MS = 5_000;
/** Between keys of one answer, so the program reads them as separate presses. */
const KEY_GAP_MS = 70;
/** How long a confirmed answer keeps the screen's old buttons dim, in case the
 * program never redraws them. */
const ANSWERED_DIM_MS = 4000;
/** Between a message and its Enter: long enough that the two can't arrive as one read. */
const ENTER_GAP_MS = 150;

/** One of the user's other machines, as its own connection has it. */
export interface FarHost {
  /** Its `hosts` entry: the machine name, maybe with `:port`. */
  entry: string;
  /** Whether this browser holds a token for it. */
  paired: boolean;
  /** `null` while there's no connection to it (no token). */
  status: Status | null;
  mismatch: Mismatch | null;
  /** Its daemon's release, from `hello`. */
  version: string | null;
  /** When it last answered (ms, this browser's clock); kept across visits. */
  seen: number | null;
  sessions: SessionInfo[];
  /** Its split tabs, as on home's state. */
  layouts: Pane[];
  queue: QueueItem[];
  /** Its backlog, proposals, launch offers and jobs, as on home's state, for
   * the per-host screens (#492). Empty while it isn't connected. */
  items: Item[];
  proposals: Decision[];
  proposalPushes: number;
  launches: LaunchOffer[];
  jobs: JobView[] | null;
  /** Its unattended runs' reports (#503), newest first: the Inbox lists the
   * unread ones beside home's, tagged by host. Empty while it isn't connected. */
  reports: RunReport[];
  /** Its moves and the jobs agents proposed there (#524), as on home's state:
   * rows in Needs you beside home's. Empty while it isn't connected. */
  moves: Move[];
  jobProposals: JobProposal[];
  /** Its disks running low (#542), a row in Needs you. Empty while it isn't connected. */
  disk: DiskLow;
  /** Its agents held back for want of memory (#593). */
  memory: LowMemory | null;
  /** Its daemon's `boot`, which its items' session ids belong to. */
  boot: number;
}

type FarLists = Pick<FarHost, "sessions" | "layouts" | "queue" | "items" | "proposals" | "launches" | "jobs" | "reports" | "moves" | "jobProposals" | "disk" | "memory">;
/** A far host's lists as they are before it connects, and after it drops. */
const farLists = (): FarLists => ({ sessions: [], layouts: [], queue: [], items: [], proposals: [], launches: [], jobs: null, reports: [], moves: [], jobProposals: [], disk: { low: [], since: 0 }, memory: null });

export interface Prompt {
  seq: number;
  choices: Choice[];
  /** What it asks about, read off the screen (the command, the file). */
  context: string | null;
  /** The question its choices answer, in full. */
  question: string | null;
}

export interface State {
  token: string | null;
  status: Status;
  /** Set while `outdated`: the daemon's protocol and this app's. */
  mismatch: Mismatch | null;
  sessions: SessionInfo[];
  /** The tabs with more than one pane: `sessions` are ordered by tab (#638). */
  layouts: Pane[];
  queue: QueueItem[];
  /** What the running sessions' work leaves on you (#359). */
  moves: Move[];
  /** Decisions agents proposed, waiting on the human. */
  proposals: Decision[];
  /** Counts the daemon's proposal pushes: one lands after an accept takes effect. */
  proposalPushes: number;
  /** Docs an agent wrote since the Docs list was last opened: a count, never cards. */
  unreadDocs: number;
  /** The backlog (DESIGN §8.12), as the daemon pushes it. */
  items: Item[];
  /** Ready items the supervisor offers to start, pushed with the items. */
  launches: LaunchOffer[];
  /** The plan's quota (protocol 30), pushed with the queue. */
  quota: Quota | null;
  /** Other agents' plans (backlog #468), pushed with the quota. */
  plans: PlanQuota[];
  /** The disks running low on space (#300), pushed with the queue, and when this
   * app first saw one low (ms). */
  disk: DiskLow;
  /** What's wrong with this install (#373), pushed with the queue: a row in Needs
   * you that never counts. Home's only. */
  doctor: Findings;
  /** Agents held back for want of memory (#593), pushed with the queue. */
  memory: LowMemory | null;
  /** Unattended runs' reports (#450), newest first, pushed with the queue. Apart
   * from Needs you: they never count on the badge. */
  reports: RunReport[];
  /** Scheduled jobs (#477), pushed with the queue and on every change; null
   * until the first push, so a page can tell none from not yet. */
  jobs: JobView[] | null;
  /** Jobs agents proposed, waiting on you (#522), oldest first: each a row in
   * Needs you. Another host's are on its `FarHost`. */
  jobProposals: JobProposal[];
  /** The daemon's `boot`: an item's session ids only mean something on the same one. */
  boot: number;
  /** The home daemon's release and the protocol this app speaks, from `hello`. */
  version: string | null;
  appProtocol: number | null;
  /** `hosts` in the home daemon's settings.toml; `null` until it says. */
  hostList: string[] | null;
  /** The host new chats start on (#530), from home's settings.toml. */
  chatHost: string;
  /** Home said which that is, or can't: until then a new chat waits, so it
   * never starts on the wrong machine. */
  chatHostKnown: boolean;
  /** The other hosts by machine name. */
  hosts: Record<string, FarHost>;
  /** The host the per-host screens (backlog, docs, decisions, jobs, the
   * daemon's own settings) show and send to, ADR-0026 §3; one pick for all
   * five, `HOME` until another is picked, and again after a reload (#492). */
  picked: string;
  /** The Jobs screen's own pick (#521): `ALL` (every connected host, merged)
   * until a single host is picked there, and again after a reload. */
  jobsPicked: string;
  /** Hosts whose notices the home server pushes to this phone (ADR-0026 §5,
   * #456); `null` until it says, or from a server before it. */
  watching: string[] | null;
  /** The session on screen (on `openHost`), its screen, and its exit once it has one. */
  openId: SessionId | null;
  openHost: string;
  screen: Screen | null;
  exited: { code: number | null } | null;
  /** The open session left its host's list: it exited with nothing to show for
   * it (a shell, anything that succeeded), or was closed. A failure stays listed. */
  openGone: boolean;
  /** The open session's agent conversation, from its transcript; `null` until it loads. */
  chat: Chat | null;
  /** The conversations Watch shows, by `sessionKey`, while it shows (#378, #507). */
  watchChats: Record<string, Chat>;
  /** An ended chat being read (#498), by its key on its host; its conversation
   * once loaded. */
  pastChat: { key: string; host: string; chat: Chat | null } | null;
  /** Choices on the screens of queued sessions, by `sessionKey`, for the inbox. */
  prompts: Record<string, Prompt>;
  /** Answers sent and not yet confirmed, or confirmed while the screen catches
   * up, by `sessionKey`. */
  answering: Record<string, Answering>;
  /** The session (`sessionKey`) you last answered with a button, until something is typed
   * there: the pane may then move on (#760). */
  pressed: string | null;
  /** The session you last sent something (`sessionKey`), a button's answer or what you
   * typed, and when: what its catch-up calls answered (#761). */
  replied: { key: string; at: number } | null;
  /** The session (`sessionKey`) being told what a button answered (#762), or `why` it
   * wasn't. */
  telling: { key: string; why?: string } | null;
  /** What you answered with a button on the page before this one, and when. */
  said: { text: string; at: number } | null;
  /** When an answer last put something new under your finger. */
  landed: number;
  /** `action`: a button on it, such as Undo; the toast stays longer. A backlog
   * proposal's (#194) has `actions` (Accept, Decline), `open` for a tap on its
   * text, and its own `ms`. */
  toast: {
    text: string;
    at: number;
    action?: { label: string; run: () => void };
    actions?: { label: string; run: () => void }[];
    open?: () => void;
    ms?: number;
  } | null;
  /** The backlog card to open and scroll to, once, when the backlog shows. */
  focusItem: number | null;
  /** The ask opened from Needs you (`askKey`), shown first in its session (#745). */
  askPicked: string | null;
  /** What to pick and scroll to, once, when Flow shows: an item, and the session it was
   * opened from (#752). */
  focusFlow: { item: number; session: number } | null;
  now: number;
  push: PushState;
  /** Turning notifications on: the browser's push service can take a while. */
  pushBusy: boolean;
  /** Android's install prompt, kept for an Install button. */
  canInstall: boolean;
}

export const useApp = create<State>(() => ({
  token: localStorage.getItem(TOKEN_KEY),
  status: "connecting",
  mismatch: null,
  sessions: [],
  layouts: [],
  queue: [],
  moves: [],
  proposals: [],
  proposalPushes: 0,
  unreadDocs: 0,
  items: [],
  launches: [],
  quota: null,
  plans: [],
  disk: { low: [], since: 0 },
  doctor: { list: [], since: 0 },
  memory: null,
  reports: [],
  jobs: null,
  jobProposals: [],
  boot: 0,
  version: null,
  appProtocol: null,
  hostList: null,
  chatHost: HOME,
  chatHostKnown: false,
  hosts: {},
  picked: HOME,
  jobsPicked: ALL,
  watching: null,
  openId: null,
  openHost: HOME,
  screen: null,
  exited: null,
  openGone: false,
  chat: null,
  watchChats: {},
  pastChat: null,
  prompts: {},
  answering: {},
  pressed: null,
  replied: null,
  telling: null,
  said: null,
  landed: 0,
  toast: null,
  focusItem: null,
  askPicked: null,
  focusFlow: null,
  now: Date.now(),
  push: "unknown",
  pushBusy: false,
  canInstall: false,
}));

const set = useApp.setState;
const get = useApp.getState;
type Action = { label: string; run: () => void };
let conn: Conn | null = null;
/** One connection per other host, through the home server. */
const farConns = new Map<string, Conn>();

/** The connection to `host`: home's, or a far one's. */
function connOf(host: string): Conn | null {
  return host === HOME ? conn : (farConns.get(host) ?? null);
}
/** `host`'s connection; throws when there's none. */
function need(host: string): Conn {
  const c = connOf(host);
  if (!c) throw new Error(host === HOME ? "not connected" : `${host} isn't connected`);
  return c;
}

/** Picks what the Jobs screen shows (#521): `ALL`, home or a known host. */
export function pickJobsHost(name: string): void {
  if (name !== ALL && name !== HOME && !get().hosts[name]) return;
  if (get().jobsPicked !== name) set({ jobsPicked: name });
}

/** Picks the host the per-host screens show (#492). */
export function pickHost(name: string): void {
  if (name !== HOME && !get().hosts[name]) return;
  if (get().picked !== name) set({ picked: name });
}

// What the per-host screens read, on `host`: home's or a far one's. A list
// screen passes the picked host, a detail page the one its address names.
// Each returns a list already held, so a component doesn't redraw for nothing.
const NO_ITEMS: Item[] = [];
const NO_DECISIONS: Decision[] = [];
const NO_LAUNCHES: LaunchOffer[] = [];
const NO_SESSIONS: SessionInfo[] = [];
const NO_MOVES: Move[] = [];
export const movesOn = (s: State, host: string): Move[] => (host === HOME ? s.moves : (s.hosts[host]?.moves ?? NO_MOVES));
export const itemsOn = (s: State, host: string): Item[] => (host === HOME ? s.items : (s.hosts[host]?.items ?? NO_ITEMS));
export const proposalsOn = (s: State, host: string): Decision[] =>
  host === HOME ? s.proposals : (s.hosts[host]?.proposals ?? NO_DECISIONS);
export const proposalPushesOn = (s: State, host: string): number =>
  host === HOME ? s.proposalPushes : (s.hosts[host]?.proposalPushes ?? 0);
export const launchesOn = (s: State, host: string): LaunchOffer[] =>
  host === HOME ? s.launches : (s.hosts[host]?.launches ?? NO_LAUNCHES);
const NO_JOB_PROPOSALS: JobProposal[] = [];
export const jobProposalsOn = (s: State, host: string): JobProposal[] =>
  host === HOME ? s.jobProposals : (s.hosts[host]?.jobProposals ?? NO_JOB_PROPOSALS);
export const jobsOn = (s: State, host: string): JobView[] | null => (host === HOME ? s.jobs : (s.hosts[host]?.jobs ?? null));
export const sessionsOn = (s: State, host: string): SessionInfo[] =>
  host === HOME ? s.sessions : (s.hosts[host]?.sessions ?? NO_SESSIONS);
const NO_LAYOUTS: Pane[] = [];
export const layoutsOn = (s: State, host: string): Pane[] =>
  host === HOME ? s.layouts : (s.hosts[host]?.layouts ?? NO_LAYOUTS);
export const bootOn = (s: State, host: string): number => (host === HOME ? s.boot : (s.hosts[host]?.boot ?? 0));
/** Why `host`'s supervisor flagged its `session`, if it did. Session ids repeat across
 * hosts, so another's queue never answers for it (#555). */
export const flagOn = (s: Pick<State, "queue" | "hosts">, host: string, session: number): string | undefined =>
  (host === HOME ? s.queue : s.hosts[host]?.queue)?.find((q) => q.session === session)?.flag?.reason;
/** `host`'s connection status; a far one with no token is unpaired. */
export const statusOn = (s: State, host: string): Status => (host === HOME ? s.status : (s.hosts[host]?.status ?? "unpaired"));

/** The page-leaving listeners are added, once. */
let leaving = false;
let listTimer: number | null = null;

type Raised = Omit<NonNullable<State["toast"]>, "at">;

export function toast(text: string, action?: Action): void {
  raise({ text, action });
}

function raise(t: Raised): void {
  // Any toast waits while an Undo is offered: a reply to an earlier action
  // mustn't take the Undo off this one and send it. Only another hold does.
  if (held) {
    deferred = t;
    return;
  }
  set({ toast: { ...t, at: Date.now() } });
}

/** The last toast raised while an Undo was offered, shown once it's gone. */
let deferred: Raised | null = null;

function showDeferred(): void {
  const d = deferred;
  deferred = null;
  if (d) raise(d);
}

/** How long a proposal's toast stays: long enough to read it and answer. */
const PROPOSAL_MS = 12_000;
/** The backlog's ids at the last items push; `null` until the first, which primes. */
let knownItems: Set<number> | null = null;

/** Agents' new backlog proposals, as a toast to accept or decline (#194). */
function popProposals(items: Item[]): void {
  const { known, fresh } = newProposals(knownItems, items);
  knownItems = known;
  const t = proposalPopups() ? proposalToast(fresh) : null;
  if (!t) return;
  raise({
    text: t.text,
    ms: PROPOSAL_MS,
    open: () => openBacklogAt(t.id),
    actions: [
      { label: "Decline", run: () => answerProposal(t.id, "dropped") },
      { label: "Accept", run: () => answerProposal(t.id, "open") },
    ],
  });
}

/** Answers a proposal's toast, unless it was answered elsewhere meanwhile. */
function answerProposal(id: number, status: Item["status"]): void {
  if (get().items.find((i) => i.id === id)?.status !== "proposed") return toast(`#${itemNo(get().items, id)} was already answered`);
  setStatus(id, status);
}

/** `host`'s backlog, its card `id` open and in view, whatever host was picked
 * (#492): a proposal's toast is about home's items, a Filed row about its own
 * host's (#524). */
export function openBacklogAt(id: number, host: string = HOME): void {
  // The toast goes too: the page change remounts it, which would show it again.
  set({ focusItem: id, toast: null, picked: host });
  location.hash = "#/backlog";
}

// Optimistic actions (backlog #185). The daemon's lists are kept as it pushed
// them; what the store shows is them with the user's pending changes on top.
// The store's own empty lists, so the first push compares against what's drawn.
let raw: Lists = { proposals: get().proposals, items: get().items, queue: get().queue };
/** Another host's backlog and proposals as it pushed them, by name (#492). Its
 * queue isn't overlaid: changes to it don't go through here. */
const rawFar = new Map<string, Lists>();
/** Changes by key, each on its host, since ids collide across daemons; `sent`
 * once the daemon took it, null while held or in flight. */
const shownOver = new Map<number, { change: Change; host: string; sent: number | null }>();
let pendingKey = 0;

/** Redraws the lists, first forgetting sent changes the daemon shows (or that
 * have had long enough to show). */
function show(): void {
  const now = Date.now();
  for (const [key, p] of shownOver) {
    const on = p.host === HOME ? raw : rawFar.get(p.host);
    if (!on || (p.sent !== null && (landed(on, p.change) || now - p.sent >= LAND_MS))) shownOver.delete(key);
  }
  const over = (host: string) => [...shownOver.values()].filter((p) => p.host === host).map((p) => p.change);
  const shown = overlay(raw, over(HOME));
  set({ proposals: shown.proposals, items: shown.items, queue: shown.queue });
  for (const [name, lists] of rawFar) {
    const far = overlay(lists, over(name));
    const was = get().hosts[name];
    if (was && (was.items !== far.items || was.proposals !== far.proposals)) patchHost(name, { items: far.items, proposals: far.proposals });
  }
}

type Send = () => Promise<string | null | void>;

/** Sends a change shown already; taken back with a toast if the daemon refuses
 * it, carrying `retry` when there's a way to try again. */
async function commit(keys: number[], send: Send, retry?: Action): Promise<void> {
  try {
    const host = shownOver.get(keys[0])?.host ?? HOME;
    if (!connOf(host)) throw new Error(host === HOME ? "not connected" : `${host} isn't connected`);
    const said = await send();
    for (const key of keys) {
      const p = shownOver.get(key);
      if (p) p.sent = Date.now();
    }
    window.setTimeout(show, LAND_MS);
    show();
    if (said) toast(said);
  } catch (e) {
    for (const key of keys) shownOver.delete(key);
    show();
    toast(`Couldn't: ${(e as Error).message}`, retry);
  }
}

/** The action waiting out its Undo; one at most, as there's one toast. */
let held: { keys: number[]; send: Send; retry?: Action; timer: number } | null = null;

/** Sends the held action now: its Undo is gone, or the page is going away.
 * What waited for it is shown, unless another hold takes the toast (`next`). */
function flushHeld(next = false): void {
  const h = held;
  if (!h) return;
  held = null;
  window.clearTimeout(h.timer);
  void commit(h.keys, h.send, h.retry);
  if (!next) showDeferred();
}

/**
 * Shows `change` at once and offers Undo in the toast; `send` goes to the
 * daemon only when the Undo does (the toast times out or another replaces it,
 * the tab is hidden). Undo before then and the daemon never hears of it, which
 * is what lets this cover actions with no inverse: an accept, a delete. Several
 * changes share the one toast and Undo: a batch is answered as one.
 */
function hold(text: string, change: Change | Change[], send: Send, retry?: Action, host: string = HOME): void {
  // Another Undo takes this one's place, so what it would have undone goes now.
  flushHeld(true);
  const keys = [change].flat().map((c) => {
    const key = ++pendingKey;
    shownOver.set(key, { change: c, host, sent: null });
    return key;
  });
  show();
  toast(text, {
    label: "Undo",
    run: () => {
      if (held?.keys !== keys) return toast("Too late: it was sent");
      window.clearTimeout(held.timer);
      held = null;
      for (const key of keys) shownOver.delete(key);
      show();
      showDeferred();
    },
  });
  navigator.vibrate?.(10);
  held = { keys, send, retry, timer: window.setTimeout(flushHeld, HOLD_MS) };
}

/** Tries the daemon again now, rather than after the backoff. */
export function reconnect(): void {
  conn?.retryNow();
}

export function saveToken(token: string): void {
  localStorage.setItem(TOKEN_KEY, token);
  set({ token, status: "connecting" });
}

export function forgetToken(): void {
  localStorage.removeItem(TOKEN_KEY);
  conn?.stop();
  conn = null;
  for (const c of farConns.values()) c.stop();
  farConns.clear();
  set({ token: null, status: "unpaired" });
}

/**
 * Loads the server's newer app: now, unless you're typing into a field (a rename,
 * a decision being edited), else as soon as you leave it or the app. The pill
 * offers a reload meanwhile.
 */
function reloadWhenSafe(): void {
  const tryNow = () => {
    const el = document.activeElement;
    const editing =
      el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement;
    if (!editing || document.visibilityState === "hidden") location.reload();
  };
  tryNow();
  // After focus has moved on, so activeElement is the new one.
  document.addEventListener("focusout", () => window.setTimeout(tryNow, 0));
  document.addEventListener("visibilitychange", tryNow);
}

export function connect(): void {
  const token = get().token;
  if (!token || conn) return;
  conn = new Conn({
    token,
    onStatus: (status, mismatch) => {
      set({ status, mismatch: mismatch ?? null });
      if (status === "updated") reloadWhenSafe();
    },
    onPush,
    onHello: (hello) => set({ version: hello.version ?? null, appProtocol: hello.app_protocol ?? null }),
    onReady: (boot) => {
      set({ boot });
      forgetHalfWritten(HOME);
      void loadHosts();
      reportVisible();
      void conn?.request({ t: "watch_queue" }).catch(() => {});
      void refresh();
      const open = get().openHost === HOME ? get().openId : null;
      if (open !== null) void attach(open);
      // The server forgets what a dropped connection followed.
      if (open !== null) conn?.send({ t: "chat", session: open });
      const past = get().pastChat;
      if (past?.host === HOME) conn?.send({ t: "chat", session: null, past: past.key });
      refollow(HOME);
    },
  });
  conn.start();
  document.addEventListener("visibilitychange", reportVisible);
  if (!leaving) {
    leaving = true;
    // Leaving the app is leaving the Undo: what's held goes before the page can,
    // and the toast stops offering it.
    const leave = () => {
      if (!held) return;
      flushHeld();
      if (get().toast?.action?.label === "Undo") set({ toast: null });
    };
    document.addEventListener("visibilitychange", () => {
      if (document.visibilityState === "hidden") leave();
    });
    window.addEventListener("pagehide", leave);
  }
  void checkPush();
  if (listTimer === null) {
    listTimer = window.setInterval(() => {
      set({ now: Date.now() });
      if (document.visibilityState === "visible") void refresh();
    }, LIST_EVERY_MS);
  }
}

function onPush(msg: ServerMsg): void {
  switch (msg.t) {
    case "queue":
      raw = { ...raw, queue: msg.items };
      set({ moves: msg.moves ?? [] });
      glide(show, moved(get().queue.map((q) => q.session), msg.items.map((q) => q.session)));
      void refreshPrompts(msg.items);
      void refresh();
      break;
    case "proposals":
      raw = { ...raw, proposals: msg.items };
      set({ proposalPushes: get().proposalPushes + 1 });
      show();
      break;
    case "items":
      popProposals(msg.items);
      raw = { ...raw, items: msg.items };
      set({ launches: msg.launches ?? [] });
      show();
      tellHalfWritten();
      break;
    case "quota":
      set({ quota: msg.quota, plans: msg.plans ?? [] });
      break;
    case "reports":
      set({ reports: msg.items });
      break;
    case "jobs":
      set({ jobs: msg.jobs, jobProposals: msg.proposals ?? [] });
      break;
    case "disk": {
      set({ disk: diskPushed(get().disk, msg.low) });
      break;
    }
    case "doctor":
      set({ doctor: findingsPushed(get().doctor, msg.findings) });
      break;
    case "memory":
      set({ memory: msg.low });
      break;
    case "chat":
      onChatPush(HOME, msg);
      break;
    case "screen":
    case "exited":
      onSessionPush(HOME, msg);
      break;
    case "board_chat":
      onBoardChat(HOME, msg);
      break;
    case "clipboard":
      void navigator.clipboard?.writeText(msg.text).then(
        () => toast(`copied ${msg.text.length} chars`),
        () => {},
      );
      break;
  }
}

/** An open chat's conversation, from its host. */
function onChatPush(host: string, msg: Extract<ServerMsg, { t: "chat" }>): void {
  // An ended chat's transcript (#498) is no session's.
  if (msg.past == null) return onSessionPush(host, msg);
  const p = get().pastChat;
  if (p?.key === msg.past && p.host === host) set({ pastChat: { ...p, chat: applyChat(null, msg) } });
}

/** A push about one session: only the open one's, on its own host, is drawn. */
function onSessionPush(host: string, msg: Extract<ServerMsg, { t: "screen" | "chat" | "exited" }>): void {
  const s = get();
  if (s.openHost !== host || msg.session !== s.openId) return;
  if (msg.t === "screen") showScreen(apply(latest(), msg.update));
  else if (msg.t === "chat") set({ chat: applyChat(s.chat, msg) });
  else {
    set({ exited: { code: msg.code } });
    // Whether it's still listed says if its page stays.
    void (host === HOME ? refresh() : refreshHost(host));
  }
}

// The open session has been in its host's list. One that never was (just
// started, or hidden) isn't gone for being missing from it.
let openListed = false;

/** Checks the open session against a list its host just answered with. */
function checkOpen(host: string, sessions: SessionInfo[]): void {
  const s = get();
  if (s.openId === null || s.openHost !== host) return;
  const listed = sessions.some((x) => x.id === s.openId);
  openListed ||= listed;
  const openGone = !listed && (openListed || s.exited !== null);
  if (openGone !== s.openGone) set({ openGone });
}

// ---- Other hosts ----

function readSeen(): Record<string, number> {
  try {
    const said = JSON.parse(localStorage.getItem(SEEN_KEY) ?? "{}");
    return said && typeof said === "object" ? (said as Record<string, number>) : {};
  } catch {
    return {};
  }
}

function patchHost(name: string, change: Partial<FarHost>): void {
  const was = get().hosts[name];
  if (!was) return;
  const now = { ...was, ...change };
  set({ hosts: { ...get().hosts, [name]: now } });
  // A host that dropped lists nothing: that isn't its session ending.
  if (change.sessions && now.status === "open") checkOpen(name, now.sessions);
}

/** Asks the home daemon for `hosts`, then holds one connection per paired one. */
export async function loadHosts(): Promise<void> {
  try {
    const reply = await conn?.request({ t: "hosts" });
    if (reply?.t === "hosts") tookHosts(reply);
  } catch {
    /* an older daemon, or none yet: no other hosts */
  }
  if (get().status === "open") set({ chatHostKnown: true });
}

/** Takes in the daemon's `hosts` and chat host. */
function tookHosts(reply: { hosts: string[]; chat_host?: string | null }): void {
  set({ chatHost: reply.chat_host ?? HOME });
  syncHosts(reply.hosts);
}

/** Picks the host new chats start on (#530); `HOME` for this one. Kept by the
 * home daemon, so every device and the TUI follow it. */
export async function setChatHost(host: string): Promise<void> {
  const reply = await need(HOME).request({ t: "chat_host", set: host });
  if (reply.t !== "hosts") throw new Error("unexpected reply");
  tookHosts(reply);
}

/** Brings the far connections in line with `list`: new ones start, gone ones stop. */
function syncHosts(list: string[]): void {
  const seen = readSeen();
  const hosts: Record<string, FarHost> = {};
  for (const entry of list) {
    const name = hostName(entry);
    const token = localStorage.getItem(tokenKey(name));
    const was = get().hosts[name];
    hosts[name] = was && was.entry === entry && was.paired === !!token
      ? was
      : { entry, paired: !!token, status: null, mismatch: null, version: was?.version ?? null, seen: seen[name] ?? null, ...farLists(), proposalPushes: 0, boot: 0 };
  }
  for (const [name, c] of farConns) {
    if (hosts[name]?.paired) continue;
    c.stop();
    farConns.delete(name);
    rawFar.delete(name);
  }
  // A host taken off the list can't stay picked; one that's only down can.
  const picked = get().picked;
  const jobsPicked = get().jobsPicked;
  set({
    hostList: list,
    hosts,
    ...(picked !== HOME && !hosts[picked] ? { picked: HOME } : {}),
    ...(jobsPicked !== HOME && jobsPicked !== ALL && !hosts[jobsPicked] ? { jobsPicked: ALL } : {}),
  });
  for (const name of Object.keys(hosts)) startHost(name);
  void loadWatching();
}

/** Asks the home server which hosts it pushes from (#456). */
async function loadWatching(): Promise<void> {
  const token = get().token;
  if (!token) return;
  try {
    const res = await fetch("/api/watching", { headers: { Authorization: `Bearer ${token}` } });
    if (!res.ok) return;
    const { hosts } = (await res.json()) as { hosts?: unknown };
    if (Array.isArray(hosts)) set({ watching: hosts.filter((h): h is string => typeof h === "string") });
  } catch {
    /* offline, or a server before #456: say nothing */
  }
}

/**
 * Has host `name` push to this phone through the home server: this
 * browser's token for it asks it for a watch link, which the home server keeps.
 * New pairings get one on their own; this is for a host paired before.
 */
export async function turnOnPushes(name: string): Promise<void> {
  const token = get().token;
  const far = localStorage.getItem(tokenKey(name));
  if (!token) throw new Error("pair this device first");
  if (!far) throw new Error(`pair with ${name} first`);
  const res = await fetch(`/hosts/${encodeURIComponent(name)}/api/watch`, {
    method: "POST",
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: JSON.stringify({ token: far }),
  });
  if (res.status === 404 || res.status === 405) throw new Error("this valk web can't relay pushes yet: upgrade it");
  if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
  await loadWatching();
}

function startHost(name: string): void {
  const token = get().token;
  const far = localStorage.getItem(tokenKey(name));
  if (!token || !far || farConns.has(name)) return;
  const c: Conn = new Conn({
    token,
    far: { name, token: far, appProtocol: () => get().appProtocol },
    onStatus: (status, mismatch) => {
      const live = status === "open";
      patchHost(name, {
        status,
        mismatch: mismatch ?? null,
        // Out of the merged lists the moment it's not connected.
        ...(live ? {} : farLists()),
      });
      if (!live) {
        dropPrompts(name);
        rawFar.delete(name);
      }
    },
    onHello: (hello) => {
      const at = Date.now();
      const seen = { ...readSeen(), [name]: at };
      try {
        localStorage.setItem(SEEN_KEY, JSON.stringify(seen));
      } catch {
        /* private mode: kept for this visit only */
      }
      patchHost(name, { version: hello.version ?? null, seen: at });
    },
    onPush: (msg) => onFarPush(name, msg),
    onReady: (boot) => {
      patchHost(name, { boot });
      forgetHalfWritten(name);
      void c.request({ t: "watch_queue" }).catch(() => {});
      void refreshHost(name);
      const s = get();
      if (s.openHost === name && s.openId !== null) {
        void attach(s.openId);
        c.send({ t: "chat", session: s.openId });
      }
      if (s.pastChat?.host === name) c.send({ t: "chat", session: null, past: s.pastChat.key });
      refollow(name);
    },
  });
  farConns.set(name, c);
  c.start();
}

function onFarPush(name: string, msg: ServerMsg): void {
  switch (msg.t) {
    case "queue":
      patchHost(name, { queue: msg.items, moves: msg.moves ?? [] });
      void refreshPrompts(msg.items, name);
      void refreshHost(name);
      break;
    case "chat":
      onChatPush(name, msg);
      break;
    case "screen":
    case "exited":
      onSessionPush(name, msg);
      break;
    case "board_chat":
      onBoardChat(name, msg);
      break;
    // Its backlog, proposals and jobs, for the per-host screens (#492) and Needs
    // you (#524). No
    // proposal pops up from here: those toasts are home's.
    case "items":
      rawFar.set(name, { ...(rawFar.get(name) ?? { proposals: [], queue: [] }), items: msg.items });
      patchHost(name, { launches: msg.launches ?? [] });
      show();
      tellHalfWritten();
      break;
    case "proposals":
      rawFar.set(name, { ...(rawFar.get(name) ?? { items: [], queue: [] }), proposals: msg.items });
      patchHost(name, { proposalPushes: (get().hosts[name]?.proposalPushes ?? 0) + 1 });
      show();
      break;
    case "jobs":
      patchHost(name, { jobs: msg.jobs, jobProposals: msg.proposals ?? [] });
      break;
    case "reports":
      patchHost(name, { reports: msg.items });
      break;
    case "disk": {
      const was = get().hosts[name]?.disk ?? { low: [], since: 0 };
      patchHost(name, { disk: diskPushed(was, msg.low) });
      break;
    }
    case "memory":
      patchHost(name, { memory: msg.low });
      break;
  }
}

/** A far host's session list; it has no push of its own, as home's hasn't. */
export async function refreshHost(name: string): Promise<void> {
  try {
    const reply = await farConns.get(name)?.request({ t: "list" });
    if (reply?.t === "sessions" && !moving.has(name)) patchHost(name, { sessions: reply.sessions, layouts: reply.layouts ?? [] });
  } catch {
    /* the connection reports itself */
  }
}

/** Forgets a host's prompts, so its cards don't keep stale buttons. */
function dropPrompts(name: string): void {
  const suffix = `@${name}`;
  const prompts = Object.fromEntries(Object.entries(get().prompts).filter(([k]) => !k.endsWith(suffix)));
  if (Object.keys(prompts).length !== Object.keys(get().prompts).length) set({ prompts });
}

/** Writes `hosts` in the home daemon's settings.toml; the list it now holds. */
async function writeHosts(list: string[]): Promise<void> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "hosts", set: list });
  if (reply.t !== "hosts") throw new Error("unexpected reply");
  tookHosts(reply);
}

/**
 * Adds `entry` (a machine name, maybe `:port`) and pairs with it by the code it
 * showed. The name goes into `hosts` first: the home server
 * only reaches a listed host. The far token comes back through the home server
 * (#490) and is kept in this browser only.
 */
export async function addHost(entry: string, code: string, device: string): Promise<void> {
  const token = get().token;
  if (!token) throw new Error("pair this device first");
  entry = entry.trim().toLowerCase();
  const name = hostName(entry);
  const list = get().hostList ?? [];
  if (!list.includes(entry)) await writeHosts([...list.filter((e) => hostName(e) !== name), entry]);
  const res = await fetch(`/hosts/${encodeURIComponent(name)}/api/pair`, {
    method: "POST",
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: JSON.stringify({ code, name: device }),
  });
  if (res.status === 404 || res.status === 405)
    throw new Error("this valk web can't pair a host yet: that needs #490");
  if (!res.ok) throw new Error((await res.text()) || `HTTP ${res.status}`);
  const { token: far } = (await res.json()) as { token?: unknown };
  if (typeof far !== "string" || !far) throw new Error("the host sent no token");
  localStorage.setItem(tokenKey(name), far);
  farConns.get(name)?.stop();
  farConns.delete(name);
  syncHosts(get().hostList ?? []);
}

/** Forgets a host: its token here, and its name in `hosts`. */
export async function removeHost(name: string): Promise<void> {
  localStorage.removeItem(tokenKey(name));
  farConns.get(name)?.stop();
  farConns.delete(name);
  dropPrompts(name);
  if (get().openHost === name) location.hash = "#/";
  await writeHosts((get().hostList ?? []).filter((e) => hostName(e) !== name));
}

/** Tries a host again now: after a fix on its side, or a token refused. */
export function retryHost(name: string): void {
  const c = farConns.get(name);
  if (c && c.status !== "outdated" && c.status !== "unreachable" && c.status !== "unpaired") return c.retryNow();
  c?.stop();
  farConns.delete(name);
  startHost(name);
}

// The open session's screen is shown once a frame: a burst of output (a build log,
// `cat` of a big file) arrives as many updates between two paints, and rendering
// each would only fall behind. Every update is still applied, in order.
let pending: Screen | null = null;
let frame: { raf: number; timer: number } | null = null;
/** A window that's covered gets a frame a second or none; the screen still moves on. */
const FRAME_LATEST_MS = 100;

function latest(): Screen | null {
  return frame === null ? get().screen : pending;
}

function showScreen(screen: Screen): void {
  pending = screen;
  if (frame !== null) return;
  const paint = () => {
    const shown = pending;
    clearScreen();
    set({ screen: shown });
  };
  frame = { raf: requestAnimationFrame(paint), timer: window.setTimeout(paint, FRAME_LATEST_MS) };
}

/** Forgets the screen on show, and any update still waiting for its frame. */
function clearScreen(): void {
  if (frame !== null) {
    cancelAnimationFrame(frame.raf);
    clearTimeout(frame.timer);
  }
  frame = null;
  pending = null;
}

/** Tells the server whether this app is on screen: notifications wait while it is. */
function reportVisible(): void {
  const visible = document.visibilityState === "visible";
  conn?.send({ t: "visible", visible });
  if (visible) void clearNotifications();
}

export async function checkPush(): Promise<void> {
  const token = get().token;
  if (token)
    set({ push: await pushState(token).catch(() => "unsupported" as const) });
}

export async function turnOnPush(): Promise<void> {
  const token = get().token;
  if (!token || get().pushBusy) return;
  set({ pushBusy: true });
  try {
    const on = await enablePush(token);
    set({
      push: on ? "on" : Notification.permission === "denied" ? "denied" : "off",
    });
    if (on) toast("Notifications on");
  } catch (e) {
    toast(`Couldn't turn on notifications: ${(e as Error).message}`);
  } finally {
    set({ pushBusy: false });
  }
}

export async function turnOffPush(): Promise<void> {
  const token = get().token;
  if (!token) return;
  await disablePush(token).catch(() => {});
  set({ push: "off" });
  toast("Notifications off");
}

export async function sendTestPush(): Promise<void> {
  const token = get().token;
  if (!token) return;
  try {
    const d = await testPush(token);
    toast(
      d.sent
        ? "Sent. It should arrive in a moment"
        : d.errors.length
          ? `Not sent: ${d.errors[0]}`
          : "Not sent: this device isn't subscribed",
    );
  } catch (e) {
    toast(`Test failed: ${(e as Error).message}`);
  }
}

let installEvent: (Event & { prompt: () => Promise<void> }) | null = null;

window.addEventListener("beforeinstallprompt", (e) => {
  e.preventDefault();
  installEvent = e as typeof installEvent;
  set({ canInstall: true });
});

export async function install(): Promise<void> {
  await installEvent?.prompt();
  installEvent = null;
  set({ canInstall: false });
}

export async function refresh(): Promise<void> {
  for (const name of farConns.keys()) if (farConns.get(name)?.status === "open") void refreshHost(name);
  try {
    const reply = await conn?.request({ t: "list" });
    if (reply?.t === "sessions" && !moving.has(HOME)) {
      const next = reply.sessions;
      glide(
        () => set({ sessions: next, layouts: reply.layouts ?? [] }),
        moved(get().sessions.map((x) => x.id), next.map((x) => x.id)),
      );
      checkOpen(HOME, next);
    }
  } catch {
    /* the connection reports itself */
  }
}

/** Moves the daemon hasn't answered yet, by host. A list that comes meanwhile may
 * have the order from before them, so it's left for the one asked after the last. */
const moving = new Map<string, number>();

/** Puts a session's tab in the place of `over`'s, for every client (#638): here at
 * once, so the next move goes from what's on screen. */
export async function moveSession(id: number, over: number, host: string = HOME): Promise<void> {
  const moved = moveTab(sessionsOn(get(), host), layoutsOn(get(), host), id, over);
  if (!moved) return;
  moving.set(host, (moving.get(host) ?? 0) + 1);
  if (host === HOME) set({ sessions: moved.sessions });
  else patchHost(host, { sessions: moved.sessions });
  try {
    await need(host).request({ t: "move", session: id, to: moved.to });
  } catch (e) {
    toast(`Couldn't move it: ${(e as Error).message}`);
  }
  const left = (moving.get(host) ?? 1) - 1;
  if (left > 0) return void moving.set(host, left);
  moving.delete(host);
  void (host === HOME ? refresh() : refreshHost(host));
}

/** Reads the choices off each waiting session's screen, when its turn changed.
 * Two pushes close together have two of these reading at once, so what each
 * shows is checked against the queue as it is now: a tap on an older prompt's
 * button would answer the newer one (#624). */
async function refreshPrompts(items: QueueItem[], host: string = HOME): Promise<void> {
  const mine = (k: string) => (host === HOME ? !k.includes("@") : k.endsWith(`@${host}`));
  const waiting = items.filter((i) => i.status.state === "needs_input");
  const turns = new Map(waiting.map((i) => [sessionKey(i.session, host), i.status.seq]));
  // Gone at once, not when the new ones are read. Another host's stay.
  set({ prompts: Object.fromEntries(Object.entries(get().prompts).filter(([k, p]) => !mine(k) || turns.get(k) === p.seq)) });
  for (const item of waiting) {
    const { seq } = item.status;
    const key = sessionKey(item.session, host);
    if (get().prompts[key]?.choices.length) continue;
    const current = () => {
      // As the daemon last said: the one shown can wait for the cards to glide.
      const now = (host === HOME ? raw.queue : get().hosts[host]?.queue)?.find((q) => q.session === item.session)?.status;
      return now?.state === "needs_input" && now.seq === seq;
    };
    if (!current()) continue;
    try {
      const reply = await connOf(host)?.request({ t: "dump", session: item.session });
      if (reply?.t !== "text" || !current()) continue;
      const lines = reply.text.split("\n");
      const prompt = { seq, choices: findChoices(lines), context: promptContext(lines), question: promptQuestion(lines) };
      set({ prompts: { ...get().prompts, [key]: prompt } });
    } catch {
      /* shown without buttons */
    }
  }
}

/** Opens session `id` on `host`. */
export async function open(id: SessionId, host: string = HOME): Promise<void> {
  const was = get();
  if (was.openId === id && was.openHost === host) return;
  // Another host's session: the one before is left on its own host.
  if (was.openId !== null && was.openHost !== host) {
    connOf(was.openHost)?.send({ t: "chat", session: null });
    void connOf(was.openHost)?.request({ t: "detach" }).catch(() => {});
  }
  clearScreen();
  openListed = false;
  set({ openId: id, openHost: host, screen: null, exited: null, openGone: false, chat: null });
  // Followed whichever view shows, so switching to Chat is instant.
  connOf(host)?.send({ t: "chat", session: id });
  await attach(id);
}

async function attach(id: SessionId): Promise<void> {
  const c = connOf(get().openHost);
  // Not connected yet: the handshake attaches the open session when it's done.
  if (c?.status !== "open") return;
  try {
    // No size: watching from a phone must not resize the desktop's session.
    await c.request({ t: "attach", session: id, size: null });
  } catch (e) {
    toast(`can't open: ${(e as Error).message}`);
  }
}

export async function close(): Promise<void> {
  if (get().openId === null) return;
  const c = connOf(get().openHost);
  clearScreen();
  set({ openId: null, openHost: HOME, screen: null, exited: null, openGone: false, chat: null });
  c?.send({ t: "chat", session: null });
  await c?.request({ t: "detach" }).catch(() => {});
}

/** Reads ended chat `key` (#498): its transcript, without starting its agent.
 * The daemon clears its unread mark. */
export function openPast(key: string, host: string = HOME): void {
  const was = get().pastChat;
  if (was?.key === key && was.host === host) return;
  void close();
  set({ pastChat: { key, host, chat: null } });
  // Not connected yet: the handshake asks for it when it's done.
  connOf(host)?.send({ t: "chat", session: null, past: key });
}

export function closePast(): void {
  const was = get().pastChat;
  if (!was) return;
  set({ pastChat: null });
  if (get().openId === null || get().openHost !== was.host) connOf(was.host)?.send({ t: "chat", session: null });
}

/** The terminal's own word that it has the keyboard, or hasn't: `ESC [ I`, `ESC [ O`. */
const isFocusReport = (data: number[]) => data.length === 3 && data[0] === 0x1b && data[1] === 0x5b && (data[2] === 0x49 || data[2] === 0x4f);

/** Bytes for `session` on `host`; the open session's host unless said. */
function input(session: SessionId, data: number[], host: string = get().openHost): boolean {
  const ok = connOf(host)?.send({ t: "input", session, data }) ?? false;
  // An answer's own keys go through here too: it says it was a button's after them.
  if (get().pressed === sessionKey(session, host)) set({ pressed: null });
  if (ok && !isFocusReport(data)) set({ replied: { key: sessionKey(session, host), at: Date.now() } });
  if (!ok) toast("not connected; nothing was sent");
  return ok;
}

/** Keys typed into the open session's terminal, already as the bytes to send. */
export function sendBytes(data: number[]): boolean {
  const id = get().openId;
  return id !== null && data.length > 0 && input(id, data);
}

/** Bytes for one session, whichever is open: what's owed to the one you just
 * left. False when its machine isn't connected; saying so is the caller's. */
export function sendBytesTo(session: SessionId, data: number[], host: string = HOME): boolean {
  return connOf(host)?.send({ t: "input", session, data }) ?? false;
}

/** The modes of the open session's program as last heard, ahead of the frame that shows them. */
export function openModes(): Modes | undefined {
  return latest()?.modes;
}

/**
 * Sizes the open session to the terminal you're typing in. Only the desktop
 * terminal does, once it has the keyboard: watching never resizes a session.
 */
export function resizeOpen(size: Size): void {
  const id = get().openId;
  if (id !== null) connOf(get().openHost)?.send({ t: "resize", session: id, size });
}

/** A screenful of the open session's history, or `null` when it can't be had. */
export async function scrollback(
  anchor: ScrollAnchor,
): Promise<{ from_top: number; history: number; rows: Row[] } | null> {
  const { openId: id, openHost: host } = get();
  const c = connOf(host);
  if (id === null || !c) return null;
  try {
    const reply = await c.request({ t: "scrollback", session: id, anchor });
    return reply.t === "scrollback" && isOpen(id, host) ? reply : null;
  } catch {
    return null;
  }
}

export function sendKey(key: Key): void {
  const id = get().openId;
  if (id !== null) input(id, keyBytes(key, get().screen?.modes));
}

/**
 * Types a message, then presses Enter once the program has read it as typing. Files
 * go first, each path on its own, which Claude Code and Codex attach as an image
 * when it is one; other files they read by path.
 */
function message(
  session: SessionId,
  text: string,
  modes?: Modes,
  paths: string[] = [],
  host: string = get().openHost,
): boolean {
  const parts = paths.flatMap((p) => [pathBytes(p, modes), textBytes(" ")]);
  if (text.trim()) parts.push(messageBytes(text, modes));
  parts.push(keyBytes("enter", modes));
  const [first, ...rest] = parts;
  if (!input(session, first, host)) return false;
  rest.forEach((part, i) =>
    setTimeout(() => input(session, part, host), ENTER_GAP_MS * (i + 1)),
  );
  return true;
}

export function sendMessage(text: string, paths: string[] = []): boolean {
  const id = get().openId;
  if (id === null || (!text.trim() && paths.length === 0)) return false;
  return message(id, text, get().screen?.modes, paths);
}

/**
 * Sends a file to the open session's machine, for a message to hand to the
 * agent: another host's goes through the home server to that host (#494), so
 * the path is one its agent can read. A photo is first made small, and a JPEG
 * if the agents can't attach its format.
 */
export async function sendFile(file: File, host: string = get().openHost): Promise<string> {
  const token = get().token;
  if (!token) throw new Error("pair this device first");
  return upload(token, await shrinkImage(file), host);
}

/** Marks an answer under way, its buttons dim at once; false if this prompt
 * has one already. A new prompt on the screen takes a tap straight away. */
function startAnswer(session: SessionId, choices: Choice[], choice: Choice, host: string): boolean {
  const seq = statusSeq(session, host);
  const key = sessionKey(session, host);
  if (answeringLabel(get().answering[key], choices, seq) !== null) return false;
  const a: Answering = { of: choicesKey(choices), label: choice.label, done: false, seq };
  set({ answering: { ...get().answering, [key]: a } });
  return true;
}

/** The session's status `seq`, which moves on with each prompt. */
export function statusSeq(session: SessionId, host: string = HOME): number | null {
  const s = get();
  const on = host === HOME ? s : s.hosts[host];
  return (
    on?.sessions.find((x) => x.id === session)?.status.seq ??
    on?.queue.find((q) => q.session === session)?.status.seq ??
    null
  );
}

/** Ends `a` if it's still the session's answer: a later one keeps its own. */
function endAnswer(key: string, a: Answering | undefined): void {
  if (!a || get().answering[key] !== a) return;
  const answering = { ...get().answering };
  delete answering[key];
  set({ answering });
}

/** Picks a choice: moves the program's cursor to it, then Enter. The buttons
 * show it sent at once and stay that way unless it doesn't go through. */
export async function answer(
  session: SessionId,
  choices: Choice[],
  choice: Choice,
  host: string = HOME,
): Promise<void> {
  if (!startAnswer(session, choices, choice, host)) return;
  await sendAnswer(session, choices, choice, host);
}

/** Sends an answer `startAnswer` marked, then confirms or takes it back. `follows`: the
 * pane may move on by itself once it's sent (#760). */
async function sendAnswer(
  session: SessionId,
  choices: Choice[],
  choice: Choice,
  host: string,
  quiet = false,
  follows = true,
): Promise<boolean> {
  const key = sessionKey(session, host);
  const mine = get().answering[key];
  const failed = () => {
    endAnswer(key, mine);
    if (!quiet) toast("Didn't go through; try again");
    return false;
  };
  const keys = choiceKeys(choices, choice);
  const modes = isOpen(session, host) ? get().screen?.modes : undefined;
  navigator.vibrate?.(10);
  if (keys === null) {
    // No cursor to move: the number picks it.
    const n = choice.n ?? choices.indexOf(choice) + 1;
    if (!input(session, [...new TextEncoder().encode(String(n))], host)) return failed();
  } else {
    for (const [i, k] of keys.entries()) {
      if (i) await new Promise((r) => setTimeout(r, KEY_GAP_MS));
      if (!input(session, keyBytes(k, modes), host)) return failed();
    }
  }
  // Keystrokes are fire-and-forget, and a phone just back from sleep can hold a
  // socket that says it's open but is dead. The daemon handles a connection's
  // messages in order, so a reply to this means the keys reached the program.
  try {
    const c = connOf(host);
    if (!c) throw new Error("not connected");
    await c.request({ t: "hello" });
  } catch {
    return failed();
  }
  // Answered: drop the inbox's buttons until the screen says otherwise. The
  // open session's dock reads the live screen, so its old buttons stay dim
  // until the program redraws them, or a few seconds pass.
  const prompts = { ...get().prompts };
  delete prompts[key];
  if (follows) set({ pressed: key });
  if (mine && get().answering[key] === mine) {
    const done = { ...mine, done: true };
    set({ prompts, answering: { ...get().answering, [key]: done } });
    window.setTimeout(() => endAnswer(key, done), ANSWERED_DIM_MS);
  } else {
    set({ prompts });
  }
  if (!quiet) toast(`${choice.label.slice(0, 40)} ✓`);
  return true;
}

/** How long a prompt may take to go once its answer's keys arrived, and how often to look. */
const TAKEN_MS = 8_000;
const TAKEN_LOOK_MS = 300;

/** `answer`, and what came of it (#762): `gone` once the session waits on no prompt,
 * `more` at its next question, `lost` when the same one is still there. */
export async function answerThrough(session: SessionId, choices: Choice[], choice: Choice, host: string = HOME): Promise<"gone" | "more" | "lost"> {
  const was = statusSeq(session, host);
  // Two questions of one prompt can have the same options.
  const asked = () => (isOpen(session, host) ? JSON.stringify([choicesKey(openChoices(get().screen)), openQuestion(get().screen)]) : "");
  const first = asked();
  if (!startAnswer(session, choices, choice, host)) return "lost";
  // Who pressed it moves on, once it's known to have arrived.
  if (!(await sendAnswer(session, choices, choice, host, true, false))) return "lost";
  const end = Date.now() + TAKEN_MS;
  for (;;) {
    await (host === HOME ? refresh() : refreshHost(host));
    const info = findSession(get(), session, host);
    if (!info || info.exited !== null || info.status.state !== "needs_input") return "gone";
    const another = isOpen(session, host) && openChoices(get().screen).length > 0 && asked() !== first;
    if (info.status.seq !== was || another) return "more";
    if (Date.now() >= end) return "lost";
    await new Promise((r) => setTimeout(r, TAKEN_LOOK_MS));
  }
}

/** Takes a finished session off the queue at once; the daemon hears right away. */
export async function markSeen(item: QueueItem, host: string = HOME): Promise<void> {
  if (host !== HOME) return markSeenFar(item, host);
  const key = ++pendingKey;
  shownOver.set(key, { change: { t: "seen", session: item.session, seq: item.status.seq }, host: HOME, sent: null });
  show();
  try {
    if (!conn) throw new Error("not connected");
    await conn.request({ t: "mark_seen", session: item.session, seq: item.status.seq });
    const p = shownOver.get(key);
    if (p) p.sent = Date.now();
    window.setTimeout(show, LAND_MS);
  } catch {
    // Not seen after all: it stays in the queue, as it would have without this.
    shownOver.delete(key);
  }
  show();
}

/** `markSeen` on another host: off its list at once, back if it didn't go. */
async function markSeenFar(item: QueueItem, host: string): Promise<void> {
  const was = get().hosts[host]?.queue ?? [];
  patchHost(host, { queue: was.filter((q) => q.session !== item.session) });
  try {
    const c = connOf(host);
    if (!c) throw new Error("not connected");
    await c.request({ t: "mark_seen", session: item.session, seq: item.status.seq });
  } catch {
    patchHost(host, { queue: was });
  }
}

export async function rename(
  id: SessionId,
  name: string | null,
  host: string = HOME,
): Promise<void> {
  await connOf(host)
    ?.request({ t: "rename", session: id, name })
    .catch((e) => toast(String(e.message)));
  void refresh();
}

/** The sessions whose conversations Watch follows (#378), by host (#507). The
 * wire calls it the board; each host's daemon is told its own. */
let watchFollowed = new Map<string, SessionId[]>();

/** Tells `host`'s daemon again what Watch follows there: a dropped connection forgets. */
function refollow(host: string): void {
  const ids = watchFollowed.get(host);
  if (ids?.length) connOf(host)?.send({ t: "follow_board", sessions: ids });
}

function onBoardChat(host: string, msg: Extract<ServerMsg, { t: "board_chat" }>): void {
  if (!watchFollowed.get(host)?.includes(msg.session)) return;
  const key = sessionKey(msg.session, host);
  const chats = get().watchChats;
  set({ watchChats: { ...chats, [key]: applyChat(chats[key] ?? null, msg) } });
}

/** Follows these sessions' conversations for Watch, each on its own host; none stops them. */
export function followWatch(watched: { id: SessionId; host: string }[]): void {
  const next = new Map<string, SessionId[]>();
  for (const w of watched) next.set(w.host, [...(next.get(w.host) ?? []), w.id]);
  const hosts = new Set([...watchFollowed.keys(), ...next.keys()]);
  const was = watchFollowed;
  watchFollowed = next;
  for (const host of hosts) {
    const ids = next.get(host) ?? [];
    if (ids.join() !== (was.get(host) ?? []).join()) connOf(host)?.send({ t: "follow_board", sessions: ids });
  }
  const keep = new Set(watched.map((w) => sessionKey(w.id, w.host)));
  const chats = get().watchChats;
  set({ watchChats: Object.fromEntries(Object.entries(chats).filter(([k]) => keep.has(k))) });
}

/** Every session watched now, on home and each connected host (#507). */
export function watchedNow(s: State = get()): Watched[] {
  return watchedAll(
    s.sessions,
    Object.entries(s.hosts).map(([name, h]) => ({ name, sessions: h.sessions })),
  );
}

/** Watches a session on `host`, or stops. Watch holds four across every host
 * (#507); each host's daemon still holds its own four. */
export async function setWatch(id: SessionId, on: boolean, host: string = HOME): Promise<void> {
  const name = findSession(get(), id, host)?.name ?? "it";
  const full = on ? watchFull(watchedNow().filter((w) => !(w.s.id === id && w.host === host)).length) : null;
  if (full) return toast(full);
  try {
    const c = connOf(host);
    if (!c) throw new Error(`not connected to ${host}`);
    await c.request({ t: "board", session: id, on });
    toast(on ? `Watching ${name}` : `Stopped watching ${name}`, on ? { label: "Show", run: () => (location.hash = HASH.watch) } : undefined);
  } catch (e) {
    toast((e as Error).message);
  }
  if (host === HOME) await refresh();
  else await refreshHost(host);
}

/** Acts on a session's close-out (backlog #362): close it (its shipped items'
 *  clean worktrees go too), go on to the next piece, or return its item. Says
 *  what happened; false when it didn't. */
export async function closeOut(id: SessionId, act: CloseAct, host: string = HOME): Promise<boolean> {
  try {
    const reply = await connOf(host)?.request({ t: "close_out", session: id, act });
    if (reply?.t === "text" && reply.text) toast(reply.text.charAt(0).toUpperCase() + reply.text.slice(1));
    return true;
  } catch (e) {
    toast(String((e as Error).message));
    return false;
  } finally {
    void refresh();
    if (host !== HOME) void refreshHost(host);
  }
}

/** Ships the item a session is on (#792), at once: the offer to close that follows needs
 * it shipped. `onClose`: what that offer does. Refused, it says why and offers nothing. */
export async function shipHere(item: Item, host: string, onClose: () => void): Promise<void> {
  try {
    await sendChange(item.id, { do: "status", status: "shipped" }, host);
    toast(`Shipped #${item.number}`, { label: "Close", run: onClose });
  } catch (e) {
    toast(`Can't ship #${item.number}: ${(e as Error).message}`);
  }
}

export async function kill(id: SessionId, host: string = HOME): Promise<void> {
  await connOf(host)
    ?.request({ t: "kill", session: id })
    .catch((e) => toast(String(e.message)));
  void refresh();
}

const REVIEWED: Record<ReviewAction["a"], string> = {
  accept: "Accepted",
  reject: "Rejected",
  retire: "Retired",
  restore: "Restored",
  reopen: "Reopened",
  confirm: "Confirmed",
  pin: "Pinned",
  unpin: "Unpinned",
  edit: "Saved",
  revise: "Accepted",
  scope: "Scoped",
  propose_scope: "Scope proposed for",
  decline_scope: "Kept everywhere:",
};

async function sendReview(d: Decision, action: ReviewAction, host: string): Promise<void> {
  await need(host).request({
    t: "review",
    project: d.project,
    id: d.id,
    action,
    seen: d.updated,
  });
}

/** Accepts or rejects a proposal at once, with Undo; the daemon hears when that's
 * gone, then `sent` runs. */
export function decide(d: Decision, a: "accept" | "reject", sent?: () => void, host: string = HOME): void {
  hold(
    `${REVIEWED[a]} #${d.id}`,
    { t: "decided", project: d.project, id: d.id },
    async () => {
      await sendReview(d, { a }, host);
      sent?.();
    },
    undefined,
    host,
  );
}

/** Rewords, retires or otherwise reviews a decision; the daemon pushes the new list. */
export async function review(
  d: Decision,
  action: ReviewAction,
  host: string = HOME,
): Promise<boolean> {
  try {
    await sendReview(d, action, host);
    navigator.vibrate?.(10);
    toast(`${REVIEWED[action.a]} #${d.id} ✓`);
    return true;
  } catch (e) {
    toast(`Couldn't: ${(e as Error).message}`);
    return false;
  }
}

/** Every project's decisions and your habits, as the daemon has them now; null
 * when it can't be asked. Not pushed: a page asks again after it changes one. */
/** The sessions decision `d` reached lately, the latest first (backlog #256).
 * Throws with the daemon's reason. */
export async function servedTo(d: Decision, host: string = HOME): Promise<ServedTo[]> {
  const reply = await need(host).request({ t: "served_to", project: d.project, id: d.id });
  if (reply.t !== "served_to") throw new Error("unexpected reply");
  return reply.sessions;
}

export async function allDecisions(host: string = HOME): Promise<Decision[] | null> {
  try {
    const reply = await need(host).request({ t: "decisions", cwd: null });
    return reply.t === "decisions" ? reply.decisions : null;
  } catch {
    return null;
  }
}

/** The review queue (backlog #550): a card per active decision with its
 * evidence, what needs a look first. Throws with the daemon's reason, so an
 * older daemon that doesn't know the request says so. */
export async function decisionCards(host: string = HOME): Promise<DecisionCard[]> {
  const reply = await need(host).request({ t: "decision_cards", cwd: null });
  if (reply.t !== "decision_cards") throw new Error("unexpected reply");
  return reply.cards;
}

/** The retro's lessons in every project, newest first (#425); null when they
 * can't be asked. */
export async function allLessons(host: string = HOME): Promise<Lesson[] | null> {
  try {
    const reply = await need(host).request({ t: "lessons", cwd: null });
    return reply.t === "lessons" ? reply.lessons : null;
  } catch {
    return null;
  }
}

/** Forgets lesson `l`: gone from its moment, and its tombstone keeps the retro
 * from writing it again. */
export async function forgetLesson(l: Lesson, host: string = HOME): Promise<boolean> {
  try {
    await need(host).request({ t: "forget_label", cwd: l.project, moment: `${l.label.conversation}:${l.label.call}` });
    toast("Forgot the lesson ✓");
    return true;
  } catch (e) {
    toast(`Couldn't: ${(e as Error).message}`);
    return false;
  }
}

/** Every doc, newest first, and how many an agent wrote since the list was last
 * opened; null when it can't be asked. */
export async function allDocs(host: string = HOME): Promise<{ docs: Doc[]; unread: number; at: number } | null> {
  try {
    const c = connOf(host);
    if (!c) throw new Error("not connected");
    const reply = await c.request({ t: "docs" });
    return reply.t === "docs" ? { docs: reply.docs, unread: reply.unread ?? 0, at: reply.at ?? 0 } : null;
  } catch {
    return null;
  }
}

/** The docs session `id` wrote, newest first (backlog #311). Throws with the daemon's reason. */
export async function sessionDocs(id: SessionId, host: string = HOME): Promise<Doc[]> {
  const c = connOf(host);
  if (!c) throw new Error("not connected");
  const reply = await c.request({ t: "docs", session: id });
  if (reply.t !== "docs") throw new Error("unexpected reply");
  return reply.docs;
}

/** Session `id`'s markdown and text files, and which of `check` (paths it
 * mentioned) pass the daemon's checks. Throws with its reason. */
export async function sessionFiles(
  id: SessionId,
  check: string[] = [],
  host: string = HOME,
): Promise<{ files: SessionFile[]; passing: FileMention[] }> {
  const c = connOf(host);
  if (!c) throw new Error("not connected");
  const reply = await c.request({ t: "session_files", session: id, check });
  if (reply.t !== "session_files") throw new Error("unexpected reply");
  return { files: reply.files, passing: reply.passing };
}

/** One of session `id`'s files, checked and cleaned by the daemon. Throws with its reason. */
export async function readSessionFile(
  id: SessionId,
  path: string,
  host: string = HOME,
): Promise<{ file: SessionFile; text: string }> {
  const c = connOf(host);
  if (!c) throw new Error("not connected");
  const reply = await c.request({ t: "read_session_file", session: id, path });
  if (reply.t !== "session_file_text") throw new Error("unexpected reply");
  return { file: reply.file, text: reply.text };
}

/** What session `id`'s agent showed (#744), newest first. */
export async function sessionPictures(id: SessionId, host: string = HOME): Promise<Picture[]> {
  const reply = await need(host).request({ t: "pictures", session: id });
  if (reply.t !== "pictures") throw new Error("unexpected reply");
  return reply.pictures;
}

/** One of them: a picture for an `<img>`, or a page's HTML. */
export async function sessionPicture(id: SessionId, picture: number, host: string = HOME): Promise<{ src: string } | { html: string }> {
  const token = get().token;
  if (!token) throw new Error("pair this device first");
  return shownFile(token, id, picture, host);
}

/** What every agent did since `sinceMs`, or since you were last gone (backlog
 * #105). Throws with the daemon's reason. */
export async function awayDigest(sinceMs: number | null, by: DigestGroup): Promise<Digest> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "digest", since_ms: sinceMs, by });
  if (reply.t !== "digest") throw new Error("unexpected reply");
  return reply.digest;
}

/** What the supervisor did, newest first, and whether it's on (backlog #180).
 * Throws with the daemon's reason. */
export async function supervisorLog(): Promise<{ entries: SupervisorEntry[]; on: boolean }> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "supervisor_log" });
  if (reply.t !== "supervisor_log") throw new Error("unexpected reply");
  return { entries: reply.entries, on: reply.on };
}

/** The daemon's web server page (backlog #321): sets what's given, then says
 * what the server is doing. Throws with the daemon's reason. */
export async function webServerConfig(
  change: { on?: boolean; listen?: string; url?: string; host_listen?: boolean } = {},
  host: string = HOME,
): Promise<WebServerState> {
  const reply = await need(host).request({ t: "web_server_config", ...change });
  if (reply.t !== "web_server_state") throw new Error("unexpected reply");
  return reply.state;
}

/** Whether a second agent reviews each piece's pull request (#571), after setting it
 * when `on` is given. Throws with the daemon's reason. */
export async function pieceReviews(on?: boolean, host: string = HOME): Promise<boolean> {
  const reply = await need(host).request(on === undefined ? { t: "piece_reviews" } : { t: "piece_reviews", on });
  if (reply.t !== "text") throw new Error("unexpected reply");
  return reply.text === "on";
}

/** Whether the daemon follows main (backlog #377), after setting it when `on`
 * is given. Throws with the daemon's reason (an agent asking, a versioned release). */
export async function followMain(on?: boolean, host: string = HOME): Promise<FollowMainState> {
  const reply = await need(host).request(on === undefined ? { t: "follow_main" } : { t: "follow_main", on });
  if (reply.t !== "follow_main") throw new Error("unexpected reply");
  return reply.state;
}

/** The pull requests the supervisor watches, as its poll last read them, and
 * when it reads them next (backlog #181); `fresh`, once it has read them from GitHub
 * again (#800). Throws with the daemon's reason. */
export async function supervisorWatch(
  host: string = HOME,
  fresh = false,
): Promise<{ prs: WatchedPr[]; polled_at?: number; next_at?: number; on: boolean }> {
  const reply = await need(host).request(fresh ? { t: "supervisor_watch", fresh } : { t: "supervisor_watch" });
  if (reply.t !== "supervisor_watch") throw new Error("unexpected reply");
  return { prs: reply.prs, polled_at: reply.polled_at ?? undefined, next_at: reply.next_at ?? undefined, on: reply.on };
}

/** A watched PR for the review run (backlog #365): its diff, its session's
 * wrap-up, CI state and collisions. Throws with the daemon's reason. */
export async function reviewPr(url: string): Promise<PrReview> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "review_pr", url });
  if (reply.t !== "pr_review") throw new Error("unexpected reply");
  return reply.review;
}

/** Merges a watched PR as you (backlog #365); what the daemon said. Throws with
 * gh's reason when it can't. */
export async function mergePr(url: string): Promise<string> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "merge_pr", url });
  if (reply.t !== "text") throw new Error("unexpected reply");
  return reply.text;
}

/** Your comment on a PR, to its session as its next prompt (backlog #365). */
export async function commentPr(url: string, text: string): Promise<string> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "comment_pr", url, text });
  if (reply.t !== "text") throw new Error("unexpected reply");
  return reply.text;
}

/** The orchestrator's session (`supervisor_session` on the wire), started if none
 * runs, in the daemon's default directory. Throws with the daemon's reason. */
export async function supervisorSession(): Promise<SessionId> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "supervisor_session", cwd: "", size: SPAWN_SIZE, env: [] });
  if (reply.t !== "session") throw new Error("unexpected reply");
  void refresh();
  reportColors(reply.info.id);
  return reply.info.id;
}

/** Goes to the orchestrator, starting it if none runs, or says why it can't. */
export async function openOrchestrator(): Promise<void> {
  try {
    location.hash = `#/s/${await supervisorSession()}`;
  } catch (e) {
    toast(`Orchestrator: ${(e as Error).message}`);
  }
}

/** Agent sessions that have ended, newest first (backlog #150). Throws with the
 * daemon's reason. */
export async function pastSessions(host: string = HOME): Promise<PastSession[]> {
  const reply = await need(host).request({ t: "history" });
  if (reply.t !== "history") throw new Error("unexpected reply");
  return reply.sessions;
}

/** The past sessions of every other connected host (#530), by host. One that
 * fails to answer is left out: its connection reports itself. */
export async function farPastSessions(): Promise<Record<string, PastSession[]>> {
  const names = Object.entries(get().hosts)
    .filter(([, h]) => h.status === "open")
    .map(([name]) => name);
  const got = await Promise.all(
    names.map(async (name) => [name, await pastSessions(name).catch(() => null)] as const),
  );
  return Object.fromEntries(got.flatMap(([name, past]) => (past ? [[name, past]] : [])));
}

/** Starts the past session `key` again and returns the session it runs in.
 * Throws with the daemon's reason. */
/** Starts past session `key` again; for an ended chat, `text` is the reply it
 * comes back on (#498). */
export async function resume(key: string, text = "", host: string = HOME): Promise<SessionId> {
  const reply = await need(host).request({ t: "resume", key, size: SPAWN_SIZE, env: [], text });
  if (reply.t !== "session") throw new Error("unexpected reply");
  void refresh();
  reportColors(reply.info.id, host);
  return reply.info.id;
}

/** The repositories every picker offers (backlog #240). */
export async function repoList(host: string = HOME): Promise<RepoList> {
  const reply = await need(host).request({ t: "repos" });
  if (reply.t !== "repos") throw new Error("unexpected reply");
  return reply.list;
}

/** Changes which repositories pickers offer; the list as it is after. Throws
 * with the daemon's reason (not a git repository, no such folder). */
export async function repoEdit(edit: RepoEdit, host: string = HOME): Promise<RepoList> {
  const reply = await need(host).request({ t: "repo_edit", edit });
  if (reply.t !== "repos") throw new Error("unexpected reply");
  return reply.list;
}

/** The wiki of `cwd`'s repository (backlog #210). Throws with the daemon's reason. */
export async function wikiListing(cwd: string, host: string = HOME): Promise<WikiListing> {
  const reply = await need(host).request({ t: "wiki", cwd });
  if (reply.t !== "wiki") throw new Error("unexpected reply");
  return reply.listing;
}

/** One wiki page in full. Throws with the daemon's reason. */
export async function wikiPage(cwd: string, page: string, host: string = HOME): Promise<WikiPage> {
  const reply = await need(host).request({ t: "wiki_page", cwd, page });
  if (reply.t !== "wiki_page") throw new Error("unexpected reply");
  return reply.page;
}

/** Starts the agent that maps `cwd`'s repository into its wiki (with `stale`,
 * rewrites only the stale pages) and returns its session: the running one, if
 * one is already at it. Throws with the daemon's reason. */
export async function wikiExplore(cwd: string, stale: boolean, host: string = HOME): Promise<SessionId> {
  const reply = await need(host).request({ t: "wiki_explore", cwd, stale, agent: "claude", size: SPAWN_SIZE, env: [] });
  if (reply.t !== "session") throw new Error("unexpected reply");
  void (host === HOME ? refresh() : refreshHost(host));
  reportColors(reply.info.id, host);
  return reply.info.id;
}

/** Starts the tutor, an agent that teaches Valkyrie one lesson at a time, and
 * returns its session: the running one, if one is already teaching. Throws with
 * the daemon's reason. */
export async function startTutor(): Promise<SessionId> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "tutor", agent: "claude", size: SPAWN_SIZE, env: [] });
  if (reply.t !== "session") throw new Error("unexpected reply");
  void refresh();
  reportColors(reply.info.id);
  return reply.info.id;
}

/** The sessions whose history since `sinceMs` holds every word of `query`,
 * newest first (backlog #106). Throws with the daemon's reason. */
export async function searchHistory(query: string, sinceMs: number | null, limit = 30): Promise<SearchResults> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "search", query, since_ms: sinceMs, limit });
  if (reply.t !== "search") throw new Error("unexpected reply");
  return reply.results;
}

/** `searchHistory` on home and every far host at once (#495), tagged by host.
 * Throws when home fails; a far host that fails or isn't connected is a line. */
export async function searchEverywhere(query: string, sinceMs: number | null, limit = 30): Promise<MergedSearch> {
  const far = Object.entries(get().hosts).map(async ([host, h]): Promise<HostAnswer> => {
    const skipped = skipReason(reach(h.status, h.paired), h.mismatch);
    const c = farConns.get(host);
    if (skipped !== null || !c) return { host, skipped: skipped ?? "still connecting" };
    try {
      const reply = await c.request({ t: "search", query, since_ms: sinceMs, limit });
      if (reply.t !== "search") throw new Error("unexpected reply");
      return { host, results: reply.results };
    } catch (e) {
      return { host, failed: (e as Error).message };
    }
  });
  const [home, ...answers] = await Promise.all([searchHistory(query, sinceMs, limit), ...far]);
  return mergeSearch(home, answers, limit);
}

/** One doc's text, by the key its list entry carries. Throws with the daemon's reason. */
export async function openDoc(key: string, host: string = HOME): Promise<Doc> {
  const c = connOf(host);
  if (!c) throw new Error("not connected");
  const reply = await c.request({ t: "open_doc", key });
  if (reply.t !== "doc") throw new Error("unexpected reply");
  return reply.doc;
}

/** A doc's comments; none on one without a valk-id. Throws with the daemon's reason. */
export async function docComments(key: string, host: string = HOME): Promise<DocComment[]> {
  const reply = await need(host).request({ t: "doc_comments", key });
  if (reply.t !== "doc_comments") throw new Error("unexpected reply");
  return reply.comments;
}

/** What the Inbox's Approve posts on a plan (#359): a comment the daemon counts
 * as approving it, which its agent hears at its next prompt. */
export const APPROVE_COMMENT = "lgtm";

/** Approves plan doc `id` on `host` from the Inbox with an approving comment, and says who hears it. */
export async function approvePlan(id: number, host: string = HOME): Promise<void> {
  try {
    const { to } = await commentDoc(String(id), null, APPROVE_COMMENT, host);
    toast(to ? `Approved doc ${id} · ${to} hears it next` : `Approved doc ${id}`);
  } catch (e) {
    toast((e as Error).message);
  }
}

/** Comments on a doc, or on the block `quote` reads. Returns them all, and the
 * running session that hears it at its next prompt, if any. */
export async function commentDoc(
  key: string,
  quote: string | null,
  text: string,
  host: string = HOME,
): Promise<{ comments: DocComment[]; to?: string }> {
  const reply = await need(host).request({ t: "comment_doc", key, text, ...(quote ? { quote } : {}) });
  if (reply.t !== "doc_comments") throw new Error("unexpected reply");
  return { comments: reply.comments, to: reply.to ?? undefined };
}

/** Closes a comment; returns the doc's comments. */
export async function resolveComment(key: string, comment: number, host: string = HOME): Promise<DocComment[]> {
  const reply = await need(host).request({ t: "resolve_comment", key, comment });
  if (reply.t !== "doc_comments") throw new Error("unexpected reply");
  return reply.comments;
}

/** A save or restore: the doc as written, or with `conflict`, as it is on disk now. */
export type Saved = { doc: Doc; conflict: boolean };

/** The user's save from the editor, over the version whose hash
 * `base` is. Throws with the daemon's reason. */
export async function saveDoc(key: string, base: string, body: string, host: string = HOME): Promise<Saved> {
  const reply = await need(host).request({ t: "save_doc", key, base, body });
  if (reply.t !== "doc_saved") throw new Error("unexpected reply");
  return { doc: reply.doc, conflict: !!reply.conflict };
}

/** A doc's past versions, newest first, and one's whole text when asked. */
export async function docHistory(key: string, version?: string, host: string = HOME): Promise<{ versions: DocVersion[]; text?: string }> {
  const reply = await need(host).request({ t: "doc_history", key, ...(version ? { version } : {}) });
  if (reply.t !== "doc_history") throw new Error("unexpected reply");
  return { versions: reply.versions, text: reply.text ?? undefined };
}

/** Puts a past version back over the version whose hash `base` is. */
export async function restoreDoc(key: string, base: string, version: string, host: string = HOME): Promise<Saved> {
  const reply = await need(host).request({ t: "restore_doc", key, base, version });
  if (reply.t !== "doc_saved") throw new Error("unexpected reply");
  return { doc: reply.doc, conflict: !!reply.conflict };
}

/** Deletes a doc if `base` is still on disk: the token that puts it back, or
 * the doc as it is now if someone saved since. */
export async function deleteDoc(key: string, base: string, host: string = HOME): Promise<{ token: string } | { conflict: Doc }> {
  const reply = await need(host).request({ t: "delete_doc", key, base });
  if (reply.t === "doc_deleted") return { token: reply.token };
  if (reply.t === "doc_saved") return { conflict: reply.doc };
  throw new Error("unexpected reply");
}

/** Deleted docs that can still be put back, newest first; none when it can't be asked. */
export async function deletedDocs(host: string = HOME): Promise<DeletedDoc[]> {
  try {
    const c = connOf(host);
    if (!c) return [];
    const reply = await c.request({ t: "deleted_docs" });
    return reply.t === "deleted_docs" ? reply.docs : [];
  } catch {
    return [];
  }
}

/** Puts a deleted doc back where it was. */
export async function undeleteDoc(token: string, host: string = HOME): Promise<Doc> {
  const reply = await need(host).request({ t: "undelete_doc", token });
  if (reply.t !== "doc") throw new Error("unexpected reply");
  return reply.doc;
}

/** The Docs list listed `at` is open: clear the Inbox's unread count. What came
 * in after `at` stays unread, since the list didn't show it. */
export function docsSeen(at: number, host: string = HOME): void {
  // The Inbox's count is home's: another host's docs only clear there.
  if (host === HOME) set({ unreadDocs: 0 });
  void connOf(host)?.request({ t: "docs_seen", at }).catch(() => undefined);
}

/** Asks how many docs are unread, for the Inbox's count: the count alone, not the list. */
export async function refreshUnreadDocs(): Promise<void> {
  try {
    if (!conn) return;
    const reply = await conn.request({ t: "docs", count_only: true });
    if (reply.t === "docs") set({ unreadDocs: reply.unread ?? 0 });
  } catch {
    // Not connected, or the daemon can't be asked: keep the last count.
  }
}

/** The choices on the open session's screen right now. */
export function openChoices(screen: Screen | null): Choice[] {
  return screen ? findChoices(screenText(screen)) : [];
}

/** What those choices answer, off the same screen. */
export function openQuestion(screen: Screen | null): string | null {
  return screen ? promptQuestion(screenText(screen)) : null;
}

/** Tells a session we started the colors it is shown in, so its programs can tell a light look from a dark one. */
function reportColors(session: SessionId, host: string = HOME): void {
  const colors = termColors();
  if (colors) connOf(host)?.send({ t: "term_colors", session, colors });
}

/** The size a new session starts at; a TUI that attaches later resizes it. */
const SPAWN_SIZE = { cols: 120, rows: 40 };

/** Starts a session (DESIGN §8.8) and returns its id. */
export async function spawn(
  command: string[],
  cwd: string,
  name: string | null,
  worktree: string | null = null,
  host: string = HOME,
): Promise<SessionId> {
  const c = connOf(host);
  if (!c) throw new Error("not connected");
  const spec = { command, cwd, name, size: SPAWN_SIZE, env: [], worktree };
  const reply = await c.request({ t: "spawn", spec });
  if (reply.t !== "session") throw new Error("unexpected reply");
  void (host === HOME ? refresh() : refreshHost(host));
  reportColors(reply.info.id, host);
  return reply.info.id;
}

let places: Promise<Places> | null = null;

/** This machine's home folder, where a session with no repository starts, and your shell. */
function homePlaces(): Promise<Places> {
  const token = useApp.getState().token;
  if (!token) return Promise.reject(new Error("not signed in"));
  places ??= getJson<Places>(token, "/api/places").catch((e: Error) => {
    places = null;
    throw e;
  });
  return places;
}

/**
 * Starts a typed task: in a worktree of its own of `repo`, or in the home
 * folder when it names none (backlog #292). Returns the session's id.
 */
export async function startTask(command: string[], repo: string | null, name: string): Promise<SessionId> {
  return repo ? spawn(command, repo, name, "") : spawn(command, (await homePlaces()).home, name, null);
}

/** Starts your shell in `repo` itself, or in the home folder with none (#576),
 * as the TUI's composer does. Returns the session's id. */
export async function startShell(repo: string | null): Promise<SessionId> {
  const { home, shell } = await homePlaces();
  return spawn([shell], repo ?? home, null);
}

/** Where chats run and on what (#452), on `host`: each has its own. */
export async function chatSettings(host: string = HOME): Promise<ChatSettings> {
  const reply = await need(host).request({ t: "chat_settings" });
  if (reply.t !== "chat_settings") throw new Error("unexpected reply");
  return reply.settings;
}

/** Changes `host`'s chat settings; the daemon's refusal is thrown. */
export async function setChatSettings(set: ChatSettings, host: string = HOME): Promise<ChatSettings> {
  const reply = await need(host).request({ t: "chat_settings", set });
  if (reply.t !== "chat_settings") throw new Error("unexpected reply");
  return reply.settings;
}

/** Starts a chat (#452) on `host`, in its home folder, opening on `text`;
 * `model` for this chat only. Its session. */
export async function startChat(text: string, model: string | null, host: string = HOME): Promise<SessionId> {
  const reply = await need(host).request({ t: "start_chat", text, model, size: SPAWN_SIZE, env: [] });
  if (reply.t !== "session") throw new Error("unexpected reply");
  void refresh();
  reportColors(reply.info.id, host);
  return reply.info.id;
}

/** The summary moving chat `session` would take (#497): its own agent's, or
 * its last reply with `fallback` saying why. Can take a minute. */
export async function draftMove(session: SessionId): Promise<{ summary: string; fallback: string | null }> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "draft_move", session }, 180_000);
  if (reply.t !== "move_draft") throw new Error("unexpected reply");
  return { summary: reply.summary, fallback: reply.fallback ?? null };
}

/** Moves chat `session` to the repo at `cwd` (#497); the session it started. */
export async function moveChat(
  session: SessionId,
  to: { cwd: string; agent: string; model: string; profile: ContextProfile | null; summary: string; transcript: boolean },
): Promise<SessionId> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "move_chat", session, ...to, size: SPAWN_SIZE, env: [] });
  if (reply.t !== "session") throw new Error("unexpected reply");
  void refresh();
  reportColors(reply.info.id);
  return reply.info.id;
}

/** Writes down a backlog item; its id. */
export async function addItem(item: NewItem, host: string = HOME): Promise<number> {
  const reply = await need(host).request({ t: "add_item", item });
  if (reply.t !== "item") throw new Error("unexpected reply");
  return reply.item.id;
}

/**
 * Writes a live agent session down as a backlog item whose card follows it
 * (`valk todo adopt`, the TUI's A; backlog #463), titled by its name or last
 * prompt. The user only: the daemon refuses an agent.
 */
export async function adoptSession(session: SessionId, host: string = HOME): Promise<void> {
  // Into the backlog of the host the session runs on (#507): its daemon decides.
  const c = connOf(host);
  if (!c) return;
  try {
    const reply = await c.request({ t: "adopt_session", session, title: null, kind: "feature" });
    const on = host === HOME ? "" : ` on ${host}`;
    if (reply.t === "item") toast(`Adopted${on} as #${reply.item.number} ${reply.item.title}`);
  } catch (e) {
    toast((e as Error).message);
  }
}

/** Changes a backlog item, saying what else happened (a worktree taken away). */
export async function changeItem(
  id: number,
  change: ItemChange,
  host: string = HOME,
): Promise<boolean> {
  const c = connOf(host);
  if (!c) return false;
  try {
    const reply = await c.request({ t: "change_item", id, change });
    if (reply.t === "item" && reply.note) toast(reply.note);
    return true;
  } catch (e) {
    toast((e as Error).message);
    return false;
  }
}

async function sendChange(id: number, change: ItemChange, host: string): Promise<string | null> {
  const reply = await need(host).request({ t: "change_item", id, change });
  return reply.t === "item" ? (reply.note ?? null) : null;
}

/** Sets several backlog items' status at once, under one Undo (the filed tray's
 * Keep and Drop, #252): `Kept 6` or `Dropped 6`. */
export function setStatuses(ids: number[], status: "open" | "dropped", host: string = HOME): void {
  if (ids.length === 1) return setStatus(ids[0], status, host);
  const items = itemsOn(get(), host);
  const changes: Change[] = ids.map((id) => {
    const item = items.find((i) => i.id === id);
    return { t: "item", id, patch: { status: status === "open" && item?.unaccepted ? "proposed" : status } };
  });
  hold(`${status === "open" ? "Kept" : "Dropped"} ${ids.length}`, changes, async () => {
    // All at once: a page going away sends what it can now, and never sees a reply.
    const said = await Promise.allSettled(ids.map((id) => sendChange(id, { do: "status", status }, host)));
    const refused = said.find((r) => r.status === "rejected");
    if (refused) throw refused.reason;
    return said.flatMap((r) => (r.status === "fulfilled" && r.value ? [r.value] : [])).join(" · ") || null;
  }, undefined, host);
}

/** Sets a backlog item's status at once, with Undo; the daemon hears when that's gone. */
/** `said`: what the caller knows of it, for the toast when it isn't in the
 * list yet, as a Needs you move before the backlog push (#476). */
export function setStatus(id: number, status: Item["status"], host: string = HOME, said?: StatusSaid): void {
  // As shown: a change still held counts, such as a ship before this reopen.
  const items = itemsOn(get(), host);
  const item = items.find((i) => i.id === id);
  // Reopening one shipped or dropped before it was accepted proposes it again.
  const shown = status === "open" && item?.unaccepted ? "proposed" : status;
  hold(
    statusToast(items, id, status, said),
    { t: "item", id, patch: { status: shown } },
    () => sendChange(id, { do: "status", status }, host),
    undefined,
    host,
  );
}



/** Edits a backlog item at once, with Undo; the daemon hears when that's gone.
 * Refused, the toast offers the editor again with the edit in it. */
export function editItem(id: number, change: Extract<ItemChange, { do: "edit" }>, host: string = HOME): void {
  const retry = {
    label: "Edit again",
    run: () => {
      failedEdits.set(failedKey(id, host), change);
      location.hash = itemHash(id, host, true);
    },
  };
  hold(`Saved #${itemNo(itemsOn(get(), host), id)}`, { t: "item", id, patch: editPatch(change) }, () => sendChange(id, change, host), retry, host);
}

/** Moves a backlog item within its lane, or back to priority order (#579), at once
 * and with Undo, since a drag is easily made by accident on a phone. */
export function placeItem(id: number, to: PlaceAt, host: string = HOME): void {
  const items = itemsOn(get(), host);
  const places = placed(items, id, to);
  if (!places) return toast("That item is gone from the list");
  const no = `#${itemNo(items, id)}`;
  hold(
    to.at === "priority" ? `${no} back in priority order` : `Moved ${no}`,
    places.map(([id, place]) => ({ t: "item", id, patch: { place } })),
    () => sendChange(id, { do: "place", to }, host),
    undefined,
    host,
  );
}

const failedKey = (id: number, host: string) => (host === HOME ? `${id}` : `${id}@${host}`);

/** Edits the daemon refused, by item, for the editor to open with again. */
const failedEdits = new Map<string, Extract<ItemChange, { do: "edit" }>>();

/** The refused edit of item `id` to start the editor from, once; null without one. */
export function takeFailedEdit(id: number, host: string = HOME): Extract<ItemChange, { do: "edit" }> | null {
  const change = failedEdits.get(failedKey(id, host)) ?? null;
  failedEdits.delete(failedKey(id, host));
  return change;
}

/** Deletes a backlog item at once, with Undo; the daemon hears when that's gone. */
export function removeItem(id: number, host: string = HOME): void {
  hold(`Deleted #${itemNo(itemsOn(get(), host), id)}`, { t: "item_gone", id }, async () => {
    const reply = await need(host).request({ t: "delete_item", id });
    return reply.t === "item" ? (reply.note ?? null) : null;
  }, undefined, host);
}

/** Leaves a handoff note on a backlog item. */
export async function noteItem(id: number, text: string, host: string = HOME): Promise<boolean> {
  const c = connOf(host);
  if (!c) return false;
  try {
    await c.request({ t: "note_item", id, text });
    return true;
  } catch (e) {
    toast((e as Error).message);
    return false;
  }
}

/** The ids of the open items whose branch is merged, as the daemon last fetched (it
 * doesn't fetch, nor does `valk web`); with none, says why and returns none. */
export async function checkMerged(
  shown: (id: number) => boolean = () => true,
  host: string = HOME,
): Promise<number[]> {
  const c = connOf(host);
  if (!c) return [];
  try {
    const reply = await c.request({
      t: "ship_merged",
      dry_run: true,
      only: null,
    });
    if (reply.t !== "shipped") return [];
    // Only the items the board shows, so a filtered board never ships another repository's.
    const shipped = reply.shipped.filter((s) => shown(s.id));
    const kept = reply.kept.filter((k) => shown(k.id));
    toast(
      shipped.length ? wouldShip(shipped, kept) : shippedSummary(shipped, kept),
    );
    return shipped.map((s) => s.id);
  } catch (e) {
    toast((e as Error).message);
    return [];
  }
}

/** Ships the items `checkMerged` found, those still merged, toasting what happened. */
export async function shipMerged(only: number[], host: string = HOME): Promise<void> {
  const c = connOf(host);
  if (!c) return;
  try {
    const reply = await c.request({
      t: "ship_merged",
      dry_run: false,
      only,
    });
    if (reply.t === "shipped") toast(shippedSummary(reply.shipped, reply.kept));
  } catch (e) {
    toast((e as Error).message);
  }
}

/** Marks a report on `host` read (#450, #503): it leaves the Inbox, for
 * History's Reports when it's home's. Shown read at once; the daemon's push
 * confirms it. */
export async function readReport(id: number, host: string = HOME): Promise<void> {
  const c = connOf(host);
  const reports = host === HOME ? get().reports : (get().hosts[host]?.reports ?? []);
  if (!c || !reports.some((r) => r.id === id && !r.read)) return;
  const marked = reports.map((r) => (r.id === id ? { ...r, read: true } : r));
  if (host === HOME) set({ reports: marked });
  else patchHost(host, { reports: marked });
  try {
    await c.request({ t: "mark_report_read", id });
  } catch (e) {
    toast((e as Error).message);
  }
}

/** Asks the daemon about or changes its scheduled jobs (#477). Changes are the
 * user's, which a paired device is; the push brings the new list. Throws the
 * daemon's error, word for word: its checks are `valk jobs add`'s. */
async function jobs(action: JobAction, host: string) {
  return need(host).request({ t: "jobs", action });
}

/** Adds a job, or replaces the one of its name. The daemon's refusal, or null. */
export async function putJob(job: Job, replace: boolean, host: string = HOME): Promise<string | null> {
  try {
    await jobs({ do: "put", job, replace }, host);
    return null;
  } catch (e) {
    return (e as Error).message;
  }
}

/** Removes, pauses or resumes, or runs a job; a refusal is a toast. True when it took. */
export async function jobAct(
  action: Extract<JobAction, { do: "remove" | "pause" | "run" }>,
  done?: string,
  host: string = HOME,
): Promise<boolean> {
  try {
    await jobs(action, host);
    if (done) toast(done);
    return true;
  } catch (e) {
    toast((e as Error).message);
    return false;
  }
}

/** Approves a job proposed on `host` (#522), as `job` when the user edited it,
 * or rejects it. The daemon's refusal, or null; the push brings the new lists. */
export async function answerJob(id: number, approve: boolean, job?: Job, host: string = HOME): Promise<string | null> {
  try {
    await jobs({ do: "answer", id, approve, job: job ?? null }, host);
    return null;
  } catch (e) {
    return (e as Error).message;
  }
}

/** A job's runs, newest first. */
export async function jobRuns(name: string, host: string = HOME): Promise<JobRunRecord[]> {
  const reply = await jobs({ do: "history", name }, host);
  return reply.t === "job_runs" ? reply.runs : [];
}

/** Deletes every worktree's idle cargo build output on `host` (#300), toasting what it freed. */
export async function freeDisk(host: string = HOME): Promise<void> {
  try {
    const reply = await need(host).request({ t: "free_disk" });
    if (reply.t === "text") toast(reply.text);
  } catch (e) {
    toast((e as Error).message);
  }
}

/** Takes what's wrong with home's install off Needs you until there's more (#373). */
export async function hideFindings(): Promise<void> {
  try {
    await need(HOME).request({ t: "hide_findings" });
  } catch (e) {
    toast((e as Error).message);
  }
}

/** Takes a step on a flagged session: the one offered, its alternative, or leave. */
export async function takeStep(
  session: SessionId,
  seq: number,
  action: StepAction,
  host: string = HOME,
): Promise<boolean> {
  const c = connOf(host);
  if (!c) return false;
  try {
    const reply = await c.request({ t: "take_step", session, seq, action });
    if (reply.t === "step_taken") toast(reply.said);
    set({ pressed: sessionKey(session, host), replied: { key: sessionKey(session, host), at: Date.now() } });
    return true;
  } catch (e) {
    toast((e as Error).message);
    return false;
  }
}

/** What a backlog item's checkout holds now; null without one. */
export async function itemFacts(id: number, host: string = HOME): Promise<ItemFacts | null> {
  const c = connOf(host);
  if (!c) return null;
  const reply = await c.request({ t: "item_facts", id });
  return reply.t === "item_facts" ? reply.facts : null;
}

/** The steps recorded on a backlog item (#733), the user's answers to them, and the ids
 * of those done on a commit its branch has moved on from. */
export async function itemSteps(id: number, host: string = HOME): Promise<StepsOf> {
  const reply = await need(host).request({ t: "item_steps", id });
  if (reply.t !== "item_steps") throw new Error("unexpected reply");
  return { steps: reply.steps, answers: reply.answers, moved: reply.moved };
}

/** Approves the mockup recorded as `step`, or says what should change; what the agent
 * hears of it, in words. Refused once there's a newer one. */
export async function answerMockup(id: number, step: number, approved: boolean, comment: string, host: string = HOME): Promise<string> {
  const reply = await need(host).request({ t: "answer_step", id, step, approved, comment });
  if (reply.t !== "item") throw new Error("unexpected reply");
  return reply.note ?? "";
}

/** What an ask (#745) would have you accept, as it is now. */
export async function readAsk(of: AskOf, host: string = HOME): Promise<AskShown> {
  const reply = await need(host).request({ t: "read_ask", of });
  if (reply.t !== "ask") throw new Error("unexpected reply");
  return reply.shown;
}

/** Your answer to the ask you read as `mark`: how its agent hears of it, or the ask as
 * it is now, where that changed and so nothing was answered. */
export async function answerAsk(of: AskOf, mark: string, accept: boolean, comment: string, host: string = HOME): Promise<{ note: string; changed: AskShown | null }> {
  const reply = await need(host).request({ t: "answer_ask", of, mark, accept, comment });
  if (reply.t !== "ask_answered") throw new Error("unexpected reply");
  return { note: reply.note ?? "", changed: reply.changed ?? null };
}

/** Longer than the daemon takes to find out. */
const TOLD_MS = 25_000;

/** Whether the agent has the answer you just gave (#762): null once its turn began on
 * it, else why it hasn't. */
export async function answerTold(of: AnswerOf, host: string = HOME): Promise<string | null> {
  try {
    const reply = await need(host).request({ t: "answer_told", of }, TOLD_MS);
    if (reply.t !== "told") throw new Error("unexpected reply");
    return reply.heard ? null : (reply.note ?? "Its agent wasn't told yet.");
  } catch (e) {
    return `Can't tell whether its agent heard it: ${(e as Error).message}`;
  }
}

/** An image one of an item's steps kept, by its stored name, for an `<img>`. */
export async function stepPicture(item: number, name: string, host: string = HOME): Promise<string> {
  const token = get().token;
  if (!token) throw new Error("pair this device first");
  return stepImage(token, item, name, host);
}

/** Starts an agent on a backlog item, in a worktree of its own; the session's id.
 * `model` absent keeps the item's last one for that agent, `""` is the agent's own. */
export async function launchItem(
  id: number,
  agent: BriefAgent,
  worktree = true,
  model?: string,
  host: string = HOME,
): Promise<SessionId> {
  const reply = await need(host).request({
    t: "launch_item",
    id,
    agent,
    worktree,
    size: SPAWN_SIZE,
    env: [],
    ...(model === undefined ? {} : { model }),
  });
  if (reply.t !== "session") throw new Error("unexpected reply");
  void (host === HOME ? refresh() : refreshHost(host));
  reportColors(reply.info.id, host);
  return reply.info.id;
}

/** Starts `agent` refining an item (#732), or finds the one that is; its session. */
export async function refineItem(id: number, agent: string, model?: string, host: string = HOME): Promise<SessionId> {
  const reply = await need(host).request({ t: "refine_item", id, agent, size: SPAWN_SIZE, env: [], ...(model === undefined ? {} : { model }) });
  if (reply.t !== "session") throw new Error("unexpected reply");
  void (host === HOME ? refresh() : refreshHost(host));
  reportColors(reply.info.id, host);
  return reply.info.id;
}

/** This device, to the daemon: what's half-written is kept here, for all its tabs. */
function deviceId(): string {
  const had = localStorage.getItem("valk.device");
  if (had) return had;
  const id = Math.random().toString(36).slice(2);
  localStorage.setItem("valk.device", id);
  return id;
}
/** What each refining session's daemon was last told, by `sessionKey`. */
const halfTold = new Map<string, boolean>();

/** Tells each refining session's daemon whether a message to it is half-written here:
 * only this device has it, and the session mustn't close on it (#732). */
export function tellHalfWritten(): void {
  const s = get();
  for (const host of [HOME, ...Object.keys(s.hosts)]) {
    const boot = host === HOME ? s.boot : s.hosts[host]?.boot;
    for (const { refining } of itemsOn(s, host)) {
      if (!refining || refining.boot !== boot) continue;
      const key = sessionKey(refining.session, host);
      try {
        const on = !!localStorage.getItem(`valk.draft.${key}`);
        if (on !== halfTold.get(key) && connOf(host)?.send({ t: "half_written", session: refining.session, from: deviceId(), on })) halfTold.set(key, on);
      } catch {
        /* no drafts kept here */
      }
    }
  }
}

/** `host` may have restarted: it's told again. */
function forgetHalfWritten(host: string): void {
  for (const key of [...halfTold.keys()]) if (key === sessionKey(parseInt(key, 10), host)) halfTold.delete(key);
  tellHalfWritten();
}

/** Types a message into a session that may not be the open one. */
export function sendTo(session: SessionId, text: string, host: string = HOME): boolean {
  if (!text.trim()) return false;
  const modes = isOpen(session, host) ? get().screen?.modes : undefined;
  return message(session, text, modes, [], host);
}

/** Session `id` on `host`, as its daemon last listed it. */
export function findSession(s: State, id: SessionId, host: string = HOME): SessionInfo | undefined {
  return (host === HOME ? s.sessions : s.hosts[host]?.sessions)?.find((x) => x.id === id);
}

/** Whether `session` on `host` is the one on screen. */
function isOpen(session: SessionId, host: string): boolean {
  return get().openId === session && get().openHost === host;
}

/** Answers several prompts, one after another, each with its own choice. */
export async function answerAll(
  answers: { session: SessionId; choices: Choice[]; choice: Choice; host?: string }[],
): Promise<void> {
  // Every card shows sent at once; the keys still go one prompt at a time.
  // One answered on its own says so itself. Ones already on their way from
  // another tap aren't this batch's to count.
  const started = answers.filter((a) => startAnswer(a.session, a.choices, a.choice, a.host ?? HOME));
  const quiet = started.length > 1;
  const missed: Missed[] = [];
  for (const a of started) {
    const host = a.host ?? HOME;
    const seq = statusSeq(a.session, host);
    if (!(await sendAnswer(a.session, a.choices, a.choice, host, quiet))) missed.push({ ...a, host, seq });
  }
  if (!quiet) return;
  toast(
    batchSummary(started.length - missed.length, started.length),
    missed.length ? { label: "Retry", run: () => void retryAll(missed) } : undefined,
  );
}

/** An Allow all answer that didn't go through, with the status `seq` it was sent at. */
type Missed = { session: SessionId; choices: Choice[]; choice: Choice; host: string; seq: number | null };

/** Tries again the ones still showing the prompt they missed. One that moved
 * on isn't sent the old answer's keys: another prompt, even with the same
 * choices, or the keys landed after all and only the confirm was lost. */
function retryAll(missed: Missed[]): void {
  const still = missed.filter((a) => {
    const now = get().prompts[sessionKey(a.session, a.host)]?.choices;
    return (
      now !== undefined &&
      choicesKey(now) === choicesKey(a.choices) &&
      statusSeq(a.session, a.host) === a.seq
    );
  });
  if (!still.length) return toast("Those prompts have moved on");
  void answerAll(still);
}
