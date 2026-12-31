// Refine (#732): an agent says an item back as a draft intent, with the pieces of
// work too big for one pull request. The rules read as the daemon's do
// (valkyrie-proto/src/refine.rs).
import type { Item, SeenPiece } from "../proto";
import { checksOf, isChange } from "./intent";

const THIN_WORDS = 25;

/** Too little written to build from, with nothing agreed: what suggests Refine. */
export const thin = (i: Item): boolean =>
  i.status === "open" &&
  !i.sessions?.length &&
  !i.refining &&
  !i.intent &&
  !i.intent_draft &&
  !checksOf(i).length &&
  !i.attachments?.length &&
  `${i.title} ${i.body ?? ""}`.split(/\s+/).filter(Boolean).length < THIN_WORDS;

/** Why `i` doesn't start by itself; null when nothing holds it. */
export function heldSays(i: Item): string | null {
  if (i.status !== "open") return null;
  if (i.refining && !i.refining.settled) return "Being refined, so it won't start by itself";
  if (isChange(i.intent_draft)) return "A change to its intent waits on you, so it won't start by itself";
  return i.intent_draft ? "Draft intent waits on you, so it won't start by itself" : null;
}

const isProposal = (i: Item) => i.status === "proposed" && !!i.filed_by && !i.taken?.length;

/** The pieces proposed along with `i`'s waiting draft, settled with it. A change to an
 * agreed intent (#746) comes with none: a yes to that covers nothing else. */
export const draftPieces = (i: Item, items: Item[]): Item[] => (i.status === "open" && i.intent_draft && !isChange(i.intent_draft) ? items.filter((p) => p.parent === i.id && isProposal(p)) : []);

/** Whether `i` is a proposed piece of an item being refined, or whose draft waits:
 * answered there, so it doesn't wait on you by itself. */
export function comesWith(i: Item, items: Item[]): boolean {
  if (i.parent == null || !isProposal(i)) return false;
  const up = items.find((p) => p.id === i.parent);
  return !!up && heldSays(up) !== null && ((!!up.refining && !up.refining.settled) || !isChange(up.intent_draft));
}

/** The item whose waiting draft settles `i`; undefined for any other. */
export function draftParent(i: Item, items: Item[]): Item | undefined {
  const up = i.parent == null ? undefined : items.find((p) => p.id === i.parent);
  return up && draftPieces(up, items).includes(i) ? up : undefined;
}

export const seen = (pieces: Item[]): SeenPiece[] => pieces.map(({ id, title, body }) => ({ id, title, body: body ?? "" }));

/** `intent`, `intent and 1 piece`, `intent and 2 pieces`. */
export const withPieces = (n: number): string => (n === 0 ? "intent" : `intent and ${n} ${n === 1 ? "piece" : "pieces"}`);

/** What a machine from before Refine answers, in words. */
export const refineError = (message: string, host: string): string =>
  message.includes("couldn't read `refine_item`") ? `${host || "This machine"} runs an older Valkyrie that can't refine items. Update it there first.` : message;
