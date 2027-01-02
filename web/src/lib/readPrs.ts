import { useEffect, useRef } from "react";

/** How often a page that shows the open pull requests asks for them: the daemon answers
 * from its last read, which it makes every 25 seconds while checks run. */
export const PRS_EVERY = 15_000;

/**
 * Reads the open pull requests while `on` (#800): what the daemon has at once, then
 * `fresh`, from GitHub, and again every `PRS_EVERY`. Back on the page, in its tab or
 * its window, it's `fresh` again. `from` names where they're read: another starts over.
 */
export function useReadPrs(on: boolean, from: string, read: (fresh: boolean) => void): void {
  const latest = useRef(read);
  latest.current = read;
  useEffect(() => {
    if (!on) return;
    latest.current(false);
    latest.current(true);
    const back = () => {
      if (document.visibilityState === "visible") latest.current(true);
    };
    const every = setInterval(() => latest.current(false), PRS_EVERY);
    document.addEventListener("visibilitychange", back);
    window.addEventListener("focus", back);
    return () => {
      clearInterval(every);
      document.removeEventListener("visibilitychange", back);
      window.removeEventListener("focus", back);
    };
  }, [on, from]);
}
