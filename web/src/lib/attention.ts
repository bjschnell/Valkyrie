// One attention queue (#251): everything that waits on the user is an item in the
// Inbox's Needs you group, and the badge, tab title and app badge count them all
// but the offers to start, which nothing is blocked on (`needsCount`, #687).
// Sessions are round dots (Ask, Stuck); moves (#359) are what a finished
// session's work leaves on you, a verb and its object; records are squares
// (Disk, Failed, Decide, Filed). A turn that ended with nothing on you isn't
// listed. A job's failed run waits as a record until its report is opened or a
// later run ends (#527).
import { isMockup } from "./mockup";
import { HOME, sessionKey } from "./fleet";
import { agentFiled, base } from "./backlog";
import { comesWith } from "./refine";
import { atHost } from "./routes";
import type { Decision, Door, Item, Finding, JobProposal, LaunchOffer, LowDisk, LowMemory, Move, Pane, QueueItem, RunReport, SessionInfo } from "../proto";
import { heldLine } from "./quota";
import { proposer } from "./jobProposals";
import { headline, outcome, type HostReport } from "./reports";
import { nested } from "./sessionOrder";

export type AttnKind = "disk" | "memory" | "ask" | "stuck" | "done" | "move" | "failed" | "decide" | "job" | "filed" | "ready" | "doctor";

/** The order kinds are drawn in; oldest first within each. The sessions (ask,
 * stuck, done) and moves among them go by `needsOrder` instead (#758). A disk
 * running low goes first: with it full, nothing else gets done (#300). Offers to start and
 * the install's upkeep go last: nothing is blocked on them (#687, #373). */
export const ATTN_ORDER: AttnKind[] = ["disk", "memory", "ask", "stuck", "done", "move", "failed", "decide", "job", "filed", "ready", "doctor"];

/** One of a batched row's list: a decision proposal, or a ready item the
 * supervisor offers to start. */
export type Entry = { key: string; since: number; host: string } & (
  | { what: "decision"; decision: Decision }
  | { what: "launch"; offer: LaunchOffer }
);

export type Attn =
  /** `host`: the session's machine, `HOME` for this one. */
  | { kind: "ask" | "stuck" | "done"; key: string; since: number; item: QueueItem; host: string }
  /** Something only you can do that a session's work leaves (#359). `host` here and below: whose it is, and who hears the answer (#524). */
  | { kind: "move"; key: string; since: number; move: Move; host: string }
  /** Decisions agents proposed on `host`, and the ready items its supervisor
   * offers to start: a row each, opening to its list, oldest first (#687). */
  | { kind: "decide"; key: string; since: number; list: Entry[]; host: string }
  | { kind: "ready"; key: string; since: number; list: Entry[]; host: string }
  /** A job an agent proposed (#522): a row each, since each is approved on its spec. */
  | { kind: "job"; key: string; since: number; proposal: JobProposal; host: string }
  /** Agent-filed backlog items in one repository on one host, as one row. */
  | { kind: "filed"; key: string; since: number; project: string | null; items: Item[]; host: string }
  /** Every disk running low on space on `host`, as one row (#300, #542). */
  | { kind: "disk"; key: string; since: number; low: LowDisk[]; host: string }
  /** Agents on `host` held back for want of memory, as one row (#593). */
  | { kind: "memory"; key: string; since: number; low: LowMemory; host: string }
  /** What's wrong with home's install (#373), as one row. Never another host's. */
  | { kind: "doctor"; key: string; since: number; findings: Finding[]; host: string }
  /** A job's latest failed run (#527), on `host`: its report opens it. */
  | { kind: "failed"; key: string; since: number; report: RunReport; host: string };

/** Which kind a waiting session is: a prompt is an Ask even on a flagged PR, since
 * answering it is what moves it; a flag, a block or a stale or interrupted turn
 * is Stuck; anything else finished and wants reading. */
export function sessionKind(q: QueueItem): "ask" | "stuck" | "done" {
  const s = q.status.state;
  if (s === "needs_input") return "ask";
  if (q.flag || s === "blocked" || s === "stale" || s === "interrupted") return "stuck";
  return "done";
}

/** Backlog items an agent filed that nobody has kept or dropped yet. One an agent
 * filed and took itself is its own work, already under way. */
export const filedByAgent = (item: Item) => item.status === "proposed" && !agentFiled(item);

/** How many unfinished pieces wait behind it (#758). */
export const holds = (a: Attn): number => (a.kind === "move" ? a.move.holds : "item" in a ? a.item.holds : 0) ?? 0;

/** `holding up 2 pieces`, or null when nothing waits behind it. */
export const holdingUp = (n: number | undefined): string | null => (n ? `holding up ${n} piece${n === 1 ? "" : "s"}` : null);

/** When a move began to wait (ms): before its last activity when another session had
 * said it already. */
export const moveSince = (m: Move): number => m.since_ms ?? m.last_ms;

/** Where a session or a move goes among them: what holds other work up, then
 * sessions, then moves (#758). The TUI's `needs_order`. */
const needsOrder = (a: Attn): number => (holds(a) > 0 ? 0 : a.kind === "move" ? 2 : 1);

/** A daemon's disks running low, and since when (ms), as this app first saw it. */
export interface DiskLow {
  low: LowDisk[];
  since: number;
}

/** `was` after the daemon pushed `low`: the time stays while any disk is low. */
export const diskPushed = (was: DiskLow, low: LowDisk[]): DiskLow => ({
  low,
  since: low.length === 0 ? 0 : was.low.length > 0 ? was.since : Date.now(),
});

/** What's wrong with home's install, and since when (ms), as this app first saw it. */
export interface Findings {
  list: Finding[];
  since: number;
}

/** `was` after the daemon pushed `list`: the time stays while there's anything. */
export const findingsPushed = (was: Findings, list: Finding[]): Findings => ({
  list,
  since: list.length === 0 ? 0 : was.list.length > 0 ? was.since : Date.now(),
});

/** What one daemon has waiting on you. */
export interface HostWaiting {
  queue: QueueItem[];
  proposals: Decision[];
  launches: LaunchOffer[];
  items: Item[];
  /** What the running sessions' work leaves on you, (#359). */
  moves?: Move[];
  /** Jobs agents proposed (#522). */
  jobProposals?: JobProposal[];
  /** Its disks running low, and since when (ms), as this app first saw it. */
  disk?: DiskLow;
  /** Its agents held back for want of memory (#593). */
  memory?: LowMemory | null;
}

/** Home's, and what every other connected host has waiting. */
export interface Waiting extends HostWaiting {
  /** Other hosts' (#524), connected ones only. */
  far?: ({ host: string } & HostWaiting)[];
  /** What's wrong with home's install (#373). */
  doctor?: Findings;
  /** Failed job runs waiting (#527), every connected host's (`waitingReports`). */
  failed?: HostReport[];
}

/** What `host` has waiting, unsorted. Ids and paths are only unique on one
 * daemon, so each key ends with its host. */
function waitingOn(host: string, w: HostWaiting): Attn[] {
  const at = atHost(host);
  const out: Attn[] = w.queue.map((item) => ({
    kind: sessionKind(item),
    key: `s${sessionKey(item.session, host)}`,
    since: item.status.since_ms,
    item,
    host,
  }));
  for (const move of w.moves ?? [])
    out.push({ kind: "move", key: `${moveKey(move)}${at}`, since: moveSince(move), move, host });
  const batch = (kind: "decide" | "ready", list: Entry[]) => {
    list.sort((a, b) => a.since - b.since);
    if (list.length > 0) out.push({ kind, key: `${kind}${at}`, since: list[0].since, list, host });
  };
  batch(
    "decide",
    w.proposals.map((decision) => ({ key: `d${decision.project}#${decision.id}${at}`, since: decision.created * 1000, what: "decision", decision, host })),
  );
  batch(
    "ready",
    w.launches.map((offer) => ({ key: `l${offer.project}:${offer.id}${at}`, since: offer.made * 1000, what: "launch", offer, host })),
  );
  for (const proposal of w.jobProposals ?? [])
    out.push({ kind: "job", key: `j${proposal.id}${at}`, since: proposal.made_ms, proposal, host });
  const byRepo = new Map<string, Item[]>();
  for (const item of w.items.filter((i) => filedByAgent(i) && !comesWith(i, w.items))) {
    const repo = item.project ?? "";
    byRepo.set(repo, [...(byRepo.get(repo) ?? []), item]);
  }
  for (const [repo, items] of byRepo)
    out.push({
      kind: "filed",
      key: `f${repo}${at}`,
      since: Math.min(...items.map((i) => i.created)) * 1000,
      project: repo || null,
      items,
      host,
    });
  if (w.disk && w.disk.low.length > 0)
    out.push({ kind: "disk", key: `disk${at}`, since: w.disk.since, low: w.disk.low, host });
  if (w.memory)
    out.push({ kind: "memory", key: `memory${at}`, since: Math.min(...w.memory.held.map((h) => h.since_ms)), low: w.memory, host });
  return out;
}

/** Everything waiting on the user, in the order it's drawn. Times in ms. */
export function attention(w: Waiting): Attn[] {
  const out: Attn[] = [{ host: HOME, ...w }, ...(w.far ?? [])].flatMap((h) => waitingOn(h.host, h));
  for (const { r, host } of w.failed ?? [])
    out.push({ kind: "failed", key: `x${sessionKey(r.id, host)}`, since: r.at_ms, report: r, host });
  if (w.doctor && w.doctor.list.length > 0)
    out.push({ kind: "doctor", key: "doctor", since: w.doctor.since, findings: w.doctor.list, host: HOME });
  // Sessions and moves are one list, where the first of them goes.
  const rank = (a: Attn) => (isQuiet(a) ? ATTN_ORDER.length : isRecordKind(a.kind) ? ATTN_ORDER.indexOf(a.kind) : ATTN_ORDER.indexOf("ask") + needsOrder(a) / 10);
  // Stable: equal times keep the order the daemon sent them in, home's first.
  return out.sort((a, b) => rank(a) - rank(b) || a.since - b.since);
}

/** Neither a session nor a move. */
const isRecordKind = (k: AttnKind) => k !== "ask" && k !== "stuck" && k !== "done" && k !== "move";

/** A move nothing waits on (#747): under everything else, and not counted. */
export const isQuiet = (a: Attn): boolean => a.kind === "move" && !!a.move.quiet;

/** A flagged session whose step waits for the quota's reset, not for you (#306). */
const stepHeld = (a: Attn) => "item" in a && !!a.item.flag?.step?.held;

/** Listed in Needs you, though nothing is blocked on it. */
export const unblocking = (a: Attn) => a.kind === "ready" || a.kind === "doctor" || isQuiet(a);

/** How many wait on you: the heading's, the badge's and the notifications' one
 * number, as the TUI and `notify.rs` count it. A batched row counts what's in it,
 * offers to start, the install's upkeep and a quiet move none (#687, #373, #747). */
export const needsCount = (list: Attn[]): number =>
  list.reduce((n, a) => n + (unblocking(a) || stepHeld(a) ? 0 : a.kind === "decide" ? a.list.length : a.kind === "filed" ? a.items.length : 1), 0);

/** The waiting home sessions' ids, in the queue's order: the chords and
 * following the queue go by these. */
export const waitingSessions = (list: Attn[]) =>
  list.flatMap((a) =>
    (a.kind === "ask" || a.kind === "stuck" || a.kind === "done") && a.host === HOME ? [a.item.session] : [],
  );

/** A record in Needs you: decisions, ready items, a job, filed items or a low disk. */
export type RecordAttn = Exclude<Attn, { kind: "ask" | "stuck" | "done" | "move" }>;

/** A record that's several as one row, which opens to its list. */
export type BatchAttn = Extract<Attn, { kind: "decide" | "ready" }>;

/** A move in Needs you. */
export type MoveAttn = Extract<Attn, { kind: "move" }>;

/** What tells one move from another across pushes: its kind and its text. */
export const moveKey = (m: Move) => `m${m.kind}:${m.text}`;

/** What a move's one tap does (#359), where the Inbox can do it itself: approve
 * a plan with a comment its agent hears, ship or accept an item. Else `null`:
 * the row opens what it's about (the PR to merge, the session to answer). */
export type MoveDo =
  | { label: string; to: "approve"; doc: number }
  /** `number`: the item's `#N` as the move names it, for the toast when the
   * backlog push hasn't brought the item yet (#476). */
  | { label: string; to: "ship" | "accept"; item: number; number: number | null };

/** The `#N` a move's text names, if it names one. */
const named = (text: string): number | null => {
  const m = /#(\d+)/.exec(text);
  return m ? Number(m[1]) : null;
};

export function moveDo(m: Move): MoveDo | null {
  const d: Door = m.door;
  if (m.kind === "approve" && d.to === "doc") return { label: "Approve", to: "approve", doc: d.id };
  if (m.kind === "ship" && d.to === "item") return { label: "Ship", to: "ship", item: d.id, number: named(m.text) };
  if (m.kind === "accept" && d.to === "item") return { label: "Accept", to: "accept", item: d.id, number: named(m.text) };
  return null;
}

/** What tapping a move's row opens, as its button says it. The review run is
 * home's PRs only, so another host's merge opens the PR itself. */
export function moveOpens(m: Move, host: string = HOME): string {
  switch (m.door.to) {
    case "pr":
      return m.kind === "merge" && host === HOME ? "Review run" : "Open PR";
    case "doc":
      return "Read plan";
    case "item":
      return m.quiet ? "Answer" : isMockup(m) ? "See mockup" : m.kind === "approve" ? "Read intent" : "Show item";
    default:
      return "Open";
  }
}

/**
 * A record's row: its kind in a word, its name, where it's from, what it asks.
 * Every record wears the same square, so its words are what tell them apart
 * (#338). A name that says the kind itself is the word too.
 */
export function recordLine(a: RecordAttn): { word: string; name: string; where: string; ask: string } {
  // Another host's row says which, after where it's from there.
  const from = (where = "") => [where, a.host === HOME ? "" : `on ${a.host}`].filter(Boolean).join(" · ");
  const says = (name: string, titles: string[]) => ({ word: name, name, where: from(), ask: titles.join(" · ") });
  if (a.kind === "filed") return says(filedLine(a), a.items.map((i) => i.title));
  if (a.kind === "decide")
    return says(`${a.list.length} decision${a.list.length === 1 ? "" : "s"} to review`, a.list.map((e) => entryLine(e).name));
  if (a.kind === "ready") {
    const held = a.list.flatMap((e) => (e.what === "launch" && e.offer.held ? [heldLine(e.offer.held)] : []));
    const all = held.length === a.list.length;
    const titles = a.list.map((e) => `${entryLine(e).where} ${entryLine(e).name}`);
    return says(`${a.list.length} ${all ? "held" : "ready to start"}`, all ? [...held.slice(0, 1), ...titles] : titles);
  }
  if (a.kind === "disk") return { word: "Disk low", name: "Disk low", where: from(), ask: diskLine(a.low) };
  if (a.kind === "memory") return { word: memoryTitle(a.low), name: memoryTitle(a.low), where: from(), ask: memoryLine(a.low) };
  if (a.kind === "doctor") return says("Install needs a look", a.findings.map((f) => f.title));
  if (a.kind === "failed")
    return {
      word: "Failed",
      name: a.report.job,
      where: from(),
      ask: [outcome(a.report), headline(a.report)].filter(Boolean).join(" · "),
    };
  return {
    word: "Job",
    name: a.proposal.job.name,
    where: from(`from ${proposer(a.proposal)}`),
    ask: a.proposal.was ? "a change to approve" : "a new job to approve",
  };
}

/** A row in a batch's list: its name, where it's from, what it asks. The batch's
 * own row says which host. */
export function entryLine(e: Entry): { name: string; where: string; ask: string } {
  if (e.what === "decision")
    return {
      name: e.decision.title,
      where: `${base(e.decision.project)} · ${e.decision.kind} #${e.decision.id}`,
      ask: e.decision.fresh?.review ? "still true?" : "to accept or reject",
    };
  return {
    name: e.offer.title,
    where: `${base(e.offer.project)}#${e.offer.number}`,
    ask: e.offer.held ? heldLine(e.offer.held) : e.offer.why ? `start it? · ${e.offer.why}` : "start it?",
  };
}

/** A Filed row's line: `3 items to accept · api` (#435). */
export function filedLine(a: { project: string | null; items: Item[] }): string {
  const n = a.items.length;
  return `${n} item${n === 1 ? "" : "s"} to accept · ${a.project ? base(a.project) : "no repository"}`;
}

/** `bytes` for a person: `12.3 GB`, `512 MB`, `1.8 TB`, as the daemon says it. */
export function bytes(n: number): string {
  if (n >= 1e12) return `${(n / 1e12).toFixed(1)} TB`;
  if (n >= 1e9) return `${(n / 1e9).toFixed(1)} GB`;
  return `${(n / 1e6).toFixed(0)} MB`;
}

/** A Disk row's line: `8.2 GB free · ~/repos`, each disk. */
export function diskLine(low: LowDisk[]): string {
  return low.map((d) => `${bytes(d.free)} free · ${d.path}`).join(" · ");
}

/** There's memory free, but it's set aside for agents that just started: what waits
 * goes once they've settled, with nothing to close (#724). */
export const onlySetAside = (low: LowMemory): boolean => low.available >= low.hold;

/** What the row and the card of agents waiting for memory are called. */
export const memoryTitle = (low: LowMemory): string => (onlySetAside(low) ? "Starting shortly" : "Memory low");

/** A Memory row's line: `3.1 GB free · waiting: #12 Fix login`. */
export const memoryLine = (low: LowMemory): string => {
  const held = low.held.map((h) => h.what).join(" · ");
  return onlySetAside(low) ? `after agents that just started: ${held}` : `${bytes(low.available)} free · waiting: ${held}`;
};

/** Why agents wait for memory, as the daemon says it. */
export function memoryWhy(low: LowMemory): string {
  if (onlySetAside(low)) return `${bytes(low.available)} of memory is free, ${bytes(low.reserved)} of it set aside for agents that just started.`;
  const aside = low.reserved ? `, ${bytes(low.reserved)} set aside for agents just started` : "";
  return `${bytes(low.available)} of memory free${aside}; agents wait under ${bytes(low.hold)}.`;
}

/** The Inbox's Sessions rows, each with its tab number (Alt+digit goes to it):
 * every session, the ones waiting on you too, so the count is how many you have
 * going and never drops when one asks (#387). Each is under the one whose agent
 * started it, `depth` deep (#668). */
export const sessionRows = (
  sessions: SessionInfo[],
  layouts: Pane[] = [],
  far: { host: string; sessions: SessionInfo[]; layouts: Pane[] }[] = [],
  keep: (s: SessionInfo) => boolean = () => true,
) => {
  // Numbered before `keep`: Alt+digit counts chats and personal runs too (#529).
  const number = new Map(sessions.map((s, i) => [s, i + 1]));
  const on = (host: string, list: SessionInfo[], splits: Pane[]) =>
    // Another host's rows have no Alt+digit: those go by home's tab order.
    nested(list, splits, keep).flatMap(({ tab, depth }) => tab.map((s) => ({ s, n: (host === HOME && number.get(s)) || 0, host, depth })));
  return [...on(HOME, sessions, layouts), ...far.flatMap((h) => on(h.host, h.sessions, h.layouts))];
};

/** One block of Needs you as the Inbox draws it: waiting sessions as cards,
 * moves as rows, records as rows. */
export type NeedsBlock =
  | { kind: "cards"; list: Extract<Attn, { kind: "ask" | "stuck" | "done" }>[] }
  | { kind: "moves"; list: MoveAttn[] }
  | { kind: "records"; list: RecordAttn[] };

const blockOf = (a: Attn): NeedsBlock["kind"] =>
  a.kind === "move" ? "moves" : a.kind === "ask" || a.kind === "stuck" || a.kind === "done" ? "cards" : "records";

/** Needs you split into the blocks the Inbox draws, top to bottom: runs of the
 * list in its own order, so what's drawn is what j/k move through. A low disk
 * is a record above the session cards (#402). */
export function needsBlocks(list: Attn[]): NeedsBlock[] {
  const out: NeedsBlock[] = [];
  for (const a of list) {
    const kind = blockOf(a);
    const last = out[out.length - 1];
    if (last?.kind === kind) (last.list as Attn[]).push(a);
    else out.push({ kind, list: [a] } as NeedsBlock);
  }
  return out;
}
