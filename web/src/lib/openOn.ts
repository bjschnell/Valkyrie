import { HASH } from "./routes";

/** The section the app opens on (#499): this browser's choice, so a phone can
 * land on Chat while a desktop keeps the Inbox. The Inbox badge still carries
 * everything waiting on you, wherever you land. */
export type OpenOn = "inbox" | "chat";

const KEY = "valk.openOn";

export function openOn(): OpenOn {
  try {
    return localStorage.getItem(KEY) === "chat" ? "chat" : "inbox";
  } catch {
    return "inbox";
  }
}

export function setOpenOn(to: OpenOn): void {
  try {
    if (to === "chat") localStorage.setItem(KEY, "chat");
    else localStorage.removeItem(KEY);
  } catch {
    // Private mode: it holds for this page only.
  }
}

/** Where a fresh load of `hash` should go instead, or null to stay. Only the
 * bare address (a home-screen launch, a typed URL) moves: `#/` is the Inbox
 * itself, and a push's or a bookmark's address is where you asked to be. */
export function startHash(hash: string, to: OpenOn): string | null {
  return hash === "" && to === "chat" ? HASH.chat : null;
}

/** Once, before the first route: in place, so Back doesn't bounce to the Inbox. */
export function applyOpenOn(): void {
  const to = startHash(location.hash, openOn());
  if (to) history.replaceState(history.state, "", to);
}
