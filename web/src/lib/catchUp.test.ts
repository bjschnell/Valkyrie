import { describe, expect, it } from "vitest";
import cases from "../../../crates/valkyrie-proto/tests/fixtures/catchup.json";
import { catchUp, waits } from "./catchUp";
import type { Item, Move, SessionInfo } from "../proto";

interface Case {
  name: string;
  waits: boolean;
  on?: number;
  session: object;
  status?: object;
  items?: { id: number }[];
  moves?: object[];
  flag?: string;
  want: { so_far?: string; asks?: string; stopped?: string; frees?: string };
}

describe("a session's catch-up", () => {
  it.each(cases as Case[])("$name", ({ waits: waiting, on, session, status, items = [], moves = [], flag, want }) => {
    const s = { id: 1, exited: null, ...session, status: { state: "idle", ask: null, summary: null, ...status } } as unknown as SessionInfo;
    const all = items.map((i) => ({ number: i.id, status: "open", project: "/app", ...i }) as unknown as Item);
    expect(waits(s)).toBe(waiting);
    const got = catchUp(s, all.find((i) => i.id === on) ?? null, all, moves as Move[], flag);
    expect(got).toEqual({ soFar: want.so_far ?? null, asks: want.asks ?? null, stopped: want.stopped ?? null, frees: want.frees ?? null });
  });
});
