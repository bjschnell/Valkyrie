// Moving a session among the others (#638). The daemon keeps one order for every
// client, and counts it in tabs: a split tab's panes move together. This is its
// `Registry::tabs` and `move_session` (crates/valkyrie-daemon/src/lib.rs), to show
// a move before it answers.

import type { Pane, SessionId, SessionInfo } from "../proto";

const panes = (p: Pane): SessionId[] => (p.t === "leaf" ? [p.session] : [...panes(p.a), ...panes(p.b)]);

/** `sessions` by tab, in tab order: a tab is where its first pane is. */
export function tabsOf<S extends Pick<SessionInfo, "id">>(sessions: S[], layouts: Pane[]): S[][] {
  const splits = layouts.map((l) => new Set(panes(l)));
  const seen = new Set<SessionId>();
  return sessions.flatMap((s) => {
    if (seen.has(s.id)) return [];
    const split = splits.find((ids) => ids.has(s.id));
    const tab = split ? sessions.filter((o) => split.has(o.id)) : [s];
    for (const o of tab) seen.add(o.id);
    return [tab];
  });
}

/** One tab's rows on screen: named by its first, and drawn down to its last. */
export interface TabRows {
  id: string;
  last: string;
  keys: string[];
}

/** The tabs a session can be moved among, as rows named by `key`. Sessions `keep`
 * leaves out have no row, but keep their place in the order. None for a lone tab. */
export function tabRows<S extends Pick<SessionInfo, "id">>(
  sessions: S[],
  layouts: Pane[],
  keep: (s: S) => boolean,
  key: (id: SessionId) => string,
): TabRows[] {
  const rows = tabsOf(sessions, layouts)
    .map((tab) => tab.filter(keep).map((s) => key(s.id)))
    .filter((keys) => keys.length > 0)
    .map((keys) => ({ id: keys[0], last: keys[keys.length - 1], keys }));
  return rows.length > 1 ? rows : [];
}

/** Puts `id`'s tab in the place of `over`'s, which shifts towards where it was: the
 * tab number to ask the daemon for, and the list as it will be. Null when that
 * changes nothing or either has gone. */
export function moveTab<S extends Pick<SessionInfo, "id">>(
  sessions: S[],
  layouts: Pane[],
  id: SessionId,
  over: SessionId,
): { to: number; sessions: S[] } | null {
  const tabs = tabsOf(sessions, layouts);
  const at = (one: SessionId) => tabs.findIndex((tab) => tab.some((s) => s.id === one));
  const [from, to] = [at(id), at(over)];
  if (from < 0 || to < 0 || from === to) return null;
  tabs.splice(to, 0, ...tabs.splice(from, 1));
  return { to, sessions: tabs.flat() };
}
