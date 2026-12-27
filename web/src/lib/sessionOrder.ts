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

/** One tab's rows on screen: named by its first, and drawn down to the last of what
 * it started. */
export interface TabRows {
  id: string;
  last: string;
  keys: string[];
}

/** A tab's place on Home: how many tabs it's under, and which one. */
export interface Nested<S> {
  tab: S[];
  depth: number;
  under: Nested<S> | null;
}

/** How many levels a row steps in at most. */
export const MAX_INDENT = 2;

/** `tabs` as Home draws them (#668): each followed by those its sessions' agents
 * started, which keep their order. One whose starter isn't in the list stands on its
 * own. `nest` in crates/valkyrie-proto/src/nest.rs, for the TUI, is the same. */
export function nest<S extends Pick<SessionInfo, "id" | "started_by">>(tabs: S[][]): Nested<S>[] {
  const starter = new Map(
    tabs.map((tab) => {
      const by = tab[0].started_by;
      const up = by == null ? undefined : tabs.find((t) => t.some((s) => s.id === by));
      return [tab, up === tab ? undefined : up];
    }),
  );
  const out: Nested<S>[] = [];
  const placed = new Set<S[]>();
  const place = (tab: S[], under: Nested<S> | null) => {
    if (placed.has(tab)) return;
    placed.add(tab);
    const at = { tab, depth: under ? under.depth + 1 : 0, under };
    out.push(at);
    for (const t of tabs) if (starter.get(t) === tab) place(t, at);
  };
  for (const tab of tabs) if (!starter.get(tab)) place(tab, null);
  // What panes moved between tabs left under each other.
  for (const tab of tabs) place(tab, null);
  return out;
}

/** The listed sessions, by tab, as Home draws them. */
export const nested = <S extends Pick<SessionInfo, "id" | "started_by">>(sessions: S[], layouts: Pane[], keep: (s: S) => boolean): Nested<S>[] =>
  nest(
    tabsOf(sessions, layouts)
      .map((tab) => tab.filter(keep))
      .filter((tab) => tab.length > 0),
  );

/** Where a row can be moved: the tabs beside it, none for a lone one, and the ids of
 * its own tab and the ones that's under, which it's lifted with. */
export interface RowMoves {
  id: string;
  among: TabRows[];
  lifted: string[];
}

/** Every row's moves, by `key`. A tab goes among those the same agent started, or
 * those nobody's agent did, with what it started. Sessions `keep` leaves out have no
 * row, but keep their place in the order. */
export function rowMoves<S extends Pick<SessionInfo, "id" | "started_by">>(
  sessions: S[],
  layouts: Pane[],
  keep: (s: S) => boolean,
  key: (id: SessionId) => string,
): Map<string, RowMoves> {
  const all = nested(sessions, layouts, keep);
  const id = (n: Nested<S>) => key(n.tab[0].id);
  const last = (n: Nested<S>) => {
    let end = all.indexOf(n);
    while (all[end + 1]?.depth > n.depth) end++;
    return key(all[end].tab[all[end].tab.length - 1].id);
  };
  const groups = new Map<Nested<S> | null, TabRows[]>();
  for (const n of all) {
    const rows = { id: id(n), last: last(n), keys: n.tab.map((s) => key(s.id)) };
    groups.set(n.under, [...(groups.get(n.under) ?? []), rows]);
  }
  return new Map(
    all.flatMap((n) => {
      const beside = groups.get(n.under)!;
      const lifted: string[] = [];
      for (let at: Nested<S> | null = n; at; at = at.under) lifted.push(id(at));
      const moves = { id: id(n), among: beside.length > 1 ? beside : [], lifted };
      return n.tab.map((s) => [key(s.id), moves] as const);
    }),
  );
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
