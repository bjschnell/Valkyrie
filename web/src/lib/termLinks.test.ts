import { describe, expect, it } from "vitest";
import { linkRuns, type TermLink } from "./termLinks";

const bold = { flags: 1 };
const passing = new Map<string, TermLink | null>([
  ["docs/plan.md", { file: "docs/plan.md" }],
  ["secret.md", null],
  ["/home/me/docs/repos/x/retro.md", { doc: "16" }],
]);
const shown = (runs: ReturnType<typeof linkRuns>) =>
  runs.map((r) => [r.text, r.link ? ("doc" in r.link ? `doc:${r.link.doc}` : `file:${r.link.file}`) : null]);

describe("linkRuns", () => {
  it("links a doc an agent names in a terminal row (#384)", () => {
    expect(shown(linkRuns([{ text: "Full write-up is doc 16: see it" }], passing))).toEqual([
      ["Full write-up is ", null],
      ["doc 16", "doc:16"],
      [": see it", null],
    ]);
  });

  it("links a file only once the daemon passed it, at the path it gave", () => {
    expect(shown(linkRuns([{ text: "Wrote docs/plan.md and secret.md and other.md" }], passing))).toEqual([
      ["Wrote ", null],
      ["docs/plan.md", "file:docs/plan.md"],
      [" and secret.md and other.md", null],
    ]);
  });

  it("opens a doc named by its path in the docs folder as that doc (#385)", () => {
    expect(shown(linkRuns([{ text: "Wrote /home/me/docs/repos/x/retro.md" }], passing))).toEqual([
      ["Wrote ", null],
      ["/home/me/docs/repos/x/retro.md", "doc:16"],
    ]);
  });

  it("keeps each run's style, cut where a link starts and ends", () => {
    const runs = linkRuns([{ text: "see do" }, { text: "c 8 now", style: bold }], passing);
    expect(runs).toEqual([
      { text: "see " },
      { text: "do", link: { doc: "8" } },
      { text: "c 8", style: bold, link: { doc: "8" } },
      { text: " now", style: bold },
    ]);
  });

  it("gives back the same runs when nothing links", () => {
    const runs = [{ text: "cargo test", style: bold }, { text: " ok" }];
    expect(linkRuns(runs, passing)).toBe(runs);
    expect(linkRuns([], passing)).toEqual([]);
  });
});
