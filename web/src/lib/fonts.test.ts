// The app's fonts come from Valkyrie itself, and cover what a terminal draws (#684).
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");
const faces = [...read("../fonts.css").matchAll(/@font-face\s*\{([^}]*)\}/g)].map((m) => m[1]);
const family = (face: string) => /font-family: "([^"]+)"/.exec(face)![1];
const covers = (name: string, char: string) => {
  const code = char.codePointAt(0)!;
  return faces
    .filter((f) => family(f) === name)
    .flatMap((f) => /unicode-range: ([^;]+);/.exec(f)![1].split(", "))
    .some((range) => {
      const [from, to = from] = range.replace("U+", "").split("-").map((n) => parseInt(n, 16));
      return code >= from && code <= to;
    });
};

describe("the app's fonts", () => {
  it("are the first ones the styles ask for", () => {
    const styles = read("../styles.css");
    expect(styles).toMatch(/--sans: Inter,/);
    expect(styles).toMatch(/--mono: "JetBrains Mono",/);
    expect(new Set(faces.map(family))).toEqual(new Set(["Inter", "JetBrains Mono"]));
  });

  it("come from the app's own files, with text shown while they load", () => {
    for (const face of faces) {
      expect(face).toMatch(/src: url\("@fontsource-variable\/[^"]+\.woff2"\) format\("woff2"\);/);
      expect(face).toContain("font-display: swap");
    }
  });

  it("draw a terminal's boxes at the width of its letters", () => {
    for (const char of "aZ0é─│╭╮╰╯├┤█▌●→❯") expect(covers("JetBrains Mono", char), char).toBe(true);
  });

  it("come with their licenses", () => {
    for (const name of ["inter", "jetbrains-mono"]) expect(read(`../../public/licenses/${name}.txt`)).toContain("SIL Open Font License");
  });
});
