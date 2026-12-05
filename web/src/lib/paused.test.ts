import { describe, expect, it } from "vitest";
import { resetsAt } from "./paused";

describe("resetsAt", () => {
  const at = 1_798_762_800; // 2027-01-01 00:20 UTC, a Friday
  it("is the time within the day, with the weekday further off", () => {
    const soon = resetsAt({ state: "paused", resets_at: at }, (at - 3600) * 1000);
    const later = resetsAt({ state: "paused", resets_at: at }, (at - 6 * 86_400) * 1000);
    expect(soon).toBe(new Date(at * 1000).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" }));
    expect(later).toContain(new Date(at * 1000).toLocaleString(undefined, { weekday: "short" }));
  });
  it("is nothing unless paused with a known reset", () => {
    expect(resetsAt({ state: "paused", resets_at: null }, 0)).toBeNull();
    expect(resetsAt({ state: "blocked", resets_at: at }, 0)).toBeNull();
  });
});
