import { describe, expect, it } from "vitest";
import cases from "../../../crates/valkyrie-proto/tests/fixtures/needing.json";
import { attention } from "./attention";
import { atWork, needing, nobody, onHome, step } from "./needing";
import type { Move, QueueItem, SessionInfo } from "../proto";

interface Case {
  name: string;
  sessions: { id: number; stand: string; since?: number; exited?: boolean }[];
  rows: { session?: number; of?: number[]; since: number; holds?: number; far?: boolean }[];
  kept?: number[];
  want: number[];
}

const session = (id: number, stand?: string, more: object = {}) =>
  ({ id, name: `s${id}`, exited: null, stand, status: { state: "idle", since_ms: 0 }, ...more }) as unknown as SessionInfo;
const none = { queue: [], proposals: [], launches: [], items: [] };

/** A case's rows as Needs you has them, one host's. */
const waits = (rows: Case["rows"]) => ({
  ...none,
  queue: rows.filter((r) => r.session).map((r) => ({ session: r.session, holds: r.holds, status: { state: "needs_input", since_ms: r.since } }) as unknown as QueueItem),
  moves: rows.filter((r) => r.of).map((r, i) => ({ kind: "merge", text: `m${i}`, what: "", door: { to: "pr", url: "u" }, from: [], sessions: r.of, holds: r.holds, last_ms: r.since }) as Move),
});

describe("who needs you", () => {
  it.each(cases as Case[])("$name", ({ sessions, rows, kept, want }) => {
    const list = attention({ ...waits(rows.filter((r) => !r.far)), far: [{ host: "box", ...waits(rows.filter((r) => r.far)) }] });
    const all = sessions.map((s) => session(s.id, s.stand, { exited: s.exited ? 0 : null, status: { state: "idle", since_ms: s.since ?? 0 } }));
    expect(needing(list, all, kept)).toEqual(want);
  });
});

describe("a run", () => {
  it("shows each once, then ends, and starts over with those skipped", () => {
    const a = step(null, null, [3, 1]);
    expect(a).toEqual({ to: "session", run: { at: 3, shown: [3] } });
    const b = step(a.to === "session" ? a.run : null, 3, [3, 1]);
    expect(b).toEqual({ to: "session", run: { at: 1, shown: [3, 1] } });
    const run = b.to === "session" ? b.run : null;
    // One answered since, one new.
    expect(step(run, 1, [3, 5])).toEqual({ to: "session", run: { at: 5, shown: [3, 1, 5] } });
    expect(step(run, 1, [3])).toEqual({ to: "end", shown: [3, 1] });
    expect(step(null, null, [3])).toEqual({ to: "session", run: { at: 3, shown: [3] } });
  });

  it("starts anew from a session you opened yourself", () => {
    expect(step({ at: 1, shown: [3, 1] }, 9, [3, 1])).toEqual({ to: "session", run: { at: 3, shown: [9, 3] } });
  });

  it("with nobody to go to leaves you where you are", () => {
    expect(step(null, 4, [])).toEqual({ to: "nowhere", here: false });
    expect(step(null, 4, [4])).toEqual({ to: "nowhere", here: true });
    expect(nobody(true, 0)).toBe("No other agent needs you");
    expect(nobody(false, 2)).toBe("No agent needs you · 2 still working");
  });
});

it("counts what waits apart from the agents, and who works", () => {
  const list = attention({ ...waits([{ session: 1, since: 1 }, { of: [2], since: 2 }, { of: [3], since: 3 }]), far: [{ host: "box", ...waits([{ session: 1, since: 1 }]) }] });
  expect(onHome(list, [1, 2])).toBe(2);
  const all = [session(1, "working"), session(2, "waiting"), session(3, undefined, { status: { state: "working" } }), session(4, "working", { kind: "chat" }), session(5, "working", { exited: 0 })];
  expect(atWork(all).map((s) => s.id)).toEqual([1, 3]);
});
