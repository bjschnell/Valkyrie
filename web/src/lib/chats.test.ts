import { describe, expect, it } from "vitest";
import type { PastSession, SearchHit, SessionInfo } from "../proto";
import { chatGroup, chatHits, chatRanLabel, allChatRows, chatRows, groupChats, liveOf, pastKeyOf, unread } from "./chats";

const NOW = new Date(2026, 11, 20, 15, 0).getTime();
const H = 3_600_000;

const live = (id: number, over: Partial<SessionInfo> = {}, status: Partial<SessionInfo["status"]> = {}) =>
  ({
    id,
    name: `chat ${id}`,
    kind: "chat",
    exited: null,
    created_unix: 0,
    status: { state: "review_ready", seen: false, since_ms: NOW - id * H, summary: "said hi", ...status },
    ...over,
  }) as SessionInfo;

const past = (key: string, over: Partial<PastSession> = {}) =>
  ({ key, chat: true, what: `about ${key}`, detail: "ended", last_ms: NOW - 30 * H, ended_ms: NOW - 30 * H, ...over }) as PastSession;

describe("chats", () => {
  it("lists live chats and past ones, newest first, leaving work out", () => {
    const rows = chatRows(
      [live(1), live(2, { kind: undefined }), live(3, {}, { seen: true })],
      [past("a"), past("b", { chat: false }), past("c", { session: 1, ended_ms: null })],
    );
    expect(rows.map((r) => r.key)).toEqual(["s1", "s3", "pa"]);
    expect(rows.map((r) => r.unread)).toEqual([true, false, false]);
    expect(rows[2].past).toBe("a");
  });

  it("lists an ended chat as its past row, keeping its unread mark (#498)", () => {
    const rows = chatRows(
      [live(1, { exited: 0 })],
      [past("a", { unread: true, idled: true }), past("b", { cannot: "it ran on account /k/p.env" })],
    );
    expect(rows.map((r) => r.key)).toEqual(["pa", "pb"]);
    expect(rows[0]).toMatchObject({ unread: true, idled: true, cannot: null });
    expect(rows[1]).toMatchObject({ unread: false, idled: false, cannot: "it ran on account /k/p.env" });
  });

  it("lists every host's chats together, each with its host (#530)", () => {
    const rows = allChatRows([
      { host: "", sessions: [live(2)], past: [past("a")] },
      { host: "box", sessions: [live(1), live(2)], past: [past("a", { last_ms: NOW - 90 * 60_000 })] },
    ]);
    expect(rows.map((r) => r.key)).toEqual(["s1@box", "pa@box", "s2", "s2@box", "pa"]);
    expect(rows.map((r) => r.host)).toEqual(["box", "box", "", "box", ""]);
  });

  it("says which live chat a key still is (#530)", () => {
    const list = [past("a", { session: 1, ended_ms: null }), past("b", { session: 2 }), past("c", { session: 9, ended_ms: null })];
    expect(liveOf("a", [live(1), live(2)], list)).toBe(1);
    expect(liveOf("b", [live(1), live(2)], list)).toBeNull();
    expect(liveOf("c", [live(1)], list)).toBeNull();
    expect(liveOf("a", [live(1, { exited: 0 })], list)).toBeNull();
  });

  it("finds an ended chat's key by its folder and start (#498)", () => {
    const s = { id: 4, cwd: "/h/assistant", created_unix: 1_000 };
    const list = [
      past("1000400000000-4", { chat: false, cwd: "/h/assistant", started_ms: 1_000_400 }),
      past("1000400000001-4", { cwd: "/h/other", started_ms: 1_000_400 }),
      past("1000400000002-4", { cwd: "/h/assistant", started_ms: 1_000_400 }),
    ];
    expect(pastKeyOf(s, list)).toBe("1000400000002-4");
    expect(pastKeyOf({ ...s, created_unix: 2_000 }, list)).toBeNull();
  });

  it("tells two chats started in the same second apart (#656)", () => {
    const s = { id: 4, cwd: "/h/assistant", created_unix: 1_000 };
    const other = past("1000400000000-14", { cwd: s.cwd, started_ms: 1_000_400 });
    const own = past("1000500000000-4", { cwd: s.cwd, started_ms: 1_000_500 });
    expect(pastKeyOf(s, [other, own])).toBe(own.key);
    // Its own row isn't in yet: the other's is not a stand-in.
    expect(pastKeyOf(s, [other])).toBeNull();
  });

  it("is unread only when its turn ended unseen and it's still running", () => {
    expect(unread(live(1))).toBe(true);
    expect(unread(live(1, {}, { state: "working" }))).toBe(false);
    expect(unread(live(1, { exited: 0 }))).toBe(false);
  });

  it("groups by local day", () => {
    expect(chatGroup(NOW - H, NOW)).toBe("Today");
    expect(chatGroup(NOW - 20 * H, NOW)).toBe("Yesterday");
    expect(chatGroup(NOW - 4 * 24 * H, NOW)).toBe("This week");
    expect(chatGroup(NOW - 9 * 24 * H, NOW)).toBe("Older");
    const groups = groupChats(chatRows([live(1), live(2)], [past("a")]), NOW);
    expect(groups.map((g) => [g.group, g.rows.length])).toEqual([
      ["Today", 2],
      ["Yesterday", 1],
    ]);
  });

  it("keeps the search hits that are chats", () => {
    const hits = [{ key: "a", chat: true }, { key: "b" }] as SearchHit[];
    expect(chatHits(hits.map((hit) => ({ hit, host: "" }))).map((h) => h.hit.key)).toEqual(["a"]);
  });

  it("labels the chip with this chat's model over the settings'", () => {
    const s = { agent: "claude", model: "sonnet" };
    expect(chatRanLabel(s)).toBe("claude · sonnet");
    expect(chatRanLabel(s, "haiku")).toBe("claude · haiku");
    expect(chatRanLabel({ agent: "pi", model: "" })).toBe("pi");
  });
});
