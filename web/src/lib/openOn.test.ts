import { describe, expect, it } from "vitest";
import { HASH } from "./routes";
import { startHash } from "./openOn";

describe("startHash", () => {
  it("sends a bare launch to Chat when that's the choice", () => {
    expect(startHash("", "chat")).toBe(HASH.chat);
  });
  it("leaves a bare launch on the Inbox by default", () => {
    expect(startHash("", "inbox")).toBeNull();
  });
  it("never moves an address you asked for", () => {
    for (const h of ["#/", "#/s/12", "#/report/3", "#/backlog", "#/chat/4"]) expect(startHash(h, "chat")).toBeNull();
  });
});
