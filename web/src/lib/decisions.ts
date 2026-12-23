import type { Decision, DecisionCard, DecisionKind } from "../proto";
import { USER_SCOPE, scopeName } from "./scope";

/** As the session-start block ranks them (`inject::rank`). */
const RANK: Record<DecisionKind, number> = {
  constraint: 0,
  gotcha: 1,
  decision: 2,
  pattern: 3,
  fix: 4,
  policy: 5,
  skill: 6,
};

/** Whether its body goes in every session's block (ADR-0014 §1). */
export const inFull = (d: Decision) => d.kind === "constraint" || !!d.pinned;

/** Whether you can pin it: a constraint always has its body, a skill or policy
 * never, and habits are listed by title. */
export const pinnable = (d: Decision) =>
  d.project !== USER_SCOPE && !["constraint", "skill", "policy"].includes(d.kind);

/** Globs typed into a scope field, split on spaces, commas and new lines. */
export const parseScope = (text: string) =>
  text
    .split(/[\s,]+/)
    .map((g) => g.trim())
    .filter(Boolean);

/** Whether `d` waits on you for a scope (ADR-0014 §2): active, with one proposed,
 * and not also flagged as out of date, which comes first. */
export const scoping = (d: Decision) => d.status === "active" && !d.fresh?.review && !!d.proposed_scope?.length;

/** Where the Memory page files a decision: your habits on their own shelf, a
 * project's skills and policies on theirs, and every other kind as decisions. */
export type Shelf = "decisions" | "skills" | "policies" | "habits";
export const SHELVES: Shelf[] = ["decisions", "skills", "policies", "habits"];

export const shelf = (d: Decision): Shelf =>
  d.project === USER_SCOPE ? "habits" : d.kind === "skill" ? "skills" : d.kind === "policy" ? "policies" : "decisions";

/** No longer given to agents: retired, rejected, or replaced by another. Proposals
 * are neither: they wait on you in the inbox. */
export const ended = (d: Decision) => d.status === "retired" || d.status === "rejected" || d.status === "superseded";

/** Whether every word typed into a filter is in its title, body or scope. */
export function matches(words: string, ...texts: (string | undefined)[]): boolean {
  const hay = texts.join("\n").toLowerCase();
  return words
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean)
    .every((w) => hay.includes(w));
}

/** By project, as `byProject` groups them: active ones (the default), or with
 * `ended`, the ones agents no longer get, most recently changed first. */
export function byProject(list: Decision[], showEnded = false): [string, Decision[]][] {
  const groups = new Map<string, Decision[]>();
  for (const d of list.filter((d) => (showEnded ? ended(d) : d.status === "active"))) {
    groups.set(d.project, [...(groups.get(d.project) ?? []), d]);
  }
  for (const ds of groups.values()) {
    ds.sort(
      showEnded
        ? (a, b) => b.updated - a.updated || b.id - a.id
        : (a, b) =>
            Number(inFull(b)) - Number(inFull(a)) ||
            RANK[a.kind] - RANK[b.kind] ||
            b.updated - a.updated ||
            b.id - a.id,
    );
  }
  // Projects by name, your habits last.
  return [...groups.entries()].sort(([a], [b]) =>
    a === USER_SCOPE ? 1 : b === USER_SCOPE ? -1 : scopeName(a).localeCompare(scopeName(b)),
  );
}

/** How a decision reaches agents (#253): a word for its row and a line for its
 * detail. `full` when its body is in every session's block. */
export function served(d: Decision): { word: string; line: string; full: boolean } {
  if (d.status === "superseded") return { word: "replaced", line: "Replaced by another; agents no longer get it.", full: false };
  if (d.status !== "active") return { word: d.status, line: "Agents no longer get it.", full: false };
  if (d.project === USER_SCOPE) return { word: "every project", line: "Its title is in every session's block, in every project.", full: false };
  if (d.kind === "constraint") return { word: "in full", line: "Its body is in every session's block: constraints always are.", full: true };
  if (d.pinned) return { word: "pinned", line: "Its body is in every session's block: you pinned it.", full: true };
  if (d.kind === "policy") return { word: "Valkyrie", line: "Valkyrie follows it in this repository; agents aren't told it.", full: false };
  if (d.scope?.length)
    return { word: "scoped", line: `Its title is in every session's block; its body comes the first time an agent opens a file in ${d.scope.join(", ")}.`, full: false };
  if (d.kind === "skill") return { word: "on demand", line: "Its title is in every session's block; agents read the steps when they do what it covers.", full: false };
  return { word: "title", line: "Its title is in every session's block; agents read the rest when they need it.", full: false };
}

/** How a decision reached a session, from the serving log's layers (ADR-0014). */
const LAYER: Record<string, string> = {
  block: "in full at start",
  title: "title at start",
  prompt: "matched a prompt",
  file: "a file in its scope",
  search: "found by a search",
  show: "read whole",
};

/** `in full at start · read whole`; a layer this build doesn't know, as the daemon says it. */
export const layerWords = (layers: string[]) => layers.map((l) => LAYER[l] ?? l).join(" · ");

/** A card's evidence, a line each, `look` when it says to look. Empty: none
 * either way. The TUI's `memory::evidence` says the same. */
export function evidence(c: DecisionCard): { text: string; look: boolean }[] {
  const out: { text: string; look: boolean }[] = [];
  const o = c.overridden;
  if (o) out.push({ text: `overridden in ${o.overridden} of the ${o.blocked} sessions it kept going since`, look: o.flagged });
  const n = c.restated?.length ?? 0;
  if (n > 0)
    out.push(
      c.restated_flagged
        ? { text: `you said it again in ${n} sessions since: it isn't landing`, look: true }
        : { text: `you said something like it again in ${n} session since`, look: false },
    );
  if (c.recurred) out.push({ text: `the failure it came from happened in ${c.recurred} sessions since`, look: true });
  if (c.churn) out.push({ text: c.churn, look: true });
  // Age, not a sign it fails.
  if (c.past_review) out.push({ text: c.past_review, look: false });
  if (c.unserved != null) out.push({ text: `no session got it in ${c.unserved} days of work`, look: true });
  return out;
}

