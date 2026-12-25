import { describe, expect, it } from "vitest";
import { closeOut, reentry, wrapLine, wrapShown } from "./wrap";
import type { SessionInfo, Wrap } from "../proto";

const w = (more: Partial<Wrap> = {}): Wrap => ({ done: "phase 1: hunk detection", at_ms: 1, ...more });

describe("wrapLine", () => {
  it("puts your move first, then what's left, then what it did", () => {
    expect(wrapLine(w({ you: ["merge PR #381"], left: ["#348", "#349"] }))).toBe(
      "you: merge PR #381 · 2 left · phase 1: hunk detection",
    );
  });
  it("says all clear with nothing on you or left, and adds what's next", () => {
    expect(wrapLine(w())).toBe("all clear · phase 1: hunk detection");
    expect(wrapLine(w({ left: ["#349"], next: "#349" }))).toBe("1 left · phase 1: hunk detection (next: #349)");
  });
});

describe("wrapShown", () => {
  it("shows once the turn ended and until the next began", () => {
    expect(wrapShown("review_ready", w())).not.toBeNull();
    expect(wrapShown("idle", w())).not.toBeNull();
    expect(wrapShown("working", w())).toBeNull();
    expect(wrapShown("needs_input", w())).toBeNull();
    expect(wrapShown("review_ready", w({ was: true }))).toBeNull();
    expect(wrapShown("review_ready", null)).toBeNull();
  });
  it("prefers the daemon's checked line", () => {
    const work = { line: "all clear · x · ⚠ uncommitted changes" };
    expect(wrapShown("review_ready", w(), work)).toBe("all clear · x · ⚠ uncommitted changes");
    expect(wrapShown("idle", null, work)).toBe("all clear · x · ⚠ uncommitted changes");
    expect(wrapShown("working", w(), work)).toBeNull();
  });
});

describe("closeOut", () => {
  it("is offered only between turns", () => {
    const work = { line: "all clear · close?", close: { kind: "clear" as const } };
    expect(closeOut("idle", work)).toEqual({ kind: "clear" });
    expect(closeOut("review_ready", work)).toEqual({ kind: "clear" });
    expect(closeOut("working", work)).toBeNull();
    expect(closeOut("idle", { line: "x" })).toBeNull();
    expect(closeOut("idle", null)).toBeNull();
  });
});

describe("reentry", () => {
  const ended = (more: Partial<SessionInfo> = {}): SessionInfo =>
    ({
      id: 3,
      name: "api",
      command: [],
      cwd: "/",
      pid: null,
      created_unix: 0,
      title: null,
      clients: 0,
      exited: null,
      status: {
        agent: "claude",
        state: "review_ready",
        ask: null,
        summary: "Done: tests pass",
        since_ms: 0,
        seq: 1,
        seen: false,
        hooked: true,
      },
      last_input_ms: 0,
      goal: "add a re-entry card",
      ...more,
    }) as SessionInfo;

  it("reads goal, got to and needs, as the daemon's does", () => {
    const info = ended({ wrap: w({ stage: "in_pr", you: ["merge PR #381"], left: ["#348", "#349"] }) });
    expect(reentry(info, [360, "Re-entry card"], "2 left")).toEqual([
      ["Goal", "#360 Re-entry card"],
      ["Got to", "in-pr · phase 1: hunk detection"],
      ["Needs", "you: merge PR #381 · #348 #349 · 2 left"],
    ]);
    expect(reentry(info, null, null)?.[0]).toEqual(["Goal", "add a re-entry card"]);
  });
  it("takes the checked stage and marks, and falls back to the summary without a wrap-up", () => {
    const work = { stage: "building" as const, side: "stalled" as const, you: ["push the branch"], marks: ["⚠ uncommitted changes"], line: "" };
    expect(reentry(ended({ wrap: w(), work }), null, null)).toEqual([
      ["Goal", "add a re-entry card"],
      ["Got to", "building · stalled · phase 1: hunk detection · ⚠ uncommitted changes"],
      ["Needs", "you: push the branch"],
    ]);
    // A merge that waits isn't in the checked moves, so it's not asked for here either.
    const held = reentry(ended({ wrap: w({ you: ["merge PR #381"] }), work: { line: "" } }), null, null);
    expect(held?.map(([label]) => label)).toEqual(["Goal", "Got to"]);
    expect(reentry(ended(), null, "all clear")).toEqual([
      ["Goal", "add a re-entry card"],
      ["Got to", "Done: tests pass"],
      ["Needs", "all clear"],
    ]);
  });
  it("only for a turn ended unseen", () => {
    const base = ended({ wrap: w() });
    expect(reentry({ ...base, status: { ...base.status, seen: true } }, null, null)).toBeNull();
    expect(reentry({ ...base, status: { ...base.status, state: "working" } }, null, null)).toBeNull();
    expect(reentry({ ...base, wrap: w({ was: true }) }, null, null)).toBeNull();
    expect(reentry({ ...base, exited: 0 }, null, null)).toBeNull();
  });
});
