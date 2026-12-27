import { describe, expect, it } from "vitest";
import type { Pane } from "../proto";
import { moveTab, nested, rowMoves, tabsOf } from "./sessionOrder";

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

/** Sessions by id, those in `by` started by the one it names. */
const started = (order: number[], by: Record<number, number>) => order.map((id) => ({ id, started_by: by[id] }));

describe("nested", () => {
  const drawn = (order: number[], by: Record<number, number>, layouts: Pane[] = [], hidden: number[] = []) =>
    nested(started(order, by), layouts, (s) => !hidden.includes(s.id)).map((n) => [n.tab.map((s) => s.id).join("+"), n.depth]);
  it("puts what an agent started under it, in tab order", () => {
    expect(drawn([1, 2, 4, 3, 5], { 4: 1, 3: 1, 5: 4 })).toEqual([["1", 0], ["4", 1], ["5", 2], ["3", 1], ["2", 0]]);
  });
  it("leaves one whose starter is gone or has no row on its own", () => {
    expect(drawn([1, 3], { 3: 2 })).toEqual([["1", 0], ["3", 0]]);
    expect(drawn([1, 3], { 3: 1 }, [], [1])).toEqual([["3", 0]]);
  });
  it("goes by a split tab's first pane, and not under itself", () => {
    expect(drawn([2, 3, 4, 5, 6], { 3: 2, 5: 4, 4: 6 }, SPLIT)).toEqual([["2+3+4", 0], ["5", 1], ["6", 0]]);
  });
  it("still draws tabs that are under each other", () => {
    expect(drawn([5, 4, 3, 6], { 5: 3, 3: 4 }, [split(leaf(5), leaf(4))])).toEqual([["6", 0], ["5+4", 0], ["3", 1]]);
  });
});

describe("rowMoves", () => {
  const moves = (order: number[], by: Record<number, number> = {}, hidden: number[] = []) => {
    const all = rowMoves(started(order, by), SPLIT, (s) => !hidden.includes(s.id), (id) => `${id}@box`);
    return (id: number) => all.get(`${id}@box`);
  };
  it("names each tab by its first row and its last", () => {
    const at = moves([1, 2, 3, 4]);
    expect(at(1)!.among).toEqual([
      { id: "1@box", last: "1@box", keys: ["1@box"] },
      { id: "2@box", last: "4@box", keys: ["2@box", "3@box", "4@box"] },
    ]);
    expect(at(4)).toEqual({ id: "2@box", among: at(1)!.among, lifted: ["2@box"] });
  });
  it("has no row for what the list leaves out, as a chat", () => {
    const at = moves([1, 5, 2], {}, [5]);
    expect(at(1)!.among.map((r) => r.id)).toEqual(["1@box", "2@box"]);
    expect(at(5)).toBeUndefined();
  });
  it("is empty with nowhere to go", () => expect(moves([2, 3, 4])(2)!.among).toEqual([]));
  it("moves one an agent started among its others, and an agent's with what it started", () => {
    const at = moves([1, 6, 7, 8, 9], { 7: 1, 8: 1, 9: 8 });
    expect(at(7)!.among.map((r) => [r.id, r.last])).toEqual([["7@box", "7@box"], ["8@box", "9@box"]]);
    expect(at(1)!.among.map((r) => [r.id, r.last])).toEqual([["1@box", "9@box"], ["6@box", "6@box"]]);
    expect(at(9)).toEqual({ id: "9@box", among: [], lifted: ["9@box", "8@box", "1@box"] });
  });
});
