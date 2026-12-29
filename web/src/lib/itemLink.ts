// A backlog item's address carries the number you see (#725): `#/backlog/valkyrie/461`.
// Numbers repeat across repositories, so its folder goes first (`-` for none). The
// old form, `#/backlog/483`, is by the id everything stores; it still opens the item
// and turns into this one once the item is known.

import type { Item } from "../proto";
import { HOME } from "./fleet";
import { atHost, HASH, itemHash, moved, type ItemRef } from "./routes";

const folderOf = (item: Item) => item.project?.split(/[\\/]/).filter(Boolean).pop() ?? "-";

/** The item an address names among a host's. Two repositories can share a folder
 * name: the id settles it when the address has one, else it's the older item, the
 * only one there was if the address is from before the second. */
export function findItem(ref: ItemRef, items: Item[]): Item | undefined {
  if (ref.id !== undefined) return items.find((i) => i.id === ref.id);
  const named = items.filter((i) => i.number === ref.number && folderOf(i) === ref.folder);
  return named.sort((a, b) => a.id - b.id)[0];
}

/** `item`'s address by its number, with its id after a `~` where another repository has the same folder name. */
export function itemAddress(item: Item, items: Item[], host: string = HOME, edit = false): string {
  const folder = folderOf(item);
  const shared = items.some((i) => folderOf(i) === folder && (i.project ?? null) !== (item.project ?? null));
  const to = `${HASH.backlog}/${encodeURIComponent(folder)}/${item.number}${shared ? `~${item.id}` : ""}${atHost(host)}${edit ? "/edit" : ""}`;
  // An old page's address would be read as that page (a repository called `order`).
  return !item.number || moved(to) !== null ? itemHash(item.id, host, edit) : to;
}
