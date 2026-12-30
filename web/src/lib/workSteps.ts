// The steps an item went through, with proof (#733). Mirrors
// crates/valkyrie-proto/src/work_step.rs, with the same cases in its tests.
import type { Item, ItemKind, StepApproval, StepKind, StepProof, StepStands, StepState, WorkStep } from "../proto";

/** What `item_steps` gives. */
export interface StepsOf {
  steps: WorkStep[];
  answers: StepApproval[];
  /** Those done on a commit the item's branch isn't at any more. */
  moved: number[];
}

/** In the order work goes through them. */
export const STEP_LABEL: Record<StepKind, string> = {
  mockup: "Mockup",
  reproduce: "Reproduce",
  "failing-test": "Failing test",
  build: "Build",
  tests: "Tests",
  screenshots: "Screenshots",
  other: "Other",
};
const KINDS = Object.keys(STEP_LABEL) as StepKind[];

const EXPECTED: Record<ItemKind, StepKind[]> = {
  bug: ["reproduce", "failing-test", "tests"],
  feature: ["tests"],
  chore: ["tests"],
  debt: ["tests"],
  spike: [],
};

type Run = Extract<StepProof, { is: "run" }>;
/** The command valk ran for it, the last if several. */
export const stepRun = (s: WorkStep): Run | undefined => (s.proof ?? []).filter((p): p is Run => p.is === "run").pop();

/** Where it stands. Only `passed` is a tick, and only valk's own run earns it. */
export function stepState(s: WorkStep): StepState {
  if (s.outcome === "skipped" || s.outcome === "couldnt") return s.outcome;
  const run = stepRun(s);
  if (s.outcome !== "done" || !run) return "reported";
  // A shell's codes for a command it can't run, or can't find.
  if (run.exit === 126 || run.exit === 127) return "not_run";
  if (s.kind === "tests" || s.kind === "build") return run.exit === 0 ? "passed" : "failed";
  if (s.kind === "failing-test") return run.exit === null ? "not_run" : run.exit === 0 ? "failed" : "passed";
  return "reported";
}

const exited = (exit: number | null | undefined) => (exit == null ? "stopped by a signal" : `exited ${exit}`);

/** Where it stands in a few words: "passed", "failed, as it should", "2 images". */
export function stepSays(s: WorkStep): string {
  const run = stepRun(s);
  switch (stepState(s)) {
    case "passed":
      return s.kind === "failing-test" ? "failed, as it should" : "passed";
    case "failed":
      return s.kind === "failing-test" ? "passed, so it shows no bug" : `failed, ${exited(run?.exit)}`;
    case "not_run":
      return run?.exit == null ? "stopped before it finished" : `the command never ran (exit ${run.exit})`;
    case "skipped":
      return "skipped";
    case "couldnt":
      return s.kind === "reproduce" ? "couldn't reproduce" : "couldn't";
    default: {
      if (run) return `ran, ${exited(run.exit)}`;
      const n = (s.proof ?? []).filter((p) => p.is === "image").length;
      return n === 0 ? "reported" : n === 1 ? "1 image" : `${n} images`;
    }
  }
}

/** Each kind recorded or expected, `stands` null where nothing was: "not reported". */
export type StepRow = { kind: StepKind; stands: StepStands | null };

/** What an item shows of its steps: rows, "none" for work under way with none, or null
 * for nothing (not started, finished without any, or an older daemon's). `pieces`: it
 * has pieces, which carry the steps. */
export function stepsShown(item: Item, pieces: boolean): StepRow[] | "none" | null {
  if (!item.steps) return null;
  const expected = EXPECTED[item.kind];
  const stands = item.steps.stands ?? [];
  if (stands.length === 0) {
    const closed = item.status === "shipped" || item.status === "dropped";
    const started = !closed && (!!item.sessions?.length || !!item.pr);
    return started && !pieces && expected.length ? "none" : null;
  }
  const of = (k: StepKind) => stands.find((s) => s.kind === k) ?? null;
  // Nothing to fix or test once it can't be reproduced.
  const ended = of("reproduce")?.state === "couldnt";
  // The failing test shows the bug by itself (#735), and a mockup has screenshots due (#734).
  const due = (k: StepKind) =>
    k === "screenshots" ? !!item.steps?.mockup : k === "reproduce" ? of("failing-test")?.state !== "passed" : true;
  const wanted = (k: StepKind) => expected.includes(k) || k === "screenshots";
  return KINDS.filter((k) => of(k) || (wanted(k) && due(k) && !ended)).map((kind) => ({ kind, stands: of(kind) }));
}
