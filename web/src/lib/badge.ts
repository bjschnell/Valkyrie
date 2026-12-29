// The needs-you count where the OS shows it (#187): the installed app's icon
// badge and the desktop tab's title. The service worker sets the same badge
// from a push while the app is closed; this keeps it right while it's open.

import { useEffect } from "react";

const NAME = "Valkyrie";

/** The tab title: "(3) Backlog · Valkyrie" on the Backlog with three things waiting on you. */
export function titleFor(needs: number, page: string | null = null): string {
  return `${needs > 0 ? `(${needs}) ` : ""}${page ? `${page} · ` : ""}${NAME}`;
}

// What the title is made of: App's parts, and a page's own name for what it shows.
const shown: { needs: number; page: string | null; own: string | null } = { needs: 0, page: null, own: null };
const draw = () => (document.title = titleFor(shown.needs, shown.own ?? shown.page));

/** Name the page on the title (#725); null when there's none to name. */
export function showPage(page: string | null): void {
  shown.page = page;
  draw();
}

/** The open page's own name for the title, for one only it knows (a doc's), while it's up. */
export function usePageName(own: string | null | undefined): void {
  useEffect(() => {
    if (!own) return;
    shown.own = own;
    draw();
    return () => {
      shown.own = null;
      draw();
    };
  }, [own]);
}

/** Show `needs` on the title and, where the browser can, on the app icon. */
export function showNeeds(needs: number): void {
  shown.needs = needs;
  draw();
  const nav = navigator as Navigator & {
    setAppBadge?: (n?: number) => Promise<void>;
    clearAppBadge?: () => Promise<void>;
  };
  // Not every browser has it, and one that does may refuse outside an installed app.
  try {
    const done = needs > 0 ? nav.setAppBadge?.(needs) : nav.clearAppBadge?.();
    void done?.catch(() => {});
  } catch {
    /* no badge here */
  }
}
