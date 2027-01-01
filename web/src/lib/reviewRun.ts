// The review run (backlog #365, doc 15 G4): the merge-ready PRs, from the
// Inbox's `merge PR` moves, in the merge order the PR poll worked out.
import type { Move, WatchedPr } from "../proto";

/** The merge moves' PRs, by URL, in merge order; ones the poll has no place for last. */
export function runQueue(moves: Move[], prs: WatchedPr[]): string[] {
  const order = new Map(prs.filter((p) => p.order != null).map((p) => [p.url, p.order as number]));
  const urls: string[] = [];
  for (const m of moves) {
    if (m.kind !== "merge" || m.door.to !== "pr") continue;
    if (!urls.includes(m.door.url)) urls.push(m.door.url);
  }
  const place = (u: string) => order.get(u) ?? Number.MAX_SAFE_INTEGER;
  return urls
    .map((u, i) => ({ u, i }))
    .sort((a, b) => place(a.u) - place(b.u) || a.i - b.i)
    .map(({ u }) => u);
}

/** `queue` from `first` on, then the rest. One that isn't merge-ready is read all the same. */
export const from = (first: string | undefined, queue: string[]): string[] => (first ? [first, ...queue.filter((u) => u !== first)] : queue);

/** `PR #12` from its URL, else the URL. */
export function prLabel(url: string): string {
  const n = /\/pull\/(\d+)\/?$/.exec(url)?.[1];
  return n ? `PR #${n}` : url;
}

/** "first", "second", "third", then "4th". */
export function ordinal(n: number): string {
  return ["first", "second", "third"][n - 1] ?? `${n}th`;
}

/** What a run did, for when it ends. */
export function runSummary(merged: number, skipped: number): string {
  if (!merged && !skipped) return "Review run over";
  const parts = [merged ? `merged ${merged}` : "", skipped ? `skipped ${skipped}` : ""].filter(Boolean);
  return `Review run over: ${parts.join(", ")}`;
}
