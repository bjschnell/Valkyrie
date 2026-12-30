import { describe, expect, it } from "vitest";
import type { Item } from "../proto";
import { comesWith, draftParent, draftPieces, heldSays, refineError, thin, withPieces } from "./refine";

const item = (id: number, more: object = {}) => ({ id, number: id, title: "Saved carts", body: "", status: "open", ...more }) as unknown as Item;

// The cases of valkyrie-proto/src/refine.rs.
describe("refining an item", () => {
  it("is suggested only on a short, untouched item", () => {
    expect(thin(item(1))).toBe(true);
    for (const not of [{ body: "word ".repeat(25) }, { body: "Done when:\n- it saves" }, { intent: { why: "w" } }, { intent_draft: { why: "w" } }, { status: "proposed" }, { sessions: [3] }, { attachments: ["/a.png"] }, { refining: { session: 3 } }])
      expect(thin(item(1, not)), JSON.stringify(not)).toBe(false);
  });

  it("holds it while it's refined or its draft waits, and says so", () => {
    expect(heldSays(item(1))).toBeNull();
    expect(heldSays(item(1, { refining: { session: 3 }, intent_draft: {} }))).toBe("Being refined, so it won't start by itself");
    expect(heldSays(item(1, { refining: { session: 3, settled: true } }))).toBeNull();
    expect(heldSays(item(1, { intent_draft: { why: "w" } }))).toBe("Draft intent waits on you, so it won't start by itself");
    expect(heldSays(item(1, { status: "shipped", intent_draft: {} }))).toBeNull();
  });

  it("has the proposals under a draft as its pieces", () => {
    const up = item(1, { intent_draft: { why: "w" } });
    const agents = { parent: 1, status: "proposed", filed_by: [7, 3] };
    const all = [up, item(2, agents), item(3, { ...agents, taken: [3] }), item(4, { parent: 1 })];
    expect(draftPieces(up, all).map((i) => i.id)).toEqual([2]);
    expect(all.map((i) => draftParent(i, all)?.id)).toEqual([undefined, 1, undefined, undefined]);
    expect(draftPieces(item(1), all)).toEqual([]);
    // Those wait with it, already while it's being refined.
    const refined = item(1, { refining: { session: 3 } });
    for (const p of [up, refined]) expect(all.filter((i) => comesWith(i, [p, ...all.slice(1)])).map((i) => i.id)).toEqual([2]);
  });

  it("says what it means in words", () => {
    expect([0, 1, 2].map(withPieces)).toEqual(["intent", "intent and 1 piece", "intent and 2 pieces"]);
    expect(refineError("the daemon couldn't read `refine_item` (unknown)", "box")).toBe("box runs an older Valkyrie that can't refine items. Update it there first.");
    expect(refineError("no folder", "")).toBe("no folder");
  });
});
