// The supervisor page (backlog #180). What it waits on you for is in the Inbox's
// attention queue (lib/attention.ts, #251).
import type { PrApproval, WatchedPr } from "../proto";
import { age } from "./time";

/** The Pull requests section's line: `2 PRs · read 2m ago · next in 3m`. `nowMs` in
 * ms, the poll's times in seconds. */
export function watchLine(w: { prs: unknown[]; polled_at?: number; next_at?: number; on: boolean }, nowMs: number): string {
  // They're read all the same, for the lists of them (#800).
  if (!w.on) return "off: it takes no steps";
  if (w.polled_at === undefined) return "the poll hasn't run yet";
  const n = `${w.prs.length} PR${w.prs.length === 1 ? "" : "s"}`;
  const read = `read ${age(w.polled_at * 1000, nowMs)} ago`;
  const next = w.next_at !== undefined && w.next_at * 1000 > nowMs ? ` · next in ${age(nowMs, w.next_at * 1000)}` : "";
  return `${n} · ${read}${next}`;
}

const APPROVAL: Record<PrApproval["state"], string> = {
  draft: "draft",
  waiting: "waiting for review",
  changes_requested: "changes requested",
  approved: "approved",
  not_needed: "no review needed",
};

/** Where a pull request's review and checks are (#800), worded as the TUI does
 * (`WatchedPr::progress`): "approved · 5 of 8 checks done, started 3m ago". Empty from
 * a daemon that says neither. */
export function progress({ approval, checks }: Pick<WatchedPr, "approval" | "checks">, nowMs: number): string {
  const parts: string[] = [];
  if (approval) {
    const from = approval.from ?? [];
    const whom = from.length ? ` from ${from.join(", ")}` : ", nobody asked yet";
    parts.push(APPROVAL[approval.state] + (approval.state === "waiting" ? whom : ""));
  }
  if (checks) {
    const since = checks.started_at != null ? `, started ${age(checks.started_at * 1000, nowMs)} ago` : "";
    parts.push(checks.total ? `${checks.done} of ${checks.total} checks done${since}` : "no checks");
  }
  return parts.join(" · ");
}
