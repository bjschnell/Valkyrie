import { describe, expect, it } from "vitest";
import { progress, watchLine } from "./supervisor";

describe("watchLine", () => {
  it("says how many, when read and when next, or why not", () => {
    expect(watchLine({ prs: [1, 2], polled_at: 880, next_at: 1180, on: true }, 1_000_000)).toBe("2 PRs · read 2m ago · next in 3m");
    expect(watchLine({ prs: [1], polled_at: 880, next_at: 900, on: true }, 1_000_000)).toBe("1 PR · read 2m ago");
    expect(watchLine({ prs: [], on: true }, 1_000_000)).toBe("the poll hasn't run yet");
    expect(watchLine({ prs: [], polled_at: 1, on: false }, 1_000_000)).toBe("off: it takes no steps");
  });
});

describe("progress", () => {
  const at = 1_000_000;
  it("says the review, then the checks", () => {
    expect(progress({}, at)).toBe("");
    expect(progress({ approval: { state: "approved" }, checks: { done: 5, total: 8, started_at: 820 } }, at)).toBe("approved · 5 of 8 checks done, started 3m ago");
    expect(progress({ approval: { state: "draft" }, checks: { done: 0, total: 2 } }, at)).toBe("draft · 0 of 2 checks done");
    expect(progress({ checks: { done: 0, total: 0 } }, at)).toBe("no checks");
  });

  it("names who it waits for, or says nobody was asked", () => {
    expect(progress({ approval: { state: "waiting", from: ["ann", "acme/web"] } }, at)).toBe("waiting for review from ann, acme/web");
    expect(progress({ approval: { state: "waiting" } }, at)).toBe("waiting for review, nobody asked yet");
    expect(progress({ approval: { state: "changes_requested" } }, at)).toBe("changes requested");
    expect(progress({ approval: { state: "not_needed" } }, at)).toBe("no review needed");
  });
});
