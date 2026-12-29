// The Docs view (ADR-0021 §5): agent-level docs, then each repository's, and
// [[wikilinks]] between them. The daemon sends every path '/'-separated,
// relative to the docs folder.

import type { Doc } from "../proto";
import { clock } from "./chat";

/** The group a doc is listed under: "" for agent-level (top of the folder), the
 * repository's folder name for `repos/<name>/…`, else its first folder. */
export function groupOf(path: string): string {
  const parts = path.split("/");
  if (parts.length === 1) return "";
  if (parts[0] === "repos" && parts.length > 2) return parts[1];
  return parts[0];
}

/** Agent-level first, then each repository's by name; newest first inside each,
 * as the daemon listed them. */
export function grouped(docs: Doc[]): [string, Doc[]][] {
  const groups = new Map<string, Doc[]>();
  for (const d of docs) {
    const g = groupOf(d.path);
    const list = groups.get(g);
    if (list) list.push(d);
    else groups.set(g, [d]);
  }
  return [...groups.entries()].sort(([a], [b]) => (a === "" ? -1 : b === "" ? 1 : a.localeCompare(b)));
}

/** A doc's text without its front matter, which the list already shows. */
export function body(text: string): string {
  const t = text.replace(/\r\n/g, "\n");
  if (!t.startsWith("---\n")) return t;
  const end = t.indexOf("\n---", 3);
  if (end < 0) return t;
  const after = t.indexOf("\n", end + 4);
  return after < 0 ? "" : t.slice(after + 1).replace(/^\n/, "");
}

/** An `edited` line, `claude, #4 docs, 2026-12-27T00:13:23Z`, its time as a person
 * says it. */
export function editLine(line: string): string {
  const at = line.lastIndexOf(", ");
  const time = at < 0 ? "" : clock(line.slice(at + 2));
  return time ? `${line.slice(0, at)}, ${time}` : line;
}

/** A file's name without its folder and `.md`. */
function stem(path: string): string {
  return (path.split("/").pop() ?? path).replace(/\.md$/i, "");
}

/**
 * Where `[[target]]` goes: the key of the doc it names, by title, file name or
 * path under the folder (Obsidian's forms), or null if no listed doc goes by it.
 * Only docs the daemon listed resolve, so a wikilink can't reach anything else.
 */
export function resolver(docs: Doc[]): (target: string) => string | null {
  const by = new Map<string, string>();
  const add = (name: string, key: string) => {
    const k = name.trim().toLowerCase();
    if (k && !by.has(k)) by.set(k, key);
  };
  // Paths first: they're unique, so they win over a title another doc shares.
  for (const d of docs) if (d.key) add(d.path.replace(/\.md$/i, ""), d.key);
  for (const d of docs) if (d.key) add(stem(d.path), d.key);
  for (const d of docs) if (d.key) add(d.title, d.key);
  return (target) => {
    const name = target.split("#")[0].replace(/\.md$/i, "");
    return by.get(name.trim().toLowerCase()) ?? null;
  };
}

/** A key from the list, as a route can carry it: digits, or `p` and 16 hex. */
export function validKey(key: string): boolean {
  return /^(\d{1,10}|p[0-9a-f]{16})$/.test(key);
}

/** Longest quote the daemon keeps, in characters. */
const MAX_QUOTE = 500;

/**
 * A block's text as a comment quotes it, the way the daemon keeps it: hidden
 * characters out, on one line, cut at 500 characters. The same block gives the
 * same quote, so a comment finds its block again while the block reads the same.
 */
export function quoteOf(text: string): string {
  // Control characters and bidi overrides, as the daemon drops them.
  const shown = text.replace(/[\u0000-\u001f\u007f-\u009f\u200e\u200f\u202a-\u202e\u2066-\u2069]/g, " ");
  const line = shown.split(/\s+/).filter(Boolean).join(" ");
  const chars = [...line];
  return chars.length > MAX_QUOTE ? chars.slice(0, MAX_QUOTE).join("") + "…" : line;
}

/** How many comments each quote has, not counting closed ones. */
export function countByQuote(comments: { quote?: string | null; state: string }[]): Map<string, number> {
  const out = new Map<string, number>();
  for (const c of comments) {
    if (!c.quote || c.state === "resolved") continue;
    out.set(c.quote, (out.get(c.quote) ?? 0) + 1);
  }
  return out;
}

/** The lines of `text`, by index, that `other` has nowhere: what to mark when two
 * versions of a doc are shown side by side. Blank lines are never marked. */
export function onlyIn(text: string, other: string): Set<number> {
  const theirs = new Set(other.split("\n"));
  const out = new Set<number>();
  text.split("\n").forEach((line, i) => {
    if (line.trim() && !theirs.has(line)) out.add(i);
  });
  return out;
}

/** A run of text, or a mention of a doc by its valk-id (backlog #311). */
export type DocRef = { t: "text"; v: string } | { t: "doc"; v: string; key: string };

/**
 * A doc by its id: what `valk doc write` and `write_doc` print ("doc 8 written:
 * …"), a read or an edit of one (`valk doc read 8`), and how agents name docs in
 * what they say: "doc 8", "doc #8", "docs 14 and 15" (#383). Not "doc 2.5" or
 * "doc 8b".
 */
const ID = String.raw`#?(\d{1,10})(?![\w]|\.\d)`;
const MENTION = new RegExp(String.raw`\b(?:valk doc (?:read|edit) (\d{1,10})\b|(docs?) ${ID})`, "gi");
/** The next id in a list after "docs 14": ", 15", " and 15", ", & #16". */
const MORE = new RegExp(String.raw`(,? (?:and|&) |, ?)${ID}`, "y");

/** `text` cut where it mentions a doc by id, so each mention can open it. */
export function docRefs(text: string): DocRef[] {
  const out: DocRef[] = [];
  let at = 0;
  const push = (from: number, v: string, id: string) => {
    if (from > at) out.push({ t: "text", v: text.slice(at, from) });
    out.push({ t: "doc", v, key: String(Number(id)) });
    at = from + v.length;
  };
  for (const m of text.matchAll(MENTION)) {
    // Past a list already taken.
    if (m.index < at) continue;
    const id = m[1] ?? m[3];
    // An id of 0 is a doc that has none yet: nothing to open.
    if (Number(id) > 0) push(m.index, m[0], id);
    if (m[2]?.toLowerCase() !== "docs") continue;
    MORE.lastIndex = m.index + m[0].length;
    for (let more = MORE.exec(text); more; more = MORE.exec(text)) {
      const sep = more[1].length;
      if (Number(more[2]) > 0) push(more.index + sep, more[0].slice(sep), more[2]);
    }
  }
  if (at < text.length) out.push({ t: "text", v: text.slice(at) });
  return out;
}
