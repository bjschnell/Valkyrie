// A page's plain keys, bound once (#191). `actions` must have exactly the keys
// lib/shortcuts.ts lists for the page, so the '?' sheet can't drift from what
// the page does: tsc rejects a key bound but not listed, or listed but not bound.

import { useEffect, useRef } from "react";
import { PAGE_KEYS, type KeyedPage } from "../lib/shortcuts";
import { keyed } from "./input";
import { composing } from "./keys";

/** Whether a press is a shortcut of the browser's or the system's, not a plain key.
 * AltGr reads as Ctrl+Alt on Windows, and some layouts type `<`, `>` or `/` with it:
 * a character it typed is a plain key. */
export function chorded(e: Pick<KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "altKey" | "getModifierState">): boolean {
  if (e.metaKey) return true;
  return (e.ctrlKey || e.altKey) && !(/^[^\p{L}\p{N}\s]$/u.test(e.key) && e.getModifierState("AltGraph"));
}

/**
 * Binds the page's keys. Enter on a button you tabbed to is the button's, not the
 * page's (#582), until another of the page's keys (j, k…) moves the page on. One a
 * click left the keyboard on doesn't count: Enter is still for what j and k picked.
 */
export function usePageKeys<P extends KeyedPage>(
  page: P,
  actions: Record<keyof (typeof PAGE_KEYS)[P], () => void>,
  /** `off`: the page has no keys now, or only not this one. */
  opts: { off?: boolean | ((key: string) => boolean); blurOnEscape?: boolean } = {},
) {
  void page; // names the table `actions` is checked against
  // The latest closures, so the listener is added once.
  const latest = useRef({ actions, opts });
  latest.current = { actions, opts };
  useEffect(() => {
    let tabbed: EventTarget | null = null;
    const onFocus = (e: FocusEvent) => {
      tabbed = keyed() && (e.target as Element).closest?.("button, a, summary, [role=button]") ? e.target : null;
    };
    const onKey = (e: KeyboardEvent) => {
      const { actions, opts } = latest.current;
      if ((typeof opts.off === "function" ? opts.off(e.key) : opts.off) || chorded(e)) return;
      if ((e.target as HTMLElement).closest("textarea, input, select, [contenteditable]")) {
        if (opts.blurOnEscape && e.key === "Escape" && !composing(e)) (e.target as HTMLElement).blur();
        return;
      }
      if (e.key === "Enter" && tabbed !== null && e.target === tabbed) return;
      const action = (actions as Record<string, (() => void) | undefined>)[e.key];
      if (action) {
        e.preventDefault();
        tabbed = null;
        action();
      }
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("focusin", onFocus);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("focusin", onFocus);
    };
  }, []);
}
