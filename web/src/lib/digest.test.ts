import { describe, expect, it } from "vitest";
import type { DigestEntry } from "../proto";
import { byLane, counts, doorWord, entryLine, groupDigest, moveRepo, moveText, moveWord, outcomeLabel, spanOf, windowStart } from "./digest";

const at = (y: number, m: number, d: number, h: number, min = 0) => new Date(y, m - 1, d, h, min).getTime();

const entry = (key: string, repo: string, last: number, outcome: DigestEntry["outcome"] = "done"): DigestEntry => ({
  key,
  repo,
  agent: "claude",
  what: key,
  outcome,
  detail: "",
  prompts: 1,
  first_ms: last - 3_600_000,
  last_ms: last,
  lane: "finished",
});

describe("away digest", () => {
  it("groups by repository in the daemon's order, or by day newest first", () => {
    const es = [
      entry("a", "valkyrie", at(2026, 11, 9, 12), "stuck"),
      entry("b", "dotfiles", at(2026, 11, 10, 12)),
      entry("c", "valkyrie", at(2026, 11, 10, 9)),
    ];
    expect(groupDigest(es, "repo").map(([g, list]) => [g, list.map((e) => e.key)])).toEqual([
      ["valkyrie", ["a", "c"]],
      ["dotfiles", ["b"]],
    ]);
    const days = groupDigest(es, "day").map(([, list]) => list.map((e) => e.key));
    expect(days).toEqual([["b", "c"], ["a"]]);
  });

  it("counts outcomes most urgent first and names the PR wait", () => {
    const es = [entry("a", "r", 1, "shipped"), entry("b", "r", 1, "waiting"), entry("c", "r", 1, "shipped")];
    expect(counts(es)).toBe("1 waiting on PR/CI · 2 shipped");
    expect(outcomeLabel("stuck")).toBe("stuck");
  });

  it("shows a span within a day as clock times, and across midnight with both days", () => {
    const same = entry("a", "r", at(2026, 11, 10, 11));
    expect(spanOf(same)).toMatch(/10.00.*11.00/);
    const across = { ...same, first_ms: at(2026, 11, 9, 23) };
    expect(spanOf(across)).toContain(" – ");
  });

  it("starts the window where it's picked", () => {
    const now = at(2026, 11, 10, 15);
    expect(windowStart("away", now)).toBeNull();
    expect(windowStart("12h", now)).toBe(now - 12 * 3_600_000);
    expect(windowStart("today", now)).toBe(at(2026, 11, 10, 0));
  });
});

describe("since you left (#358)", () => {
  it("groups sessions in flight, waiting on CI, then finished, newest first in each", () => {
    const es = [
      { ...entry("a", "r", 1), lane: "finished" as const },
      { ...entry("b", "r", 3), lane: "in_flight" as const },
      { ...entry("c", "r", 2), lane: "finished" as const },
      // A daemon from before #358 sends no lane.
      { ...entry("d", "r", 4), lane: undefined as unknown as "finished" },
    ];
    expect(byLane(es).map(([lane, label, list]) => [lane, label, list.map((e) => e.key)])).toEqual([
      ["in_flight", "In flight", ["b"]],
      ["finished", "Finished", ["d", "c", "a"]],
    ]);
  });

  it("reads the agent's checked wrap-up over the guessed detail", () => {
    const e = { ...entry("a", "r", 1), detail: "finished" };
    expect(entryLine(e)).toBe("finished");
    expect(entryLine({ ...e, work: { line: "all clear · rewrote phone.md" } })).toBe("all clear · rewrote phone.md");
  });

  it("says each move's kind in a word and what opening it does", () => {
    expect(moveWord("fix_ci")).toBe("fix CI");
    expect(moveWord("other")).toBe("to do");
    expect(doorWord({ to: "pr", url: "https://github.com/o/r/pull/12/" })).toBe("opens PR #12");
    expect(doorWord({ to: "doc", id: 15 })).toBe("opens doc 15");
    expect(doorWord({ to: "session", id: 3 })).toBe("opens its session");
    const m = { kind: "merge" as const, text: "merge PR #12", what: "x", door: { to: "session" as const, id: 1 }, from: ["b"], last_ms: 0 };
    expect(moveRepo(m, [entry("a", "one", 1), entry("b", "two", 1)])).toBe("two");
  });
});

it("says a question once, after its tag (#724)", () => {
  const move = (kind: "answer" | "merge", text: string) => ({ kind, text, what: "", door: { to: "session" as const, id: 1 }, from: [], last_ms: 0 });
  expect(moveText(move("answer", "answer: pnpm or npm?"))).toBe("pnpm or npm?");
  expect(moveText(move("merge", "merge PR #12"))).toBe("merge PR #12");
});
