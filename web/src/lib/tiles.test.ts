import { describe, expect, it } from "vitest";
import { flow, type Seen } from "./flow";
import { tileTally, tiles, tilesIn } from "./tiles";
import type { AgentState, Item, SessionInfo } from "../proto";

const item = (id: number, sessions: number[], over: Partial<Item> = {}): Item => ({
  id,
  number: id + 400,
  title: `item ${id}`,
  body: "",
  kind: "feature",
  status: "open",
  priority: "p2",
  by: "human",
  boot: 7,
  project: "/w/a",
  created: 1,
  updated: 100,
  sessions,
  joined: sessions.map((s) => [s, 10]),
  ...over,
});
/** Session `id`, in `state` since second 60. */
const session = (id: number, state: AgentState, over: Partial<SessionInfo> = {}): SessionInfo => ({
  id,
  name: `s${id}`,
  command: ["claude"],
  cwd: "/w/a",
  pid: 1,
  created_unix: 0,
  last_input_ms: 0,
  title: null,
  clients: 0,
  exited: null,
  status: { agent: "claude", state, ask: null, summary: null, since_ms: 60_000, seq: 0, seen: false, hooked: true },
  ...over,
});
const groups = (items: Item[], sessions: SessionInfo[]) => {
  const seen: Seen = { items, sessions, boot: 7, flags: new Map(), prs: [], now: 600_000 };
  return tiles(seen, flow(seen));
};
/** Each group: what it's under, then its tiles' items, sessions and states. */
const said = (items: Item[], sessions: SessionInfo[]) =>
  groups(items, sessions).map((g) => [
    typeof g.under === "string" ? g.under : g.under.id,
    g.tiles.map((t) => {
      expect(t.stage === null).toBe(!t.item || t.lead);
      return [t.item?.id ?? 0, t.session?.id ?? 0, t.state];
    }),
  ]);

// The same cases as `tiles.rs`: the two must agree.
describe("tiles", () => {
  it("puts what needs you first in its group, and its group among the first", () => {
    const items = [item(1, [9]), item(2, [8], { parent: 1 }), item(3, [7]), item(4, [6])];
    const live = [session(9, "working"), session(8, "working"), session(7, "working"), session(6, "interrupted"), session(5, "needs_input")];
    expect(said(items, live)).toEqual([
      ["alone", [[4, 6, "stopped"], [3, 7, "working"]]],
      ["none", [[0, 5, "needs"]]],
      [1, [[1, 9, "working"], [2, 8, "working"]]],
    ]);
  });

  it("keeps a finished item until its agent is prompted again", () => {
    const items = [item(1, [8], { status: "shipped" })];
    const at = (state: AgentState, since_ms: number, last_input_ms: number) => {
      const s = session(8, state, { last_input_ms });
      return said(items, [{ ...s, status: { ...s.status, since_ms } }]);
    };
    const rests = [["alone", [[1, 8, "done"]]]];
    expect(at("idle", 60_000, 0)).toEqual(rests);
    // Its last turn ended after the merge, with nothing typed since.
    expect(at("idle", 200_000, 0)).toEqual(rests);
    expect(at("idle", 200_000, 190_000)).toEqual([["none", [[0, 8, "review"]]]]);
    // What it needs is never behind a green tile, whenever it was typed into.
    expect(at("needs_input", 200_000, 0)).toEqual([["none", [[0, 8, "needs"]]]]);
    // Closed, nothing holds the tile.
    expect(said(items, [])).toEqual([]);
  });

  it("keeps a finished piece in its feature without the agent that went on", () => {
    const items = [item(1, []), item(2, [8], { parent: 1, status: "shipped" }), item(3, [7], { parent: 1 })];
    expect(said(items, [session(8, "working"), session(7, "working")])).toEqual([
      [1, [[3, 7, "working"], [2, 0, "done"]]],
      ["none", [[0, 8, "working"]]],
    ]);
  });

  it("has an agent on the item it took last, and a tile for each of two on one", () => {
    const items = [item(1, [8]), item(2, [8, 7], { joined: [[8, 50], [7, 60]] })];
    expect(said(items, [session(8, "working"), session(7, "needs_input")])).toEqual([
      ["alone", [[2, 7, "needs"], [1, 0, "review"], [2, 8, "working"]]],
    ]);
  });

  it("leaves out shells, chats and ended sessions", () => {
    const shell = session(1, "idle");
    shell.status = { ...shell.status, agent: "generic" };
    const chat = session(2, "working", { kind: "chat" });
    expect(said([], [shell, chat, session(3, "exited", { exited: 0 }), session(4, "working", { supervisor: true })])).toEqual([]);
  });

  it("counts the finished too", () => {
    const all = groups([item(1, [8], { status: "shipped" }), item(2, [7])], [session(8, "idle"), session(7, "working")]);
    expect(tileTally(all.flatMap((g) => g.tiles)).map((t) => t.text)).toEqual(["1 running", "1 done"]);
  });

  it("filters by repository, an agent on no item by its folder", () => {
    const items = [item(1, [9]), item(2, [8], { project: "/w/b" })];
    const loose = (id: number, cwd: string) => session(id, "working", { cwd });
    const all = groups(items, [session(9, "working"), session(8, "working"), loose(5, "/w/a-fix"), loose(6, "/w/b/src")]);
    const ids = (repo: string | null) => tilesIn(all, repo).flatMap((g) => g.tiles.map((t) => t.session?.id));
    expect(ids("/w/a")).toEqual([9, 5]);
    expect(ids("/w/b")).toEqual([8, 6]);
    expect(ids(null)).toHaveLength(4);
  });
});
