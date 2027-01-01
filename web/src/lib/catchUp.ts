// The catch-up at the top of a session that waits on you (#761): what it was about,
// from its wrap-up, Needs you and the backlog. Mirrors `valkyrie_proto::catchup`; both
// are tested on `catchup.json`.
import type { Item, Move, SessionInfo } from "../proto";
import { chainAfter, refFrom } from "./backlog";
import { standing } from "./stand";

/** How many of the items it frees up are named; the rest are a count. */
const NAMED = 3;

/** Each part is null when nothing is known of it, never a guess. */
export interface CatchUp {
  /** What its agent last said it got done. */
  soFar: string | null;
  /** Its agent's own question, or its moves in Needs you, in the words there. */
  asks: string | null;
  /** It can't go on by itself: why. */
  stopped: string | null;
  /** The items that wait on its own; null without one. */
  frees: string | null;
}

type Standing = Pick<SessionInfo, "exited" | "stand" | "status" | "unattended">;
const STOPPED = ["blocked", "stopped", "interrupted", "stale"];
const stopped = (s: Standing) => STOPPED.includes(standing(s).look);

/** Whether `s` waits on you, so it has a catch-up. Alt+N goes to the same ones, and to
 * a plain terminal's bell, which has nothing to catch up on. */
export const waits = (s: Standing): boolean =>
  s.exited === null && !s.unattended && s.status.ask !== "bell" && (standing(s).look === "needs_input" || stopped(s));

/** Its agent is at work, or will be once its limit is over: with your answer, if you gave one. */
export const atIt = (s: Standing): boolean => ["working", "paused"].includes(s.stand && s.stand !== "unknown" ? s.stand : s.status.state);

/** `item` is the one it's on, `flag` the supervisor's reason on it, if any. */
export function catchUp(s: SessionInfo, item: Item | null, items: Item[], moves: Move[], flag?: string): CatchUp {
  const closed = item?.status === "shipped" || item?.status === "dropped";
  return {
    soFar: s.wrap?.done?.trim() || null,
    ...asked(s, moves, flag),
    frees: item && !closed ? frees(item, items) : null,
  };
}

function asked(s: SessionInfo, moves: Move[], flag?: string): Pick<CatchUp, "asks" | "stopped"> {
  const { state, summary } = s.status;
  if (state === "needs_input") return { asks: summary || null, stopped: null };
  // Mid-turn or failed, what an earlier turn left isn't what it waits for.
  if (state === "review_ready" || state === "idle") {
    let said = moves.filter((m) => !m.quiet && m.sessions?.includes(s.id)).map((m) => m.text);
    // The checked ones, though there be none.
    if (!said.length) said = (s.work ? s.work.you : s.wrap?.was ? [] : s.wrap?.you) ?? [];
    // `answer: pnpm or npm?` in a list of moves; here the label says that much.
    if (said.length) return { asks: said.map((t) => t.replace(/^answer: /, "")).join(", "), stopped: null };
  }
  if (!stopped(s)) return { asks: null, stopped: null };
  return { asks: null, stopped: flag || (state === "blocked" && summary) || standing(s).word };
}

/** `2 pieces: #25 Email settings, #26 Quiet hours`. */
function frees(item: Item, items: Item[]): string {
  const behind = chainAfter(item, items);
  if (!behind.length) return "Nothing else waits on this";
  const named = behind.slice(0, NAMED).map((i) => `${refFrom(item, i.id, items)} ${i.title}`);
  const more = behind.length > NAMED ? ` and ${behind.length - NAMED} more` : "";
  return `${behind.length} piece${behind.length === 1 ? "" : "s"}: ${named.join(", ")}${more}`;
}
