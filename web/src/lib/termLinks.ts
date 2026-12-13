/**
 * Doc and file mentions in a terminal row, as links (backlog #384): the same
 * ones the chat links ("doc 16", `valk doc read 16`, a file of the session's the
 * daemon passed), cut out of the row's styled runs.
 */
import { docRefs } from "./docs";
import { fileRefs } from "./files";
import type { Run } from "./screen";

/** What a link opens beside the session: a doc by its key, or a file by its path. */
export type TermLink = { doc: string } | { file: string };
export type LinkedRun = Run & { link?: TermLink };

/**
 * `runs` cut where their text mentions a doc, or a path `passing` maps to what
 * it opens (a file of the session's, or a doc by its docs-folder path, #385);
 * the same array when nothing does, so a row without links costs nothing.
 */
export function linkRuns(runs: Run[], passing: ReadonlyMap<string, TermLink | null> | null): LinkedRun[] {
  const text = runs.map((r) => r.text).join("");
  const found: { from: number; to: number; link: TermLink }[] = [];
  let at = 0;
  for (const r of docRefs(text)) {
    if (r.t === "doc") found.push({ from: at, to: at + r.v.length, link: { doc: r.key } });
    else if (passing) {
      let in_ = at;
      for (const f of fileRefs(r.v)) {
        const link = f.t === "file" ? passing.get(f.v) : null;
        if (link) found.push({ from: in_, to: in_ + f.v.length, link });
        in_ += f.v.length;
      }
    }
    at += r.v.length;
  }
  if (!found.length) return runs;
  const out: LinkedRun[] = [];
  let start = 0;
  for (const run of runs) {
    const end = start + run.text.length;
    // Cut the run at each link edge inside it.
    const edges = [start, end, ...found.flatMap((f) => [f.from, f.to])].filter((e) => e >= start && e <= end);
    const cuts = [...new Set(edges)].sort((a, b) => a - b);
    for (let i = 0; i + 1 < cuts.length; i++) {
      const piece: LinkedRun = { text: text.slice(cuts[i], cuts[i + 1]) };
      if (run.style) piece.style = run.style;
      const link = found.find((f) => f.from <= cuts[i] && cuts[i] < f.to)?.link;
      if (link) piece.link = link;
      out.push(piece);
    }
    start = end;
  }
  return out;
}
