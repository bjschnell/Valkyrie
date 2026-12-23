// A card's supervisor flag comes from its own host's queue (#555).
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { HOME } from "./lib/fleet";

let flagOn: typeof import("./store").flagOn;
beforeAll(async () => {
  // What the store reads of a browser as it loads.
  const events = { addEventListener() {}, removeEventListener() {} };
  const storage = { getItem: () => null, setItem() {}, removeItem() {} };
  vi.stubGlobal("window", { ...events, matchMedia: () => ({ matches: false, ...events }) });
  vi.stubGlobal("document", { ...events, documentElement: { dataset: {}, style: {}, classList: { toggle() {} } }, querySelector: () => null, querySelectorAll: () => [] });
  vi.stubGlobal("getComputedStyle", () => ({ getPropertyValue: () => "" }));
  vi.stubGlobal("location", { protocol: "http:", host: "home", hash: "" });
  vi.stubGlobal("localStorage", storage);
  vi.stubGlobal("sessionStorage", storage);
  ({ flagOn } = await import("./store"));
});
afterAll(() => vi.unstubAllGlobals());

describe("flagOn", () => {
  it("never answers for a session with the same id on another host", () => {
    const queue = (reason?: string) => [{ session: 1, flag: reason ? { reason } : undefined }];
    const s = { queue: queue("CI red at home"), hosts: { box: { queue: queue() }, den: { queue: queue("CI red on den") } } };
    const at = s as unknown as Parameters<typeof flagOn>[0];
    expect(flagOn(at, HOME, 1)).toBe("CI red at home");
    expect(flagOn(at, "box", 1)).toBeUndefined();
    expect(flagOn(at, "den", 1)).toBe("CI red on den");
    expect(flagOn(at, "gone", 1)).toBeUndefined();
    expect(flagOn(at, HOME, 2)).toBeUndefined();
  });
});
