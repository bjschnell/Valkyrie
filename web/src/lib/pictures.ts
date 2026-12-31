// What a session's agent showed (#744), and the mockups on its item (#734), as the one
// list its side pane has. The TUI lists the same (crates/valkyrie-tui/src/pictures.rs).
import type { Item, Picture, StepApproval, WorkStep } from "../proto";
import { mockupWaits, waitingMockups } from "./mockup";

export interface Shot {
  /** Names it within its session: the pane reopens on it. */
  key: string;
  kind: "picture" | "page" | "link";
  label: string;
  /** Milliseconds since the epoch. */
  at: number;
  /** A link's address. */
  url?: string;
  /** The id of a picture or page shown in the session. */
  picture?: number;
  /** The item it's a mockup for, and its image's stored name. */
  mockup?: { item: number; number: number; name: string; waits: boolean };
}

const web = (url: string) => /^https?:\/\//i.test(url);

/** What was shown in the session; a kind this build doesn't know is left out. */
export function shown(pictures: Picture[]): Shot[] {
  return pictures.flatMap((p): Shot[] => {
    const base = { key: `p${p.id}`, label: p.label, at: (p.at ?? 0) * 1000 };
    if (p.kind === "picture" || p.kind === "page") return [{ ...base, kind: p.kind, picture: p.id }];
    return p.kind === "link" && web(p.url ?? "") ? [{ ...base, kind: "link", url: p.url }] : [];
  });
}

/** `item`'s mockups: those waiting on you, or else the newest one. */
export function mockups(item: Item, steps: WorkStep[], answers: StepApproval[]): Shot[] {
  const newest = item.steps?.mockup?.step;
  const waits = mockupWaits(item);
  const from = waits ? waitingMockups(steps, answers) : steps.filter((s) => s.id === newest);
  return from.flatMap((s) =>
    (s.proof ?? []).flatMap((p, i): Shot[] => {
      const base = { key: `m${item.id}.${s.id}.${i}`, at: s.at * 1000 };
      const mockup = { item: item.id, number: item.number, name: p.is === "image" ? p.name : "", waits };
      if (p.is === "image") return [{ ...base, kind: "picture", label: p.label || "mockup", mockup }];
      return p.is === "link" && web(p.url) ? [{ ...base, kind: "link", label: p.url, url: p.url, mockup }] : [];
    }),
  );
}

/** Both, the newest first; a mockup's pictures stay in their order. */
export const merged = (a: Shot[], b: Shot[]): Shot[] => [...a, ...b].sort((x, y) => y.at - x.at);

/** Under its name: what it is, or whose mockup, and how that stands. */
export function shotSays(s: Shot, age: string): string {
  if (!s.mockup) return `${s.kind} · ${age}`;
  return `#${s.mockup.number} · ${s.mockup.waits ? "waiting on you" : `mockup · ${age}`}`;
}
