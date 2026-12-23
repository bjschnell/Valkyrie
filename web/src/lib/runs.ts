// Unattended runs still going (#529), a scheduled job's or one started by hand.
// A project's run is a row under the Inbox's Sessions; a personal one is Chat's,
// as its report is (#526). The daemon that owns the run decided which.
import type { RunReport, SessionInfo } from "../proto";
import { HOME } from "./fleet";

/** A personal job's run: never one of the Inbox's Sessions. One from a daemon
 * too old to say is a project's. */
export const personalRun = (s: Pick<SessionInfo, "unattended">) => s.unattended?.place === "personal";

/** What the Inbox's Sessions lists: not chats (#452), nor personal runs. */
export const inInbox = (s: Pick<SessionInfo, "kind" | "unattended">) => s.kind !== "chat" && !personalRun(s);

/** `job disk` for a run whose name doesn't say it already, as a scheduled
 * one's does (`job: disk`); null for any other session. */
export const runLabel = (s: Pick<SessionInfo, "name" | "unattended">) =>
  s.unattended && !s.name.startsWith("job: ") ? `job ${s.unattended.job}` : null;

/** Chat's Job runs: the personal ones still going, home's and each connected
 * far host's, newest first. Once a run files its report, that takes its place,
 * and opens its session. */
export function chatRuns(
  home: { sessions: SessionInfo[]; reports: RunReport[] },
  far: { host: string; sessions: SessionInfo[]; reports: RunReport[] }[],
): { s: SessionInfo; host: string }[] {
  const live = ({ sessions, reports }: { sessions: SessionInfo[]; reports: RunReport[] }, host: string) =>
    sessions
      .filter((s) => s.exited === null && personalRun(s))
      .filter((s) => !reports.some((r) => r.session === s.id && r.started === s.created_unix))
      .map((s) => ({ s, host }));
  return [...live(home, HOME), ...far.flatMap((h) => live(h, h.host))].sort(
    (a, b) => b.s.created_unix - a.s.created_unix,
  );
}
