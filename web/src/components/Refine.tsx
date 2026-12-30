import { useState } from "react";
import { sessionHash } from "../lib/fleet";
import { itemHash } from "../lib/routes";
import { refineError } from "../lib/refine";
import type { Item } from "../proto";
import { refineItem, toast } from "../store";
import { Markdown } from "./Markdown";

/** Starts an agent refining item `id`, or finds the one that is, and goes to its
 * chat. Whether it did. */
export async function goRefine(id: number, agent: string, model: string | undefined, host: string, go: (hash: string) => void = (hash) => void (location.hash = hash)): Promise<boolean> {
  try {
    const session = await refineItem(id, agent, model, host);
    navigator.vibrate?.(10);
    go(sessionHash(session, host));
    return true;
  } catch (e) {
    toast(refineError((e as Error).message, host));
    return false;
  }
}

/** Refine on an open item's card (#732), beside Launch: it goes to the chat of an
 * agent that's already at it. */
export function RefineButton({ item, agent, model, host, disabled }: { item: Item; agent: string; model?: string; host: string; disabled: boolean }) {
  const [busy, setBusy] = useState(false);
  const refine = async () => {
    setBusy(true);
    await goRefine(item.id, item.refining?.agent || agent, item.refining ? undefined : model, host);
    setBusy(false);
  };
  return (
    <button className="ghost" disabled={disabled || busy} onClick={() => void refine()}>
      {busy ? "Starting…" : item.refining ? "Open refining" : "Refine"}
    </button>
  );
}

/** The pieces proposed with a draft, in full: accepted or discarded with it. */
export function Pieces({ pieces, items, host }: { pieces: Item[]; items: Item[]; host: string }) {
  if (!pieces.length) return null;
  return (
    <div className="pieces">
      <div className="intent-head">
        Proposed pieces <span className="intent-by">one pull request each</span>
      </div>
      <ul>
        {pieces.map((p) => {
          const after = (p.blocked_by ?? []).map((id) => `#${items.find((i) => i.id === id)?.number ?? id}`);
          return (
            <li key={p.id}>
              <a href={itemHash(p.id, host)}>#{p.number}</a> {p.title}
              {after.length > 0 && <span className="muted"> · after {after.join(", ")}</span>}
              {p.body && <Markdown text={p.body} />}
            </li>
          );
        })}
      </ul>
      <p className="intent-say">Accepted pieces are ready to build, so they may start on their own.</p>
    </div>
  );
}
