import { describe, expect, it } from "vitest";
import type { SearchHit, SearchResults } from "../proto";
import { mergeSearch, marks, skipReason, terms, windowStart } from "./search";

describe("session search", () => {
  it("reads the query as the daemon does", () => {
    expect(terms('Zoom  "One   Key" zoom')).toEqual(["zoom", "one key"]);
    expect(terms('  "" ')).toEqual([]);
    // A character at a time, as the daemon folds: ΟΔΟΣ is οδοσ, not οδος.
    expect(terms("ΟΔΟΣ")).toEqual(["οδοσ"]);
  });

  it("marks every place a word appears, in any case", () => {
    expect(marks("Zoom the pane, zoom out", ["zoom", "pane"])).toEqual([
      { text: "Zoom", hit: true },
      { text: " the ", hit: false },
      { text: "pane", hit: true },
      { text: ", ", hit: false },
      { text: "zoom", hit: true },
      { text: " out", hit: false },
    ]);
    expect(marks("abc", [])).toEqual([{ text: "abc", hit: false }]);
    // Overlapping words merge into one marked run.
    expect(marks("hooked", ["hook", "oked"])).toEqual([{ text: "hooked", hit: true }]);
  });

  it("leaves the furthest window to the daemon", () => {
    expect(windowStart("3d", 10 * 86_400_000)).toBe(7 * 86_400_000);
    expect(windowStart("all", 1)).toBeNull();
  });
});

const hit = (key: string, at_ms: number) => ({ key, at_ms }) as unknown as SearchHit;
const results = (hits: SearchHit[], total = hits.length): SearchResults => ({ query: "q", since_ms: 5, until_ms: 9, hits, total });

describe("search on every host (#495)", () => {
  it("merges hits newest first, each tagged with its host, cut to the limit", () => {
    const m = mergeSearch(results([hit("a", 30), hit("b", 10)], 4), [{ host: "box", results: results([hit("a", 20), hit("c", 5)], 7) }], 3);
    expect(m.hits.map((h) => `${h.host}:${h.hit.key}`)).toEqual([":a", "box:a", ":b"]);
    expect(m.total).toBe(11);
    expect(m.query).toBe("q");
    expect(m.since_ms).toBe(5);
    expect(m.missing).toEqual([]);
  });

  it("keeps a host that failed or wasn't asked as a line, not a failure", () => {
    const m = mergeSearch(results([hit("a", 1)]), [
      { host: "box", failed: "timed out" },
      { host: "nas", skipped: "the home server can't reach it" },
    ], 30);
    expect(m.hits).toHaveLength(1);
    expect(m.missing).toEqual([
      { host: "box", line: "The search on box failed: timed out" },
      { host: "nas", line: "nas wasn't searched: the home server can't reach it" },
    ]);
  });

  it("says why a host isn't asked, in its connection row's terms", () => {
    expect(skipReason("connected", null)).toBeNull();
    expect(skipReason("outdated", { daemon: 71, app: 73 })).toBe("it runs protocol 71, this app speaks 73");
    expect(skipReason("outdated", { daemon: 71, app: null })).toBe("it speaks another protocol");
    expect(skipReason("unpaired", null)).toBe("this browser isn't paired with it");
    expect(skipReason("connecting", null)).toBe("still connecting");
  });
});
