import type { SessionInfo } from "../proto";

/** The sessions you watch (#378), in the order you started watching them. */
export function onWatch(sessions: SessionInfo[]): SessionInfo[] {
  return sessions
    .filter((s) => s.board != null)
    .sort((a, b) => (a.board ?? 0) - (b.board ?? 0) || a.id - b.id);
}
