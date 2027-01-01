// What a session's catch-up lets you answer with a button (#762). Only what can be read
// for sure: the options of the prompt on its screen, and what's on its item. A question
// in an agent's own words gets the message box.
import type { Item, Move, SessionInfo } from "../proto";
import { waits } from "./catchUp";
import type { Choice } from "./choices";
import { mockupWaits } from "./mockup";

/** A box to tick: answering takes several presses. */
const TICKED = /^\[[ ✔✓xX×]\]\s/u;
/** An option that opens a field to write in. */
const WRITES = /\btype (something|here)\b|\bchat about this\b|\btell \S+ (what|how)\b/i;

/**
 * The options of the prompt on `info`'s screen that answer it in one press. None at the
 * merge guard's confirm, whose yes would merge from here; nor where its daemon is too old
 * to say that it isn't one.
 */
export function oneTap(info: SessionInfo | undefined, choices: Choice[]): Choice[] {
  if (!info || !waits(info) || info.status.state !== "needs_input" || info.merge_confirm !== false) return [];
  if (choices.some((c) => c.keys || TICKED.test(c.label))) return [];
  return choices.filter((c) => !WRITES.test(c.label));
}

/** Whether `info` is at a prompt: nothing else can be told to it until that's answered. */
export const atPrompt = (info: SessionInfo): boolean => info.status.state === "needs_input" && info.status.ask !== "input";

/** The pull request that waits on you to merge it in session `id`. */
export function mergeIn(moves: Move[], id: number): string | null {
  const m = moves.find((m) => m.kind === "merge" && !m.quiet && m.door.to === "pr" && m.sessions?.includes(id));
  return m?.door.to === "pr" ? m.door.url : null;
}

/** The mockup on `item` that can be approved now. */
export const mockupHere = (item: Item | null): Item | null => (item && item.status === "open" && mockupWaits(item) ? item : null);
