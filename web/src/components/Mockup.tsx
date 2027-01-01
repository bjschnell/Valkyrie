import { useEffect, useRef, useState, type ReactNode } from "react";
import { waitingMockups } from "../lib/mockup";
import { HOME } from "../lib/fleet";
import { age } from "../lib/time";
import type { Item, StepProof, WorkStep } from "../proto";
import { answerMockup, bootOn, stepPicture, toast, useApp } from "../store";
import { useGoOn, useSettling } from "./goOn";
import { useSteps } from "./WorkSteps";

/** What should change, as it's typed: kept by item, so closing its card loses nothing. */
const asking = new Map<string, string>();

/** How long a newer mockup is on screen before a tap meant for the last one counts. */
const SETTLE = 1000;

/** A mockup to answer: what's shown of it, and its buttons, as a row or one by one. */
interface ToAnswer {
  section: ReactNode;
  dock: ReactNode;
  primary: ReactNode;
  second: ReactNode;
}

/**
 * A mockup waiting on you (#734), on its item's card: every picture and link since your
 * last answer, which one answer covers. `dock` takes the place of the card's own buttons
 * where it's read, the item being accepted first. Approving it goes on to the next agent
 * that needs you (#762). `session`: shown in that one's catch-up, and not on a card.
 */
export function useMockup(item: Item, host: string, session: number | null = null): ToAnswer {
  const goOn = useGoOn();
  const landing = useSettling();
  const boot = useApp((s) => bootOn(s, host));
  const now = useApp((s) => s.now);
  const key = `${item.id}@${host}`;
  const closed = item.status === "shipped" || item.status === "dropped";
  const mockup = item.steps?.mockup;
  const due = !closed && mockup?.state === "waiting" ? mockup : null;
  const { of, failed } = useSteps(item, host, !!due);
  const [text, setTextNow] = useState(() => asking.get(key) ?? null);
  const setText = (t: string | null) => {
    if (t === null) asking.delete(key);
    else asking.set(key, t);
    setTextNow(t);
  };
  const [busy, setBusy] = useState(false);
  const [sent, setSent] = useState(0);
  const [pictures, setPictures] = useState<Record<string, boolean>>({});
  // The mockup that was on screen, and the one that took its place.
  const seen = useRef(0);
  const [newer, setNewer] = useState(0);
  const [settling, setSettling] = useState(false);

  const waiting = due && of ? waitingMockups(of.steps, of.answers) : [];
  // What an answer names is what's drawn here, never one still on its way.
  const step = waiting[0]?.id ?? 0;
  useEffect(() => {
    if (!step) return;
    const was = seen.current;
    seen.current = step;
    if (!was || was === step || was === sent) return;
    setNewer(step);
    setSettling(true);
    const t = setTimeout(() => setSettling(false), SETTLE);
    return () => clearTimeout(t);
  }, [step]);

  if (!due || due.step === sent) return { section: null, dock: null, primary: null, second: null };
  const proof = waiting.flatMap((s) => s.proof ?? []);
  const images = proof.filter((p): p is Extract<StepProof, { is: "image" }> => p.is === "image");
  const looked = step > 0 && step === due.step && !settling && images.every((p) => pictures[p.name]);

  const answer = async (approved: boolean) => {
    const comment = approved ? "" : (text ?? "").trim();
    setBusy(true);
    try {
      await answerMockup(item.id, step, approved, comment, host);
      setSent(step);
      setText(null);
      navigator.vibrate?.(10);
      // Not waited for: the card is done once it's saved.
      void goOn({
        of: { is: "mockup", id: item.id },
        host,
        session,
        not: host === HOME && item.boot === boot ? item.sessions : [],
        said: approved ? `Approved the mockup for #${item.number}` : `Asked for changes to #${item.number}`,
        stay: !approved,
      });
    } catch (e) {
      toast((e as Error).message);
    } finally {
      setBusy(false);
    }
  };

  const section = (
    <section className="intent intent-draft" aria-label="Mockup to approve">
      <div className="intent-head">
        <span className="accept-tag">Mockup to approve</span>
        <span className="intent-by">
          by {due.by} · {age(due.at * 1000, now)} ago
        </span>
      </div>
      {newer === step && step > 0 ? (
        <p className="mockup-new" role="status">
          This is a newer mockup. {due.by} replaced the one you were looking at, so nothing was approved.
        </p>
      ) : (
        <p className="intent-say">{item.status === "proposed" ? "Accept the item first, then this." : "The screen waits for your answer."}</p>
      )}
      {failed && <p className="intent-say">Couldn't load it.</p>}
      {waiting.map((s) => (
        <Shown key={s.id} step={s} item={item.id} host={host} onPicture={(name) => setPictures((p) => ({ ...p, [name]: true }))} />
      ))}
      {text !== null && (
        <label className="field">
          <span className="field-label">What should change</span>
          <textarea rows={3} autoFocus value={text} maxLength={1000} disabled={busy} onChange={(e) => setText(e.target.value)} />
        </label>
      )}
    </section>
  );
  if (item.status !== "open") return { section, dock: null, primary: null, second: null };
  const second =
    text === null ? (
      <button className="ghost" disabled={busy || !step} onClick={() => setText("")}>
        Ask for changes
      </button>
    ) : (
      <button className="ghost" disabled={busy} onClick={() => setText(null)}>
        Cancel
      </button>
    );
  const primary =
    text === null ? (
      <button className="primary" disabled={busy || landing || !looked} onClick={() => void answer(true)}>
        {session === null ? "Approve mockup" : "Approve and go on"}
      </button>
    ) : (
      <button className="primary" disabled={busy || !step || !text.trim()} onClick={() => void answer(false)}>
        Send to {due.by}
      </button>
    );
  const dock = (
    <div className="card-actions mockup-dock">
      {second}
      {primary}
    </div>
  );
  return { section, dock, primary, second };
}

/** One recorded mockup: its pictures as wide as the card, a phone's narrower. */
function Shown({ step, item, host, onPicture }: { step: WorkStep; item: number; host: string; onPicture: (name: string) => void }) {
  // The pictures first, whatever order they were recorded in.
  const proof = [...(step.proof ?? [])].sort((a, b) => Number(b.is === "image") - Number(a.is === "image"));
  return (
    <div className="mockup-shots">
      {step.note && <p>{step.note}</p>}
      {proof.map((p, i) =>
        p.is === "image" ? (
          <Shot key={i} item={item} host={host} name={p.name} label={p.label ?? ""} onShown={() => onPicture(p.name)} />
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
    </div>
  );
}

function Shot({ item, host, name, label, onShown }: { item: number; host: string; name: string; label: string; onShown: () => void }) {
  const [src, setSrc] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const [tall, setTall] = useState(false);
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
    <figure className={tall ? "tall" : ""}>
      {src && (
        <img
          src={src}
          alt={label || "mockup"}
          onError={() => setFailed(true)}
          onLoad={(e) => {
            setTall(e.currentTarget.naturalHeight > e.currentTarget.naturalWidth);
            onShown();
          }}
        />
      )}
      {failed && <p>Couldn't load this picture, so it can't be approved from here.</p>}
      {label && <figcaption>{label}</figcaption>}
    </figure>
  );
}
