// An agent's wrap-up (`valk wrap`, backlog #354): the row's text, your move first.
// Mirrors `Wrap::line` and `wrap::shown` in crates/valkyrie-proto/src/wrap.rs.
import type { AgentState, Wrap } from "../proto";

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

/** What a row says in place of its summary: the wrap-up, once the turn ended and
 *  until the next one began. */
export function wrapShown(state: AgentState, w: Wrap | null | undefined): string | null {
  if (!w || w.was || (state !== "review_ready" && state !== "idle")) return null;
  return wrapLine(w);
}
