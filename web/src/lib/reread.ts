import { useEffect, useRef } from "react";
import type { Doc } from "../proto";

/** How often what's open is read again while you can see it. */
export const RELOAD_MS = 5000;

/**
 * Reads what's open again while `on`, so an agent's edits to it show (#775):
 * every few seconds, and at once when you come back to the page. `what` names it:
 * an answer about another one, or from before `on` went off, is dropped. One
 * that fails is too, and what was there stays.
 */
export function useReread<T>(what: string, on: boolean, read: () => Promise<T>, got: (now: T) => void): void {
  const latest = useRef({ read, got });
  latest.current = { read, got };
  useEffect(() => {
    if (!on) return;
    let live = true;
    const again = () => {
      if (document.visibilityState !== "visible") return;
      latest.current.read().then(
        (now) => live && latest.current.got(now),
        () => undefined,
      );
    };
    const every = setInterval(again, RELOAD_MS);
    document.addEventListener("visibilitychange", again);
    return () => {
      live = false;
      clearInterval(every);
      document.removeEventListener("visibilitychange", again);
    };
  }, [what, on]);
}

/** The doc as read again, or the one there was when nothing in it changed. */
export function newer(old: Doc | null, now: Doc): Doc {
  return old && old.hash === now.hash && old.text === now.text && old.path === now.path ? old : now;
}
