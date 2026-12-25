import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import type { Item } from "../proto";
import { finds, landing, named, namedFirst } from "./backlogSearch";

// The TUI runs the same cases (backlog.rs).
const { items, cases } = JSON.parse(
  readFileSync(new URL("../../../crates/valkyrie-tui/tests/fixtures/backlog-search.json", import.meta.url), "utf8"),
) as { items: Item[]; cases: { query: string; finds: number[]; named: number[] }[] };

describe("a backlog search", () => {
  it.each(cases)("“$query” finds what the TUI's does", (c) => {
    expect(items.filter((i) => finds(c.query, i)).map((i) => i.id)).toEqual(c.finds);
    expect(items.filter((i) => named(c.query, i)).map((i) => i.id)).toEqual(c.named);
  });
});

const row = (number: number, depth = 0) => ({ item: { id: number, number, title: "", body: "", kind: "bug" } as Item, depth });
const numbers = (rows: { item: Item }[]) => rows.map((r) => r.item.number);

describe("namedFirst", () => {
  it("puts the named item first and leaves the rest in order", () => {
    expect(numbers(namedFirst([row(3), row(7), row(12), row(1)], "12"))).toEqual([12, 3, 7, 1]);
    expect(numbers(namedFirst([row(3), row(7)], "login"))).toEqual([3, 7]);
  });
  it("moves a piece along with the item it's under", () => {
    expect(numbers(namedFirst([row(3), row(7), row(8, 1), row(12, 1), row(1)], "#12"))).toEqual([7, 8, 12, 3, 1]);
  });
});

describe("landing", () => {
  it("is the named item, else the first found, else nowhere", () => {
    expect(landing([[row(3)], [], [row(7), row(12)]], "12")).toEqual([2, 1]);
    expect(landing([[], [row(3)]], "login")).toEqual([1, 0]);
    expect(landing([[], []], "login")).toBeNull();
  });
});
