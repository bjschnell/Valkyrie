// Where the seven sections live (#249, #477, #452, #575, #581, #750): Home, Flow, Backlog, Chat, Jobs, Memory, History. Docs and
// Wiki are tabs in Memory; Summary, Search and Supervisor are tabs in History.
// The pages they used to be at redirect, so old links and bookmarks still land.

import { HOME } from "./fleet";

export const HASH = {
  inbox: "#/",
  /** Where an Alt+N run through who needs you ends (#760). */
  everyone: "#/everyone",
  /** Chats (#452), a section of their own. One open is `#/chat/<session>`. */
  chat: "#/chat",
  backlog: "#/backlog",
  /** Flow (#538), the work under way by stage. The three `#/work` addresses were one
   * section, Work (#575), until #750 split it up; they stay, for bookmarks. */
  flow: "#/work",
  /** The Backlog's Features tab (#408): each multi-item feature as a tree. */
  features: "#/work/features",
  /** Home's Watch tab (#378, #381): the sessions you watch, side by side. */
  watch: "#/work/watch",
  memory: "#/memory",
  skills: "#/memory/skills",
  policies: "#/memory/policies",
  habits: "#/memory/habits",
  /** The retro's lessons on past-session moments (#425). */
  lessons: "#/memory/lessons",
  /** The accepted decisions with their evidence, to keep or retire (#550). */
  checkUp: "#/memory/check-up",
  docs: "#/memory/docs",
  wiki: "#/memory/wiki",
  /** Scheduled jobs (#477), a section of their own. One is `#/job/<name>`. */
  jobs: "#/jobs",
  newJob: "#/jobs/new",
  history: "#/history",
  search: "#/history/search",
  supervisor: "#/history/supervisor",
  /** Every unattended run's report (#450), read or not. One is `#/report/<id>`. */
  reports: "#/history/reports",
  settings: "#/settings",
  /** Other machines' Valkyries: a tab of Settings. */
  connections: "#/settings/connections",
  /** The review run (#365): the merge-ready PRs one at a time, from the Inbox. */
  run: "#/run",
  /** Start agents (#282): several tasks, a session each. */
  start: "#/start",
} as const;

/** The review run, starting at the pull request at `url` (#762). */
export const runHash = (url: string): string => `${HASH.run}/${encodeURIComponent(url)}`;

export function parseRunHash(hash: string): { pr?: string } | null {
  if (hash === HASH.run) return {};
  if (!hash.startsWith(`${HASH.run}/`)) return null;
  try {
    return { pr: decodeURIComponent(hash.slice(HASH.run.length + 1)) };
  } catch {
    return {};
  }
}

/** Memory's shelves (#253), each a tab. `#/memory` is Decisions, as is `#/memory/decisions`. */
export type MemoryShelf = "decisions" | "check-up" | "skills" | "policies" | "habits" | "lessons";

/** The shelf a Memory address is, or undefined for none: null is `#/memory`. */
export function memoryShelf(hash: string): MemoryShelf | null | undefined {
  if (hash === HASH.memory) return null;
  const m = /^#\/memory\/(decisions|check-up|skills|policies|habits|lessons)$/.exec(hash);
  return m ? (m[1] as MemoryShelf) : undefined;
}

/** A machine name, as an address names a host (`@box`). */
export const HOST_RE = "[a-z0-9-]{1,63}";
/** The `@box` an address on another host ends its thing with (#492); none at home. */
export const atHost = (host: string) => (host === HOME ? "" : `@${host}`);

/** Settings' Connections tab, with `host` filled in to pair (#554). */
export const pairHash = (host: string) => `${HASH.connections}${atHost(host)}`;
const PAIR_HOST = new RegExp(`^${HASH.connections}@(${HOST_RE})$`);
/** The host a `pairHash` names; null for any other address. */
export const parsePairHash = (hash: string): string | null => PAIR_HOST.exec(hash)?.[1] ?? null;

/** A chat open in the Chat section (#452), on `host` (#530). */
export const chatHash = (session: number, host: string = HOME) => `${HASH.chat}/${session}${atHost(host)}`;
/** An ended chat, read without starting it (#498), by its history key. */
export const pastChatHash = (key: string, host: string = HOME) => `${HASH.chat}/p/${key}${atHost(host)}`;

const AT = `(?:@(${HOST_RE}))?`;
const CHAT = new RegExp(`^#/chat/(?:(\\d+)|p/(\\d+-\\d+))${AT}$`);

/** The chat an address opens: a live one by its session, or an ended one by its
 * history key (#498), on its host; null for any other address. */
export function parseChatHash(hash: string): { id: number; host: string } | { key: string; host: string } | null {
  const m = CHAT.exec(hash);
  if (!m) return null;
  const host = m[3] ?? HOME;
  return m[2] === undefined ? { id: Number(m[1]), host } : { key: m[2], host };
}

/** One doc in Memory's Docs tab, by its key (never a path), on `host`. */
export const docHash = (key: string, host: string = HOME) => `${HASH.docs}/${encodeURIComponent(key)}${atHost(host)}`;
/** A backlog item, or `new` for writing one down, on `host`. With `edit`, its form;
 * without, the item to read where it opens beside the board (#723), else the form too. */
export const itemHash = (id: number | "new", host: string = HOME, edit = false) => `${HASH.backlog}/${id}${atHost(host)}${edit ? "/edit" : ""}`;

/** The Features tab (#484) on the feature item `id` is in, on the picked host. */
export const featureHash = (id: number) => `${HASH.features}/${id}`;

/** The item a Features address names, null for the bare tab; undefined for any other. */
export function parseFeatureHash(hash: string): number | null | undefined {
  if (hash === HASH.features) return null;
  const m = /^#\/work\/features\/(\d+)$/.exec(hash);
  return m ? Number(m[1]) : undefined;
}

/** An item as an address by its number names it (#725): see `lib/itemLink.ts`. */
export interface ItemRef {
  folder: string;
  number: number;
  id?: number;
}

/** A thing on one host, as its address names it (#492): a backlog item (`null`
 * for a new one; `edit` for its form), a doc by its key, a job (`null` name for a new one; `edit` for
 * its form). The host is `HOME` when the address has no `@box`. */
export type Thing =
  | { page: "item"; id: number | null; host: string; edit?: true; ref?: ItemRef }
  | { page: "doc"; key: string; host: string }
  | { page: "job"; name: string; host: string }
  /** `proposal`: the dialog approves that proposed job (#522), filled in with it. */
  | { page: "job-form"; name: string | null; host: string; proposal?: number };

const ITEM = new RegExp(`^#/backlog/(new|\\d+)${AT}(/edit)?$`);
const ITEM_NO = new RegExp(`^#/backlog/([^/@]+)/(\\d+)(?:~(\\d+))?${AT}(/edit)?$`);
// A key is digits or `p` and hex, so a hand-typed `%` is just not a doc.
const DOC = new RegExp(`^#/memory/docs/([^/@]+)${AT}$`);
const NEW_JOB = new RegExp(`^#/jobs/new${AT}$`);
// A job an agent proposed, opened to change before approving (#522).
const PROPOSED_JOB = new RegExp(`^#/jobs/proposal/(\\d+)${AT}$`);
const JOB = new RegExp(`^#/job/([^/@]+)${AT}(/edit)?$`);

/** A part of an address as text, or null when it doesn't decode. */
function decoded(part: string): string | null {
  try {
    return decodeURIComponent(part);
  } catch {
    return null;
  }
}

/** The thing `hash` names, or null for any other address, or a job name that
 * doesn't decode. */
export function parseThing(hash: string): Thing | null {
  const b = ITEM.exec(hash);
  if (b) return { page: "item", id: b[1] === "new" ? null : Number(b[1]), host: b[2] ?? HOME, ...(b[3] ? { edit: true as const } : {}) };
  const no = ITEM_NO.exec(hash);
  if (no) {
    const folder = decoded(no[1]);
    if (folder === null) return null;
    // Which item that is takes the host's items: 0, no item's id, until they're here (App).
    const ref = { folder, number: Number(no[2]), ...(no[3] ? { id: Number(no[3]) } : {}) };
    return { page: "item", id: ref.id ?? 0, host: no[4] ?? HOME, ...(no[5] ? { edit: true as const } : {}), ref };
  }
  const d = DOC.exec(hash);
  if (d) return { page: "doc", key: d[1], host: d[2] ?? HOME };
  const n = NEW_JOB.exec(hash);
  if (n) return { page: "job-form", name: null, host: n[1] ?? HOME };
  const p = PROPOSED_JOB.exec(hash);
  if (p) return { page: "job-form", name: null, host: p[2] ?? HOME, proposal: Number(p[1]) };
  const j = JOB.exec(hash);
  if (!j) return null;
  const name = decoded(j[1]);
  if (name === null) return null;
  const host = j[2] ?? HOME;
  return j[3] ? { page: "job-form", name, host } : { page: "job", name, host };
}

const MOVED: Record<string, string> = {
  "#/decisions": HASH.memory,
  // The Review tab is Check-up (#690).
  "#/memory/review": HASH.checkUp,
  // Agent notes went (#419); the retro's lessons took their place (#425).
  "#/memory/notes": HASH.lessons,
  "#/docs": HASH.docs,
  "#/wiki": HASH.wiki,
  "#/summary": HASH.history,
  "#/digest": HASH.history,
  "#/history/summary": HASH.history,
  "#/search": HASH.search,
  "#/supervisor": HASH.supervisor,
  "#/board": HASH.watch,
  // Where Watch, Flow and Features were before #575.
  "#/watch": HASH.watch,
  "#/backlog/flow": HASH.flow,
  "#/backlog/features": HASH.features,
};

/** Where an old page's hash lives now, or null for one that hasn't moved. */
export function moved(hash: string): string | null {
  if (MOVED[hash]) return MOVED[hash];
  // Build orders are gone (backlog #285): a push or bookmark to one opens the backlog.
  if (hash.startsWith("#/backlog/order/")) return HASH.backlog;
  const feature = /^#\/backlog\/features\/(\d+)$/.exec(hash);
  if (feature) return featureHash(Number(feature[1]));
  const doc = /^#\/docs\/([^/]+)$/.exec(hash);
  return doc ? `${HASH.docs}/${doc[1]}` : null;
}

/** The seven sections, by the second key of their `g` chord. */
export const SECTION_KEYS: Record<string, string> = {
  i: HASH.inbox,
  w: HASH.flow,
  b: HASH.backlog,
  c: HASH.chat,
  j: HASH.jobs,
  m: HASH.memory,
  h: HASH.history,
};
