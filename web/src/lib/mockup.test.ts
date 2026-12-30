import { describe, expect, it } from "vitest";
import type { StepApproval, WorkStep } from "../proto";
import { isMockup, waitingMockups } from "./mockup";

const image = { is: "image", name: "1.png", label: "desktop" } as const;
const step = (id: number, more: Partial<WorkStep> = {}): WorkStep => ({ id, kind: "mockup", by: "claude", at: 0, outcome: "done", proof: [image], ...more });
const answer = (of: number, approved: boolean): StepApproval => ({ step: of, approved, comment: "", at: 0 });

describe("mockups waiting on you", () => {
  const ids = (steps: WorkStep[], answers: StepApproval[] = []) => waitingMockups(steps, answers).map((s) => s.id);

  it("are every one since the last answer, the newest first", () => {
    const all = [step(1), step(2, { kind: "tests" }), step(3)];
    expect(ids(all)).toEqual([3, 1]);
    expect(ids(all, [answer(1, false)])).toEqual([3]);
    expect(ids(all, [answer(3, true)])).toEqual([]);
    expect(ids([step(1, { proof: [] })])).toEqual([]);
    expect(ids([step(4, { proof: [{ is: "link", url: "https://e.com" }] })])).toEqual([4]);
  });

  it("have a row of their own, not an intent's", () => {
    expect(isMockup({ kind: "approve", text: "approve mockup for #1" })).toBe(true);
    expect(isMockup({ kind: "approve", text: "approve intent for #1" })).toBe(false);
  });
});
