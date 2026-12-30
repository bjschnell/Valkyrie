// The test that failed before a bug's fix, and how the same command did since (#735).
// Mirrors crates/valkyrie-proto/src/bug_steps.rs, with the same cases in its tests.
import type { StepState, WorkStep } from "../proto";
import { stepRun, stepState } from "./workSteps";

/** `step` is the later run, null where there's none. Only `passed` is a tick. */
export type Then = { step: WorkStep | null; state: StepState; says: string };

/** One command, spacing aside; one cut short when it was kept is never the same. */
const same = (a: string, b: string) => !a.endsWith("…") && a.trim().split(/\s+/).join(" ") === b.trim().split(/\s+/).join(" ");

/** How the test shown to fail did in the newest later run of its command; null where no
 * test was shown to fail. */
export function thenRan(steps: WorkStep[]): Then | null {
  const at = steps.findLastIndex((s) => s.kind === "failing-test" && stepState(s) === "passed");
  const failed = steps[at];
  const command = failed && stepRun(failed)?.command;
  if (!failed || command === undefined) return null;
  const step = steps.slice(at + 1).findLast((s) => {
    const run = stepRun(s);
    if ((s.kind !== "tests" && s.kind !== "failing-test") || s.outcome !== "done" || !run) return false;
    // 126 and 127 never ran, and one a signal stopped says nothing.
    return run.exit !== null && run.exit !== 126 && run.exit !== 127 && same(command, run.command);
  });
  if (!step) return { step: null, state: "reported", says: "not seen passing yet" };
  if (stepRun(step)?.exit !== 0) return { step, state: "failed", says: "then failed again, same command" };
  // A clean tree on one commit both times: no code changed, so it shows no fix.
  if (step.commit && step.commit === failed.commit && !step.dirty && !failed.dirty) return { step, state: "reported", says: "then passed with no code changed" };
  return { step, state: "passed", says: "then passed, same command" };
}
