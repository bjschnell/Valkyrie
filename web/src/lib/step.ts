import { STEP_LABEL, type Flag, type StepAction } from "../proto";

/** A button on a flagged card: what it takes, its label, and whether it's the one offered. */
export interface StepChoice {
  action: StepAction;
  label: string;
  primary: boolean;
}

/**
 * The buttons a flagged session's card shows: the step offered, the
 * other that would fit, and leave. None until the supervisor has picked its step.
 */
export function stepChoices(flag: Flag | undefined): StepChoice[] {
  const step = flag?.step;
  if (!step) return [];
  const actions: StepAction[] = [step.action];
  if (step.alt && step.alt !== step.action) actions.push(step.alt);
  if (!actions.includes("leave")) actions.push("leave");
  return actions.map((action, i) => ({
    action,
    // Leaving a conflict between agents lets both run (backlog #350).
    // The quota holds only policies: you can still take it (#306).
    label: action === "leave" && flag?.conflict ? "Let both run" : i === 0 && step.held ? `${STEP_LABEL[action]} anyway` : STEP_LABEL[action],
    primary: i === 0 && action !== "leave",
  }));
}
