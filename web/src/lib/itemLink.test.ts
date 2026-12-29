import { describe, expect, it } from "vitest";
import type { Item } from "../proto";
import { findItem, itemAddress } from "./itemLink";
import { parseThing } from "./routes";

const item = (id: number, number: number, project: string | null) => ({ id, number, project }) as unknown as Item;
/** The item an address leads to, through the address itself. */
const lands = (address: string, items: Item[]) => {
  const t = parseThing(address);
  if (t?.page !== "item") return null;
  return (t.ref ? findItem(t.ref, items) : items.find((i) => i.id === t.id))?.id ?? null;
};

describe("an item's address (#725)", () => {
  const items = [item(483, 461, "/r/valkyrie"), item(461, 3, "/r/web"), item(7, 461, "/r/web"), item(8, 2, null), item(9, 5, "C:\\src\\my app@home")];

  it("has the number you see, after its repository's folder", () => {
    expect(itemAddress(items[0], items)).toBe("#/backlog/valkyrie/461");
    expect(itemAddress(items[0], items, "box", true)).toBe("#/backlog/valkyrie/461@box/edit");
    expect(itemAddress(items[3], items)).toBe("#/backlog/-/2");
    expect(itemAddress(items[4], items)).toBe("#/backlog/my%20app%40home/5");
  });

  it("leads back to the same item, whatever number others have", () => {
    for (const i of items) expect(lands(itemAddress(i, items), items)).toBe(i.id);
    expect(parseThing("#/backlog/valkyrie/461@box/edit")).toMatchObject({ page: "item", host: "box", edit: true, ref: { folder: "valkyrie", number: 461 } });
    expect(lands("#/backlog/483", items)).toBe(483);
    expect(lands("#/backlog/valkyrie/999", items)).toBeNull();
    expect(parseThing("#/backlog/%E0/3")).toBeNull();
  });

  it("adds the id where two repositories have the same folder name", () => {
    const twins = [item(1, 4, "/work/api"), item(2, 4, "/home/api")];
    expect(twins.map((i) => itemAddress(i, twins))).toEqual(["#/backlog/api/4~1", "#/backlog/api/4~2"]);
    for (const i of twins) expect(lands(itemAddress(i, twins), twins)).toBe(i.id);
    // From before the second one: the first was the only one it could mean.
    expect(lands("#/backlog/api/4", twins)).toBe(1);
  });

  it("keeps the id where the address would be an old page's, or there's no number", () => {
    const odd = [item(1, 4, "/r/order"), item(2, 6, "/r/features"), item(3, 0, "/r/api")];
    expect(odd.map((i) => itemAddress(i, odd))).toEqual(["#/backlog/1", "#/backlog/2", "#/backlog/3"]);
  });
});
