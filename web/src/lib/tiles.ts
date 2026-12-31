// Flow as tiles (backlog #483): one for each agent and each item under way, for seeing
// at a glance which of many needs you. Mirrors `valkyrie_proto::tiles`, and is worked
// out from Flow's own panels, so the two never disagree.
import type { Item, SessionInfo } from "../proto";
import { HOOKED_AGENTS, inRepo, sessionWork, type RepoFilter } from "./backlog";
import { branch, inFlight, midTurn, stillOn, type Branch, type FlowState, type Panel, type Seen } from "./flow";

/** One agent, or one item nobody is on. */
export interface Tile {
  /** Null for an agent on no backlog item. */
  item: Item | null;
  /** The live session on it now: not one that has gone on to something else. */
  session: SessionInfo | null;
  /** Its place in `STAGES`; null for an agent on no item, and for a feature's orchestrator. */
  stage: number | null;
  state: FlowState;
  detail: string;
  since: number | null;
  /** It's its feature's orchestrator. */
  lead: boolean;
}

export interface TileGroup {
  /** A feature's item or a chain's first; `alone`: items on their own; `none`: agents on no item. */
  under: Item | "alone" | "none";
  tiles: Tile[];
}

/** The order tiles are drawn and counted in: yours first, the finished last. */
const ORDER: FlowState[] = ["needs", "blocked", "stopped", "review", "waiting", "working", "done"];
const rank = (t: Tile) => ORDER.indexOf(t.state);

/** Drawn large, with words: it's your move, or its work has stopped. */
export const loud = (t: Tile) => t.state === "needs" || t.state === "blocked" || t.state === "stopped";

/** What names a tile on the page: an item can have two, one for each agent on it. */
export const tileKey = (t: Tile) => `${t.item?.id ?? ""}:${t.session?.id ?? ""}${t.lead ? ":lead" : ""}`;

const WORD: Record<FlowState, string> = {
  needs: "needs you",
  blocked: "blocked",
  stopped: "stopped",
  review: "to review",
  waiting: "waiting",
  working: "running",
  done: "done",
};

/** How many tiles are in each state, in the order they're drawn. */
export function tileTally(tiles: Tile[]): { state: FlowState; text: string }[] {
  return ORDER.flatMap((state) => {
    const n = tiles.filter((t) => t.state === state).length;
    return n ? [{ state, text: `${n} ${state === "needs" && n > 1 ? "need you" : WORD[state]}` }] : [];
  });
}

const finished = (i: Item) => i.status === "shipped" || i.status === "dropped" || !!i.pr_merged;

/** Whether `s` has gone on from `item`, which is finished: its agent is at something
 * again, or you prompted it since. Until then it rests on what it finished. */
export function movedOn(item: Item, s: SessionInfo, seen: Seen): boolean {
  const at = (item.updated + 1) * 1000;
  return finished(item) && (midTurn(s, false, seen) !== null || (s.last_input_ms >= at && s.status.since_ms >= at));
}

function ofBranch(b: Branch, lead: boolean, seen: Seen): Tile {
  const { item, session, state, detail, since } = b;
  const here = session && stillOn(item, session.id, seen) && !movedOn(item, session, seen);
  return { item, session: here ? session : null, stage: lead ? null : b.stage, state, detail, since, lead };
}

/** An agent on no item: its state, and no stage. */
function onNoItem(s: SessionInfo, seen: Seen): Tile {
  const rests = (): [FlowState, string] => {
    const you = s.work?.you?.[0] ?? (s.wrap && !s.wrap.was ? s.wrap.you?.[0] : undefined);
    if (you) return ["needs", you];
    if (s.work?.side === "stalled") return ["stopped", s.work.line.replace(/^(stalled: )+/, "")];
    return ["review", "its turn ended"];
  };
  const [state, detail] = midTurn(s, false, seen) ?? rests();
  return { item: null, session: s, stage: null, state, detail, since: s.status.since_ms, lead: false };
}

/** The item `s` is on now, the one it joined last: none once it has gone on from it. */
function itemOf(s: SessionInfo, seen: Seen): Item | null {
  const { item } = sessionWork(seen.items, seen.boot, s.id);
  return item && (inFlight(item) || item.status === "shipped") && !movedOn(item, s, seen) ? item : null;
}

/** What Home's row for `s` says of its work (#751): the item it's on, and the stage its
 * tile has, null for a feature it drives. Pull requests' checks change a tile's state,
 * never its stage, so `seen` may leave them out. */
export function onItem(s: SessionInfo, seen: Seen): { item: Item; stage: number | null } | null {
  if (s.exited !== null || s.kind === "chat" || s.supervisor) return null;
  const item = itemOf(s, seen);
  if (!item) return null;
  const drives = item.status !== "shipped" && seen.items.some((i) => i.parent === item.id);
  return { item, stage: drives ? null : branch(item, s, seen).stage };
}

/** `panels` (from `flow`, every one of them) as tiles, with the agents Flow's rows leave
 * out, so each running agent has one. Groups with something for you come first, and so
 * do the tiles in them. */
export function tiles(seen: Seen, panels: Panel[]): TileGroup[] {
  const alone: TileGroup = { under: "alone", tiles: [] };
  const groups: TileGroup[] = [];
  for (const p of panels) {
    const drawn = [...(p.orchestrator ? [ofBranch(p.orchestrator, true, seen)] : []), ...p.branches.map((b) => ofBranch(b, false, seen))];
    if (p.kind === "single") alone.tiles.push(...drawn);
    else groups.push({ under: p.root, tiles: drawn });
  }
  groups.push(alone);
  const none: TileGroup = { under: "none", tiles: [] };
  const shown = new Set(groups.flatMap((g) => g.tiles.map((t) => t.session?.id)));
  for (const s of seen.sessions) {
    const agent = s.exited === null && s.kind !== "chat" && !s.supervisor && (HOOKED_AGENTS as readonly string[]).includes(s.status.agent);
    if (!agent || shown.has(s.id)) continue;
    const item = itemOf(s, seen);
    if (!item) {
      none.tiles.push(onNoItem(s, seen));
      continue;
    }
    // A second agent on an item, or one resting on what it just finished.
    const group = groups.find(
      ({ under, tiles }) => under === "alone" || (under !== "none" && (under.id === item.id || item.parent === under.id)) || tiles.some((t) => t.item?.id === item.id),
    );
    group?.tiles.push(ofBranch(branch(item, s, seen), false, seen));
  }
  groups.push(none);
  const out = groups.filter((g) => g.tiles.length).map((g) => ({ ...g, tiles: g.tiles.sort((a, b) => rank(a) - rank(b)) }));
  const yours = (g: TileGroup) => (g.tiles.some(loud) ? 0 : 1);
  return out.sort((a, b) => yours(a) - yours(b));
}

/** Whether a folder is `repo`'s: in it, or a worktree Valkyrie made beside it. */
const folderIn = (cwd: string, repo: string) => repo !== "" && (cwd === repo || cwd.startsWith(`${repo}/`) || cwd.startsWith(`${repo}-`));

/** The groups of one repository, or all: a feature's by its own item, as its rows are. */
export function tilesIn(groups: TileGroup[], repo: RepoFilter): TileGroup[] {
  if (repo === null) return groups;
  return groups.flatMap((g) => {
    if (typeof g.under !== "string") return inRepo(g.under, repo) ? [g] : [];
    const tiles = g.tiles.filter((t) => (t.item ? inRepo(t.item, repo) : folderIn(t.session?.cwd ?? "", repo)));
    return tiles.length ? [{ ...g, tiles }] : [];
  });
}
