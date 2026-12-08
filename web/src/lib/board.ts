import type { SessionInfo } from "../proto";

/** The sessions on the board (#378), in the order they went on. */
export function onBoard(sessions: SessionInfo[]): SessionInfo[] {
  return sessions
    .filter((s) => s.board != null)
    .sort((a, b) => (a.board ?? 0) - (b.board ?? 0) || a.id - b.id);
}
