// Reports (#450): what unattended runs left. The Inbox lists the unread ones in a
// section of their own beside Needs you, never in it. History's Reports tab holds
// home's all and each connected host's (#510). A report's page shows the run's
// final message and marks it read, and offers its job: open it, or run it again
// (#528), on the report's host. Another host's reports (#503) are tagged, with
// a page at `#/report/7@box`.
// Reply (#526) starts a chat seeded with the report.
import { useEffect, useState } from "react";
import type { JobRunRecord, RunReport, SessionInfo } from "../proto";
import { jobHash } from "../lib/jobs";
import { allReports, headline, isOutput, isPersonal, outcome, outcomeHeading, replySeed, reportFacts, reportHash, reportJob, reportSession } from "../lib/reports";
import { age } from "../lib/time";
import { usePageKeys } from "../lib/pageKeys";
import { HASH } from "../lib/routes";
import { HOME, sessionHash, sessionKey } from "../lib/fleet";
import { jobAct, jobRuns, jobsOn, readReport, toast, useApp } from "../store";
import { HostTag, openPairing, PairRow, useUnpaired } from "./Connections";
import { Facts, StateIcon } from "./bits";
import { focusComposer, setComposerDraft } from "./Composer";
import { Back } from "./icons";
import { HistoryTabs } from "./Nav";
import { Markdown } from "./Markdown";
import { EmptyState } from "./states";

/** One report as a row: its outcome's dot (color is state), job, first line, age.
 * Given its `host`, it's tagged with it, as the Inbox's session rows are. */
export function ReportRow({ r, host, picked }: { r: RunReport; host?: string; picked: boolean }) {
  const now = useApp((s) => s.now);
  return (
    <div className={`row-slot ${picked ? "picked" : ""}`} data-pick>
      <button
        className={`row run-report-row ${picked ? "picked" : ""} ${r.read ? "read" : ""}`}
        onClick={() => (location.hash = reportHash(r.id, host))}
      >
        <StateIcon state={r.ok ? "review_ready" : "blocked"} />
        <span className="row-main">
          <span className="row-name">
            {r.job} <span className="run-report-outcome">· {outcome(r)}</span>
          </span>
          <span className="row-sub">
            {host !== undefined && <HostTag host={host} />}
            {headline(r) || "no message"}
          </span>
        </span>
        <span className="row-age">{age(r.at_ms, now)}</span>
      </button>
    </div>
  );
}

/** Back from a report: where you came from, else its list. Opened from a push
 * with nothing behind it, a personal report's is Chat (#526). */
const backFrom = (r?: RunReport) => () => {
  if (history.length > 1) history.back();
  else location.hash = r && isPersonal(r) ? HASH.chat : HASH.reports;
};

/** History's Reports tab: every kept report, newest first, read or not: home's
 * and each connected host's, tagged (#510). A host to pair heads it (#554). */
export function ReportsView() {
  const home = useApp((s) => s.reports);
  const hosts = useApp((s) => s.hosts);
  const reports = allReports(
    home,
    Object.entries(hosts)
      .filter(([, h]) => h.status === "open")
      .map(([host, h]) => ({ host, reports: h.reports })),
  );
  const unpaired = useUnpaired();
  const [sel, setSel] = useState(-1);
  const pick = (i: number) => {
    const next = Math.max(0, Math.min(unpaired.length + reports.length - 1, i));
    setSel(next);
    document.querySelectorAll<HTMLElement>("[data-pick]")[next]?.scrollIntoView({ block: "nearest" });
  };
  const open = () => {
    if (sel >= 0 && sel < unpaired.length) return openPairing(unpaired[sel]);
    const r = reports[sel - unpaired.length];
    if (r) location.hash = reportHash(r.r.id, r.host);
  };
  const toInbox = () => (location.hash = HASH.inbox);
  usePageKeys("reports", {
    j: () => pick(sel + 1),
    k: () => pick(sel - 1),
    Enter: open,
    o: open,
    Escape: () => (sel >= 0 ? setSel(-1) : toInbox()),
    q: toInbox,
  });
  return (
    <div className="page">
      <header className="topbar">
        <button className="icon-btn" aria-label="Back" onClick={toInbox}>
          <Back />
        </button>
        <div className="title">
          <h1 className="title-name">Reports</h1>
          <div className="title-sub">what unattended runs left when they ended</div>
        </div>
      </header>
      <HistoryTabs />
      <main className="inbox">
        <section>
          <h2 className="section-title">
            Reports <span className="count">{reports.length}</span>
          </h2>
          <div className="list">
            {unpaired.map((host, i) => (
              <PairRow key={host} host={host} picked={i === sel} />
            ))}
            {reports.map(({ r, host }, i) => (
              <ReportRow key={sessionKey(r.id, host)} r={r} host={host} picked={unpaired.length + i === sel} />
            ))}
            {reports.length === 0 && (
              <EmptyState
                title="No reports yet"
                hint="A run started unattended (valk new --unattended JOB) files one when it ends."
              />
            )}
          </div>
        </section>
      </main>
    </div>
  );
}

// One list for "none", so the selector's answer stays the same between renders.
const NO_SESSIONS: SessionInfo[] = [];

/** The run report `id` is of, for its length, trigger and tokens: `job`'s last
 * one when it's that, else read from its history. Null until then, and for a
 * run started by hand; the page goes without. */
function useReportRun(id: number, job: string | null, host: string): JobRunRecord | null {
  const last = useApp((s) => jobsOn(s, host)?.find((v) => v.job.name === job)?.last ?? null);
  const open = useApp((s) => (host === HOME ? s.status : s.hosts[host]?.status) === "open");
  const [read, setRead] = useState<{ key: string; run: JobRunRecord | null } | null>(null);
  const isLast = last?.report === id && last.ended_ms != null;
  const key = `${id}@${host}`;
  useEffect(() => {
    if (!open || job === null || isLast) return;
    let live = true;
    jobRuns(job, host)
      .then((runs) => live && setRead({ key, run: runs.find((x) => x.report === id && x.ended_ms != null) ?? null }))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [open, job, isLast, id, host, key]);
  return isLast ? last : read?.key === key ? read.run : null;
}

/** One report on `host`: the run's final message. Opening it marks it read. A
 * scheduled job's report opens that job and runs it again, while it's there. */
export function ReportView({ id, host = HOME }: { id: number; host?: string }) {
  const far = host !== HOME;
  const r = useApp((s) => (far ? s.hosts[host]?.reports : s.reports)?.find((x) => x.id === id));
  const sessions = useApp((s) => (far ? s.hosts[host]?.sessions : s.sessions) ?? NO_SESSIONS);
  const status = useApp((s) => (far ? (s.hosts[host]?.status ?? null) : s.status));
  const jobs = useApp((s) => jobsOn(s, host));
  useEffect(() => {
    if (status === "open" && r && !r.read) void readReport(r.id, host);
  }, [status, r, host]);
  const session = r ? reportSession(r, sessions) : null;
  const openSession = () => session && (location.hash = sessionHash(session.id, host));
  // Reply (#526): a new chat on this host's Chat, its box holding the report
  // quoted, for you to add to and send.
  const reply = () => {
    if (!r) return;
    setComposerDraft(replySeed(r, host));
    location.hash = HASH.chat;
    focusComposer();
  };
  const leave = backFrom(r);
  const job = r ? reportJob(r, jobs) : null;
  const run = useReportRun(id, job, host);
  const noJob = () => toast(r ? `${r.job} isn't a scheduled job here` : "No such report");
  const openJob = () => (job ? (location.hash = jobHash(job, host)) : noJob());
  // The job page's Run now, on the report's host: running a job is the user's (#479).
  const runAgain = () => (job ? void jobAct({ do: "run", name: job, retry: false }, `${job} started`, host) : noJob());
  // The one primary button: a failed run is run again, a good one replied to.
  const again = job !== null && r?.ok === false;
  const replyButton = (
    <button className={again ? "ghost" : "primary"} onClick={reply} title="Start a chat about this report (c)">
      Reply
    </button>
  );
  const againButton = job !== null && (
    <button className={again ? "primary" : "ghost"} onClick={runAgain} title={`Start a run of ${job} now (r)`}>
      Run again
    </button>
  );
  usePageKeys("report", { q: leave, Escape: leave, s: openSession, o: openJob, r: runAgain, c: reply });
  return (
    <div className="page">
      <header className="topbar">
        <button className="icon-btn" aria-label="Back" onClick={leave}>
          <Back />
        </button>
        <div className="title">
          <h1 className="title-name">{r ? r.job : "Report"}</h1>
          {r && <div className="title-sub">Report</div>}
        </div>
      </header>
      <main className="inbox run-report">
        {!r && far && status !== "open" ? (
          <EmptyState
            title={status === null ? `Not paired with ${host}` : `Connecting to ${host}…`}
            hint="Its reports come from its own connection."
            action={{ label: "Hosts", run: () => (location.hash = HASH.connections) }}
          />
        ) : !r ? (
          <EmptyState
            title="No such report"
            hint="It may have been cleared: read reports are kept for 30 days."
            action={{ label: "All reports", run: () => (location.hash = HASH.reports) }}
          />
        ) : (
          <>
            <div className="run-report-head">
              <p className={`run-report-state ${r.ok ? "" : "failed"}`}>
                <StateIcon state={r.ok ? "review_ready" : "blocked"} /> {outcomeHeading(r)}
              </p>
              <div className="job-actions">
                {session && (
                  <button className="ghost" onClick={openSession} title="The run's session, still open (s)">
                    Session
                  </button>
                )}
                {job && (
                  <button className="ghost" onClick={openJob} title={`${job}'s page: its schedule and runs (o)`}>
                    Open job
                  </button>
                )}
                {again ? replyButton : againButton}
                {again ? againButton : replyButton}
              </div>
            </div>
            <Facts facts={reportFacts(r, run, host)} />
            {!r.message ? (
              <p className="run-report-empty">The run left no message.</p>
            ) : isOutput(r) ? (
              <>
                <h2 className="run-report-label">Last lines of output</h2>
                <pre className="run-report-output" tabIndex={0}>
                  {r.message}
                </pre>
              </>
            ) : (
              <article className="run-report-body">
                <Markdown text={r.message} />
              </article>
            )}
          </>
        )}
      </main>
    </div>
  );
}
