// @vitest-environment happy-dom
// g then a letter goes to a section (#249), beside an open session too (#633).
import { cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HASH } from "./routes";
import { G_ALONE_MS, useSectionKeys } from "./sectionKeys";

let heard: string[];
const page = (e: KeyboardEvent) => void heard.push(e.key);
const press = (key: string, on: Element = document.body, more: KeyboardEventInit = {}) =>
  on.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...more }));

beforeEach(() => {
  vi.useFakeTimers();
  heard = [];
  location.hash = "#/s/1";
  document.body.innerHTML = "<input>";
  window.addEventListener("keydown", page);
});
afterEach(() => {
  cleanup();
  window.removeEventListener("keydown", page);
  vi.useRealTimers();
});

describe("on a page with no g of its own", () => {
  it("goes to the section, and the page hears the g but not the letter", () => {
    renderHook(() => useSectionKeys(true, false));
    press("g");
    press("b");
    expect(location.hash).toBe(HASH.backlog);
    expect(heard).toEqual(["g"]);
  });
});

describe("beside an open session, whose own g scrolls to the top (#633)", () => {
  beforeEach(() => void renderHook(() => useSectionKeys(true, true)));

  it("goes to the section, without scrolling the session", () => {
    press("g");
    press("b");
    vi.advanceTimersByTime(G_ALONE_MS * 2);
    expect(location.hash).toBe(HASH.backlog);
    expect(heard).toEqual([]);
  });

  it("gives the session its g on a second g, once", () => {
    press("g");
    press("g");
    vi.advanceTimersByTime(G_ALONE_MS * 2);
    expect(heard).toEqual(["g"]);
    press("b");
    expect(location.hash).toBe("#/s/1");
  });

  it("gives the session its g after a pause, and the next letter is the session's", () => {
    press("g");
    expect(heard).toEqual([]);
    vi.advanceTimersByTime(G_ALONE_MS);
    press("j");
    expect(heard).toEqual(["g", "j"]);
    expect(location.hash).toBe("#/s/1");
  });

  it("gives the session both keys, in order, when the second is no section's", () => {
    press("g");
    press("k");
    vi.advanceTimersByTime(G_ALONE_MS * 2);
    expect(heard).toEqual(["g", "k"]);
  });

  it("leaves typing and shortcuts alone", () => {
    const field = document.querySelector("input")!;
    press("g", field);
    press("b", field);
    press("g", document.body, { ctrlKey: true });
    expect(heard).toEqual(["g", "b", "g"]);
    expect(location.hash).toBe("#/s/1");
  });

  it("drops a g still waiting when the page goes", () => {
    press("g");
    cleanup();
    vi.advanceTimersByTime(G_ALONE_MS);
    expect(heard).toEqual([]);
  });
});
