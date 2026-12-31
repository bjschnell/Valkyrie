// What an item is for, agreed before it's built (#731): the checks that say it's
// done, and which accept a card offers. The checks read as the daemon's do
// (`Item::checks`, valkyrie-proto/src/intent.rs), on the same cases.
import type { Intent, IntentEdit, IntentPart, Item, ItemChange, SeenPiece } from "../proto";

const DONE_WHEN = "done when";

const single = (s: string) => s.split(/\s+/).filter(Boolean).join(" ");

/** Whether two checks are one: the same text, case and spacing aside. */
export const sameCheck = (a: string, b: string) => single(a).toLowerCase() === single(b).toLowerCase();

/** `list` on single-spaced lines, without empty ones or one said twice. */
export function once(list: string[]): string[] {
  const out: string[] = [];
  for (const entry of list.map(single)) if (entry && !out.some((had) => sameCheck(had, entry))) out.push(entry);
  return out;
}

/** The text of `line` when it's a list entry, else null. */
function bullet(line: string): string | null {
  const m = /^\s*(?:[-*+•]|\d+[.)])(?:\s+(.*))?$/.exec(line);
  return m && (m[1] ?? "").replace(/^\[[ xX]\]/, "").trim();
}

/** What follows "Done when" when `line` opens with it as a heading, else null. */
function doneWhen(line: string): string | null {
  if (bullet(line) !== null) return null;
  const open = line.trim().replace(/^[#*_ ]+/, "");
  if (open.slice(0, DONE_WHEN.length).toLowerCase() !== DONE_WHEN) return null;
  const rest = open.slice(DONE_WHEN.length).replace(/^[*_]+/, "");
  if (rest.startsWith(":")) return rest.slice(1).replace(/^[*_]+/, "").trim();
  return rest.trim() ? null : "";
}

function bodyChecks(body: string): string[] {
  const lines = body.split(/\r?\n/);
  for (const [i, line] of lines.entries()) {
    const rest = doneWhen(line);
    if (rest === null) continue;
    if (rest) return once([rest]);
    const found: string[] = [];
    for (const l of lines.slice(i + 1)) {
      if (!l.trim()) continue;
      const text = bullet(l);
      if (text !== null) found.push(text);
      else if (found.length && /^\s/.test(l)) found[found.length - 1] += ` ${l.trim()}`;
      else break;
    }
    if (found.length) return once(found);
  }
  return [];
}

/** The checks that say `item` is done: the accepted intent's, else its body's own
 * "Done when:" list, else none. A draft's never count. */
export const checksOf = (item: Pick<Item, "body" | "intent">): string[] =>
  item.intent?.done_when?.length ? item.intent.done_when : bodyChecks(item.body ?? "");

/** What a card's Accept would accept: one thing at a time, the item before its draft
 * intent, so neither yes covers the other. */
export function accepts(item: Pick<Item, "status" | "intent_draft">): "item" | "intent" | null {
  if (item.status === "proposed") return "item";
  return item.status === "open" && item.intent_draft ? "intent" : null;
}

/** Whether a draft is a change to what's agreed (#746), and not an intent of its own. */
export const isChange = (draft: Intent | null | undefined): boolean => !!draft?.edits?.length;

const PART_NAMES: [IntentPart, string][] = [
  ["why", "Why"],
  ["see", "What you'll see"],
  ["done_when", "Done when"],
  ["not_doing", "Not doing"],
  ["assumed", "Assumed"],
];

/** A change's lines by part, in the order the parts are read. */
export const editsByPart = (change: Intent): { part: IntentPart; name: string; edits: IntentEdit[] }[] =>
  PART_NAMES.map(([part, name]) => ({ part, name, edits: (change.edits ?? []).filter((e) => e.part === part) })).filter((p) => p.edits.length > 0);

/** How many checks a change leaves as they are, as the daemon says it
 * (`Intent::checks_kept`); empty for none. */
export function checksKept(change: Intent): string {
  const now = (change.edits ?? []).flatMap((e) => (e.part === "done_when" && e.now ? [e.now] : []));
  const n = (change.done_when ?? []).filter((line) => !now.some((l) => sameCheck(l, line))).length;
  return n === 0 ? "" : n === 1 ? "1 other check stays as it is" : `${n} other checks stay as they are`;
}

/** An intent as its form holds it: a list is a line each. */
export interface IntentForm {
  why: string;
  see: string;
  done_when: string;
  not_doing: string;
  assumed: string;
}

export function formOf(i: Intent | null | undefined): IntentForm {
  const lines = (l?: string[]) => (l ?? []).join("\n");
  return { why: i?.why ?? "", see: i?.see ?? "", done_when: lines(i?.done_when), not_doing: lines(i?.not_doing), assumed: lines(i?.assumed) };
}

/** The change that saves `form`, null when nothing in it changed. `draft`: the
 * agent's draft the form opened with, which saving settles with its `pieces`. */
export function intentChange(form: IntentForm, from: Intent | null | undefined, draft: Intent | null, pieces: SeenPiece[] = []): Extract<ItemChange, { do: "intent" }> | null {
  const read = (f: IntentForm) => {
    // A pasted list keeps its bullets out of the checks.
    const list = (text: string) => once(text.split("\n").map((l) => bullet(l) ?? l));
    return { why: f.why.trim(), see: f.see.trim(), done_when: list(f.done_when), not_doing: list(f.not_doing), assumed: list(f.assumed) };
  };
  const mine = read(form);
  if (JSON.stringify(mine) === JSON.stringify(read(formOf(from)))) return null;
  return { do: "intent", intent: { ...mine, by: "", boot: 0, at: 0 }, ...(draft ? { draft, pieces } : {}) };
}
