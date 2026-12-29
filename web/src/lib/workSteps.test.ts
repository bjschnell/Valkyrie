import { describe, expect, it } from "vitest";
import type { Item, StepKind, WorkStep } from "../proto";
import { stepSays, stepsShown, stepState } from "./workSteps";

const step = (kind: StepKind, more: Partial<WorkStep> = {}): WorkStep => ({ id: 1, kind, by: "claude", at: 0, outcome: "done", ...more });
const ran = (kind: StepKind, exit: number | null) => step(kind, { proof: [{ is: "run", command: "t", exit, output: "", ms: 1 }] });

// The same cases as work_step.rs.
describe("a step", () => {
  it.each([
    ["tests", 0, "passed", "passed"],
    ["tests", 101, "failed", "failed, exited 101"],
    ["tests", null, "failed", "failed, stopped by a signal"],
    ["failing-test", 101, "passed", "failed, as it should"],
    ["failing-test", 0, "failed", "passed, so it shows no bug"],
    ["failing-test", null, "not_run", "stopped before it finished"],
    ["tests", 127, "not_run", "the command never ran (exit 127)"],
    ["failing-test", 126, "not_run", "the command never ran (exit 126)"],
    ["reproduce", 1, "reported", "ran, exited 1"],
  ] as const)("%s that exited %s is %s", (kind, exit, state, says) => {
    expect(stepState(ran(kind, exit))).toBe(state);
    expect(stepSays(ran(kind, exit))).toBe(says);
  });

  it("is only reported without a run of valk's own", () => {
    expect(stepState(step("tests", { proof: [{ is: "text", text: "212 passed" }] }))).toBe("reported");
    expect(stepState(step("tests"))).toBe("reported");
    expect(stepState(step("tests", { outcome: "unknown" }))).toBe("reported");
    const image = { is: "image", name: "1-1.png", label: "" } as const;
    expect(stepSays(step("screenshots", { proof: [image, image] }))).toBe("2 images");
  });

  it("says when it was left out", () => {
    expect(stepSays(step("mockup", { outcome: "skipped" }))).toBe("skipped");
    expect(stepSays(step("reproduce", { outcome: "couldnt" }))).toBe("couldn't reproduce");
  });
});

describe("an item", () => {
  const item = (more: Partial<Item>) => ({ id: 1, kind: "bug", status: "open", sessions: [3], steps: { count: 0 }, ...more }) as Item;
  const stands = (kind: StepKind, state = "passed") => ({ kind, state, step: 1, at: 0, by: "claude" }) as never;

  it("with no steps says so only while it's under way", () => {
    expect(stepsShown(item({}), false)).toBe("none");
    expect(stepsShown(item({ steps: undefined }), false)).toBeNull();
    expect(stepsShown(item({}), true)).toBeNull();
    expect(stepsShown(item({ sessions: [] }), false)).toBeNull();
    expect(stepsShown(item({ status: "shipped" }), false)).toBeNull();
    expect(stepsShown(item({ kind: "spike" }), false)).toBeNull();
  });

  it("with some names what was expected and not reported", () => {
    const rows = stepsShown(item({ steps: { count: 1, stands: [stands("tests")] } }), false) as { kind: string; stands: unknown }[];
    expect(rows.map((r) => [r.kind, !!r.stands])).toEqual([["reproduce", false], ["failing-test", false], ["tests", true]]);
    expect(stepsShown(item({ steps: { count: 1, stands: [stands("reproduce", "couldnt")] } }), false)).toHaveLength(1);
  });
});
