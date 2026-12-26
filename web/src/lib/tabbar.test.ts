import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const css = readFileSync(new URL("../styles.css", import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

describe("the phone's tab bar (#566)", () => {
  // It was see-through with a blur behind it, and a card scrolled under it could
  // still be read through the labels.
  it("lets nothing through", () => {
    const backgrounds = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)]
      .filter((m) => m[1].trim().endsWith(".tabbar"))
      .flatMap((m) => [...m[2].matchAll(/background:\s*([^;]+);/g)].map((b) => b[1]));
    expect(backgrounds).toEqual(["var(--surface)"]);
  });
});
