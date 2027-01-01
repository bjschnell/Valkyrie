// Where each backlog item stands (DESIGN §8.12), worked out from its sessions
// rather than dragged between columns, so it can't fall out of step.

import { ITEM_KINDS } from "../proto";
import { bySpot, spot } from "./place";
import { asksAtDesign, type FlowState } from "./flow";
import type { Item, ItemChange, ItemFacts, ItemKind, ItemNote, KeptItem, Priority, SessionInfo, ShippedItem } from "../proto";

export type Lane = "proposed" | "needs" | "running" | "review" | "backlog" | "done";

export type Group = "progress" | "review" | "next" | "done";

/** The board's lanes, left to right as work flows (#266): Up next, In progress,
 * In review, Done. One that needs you is at the top of In progress, so a stuck
 * agent is the first thing in the lane you watch. What an agent filed and nobody
 * has kept yet isn't in a lane: it waits in the tray above them. */
export const GROUPS: { group: Group; title: string; short: string; lanes: Lane[] }[] = [
  { group: "next", title: "Up next", short: "Next", lanes: ["backlog"] },
  { group: "progress", title: "In progress", short: "Doing", lanes: ["needs", "running"] },
  { group: "review", title: "In review", short: "Review", lanes: ["review"] },
  { group: "done", title: "Done", short: "Done", lanes: ["done"] },
];

/** Where j, k, h or l moves the board's cursor, `[lane, row]`, given each lane's
 * card count. j and k go down and up a lane and roll into the next or previous
 * lane with cards at its end; h and l jump lanes, keeping the row where they can.
 * A cursor left past a lane that shrank lands on its last card first. */
export function boardStep(sizes: number[], at: [number, number] | null, key: "j" | "k" | "h" | "l"): [number, number] | null {
  const filled = sizes.flatMap((n, i) => (n > 0 ? [i] : []));
  if (filled.length === 0) return null;
  if (!at) return [filled[0], 0];
  const [l, r] = at;
  if (!sizes[l]) return [filled.find((i) => i > l) ?? filled[filled.length - 1], 0];
  if (r >= sizes[l]) return [l, sizes[l] - 1];
  const next = filled.find((i) => i > l);
  const prev = [...filled].reverse().find((i) => i < l);
  switch (key) {
    case "j":
      return r + 1 < sizes[l] ? [l, r + 1] : next !== undefined ? [next, 0] : [l, r];
    case "k":
      return r > 0 ? [l, r - 1] : prev !== undefined ? [prev, sizes[prev] - 1] : [l, r];
    case "l":
      return next !== undefined ? [next, Math.min(r, sizes[next] - 1)] : [l, r];
    case "h":
      return prev !== undefined ? [prev, Math.min(r, sizes[prev] - 1)] : [l, r];
  }
}

/** The lane a phone opens on, showing one at a time: In progress when anything
 * is, else the first lane with cards, else Up next. */
export function firstLane(groups: Record<Group, unknown[]>): Group {
  if (groups.progress.length) return "progress";
  return GROUPS.find(({ group }) => groups[group].length)?.group ?? "next";
}

/** The newest of an item's sessions still running on this daemon, if any. */
export function liveSession(item: Item, sessions: SessionInfo[], boot: number): SessionInfo | null {
  if (item.boot !== boot) return null;
  for (const id of [...(item.sessions ?? [])].reverse()) {
    const s = sessions.find((s) => s.id === id && s.exited === null);
    if (s) return s;
  }
  return null;
}

/** An open item whose live sessions only took it: the user's launch hands it over, as
 * `valk todo launch` does, so the card offers Launch beside Open. A take never locks
 * the user out. */
export function takenOnly(item: Item, sessions: SessionInfo[], boot: number): boolean {
  if (item.status !== "open" || item.boot !== boot) return false;
  const live = (item.sessions ?? []).filter((id) => sessions.some((s) => s.id === id && s.exited === null));
  return live.length > 0 && live.every((id) => (item.taken ?? []).includes(id));
}

/** Written down and taken by an agent for its own work, not accepted yet: it
 * follows its session like an open item, and shipping it accepts it. */
export const agentFiled = (item: Item) => item.status === "proposed" && !!item.filed_by && !!item.taken?.length;

/** An unfinished piece of a feature the user keeps for themselves (#572). */
export const kept = (i: Item) => !!i.mine && i.parent != null && i.status !== "shipped" && i.status !== "dropped";

/** Whether it's an unfinished feature with a piece still open, whose pull requests a
 * second agent can review (#635). */
export const leads = (root: Item, items: Item[]) => {
  const open = (i: Item) => i.status !== "shipped" && i.status !== "dropped";
  return open(root) && items.some((i) => i.parent === root.id && open(i));
};

/** What the board calls an item nobody has accepted yet, in whatever lane (#435). */
export const TO_ACCEPT = "to accept";

/** Whether a row says `to accept` beside its state: a proposed item in a lane whose
 * word says something else (an agent's own filed work, running or in review). */
export const acceptTag = (item: Item, word: string) => item.status === "proposed" && word !== TO_ACCEPT;

export type CardAction = "accept" | "open" | "launch" | "folder";

/** What an open card offers, in order, the last one primary: Accept for an agent's own
 * filed work (even while its session runs), Launch (or Pick a folder) when nothing
 * holds it or only takes do, and Open for a live session. Launch on a taken item starts
 * a second agent, so Open is the primary there (#785). */
export function cardActions(item: Item, sessions: SessionInfo[], boot: number): CardAction[] {
  const live = liveSession(item, sessions, boot);
  const filed = agentFiled(item);
  const out: CardAction[] = [];
  if (filed) out.push("accept");
  if (!filed && (!live || takenOnly(item, sessions, boot))) out.push(item.project ? "launch" : "folder");
  if (live) out.push("open");
  return out;
}

/** Where an item stands. One with a pull request open waits on review whatever its
 * session does, unless that needs you: a session that took several items would
 * otherwise show them all running. `all` is every item: a session's wrap-up is about
 * the one it joined last. */
export function lane(item: Item, sessions: SessionInfo[], boot: number, all: Item[] = [item]): Lane {
  if (item.status === "proposed" && !agentFiled(item)) return "proposed";
  if (item.status !== "open" && !agentFiled(item)) return "done";
  const live = liveSession(item, sessions, boot);
  if (live) {
    switch (live.status.state) {
      case "needs_input":
      case "blocked":
        return "needs";
      case "working":
      case "stale":
      // Waiting out a rate limit: it carries on by itself.
      case "paused":
        return item.pr ? "review" : "running";
      case "interrupted":
        // An Esc-interrupted turn finished nothing: it isn't up for review.
        return item.pr ? "review" : "running";
      default:
        // Done with its turn or idle: its work is waiting on you, or its plan is.
        return asksAtDesign(item, all, sessions, boot) ? "needs" : "review";
    }
  }
  return item.pr || (item.sessions?.length ?? 0) > 0 ? "review" : "backlog";
}

export const priority = (item: Item): Priority => item.priority ?? "p2";

/** Those of what `item` comes after that aren't shipped or dropped yet; a deleted one
 * is gone, so it waits on nothing. */
export function waitingOn(item: Item, items: Item[]): number[] {
  return (item.blocked_by ?? []).filter((id) =>
    items.some((i) => i.id === id && (i.status === "open" || i.status === "proposed")),
  );
}

/** What to start first for `item` to have its turn (#578), as `valkyrie_proto::start_first`:
 * what it still waits on, followed back through what those wait on (and a feature
 * among them into its unfinished pieces) to the ones that wait on nothing, in the
 * order to work them. Empty when it waits on nothing, or only on a loop. */
export function startFirst(item: Item, items: Item[]): Item[] {
  const seen = new Set([item.id]);
  const stack = waitingOn(item, items);
  const out: Item[] = [];
  while (stack.length) {
    const id = stack.pop()!;
    const at = items.find((i) => i.id === id);
    if (!at || seen.has(id)) continue;
    seen.add(id);
    const before = [...waitingOn(at, items), ...pieces(at, items).flatMap((c) => (closed(c) ? [] : [c.id]))];
    if (!before.length) out.push(at);
    stack.push(...before);
  }
  return out.sort(order(items));
}

/** The unfinished items that wait on `item`, directly or through one another (#578), as
 * `valkyrie_proto::chain_after`: the rest of the chain it starts, the nearest first. */
export function chainAfter(item: Item, items: Item[]): Item[] {
  const seen = new Set([item.id]);
  const out: Item[] = [];
  let from = [item.id];
  while (from.length) {
    const next = items
      .filter((i) => !closed(i) && !seen.has(i.id) && (i.blocked_by ?? []).some((b) => from.includes(b)))
      .sort((a, b) => a.id - b.id);
    for (const i of next) seen.add(i.id);
    from = next.map((i) => i.id);
    out.push(...next);
  }
  return out;
}

/** What `item`'s row calls item `id`: `#3`, or `api#3` for one in another repository. */
export function refFrom(item: Item, id: number, items: Item[]): string {
  const at = items.find((i) => i.id === id);
  if (!at) return `#${id}`;
  return (at.project ?? null) === (item.project ?? null) ? `#${at.number}` : itemRef(at);
}

/** Up next's rows (#578): the ones to start now, and those waiting on another. */
export function splitNext<T extends { item: Item }>(rows: T[], items: Item[]): { ready: T[]; waiting: T[] } {
  const waits = (r: T) => waitingOn(r.item, items).length > 0;
  return { ready: rows.filter((r) => !waits(r)), waiting: rows.filter(waits) };
}

/** The one of `startFirst` to name: one that can start now, else one to accept, else
 * the first already under way. */
export function firstToStart(item: Item, items: Item[], sessions: SessionInfo[], boot: number): { item: Item; lane: Lane } | null {
  const found = startFirst(item, items).map((i) => ({ item: i, lane: lane(i, sessions, boot, items) }));
  return found.find((f) => f.lane === "backlog") ?? found.find((f) => f.lane === "proposed") ?? found[0] ?? null;
}

/** A row's line on its chain (#578): what to start first, or, for the one that starts
 * it, what comes after. Null when it's in no chain. */
export function chainLine(item: Item, at: Lane, items: Item[], sessions: SessionInfo[], boot: number): string | null {
  if (at === "done" || at === "proposed") return null;
  const refs = (ids: number[]) => ids.map((id) => refFrom(item, id, items)).join(", ");
  const waits = waitingOn(item, items);
  if (waits.length) {
    if (at !== "backlog") return `Meant to come after ${refs(waits)}`;
    const first = firstToStart(item, items, sessions, boot);
    if (!first) return null;
    const ref = refFrom(item, first.item.id, items);
    const says: Record<Lane, string> = {
      backlog: `Start ${ref} first`,
      proposed: `Accept ${ref} first`,
      running: `${ref} is running`,
      needs: `${ref} needs you`,
      review: `${ref} is in review`,
      done: `${ref} is done`,
    };
    return `${says[first.lane]}: ${first.item.title}`;
  }
  const after = chainAfter(item, items);
  if (!after.length) return null;
  const more = after.length > 3 ? ` +${after.length - 3}` : "";
  return `First of ${after.length + 1}, before ${refs(after.slice(0, 3).map((i) => i.id))}${more}`;
}

/** The items that are pieces of `item`, the oldest first. */
export const pieces = (item: Item, items: Item[]): Item[] => items.filter((i) => i.parent === item.id);

/** How many of `item`'s pieces are shipped or dropped, of how many it has. */
export function progress(item: Item, items: Item[]): [number, number] {
  const all = pieces(item, items);
  return [all.filter((i) => i.status === "shipped" || i.status === "dropped").length, all.length];
}

/** What shipping `item` from its session leaves behind, for the confirm (#792): a pull
 * request not seen merged (`info`'s checked work may know of a merge before the item
 * does), pieces still open, an agent mid-turn. Mirrors `ship_warnings` in
 * crates/valkyrie-proto/src/backlog.rs. */
export function shipWarnings(item: Item, items: Item[], info?: SessionInfo): string[] {
  const out: string[] = [];
  if (item.pr && !item.pr_merged && info?.work?.stage !== "merged") {
    const n = /\/pull\/(\d+)\/?$/.exec(item.pr)?.[1];
    out.push(`${n ? `PR #${n}` : "the PR"} not seen merged`);
  }
  const [done, all] = progress(item, items);
  if (all > done) out.push(`${all - done} piece${all - done === 1 ? "" : "s"} open`);
  if (info?.status.state === "working") out.push("agent still working");
  return out;
}

/** Whether closing `session` may take a worktree away: an item of its shipped and still
 * has one (#792). Mirrors `shipped_checkout` in crates/valkyrie-proto/src/backlog.rs. */
export const shippedCheckout = (items: Item[], boot: number, session: number): boolean =>
  items.some((i) => i.status === "shipped" && i.checkout != null && i.boot === boot && (i.sessions ?? []).includes(session));

/** What people call item `id`: its number in its repository, or `id` for one that's gone. */
export const itemNo = (items: Item[], id: number): number => items.find((i) => i.id === id)?.number ?? id;

/** The order to work items in, as the daemon's `order`: those waiting on nothing,
 * then by priority, then the oldest, one the user placed where they put it. */
export function order(items: Item[]): (a: Item, b: Item) => number {
  const waits = (i: Item) => (waitingOn(i, items).length ? 1 : 0);
  return (a, b) => waits(a) - waits(b) || bySpot(spot(a), spot(b));
}

/** Items by lane, each in the order to work it (`order`); the done ones newest
 * first, by when they were closed. `all` is every item, for what they wait on. */
export function byLane(items: Item[], sessions: SessionInfo[], boot: number, all: Item[] = items): Record<Lane, Item[]> {
  const out: Record<Lane, Item[]> = { proposed: [], needs: [], running: [], review: [], backlog: [], done: [] };
  for (const item of items) out[lane(item, sessions, boot, all)].push(item);
  const work = order(all);
  for (const [l, list] of Object.entries(out)) {
    list.sort(l === "done" ? (a, b) => b.updated - a.updated || b.id - a.id : work);
  }
  return out;
}

/** Items by group, each with the lane it's in, and the tray's: what agents filed
 * that nobody has kept or dropped. */
export function byGroup(
  items: Item[],
  sessions: SessionInfo[],
  boot: number,
  all: Item[] = items,
): { filed: Item[]; groups: Record<Group, { item: Item; lane: Lane }[]> } {
  const lanes = byLane(items, sessions, boot, all);
  const groups = {} as Record<Group, { item: Item; lane: Lane }[]>;
  for (const { group, lanes: of } of GROUPS) groups[group] = of.flatMap((lane) => lanes[lane].map((item) => ({ item, lane })));
  return { filed: lanes.proposed, groups };
}

/** A group's rows as a tree: each piece right under the item it's a piece of, one
 * step in, when both are in the group; otherwise where its order puts it. */
export function tree<T extends { item: Item }>(rows: T[]): (T & { depth: number })[] {
  const here = new Set(rows.map((r) => r.item.id));
  const out: (T & { depth: number })[] = [];
  const visit = (r: T, depth: number) => {
    out.push({ ...r, depth });
    for (const c of rows) if (c.item.parent === r.item.id && c.item.id !== r.item.id) visit(c, depth + 1);
  };
  for (const r of rows) if (r.item.parent == null || !here.has(r.item.parent)) visit(r, 0);
  return out;
}

/** What an item is called in a list of several repositories: `api#2`, or `#2`. */
export const itemRef = (item: Item) => `${item.project ? base(item.project) : ""}#${item.number}`;

/** What an item is called with `repo` on screen (`null`: all of `count`): its bare number
 * while that names one item, else with its repository (#754). */
export const itemRefIn = (item: Item, repo: RepoFilter, count: number) =>
  (repo === null ? count > 1 : !inRepo(item, repo)) ? itemRef(item) : `#${item.number}`;

/** Where work under way stands, as Flow has it (`stands` in flow.ts), with the
 * supervisor's reason when that's what blocks it (`CI red on PR #41: …`). */
export interface Stands {
  state: FlowState;
  flag?: string;
}

export interface RowState {
  state: "needs_input" | "blocked" | "stopped" | "working" | "review" | "review_ready" | "idle" | "exited";
  word: string;
}

/** A row's state as a dot and a word (#252), the same in Backlog, Flow and Features
 * (#688). `at` is null for an item nobody has started or a finished one. */
export function rowState(
  item: Item,
  lane: Lane,
  items: Item[],
  at: Stands | null = null,
  name: (id: number) => string = (id) => `#${itemNo(items, id)}`,
): RowState {
  switch (at?.state) {
    case "needs":
      return { state: "needs_input", word: "needs you" };
    case "blocked":
      return { state: "blocked", word: at.flag?.split(":")[0] ?? "blocked" };
    case "stopped":
      return { state: "stopped", word: "stopped" };
    case "working":
      return { state: "working", word: "running" };
    case "waiting":
      if (item.pr && !item.pr_closed) return { state: "review", word: `PR #${item.pr.split("/").pop()} open` };
      return { state: "working", word: "waiting" };
    case "review":
      return { state: "review", word: "to review" };
    case "done":
      return { state: "review_ready", word: "merged" };
  }
  if (lane === "done") return { state: "exited", word: item.status };
  if (lane === "proposed") return { state: "idle", word: TO_ACCEPT };
  const waits = waitingOn(item, items);
  return { state: "idle", word: waits.length ? `after ${waits.map(name).join(", ")}` : "ready" };
}

/** Whether the heading over `lane`'s cards says `word` already (#724), as the TUI's
 * `heading_says` has it. */
export const headingSays = (lane: Lane, word: string) => (lane === "backlog" && word === "ready") || (lane === "review" && word === "to review");

/** The last part of a path: a repository's name. */
export const base = (path: string) => path.split(/[\\/]/).filter(Boolean).pop() ?? path;

/** Which items the board shows: every repository's (`null`), one repository's (its
 * path), or those with no folder yet (`""`). */
export type RepoFilter = string | null;

export const inRepo = (item: Item, repo: RepoFilter) => repo === null || (item.project ?? "") === repo;

/** The repositories items are for, to pick from: each with its name, the full path
 * where two share one; then "No folder" if any item has none. Sorted by name. */
export function repoChoices(items: Item[]): { repo: string; label: string }[] {
  const paths = [...new Set(items.flatMap((i) => (i.project ? [i.project] : [])))];
  const named = paths.map((repo) => ({ repo, label: base(repo) }));
  const clash = (label: string) => named.filter((n) => n.label === label).length > 1;
  const out = named.map((n) => (clash(n.label) ? { ...n, label: n.repo } : n));
  out.sort((a, b) => a.label.localeCompare(b.label) || a.repo.localeCompare(b.repo));
  if (items.some((i) => !i.project)) out.push({ repo: "", label: "No folder" });
  return out;
}

/** Which kind of item the board shows: every kind (`null`) or one. */
export type KindFilter = ItemKind | null;

export const ofKind = (item: Item, kind: KindFilter) => kind === null || item.kind === kind;

/** A kind filter as kept between visits; anything else is every kind. */
export const kindFilter = (saved: string | null): KindFilter => ITEM_KINDS.find((k) => k === saved) ?? null;

/** How many of `items` are still to do (open or proposed), of each kind, to show
 * beside its chip. */
export function kindCounts(items: Item[]): Record<ItemKind, number> {
  const out = Object.fromEntries(ITEM_KINDS.map((k) => [k, 0])) as Record<ItemKind, number>;
  for (const i of items) if (i.status === "open" || i.status === "proposed") out[i.kind]++;
  return out;
}

/** Where an agent's note came from when that kept it out of the brief, as the
 * CLI and TUI say it (`ItemNote::origin`): ` · while on #9`, or empty. */
export function noteOrigin(n: ItemNote): string {
  if (n.aside) return n.from ? ` · while on #${n.from_number || n.from}` : " · from outside the item";
  if (n.taken) return " · from a take";
  return "";
}

/** `2 commits · 3 files changed, 40 insertions(+) · 1 not committed`. */
export function factsLine(f: ItemFacts): string {
  const parts = [f.ahead === 1 ? "1 commit" : `${f.ahead} commits`];
  if (f.diff) parts.push(f.diff);
  if (f.dirty > 0) parts.push(`${f.dirty} not committed`);
  return parts.join(" · ");
}

/** The pull request to link to: only an `https://` one, never `javascript:` and the like. */
export function prLink(pr: string | undefined): string | null {
  return pr && /^https:\/\/\S+$/.test(pr) ? pr : null;
}

/** `Shipped #1 #4 · 2 not merged · #9 branch fix/x not found (as of the last fetch)`. */
export function shippedSummary(shipped: ShippedItem[], kept: KeptItem[]): string {
  const parts = [shipped.length ? `Shipped ${shipped.map((s) => `#${s.number || s.id}`).join(" ")}` : "Nothing merged to ship"];
  const notMerged = kept.filter((k) => k.why === "not merged").length;
  if (notMerged) parts.push(`${notMerged} not merged`);
  for (const k of kept) if (k.why !== "not merged") parts.push(`#${k.number || k.id} ${k.why}`);
  return `${parts.join(" · ")} (as of the last fetch)`;
}

/** What a first tap found, to check before the second ships it:
 * `Tap again to ship #3 fix/old (set by a take), merged into origin/main · …`. */
export function wouldShip(shipped: ShippedItem[], kept: KeptItem[]): string {
  const mark = (s: ShippedItem) =>
    s.filed ? " (agent-filed, not yet accepted)" : s.branch_taken ? " (set by a take)" : "";
  const found = shipped.map((s) => `#${s.number || s.id} ${s.branch}${mark(s)}, merged into ${s.against}`);
  const notMerged = kept.filter((k) => k.why === "not merged").length;
  const rest = notMerged ? ` · ${notMerged} not merged` : "";
  return `Tap again to ship ${found.join(" · ")}${rest} (as of the last fetch)`;
}

/**
 * The edit to send: only the fields changed in the editor (`null` if none), so a
 * change made elsewhere since it opened stays. A field changed both here and
 * there is refused, as a message, rather than one quietly winning, with `was`
 * moved on for those fields only: saving again then replaces them, and still
 * leaves alone every other field changed elsewhere. Text is compared trimmed,
 * as the daemon stores it.
 */
export function editChange(
  was: Item | null,
  now: Item | null,
  mine: { title: string; body: string; kind: ItemKind; project: string | null; priority?: Priority; blocked_by?: number[]; parent?: number },
): ItemChange | { clash: string; was: Item } | null {
  if (!was) return null;
  const change: Extract<ItemChange, { do: "edit" }> = { do: "edit" };
  const clash: string[] = [];
  let seen = was;
  const field = <K extends "title" | "body" | "kind" | "project">(k: K, value: Item[K]) => {
    const norm = (v: Item[K] | undefined) => (typeof v === "string" ? v.trim() : v);
    const [mineV, wasV] = [norm(value), norm(was[k])];
    if (mineV === wasV) return false;
    const nowV = now ? norm(now[k]) : wasV;
    if (now && nowV !== wasV && nowV !== mineV) {
      clash.push(k === "project" ? "repository" : k);
      seen = { ...seen, [k]: now[k] };
    }
    return true;
  };
  if (field("title", mine.title)) change.title = mine.title;
  if (field("body", mine.body)) change.body = mine.body;
  if (field("kind", mine.kind)) change.kind = mine.kind;
  if (mine.project !== null && field("project", mine.project)) change.cwd = mine.project;
  // Compared as the daemon keeps them: no priority is p2, the list sorted.
  const ids = (l: number[] | undefined) => [...new Set(l ?? [])].sort((a, b) => a - b).join(",");
  const other = <V>(what: string, mineV: V, wasV: V, nowV: V) => {
    if (mineV === wasV) return false;
    if (now && nowV !== wasV && nowV !== mineV) clash.push(what);
    return true;
  };
  if (mine.priority && other("priority", mine.priority, priority(was), now ? priority(now) : priority(was))) {
    change.priority = mine.priority;
    if (now) seen = { ...seen, priority: now.priority };
  }
  if (mine.blocked_by && other("order", ids(mine.blocked_by), ids(was.blocked_by), ids((now ?? was).blocked_by))) {
    change.blocked_by = mine.blocked_by;
    if (now) seen = { ...seen, blocked_by: now.blocked_by };
  }
  // 0 for none, as the daemon takes it.
  if (mine.parent !== undefined && other("group", mine.parent, was.parent ?? 0, (now ?? was).parent ?? 0)) {
    change.parent = mine.parent;
    if (now) seen = { ...seen, parent: now.parent };
  }
  if (clash.length) {
    const what = clash.join(" and ");
    return { clash: `#${was.number}'s ${what} changed elsewhere since you opened it: save again to replace it`, was: seen };
  }
  return Object.keys(change).length > 1 ? change : null;
}

/** The agent `item` starts on: the one it was last launched with (decision #46),
 * else `fallback` (the agent last picked on this device), else claude. */
export function startAgent(item: Item | null | undefined, fallback: string | null): BriefAgent {
  const last = item?.launch?.agent;
  if (isBriefAgent(last)) return last;
  return isBriefAgent(fallback) ? fallback : "claude";
}

/** The agents whose hooks let an item's lane follow a session
 * (`valkyrie_proto::agent::HOOKED`). */
export const HOOKED_AGENTS = ["claude", "codex", "pi", "copilot"] as const;

/**
 * Whether `session` can be adopted into the backlog (`valk todo adopt`, the TUI's
 * A): live, a hooked agent's, and not on an open or proposed item already. An
 * item's session ids only count on the daemon `boot` they were recorded on.
 */
export function adoptable(session: SessionInfo, items: Item[], boot: number): boolean {
  if (session.exited !== null) return false;
  if (!(HOOKED_AGENTS as readonly string[]).includes(session.status.agent)) return false;
  return !items.some(
    (i) =>
      i.boot === boot &&
      (i.sessions ?? []).includes(session.id) &&
      (i.status === "open" || i.status === "proposed"),
  );
}

/** The agents an item, a handoff, the tutor or the wiki can start on: each takes
 * the brief as its first message (`valkyrie_proto::agent::BRIEFED`). */
export const BRIEF_AGENTS = ["claude", "codex", "pi", "copilot"] as const;
export type BriefAgent = (typeof BRIEF_AGENTS)[number];
export const isBriefAgent = (a: string | null | undefined): a is BriefAgent =>
  (BRIEF_AGENTS as readonly string[]).includes(a ?? "");

/** Claude Code's own aliases, which follow its newest models; Codex's and pi's
 * names change too often to list (the TUI's launch form has the same split). */
export const MODEL_CHOICES: Record<BriefAgent, string[]> = {
  claude: ["opus", "sonnet", "haiku"],
  codex: [],
  pi: [],
  copilot: [],
};

/** The model the Launch field starts on: what `item` last ran with `agent`, else
 * empty (the daemon then keeps whatever the item's last launch of it ran). */
export function startModel(item: Item | null | undefined, agent: string): string {
  return item?.launch?.agent === agent ? (item.launch.model ?? "") : "";
}

/** The `model` for `launch_item`: nothing typed is `undefined` (as last time), and
 * `default` is `""`, the agent's own, as `valk todo launch --model default` has it. */
export function launchModel(typed: string): string | undefined {
  const m = typed.trim();
  if (!m) return undefined;
  return m.toLowerCase() === "default" ? "" : m;
}

/** Why an item is in a session's work (#346): a piece of the item it's on or one
 * that comes first, or something the session filed while it worked. */
export type WorkRole = "required" | "related";

/** What's left of a session's work, as the TUI's detail works it out
 * (`valkyrie_proto::session_work`): the item it's on, the parent that item is a piece
 * of, and the items that hang off it, what's left first. */
export interface SessionWork {
  item: Item | null;
  parent: Item | null;
  rows: { role: WorkRole; item: Item }[];
}

const closed = (i: Item) => i.status === "shipped" || i.status === "dropped";

/** The work of `session` on the daemon `boot`: the item it joined last, then its
 * pieces, what it comes after and its parent's other pieces (required: its
 * chain, #362), then what it filed (related). Done
 * rows stay, after the rest, so a finished chain reads as finished, not empty. */
export function sessionWork(items: Item[], boot: number, session: number): SessionWork {
  const joinedAt = (i: Item) => i.joined?.find(([s]) => s === session)?.[1] ?? 0;
  let item: Item | null = null;
  for (const i of items) {
    if (i.boot !== boot || !(i.sessions ?? []).includes(session)) continue;
    if (!item || joinedAt(i) > joinedAt(item) || (joinedAt(i) === joinedAt(item) && i.updated >= item.updated)) item = i;
  }
  const parent = item?.parent != null ? (items.find((i) => i.id === item.parent) ?? null) : null;
  const found: { role: WorkRole; item: Item }[] = [];
  if (item) {
    for (const c of pieces(item, items)) found.push({ role: "required", item: c });
    for (const id of item.blocked_by ?? []) {
      const b = items.find((i) => i.id === id);
      if (b) found.push({ role: "required", item: b });
    }
    // The other pieces of its parent are its chain too (#362).
    if (parent) for (const c of pieces(parent, items)) found.push({ role: "required", item: c });
  }
  for (const f of items) {
    if (f.filed_by?.[0] === boot && f.filed_by[1] === session) found.push({ role: "related", item: f });
  }
  // Each once, by its first reason; never the item itself or its parent.
  const rows: typeof found = [];
  for (const r of found) {
    if (r.item.id === item?.id || r.item.id === parent?.id || rows.some((x) => x.item.id === r.item.id)) continue;
    rows.push(r);
  }
  const rank = (r: (typeof rows)[number]) => (closed(r.item) ? 2 : 0) + (r.role === "related" ? 1 : 0);
  rows.sort((a, b) => rank(a) - rank(b));
  return { item, parent, rows };
}

/** Rows not shipped or dropped yet: the required ones of a session on an item
 * (what it filed along the way doesn't hold its chain open, #362), or all an
 * ad-hoc session filed. */
export const workLeft = (w: SessionWork) =>
  w.rows.filter((r) => !closed(r.item) && (!w.item || r.role === "required")).length;

/** The line under a session's work: `2 left`, `only #346 left`, or `all clear`. */
export function workTally(w: SessionWork): string {
  const left = workLeft(w);
  if (left > 0) return `${left} left`;
  return w.item && !closed(w.item) ? `only #${w.item.number} left` : "all clear";
}

/** The item `item` hangs under in a feature tree (#408), as
 * `valkyrie_proto::tree_parent`: the item it's a piece of, else the first it waits
 * on, in its own repository. One place only, so an item waiting on two features'
 * pieces doesn't glue them into one. */
export function treeParent(item: Item, items: Item[]): Item | null {
  const find = (id: number) => items.find((i) => i.id === id && i.id !== item.id && (i.project ?? null) === (item.project ?? null)) ?? null;
  if (item.parent != null) return find(item.parent);
  for (const b of item.blocked_by ?? []) {
    const f = find(b);
    if (f) return f;
  }
  return null;
}

/** A feature of several items (#408): a root and every item hanging under it, the
 * root first, each straight after the item it hangs under, oldest sibling first. */
export interface Feature {
  root: Item;
  nodes: { depth: number; item: Item }[];
}

/** Whether a feature's root was split into pieces, rather than being the first of a
 * chain made with `--after` alone. */
export const isSplit = (f: Feature) => f.nodes.some((n) => n.item.parent === f.root.id);

/** The items a feature's progress counts (#578), as `valkyrie_proto::Feature::pieces`: an
 * item split into pieces isn't one of them; the root of an `--after` chain is work
 * like the rest, so it is. */
export const featurePieces = (f: Feature) => (isSplit(f) ? f.nodes.slice(1) : f.nodes);

export const featureProgress = (f: Feature): [number, number] => {
  const of = featurePieces(f);
  return [of.filter((n) => closed(n.item)).length, of.length];
};
export const featureFinished = (f: Feature) => f.nodes.every((n) => closed(n.item));
const featureUpdated = (f: Feature) => Math.max(...f.nodes.map((n) => n.item.updated));

/** A row of a feature drawn as a tree (#484), under its root; as
 * `valkyrie_proto::TreeRow`. */
export interface TreeRow {
  item: Item;
  /** How deep it's drawn: 1 right under the root, at most the `deepest` asked for. */
  depth: number;
  /** For each level between the root and its own, whether the line there goes on past
   * this row to another one. */
  rails: boolean[];
  /** The last under the row it hangs from. */
  last: boolean;
}

/** Whether a fold hides node `at` (#484): finished, with nothing unfinished under it.
 * The root is never folded. */
function folds(f: Feature, at: number): boolean {
  const { depth, item } = f.nodes[at];
  if (at === 0 || !closed(item)) return false;
  for (const n of f.nodes.slice(at + 1)) {
    if (n.depth <= depth) break;
    if (!closed(n.item)) return false;
  }
  return true;
}

export const foldedItems = (f: Feature): Item[] => f.nodes.filter((_, i) => folds(f, i)).map((n) => n.item);

/** `f`'s rows under its root, with the folded ones when `open`. An item deeper than
 * `deepest` is drawn at that depth. */
export function treeRows(f: Feature, open: boolean, deepest = Infinity): TreeRow[] {
  const kept = f.nodes
    .filter((_, i) => i > 0 && (open || !folds(f, i)))
    .map((n) => ({ item: n.item, depth: Math.min(n.depth, deepest) }));
  // Whether another row comes at `depth` before one nearer the root.
  const goesOn = (at: number, depth: number) => kept.slice(at + 1).find((n) => n.depth <= depth)?.depth === depth;
  return kept.map((n, at) => ({
    ...n,
    rails: Array.from({ length: n.depth - 1 }, (_, i) => goesOn(at, i + 1)),
    last: !goesOn(at, n.depth),
  }));
}

/** Whose move an item in a feature is (#484), for its mark and its segment of the
 * progress: `next` is the one to start next, `open` waits its turn. */
export type PieceState = "done" | "needs" | "blocked" | "stopped" | "working" | "review" | "next" | "open";

/** In the order a feature's progress draws them. */
const PIECE_ORDER: PieceState[] = ["done", "needs", "blocked", "stopped", "working", "review", "next", "open"];

/** Where an item in a feature stands: `rowState`'s words, and the next one named. */
export function pieceState(item: Item, lane: Lane, items: Item[], next: boolean, at: Stands | null = null): { state: PieceState; word: string } {
  if (next) return { state: "next", word: "next up" };
  const { state, word } = rowState(item, lane, items, at);
  const as: Record<RowState["state"], PieceState> = {
    needs_input: "needs",
    blocked: "blocked",
    stopped: "stopped",
    working: "working",
    review: "review",
    review_ready: "done",
    idle: "open",
    exited: "done",
  };
  return { state: as[state], word };
}

/** Every piece's state, finished first: a segment of the progress each. */
export const inPieceOrder = (states: PieceState[]) =>
  [...states].sort((a, b) => PIECE_ORDER.indexOf(a) - PIECE_ORDER.indexOf(b));

/** How many pieces are in each state worth a look, yours first. */
export function pieceTally(states: PieceState[]): { state: PieceState; text: string }[] {
  const word: [PieceState, string][] = [
    ["needs", "needs you"],
    ["blocked", "blocked"],
    ["stopped", "stopped"],
    ["working", "running"],
    ["review", "in review"],
  ];
  return word.flatMap(([state, w]) => {
    const n = states.filter((s) => s === state).length;
    return n ? [{ state, text: `${n} ${state === "needs" && n > 1 ? "need you" : w}` }] : [];
  });
}

/** Where a key moves the Features tab's cursor: `[0, feature]` in the list, `[1, row]`
 * in the open feature's tree. Neither rolls into the other, so moving down a list
 * never changes what the tree shows on its way out. `at` is the open feature's place
 * in the list, where h lands. */
export function featureStep(
  [list, rows]: [number, number],
  at: number,
  cur: [number, number] | null,
  key: "j" | "k" | "h" | "l",
): [number, number] | null {
  if (!list || !rows) return null;
  if (key === "h") return [0, at];
  if (key === "l") return cur?.[0] === 1 ? cur : [1, 0];
  if (!cur) return [1, 0];
  const [size, from] = cur[0] === 0 ? [list, at] : [rows, cur[1]];
  return [cur[0], Math.max(0, Math.min(size - 1, from + (key === "j" ? 1 : -1)))];
}

/** The item to start next in `f`: open, never started, waiting on nothing
 * unfinished, the first in the order to work them. The root, or one with
 * unfinished pieces of its own, only when nothing else is ready: the pieces are its
 * work (#484). */
export function featureNext(f: Feature, items: Item[]): Item | null {
  const ready = f.nodes
    .map((n) => n.item)
    .filter((i) => i.status === "open" && !(i.sessions?.length) && !i.pr && waitingOn(i, items).length === 0);
  const work = order(items);
  const led = (i: Item) => Number(i.id === f.root.id || pieces(i, items).some((c) => !closed(c)));
  return ready.sort((a, b) => led(a) - led(b) || work(a, b))[0] ?? null;
}

/** Every feature in `items` (#408), as `valkyrie_proto::features`: each tree of two
 * items or more, the unfinished first in the order to work their roots, then the
 * finished, the most recently changed first. */
export function features(items: Item[]): Feature[] {
  const up = new Map(items.map((i) => [i.id, treeParent(i, items)?.id ?? null]));
  const kids = new Map<number, Item[]>();
  for (const i of items) {
    const p = up.get(i.id);
    if (p != null) kids.set(p, [...(kids.get(p) ?? []), i]);
  }
  const byId = [...items].sort((a, b) => a.id - b.id);
  const seen = new Set<number>();
  const out: Feature[] = [];
  const grow = (root: Item) => {
    const nodes: Feature["nodes"] = [];
    const stack: { depth: number; item: Item }[] = [{ depth: 0, item: root }];
    while (stack.length) {
      const at = stack.pop()!;
      if (seen.has(at.item.id)) continue;
      seen.add(at.item.id);
      nodes.push(at);
      const under = [...(kids.get(at.item.id) ?? [])].sort((a, b) => b.id - a.id);
      for (const k of under) stack.push({ depth: at.depth + 1, item: k });
    }
    return nodes;
  };
  // Roots, then whatever a loop of waits left unreached, from its oldest.
  for (const root of [...byId.filter((i) => up.get(i.id) == null), ...byId]) {
    if (seen.has(root.id)) continue;
    const nodes = grow(root);
    if (nodes.length > 1) out.push({ root, nodes });
  }
  const work = order(items);
  return out.sort((a, b) => {
    const fa = featureFinished(a);
    const fb = featureFinished(b);
    if (fa !== fb) return fa ? 1 : -1;
    return fa ? featureUpdated(b) - featureUpdated(a) : work(a.root, b.root);
  });
}

// Worked out once per list of items: every card asks.
const featureCache = new WeakMap<Item[], Feature[]>();
const featuresOf = (items: Item[]) => {
  let got = featureCache.get(items);
  if (!got) featureCache.set(items, (got = features(items)));
  return got;
};

/** Every feature in `items`, worked out once per list (the store's is replaced, never changed). */
export const allFeatures = featuresOf;

/** The feature item `id` is in, if any. */
export const featureOf = (items: Item[], id: number): Feature | null =>
  featuresOf(items).find((f) => f.nodes.some((n) => n.item.id === id)) ?? null;

/** Of what `item` waits on, those whose pull request is still open (#408): with its
 * own PR open too, theirs should merge first. */
export function mergeAfter(item: Item, items: Item[]): Item[] {
  if (!item.pr || closed(item)) return [];
  return (item.blocked_by ?? [])
    .map((b) => items.find((i) => i.id === b))
    .filter((b): b is Item => !!b && !!b.pr && !closed(b) && !b.pr_closed && !b.pr_merged);
}
