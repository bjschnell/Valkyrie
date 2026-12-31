// Where you opened a session (#749): the page its Back and `q` return to, unless
// that was Home, which keeps its list beside the session. And the session that led
// you to a page (#752), which that page's Back and `q` return to.
import { createContext, useContext } from "react";
import type { NavKey } from "../components/Nav";

export interface Origin {
  /** The page's address, as you left it. */
  hash: string;
  /** What Back calls it: `Flow`, `#749`. */
  label: string;
  /** The section it's in, lit in the rail while the session is open. */
  section: NavKey;
  /** The page is the browser history's entry just before this one. */
  direct: boolean;
}

/** This load of the app: a reload forgets where a session was opened. */
const LOAD = Math.random().toString(36).slice(2);
const KEY = "valkOrigin";

/** Keeps the origin on the browser's own entry for the session, so its Back and
 * Forward come to each session with the origin it had. */
export function stamp(origin: Origin | null): void {
  history.replaceState({ ...history.state, [KEY]: { load: LOAD, origin } }, "", location.hash || undefined);
}

/** The entry's origin (null: Home), or undefined for an entry that's new. */
export function stamped(): Origin | null | undefined {
  const kept = (history.state as Record<string, { load: string; origin: Origin | null }> | null)?.[KEY];
  return kept?.load === LOAD ? kept.origin : undefined;
}

export const OriginContext = createContext<Origin | null>(null);
export const useOrigin = () => useContext(OriginContext);

/** Where the next page is opened from, until it opens (App). */
let led: Origin | null = null;

/** Opens the page at `hash` from the session `origin`: its Back returns there. */
export function leadTo(hash: string, origin: Origin): void {
  led = origin;
  location.hash = hash;
}

/** Swaps the page open for the one at `hash`, which keeps its Back. */
export function swapTo(hash: string): void {
  if (location.hash !== hash) led = stamped() ?? null;
  location.replace(hash);
}

/** The origin `leadTo` or `swapTo` left for the page opening now, once. */
export function takeLed(): Origin | null {
  const origin = led;
  led = null;
  return origin;
}

/** Back from an open session. A step back in the browser's history where that is
 * the origin; else in place, so the origin's own Back doesn't land on the session. */
export function goBack(origin: Origin): void {
  if (origin.direct) history.back();
  else location.replace(origin.hash);
}

/** Off a session that's closed: in place, so nothing goes back to it. */
export function leaveClosed(origin: Origin | null): void {
  if (origin) location.replace(origin.hash);
  else location.hash = "#/";
}
