// Opening a session to answer it (backlog #358): a line of the away digest opens
// its session with the reply box focused, so reading and acting are one motion.
// The session view takes the ask once, when it shows that session.

import { HOME, sessionHash, sessionKey } from "./fleet";

let pending: string | null = null;

/** Opens session `id` on `host` with its reply box focused. */
export function openToReply(id: number, host: string = HOME): void {
  pending = sessionKey(id, host);
  location.hash = sessionHash(id, host);
}

/** Whether session `id` on `host` was opened to reply to; asking again says no. */
export function takeReply(id: number, host: string = HOME): boolean {
  if (pending !== sessionKey(id, host)) return false;
  pending = null;
  return true;
}
