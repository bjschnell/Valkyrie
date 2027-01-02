import { useEffect } from "react";
import { HistoryTabs } from "./Nav";
import type { WatchedPr } from "../proto";
import { base, itemNo } from "../lib/backlog";
import { HOME } from "../lib/fleet";
import { useReadPrs } from "../lib/readPrs";
import { progress, watchLine } from "../lib/supervisor";
import { openOrchestrator, supervisorLog, supervisorWatch, useApp } from "../store";
import { useCached } from "../cache";
import { Loading } from "./bits";
import { EmptyState, ErrorState } from "./states";
import { Back } from "./icons";
import { OrchestratorButton } from "./Orchestrator";
import { usePageKeys } from "../lib/pageKeys";

const home = () => {
  location.hash = "#/";
};

/**
 * The supervisor page (backlog #180): what it watches, and a way to the
 * orchestrator. What it
 * did is in History's timeline (#254); what it waits on you for is in the
 * Inbox's queue (#251).
 */
export function SupervisorView() {
  // An answer in the Inbox changes what it watches: read it again when one lands.
  const pending = useApp((s) => s.launches.length + s.queue.filter((q) => q.flag?.step).length);
  const { data: log } = useCached("supervisor-log", supervisorLog);

  // q or Esc goes back, when you aren't typing; c opens the orchestrator.
  usePageKeys("supervisor", { q: home, Escape: home, c: () => void openOrchestrator() });

  return (
    <div className="page">
      <header className="topbar">
        <button className="icon-btn" aria-label="Back" onClick={home}>
          <Back />
        </button>
        <div className="title">
          <h1 className="title-name">History</h1>
          {log && !log.on && <div className="title-sub">off: valk supervise on turns it back on</div>}
        </div>
        <OrchestratorButton label="Orchestrator" disabled={log?.on === false} />
      </header>
      <HistoryTabs />
      <main className="inbox supervisor">
        <PullRequests refresh={pending} />
      </main>
    </div>
  );
}

const STATE_LABEL: Record<WatchedPr["state"], string> = {
  green: "green",
  pending: "pending",
  red: "red",
  conflicting: "conflicting",
  unknown: "unread",
};

/**
 * What the supervisor watches (backlog #181): each open PR its poll read, in the
 * order to merge each repository's (backlog #215), with why and whom it collides
 * with, where its review and checks are, and when the poll reads them next.
 */
function PullRequests({ refresh }: { refresh: number }) {
  const items = useApp((s) => s.items);
  const status = useApp((s) => s.status);
  const now = useApp((s) => s.now);
  const { data: watch, failed, reload } = useCached("supervisor-watch", supervisorWatch);
  useEffect(() => {
    if (status !== "open") return;
    if (refresh) void reload();
  }, [status, refresh, reload]);
  // `useCached` loads what the daemon has as the page opens.
  useReadPrs(status === "open", HOME, (fresh) => {
    if (!fresh) return void reload();
    supervisorWatch(HOME, true).then(reload, () => undefined);
  });
  const prs = watch?.prs.filter((p) => !p.theirs) ?? [];
  return (
    <section>
      <h2 className="section-title">
        Pull requests <span className="count">{watch ? prs.length : ""}</span>
      </h2>
      {watch && <div className="supervisor-watch-line">{watchLine({ ...watch, prs }, now)}</div>}
      {failed && !watch && <ErrorState what="the pull requests it watches" why={failed} onRetry={reload} />}
      {!failed && !watch && <Loading rows={2} />}
      {watch && watch.on && prs.length === 0 && (
        <EmptyState
          title="No open pull request of yours"
          hint="It watches the ones you open."
          action={{ label: "Open the backlog", run: () => (location.hash = "#/backlog") }}
        />
      )}
      {prs.length > 0 && (
        <ol className="supervisor-log supervisor-watch">
          {prs.map((p) => (
            <li key={p.url}>
              <span className={`supervisor-state state-${p.state}`}>
                {p.order !== undefined && <span className="supervisor-order">{p.order}.</span>}
                {STATE_LABEL[p.state]}
              </span>
              <span className="supervisor-said">
                <a href={p.url} target="_blank" rel="noreferrer">
                  {p.detail}
                </a>
                {progress(p, now) && <span className="supervisor-merge-note">{progress(p, now)}</span>}
                {p.merge_note && <span className="supervisor-merge-note">{p.merge_note}</span>}
              </span>
              <span className="supervisor-repo">
                {p.item != null ? `#${itemNo(items, p.item)}` : p.branch} · {base(p.project)}
              </span>
            </li>
          ))}
        </ol>
      )}
    </section>
  );
}
