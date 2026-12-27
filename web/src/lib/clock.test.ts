// When a chat's message came, said shorter the nearer it is. Every time here is
// local, so it holds in any time zone.
import { describe, expect, it } from "vitest";
import { clock } from "./chat";

const now = new Date(2026, 0, 15, 12).getTime();
const at = (day: number, hour: number, minute = 0) => clock(new Date(2026, 0, day, hour, minute).toISOString(), now);
const local = (day: number, hour: number, how: Intl.DateTimeFormatOptions) => new Date(2026, 0, day, hour).toLocaleString([], how);
const time = { hour: "2-digit", minute: "2-digit" } as const;

describe("clock", () => {
  it("is the time today", () => {
    expect(at(15, 9)).toBe(new Date(2026, 0, 15, 9).toLocaleTimeString([], time));
  });

  it("names the day this week, yesterday evening too", () => {
    for (const [day, hour] of [[14, 20], [10, 9]]) {
      const said = at(day, hour);
      expect(said).toBe(`${local(day, hour, { weekday: "short" })} ${new Date(2026, 0, day, hour).toLocaleTimeString([], time)}`);
    }
  });

  it("is the date before that", () => {
    expect(at(2, 9)).toBe(new Date(2026, 0, 2, 9).toLocaleDateString([], { month: "short", day: "numeric" }));
  });

  it("says nothing without a time it can read", () => {
    expect([clock(undefined, now), clock("soon", now)]).toEqual(["", ""]);
  });
});
