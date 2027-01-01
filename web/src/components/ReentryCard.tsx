import { useEffect, useRef, useState } from "react";
import { bootOn, findSession, itemsOn, useApp } from "../store";
import { HOME } from "../lib/fleet";
import { sessionWork, workTally } from "../lib/backlog";
import { waits } from "../lib/catchUp";
import { reentry, turnEndedUnseen, turnStillEnded } from "../lib/wrap";

/** Keys that only change another key: holding one isn't typing. */
const MODIFIERS = new Set(["Shift", "Control", "Alt", "Meta", "CapsLock"]);

/** A session's re-entry card (backlog #360): opened for the first time since
 *  its turn ended, three lines over the top of its screen say what it was for,
 *  where it got to and what it needs. Plain text in the page's colors, no box
 *  and no button; gone at your first keystroke or once a new turn begins. */
export function ReentryCard({ id, host = HOME }: { id: number; host?: string }) {
  const info = useApp((s) => findSession(s, id, host));
  const items = useApp((s) => itemsOn(s, host));
  const boot = useApp((s) => bootOn(s, host));
  // Whether it earned one, decided once per session as you open it: opening
  // it marks the turn seen right after.
  const [earned, setEarned] = useState<number | null>(null);
  const decided = useRef<number | null>(null);
  useEffect(() => {
    if (!info || decided.current === id) return;
    decided.current = id;
    setEarned(turnEndedUnseen(info) ? id : null);
  }, [id, info]);
  const shown = earned === id;
  useEffect(() => {
    if (!shown) return;
    const typed = (e: Event) => {
      if (e instanceof KeyboardEvent && MODIFIERS.has(e.key)) return;
      setEarned(null);
    };
    // `input` too: a phone's keyboard may send no key events.
    window.addEventListener("keydown", typed, true);
    window.addEventListener("input", typed, true);
    return () => {
      window.removeEventListener("keydown", typed, true);
      window.removeEventListener("input", typed, true);
    };
  }, [shown]);
  // One that waits on you has its catch-up over it instead (#761).
  if (!shown || !info || !turnStillEnded(info) || waits(info)) return null;
  const work = sessionWork(items, boot, id);
  const hasWork = !!work.item || work.rows.length > 0;
  const lines = reentry(
    // Live wrap-up and state; seen as it was when you opened it.
    { ...info, status: { ...info.status, seen: false } },
    work.item ? [work.item.number, work.item.title] : null,
    hasWork ? workTally(work) : null,
  );
  if (!lines) return null;
  return (
    <div className="reentry" role="note" aria-label="Where this session got to">
      {lines.map(([label, text]) => (
        <p key={label}>
          <span className="reentry-label">{label}</span>
          <span className="reentry-text">{text}</span>
        </p>
      ))}
    </div>
  );
}
