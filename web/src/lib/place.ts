// Moving an item within its lane (#579). `placed` is the daemon's `place`
// (crates/valkyrie-proto/src/place.rs), to show a drop before it answers; both run
// crates/valkyrie-proto/tests/fixtures/backlog-place.json.

import { PRIORITIES, type Item, type PlaceAt, type Placed } from "../proto";
import type { Lane } from "./backlog";

/** Between two unplaced items in a band: item N is at N times this. */
const STEP = 2 ** 20;
const TOP = 0;

type Spot = [band: number, at: number, id: number];

const band = (item: Item) => 1 + PRIORITIES.indexOf(item.priority ?? "p2");

/** What an item sorts by: its place, or its priority and age. */
export const spot = (i: Item): Spot => (i.place ? [i.place.band, i.place.at, i.id] : [band(i), i.id * STEP, i.id]);

export const bySpot = (a: Spot, b: Spot) => a[0] - b[0] || a[1] - b[1] || a[2] - b[2];

/** The places that put item `id` at `to`: its own, and when the gap is full those of
 * the placed ones around it, spread out. Null when the item `to` names is gone. */
export function placed(items: Item[], id: number, to: PlaceAt): [id: number, place: Placed | undefined][] | null {
  const item = items.find((i) => i.id === id);
  if (!item) return null;
  if (to.at === "priority") return [[id, undefined]];
  const others = items.filter((i) => i.id !== id).map((i) => ({ spot: spot(i), placed: !!i.place }));
  others.sort((a, b) => bySpot(a.spot, b.spot));
  let into = TOP;
  // The one there to go right before; "first" or "last" of the band without one.
  let before: number | "first" | "last" = "first";
  if (to.at !== "top") {
    const beside = others.find((o) => o.spot[2] === to.id);
    if (!beside) return null;
    into = beside.spot[0];
    if (to.at === "before") before = to.id;
    else if (band(item) > into) into = band(item);
    else before = others.find((o) => o.spot[0] === into && bySpot(o.spot, beside.spot) > 0)?.spot[2] ?? "last";
  }
  const row = others.filter((o) => o.spot[0] === into);
  const index = before === "first" ? 0 : before === "last" ? row.length : row.findIndex((o) => o.spot[2] === before);
  const at = (i: number) => row[i].spot[1];
  const one = (at: number): [number, Placed][] => [[id, { band: into, at }]];
  const [prev, next] = [index > 0, index < row.length];
  if (!prev && !next) return one(id * STEP);
  if (!prev) return one(at(index) - STEP);
  if (!next) return one(at(index - 1) + STEP / 2);
  const gap = at(index) - at(index - 1);
  if (gap >= 2) return one(at(index - 1) + Math.floor(gap / 2));
  // No room: spread the placed ones on either side over the gap between the unplaced
  // ones around them, which don't move.
  let first = index;
  while (first > 0 && row[first - 1].placed) first--;
  let end = index;
  while (end < row.length && row[end].placed) end++;
  const ids = row.slice(first, end).map((o) => o.spot[2]);
  ids.splice(index - first, 0, id);
  const parts = ids.length + 1;
  const low = first > 0 ? at(first - 1) : end < row.length ? at(end) - STEP * parts : 0;
  const high = end < row.length ? at(end) : low + STEP * parts;
  const step = Math.floor((high - low) / parts);
  return ids.map((id, i) => [id, { band: into, at: low + step * (i + 1) }]);
}

export interface LaneRow {
  item: Item;
  lane: Lane;
  depth: number;
}

/** The rows `id` can be moved among, itself included, in order: those of its lane,
 * and of the backlog's the ready or the waiting ones; a piece drawn under its item,
 * that item's pieces. Each with `last`, the last row drawn under it. None in Done. */
export function movable(rows: LaneRow[], id: number, waits: (i: Item) => boolean): { id: number; last: number }[] {
  const me = rows.find((r) => r.item.id === id);
  if (!me || me.lane === "done" || me.lane === "proposed") return [];
  const part = (r: LaneRow) => `${r.lane} ${r.lane === "backlog" && waits(r.item)} ${r.depth} ${r.depth ? r.item.parent : ""}`;
  return rows.flatMap((r, i) => {
    if (part(r) !== part(me)) return [];
    let last = i;
    while (last + 1 < rows.length && rows[last + 1].depth > r.depth) last++;
    return [{ id: r.item.id, last: rows[last].item.id }];
  });
}

/** Where dropping `id` as the `to`th of `among` (from `movable`) puts it; null when it's
 * there already. Beside the item under it, so what a filter hides stays where it is.
 * `top` is the first ready item with no kind filter: above it is above everything. */
export function dropAt(among: { id: number }[], id: number, to: number, top: number | undefined): PlaceAt | null {
  const from = among.findIndex((r) => r.id === id);
  if (from < 0 || to < 0 || to >= among.length || to === from) return null;
  const rest = among.filter((r) => r.id !== id);
  const under = rest[to];
  if (!under) return { at: "after", id: rest[rest.length - 1].id };
  return under.id === top ? { at: "top" } : { at: "before", id: under.id };
}
