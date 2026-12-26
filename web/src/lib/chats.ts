// Chats (#452): sessions started from the Chat section, in the home folder on
// the default agent and model. The section lists the live ones and the past
// ones (their history says chat), newest first, grouped by day. A chat with a reply you
// haven't opened is unread (bold). A chat never waits on you but for a
// question, which the Inbox's Needs you carries.

import type { ChatSettings, Moved, PastSession, SearchHit, SessionInfo } from "../proto";
import { HOME, sessionKey } from "./fleet";
import { moveLine } from "./moves";

/** A chat as its list draws it: live (a session) or past (a history entry). */
export interface ChatRow {
  /** `s<id>` for a live one, `p<key>` for a past one, `@box` after either on
   * another host. */
  key: string;
  /** The machine it runs on (#530). */
  host: string;
  title: string;
  /** The last thing said, or what it was about. */
  line: string;
  /** Last activity, ms since the epoch. */
  at: number;
  unread: boolean;
  /** The live session, if it's running. */
  session: SessionInfo | null;
  /** The past session's key, to read it and resume it on a reply. */
  past: string | null;
  /** Valkyrie ended it after it idled (#498): a reply brings it back. */
  idled: boolean;
  /** Why it can't come back, such as another account in the settings. */
  cannot: string | null;
  /** An ended chat's moves out, oldest first (#505): its read view shows them (#511). */
  moved: Moved[];
}

export type ChatGroup = "Today" | "Yesterday" | "This week" | "Older";

/** Whether a session is a chat: started as one. */
export function isChat(s: Pick<SessionInfo, "kind">): boolean {
  return s.kind === "chat";
}

/** A live chat has a reply you haven't opened: its turn ended unseen. */
export function unread(s: SessionInfo): boolean {
  return s.exited === null && !s.status.seen && s.status.state === "review_ready";
}

/** One host's chats, as `chatRows` takes them. */
export interface HostChats {
  host: string;
  sessions: SessionInfo[];
  past: PastSession[];
}

/** Every host's chats as one list, newest first (#530). */
export const allChatRows = (hosts: HostChats[]): ChatRow[] =>
  hosts.flatMap((h) => chatRows(h.sessions, h.past, h.host)).sort((a, b) => b.at - a.at);

/** One host's rows: live chats, then past ones in the folder that aren't
 * running, newest first. */
export function chatRows(sessions: SessionInfo[], past: PastSession[], host: string = HOME): ChatRow[] {
  const at = host === HOME ? "" : `@${host}`;
  // One that ended is a past chat now: its history row stands for it.
  const live = sessions.filter((s) => isChat(s) && s.exited === null);
  const liveIds = new Set(live.map((s) => s.id));
  const rows: ChatRow[] = live.map((s) => ({
    key: `s${sessionKey(s.id, host)}`,
    host,
    title: s.name || "New chat",
    // Moved to a project (#497): where it went says more than its last line.
    line: s.moved_to?.length ? moveLine(s.moved_to[s.moved_to.length - 1]) : (s.status.summary ?? ""),
    at: s.status.since_ms || s.created_unix * 1000,
    unread: unread(s),
    session: s,
    past: null,
    idled: false,
    cannot: null,
    moved: [],
  }));
  for (const p of past) {
    const e = p;
    if (!e.chat) continue;
    if (e.session != null && liveIds.has(e.session) && e.ended_ms == null) continue;
    rows.push({
      key: `p${e.key}${at}`,
      host,
      title: e.what || "Chat",
      // Moved to a project (#497), read back from its log (#505).
      line: e.moved_to?.length ? moveLine(e.moved_to[e.moved_to.length - 1]) : (e.summary ?? e.detail),
      at: e.last_ms,
      unread: !!e.unread,
      session: null,
      past: e.key,
      idled: !!e.idled,
      cannot: e.cannot ?? null,
      moved: e.moved_to ?? [],
    });
  }
  return rows.sort((a, b) => b.at - a.at);
}

/** The history key of chat session `s` once it has ended (#498), or null while
 * its row isn't in. A session carries no key, but a key ends in its session's id
 * (`<created ns>-<id>`). Ids are used again after a restart, so the folder and
 * the second it started have to match too. */
export function pastKeyOf(s: Pick<SessionInfo, "id" | "cwd" | "created_unix">, past: PastSession[]): string | null {
  const hit = past.find(
    (p) =>
      p.chat &&
      p.key.endsWith(`-${s.id}`) &&
      p.cwd === s.cwd &&
      Math.abs(Math.floor(p.started_ms / 1000) - s.created_unix) <= 1,
  );
  return hit?.key ?? null;
}

/** The live chat that past chat `key` still is (#530): a push names a chat by
 * its key, so it opens whether or not it has ended since. */
export function liveOf(key: string, sessions: SessionInfo[], past: PastSession[]): number | null {
  const p = past.find((x) => x.key === key);
  if (!p || p.session == null || p.ended_ms != null) return null;
  return sessions.some((s) => s.id === p.session && isChat(s) && s.exited === null) ? p.session : null;
}

/** Which day group a time falls in, from `now`'s local day. */
export function chatGroup(at: number, now: number): ChatGroup {
  const day = (t: number) => {
    const d = new Date(t);
    return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  };
  const days = Math.round((day(now) - day(at)) / 86_400_000);
  if (days <= 0) return "Today";
  if (days === 1) return "Yesterday";
  if (days < 7) return "This week";
  return "Older";
}

/** Rows under their day headings, in order; empty groups left out. */
export function groupChats(rows: ChatRow[], now: number): { group: ChatGroup; rows: ChatRow[] }[] {
  const out: { group: ChatGroup; rows: ChatRow[] }[] = [];
  for (const r of rows) {
    const g = chatGroup(r.at, now);
    const last = out[out.length - 1];
    if (last?.group === g) last.rows.push(r);
    else out.push({ group: g, rows: [r] });
  }
  return out;
}

/** Search hits that are chats, each with its host. */
export const chatHits = (hits: { hit: SearchHit; host: string }[]) => hits.filter(({ hit }) => hit.chat);

/** How the agent chip reads for a chat: `claude · sonnet`. */
export const chatRanLabel = (s: Pick<ChatSettings, "agent" | "model">, model?: string | null) => {
  const m = model ?? s.model;
  return m ? `${s.agent} · ${m}` : s.agent;
};
