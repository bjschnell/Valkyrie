// Every look's text colors clear WCAG AA (4.5:1) on the surfaces they're drawn on (#188).
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const css = readFileSync(new URL("../styles.css", import.meta.url), "utf8");
// Read from source: theme.ts applies the saved look to the page as it loads.
const LOOKS = [
  .../export const LOOKS: Look\[\] = \[([^\]]*)\]/.exec(readFileSync(new URL("./theme.ts", import.meta.url), "utf8"))![1].matchAll(/"(\w+)"/g),
].map((m) => m[1]);

/** The tokens each look sets itself, before the default's fill in the rest. */
let own: Record<string, string[]> = {};

/** Each look's own hex tokens; the default look is the bare `:root` block that sets `--page`. */
function palettes(): Record<string, Record<string, string>> {
  const out: Record<string, Record<string, string>> = {};
  for (const m of css.matchAll(/:root(?:\[data-theme="(\w+)"\])?\s*\{([^}]*)\}/g)) {
    if (!/--page:/.test(m[2])) continue;
    const vars: Record<string, string> = {};
    for (const v of m[2].matchAll(/--([\w-]+):\s*(#[0-9a-f]{6})\s*;/gi)) vars[v[1]] = v[2];
    out[m[1] ?? "default"] = vars;
  }
  own = Object.fromEntries(Object.entries(out).map(([k, v]) => [k, Object.keys(v)]));
  const base = out.default;
  for (const k of Object.keys(out)) if (k !== "default") out[k] = { ...base, ...out[k] };
  return out;
}

const luminance = (hex: string) => {
  const [r, g, b] = [1, 3, 5]
    .map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
    .map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const ratio = (a: string, b: string) => {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
};

/** Body text, on anything including a raised chip, toast or code span. */
const TEXT = ["fg", "soft", "muted"];
/** State and accent colors, as labels on a page, panel or card (and the page's color on them, as pills). */
const STATUS = ["idle", "accent", "accent2", "needs", "blocked", "done", "working", "interrupted"];
/** Ids, ages and hints: quiet, but still read (#691). Not on a raised chip: use muted there. */
const FAINT = "faint";
const AA = 4.5;

describe("theme contrast", () => {
  const all = palettes();

  it("has a palette for every look", () => {
    expect(Object.keys(all).sort()).toEqual([...LOOKS].sort());
  });

  // Without its own, a look would be checked with the default's and drawn with a mix.
  it("every look sets its own faint text", () => {
    expect(LOOKS.filter((l) => !own[l].includes(FAINT))).toEqual([]);
  });

  for (const [look, t] of Object.entries(all)) {
    it(`${look}: text clears AA`, () => {
      const fails: string[] = [];
      const check = (fg: string, bgs: string[]) => {
        for (const bg of bgs) {
          const r = ratio(t[fg], t[bg]);
          if (r < AA) fails.push(`--${fg} ${t[fg]} on --${bg} ${t[bg]}: ${r.toFixed(2)}`);
        }
      };
      for (const k of TEXT) check(k, ["page", "surface", "card", "raised"]);
      check(FAINT, ["page", "surface", "card"]);
      for (const k of STATUS) check(k, ["page", "surface", "card"]);
      check("on-accent", ["accent"]);
      expect(fails).toEqual([]);
    });
  }

  const mix = Number(css.match(/--seg-on: color-mix\(in srgb, var\(--fg\) (\d+)%, var\(--raised\)\)/)?.[1]) / 100;
  const at = (hex: string, i: number) => parseInt(hex.slice(i, i + 2), 16);
  /** `--seg-on` as a look draws it: its own, or the mix every look but the default gets. */
  const segOn = (look: string, t: Record<string, string>) =>
    own[look].includes("seg-on")
      ? t["seg-on"]
      : `#${[1, 3, 5].map((i) => Math.round(at(t.fg, i) * mix + at(t.raised, i) * (1 - mix)).toString(16).padStart(2, "0")).join("")}`;
  const rule = (sel: string) => css.match(new RegExp(`\\n${sel.replace(/\./g, "\\.")} \\{([^}]*)\\}`))?.[1] ?? "";

  // The Chat/Terminal switch sat on --raised, which Solarized Light draws as its track (#711);
  // the doc editor's tabs did too (#738).
  it("the selected half of a switch stands out from its track in every look", () => {
    for (const sel of [".modes button.on", ".seg-item.on", ".doc-editor-tabs button.on"]) {
      expect(rule(sel)).toContain("background: var(--seg-on)");
      expect(rule(sel)).toContain("color: var(--seg-fg)");
    }
    const faint = Object.entries(all).filter(([look, t]) => !(ratio(segOn(look, t), t.surface) >= 1.15));
    expect(faint.map(([look]) => look)).toEqual([]);
  });

  it("the selected half's text clears AA in every look (#738)", () => {
    expect(rule(".seg-item.on .count")).toContain("color: var(--seg-fg)");
    const fails = Object.entries(all)
      .map(([look, t]) => [look, ratio(own[look].includes("seg-fg") ? t["seg-fg"] : t.fg, segOn(look, t))] as const)
      .filter(([, r]) => !(r >= AA));
    expect(fails).toEqual([]);
  });
});
