import { useMemo, useRef, useState, type KeyboardEvent } from "react";
import { useApp } from "../store";
import { sessionWork, workLeft, workState, workTally } from "../lib/backlog";
import type { Item } from "../proto";

const OPEN_KEY = "valk.sessionWork.open";

function keptOpen(): boolean {
  try {
    return localStorage.getItem(OPEN_KEY) === "1";
  } catch {
    return false;
  }
}

function keepOpen(open: boolean) {
  try {
    localStorage.setItem(OPEN_KEY, open ? "1" : "0");
  } catch {
    // A private window: it just won't be remembered.
  }
}

const openItem = (item: Item) => (location.hash = `#/backlog/${item.id}`);
const done = (i: Item) => i.status === "shipped" || i.status === "dropped";

/** What's left of a session's work, under its title (#346): one line saying the
 * item it's on and how much is left, which opens to the required and related
 * items, each with its state. Nothing when the session has no work to show. */
export function SessionWork({ session }: { session: number }) {
  const items = useApp((s) => s.items);
  const sessions = useApp((s) => s.sessions);
  const boot = useApp((s) => s.boot);
  const work = useMemo(() => sessionWork(items, boot, session), [items, boot, session]);
  const [open, setOpen] = useState(keptOpen);
  const list = useRef<HTMLUListElement>(null);
  if (!work.item && work.rows.length === 0) return null;

  const toggle = () => {
    keepOpen(!open);
    setOpen(!open);
  };
  const left = workLeft(work);
  const clear = left === 0 && (!work.item || done(work.item));
  const head = work.item ? workState(work.item, sessions, boot) : null;

  // j/k move down the rows, Enter opens one (a button's own), Esc folds it up.
  const keys = (e: KeyboardEvent<HTMLUListElement>) => {
    const rows = [...(list.current?.querySelectorAll<HTMLButtonElement>("button") ?? [])];
    const at = rows.indexOf(document.activeElement as HTMLButtonElement);
    const go = (n: number) => rows[Math.max(0, Math.min(rows.length - 1, n))]?.focus();
    if (e.key === "j" || e.key === "ArrowDown") go(at + 1);
    else if (e.key === "k" || e.key === "ArrowUp") go(at - 1);
    else if (e.key === "Escape") {
      toggle();
    } else return;
    e.preventDefault();
    e.stopPropagation();
  };

  return (
    <section className="work" aria-label="Work in this session">
      <button className="work-head" aria-expanded={open} onClick={toggle}>
        {work.item ? (
          <>
            <span className="work-no">#{work.item.number}</span>
            <span className="work-title">{work.item.title}</span>
            {head && <span className={`work-state state-${head.state}`}>{head.word}</span>}
          </>
        ) : (
          <span className="work-title">Filed in this session</span>
        )}
        <span className={`work-tally ${clear ? "state-review_ready" : ""}`}>{workTally(work)}</span>
        <span className="work-caret" aria-hidden>
          {open ? "▾" : "▸"}
        </span>
      </button>
      {open && (
        <ul className="work-rows" ref={list} onKeyDown={keys}>
          {work.parent && (
            <li>
              <button className="work-row" onClick={() => openItem(work.parent!)}>
                <span className="work-role">part of</span>
                <span className="work-no">#{work.parent.number}</span>
                <span className="work-title">{work.parent.title}</span>
                <span className="work-state">
                  {pieceCount(work.parent, items)}
                </span>
              </button>
            </li>
          )}
          {work.rows.map(({ role, item }) => {
            const st = workState(item, sessions, boot);
            return (
              <li key={item.id}>
                <button className={`work-row ${done(item) ? "done" : ""}`} onClick={() => openItem(item)}>
                  <span className="work-role">{role}</span>
                  <span className="work-no">#{item.number}</span>
                  <span className="work-title">{item.title}</span>
                  <span className={`work-state state-${st.state}`}>{st.word}</span>
                </button>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

/** `1 of 3 done`: the parent's pieces shipped or dropped, of how many. */
function pieceCount(parent: Item, items: Item[]): string {
  const all = items.filter((i) => i.parent === parent.id);
  return `${all.filter(done).length} of ${all.length} done`;
}
