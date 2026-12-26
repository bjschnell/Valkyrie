import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const css = readFileSync(new URL("../styles.css", import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

/** The declarations of every rule that has `sel` in its selector list. */
const declared = (sel: string) =>
  [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)].filter((m) => m[1].split(",").some((s) => s.trim() === sel)).map((m) => m[2]).join("\n");

// With only a size of its own, a field shows as the browser's grey box.
describe("a card's note box (#618)", () => {
  it("has the app's border, corners and colours", () => {
    const note = declared(".item-note-add input");
    for (const prop of ["padding", "border", "border-radius", "background", "color", "font"]) {
      expect(note).toMatch(new RegExp(`(^|\\s|;)${prop}:`));
    }
  });
});

describe("the Start dialog's buttons (#618)", () => {
  it("wrap as one, at the right", () => {
    const pair = declared(".flow-start-do");
    expect(pair).toMatch(/display:\s*flex/);
    expect(pair).toMatch(/margin-left:\s*auto/);
  });
});
