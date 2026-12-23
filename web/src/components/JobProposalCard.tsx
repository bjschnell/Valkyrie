// A job an agent proposed (#522), in Needs you: the whole spec of a new job, or
// what a change changes, before → after, with what hands the run more than it
// gets by default flagged. An env file shows as its path; nothing here reads it.
// Approve schedules it as it stands, Edit opens it in the Jobs dialog to change
// first (saving there approves), Reject drops it.
import { useState } from "react";
import { answerJob, toast, useApp } from "../store";
import type { JobProposal } from "../proto";
import { proposalHash, proposer, spec, specDiff } from "../lib/jobProposals";
import { HOME } from "../lib/fleet";
import { age } from "../lib/time";

export function JobProposalCard({ p, host = HOME }: { p: JobProposal; host?: string }) {
  const now = useApp((s) => s.now);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const answer = async (approve: boolean) => {
    setBusy(true);
    const refused = await answerJob(p.id, approve, undefined, host);
    setBusy(false);
    if (refused) return setErr(refused);
    toast(approve ? `${p.job.name} approved: it's scheduled` : `${p.job.name} rejected`);
  };
  const changes = p.was ? specDiff(p.was, p.job) : null;
  return (
    <div className="card-slot">
      <article className="card job-proposal-card">
        <div className="card-head">
          <span className="tag">{p.was ? "job change" : "new job"}</span>
          <span className="card-name">{p.job.name}</span>
          <span className="card-prog">from {proposer(p)}{host !== HOME && ` · on ${host}`}</span>
          <span className="card-age">{age(p.made_ms, now)}</span>
        </div>
        <dl className="job-spec">
          {changes
            ? changes.map((c) => (
                <div key={c.label} className={`job-spec-row ${c.flag ? "flag" : ""}`}>
                  <dt>{c.label}</dt>
                  <dd>
                    <del>{c.before || "–"}</del> → <ins>{c.after || "–"}</ins>
                  </dd>
                </div>
              ))
            : spec(p.job).map((f) => (
                <div key={f.label} className={`job-spec-row ${f.flag ? "flag" : ""}`}>
                  <dt>{f.label}</dt>
                  <dd>{f.value}</dd>
                </div>
              ))}
        </dl>
        <p className="job-spec-note">
          ⚠ marks what gives the run more than the defaults. It runs only once you approve it; an env file is named here, never read.
        </p>
        {err && (
          <p className="job-form-err" role="alert">
            {err}
          </p>
        )}
        <div className="card-actions">
          <button className="ghost no" disabled={busy} onClick={() => void answer(false)}>
            Reject
          </button>
          <button className="ghost" disabled={busy} onClick={() => (location.hash = proposalHash(p.id, host))}>
            Edit
          </button>
          <button className="primary" disabled={busy} onClick={() => void answer(true)}>
            Approve
          </button>
        </div>
      </article>
    </div>
  );
}
