// Moving a chat to a project (#497): the chat goes on, and a session in the
// repo starts on its summary. Both ends show the link, while each names the
// other: after a restart an id may belong to another session, and a link only
// one end draws would point at it.

import type { Moved, SessionInfo } from "../proto";
import { base } from "./backlog";

/** How the first message of a session moved from a chat starts (the daemon's
 * `handoff::MOVED_FROM`). */
export const MOVED_FROM = "Moved from chat";

/** The chat `info` was moved out of: its name, and its session while that chat
 * still names this one among its moves. */
export function movedFrom(info: SessionInfo, sessions: SessionInfo[]): { name: string; chat: number | null } | null {
  const o = info.origin;
  if (!o || o.kind !== "chat") return null;
  const chat = sessions.find((s) => s.id === o.session && s.kind === "chat" && (s.moved_to ?? []).some((m) => m.session === info.id));
  return { name: o.name || "a chat", chat: chat ? chat.id : null };
}

/** A chat's moves, newest first, each with whether its session is still the
 * one that came from this chat. */
export function movesOf(chat: SessionInfo, sessions: SessionInfo[]): (Moved & { live: boolean })[] {
  return [...(chat.moved_to ?? [])].reverse().map((m) => ({
    ...m,
    live: sessions.some((s) => s.id === m.session && s.origin?.session === chat.id && s.exited === null),
  }));
}

/** "Moved to valkyrie · session 14". */
export const moveLine = (m: Moved) => `Moved to ${base(m.cwd)} · session ${m.session}`;

/** Whether a user message is a moved session's first: the brief's pointer. */
export const isMoveBrief = (text: string) => text.startsWith(`${MOVED_FROM} '`);
