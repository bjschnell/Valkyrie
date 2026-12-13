// Opening a session to answer it (backlog #358): a line of the away digest opens
// its session with the reply box focused, so reading and acting are one motion.
// The session view takes the ask once, when it shows that session.

let pending: number | null = null;

/** Opens session `id` with its reply box focused. */
export function openToReply(id: number): void {
  pending = id;
  location.hash = `#/s/${id}`;
}

/** Whether session `id` was opened to reply to; asking again says no. */
export function takeReply(id: number): boolean {
  if (pending !== id) return false;
  pending = null;
  return true;
}
