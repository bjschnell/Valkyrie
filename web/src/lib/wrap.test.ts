import { describe, expect, it } from "vitest";
import { closeOut, wrapLine, wrapShown } from "./wrap";
import type { Wrap } from "../proto";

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
