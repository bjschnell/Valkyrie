import { describe, expect, it } from "vitest";
import { chorded, usePageKeys } from "./pageKeys";
import { PAGE_KEYS, sections } from "./shortcuts";

// The pages' keys and the '?' sheet are one table (#191): tsc, not the runtime,
// holds a page's bindings to it, so these only compile while that holds.
describe("usePageKeys's types", () => {
  it("rejects a key the table doesn't list and a listed key left unbound", () => {
    const never = () => {
      const noop = () => {};
      const lane = { "/": noop, j: noop, k: noop, h: noop, l: noop, "<": noop, ">": noop, Enter: noop, Escape: noop };
      // @ts-expect-error z isn't one of the backlog page's keys
      usePageKeys("backlog", { ...lane, n: noop, a: noop, q: noop, z: noop });
      // @ts-expect-error q is listed for the backlog page but not bound
      usePageKeys("backlog", { ...lane, n: noop, a: noop });
      usePageKeys("backlog", { ...lane, n: noop, a: noop, q: noop });
    };
    expect(typeof never).toBe("function");
  });
});

describe("chorded", () => {
  const press = (key: string, held: string[] = []) => ({
    key,
    ctrlKey: held.includes("Control"),
    altKey: held.includes("Alt"),
    metaKey: held.includes("Meta"),
    getModifierState: (k: string) => held.includes(k),
  });

  it("takes < and > however a layout types them, and leaves shortcuts alone", () => {
    // A key of its own (German), Shift and the comma (US), AltGr (Hungarian), which
    // Windows reports as Ctrl+Alt.
    expect(chorded(press("<"))).toBe(false);
    expect(chorded(press("<", ["Shift"]))).toBe(false);
    expect(chorded(press(">", ["Control", "Alt", "AltGraph"]))).toBe(false);
    expect(chorded(press("<", ["Control"]))).toBe(true);
    expect(chorded(press("j", ["Control", "Alt", "AltGraph"]))).toBe(true);
    expect(chorded(press("k", ["Meta"]))).toBe(true);
  });
});

describe("the sheet from the table", () => {
  it("shows every key a page binds, and joins keys with the same words in one row", () => {
    for (const page of Object.keys(PAGE_KEYS) as (keyof typeof PAGE_KEYS)[]) {
      const shown = sections(page, false)[0].shortcuts.flatMap((x) => x.keys.map((k) => k.join("+")));
      for (const key of Object.keys(PAGE_KEYS[page])) {
        expect(shown).toContain(key === "Escape" ? "Esc" : ["G", "D", "F", "R", "A", "O"].includes(key) ? `Shift+${key}` : key);
      }
    }
    const inbox = sections("inbox", false)[0].shortcuts;
    expect(inbox.find((x) => x.does === "Open it")?.keys).toEqual([["Enter"], ["o"]]);
  });
});
