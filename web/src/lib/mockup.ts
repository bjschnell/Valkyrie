// Mockups waiting on the user (#734). Mirrors crates/valkyrie-proto/src/mockup.rs, with
// the same cases in its tests.
import type { Move, StepApproval, WorkStep } from "../proto";

/** Whether a row in Needs you asks for a mockup to be looked at, and not an intent. */
export const isMockup = (m: Pick<Move, "kind" | "text">) => m.kind === "approve" && m.text.startsWith("approve mockup");

/** Whether `step` is a mockup with something to look at. */
const viewable = (s: WorkStep) => s.kind === "mockup" && s.outcome === "done" && (s.proof ?? []).some((p) => p.is === "image" || p.is === "link" || p.is === "text");

/** What one answer covers, the newest first: every mockup since the last answer. */
export function waitingMockups(steps: WorkStep[], answers: StepApproval[]): WorkStep[] {
  const answered = (s: WorkStep) => answers.some((a) => a.step === s.id);
  const all = steps.filter(viewable).reverse();
  const last = all.findIndex(answered);
  return last < 0 ? all : all.slice(0, last);
}
