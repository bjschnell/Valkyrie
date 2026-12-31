import { describe, expect, it } from "vitest";
import cases from "../../../crates/valkyrie-proto/tests/fixtures/stands.json";
import { flow, STAGES, type FlowState, type Seen } from "./flow";
import { lit, standing, type Look } from "./stand";
import { onItem, tiles } from "./tiles";
import type { AgentState, Item, SessionInfo, Stand, WatchedPr } from "../proto";

interface Case {
  name: string;
  items: ({ id: number; sessions: number[] } & Partial<Item>)[];
  sessions: { id: number; state: AgentState; since?: number; input?: number; work?: object; wrap?: object }[];
  prs?: WatchedPr[];
  flags?: Record<string, string>;
  want: { session: number; stand: Stand; dot: string; word: string; row?: [number, string | null] | null }[];
}

const DOT: Record<string, Look> = { needs: "needs_input", blocked: "blocked", stopped: "stopped", done: "review_ready", quiet: "idle" };
const TILE: Partial<Record<Stand, FlowState>> = { needs_you: "needs", blocked: "blocked", stopped: "stopped", waiting: "waiting", paused: "waiting", working: "working", resting: "review", done: "done" };

// The cases the daemon and the TUI are tested on too (`tiles.rs`, `theme.rs`).
describe("whose move a session is", () => {
  for (const c of cases as unknown as Case[]) {
    it(c.name, () => {
      const items = c.items.map((i) => ({ number: i.id + 400, title: "t", body: "", kind: "feature", status: "open", priority: "p2", by: "human", boot: 7, project: "/w/a", created: 1, updated: 100, joined: i.sessions.map((s) => [s, 10]), ...i }) as Item);
      const sessions = c.sessions.map(({ id, state, since, input, work, wrap }) => ({ id, name: `s${id}`, command: ["claude"], cwd: "/w/a", pid: 1, created_unix: 0, last_input_ms: input ?? 0, title: null, clients: 0, exited: null, work, wrap, status: { agent: "claude", state, ask: null, summary: null, since_ms: since ?? 60_000, seq: 0, seen: false, hooked: true } }) as unknown as SessionInfo);
      const flags = new Map(Object.entries(c.flags ?? {}).map(([id, why]) => [Number(id), why]));
      const seen: Seen = { items, sessions, boot: 7, flags, prs: c.prs ?? [], now: 600_000 };
      const drawn = tiles(seen, flow(seen)).flatMap((g) => g.tiles);
      for (const w of c.want) {
        const s = { ...sessions.find((s) => s.id === w.session)!, stand: w.stand };
        // Flow's own tile, worked out here, has the state the daemon gives the dot. One
        // merged that its agent went on from is the exception: the tile is the item's.
        const states = drawn.filter((t) => t.session?.id === s.id).map((t) => t.state);
        if (!(s.status.state === "working" && s.work?.stage === "merged")) expect(states).toContain(TILE[w.stand]);
        const { look, word } = standing(s);
        expect([look, word]).toEqual([w.dot === "working" ? (w.stand === "paused" ? "paused" : "working") : DOT[w.dot], w.word]);
        expect(lit(s, false)).toBe(w.stand === "needs_you");
        // What Home's row says of its item (#751): `[401, "Design"]`.
        if (w.row === undefined) continue;
        const on = onItem(s, seen);
        expect(on && [on.item.number, on.stage === null ? null : STAGES[on.stage]]).toEqual(w.row);
      }
    });
  }

  it("is the state alone without the daemon's word: a chat, or an older daemon", () => {
    const s = { exited: null, status: { state: "review_ready" } } as unknown as SessionInfo;
    expect(standing(s)).toEqual({ look: "review_ready", word: "done" });
    expect(standing({ ...s, stand: "from_later" as Stand })).toEqual({ look: "review_ready", word: "done" });
    expect(lit(s, true)).toBe(true);
    expect(lit({ ...s, stand: "waiting" }, true)).toBe(false);
  });
});
