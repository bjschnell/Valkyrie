// Alt+N (#760): one run through every session that waits on you, in Needs you's
// order, each once, ending on a page that says so. Who it goes to mirrors the TUI's
// `needing.rs`; both are tested on `needing.json`.
import { createContext } from "react";
import type { SessionInfo } from "../proto";
import { needsCount, type Attn } from "./attention";
import { HOME } from "./fleet";
import { inInbox } from "./runs";

type Listed = Pick<SessionInfo, "id" | "exited" | "stand" | "status" | "unattended">;

const isSession = (a: Attn): a is Extract<Attn, { kind: "ask" | "stuck" | "done" }> => a.kind === "ask" || a.kind === "stuck" || a.kind === "done";

/** This machine's sessions that wait on you, each once: Needs you's sessions and moves in its order,
 * then any other whose dot says so, the longest wait first. One of `kept` counts while
 * it's blocked or stopped: opening it took it off the queue, and it still needs you. */
export function needing(list: Attn[], sessions: Listed[], kept: number[] = []): number[] {
  const live = new Map(sessions.filter((s) => s.exited === null).map((s) => [s.id, s]));
  const out = new Set<number>();
  for (const a of list) {
    if (a.host !== HOME) continue;
    if (isSession(a) && live.has(a.item.session)) out.add(a.item.session);
    // An agent at work again has its move back, whatever it left before.
    if (a.kind === "move") for (const id of a.move.sessions ?? []) if (live.get(id)?.stand === "needs_you") out.add(id);
  }
  const rest = [...live.values()].filter(
    (s) => !s.unattended && (s.stand === "needs_you" || ((s.stand === "blocked" || s.stand === "stopped") && kept.includes(s.id))),
  );
  rest.sort((a, b) => a.status.since_ms - b.status.since_ms || a.id - b.id);
  for (const s of rest) out.add(s.id);
  return [...out];
}

/** Where a run last landed, and every session it has shown, the one it began in too. */
export interface Run {
  at: number;
  shown: number[];
}

export type Step =
  | { to: "session"; run: Run }
  /** Everyone has been shown. */
  | { to: "end"; shown: number[] }
  /** Nobody to go to; `here` says the open one does need you. */
  | { to: "nowhere"; here: boolean };

/** What Alt+N does, on session `here`. A run goes on while you are where it left you;
 * anywhere else starts one. */
export function step(run: Run | null, here: number | null, waiting: number[]): Step {
  const on = run !== null && run.at === here;
  const shown = on ? run.shown : here === null ? [] : [here];
  const next = waiting.find((id) => !shown.includes(id));
  if (next !== undefined) return { to: "session", run: { at: next, shown: [...shown, next] } };
  return on ? { to: "end", shown } : { to: "nowhere", here: here !== null && waiting.includes(here) };
}

/** Alt+N for a button to press (#761): who it would go to, or whether the run is over. */
export interface UpNext {
  to: number | "end" | null;
  go: () => void;
  /** Goes there after a button's answer (#762), which shows there as `said`; with nobody
   * to go to you stay, and it says so here. `not` are sessions just answered elsewhere. */
  on: (said: string, not?: number[]) => void;
}
export const UpNextContext = createContext<UpNext>({ to: null, go: () => {}, on: () => {} });

/** The agents at work, in tab order. */
export const atWork = <S extends Listed & Pick<SessionInfo, "kind">>(sessions: S[]): S[] =>
  sessions.filter((s) => s.exited === null && inInbox(s) && (s.stand && s.stand !== "unknown" ? s.stand === "working" : s.status.state === "working"));

/** What Alt+N says with nobody to go to. */
export const nobody = (here: boolean, working: number): string =>
  `${here ? "No other agent needs you" : "No agent needs you"}${working ? ` · ${working} still working` : ""}`;

/** What waits on you apart from the sessions `waiting`: decisions, filed items, another host's. */
export const onHome = (list: Attn[], waiting: number[]): number =>
  needsCount(list.filter((a) => !(a.host === HOME && (isSession(a) || (a.kind === "move" && (a.move.sessions ?? []).some((id) => waiting.includes(id)))))));
