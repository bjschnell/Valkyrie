import { useEffect, useState } from "react";
import { thenRan } from "../lib/bugSteps";
import { mockupSays } from "../lib/mockup";
import { age } from "../lib/time";
import { STEP_LABEL, stepSays, stepState, stepsShown, type StepRow, type StepsOf } from "../lib/workSteps";
import type { Item, StepProof, StepState, WorkStep } from "../proto";
import { itemSteps, itemsOn, stepPicture, useApp } from "../store";

const MARK: Record<StepState, string> = { passed: "✓", failed: "✗", not_run: "·", skipped: "–", couldnt: "–", reported: "·" };

function Mark({ state }: { state: StepState | null }) {
  // The words beside it say the same.
  return (
    <span className={`work-step-mark ${state === "passed" || state === "failed" ? state : ""}`} aria-hidden="true">
      {state ? MARK[state] : "○"}
    </span>
  );
}

const took = (ms: number) => (ms < 1000 ? "in under 1s" : ms < 60_000 ? `after ${Math.round(ms / 1000)}s` : `after ${Math.floor(ms / 60_000)}m ${Math.round((ms % 60_000) / 1000)}s`);

/** An image a step kept, a tap making it as wide as the card. */
function Picture({ item, host, name, label }: { item: number; host: string; name: string; label: string }) {
  const [src, setSrc] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const [big, setBig] = useState(false);
  useEffect(() => {
    let stale = false;
    stepPicture(item, name, host).then(
      (url) => stale || setSrc(url),
      () => stale || setFailed(true),
    );
    return () => {
      stale = true;
    };
  }, [item, name, host]);
  return (
    <figure className={big ? "big" : ""}>
      {src && (
        <button type="button" className="as-text" aria-label={`${big ? "Shrink" : "Enlarge"} ${label || "image"}`} onClick={() => setBig(!big)}>
          <img src={src} alt={label || "image"} />
        </button>
      )}
      {failed && <p className="muted">Couldn't load this image.</p>}
      {label && <figcaption>{label}</figcaption>}
    </figure>
  );
}

/** What shows a step: its runs, words and images. */
export function Proof({ step, item, host }: { step: WorkStep; item: number; host: string }) {
  const proof = step.proof ?? [];
  const images = proof.filter((p): p is Extract<StepProof, { is: "image" }> => p.is === "image");
  return (
    <>
      {proof.map((p, i) =>
        p.is === "run" ? (
          <div key={i}>
            <p>
              <code>{p.command}</code> {p.exit === null ? "stopped by a signal" : `exited ${p.exit}`} {took(p.ms)}
            </p>
            {p.output && <pre>{p.output}</pre>}
          </div>
        ) : p.is === "text" ? (
          <p key={i}>{p.text}</p>
        ) : p.is === "link" ? (
          <p key={i}>
            {/^https?:\/\//i.test(p.url) ? (
              <a href={p.url} target="_blank" rel="noopener noreferrer">
                {p.url}
              </a>
            ) : (
              p.url
            )}
          </p>
        ) : null,
      )}
      {images.length > 0 && (
        <div className="work-step-images">
          {images.map((p) => (
            <Picture key={p.name} item={item} host={host} name={p.name} label={p.label} />
          ))}
        </div>
      )}
    </>
  );
}

export const by = (who: string) => (who === "human" ? "you" : who);

/** One kind of step: how it stands, and a tap away its proof and every other record of it. */
function Step({ row, of, item, host, now }: { row: StepRow; of: StepsOf | null; item: Item; host: string; now: number }) {
  const [open, setOpen] = useState(false);
  const { kind, stands } = row;
  const step = of?.steps.find((s) => s.id === stands?.step);
  // The test that failed, and how the same command did since (#735).
  const then = kind === "failing-test" ? thenRan(of?.steps ?? []) : null;
  const others = (of?.steps ?? []).filter((s) => s.kind === kind && s.id !== stands?.step && s.id !== then?.step?.id).reverse();
  const answer = of?.answers.filter((a) => a.step === stands?.step).pop();
  const about = (s: WorkStep) =>
    [
      s.note,
      by(s.by),
      `${age(s.at * 1000, now)} ago`,
      s.commit && `at ${s.commit.slice(0, 7)}`,
      s.dirty && "with uncommitted changes",
      of?.moved.includes(s.id) && "the branch has moved since",
    ]
      .filter(Boolean)
      .join(" · ");
  // A mockup is a tick once you approved it, not when it was recorded (#734).
  const mockup = mockupSays(item, stands?.step);
  const word = answer && [mockup ? "" : answer.approved ? "approved" : "changes wanted", answer.comment].filter(Boolean).join(": ");
  const line = (
    <span className="work-step-row">
      <Mark state={mockup?.state ?? stands?.state ?? null} />
      <span>{STEP_LABEL[kind]}</span>
      <span className="work-step-says">{!stands ? "not reported" : (mockup?.says ?? (step && stepSays(step)))}</span>
      {stands && <span className="work-step-sub">{step ? about(step) : `${by(stands.by)} · ${age(stands.at * 1000, now)} ago`}</span>}
      {then && (
        <span className="work-step-sub">
          <Mark state={then.state} /> {then.says}
          {then.step && ` · ${about(then.step)}`}
        </span>
      )}
      {word && <span className="work-step-sub">you: {word}</span>}
    </span>
  );
  const more = !!step?.proof?.length || others.length > 0;
  return (
    <li className={`work-step ${stands ? "" : "work-step-missing"}`}>
      {more ? (
        <button type="button" className="as-text" aria-expanded={open} onClick={() => setOpen(!open)}>
          {line}
        </button>
      ) : (
        line
      )}
      {more && open && (
        <div className="work-step-proof">
          {step && <Proof step={step} item={item.id} host={host} />}
          {then?.step && (
            <div className="work-step-earlier">
              <p>
                <Mark state={then.state} /> {then.says}
              </p>
              <Proof step={then.step} item={item.id} host={host} />
            </div>
          )}
          {others.map((s) => (
            <div key={s.id} className="work-step-earlier">
              <p>
                <Mark state={stepState(s)} /> {stepSays(s)} · {about(s)}
              </p>
              <Proof step={s} item={item.id} host={host} />
            </div>
          ))}
        </div>
      )}
    </li>
  );
}

/** An item's steps, read as it changes while `wanted`. */
export function useSteps(item: Item, host: string, wanted = true): { of: StepsOf | null; failed: boolean } {
  const [of, setOf] = useState<StepsOf | null>(null);
  const [failed, setFailed] = useState(false);
  const count = wanted ? (item.steps?.count ?? 0) : 0;
  useEffect(() => {
    if (!count) return setOf(null);
    let stale = false;
    itemSteps(item.id, host).then(
      (s) => stale || (setOf(s), setFailed(false)),
      () => stale || setFailed(true),
    );
    return () => {
      stale = true;
    };
  }, [item.id, host, count, item.updated]);
  return { of, failed };
}

/** The steps an item went through, each with its proof (#733); nothing where it has none
 * to speak of. */
export function WorkSteps({ item, host }: { item: Item; host: string }) {
  const now = useApp((s) => s.now);
  const pieces = useApp((s) => itemsOn(s, host).some((i) => i.parent === item.id));
  const shown = stepsShown(item, pieces);
  const { of, failed } = useSteps(item, host);
  if (shown === null) return null;
  return (
    <section className="work-steps" aria-label="Steps">
      <h3>{shown === "none" ? "Steps: none reported" : "Steps"}</h3>
      {shown !== "none" && (
        <ul>
          {shown.map((row) => (
            <Step key={row.kind} row={row} of={of} item={item} host={host} now={now} />
          ))}
        </ul>
      )}
      {failed && <p className="muted">Couldn't load what shows them.</p>}
    </section>
  );
}
