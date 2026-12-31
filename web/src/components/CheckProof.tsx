import { useState, type ReactNode } from "react";
import { age } from "../lib/time";
import { STEP_LABEL, stepSays } from "../lib/workSteps";
import type { CheckProof, CheckState, PrProof, WorkStep } from "../proto";
import { useApp } from "../store";
import { by, Proof } from "./WorkSteps";

// The words beside a mark say the same.
const MARK: Record<CheckState, [sign: string, look: string]> = {
  holds: ["✓", "passed"],
  failed: ["✗", "failed"],
  stale: ["!", ""],
  reported: ["·", ""],
  none: ["○", ""],
};

const hasImage = (s: WorkStep) => (s.proof ?? []).some((p) => p.is === "image");

/** Who did it, when and where; `said` already names an older commit. */
function about(s: WorkStep, said: string, now: number): string {
  const commit = s.commit?.slice(0, 7);
  return [
    by(s.by),
    `${age(s.at * 1000, now)} ago`,
    commit && !said.includes(commit) && `at ${commit}`,
    s.dirty && !said.includes("committed") && "with uncommitted changes",
    s.note,
  ]
    .filter(Boolean)
    .join(" · ");
}

/** Its line, and under it what a tap opens and closes; just the line with nothing to open. */
function Opens({ line, start, children }: { line: ReactNode; start: boolean; children?: ReactNode }) {
  const [open, setOpen] = useState(start);
  if (!children) return line;
  return (
    <>
      <button type="button" className="as-text" aria-expanded={open} onClick={() => setOpen(!open)}>
        {line}
      </button>
      {open && children}
    </>
  );
}

/** A step besides the one its line speaks of. */
function Other({ step, item, now }: { step: WorkStep; item: number; now: number }) {
  return (
    <div className="work-step-earlier">
      <Opens
        start={hasImage(step)}
        line={
          <span>
            {STEP_LABEL[step.kind]} {stepSays(step)} <span className="work-step-sub">{about(step, "", now)}</span>
          </span>
        }
      >
        {step.proof?.length ? <Proof step={step} item={item} host="" /> : null}
      </Opens>
    </div>
  );
}

function Check({ check, of, now }: { check: CheckProof; of: PrProof; now: number }) {
  const steps = stepsOf(of, check.steps);
  const [first, ...others] = steps;
  const [sign, look] = MARK[check.state] ?? MARK.none;
  const line = (
    <span className={`pr-check ${check.state}`}>
      <span className={`work-step-mark ${look}`} aria-hidden="true">
        {sign}
      </span>
      <span>{check.check}</span>
      {check.says && <span className="pr-check-says">{check.says}</span>}
      {first && <span className="work-step-sub">{about(first, check.says, now)}</span>}
    </span>
  );
  return (
    <li>
      <Opens line={line} start={check.state === "failed" || steps.some(hasImage)}>
        {first && (first.proof?.length || others.length > 0) ? (
          <div className="work-step-proof">
            <Proof step={first} item={of.item} host="" />
            {others.map((s) => (
              <Other key={s.id} step={s} item={of.item} now={now} />
            ))}
          </div>
        ) : null}
      </Opens>
    </li>
  );
}

const stepsOf = (of: PrProof, ids: number[] | undefined) => (ids ?? []).flatMap((id) => of.steps?.find((s) => s.id === id) ?? []);

/**
 * The proof for each "Done when" line of a pull request's item, in the review run
 * (#736). It informs: Merge is the same whatever it says. The daemon judged each line
 * (crates/valkyrie-proto/src/check_proof.rs). What failed and what has images starts
 * open; the TUI says the same (crates/valkyrie-tui/src/check_proof.rs).
 */
export function CheckProofs({ proof }: { proof: PrProof }) {
  const now = useApp((s) => s.now);
  const checks = proof.checks ?? [];
  const loose = stepsOf(proof, proof.loose);
  const holding = checks.filter((c) => c.state === "holds").length;
  return (
    <section className="pr-proof" aria-label="Done when">
      <h3>{proof.error ? "Done when" : `Done when: ${holding} of ${checks.length} passed on the latest commit`}</h3>
      {proof.error && <p className="review-run-warn">Couldn't read the proof: {proof.error}</p>}
      {proof.unaccepted && <p className="work-step-sub">You haven't accepted these lines.</p>}
      {proof.change_waits && <p className="review-run-warn">A change to its intent waits on you. Merging ships it without that.</p>}
      <ul>
        {checks.map((c, i) => (
          <Check key={i} check={c} of={proof} now={now} />
        ))}
      </ul>
      {loose.length > 0 && (
        <div className="pr-proof-loose">
          <Opens start={false} line={<span className="work-step-sub">Not tied to a line: {proof.loose_says}</span>}>
            <div className="work-step-proof">
              {loose.map((s) => (
                <Other key={s.id} step={s} item={proof.item} now={now} />
              ))}
            </div>
          </Opens>
        </div>
      )}
    </section>
  );
}
