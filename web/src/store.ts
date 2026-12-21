// App state: the connection, the session list and queue as the daemon pushes them,
// the open session's screen, and the prompts waiting in the inbox.

import { create } from "zustand";
import { Conn, type Status } from "./net/conn";
import type { Mismatch } from "./lib/protocol";
import { termColors } from "./lib/theme";
import { glide, moved } from "./lib/glide";
import type {
  ChatSettings,
  ContextProfile,
  CloseAct,
  Decision,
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
  SessionFile,
  DocComment,
  DocVersion,
  Item,
  ItemChange,
  ItemFacts,
  Modes,
  NewItem,
  LaunchOffer,
  PlanQuota,
  Quota,
  LowDisk,
  RunReport,
  Job,
  JobAction,
  JobRunRecord,
  JobView,
  QueueItem,
  ReviewAction,
  Row,
  ScrollAnchor,
  ServerMsg,
  SessionId,
  SessionInfo,
  Size,
  StepAction,
} from "./proto";
import { applyChat, type Chat } from "./lib/chat";
import { HOME, hostName, reach, SEEN_KEY, sessionKey, tokenKey } from "./lib/fleet";
import { mergeSearch, skipReason, type HostAnswer, type MergedSearch } from "./lib/search";
import { choiceKeys, findChoices, promptContext, type Choice } from "./lib/choices";
import { getJson, upload, type Places } from "./lib/api";
import { itemNo, shippedSummary, wouldShip, type BriefAgent } from "./lib/backlog";
import { shrinkImage } from "./lib/shrink";
import { HASH } from "./lib/routes";
import { newProposals, proposalPopups, proposalToast } from "./lib/proposals";
import { editPatch, landed, overlay, statusDone, type Change, type Lists } from "./lib/optimistic";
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

/** One of the user's other machines (ADR-0026 §3), as its own connection has it. */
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
  queue: QueueItem[];
}

export interface Prompt {
  seq: number;
  choices: Choice[];
  /** What it asks about, read off the screen (the command, the file). */
  context: string | null;
}

interface State {
  token: string | null;
  status: Status;
  /** Set while `outdated`: the daemon's protocol and this app's. */
  mismatch: Mismatch | null;
  sessions: SessionInfo[];
  queue: QueueItem[];
  /** What the running sessions' work leaves on you, most urgent first (#359). */
  moves: Move[];
  /** Decisions agents proposed, waiting on the human (ADR-0007). */
  proposals: Decision[];
  /** Counts the daemon's proposal pushes: one lands after an accept takes effect. */
  proposalPushes: number;
  /** Docs an agent wrote since the Docs list was last opened (ADR-0021 §5): a count, never cards. */
  unreadDocs: number;
  /** The backlog (DESIGN §8.12), as the daemon pushes it. */
  items: Item[];
  /** Ready items the supervisor offers to start (ADR-0019 §2), pushed with the items. */
  launches: LaunchOffer[];
  /** The plan's quota (protocol 30), pushed with the queue. */
  quota: Quota | null;
  /** Other agents' plans (backlog #468), pushed with the quota. */
  plans: PlanQuota[];
  /** The disks running low on space (#300), pushed with the queue, and when this
   * app first saw one low (ms). */
  disk: { low: LowDisk[]; since: number };
  /** Unattended runs' reports (#450), newest first, pushed with the queue. Apart
   * from Needs you: they never count on the badge. */
  reports: RunReport[];
  /** Scheduled jobs (#477), pushed with the queue and on every change; null
   * until the first push, so a page can tell none from not yet. */
  jobs: JobView[] | null;
  /** The daemon's `boot`: an item's session ids only mean something on the same one. */
  boot: number;
  /** The home daemon's release and the protocol this app speaks, from `hello`. */
  version: string | null;
  appProtocol: number | null;
  /** `hosts` in the home daemon's settings.toml; `null` until it says. */
  hostList: string[] | null;
  /** The other hosts by machine name (ADR-0026 §3). */
  hosts: Record<string, FarHost>;
  /** Hosts whose notices the home server pushes to this phone (ADR-0026 §5,
   * #456); `null` until it says, or from a server before it. */
  watching: string[] | null;
  /** The session on screen (on `openHost`), its screen, and its exit once it has one. */
  openId: SessionId | null;
  openHost: string;
  screen: Screen | null;
  exited: { code: number | null } | null;
  /** The open session's agent conversation, from its transcript; `null` until it loads. */
  chat: Chat | null;
  /** The conversations Watch shows, by session, while it shows (#378). */
  watchChats: Record<SessionId, Chat>;
  /** An ended chat being read (#498), by its key; its conversation once loaded. */
  pastChat: { key: string; chat: Chat | null } | null;
  /** Choices on the screens of queued sessions, by `sessionKey`, for the inbox. */
  prompts: Record<string, Prompt>;
  /** Answers sent and not yet confirmed, or confirmed while the screen catches
   * up, by `sessionKey`. */
  answering: Record<string, Answering>;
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
  reports: [],
  jobs: null,
  boot: 0,
  version: null,
  appProtocol: null,
  hostList: null,
  hosts: {},
  watching: null,
  openId: null,
  openHost: HOME,
  screen: null,
  exited: null,
  chat: null,
  watchChats: {},
  pastChat: null,
  prompts: {},
  answering: {},
  toast: null,
  focusItem: null,
  now: Date.now(),
  push: "unknown",
  pushBusy: false,
  canInstall: false,
}));

const set = useApp.setState;
const get = useApp.getState;
type Action = { label: string; run: () => void };
let conn: Conn | null = null;
/** One connection per other host, through the home server (ADR-0026 §3). */
const farConns = new Map<string, Conn>();

/** The connection to `host`: home's, or a far one's. */
function connOf(host: string): Conn | null {
  return host === HOME ? conn : (farConns.get(host) ?? null);
}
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

/** The backlog, its card `id` open and in view. */
export function openBacklogAt(id: number): void {
  // The toast goes too: the page change remounts it, which would show it again.
  set({ focusItem: id, toast: null });
  location.hash = "#/backlog";
}

// Optimistic actions (backlog #185). The daemon's lists are kept as it pushed
// them; what the store shows is them with the user's pending changes on top.
// The store's own empty lists, so the first push compares against what's drawn.
let raw: Lists = { proposals: get().proposals, items: get().items, queue: get().queue };
/** Changes by key; `sent` once the daemon took it, null while held or in flight. */
const shownOver = new Map<number, { change: Change; sent: number | null }>();
let pendingKey = 0;

/** Redraws the lists, first forgetting sent changes the daemon shows (or that
 * have had long enough to show). */
function show(): void {
  const now = Date.now();
  for (const [key, p] of shownOver) {
    if (p.sent !== null && (landed(raw, p.change) || now - p.sent >= LAND_MS)) shownOver.delete(key);
  }
  const shown = overlay(raw, [...shownOver.values()].map((p) => p.change));
  set({ proposals: shown.proposals, items: shown.items, queue: shown.queue });
}

type Send = () => Promise<string | null | void>;

/** Sends a change shown already; taken back with a toast if the daemon refuses
 * it, carrying `retry` when there's a way to try again. */
async function commit(keys: number[], send: Send, retry?: Action): Promise<void> {
  try {
    if (!conn) throw new Error("not connected");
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
function hold(text: string, change: Change | Change[], send: Send, retry?: Action): void {
  // Another Undo takes this one's place, so what it would have undone goes now.
  flushHeld(true);
  const keys = [change].flat().map((c) => {
    const key = ++pendingKey;
    shownOver.set(key, { change: c, sent: null });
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
      void loadHosts();
      reportVisible();
      void conn?.request({ t: "watch_queue" }).catch(() => {});
      void refresh();
      const open = get().openHost === HOME ? get().openId : null;
      if (open !== null) void attach(open);
      // The server forgets what a dropped connection followed.
      if (open !== null) conn?.send({ t: "chat", session: open });
      const past = get().pastChat;
      if (past) conn?.send({ t: "chat", session: null, past: past.key });
      if (watchFollowed.length > 0) conn?.send({ t: "follow_board", sessions: watchFollowed });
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
      break;
    case "quota":
      set({ quota: msg.quota, plans: msg.plans ?? [] });
      break;
    case "reports":
      set({ reports: msg.items });
      break;
    case "jobs":
      set({ jobs: msg.jobs });
      break;
    case "disk": {
      const was = get().disk;
      const since = msg.low.length === 0 ? 0 : was.low.length > 0 ? was.since : Date.now();
      set({ disk: { low: msg.low, since } });
      break;
    }
    case "chat":
      // An ended chat's transcript (#498) is no session's.
      if (msg.past != null) {
        const p = get().pastChat;
        if (p?.key === msg.past) set({ pastChat: { key: p.key, chat: applyChat(null, msg) } });
        break;
      }
      onSessionPush(HOME, msg);
      break;
    case "screen":
    case "exited":
      onSessionPush(HOME, msg);
      break;
    case "board_chat":
      if (watchFollowed.includes(msg.session)) {
        const chats = get().watchChats;
        set({ watchChats: { ...chats, [msg.session]: applyChat(chats[msg.session] ?? null, msg) } });
      }
      break;
    case "clipboard":
      void navigator.clipboard?.writeText(msg.text).then(
        () => toast(`copied ${msg.text.length} chars`),
        () => {},
      );
      break;
  }
}

/** A push about one session: only the open one's, on its own host, is drawn. */
function onSessionPush(host: string, msg: Extract<ServerMsg, { t: "screen" | "chat" | "exited" }>): void {
  const s = get();
  if (s.openHost !== host || msg.session !== s.openId) return;
  if (msg.t === "screen") showScreen(apply(latest(), msg.update));
  else if (msg.t === "chat") set({ chat: applyChat(s.chat, msg) });
  else set({ exited: { code: msg.code } });
}

// ---- Other hosts (ADR-0026 §3) ----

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
  set({ hosts: { ...get().hosts, [name]: { ...was, ...change } } });
}

/** Asks the home daemon for `hosts`, then holds one connection per paired one. */
export async function loadHosts(): Promise<void> {
  try {
    const reply = await conn?.request({ t: "hosts" });
    if (reply?.t === "hosts") syncHosts(reply.hosts);
  } catch {
    /* an older daemon, or none yet: no other hosts */
  }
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
      : { entry, paired: !!token, status: null, mismatch: null, version: was?.version ?? null, seen: seen[name] ?? null, sessions: [], queue: [] };
  }
  for (const [name, c] of farConns) {
    if (hosts[name]?.paired) continue;
    c.stop();
    farConns.delete(name);
  }
  set({ hostList: list, hosts });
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
 * Has host `name` push to this phone through the home server (ADR-0026 §5): this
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
        ...(live ? {} : { sessions: [], queue: [] }),
      });
      if (!live) dropPrompts(name);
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
    onReady: () => {
      void c.request({ t: "watch_queue" }).catch(() => {});
      void refreshHost(name);
      const s = get();
      if (s.openHost === name && s.openId !== null) {
        void attach(s.openId);
        c.send({ t: "chat", session: s.openId });
      }
    },
  });
  farConns.set(name, c);
  c.start();
}

function onFarPush(name: string, msg: ServerMsg): void {
  switch (msg.t) {
    case "queue":
      patchHost(name, { queue: msg.items });
      void refreshPrompts(msg.items, name);
      void refreshHost(name);
      break;
    case "screen":
    case "chat":
    case "exited":
      onSessionPush(name, msg);
      break;
  }
}

/** A far host's session list; it has no push of its own, as home's hasn't. */
async function refreshHost(name: string): Promise<void> {
  try {
    const reply = await farConns.get(name)?.request({ t: "list" });
    if (reply?.t === "sessions") patchHost(name, { sessions: reply.sessions });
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
  syncHosts(reply.hosts);
}

/**
 * Adds `entry` (a machine name, maybe `:port`) and pairs with it by the code it
 * showed (ADR-0026 §2). The name goes into `hosts` first: the home server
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
    if (reply?.t === "sessions") {
      const next = reply.sessions;
      glide(
        () => set({ sessions: next }),
        moved(get().sessions.map((x) => x.id), next.map((x) => x.id)),
      );
    }
  } catch {
    /* the connection reports itself */
  }
}

/** Reads the choices off each waiting session's screen, when its turn changed. */
async function refreshPrompts(items: QueueItem[], host: string = HOME): Promise<void> {
  const prompts: Record<string, Prompt> = {};
  for (const item of items) {
    if (item.status.state !== "needs_input") continue;
    const key = sessionKey(item.session, host);
    const known = get().prompts[key];
    if (known && known.seq === item.status.seq && known.choices.length) {
      prompts[key] = known;
      continue;
    }
    try {
      const reply = await connOf(host)?.request({ t: "dump", session: item.session });
      if (reply?.t !== "text") continue;
      const lines = reply.text.split("\n");
      prompts[key] = {
        seq: item.status.seq,
        choices: findChoices(lines),
        context: promptContext(lines),
      };
    } catch {
      /* shown without buttons */
    }
  }
  // Each host's push replaces only its own prompts.
  const mine = (k: string) => (host === HOME ? !k.includes("@") : k.endsWith(`@${host}`));
  const others = Object.entries(get().prompts).filter(([k]) => !mine(k));
  set({ prompts: { ...Object.fromEntries(others), ...prompts } });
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
  set({ openId: id, openHost: host, screen: null, exited: null, chat: null });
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
  set({ openId: null, openHost: HOME, screen: null, exited: null, chat: null });
  c?.send({ t: "chat", session: null });
  await c?.request({ t: "detach" }).catch(() => {});
}

/** Reads ended chat `key` (#498): its transcript, without starting its agent.
 * The daemon clears its unread mark. */
export function openPast(key: string): void {
  if (get().pastChat?.key === key) return;
  void close();
  set({ pastChat: { key, chat: null } });
  conn?.send({ t: "chat", session: null, past: key });
}

export function closePast(): void {
  if (!get().pastChat) return;
  set({ pastChat: null });
  if (get().openId === null) conn?.send({ t: "chat", session: null });
}

/** Bytes for `session` on `host`; the open session's host unless said. */
function input(session: SessionId, data: number[], host: string = get().openHost): boolean {
  const ok = connOf(host)?.send({ t: "input", session, data }) ?? false;
  if (!ok) toast("not connected; nothing was sent");
  return ok;
}

/** Keys typed into the open session's terminal, already as the bytes to send. */
export function sendBytes(data: number[]): boolean {
  const id = get().openId;
  return id !== null && data.length > 0 && input(id, data);
}

/** Bytes for one session, whichever is open: what's owed to the one you just left. */
export function sendBytesTo(session: SessionId, data: number[], host: string = HOME): void {
  connOf(host)?.send({ t: "input", session, data });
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
  const id = get().openId;
  const c = connOf(get().openHost);
  if (id === null || !c) return null;
  try {
    const reply = await c.request({ t: "scrollback", session: id, anchor });
    return reply.t === "scrollback" && get().openId === id ? reply : null;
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
 * Sends a file to the session's machine, for a message to hand to the agent; a
 * photo first made small, and a JPEG if the agents can't attach its format.
 */
export async function sendFile(file: File): Promise<string> {
  const token = get().token;
  if (!token) throw new Error("pair this device first");
  // The upload lands on the home machine: a path there means nothing to an
  // agent on another host.
  if (get().openHost !== HOME) throw new Error(`files go to this machine, not ${get().openHost}, yet`);
  return upload(token, await shrinkImage(file));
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

/** Sends an answer `startAnswer` marked, then confirms or takes it back. */
async function sendAnswer(
  session: SessionId,
  choices: Choice[],
  choice: Choice,
  host: string,
  quiet = false,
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

/** Takes a finished session off the queue at once; the daemon hears right away. */
export async function markSeen(item: QueueItem, host: string = HOME): Promise<void> {
  if (host !== HOME) return markSeenFar(item, host);
  const key = ++pendingKey;
  shownOver.set(key, { change: { t: "seen", session: item.session, seq: item.status.seq }, sent: null });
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

/** The sessions whose conversations Watch follows (#378). The wire calls it the board. */
let watchFollowed: SessionId[] = [];

/** Follows these sessions' conversations for Watch; none stops them. */
export function followWatch(ids: SessionId[]): void {
  if (ids.join() === watchFollowed.join()) return;
  watchFollowed = ids;
  const chats = get().watchChats;
  set({ watchChats: Object.fromEntries(ids.filter((id) => chats[id]).map((id) => [id, chats[id]])) });
  conn?.send({ t: "follow_board", sessions: ids });
}

/** Watches a session, or stops; Watch holds four. */
export async function setWatch(id: SessionId, on: boolean): Promise<void> {
  const name = get().sessions.find((s) => s.id === id)?.name ?? "it";
  try {
    await conn?.request({ t: "board", session: id, on });
    toast(on ? `Watching ${name}` : `Stopped watching ${name}`, on ? { label: "Show", run: () => (location.hash = HASH.watch) } : undefined);
  } catch (e) {
    toast((e as Error).message);
  }
  await refresh();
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

async function sendReview(d: Decision, action: ReviewAction): Promise<void> {
  if (!conn) throw new Error("not connected");
  await conn.request({
    t: "review",
    project: d.project,
    id: d.id,
    action,
    seen: d.updated,
  });
}

/** Accepts or rejects a proposal at once, with Undo; the daemon hears when that's
 * gone, then `sent` runs. */
export function decide(d: Decision, a: "accept" | "reject", sent?: () => void): void {
  hold(`${REVIEWED[a]} #${d.id}`, { t: "decided", project: d.project, id: d.id }, async () => {
    await sendReview(d, { a });
    sent?.();
  });
}

/** Rewords, retires or otherwise reviews a decision; the daemon pushes the new list. */
export async function review(
  d: Decision,
  action: ReviewAction,
): Promise<boolean> {
  try {
    await sendReview(d, action);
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
export async function servedTo(d: Decision): Promise<ServedTo[]> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "served_to", project: d.project, id: d.id });
  if (reply.t !== "served_to") throw new Error("unexpected reply");
  return reply.sessions;
}

export async function allDecisions(): Promise<Decision[] | null> {
  try {
    if (!conn) throw new Error("not connected");
    const reply = await conn.request({ t: "decisions", cwd: null });
    return reply.t === "decisions" ? reply.decisions : null;
  } catch {
    return null;
  }
}

/** The retro's lessons in every project, newest first (#425); null when they
 * can't be asked. */
export async function allLessons(): Promise<Lesson[] | null> {
  try {
    if (!conn) throw new Error("not connected");
    const reply = await conn.request({ t: "lessons", cwd: null });
    return reply.t === "lessons" ? reply.lessons : null;
  } catch {
    return null;
  }
}

/** Forgets lesson `l`: gone from its moment, and its tombstone keeps the retro
 * from writing it again (ADR-0025 §4). */
export async function forgetLesson(l: Lesson): Promise<boolean> {
  try {
    if (!conn) throw new Error("not connected");
    await conn.request({ t: "forget_label", cwd: l.project, moment: `${l.label.conversation}:${l.label.call}` });
    toast("Forgot the lesson ✓");
    return true;
  } catch (e) {
    toast(`Couldn't: ${(e as Error).message}`);
    return false;
  }
}

/** Every doc, newest first, and how many an agent wrote since the list was last
 * opened (ADR-0021 §5); null when it can't be asked. */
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
 * mentioned) pass the daemon's checks (ADR-0021 item 9). Throws with its reason. */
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
): Promise<WebServerState> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "web_server_config", ...change });
  if (reply.t !== "web_server_state") throw new Error("unexpected reply");
  return reply.state;
}

/** Whether the daemon follows main (backlog #377), after setting it when `on`
 * is given. Throws with the daemon's reason (an agent asking, a versioned release). */
export async function followMain(on?: boolean): Promise<FollowMainState> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request(on === undefined ? { t: "follow_main" } : { t: "follow_main", on });
  if (reply.t !== "follow_main") throw new Error("unexpected reply");
  return reply.state;
}

/** The pull requests the supervisor watches, as its poll last read them, and
 * when it reads them next (backlog #181). Throws with the daemon's reason. */
export async function supervisorWatch(): Promise<{ prs: WatchedPr[]; polled_at?: number; next_at?: number; on: boolean }> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "supervisor_watch" });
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

/** Opens the supervisor session, starting it if none runs (ADR-0019 §10), in
 * the daemon's default directory. Throws with the daemon's reason. */
export async function supervisorSession(): Promise<SessionId> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "supervisor_session", cwd: "", size: SPAWN_SIZE, env: [] });
  if (reply.t !== "session") throw new Error("unexpected reply");
  void refresh();
  reportColors(reply.info.id);
  return reply.info.id;
}

/** Agent sessions that have ended, newest first (backlog #150). Throws with the
 * daemon's reason. */
export async function pastSessions(): Promise<PastSession[]> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "history" });
  if (reply.t !== "history") throw new Error("unexpected reply");
  return reply.sessions;
}

/** Starts the past session `key` again and returns the session it runs in.
 * Throws with the daemon's reason. */
/** Starts past session `key` again; for an ended chat, `text` is the reply it
 * comes back on (#498). */
export async function resume(key: string, text = ""): Promise<SessionId> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "resume", key, size: SPAWN_SIZE, env: [], text });
  if (reply.t !== "session") throw new Error("unexpected reply");
  void refresh();
  reportColors(reply.info.id);
  return reply.info.id;
}

/** The repositories every picker offers (backlog #240). */
export async function repoList(): Promise<RepoList> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "repos" });
  if (reply.t !== "repos") throw new Error("unexpected reply");
  return reply.list;
}

/** Changes which repositories pickers offer; the list as it is after. Throws
 * with the daemon's reason (not a git repository, no such folder). */
export async function repoEdit(edit: RepoEdit): Promise<RepoList> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "repo_edit", edit });
  if (reply.t !== "repos") throw new Error("unexpected reply");
  return reply.list;
}

/** The wiki of `cwd`'s repository (backlog #210). Throws with the daemon's reason. */
export async function wikiListing(cwd: string): Promise<WikiListing> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "wiki", cwd });
  if (reply.t !== "wiki") throw new Error("unexpected reply");
  return reply.listing;
}

/** One wiki page in full. Throws with the daemon's reason. */
export async function wikiPage(cwd: string, page: string): Promise<WikiPage> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "wiki_page", cwd, page });
  if (reply.t !== "wiki_page") throw new Error("unexpected reply");
  return reply.page;
}

/** Starts the agent that maps `cwd`'s repository into its wiki (with `stale`,
 * rewrites only the stale pages) and returns its session: the running one, if
 * one is already at it. Throws with the daemon's reason. */
export async function wikiExplore(cwd: string, stale: boolean): Promise<SessionId> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "wiki_explore", cwd, stale, agent: "claude", size: SPAWN_SIZE, env: [] });
  if (reply.t !== "session") throw new Error("unexpected reply");
  void refresh();
  reportColors(reply.info.id);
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

/** A doc's comments (ADR-0021 §6); none on one without a valk-id. Throws with the daemon's reason. */
export async function docComments(key: string): Promise<DocComment[]> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "doc_comments", key });
  if (reply.t !== "doc_comments") throw new Error("unexpected reply");
  return reply.comments;
}

/** What the Inbox's Approve posts on a plan (#359): a comment the daemon counts
 * as approving it, which its agent hears at its next prompt. */
export const APPROVE_COMMENT = "lgtm";

/** Approves plan doc `id` from the Inbox with an approving comment, and says who hears it. */
export async function approvePlan(id: number): Promise<void> {
  try {
    const { to } = await commentDoc(String(id), null, APPROVE_COMMENT);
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
): Promise<{ comments: DocComment[]; to?: string }> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "comment_doc", key, text, ...(quote ? { quote } : {}) });
  if (reply.t !== "doc_comments") throw new Error("unexpected reply");
  return { comments: reply.comments, to: reply.to ?? undefined };
}

/** Closes a comment; returns the doc's comments. */
export async function resolveComment(key: string, comment: number): Promise<DocComment[]> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "resolve_comment", key, comment });
  if (reply.t !== "doc_comments") throw new Error("unexpected reply");
  return reply.comments;
}

/** A save or restore: the doc as written, or with `conflict`, as it is on disk now. */
export type Saved = { doc: Doc; conflict: boolean };

/** The user's save from the editor (ADR-0021 §7), over the version whose hash
 * `base` is. Throws with the daemon's reason. */
export async function saveDoc(key: string, base: string, body: string): Promise<Saved> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "save_doc", key, base, body });
  if (reply.t !== "doc_saved") throw new Error("unexpected reply");
  return { doc: reply.doc, conflict: !!reply.conflict };
}

/** A doc's past versions, newest first, and one's whole text when asked. */
export async function docHistory(key: string, version?: string): Promise<{ versions: DocVersion[]; text?: string }> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "doc_history", key, ...(version ? { version } : {}) });
  if (reply.t !== "doc_history") throw new Error("unexpected reply");
  return { versions: reply.versions, text: reply.text ?? undefined };
}

/** Puts a past version back over the version whose hash `base` is. */
export async function restoreDoc(key: string, base: string, version: string): Promise<Saved> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "restore_doc", key, base, version });
  if (reply.t !== "doc_saved") throw new Error("unexpected reply");
  return { doc: reply.doc, conflict: !!reply.conflict };
}

/** Deletes a doc if `base` is still on disk: the token that puts it back, or
 * the doc as it is now if someone saved since. */
export async function deleteDoc(key: string, base: string): Promise<{ token: string } | { conflict: Doc }> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "delete_doc", key, base });
  if (reply.t === "doc_deleted") return { token: reply.token };
  if (reply.t === "doc_saved") return { conflict: reply.doc };
  throw new Error("unexpected reply");
}

/** Deleted docs that can still be put back, newest first; none when it can't be asked. */
export async function deletedDocs(): Promise<DeletedDoc[]> {
  try {
    if (!conn) return [];
    const reply = await conn.request({ t: "deleted_docs" });
    return reply.t === "deleted_docs" ? reply.docs : [];
  } catch {
    return [];
  }
}

/** Puts a deleted doc back where it was. */
export async function undeleteDoc(token: string): Promise<Doc> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "undelete_doc", token });
  if (reply.t !== "doc") throw new Error("unexpected reply");
  return reply.doc;
}

/** The Docs list listed `at` is open: clear the Inbox's unread count. What came
 * in after `at` stays unread, since the list didn't show it. */
export function docsSeen(at: number): void {
  set({ unreadDocs: 0 });
  void conn?.request({ t: "docs_seen", at }).catch(() => undefined);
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

let home: Promise<string> | null = null;

/** This machine's home folder, where a session with no repository starts. */
function homeDir(): Promise<string> {
  const token = useApp.getState().token;
  if (!token) return Promise.reject(new Error("not signed in"));
  home ??= getJson<Places>(token, "/api/places").then(
    (p) => p.home,
    (e: Error) => {
      home = null;
      throw e;
    },
  );
  return home;
}

/**
 * Starts a typed task: in a worktree of its own of `repo`, or in the home
 * folder when it names none (backlog #292). Returns the session's id.
 */
export async function startTask(command: string[], repo: string | null, name: string): Promise<SessionId> {
  return repo ? spawn(command, repo, name, "") : spawn(command, await homeDir(), name, null);
}

/** Where chats run and on what (#452). */
export async function chatSettings(): Promise<ChatSettings> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "chat_settings" });
  if (reply.t !== "chat_settings") throw new Error("unexpected reply");
  return reply.settings;
}

/** Changes the chat settings; the daemon's refusal is thrown. */
export async function setChatSettings(set: ChatSettings): Promise<ChatSettings> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "chat_settings", set });
  if (reply.t !== "chat_settings") throw new Error("unexpected reply");
  return reply.settings;
}

/** Starts a chat (#452) in the home folder, opening on `text`; `model` for this
 * chat only. Its session. */
export async function startChat(text: string, model: string | null): Promise<SessionId> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "start_chat", text, model, size: SPAWN_SIZE, env: [] });
  if (reply.t !== "session") throw new Error("unexpected reply");
  void refresh();
  reportColors(reply.info.id);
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
export async function addItem(item: NewItem): Promise<number> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "add_item", item });
  if (reply.t !== "item") throw new Error("unexpected reply");
  return reply.item.id;
}

/**
 * Writes a live agent session down as a backlog item whose card follows it
 * (`valk todo adopt`, the TUI's A; backlog #463), titled by its name or last
 * prompt. The user only: the daemon refuses an agent.
 */
export async function adoptSession(session: SessionId): Promise<void> {
  // Home's backlog only: another host's sessions aren't adopted from here.
  if (!conn) return;
  try {
    const reply = await conn.request({ t: "adopt_session", session, title: null, kind: "feature" });
    if (reply.t === "item") toast(`Adopted as #${reply.item.number} ${reply.item.title}`);
  } catch (e) {
    toast((e as Error).message);
  }
}

/** Changes a backlog item, saying what else happened (a worktree taken away). */
export async function changeItem(
  id: number,
  change: ItemChange,
): Promise<boolean> {
  if (!conn) return false;
  try {
    const reply = await conn.request({ t: "change_item", id, change });
    if (reply.t === "item" && reply.note) toast(reply.note);
    return true;
  } catch (e) {
    toast((e as Error).message);
    return false;
  }
}

async function sendChange(id: number, change: ItemChange): Promise<string | null> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({ t: "change_item", id, change });
  return reply.t === "item" ? (reply.note ?? null) : null;
}

/** Sets several backlog items' status at once, under one Undo (the filed tray's
 * Keep and Drop, #252): `Kept 6` or `Dropped 6`. */
export function setStatuses(ids: number[], status: "open" | "dropped"): void {
  if (ids.length === 1) return setStatus(ids[0], status);
  const items = get().items;
  const changes: Change[] = ids.map((id) => {
    const item = items.find((i) => i.id === id);
    return { t: "item", id, patch: { status: status === "open" && item?.unaccepted ? "proposed" : status } };
  });
  hold(`${status === "open" ? "Kept" : "Dropped"} ${ids.length}`, changes, async () => {
    const notes = [];
    for (const id of ids) notes.push(await sendChange(id, { do: "status", status }));
    return notes.filter(Boolean).join(" · ") || null;
  });
}

/** Sets a backlog item's status at once, with Undo; the daemon hears when that's gone. */
export function setStatus(id: number, status: Item["status"]): void {
  // As shown: a change still held counts, such as a ship before this reopen.
  const item = get().items.find((i) => i.id === id);
  // Reopening one shipped or dropped before it was accepted proposes it again.
  const shown = status === "open" && item?.unaccepted ? "proposed" : status;
  hold(statusDone(item?.status, status, item?.number ?? id), { t: "item", id, patch: { status: shown } }, () =>
    sendChange(id, { do: "status", status }),
  );
}

/** Edits a backlog item at once, with Undo; the daemon hears when that's gone.
 * Refused, the toast offers the editor again with the edit in it. */
export function editItem(id: number, change: Extract<ItemChange, { do: "edit" }>): void {
  const retry = {
    label: "Edit again",
    run: () => {
      failedEdits.set(id, change);
      location.hash = `#/backlog/${id}`;
    },
  };
  hold(`Saved #${itemNo(get().items, id)}`, { t: "item", id, patch: editPatch(change) }, () => sendChange(id, change), retry);
}

/** Edits the daemon refused, by item, for the editor to open with again. */
const failedEdits = new Map<number, Extract<ItemChange, { do: "edit" }>>();

/** The refused edit of item `id` to start the editor from, once; null without one. */
export function takeFailedEdit(id: number): Extract<ItemChange, { do: "edit" }> | null {
  const change = failedEdits.get(id) ?? null;
  failedEdits.delete(id);
  return change;
}

/** Deletes a backlog item at once, with Undo; the daemon hears when that's gone. */
export function removeItem(id: number): void {
  hold(`Deleted #${itemNo(get().items, id)}`, { t: "item_gone", id }, async () => {
    if (!conn) throw new Error("not connected");
    const reply = await conn.request({ t: "delete_item", id });
    return reply.t === "item" ? (reply.note ?? null) : null;
  });
}

/** Leaves a handoff note on a backlog item. */
export async function noteItem(id: number, text: string): Promise<boolean> {
  if (!conn) return false;
  try {
    await conn.request({ t: "note_item", id, text });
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
): Promise<number[]> {
  if (!conn) return [];
  try {
    const reply = await conn.request({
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
export async function shipMerged(only: number[]): Promise<void> {
  if (!conn) return;
  try {
    const reply = await conn.request({
      t: "ship_merged",
      dry_run: false,
      only,
    });
    if (reply.t === "shipped") toast(shippedSummary(reply.shipped, reply.kept));
  } catch (e) {
    toast((e as Error).message);
  }
}

/** Marks a report read (#450): it leaves the Inbox for History's Reports. Shown
 * read at once; the daemon's push confirms it. */
export async function readReport(id: number): Promise<void> {
  const reports = get().reports;
  if (!conn || !reports.some((r) => r.id === id && !r.read)) return;
  set({ reports: reports.map((r) => (r.id === id ? { ...r, read: true } : r)) });
  try {
    await conn.request({ t: "mark_report_read", id });
  } catch (e) {
    toast((e as Error).message);
  }
}

/** Asks the daemon about or changes its scheduled jobs (#477). Changes are the
 * user's, which a paired device is; the push brings the new list. Throws the
 * daemon's error, word for word: its checks are `valk jobs add`'s. */
async function jobs(action: JobAction) {
  if (!conn) throw new Error("not connected");
  return conn.request({ t: "jobs", action });
}

/** Adds a job, or replaces the one of its name. The daemon's refusal, or null. */
export async function putJob(job: Job, replace: boolean): Promise<string | null> {
  try {
    await jobs({ do: "put", job, replace });
    return null;
  } catch (e) {
    return (e as Error).message;
  }
}

/** Removes, pauses or resumes, or runs a job; a refusal is a toast. True when it took. */
export async function jobAct(
  action: Extract<JobAction, { do: "remove" | "pause" | "run" }>,
  done?: string,
): Promise<boolean> {
  try {
    await jobs(action);
    if (done) toast(done);
    return true;
  } catch (e) {
    toast((e as Error).message);
    return false;
  }
}

/** A job's runs, newest first. */
export async function jobRuns(name: string): Promise<JobRunRecord[]> {
  const reply = await jobs({ do: "history", name });
  return reply.t === "job_runs" ? reply.runs : [];
}

/** Deletes every worktree's idle cargo build output (#300), toasting what it freed. */
export async function freeDisk(): Promise<void> {
  if (!conn) return;
  try {
    const reply = await conn.request({ t: "free_disk" });
    if (reply.t === "text") toast(reply.text);
  } catch (e) {
    toast((e as Error).message);
  }
}

/** Starts or leaves the ready item the supervisor offers. Started, the new session's id. */
export async function answerLaunch(offer: LaunchOffer, launch: boolean): Promise<SessionId | null> {
  if (!conn) return null;
  try {
    const reply = await conn.request({ t: "answer_launch", project: offer.project, id: offer.id, launch });
    if (reply.t === "session") {
      reportColors(reply.info.id);
      return reply.info.id;
    }
    if (reply.t === "text") toast(reply.text);
    return null;
  } catch (e) {
    toast((e as Error).message);
    return null;
  }
}

/** Takes a step on a flagged session (ADR-0019 §2): the one offered, its alternative, or leave. */
export async function takeStep(
  session: SessionId,
  seq: number,
  action: StepAction,
): Promise<boolean> {
  if (!conn) return false;
  try {
    const reply = await conn.request({ t: "take_step", session, seq, action });
    if (reply.t === "step_taken") toast(reply.said);
    return true;
  } catch (e) {
    toast((e as Error).message);
    return false;
  }
}

/** What a backlog item's checkout holds now; null without one. */
export async function itemFacts(id: number): Promise<ItemFacts | null> {
  if (!conn) return null;
  const reply = await conn.request({ t: "item_facts", id });
  return reply.t === "item_facts" ? reply.facts : null;
}

/** Starts an agent on a backlog item, in a worktree of its own; the session's id.
 * `model` absent keeps the item's last one for that agent, `""` is the agent's own. */
export async function launchItem(
  id: number,
  agent: BriefAgent,
  worktree = true,
  model?: string,
): Promise<SessionId> {
  if (!conn) throw new Error("not connected");
  const reply = await conn.request({
    t: "launch_item",
    id,
    agent,
    worktree,
    size: SPAWN_SIZE,
    env: [],
    ...(model === undefined ? {} : { model }),
  });
  if (reply.t !== "session") throw new Error("unexpected reply");
  void refresh();
  reportColors(reply.info.id);
  return reply.info.id;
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
