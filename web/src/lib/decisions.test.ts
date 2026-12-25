import { describe, expect, it } from "vitest";
import type { Decision, DecisionCard, DecisionKind } from "../proto";
import { byProject, evidence, inFull, layerWords, matches, parseScope, pinnable, scoping, served, shelf } from "./decisions";
import { USER_SCOPE } from "./scope";

const d = (id: number, kind: DecisionKind, more: Partial<Decision> = {}): Decision => ({
  id,
  project: "/r/app",
  title: `Title ${id}`,
  body: "",
  kind,
  status: "active",
  created: 0,
  updated: id,
  provenance: { by: "human" },
  fresh: { confirmed: 0 },
  ...more,
});

describe("byProject", () => {
  it("puts what's in full first, then ranks as the block does, and skips inactive ones", () => {
    const groups = byProject([
      d(1, "pattern"),
      d(2, "gotcha"),
      d(3, "decision", { pinned: true }),
      d(4, "constraint"),
      d(5, "gotcha", { status: "retired" }),
    ]);
    expect(groups.map(([, ds]) => ds.map((x) => x.id))).toEqual([[4, 3, 2, 1]]);
  });

  it("orders projects by name with your habits last", () => {
    const groups = byProject([
      d(1, "decision", { project: USER_SCOPE }),
      d(2, "decision", { project: "/r/zeta" }),
      d(3, "decision", { project: "/r/alpha" }),
    ]);
    expect(groups.map(([p]) => p)).toEqual(["/r/alpha", "/r/zeta", USER_SCOPE]);
  });
});

describe("pinnable", () => {
  it("is only project decisions that don't already have or never have a body in the block", () => {
    expect(pinnable(d(1, "gotcha"))).toBe(true);
    expect(pinnable(d(1, "constraint"))).toBe(false);
    expect(pinnable(d(1, "skill"))).toBe(false);
    expect(pinnable(d(1, "policy"))).toBe(false);
    expect(pinnable(d(1, "decision", { project: USER_SCOPE }))).toBe(false);
    expect(inFull(d(1, "pattern", { pinned: true }))).toBe(true);
  });
});

describe("scopes", () => {
  it("splits what you type into globs", () => {
    expect(parseScope(" crates/a/**, web/src/*.ts\n docs/x.md ")).toEqual(["crates/a/**", "web/src/*.ts", "docs/x.md"]);
    expect(parseScope("  ")).toEqual([]);
  });

  it("asks about a proposed scope only on an active decision that isn't out of date", () => {
    expect(scoping(d(1, "decision", { proposed_scope: ["web/**"] }))).toBe(true);
    expect(scoping(d(2, "decision"))).toBe(false);
    expect(scoping(d(3, "decision", { proposed_scope: ["web/**"], status: "proposed" }))).toBe(false);
    expect(scoping(d(4, "decision", { proposed_scope: ["web/**"], fresh: { confirmed: 0, review: "churn" } }))).toBe(false);
  });
});

describe("the Memory page's shelves", () => {
  it("files habits, skills and policies apart from decisions", () => {
    expect(shelf(d(1, "gotcha"))).toBe("decisions");
    expect(shelf(d(1, "skill"))).toBe("skills");
    expect(shelf(d(1, "policy"))).toBe("policies");
    expect(shelf(d(1, "policy", { project: USER_SCOPE }))).toBe("habits");
  });

  it("lists ended ones on their own, latest change first, and never proposals", () => {
    const groups = byProject(
      [
        d(1, "gotcha", { status: "retired", updated: 5 }),
        d(2, "gotcha", { status: "superseded", updated: 9 }),
        d(3, "gotcha", { status: "rejected", updated: 7 }),
        d(4, "gotcha", { status: "proposed" }),
        d(5, "gotcha"),
      ],
      true,
    );
    expect(groups.map(([, ds]) => ds.map((x) => x.id))).toEqual([[2, 3, 1]]);
  });

  it("matches every typed word, in any case, across the texts given", () => {
    expect(matches("PKILL shell", "Never pkill", "it killed tool shells")).toBe(true);
    expect(matches("pkill npm", "Never pkill", "it killed tool shells")).toBe(false);
    expect(matches("  ", "anything")).toBe(true);
  });
});

describe("served", () => {
  it("says how each reaches agents, in full only for constraints and pins", () => {
    expect(served(d(1, "constraint"))).toMatchObject({ word: "in full", full: true });
    expect(served(d(2, "gotcha", { pinned: true }))).toMatchObject({ word: "pinned", full: true });
    expect(served(d(3, "gotcha", { scope: ["web/**"] }))).toMatchObject({ word: "scoped", full: false });
    expect(served(d(3, "gotcha", { scope: ["web/**"] })).line).toContain("web/**");
    expect(served(d(4, "skill")).word).toBe("on demand");
    expect(served(d(5, "policy")).word).toBe("Valkyrie");
    expect(served(d(6, "pattern")).word).toBe("title");
    expect(served(d(7, "policy", { project: USER_SCOPE })).word).toBe("every project");
  });

  it("says when agents no longer get it", () => {
    expect(served(d(1, "constraint", { status: "retired" }))).toMatchObject({ word: "retired", full: false });
    expect(served(d(2, "gotcha", { status: "superseded" })).word).toBe("replaced");
  });
});

describe("layerWords", () => {
  it("says how each layer reached the session, and passes an unknown one through", () => {
    expect(layerWords(["title", "file"])).toBe("title at start · a file in its scope");
    expect(layerWords(["later"])).toBe("later");
  });
});

describe("a review card's evidence (#550)", () => {
  const card = (more: Partial<DecisionCard> = {}): DecisionCard => ({
    decision: d(1, "fix"),
    group: "quiet",
    accepted: 0,
    sessions: 0,
    reads: 0,
    ...more,
  });
  it("says nothing either way for a card with none", () => {
    expect(evidence(card())).toEqual([]);
  });
  it("lists each signal, and only what says to look is marked so", () => {
    const got = evidence(
      card({
        overridden: { project: "/r/app", id: 1, overridden: 1, blocked: 4, flagged: false, said: [], older: 0, unsaid: 0 },
        recurred: 2,
        churn: "a.rs no longer exists",
        unserved: 50,
      }),
    );
    expect(got).toEqual([
      { text: "overridden in 1 of the 4 sessions it kept going since", look: false },
      { text: "the failure it came from happened in 2 sessions since", look: true },
      { text: "a.rs no longer exists", look: true },
      { text: "no session got it in 50 days of work", look: true },
    ]);
  });
  it("marks a restatement only when health would flag it, and age never", () => {
    const said = { at: 0, session: "s", said: "again" };
    expect(evidence(card({ restated: [said], past_review: "past its review date: last confirmed 2026-10-01" }))).toEqual([
      { text: "you said something like it again in 1 session since", look: false },
      { text: "past its review date: last confirmed 2026-10-01", look: false },
    ]);
    expect(evidence(card({ restated: [said, { ...said, session: "t" }], restated_flagged: true }))[0].look).toBe(true);
  });
});
