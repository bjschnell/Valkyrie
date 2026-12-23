// Reports (#450): what an unattended run left when it ended, a scheduled job's
// or one started by hand. They're listed apart from Needs you and never count
// on the badge. A report is read once it's opened, and read ones leave the
// Inbox for History's Reports tab.
import type { JobView, RunReport, SessionInfo } from "../proto";
import { HOME } from "./fleet";
import { atHost, HOST_RE } from "./routes";

/** The reports the Inbox lists: unread ones, newest first. */
export const unreadReports = (reports: RunReport[]) => reports.filter((r) => !r.read);

/** A report and the host it's on (#503): ids are only unique on one daemon. */
export interface HostReport {
  r: RunReport;
  host: string;
}

/** Home's reports and each connected far host's that pass `keep`, merged
 * newest first, each tagged by its host. */
function merged(
  home: RunReport[],
  far: { host: string; reports: RunReport[] }[],
  keep: (r: RunReport) => boolean,
): HostReport[] {
  const all = [
    ...home.filter(keep).map((r) => ({ r, host: HOME })),
    ...far.flatMap(({ host, reports }) => reports.filter(keep).map((r) => ({ r, host }))),
  ];
  return all.sort((a, b) => b.r.at_ms - a.r.at_ms);
}

/** The Inbox's reports: home's unread ones and each connected far host's,
 * merged newest first, each tagged by its host. */
export const inboxReports = (home: RunReport[], far: { host: string; reports: RunReport[] }[]) =>
  merged(home, far, (r) => !r.read);

/** History's Reports tab (#510): every kept report, read or not, home's and each
 * connected far host's, merged newest first, each tagged by its host. */
export const allReports = (home: RunReport[], far: { host: string; reports: RunReport[] }[]) =>
  merged(home, far, () => true);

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

/** The job a report is a run of, by name, if it's among `jobs` on the report's
 * host (#528): its `job_name`, which the daemon that ran it sets; or, on an
 * older host's report, its label, or the label less a fallback run's
 * " (fallback …)". Null for a run started by hand, a job that's gone, or jobs
 * not read yet. */
export function reportJob(r: RunReport, jobs: JobView[] | null): string | null {
  if (!jobs) return null;
  const has = (name: string) => jobs.some((v) => v.job.name === name);
  if (r.job_name != null) return has(r.job_name) ? r.job_name : null;
  if (has(r.job)) return r.job;
  const base = r.job.replace(/ \(fallback [^)]*\)$/, "");
  return base !== r.job && has(base) ? base : null;
}

/** A report's own page, on `host` (`#/report/7@box` for another host's, #503). */
export const reportHash = (id: number, host: string = HOME) => `#/report/${id}${atHost(host)}`;

const REPORT = new RegExp(`^#/report/(\\d+)(?:@(${HOST_RE}))?$`);

/** The report `hash` names, and its host, or null for any other address. */
export function parseReportHash(hash: string): { id: number; host: string } | null {
  const m = REPORT.exec(hash);
  return m ? { id: Number(m[1]), host: m[2] ?? HOME } : null;
}
