import { describe, expect, it } from "vitest";
import cases from "../../../crates/valkyrie-proto/tests/fixtures/backlog-place.json";
import { byGroup, order, splitNext, tree, waitingOn } from "./backlog";
import { dropAt, movable, placed } from "./place";
import type { Item, PlaceAt, Priority } from "../proto";

const item = (id: number, priority: Priority = "p2", over: Partial<Item> = {}): Item =>
  ({ id, number: id, title: "t", body: "", kind: "bug", status: "open", by: "human", boot: 7, created: 0, updated: 0, priority, ...over }) as Item;

const ids = (items: Item[]) => [...items].sort(order(items)).map((i) => i.id);

const go = (items: Item[], id: number, to: PlaceAt): Item[] => {
  const places = new Map(placed(items, id, to)!);
  return items.map((i) => (places.has(i.id) ? { ...i, place: places.get(i.id) } : i));
};

describe("placed", () => {
  type Step = { add: [number, Priority] } | { id: number; to: PlaceAt };
  for (const c of cases as unknown as { name: string; items: [number, Priority][]; steps: Step[]; order: number[] }[]) {
    it(c.name, () => {
      let items = c.items.map(([id, p]) => item(id, p));
      for (const s of c.steps) items = "add" in s ? [...items, item(...s.add)] : go(items, s.id, s.to);
      expect(ids(items)).toEqual(c.order);
    });
  }

  it("never runs out of room in one gap", () => {
    let items = Array.from({ length: 60 }, (_, i) => item(i + 1));
    for (let id = 3; id <= 60; id++) items = go(items, id, { at: "before", id: 2 });
    expect(ids(items)).toEqual([1, ...Array.from({ length: 58 }, (_, i) => i + 3), 2]);
    expect(items[0].place).toBeUndefined();
    expect(items[1].place).toBeUndefined();
  });

  it("is null beside an item that's gone", () => {
    expect(placed([item(1)], 1, { at: "before", id: 9 })).toBeNull();
  });
});

/** The board's Up next rows of `shown`, and the first ready item. */
const next = (shown: Item[], all: Item[]) => {
  const { ready, waiting } = splitNext(byGroup(shown, [], 7, all).groups.next, all);
  return { rows: [...tree(ready), ...tree(waiting)], top: tree(ready)[0]?.item.id };
};
const rowIds = (shown: Item[], all = shown) => next(shown, all).rows.map((r) => r.item.id);

/** Drops `id` as the `to`th row it can move among, with only `shows` on the board. */
const drop = (all: Item[], id: number, to: number, shows: (i: Item) => boolean = () => true) => {
  const among = movable(next(all.filter(shows), all).rows, id, (i) => waitingOn(i, all).length > 0);
  const at = dropAt(among, id, to, next(all, all).top);
  return { at, among: among.map((r) => r.id), after: at ? go(all, id, at) : all };
};

describe("a drop on the board", () => {
  it("leaves what a kind or repository filter hides where it was", () => {
    const hides: Partial<Item>[] = [{ kind: "chore" }, { project: "/r/other" }];
    for (const hidden of hides) {
      const shows = (i: Item) => i.kind === "bug" && i.project !== "/r/other";
      const all = [item(1, "p1", hidden), item(2, "p1"), item(3, "p2", hidden), item(4, "p2"), item(5, "p2", hidden), item(6, "p3"), item(7, "p3", hidden)];
      for (const [id, to] of [[6, 0], [6, 1], [2, 1], [2, 2], [4, 0], [4, 2]]) {
        const { after } = drop(all, id, to, shows);
        const was = ids(all).filter((i) => i !== id);
        expect(ids(after).filter((i) => i !== id)).toEqual(was);
        // And what shows is in the order it was dropped in.
        const want = rowIds(all.filter(shows), all).filter((i) => i !== id);
        want.splice(to, 0, id);
        expect(rowIds(after.filter(shows), after)).toEqual(want);
      }
    }
  });

  it("is the very top only above the first item with nothing hidden", () => {
    const all = [item(1, "p0", { kind: "chore" }), item(2), item(3)];
    expect(drop(all, 3, 0).at).toEqual({ at: "top" });
    expect(drop(all, 3, 0, (i) => i.kind === "bug").at).toEqual({ at: "before", id: 2 });
  });

  it("stays among the ready or the waiting ones, and a piece among its siblings", () => {
    const all = [item(1), item(2), item(3, "p2", { blocked_by: [1] }), item(4, "p2", { blocked_by: [1] }), item(5, "p2", { parent: 2 }), item(6, "p2", { parent: 2 })];
    expect(rowIds(all)).toEqual([1, 2, 5, 6, 3, 4]);
    expect(drop(all, 2, 0).among).toEqual([1, 2]);
    expect(rowIds(drop(all, 2, 0).after)).toEqual([2, 5, 6, 1, 3, 4]);
    expect(rowIds(drop(all, 1, 1).after)).toEqual([2, 5, 6, 1, 3, 4]);
    expect(rowIds(drop(all, 6, 0).after)).toEqual([1, 2, 6, 5, 3, 4]);
    // The first of the waiting ones isn't the top of everything.
    expect(drop(all, 4, 0)).toMatchObject({ among: [3, 4], at: { at: "before", id: 3 } });
  });

  it("back where it was is no move, and a done item has nowhere to go", () => {
    const all = [item(1), item(2)];
    expect(drop(all, 1, 0).at).toBeNull();
    expect(movable([{ item: item(3), lane: "done", depth: 0 }], 3, () => false)).toEqual([]);
  });
});
