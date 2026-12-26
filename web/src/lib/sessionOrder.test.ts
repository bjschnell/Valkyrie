import { describe, expect, it } from "vitest";
import type { Pane } from "../proto";
import { moveTab, tabRows, tabsOf } from "./sessionOrder";

const list = (...ids: number[]) => ids.map((id) => ({ id }));
const ids = (tabs: { id: number }[][]) => tabs.map((t) => t.map((s) => s.id));
const leaf = (session: number): Pane => ({ t: "leaf", session });
const split = (a: Pane, b: Pane): Pane => ({ t: "split", axis: "rows", ratio: 500, a, b });
/** Sessions 2, 3 and 4 in one tab, as in the daemon's own test. */
const SPLIT = [split(leaf(2), split(leaf(3), leaf(4)))];

describe("tabsOf", () => {
  it("is a tab each without splits", () => expect(ids(tabsOf(list(1, 2), []))).toEqual([[1], [2]]));
  it("keeps a split's panes together, where its first one is", () => {
    expect(ids(tabsOf(list(1, 2, 3, 4, 5), SPLIT))).toEqual([[1], [2, 3, 4], [5]]);
    expect(ids(tabsOf(list(2, 1, 3, 4), SPLIT))).toEqual([[2, 3, 4], [1]]);
  });
  it("leaves out a pane that's no longer listed", () => expect(ids(tabsOf(list(1, 3), SPLIT))).toEqual([[1], [3]]));
});

describe("moveTab", () => {
  const move = (from: number[], id: number, over: number, layouts: Pane[] = []) => {
    const m = moveTab(list(...from), layouts, id, over);
    return m && [m.to, m.sessions.map((s) => s.id)];
  };
  it("goes up and down into the other's place", () => {
    expect(move([1, 2, 3], 3, 1)).toEqual([0, [3, 1, 2]]);
    expect(move([1, 2, 3], 1, 3)).toEqual([2, [2, 3, 1]]);
    expect(move([1, 2, 3], 1, 2)).toEqual([1, [2, 1, 3]]);
  });
  it("counts a split tab once, and moves it whole from any pane", () => {
    expect(move([1, 2, 3, 4, 5], 5, 1, SPLIT)).toEqual([0, [5, 1, 2, 3, 4]]);
    expect(move([1, 2, 3, 4, 5], 5, 3, SPLIT)).toEqual([1, [1, 5, 2, 3, 4]]);
    expect(move([1, 2, 3, 4, 5], 4, 5, SPLIT)).toEqual([2, [1, 5, 2, 3, 4]]);
  });
  it("is null when nothing would change", () => {
    expect(move([1, 2], 1, 1)).toBeNull();
    expect(move([1, 2, 3, 4], 2, 4, SPLIT)).toBeNull();
    expect(move([1, 2], 9, 1)).toBeNull();
    expect(move([1, 2], 1, 9)).toBeNull();
  });
});

describe("tabRows", () => {
  const rows = (from: number[], hidden: number[] = []) => tabRows(list(...from), SPLIT, (s) => !hidden.includes(s.id), (id) => `${id}@box`);
  it("names each tab by its first row and its last", () => {
    expect(rows([1, 2, 3, 4])).toEqual([
      { id: "1@box", last: "1@box", keys: ["1@box"] },
      { id: "2@box", last: "4@box", keys: ["2@box", "3@box", "4@box"] },
    ]);
  });
  it("has no row for what the list leaves out, as a chat", () => expect(rows([1, 5, 2], [5]).map((r) => r.id)).toEqual(["1@box", "2@box"]));
  it("is empty with nowhere to go", () => expect(rows([2, 3, 4])).toEqual([]));
});
