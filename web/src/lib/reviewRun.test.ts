import { describe, expect, it } from "vitest";
import type { Move, WatchedPr } from "../proto";
import { ordinal, prLabel, runQueue, runSummary } from "./reviewRun";

const url = (n: number) => `https://github.com/o/r/pull/${n}`;
const merge = (n: number): Move => ({
  kind: "merge",
  text: `merge PR #${n}`,
  what: `pr ${n}`,
  door: { to: "pr", url: url(n) },
  from: ["k"],
  last_ms: 1,
});
const watched = (n: number, order?: number): WatchedPr => ({
  url: url(n),
  project: "/r",
  state: "green",
  detail: "",
  read_at: 1,
  order,
});

describe("runQueue", () => {
  it("puts the merge moves in merge order, unplaced last, others left out", () => {
    const approve: Move = { ...merge(9), kind: "approve", door: { to: "doc", id: 3 } };
    const got = runQueue([merge(3), approve, merge(1), merge(2), merge(1)], [watched(1, 2), watched(2, 1)]);
    expect(got).toEqual([url(2), url(1), url(3)]);
  });
});

describe("labels", () => {
  it("reads a PR number and an order", () => {
    expect(prLabel(url(41))).toBe("PR #41");
    expect(prLabel("x")).toBe("x");
    expect(ordinal(1)).toBe("first");
    expect(ordinal(5)).toBe("5th");
  });
  it("sums up a run", () => {
    expect(runSummary(0, 0)).toBe("Review run over");
    expect(runSummary(2, 1)).toBe("Review run over: merged 2, skipped 1");
  });
});
