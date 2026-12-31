import { describe, expect, it } from "vitest";
import { follow } from "./follow";

const at = (s: Partial<Parameters<typeof follow>[0]>) =>
  follow({ open: null, followed: null, queue: [], typing: false, pressed: false, ...s });

describe("follow", () => {
  it("opens the top waiting session on the bare Inbox", () => {
    expect(at({ queue: [4, 2] })).toEqual({ open: 4 });
  });

  it("leaves the bare Inbox alone when nothing waits", () => {
    expect(at({})).toBeNull();
  });

  it("stays on a followed session while it still waits", () => {
    expect(at({ open: 4, followed: 4, queue: [2, 4] })).toBeNull();
  });

  it("moves to the next waiting session once a button answered the followed one", () => {
    expect(at({ open: 4, followed: 4, queue: [2, 7], pressed: true })).toEqual({ open: 2 });
    // Not while it asks something else.
    expect(at({ open: 4, followed: 4, queue: [2, 4], pressed: true })).toBeNull();
  });

  it("stays after a typed reply (#760)", () => {
    expect(at({ open: 4, followed: 4, queue: [2, 7] })).toBeNull();
  });

  it("stays on the answered session when nothing else waits", () => {
    expect(at({ open: 4, followed: 4, queue: [], pressed: true })).toBeNull();
  });

  it("never moves while you're typing", () => {
    expect(at({ open: 4, followed: 4, queue: [2], typing: true, pressed: true })).toBeNull();
    expect(at({ queue: [2], typing: true })).toBeNull();
  });

  it("never moves away from a session you picked", () => {
    expect(at({ open: 9, followed: 4, queue: [2], pressed: true })).toBeNull();
    expect(at({ open: 9, followed: null, queue: [2], pressed: true })).toBeNull();
  });
});
