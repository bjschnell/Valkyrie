// Search over session history (backlog #106): the words to mark in a hit's
// snippet, and the windows to search. The daemon does the matching.

import type { SearchField, SearchHit, SearchResults } from "../proto";
import { HOME, type Reach } from "./fleet";
import type { Mismatch } from "./protocol";

/** Lower case a character at a time, as the daemon folds (a final sigma stays σ). */
export function fold(text: string): string {
  return Array.from(text, (c) => Array.from(c.toLowerCase())[0] ?? c).join("");
}

/** The query's words as the daemon reads them: lower case, a "quoted phrase" whole. */
export function terms(query: string): string[] {
  const out: string[] = [];
  query.split('"').forEach((part, i) => {
    if (i % 2 === 1) {
      const phrase = part.split(/\s+/).filter(Boolean).join(" ");
      if (phrase) out.push(fold(phrase));
    } else {
      out.push(...part.split(/\s+/).filter(Boolean).map(fold));
    }
  });
  return [...new Set(out)];
}

/** `text` cut into runs, each marked when it is one of the words (any case). */
export function marks(text: string, words: string[]): { text: string; hit: boolean }[] {
  const lower = fold(text);
  // Lower casing can change a string's length; marking needs positions to agree.
  if (lower.length !== text.length || words.length === 0) return [{ text, hit: false }];
  const hit = new Array<boolean>(text.length).fill(false);
  for (const w of words) {
    for (let at = lower.indexOf(w); at >= 0 && w; at = lower.indexOf(w, at + w.length)) {
      hit.fill(true, at, at + w.length);
    }
  }
  const out: { text: string; hit: boolean }[] = [];
  for (let i = 0; i < text.length; ) {
    let j = i;
    while (j < text.length && hit[j] === hit[i]) j++;
    out.push({ text: text.slice(i, j), hit: hit[i] });
    i = j;
  }
  return out;
}

export type SearchWindow = "1d" | "3d" | "1w" | "all";

export const WINDOWS: [SearchWindow, string][] = [
  ["1d", "a day"],
  ["3d", "3 days"],
  ["1w", "a week"],
  ["all", "everything"],
];

/** Where a window starts; `null`: as far back as the daemon keeps looking. */
export function windowStart(w: SearchWindow, now: number): number | null {
  const day = 86_400_000;
  switch (w) {
    case "1d":
      return now - day;
    case "3d":
      return now - 3 * day;
    case "1w":
      return now - 7 * day;
    case "all":
      return null;
  }
}

export function fieldLabel(f: SearchField): string {
  return f === "you" ? "you said" : f === "agent" ? "agent said" : f === "file" ? "wrote" : "about";
}

// ---- Every connected host (#495, ADR-0026 §3) ----

/** What one far host made of a search: its results, the reason it failed, or
 * why it wasn't asked (not connected: down, unpaired, on another protocol). */
export type HostAnswer =
  | { host: string; results: SearchResults }
  | { host: string; failed: string }
  | { host: string; skipped: string };

/** A search over every host: hits tagged by host, newest first. */
export interface MergedSearch {
  query: string;
  since_ms: number;
  hits: { hit: SearchHit; host: string }[];
  /** Sessions that matched on every host searched, before the limit. */
  total: number;
  /** One line per far host that didn't answer: a row, not a failure. */
  missing: { host: string; line: string }[];
}

/** Home's results and each far host's answer as one list, cut to `limit`. */
export function mergeSearch(home: SearchResults, far: HostAnswer[], limit: number): MergedSearch {
  const hits = home.hits.map((hit) => ({ hit, host: HOME }));
  let total = home.total;
  const missing: MergedSearch["missing"] = [];
  for (const a of far) {
    if ("results" in a) {
      hits.push(...a.results.hits.map((hit) => ({ hit, host: a.host })));
      total += a.results.total;
    } else if ("failed" in a) {
      missing.push({ host: a.host, line: `The search on ${a.host} failed: ${a.failed}` });
    } else {
      missing.push({ host: a.host, line: `${a.host} wasn't searched: ${a.skipped}` });
    }
  }
  // Stable, so a tie keeps home's hits first and each host's own order.
  hits.sort((a, b) => b.hit.at_ms - a.hit.at_ms);
  return { query: home.query, since_ms: home.since_ms, hits: hits.slice(0, limit), total, missing };
}

/** Why a far host isn't asked, in its connection row's words; `null` when it can be. */
export function skipReason(reach: Reach, m: Mismatch | null): string | null {
  switch (reach) {
    case "connected":
      return null;
    case "outdated":
      return !m || m.app === null
        ? "it speaks another protocol"
        : `it runs protocol ${m.daemon}, this app speaks ${m.app}`;
    case "unpaired":
      return "this browser isn't paired with it";
    case "unreachable":
      return "the home server can't reach it";
    case "connecting":
      return "still connecting";
  }
}
