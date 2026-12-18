// Reports (#450): what an unattended run left when it ended, a scheduled job's
// or one started by hand. They're listed apart from Needs you and never count
// on the badge. A report is read once it's opened, and read ones leave the
// Inbox for History's Reports tab.
import type { RunReport, SessionInfo } from "../proto";

/** The reports the Inbox lists: unread ones, newest first. */
export const unreadReports = (reports: RunReport[]) => reports.filter((r) => !r.read);

/** A report's outcome, in a word or a few: "done", "asked a question", "exited 1". */
export const outcome = (r: RunReport) => (r.ok ? "done" : (r.why ?? "failed"));

/** The message's first line with words on it, for a row. */
export function headline(r: RunReport): string {
  return r.message.split("\n").map((l) => l.trim()).find((l) => l.length > 0) ?? "";
}

/** The session the run was, while it's still there. After a daemon restart another
 * session may have its id: it's the run's only if it started when the run did. */
export const reportSession = (r: RunReport, sessions: SessionInfo[]) =>
  sessions.find((s) => s.id === r.session && (r.started === 0 || s.created_unix === r.started)) ?? null;

/** A report's own page. */
export const reportHash = (id: number) => `#/report/${id}`;
