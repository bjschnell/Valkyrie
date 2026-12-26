import { describe, expect, it, vi } from "vitest";
import { glide, moved, pageTransition } from "./glide";

describe("moved", () => {
  it("is false for the same ids in the same order", () => {
    expect(moved([1, 2, 3], [1, 2, 3])).toBe(false);
    expect(moved([], [])).toBe(false);
  });
  it("sees a reorder, an arrival and a departure", () => {
    expect(moved([1, 2], [2, 1])).toBe(true);
    expect(moved([1], [1, 2])).toBe(true);
    expect(moved([1, 2], [1])).toBe(true);
  });
});

describe("glide", () => {
  it("just updates where there is no document or nothing moves", () => {
    const update = vi.fn();
    glide(update, true);
    glide(update, false);
    expect(update).toHaveBeenCalledTimes(2);
  });
});

describe("after a page transition", () => {
  it("cards glide again once it has finished (#339)", async () => {
    let end!: () => void;
    const started: string[] = [];
    const root = { dataset: {} as Record<string, string> };
    vi.stubGlobal("document", {
      documentElement: root,
      visibilityState: "visible",
      querySelector: () => ({}),
      startViewTransition: (cb: () => void) => {
        started.push(root.dataset.vt ?? "");
        cb();
        return { ready: Promise.resolve(), finished: new Promise<void>((r) => (end = r)) };
      },
    });
    vi.stubGlobal("matchMedia", () => ({ matches: false }));
    try {
      pageTransition("forward", () => {});
      end();
      await Promise.resolve();
      await Promise.resolve();
      glide(() => {}, true);
      expect(started).toEqual(["forward", "glide"]);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe("a transition another one cuts off", () => {
  // Its `ready` rejects; left alone, that's an error on the page (vitest fails on it too).
  it.each([
    ["a glide", () => glide(() => {}, true)],
    ["a page transition", () => pageTransition("back", () => {})],
  ])("%s ends quietly", async (_, run) => {
    const root = { dataset: {} as Record<string, string> };
    vi.stubGlobal("document", {
      documentElement: root,
      visibilityState: "visible",
      querySelector: () => ({}),
      startViewTransition: (cb: () => void) => {
        cb();
        return { ready: Promise.reject(new Error("skipped")), finished: Promise.resolve() };
      },
    });
    vi.stubGlobal("matchMedia", () => ({ matches: false }));
    try {
      run();
      await new Promise((r) => setTimeout(r));
      expect(root.dataset.vt).toBeUndefined();
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
