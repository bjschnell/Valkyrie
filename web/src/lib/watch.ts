import type { SessionInfo } from "../proto";
import { HOME } from "./fleet";

/** What Watch shows at once, across every host: a screen budget (#507). Each
 * daemon holds its own four too. */
export const WATCH_MAX = 4;

/** A watched session and the host it's on. */
export interface Watched {
  s: SessionInfo;
  host: string;
}

/** The sessions you watch (#378), in the order you started watching them. */
export function onWatch(sessions: SessionInfo[]): SessionInfo[] {
  return sessions
    .filter((s) => s.board != null)
    .sort((a, b) => (a.board ?? 0) - (b.board ?? 0) || a.id - b.id);
}

/** The sessions you watch on home and every connected host (#507), in the
 * order they went on. Each host has its own board, so the merge can hold more
 * than `WATCH_MAX`: a TUI on another host watches on its own. */
export function watchedAll(home: SessionInfo[], far: { name: string; sessions: SessionInfo[] }[]): Watched[] {
  const all: Watched[] = [
    ...onWatch(home).map((s) => ({ s, host: HOME })),
    ...far.flatMap(({ name, sessions }) => onWatch(sessions).map((s) => ({ s, host: name }))),
  ];
  return all.sort((a, b) => (a.s.board ?? 0) - (b.s.board ?? 0) || a.host.localeCompare(b.host) || a.s.id - b.s.id);
}

/** What Watch shows as tiles, and the rest it lists under them. */
export function watchSplit(all: Watched[]): { tiles: Watched[]; more: Watched[] } {
  return { tiles: all.slice(0, WATCH_MAX), more: all.slice(WATCH_MAX) };
}

/** Why one more can't go on Watch, or null when it can. */
export function watchFull(watched: number): string | null {
  return watched >= WATCH_MAX ? `Watch holds ${WATCH_MAX} sessions across your hosts: stop watching one first` : null;
}
