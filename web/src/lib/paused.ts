import type { AgentStatus } from "../proto";

/** When a paused session's window resets, in local time: `00:20` within the day,
 * `Thu 08:00` when it's a day or more off. `null` when the quota didn't say. */
export function resetsAt(s: Pick<AgentStatus, "state" | "resets_at">, nowMs: number): string | null {
  return s.state !== "paused" || s.resets_at == null ? null : resetTime(s.resets_at, nowMs);
}

/** A quota window's reset (seconds) in local time, the day too when it's a day or more off. */
export function resetTime(resetsAt: number, nowMs: number): string {
  const at = resetsAt * 1000;
  const time: Intl.DateTimeFormatOptions = { hour: "2-digit", minute: "2-digit" };
  return at - nowMs >= 86_400_000
    ? new Date(at).toLocaleString(undefined, { weekday: "short", ...time })
    : new Date(at).toLocaleTimeString(undefined, time);
}
