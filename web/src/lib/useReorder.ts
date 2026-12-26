// Dragging a row up or down among its siblings (#579, #638), by its grip. Pointer
// events rather than HTML drag and drop, which touch screens don't have.

import { useEffect, useRef, useState, type PointerEvent } from "react";

/** The rows a drag can go among: each with the last row drawn under it. */
export type Among<K> = { id: K; last: K }[];

interface Drag<K> {
  id: K;
  among: Among<K>;
  /** Which of `among` it would be, dropped now. */
  to: number;
}

/** How near the top or bottom edge a drag scrolls the page, and how fast at most. */
const EDGE_PX = 72;
const SPEED_PX = 14;

/** What scrolls the list: an ancestor in the split view, else the document. */
function scroller(el: HTMLElement): HTMLElement {
  for (let at = el.parentElement; at; at = at.parentElement) {
    if (at.scrollHeight > at.clientHeight && /auto|scroll/.test(getComputedStyle(at).overflowY)) return at;
  }
  return document.scrollingElement as HTMLElement;
}

/** `slot` finds a row's element. `onDrop` also gets the rows as they were when the
 * drag began, which `to` counts in: the list can change under a drag. */
export function useReorder<K extends string | number>(
  slot: (id: K) => HTMLElement | null,
  onDrop: (id: K, to: number, among: Among<K>) => void,
) {
  const [drag, setDrag] = useState<Drag<K> | null>(null);
  const y = useRef(0);
  const latest = useRef(drag);
  const show = (d: Drag<K> | null) => {
    latest.current = d;
    setDrag(d);
  };

  const aim = () => {
    const d = latest.current;
    if (!d) return;
    const to = d.among.filter((r) => {
      if (r.id === d.id) return false;
      const [top, bottom] = [slot(r.id)?.getBoundingClientRect().top, slot(r.last)?.getBoundingClientRect().bottom];
      return top !== undefined && bottom !== undefined && y.current > (top + bottom) / 2;
    }).length;
    if (to !== d.to) show({ ...d, to });
  };

  const dragging = drag !== null;
  useEffect(() => {
    if (!dragging) return;
    // Near an edge the page scrolls under the pointer, held still or not.
    const from = slot(latest.current!.id);
    const view = from && scroller(from);
    let frame = 0;
    const tick = () => {
      frame = requestAnimationFrame(tick);
      if (!view) return;
      const box = view === document.scrollingElement ? { top: 0, bottom: window.innerHeight } : view.getBoundingClientRect();
      const over = Math.min(0, y.current - box.top - EDGE_PX) + Math.max(0, y.current - box.bottom + EDGE_PX);
      if (!over) return;
      view.scrollTop += Math.max(-1, Math.min(1, over / EDGE_PX)) * SPEED_PX;
      aim();
    };
    frame = requestAnimationFrame(tick);
    // Esc drops the drag, and only that.
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopImmediatePropagation();
      show(null);
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      cancelAnimationFrame(frame);
      window.removeEventListener("keydown", onKey, true);
    };
  }, [dragging]);

  /** The line that says where it goes: over a row, or under the last one. */
  const mark = (id: K): string => {
    if (!drag) return "";
    if (id === drag.id) return "lifted";
    if (drag.among[drag.to]?.id === drag.id) return "";
    const rest = drag.among.filter((r) => r.id !== drag.id);
    if (rest[drag.to]) return rest[drag.to].id === id ? "drop-over" : "";
    return rest[rest.length - 1].last === id ? "drop-under" : "";
  };

  /** The grip's handlers, for the row `id` among `among`. */
  const grip = (id: K, among: Among<K>) => ({
    onPointerDown: (e: PointerEvent<HTMLElement>) => {
      if (e.button !== 0 || !e.isPrimary) return;
      e.preventDefault();
      e.currentTarget.setPointerCapture(e.pointerId);
      y.current = e.clientY;
      show({ id, among, to: among.findIndex((r) => r.id === id) });
    },
    onPointerMove: (e: PointerEvent<HTMLElement>) => {
      if (!latest.current) return;
      y.current = e.clientY;
      aim();
    },
    onPointerUp: () => {
      const d = latest.current;
      show(null);
      if (d) onDrop(d.id, d.to, d.among);
    },
    onPointerCancel: () => show(null),
    onLostPointerCapture: () => latest.current && show(null),
  });

  return { mark, grip };
}
