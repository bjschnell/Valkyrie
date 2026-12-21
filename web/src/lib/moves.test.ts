import { describe, expect, it } from "vitest";
import type { SessionInfo } from "../proto";
import { chatRows } from "./chats";
import { isMoveBrief, moveLine, movedFrom, movesOf } from "./moves";

const s = (id: number, over: Partial<SessionInfo> = {}) =>
  ({ id, name: `s${id}`, exited: null, created_unix: 0, status: { state: "idle", since_ms: 0 }, ...over }) as SessionInfo;

describe("moves", () => {
  const chat = s(3, { kind: "chat", name: "trip plans", moved_to: [{ session: 9, cwd: "/h/repos/valkyrie" }] });
  const work = s(9, { origin: { session: 3, kind: "chat", name: "trip plans" } });

  it("links both ends only while each names the other", () => {
    expect(movedFrom(work, [chat, work])).toEqual({ name: "trip plans", chat: 3 });
    // After a restart gave id 3 to a chat that never moved here: the name, no link.
    const other = s(3, { kind: "chat" });
    expect(movedFrom(work, [other, work])).toEqual({ name: "trip plans", chat: null });
    expect(movedFrom(s(4), [chat])).toBeNull();
    expect(movesOf(chat, [chat, work])).toEqual([{ session: 9, cwd: "/h/repos/valkyrie", live: true }]);
    expect(movesOf(chat, [chat, s(9)])[0].live).toBe(false);
  });

  it("marks the chat and its row with where it went", () => {
    expect(moveLine(chat.moved_to![0])).toBe("Moved to valkyrie · session 9");
    expect(chatRows([chat], [])[0].line).toBe("Moved to valkyrie · session 9");
  });

  it("knows a moved session's first message", () => {
    expect(isMoveBrief("Moved from chat 'trip plans': read the brief in /x and carry on from there.")).toBe(true);
    expect(isMoveBrief("Moved the file")).toBe(false);
  });
});
