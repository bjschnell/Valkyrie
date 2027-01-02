// What an agent asks you to accept (#745): an item, a draft intent or a plan, shown in
// its session and in Needs you as one thing. The TUI's is `asks.rs`.
import type { Ask, AskOf, AskShown, Move } from "../proto";
import { isChange } from "./intent";
import { atHost } from "./routes";

/** Names an ask on every host: there's one for each thing. */
export const askKey = (of: AskOf, host: string): string => `${of.is}${of.id}${atHost(host)}`;

/** What waits in session `id`, `picked` (its key) first. */
export function asksIn(moves: Move[], id: number, host: string, picked: string | null = null): Ask[] {
  const here = moves.flatMap((m) => (m.ask && m.ask.session === id ? [m.ask] : []));
  const first = here.find((a) => askKey(a.of, host) === picked);
  return first ? [first, ...here.filter((a) => a !== first)] : here;
}

/** What its row opens: `Read item`. */
export const askReads = (of: AskOf): string => `Read ${of.is}`;

export function askTitle(of: AskOf, shown: AskShown | null): string {
  if (of.is === "item") return "Item to accept";
  if (of.is === "plan") return "Plan to accept";
  return isChange(shown?.item?.intent_draft ?? null) ? "Change to the intent to accept" : "Draft intent to accept";
}

/** What its button does: `Accept intent and 2 pieces`. */
export function askAccepts({ ask, item, pieces }: AskShown): string {
  const n = pieces?.length ?? 0;
  const what = isChange(item?.intent_draft ?? null) && ask.of.is === "intent" ? "change" : ask.of.is;
  return `Accept ${what}${n ? ` and ${n} piece${n === 1 ? "" : "s"}` : ""}`;
}

/** What you answered, for the next agent's page: `Accepted the plan “Steps”`. */
export function askSaid({ ask, item, doc }: AskShown, accept: boolean): string {
  const it = item ? `#${item.number}` : "";
  const what = { item: it, intent: `the intent of ${it}`, plan: `the plan “${doc?.title ?? ""}”` }[ask.of.is];
  return accept ? `Accepted ${what}` : `Said not yet to ${what}`;
}
