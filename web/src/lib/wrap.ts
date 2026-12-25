// An agent's wrap-up (`valk wrap`, backlog #354): the row's text, your move first.
// Mirrors `Wrap::line` and `wrap::shown` in crates/valkyrie-proto/src/wrap.rs.
import type { AgentState, CloseOut, SessionInfo, Work, WorkSide, Wrap } from "../proto";

/** "you: merge PR #381 · 2 left · phase 1 done", or "all clear · rewrote phone.md". */
export function wrapLine(w: Wrap): string {
  const parts: string[] = [];
  const you = w.you ?? [];
  const left = w.left ?? [];
  if (you.length) parts.push(`you: ${you.join(", ")}`);
  if (left.length) parts.push(`${left.length} left`);
  if (!parts.length) parts.push("all clear");
  if (w.done) parts.push(w.done);
  let line = parts.join(" · ");
  if (w.next) line += ` (next: ${w.next})`;
  return line;
}

/** What a row says in place of its summary, once the turn ended and until the
 *  next one began: the daemon's checked line (backlog #355), else the wrap-up's. */
export function wrapShown(
  state: AgentState,
  w: Wrap | null | undefined,
  work?: Work | null,
): string | null {
  if (state !== "review_ready" && state !== "idle") return null;
  if (work?.line) return work.line;
  if (!w || w.was) return null;
  return wrapLine(w);
}

/** The close-out a row offers now (backlog #362): only once its turn ended and
 *  no turn began since. Mirrors `wrap::close_out`. */
export function closeOut(state: AgentState, work: Work | null | undefined): CloseOut | null {
  if (state !== "review_ready" && state !== "idle") return null;
  return work?.close ?? null;
}

const SIDE: Record<WorkSide, string> = { asked_you: "asked you", stalled: "stalled", parked: "parked" };

/** Whether a session's turn ended since anyone looked, with no turn since: what
 *  earns it a re-entry card as you open it (backlog #360). */
export function turnEndedUnseen(info: SessionInfo): boolean {
  return info.exited == null && !info.status.seen && turnStillEnded(info);
}

/** No new turn began since the card was set: it still says where things are. */
export function turnStillEnded(info: SessionInfo): boolean {
  const state = info.status.state;
  return info.exited == null && (state === "review_ready" || state === "idle") && !info.wrap?.was;
}

/** A re-entry card's lines, labelled, the empty ones left out. */
export type Reentry = [label: "Goal" | "Got to" | "Needs", text: string][];

/** The re-entry card for a session whose turn ended unseen (backlog #360): its
 *  item (else the first prompt you typed), the stage and what it got done with
 *  the fact-check's marks, then what's on you, what's left and the backlog's
 *  tally. Without a wrap-up, the guessed summary says where it got to. Mirrors
 *  `wrap::reentry`. */
export function reentry(
  info: SessionInfo,
  item: [number, string] | null,
  tally: string | null,
): Reentry | null {
  if (!turnEndedUnseen(info)) return null;
  const wrap = info.wrap ?? null;
  const work = info.work ?? null;
  const goal = item ? `#${item[0]} ${item[1]}` : info.goal || null;
  const got: string[] = [];
  const stage = work?.stage ?? wrap?.stage;
  if (stage) got.push(stage.replace(/_/g, "-"));
  if (work?.side) got.push(SIDE[work.side]);
  if (wrap?.done) got.push(wrap.done);
  else if (!wrap && info.status.summary) got.push(info.status.summary);
  got.push(...(work?.marks ?? []));
  // The checked moves, though there be none: a merge that waits is left out of them.
  const you = (work ?? wrap)?.you ?? [];
  const needs: string[] = [];
  if (you.length) needs.push(`you: ${you.join(", ")}`);
  if (wrap?.left?.length) needs.push(wrap.left.join(" "));
  if (tally) needs.push(tally);
  const lines: Reentry = [];
  if (goal) lines.push(["Goal", goal]);
  if (got.length) lines.push(["Got to", got.join(" · ")]);
  if (needs.length) lines.push(["Needs", needs.join(" · ")]);
  return lines.length ? lines : null;
}
