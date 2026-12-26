// g then i, c, b, w, j, m or h goes to a section (#249), when you aren't typing.
import { useEffect } from "react";
import { SECTION_KEYS } from "./routes";

/** How long after the g its second key may come. */
const SECOND_KEY_MS = 1500;
/** How long a `held` page waits for that key before the g is its own. */
export const G_ALONE_MS = 800;

/**
 * `held`: the page has a `g` of its own, as an open session does (top of the
 * screen, #633). Its g is kept back until it's plain that no section follows: a
 * second g, any other key, or a pause gives it to the page.
 */
export function useSectionKeys(on: boolean, held: boolean) {
  useEffect(() => {
    if (!on) return;
    let armed = 0;
    let kept: { target: EventTarget; timer: ReturnType<typeof setTimeout> } | null = null;
    // The g given back passes through here again, and is only the page's then.
    let giving = false;
    const drop = () => {
      if (kept) clearTimeout(kept.timer);
      kept = null;
    };
    const give = () => {
      const g = kept;
      if (!g) return;
      drop();
      armed = 0;
      giving = true;
      g.target.dispatchEvent(new KeyboardEvent("keydown", { key: "g", code: "KeyG", bubbles: true, cancelable: true }));
      giving = false;
    };
    const onKey = (e: KeyboardEvent) => {
      if (giving || e.repeat) return;
      if (
        e.ctrlKey || e.metaKey || e.altKey ||
        (e.target as Element | null)?.closest?.("textarea, input, select, [contenteditable], dialog")
      ) {
        return give();
      }
      const to = SECTION_KEYS[e.key];
      const second = armed > 0 && Date.now() - armed < SECOND_KEY_MS;
      if (second && to) {
        armed = 0;
        drop();
        e.preventDefault();
        // The second key is the chord's, not the page's (Inbox has its own b and h).
        e.stopImmediatePropagation();
        if (location.hash !== to) location.hash = to;
        return;
      }
      if (held && e.key === "g") {
        e.preventDefault();
        e.stopImmediatePropagation();
        if (kept) return give();
        armed = Date.now();
        kept = { target: e.target ?? window, timer: setTimeout(give, G_ALONE_MS) };
        return;
      }
      give();
      armed = e.key === "g" ? Date.now() : 0;
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      drop();
      window.removeEventListener("keydown", onKey, true);
    };
  }, [on, held]);
}
