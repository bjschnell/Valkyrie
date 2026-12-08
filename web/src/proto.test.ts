import { describe, expect, it } from "vitest";
import { stateLabel, type AgentState } from "./proto";

describe("stateLabel", () => {
  it("names a state this build knows", () => {
    expect(stateLabel("needs_input")).toBe("needs input");
  });

  it("reads a newer daemon's state as unknown", () => {
    expect(stateLabel("dreaming" as AgentState)).toBe("unknown");
  });
});
