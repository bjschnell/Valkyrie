// Whose move a session is, for its dot and word wherever it's listed (backlog #757).
// The daemon works it out from Flow and Needs you (`SessionInfo::stands` in
// crates/valkyrie-proto/src/lib.rs); without its word, for a chat or an older
// daemon, the agent's own state says it.
import { stateLabel, type AgentState, type SessionInfo, type Stand } from "../proto";

/** The `state-text-*` class a dot and its word wear. */
export type Look = AgentState | "stopped";

const LOOK: Record<Stand, Look> = {
  needs_you: "needs_input",
  blocked: "blocked",
  stopped: "stopped",
  working: "working",
  waiting: "working",
  paused: "paused",
  resting: "idle",
  done: "review_ready",
  exited: "exited",
  unknown: "unknown",
};

const WORD: Partial<Record<Stand, string>> = { needs_you: "needs you", waiting: "waiting", stopped: "stopped" };
const STUCK: AgentState[] = ["blocked", "interrupted", "stale"];

/** A session's dot and the word beside it. */
export function standing(s: Pick<SessionInfo, "exited" | "status" | "stand">): { look: Look; word: string } {
  const { state } = s.status;
  if (s.exited !== null) return { look: "exited", word: stateLabel("exited") };
  // One from a newer daemon says nothing here.
  const look = s.stand && s.stand !== "unknown" ? LOOK[s.stand] : undefined;
  if (!s.stand || !look) return { look: state, word: stateLabel(state) };
  // The agent's own state says more where it's the reason.
  if (s.stand === "needs_you" && state === "needs_input") return { look, word: stateLabel(state) };
  if ((s.stand === "blocked" || s.stand === "stopped") && STUCK.includes(state)) return { look, word: stateLabel(state) };
  return { look, word: WORD[s.stand] ?? stateLabel(look as AgentState) };
}

/** Whether its name is lit: it waits on you, or it's in the queue and nobody else has
 * it. Mirrors `SessionInfo::lit`. */
export function lit(s: Pick<SessionInfo, "exited" | "stand">, queued: boolean): boolean {
  if (s.exited !== null) return queued;
  if (s.stand === "needs_you") return true;
  return queued && s.stand !== "waiting" && s.stand !== "working" && s.stand !== "paused";
}
