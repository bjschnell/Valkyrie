import { describe, expect, it } from "vitest";
import { Slot } from "./slot";

describe("Slot", () => {
  it("gives back what its owner kept, and nothing to anyone else", () => {
    const s = new Slot<string>();
    expect(s.get("1")).toBeNull();
    s.keep("1", "docs");
    expect(s.get("1")).toBe("docs");
    expect(s.get("2")).toBeNull();
    s.keep("2", "changes");
    expect(s.get("1")).toBeNull();
    expect(s.get("2")).toBe("changes");
  });
});
