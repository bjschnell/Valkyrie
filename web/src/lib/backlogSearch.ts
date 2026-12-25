// What a backlog search finds (backlog #580), by the TUI's rules: `finds` and
// `named` in crates/valkyrie-tui/src/backlog.rs, both tested on the cases in
// crates/valkyrie-tui/tests/fixtures/backlog-search.json.

import type { Item } from "../proto";
import { base } from "./backlog";

const words = (query: string) => query.toLowerCase().split(/\s+/).filter(Boolean);
const repoOf = (item: Item) => (item.project ? base(item.project) : "no folder").toLowerCase();

/** Whether `word` is `item`'s number: `12`, `#12`, or `api#12` with its repository. */
function names(word: string, item: Item): boolean {
  const m = /^(?:(.*)#)?(\d+)$/.exec(word);
  return !!m && m[2] === String(item.number) && (!m[1] || m[1] === repoOf(item));
}

/** Whether a search for `query` finds `item`: every word is in its title,
 * description, kind or repository, or is its number. A word with a `#` and a number
 * is only ever a number: `#12` isn't #120. */
export function finds(query: string, item: Item): boolean {
  const text = [item.title, item.body, item.kind, repoOf(item)].join("\n").toLowerCase();
  return words(query).every((w) => w === "#" || names(w, item) || (!/#\d+$/.test(w) && text.includes(w)));
}

/** Whether `query` finds `item` by its number: it's the one asked for, so it goes first. */
export const named = (query: string, item: Item): boolean => words(query).some((w) => names(w, item)) && finds(query, item);

/** A lane's rows (`tree`) with the ones `query` names first, each along with the item
 * it's drawn under and that item's other pieces; the rest keep their order. */
export function namedFirst<T extends { item: Item; depth: number }>(rows: T[], query: string): T[] {
  const trees: T[][] = [];
  for (const r of rows) {
    if (r.depth === 0 || !trees.length) trees.push([r]);
    else trees[trees.length - 1].push(r);
  }
  const has = (t: T[]) => t.some((r) => named(query, r.item));
  return [...trees.filter(has), ...trees.filter((t) => !has(t))].flat();
}

/** Where a search lands in the lanes, `[lane, row]`: the item it names, else the first
 * it found, else nowhere. */
export function landing(lanes: { item: Item }[][], query: string): [number, number] | null {
  for (const [l, rows] of lanes.entries()) {
    const r = rows.findIndex(({ item }) => named(query, item));
    if (r >= 0) return [l, r];
  }
  const l = lanes.findIndex((rows) => rows.length > 0);
  return l >= 0 ? [l, 0] : null;
}
