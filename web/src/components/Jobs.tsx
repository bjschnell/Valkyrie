// Jobs (#477): the daemon's scheduled runs (#451), a section of their own: the
// schedules you manage going forward, where History looks back. The list shows
// each job's schedule in words, its next fire and how its last run went (#689); a
// job's page shows its cron line, what it runs and its runs, each linking to its report (which stays in History's Reports, #450)
// and its session while that's open. Run now is the page's one primary button.
// Adding and editing go to the daemon, so its checks are `valk jobs add`'s.
import { useEffect, useMemo, useState } from "react";
import type { AgentState, Job, JobRunRecord, JobView } from "../proto";
import {
  canRetry,
  agentModel,
  joinArgv,
  emptyDraft,
  fromDraft,
  jobEditHash,
  jobHash,
  newJobHash,
  nextLine,
  reportsTo,
  runLength,
  runOutcome,
  runSession,
  runState,
  rowLine,
  schedule,
  toDraft,
  triggerLabel,
  usageLine,
  when,
  addHost,
  hostRowLine,
  mergeJobs,
  type Draft,
  type JobsRow,
  type RunState,
} from "../lib/jobs";
import { headline, reportHash } from "../lib/reports";
import { age } from "../lib/time";
import { COMMON, cronWords } from "../lib/schedule";
import { repoChoices } from "../lib/repos";
import { useRepos } from "./Repos";
import { composing } from "../lib/keys";
import { usePageKeys } from "../lib/pageKeys";
import { HASH } from "../lib/routes";
import { answerJob, jobAct, jobProposalsOn, jobRuns, jobsOn, pickJobsHost, putJob, sessionsOn, statusOn, useApp } from "../store";
import { proposer } from "../lib/jobProposals";
import { ALL, HOME, sessionHash } from "../lib/fleet";
import { HostGate, HostPicker } from "./HostPicker";
import { HostTag, openPairing, PairRow } from "./Connections";
import { Facts, StateIcon } from "./bits";
import { Back, Chevron } from "./icons";
import { EmptyState } from "./states";

/** Color is state: a run going, done, failed; a job never run or paused is idle. */
const DOT: Record<RunState, AgentState> = { running: "working", ok: "review_ready", failed: "blocked" };
const dot = (r: JobRunRecord | null | undefined): AgentState => (r ? DOT[runState(r)] : "idle");

const pickRow = (i: number) =>
  document.querySelectorAll<HTMLElement>("[data-pick]")[i]?.scrollIntoView({ block: "nearest" });

function JobRow({ v, picked, host, tagged }: { v: JobView; picked: boolean; host: string; tagged: boolean }) {
  const now = useApp((s) => s.now);
  const j = v.job;
  return (
    <div className={`row-slot ${picked ? "picked" : ""}`} data-pick>
      <button className={`row job-row ${picked ? "picked" : ""} ${j.paused ? "paused" : ""}`} onClick={() => (location.hash = jobHash(j.name, host))}>
        <StateIcon state={j.paused ? "idle" : dot(v.last)} />
        <span className="row-main">
          <span className="row-name">
            {j.name}
          </span>
          <span className="row-sub">
            {tagged && <HostTag host={host} />}
            <span className="job-when">{schedule(j)}</span> · {rowLine(v, now)}
          </span>
        </span>
        <span className="row-age">{v.last ? age(v.last.started_ms, now) : ""}</span>
      </button>
    </div>
  );
}

/** A host whose jobs can't be listed now (#521): said in their place, never
 * hidden. Not a job, so j/k pass it by and it has nothing to act on. One this
 * browser isn't paired with is a `PairRow` instead (#554). */
function HostRow({ host, line }: { host: string; line: string }) {
  return (
    <div className="row-slot">
      <div className="row job-host-row">
        <StateIcon state="idle" />
        <span className="row-main">
          <span className="row-name">{host}</span>
          <span className="row-sub">{line}</span>
        </span>
      </div>
    </div>
  );
}

/** The Jobs section: every connected host's jobs by default (#521), each in
 * the order it was added; the picker narrows it to one host. */
export function JobsView() {
  const picked = useApp((s) => s.jobsPicked);
  const all = picked === ALL;
  const home = useApp((s) => s.jobs);
  const hosts = useApp((s) => s.hosts);
  const one = useApp((s) => (all ? null : jobsOn(s, picked)));
  const rows: JobsRow[] = useMemo(
    () => (all ? mergeJobs(home, hosts) : (one ?? []).map((v) => ({ kind: "job", host: picked, v }))),
    [all, home, hosts, one, picked],
  );
  // What j/k go through: the jobs, and the hosts to pair.
  const list = rows.filter((r) => r.kind === "job" || r.reach === "unpaired");
  const count = rows.filter((r) => r.kind === "job").length;
  // Loaded: home's list is in, and on one host, that host's.
  const loaded = all ? home !== null : one !== null;
  const [sel, setSel] = useState(-1);
  const pick = (i: number) => {
    const next = Math.max(0, Math.min(list.length - 1, i));
    setSel(next);
    pickRow(next);
  };
  const open = () => {
    const r = list[sel];
    if (r?.kind === "job") location.hash = jobHash(r.v.job.name, r.host);
    else if (r) openPairing(r.host);
  };
  const toInbox = () => (location.hash = HASH.inbox);
  const add = () => (location.hash = newJobHash(all ? addHost(rows) : picked));
  const choose = (h: string) => {
    setSel(-1);
    pickJobsHost(h);
  };
  usePageKeys("jobs", {
    j: () => pick(sel + 1),
    k: () => pick(sel - 1),
    Enter: open,
    o: open,
    a: add,
    Escape: () => (sel >= 0 ? setSel(-1) : toInbox()),
  });
  const section = (
    <section className="jobs-list" aria-label="Jobs">
      <div className="list">
        {(() => {
          let i = -1;
          return rows.map((r) => {
            if (r.kind === "host" && r.reach !== "unpaired") return <HostRow key={`@${r.host}`} host={r.host} line={hostRowLine[r.reach]} />;
            i += 1;
            if (r.kind === "host") return <PairRow key={`@${r.host}`} host={r.host} picked={i === sel} />;
            return <JobRow key={`${r.v.job.name}@${r.host}`} v={r.v} picked={i === sel} host={r.host} tagged={all} />;
          });
        })()}
        {loaded && rows.length === 0 && (
          <EmptyState
            title="No jobs yet"
            hint="A job runs an agent or a command on a cron line, and files a report when it ends."
            action={{ label: "New job", run: add }}
          />
        )}
      </div>
    </section>
  );
  return (
    <div className="page">
      <header className="topbar">
        <div className="title">
          <h1 className="title-name">
            Jobs <span className="count">{count}</span>
          </h1>
        </div>
        <HostPicker value={picked} onPick={choose} all />
        <button className="primary" onClick={add} title="Add a job (a)">
          New job
        </button>
      </header>
      <main className="inbox">{all ? section : <HostGate host={picked} onHome={() => choose(ALL)} homeLabel="Show all hosts">{section}</HostGate>}</main>
    </div>
  );
}

/** One run: how it went, what its report says first, and its length and tokens.
 * The row opens the report, or its session when it left none. */
function RunRow({ r, picked, host }: { r: JobRunRecord; picked: boolean; host: string }) {
  const now = useApp((s) => s.now);
  const sessions = useApp((s) => sessionsOn(s, host));
  // Another host's report has its own page too (#503).
  const report = useApp((s) =>
    r.report == null ? undefined : (host === HOME ? s.reports : s.hosts[host]?.reports)?.find((x) => x.id === r.report),
  );
  const session = runSession(r, sessions);
  const href = r.report != null ? reportHash(r.report, host) : session ? sessionHash(session.id, host) : null;
  const said = report && headline(report);
  const inside = (
    <>
      <StateIcon state={dot(r)} />
      <span className="row-main">
        <span className="row-name">
          {when(r.started_ms)} <span className={`job-run-outcome ${runState(r)}`}>· {runOutcome(r)}</span>
        </span>
        {said && <span className="job-run-said">{said}</span>}
        <span className="job-run-about">
          {[triggerLabel[r.trigger], runLength(r, now), usageLine(r.usage)].filter(Boolean).join(" · ")}
        </span>
      </span>
      {href && <Chevron />}
    </>
  );
  const cls = `row job-run ${picked ? "picked" : ""}`;
  return (
    <div className={`row-slot job-run-slot ${picked ? "picked" : ""}`} data-pick>
      {href ? (
        <a className={cls} href={href}>
          {inside}
        </a>
      ) : (
        <div className={cls}>{inside}</div>
      )}
      {session && r.report != null && (
        <a href={sessionHash(session.id, host)} className="ghost" title="The run's session, still open">
          Session
        </a>
      )}
    </div>
  );
}

/** A job's prompt or command, its first two lines until you ask for the rest. */
function JobText({ label, text }: { label: string; text: string }) {
  const [all, setAll] = useState(false);
  const long = text.length > 160 || text.trimEnd().split("\n").length > 2;
  return (
    <div className="job-text">
      <h2 className="run-report-label">{label}</h2>
      {long && (
        <button aria-expanded={all} onClick={() => setAll(!all)}>
          {all ? "Show less" : "Show all"}
        </button>
      )}
      <p className={long && !all ? "folded" : undefined}>{text}</p>
    </div>
  );
}

/** What a job's page says beside its prompt or command. */
function jobFacts(j: Job): [string, string][] {
  const r = j.run;
  const facts: [string, string][] = [["Cron line", j.cron]];
  if (r.kind === "agent") {
    facts.push(["Agent", agentModel(j)], ["Runs as", r.env === "inherit" ? "the daemon's login (inherit)" : r.env.file]);
    const may = [r.permission, ...(r.allowed_tools ?? [])].filter(Boolean).join(", ");
    if (may) facts.push(["May use", may]);
  } else if (r.env !== "inherit") facts.push(["Env file", r.env.file]);
  facts.push(["Folder", j.folder]);
  if (j.quiet) facts.push(["When ok", "Quiet if it says nothing: no report, no push"]);
  if (reportsTo(j) !== "auto") facts.push(["Reports", reportsTo(j) === "chat" ? "In Chat, whatever its folder" : "On Home, whatever its folder"]);
  return facts;
}

const toJobs = () => (location.hash = HASH.jobs);

/** One job: what it runs, its runs newest first, and what you can do with it. */
export function JobPage({ name, host }: { name: string; host: string }) {
  const v = useApp((s) => jobsOn(s, host)?.find((x) => x.job.name === name));
  const loaded = useApp((s) => jobsOn(s, host) !== null);
  const status = useApp((s) => statusOn(s, host));
  const sessions = useApp((s) => sessionsOn(s, host));
  const [runs, setRuns] = useState<JobRunRecord[] | null>(null);
  const [sel, setSel] = useState(-1);
  const [removing, setRemoving] = useState(false);
  // The pushed list moves when a run starts or ends: read the history again then.
  const last = v?.last;
  const lastKey = last ? `${last.id}:${last.ended_ms ?? ""}` : "";
  useEffect(() => {
    if (status !== "open") return;
    let live = true;
    jobRuns(name, host)
      .then((r) => live && setRuns(r))
      .catch(() => live && setRuns([]));
    return () => {
      live = false;
    };
  }, [name, host, status, lastKey]);

  const list = runs ?? [];
  const pick = (i: number) => {
    const next = Math.max(0, Math.min(list.length - 1, i));
    setSel(next);
    pickRow(next);
  };
  const open = () => {
    const r = list[sel];
    if (!r) return;
    const s = runSession(r, sessions);
    if (r.report != null) location.hash = reportHash(r.report, host);
    else if (s) location.hash = sessionHash(s.id, host);
  };
  const runNow = () => v && void jobAct({ do: "run", name, retry: false }, `${name} started`, host);
  const retry = () => v && canRetry(v) && void jobAct({ do: "run", name, retry: true }, `${name} started again`, host);
  const pause = () => v && void jobAct({ do: "pause", name, paused: !v.job.paused }, undefined, host);
  const edit = () => v && (location.hash = jobEditHash(name, host));
  const remove = async () => {
    if (await jobAct({ do: "remove", name }, `${name} removed; its runs stay`, host)) location.replace(HASH.jobs);
  };
  usePageKeys("job", {
    j: () => pick(sel + 1),
    k: () => pick(sel - 1),
    Enter: open,
    r: runNow,
    R: retry,
    p: pause,
    e: edit,
    Escape: () => (removing ? setRemoving(false) : sel >= 0 ? setSel(-1) : toJobs()),
    q: toJobs,
  });

  if (!v) {
    return (
      <div className="page">
        <header className="topbar">
          <button className="icon-btn" aria-label="Back" onClick={toJobs}>
            <Back />
          </button>
          <div className="title">
            <h1 className="title-name">{name}</h1>
          </div>
        </header>
        <main className="inbox">
          <HostGate host={host}>
            {loaded && <EmptyState title="No such job" hint="It may have been removed." action={{ label: "All jobs", run: toJobs }} />}
          </HostGate>
        </main>
      </div>
    );
  }
  const j = v.job;
  return (
    <div className="page">
      <header className="topbar">
        <button className="icon-btn" aria-label="Back" onClick={toJobs}>
          <Back />
        </button>
        <div className="title">
          <h1 className="title-name">{j.name}</h1>
          <div className="title-sub">
            {schedule(j)} · {nextLine(v)}{host !== HOME && ` · on ${host}`}
          </div>
        </div>
      </header>
      <main className="inbox job-page">
        <div className="job-actions">
          <button className="primary" onClick={runNow} title="Start a run now (r)">
            Run now
          </button>
          {canRetry(v) && (
            <button className="ghost" onClick={retry} title="Run again after the failed run (R)">
              Retry
            </button>
          )}
          <button className="ghost" onClick={pause} title={j.paused ? "Resume its schedule (p)" : "Let its fires pass (p)"}>
            {j.paused ? "Resume" : "Pause"}
          </button>
          <button className="ghost" onClick={edit} title="Edit (e)">
            Edit
          </button>
          {removing ? (
            <button className="ghost no" onClick={() => void remove()}>
              Remove {j.name}?
            </button>
          ) : (
            <button className="ghost no" onClick={() => setRemoving(true)}>
              Remove
            </button>
          )}
        </div>
        <Facts facts={jobFacts(j)} />
        <JobText label={j.run.kind === "agent" ? "Prompt" : "Command"} text={j.run.kind === "agent" ? j.run.prompt : joinArgv(j.run.argv)} />
        <section>
          <h2 className="section-title">
            Runs <span className="count">{list.length}</span>
          </h2>
          <div className="list">
            {list.map((x, i) => (
              <RunRow key={x.id} r={x} picked={i === sel} host={host} />
            ))}
            {runs !== null && list.length === 0 && <EmptyState title="No runs yet" hint="Run now starts one." />}
          </div>
        </section>
      </main>
    </div>
  );
}

/** A few answers in words, and "Another …" for one you type (#724). A value that isn't
 * among them shows typed. */
function PickOr({
  label,
  value,
  onChange,
  options,
  pick,
  other,
  typed,
  placeholder,
  about,
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  /** Each value and its words. */
  options: [string, string][];
  /** Said while nothing is picked. */
  pick: string;
  other: string;
  /** The typed field's name. */
  typed: string;
  placeholder: string;
  about: string;
}) {
  const [typing, setTyping] = useState(false);
  const open = typing || (value !== "" && !options.some(([v]) => v === value));
  return (
    <div className="field">
      <label className="field">
        <span className="field-label">{label}</span>
        <select
          value={open ? OTHER : value}
          onChange={(e) => {
            const to = e.target.value;
            setTyping(to === OTHER);
            if (to !== OTHER) onChange(to);
          }}
        >
          <option value="" disabled>
            {pick}
          </option>
          {options.map(([v, words]) => (
            <option key={v} value={v} title={v}>
              {words}
            </option>
          ))}
          <option value={OTHER}>{other}</option>
        </select>
      </label>
      {open && (
        <>
          <input aria-label={typed} autoFocus={typing} value={value} placeholder={placeholder} onChange={(e) => (setTyping(true), onChange(e.target.value))} />
          <span className="field-about">{about}</span>
        </>
      )}
    </div>
  );
}
const OTHER = "\u0000other";

/** Adds a job (`name` null) or edits one. What it says is the daemon's to check. */
export function JobForm({ name, host: at, proposal }: { name: string | null; host: string; proposal?: number }) {
  // A new job chooses its host here (#521), starting where the address says;
  // an edit or a proposal stays on its own.
  const choosing = name === null && proposal === undefined;
  const [host, setHost] = useState(at);
  // A proposed job (#522) fills the dialog, and saving approves it as edited.
  const proposed = useApp((s) => (proposal === undefined ? undefined : jobProposalsOn(s, host).find((p) => p.id === proposal)));
  const stored = useApp((s) => (name === null ? undefined : jobsOn(s, host)?.find((x) => x.job.name === name)?.job));
  const editing = proposed?.job ?? stored;
  const [d, setD] = useState<Draft>(() => (editing ? toDraft(editing) : emptyDraft()));
  const [seeded, setSeeded] = useState<Job | undefined>(editing);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // The list may arrive after the page opens on an edit.
  if (editing && !seeded) {
    setSeeded(editing);
    setD(toDraft(editing));
  }
  const set = <K extends keyof Draft>(k: K, value: Draft[K]) => setD((x) => ({ ...x, [k]: value }));
  const back = () => (proposal !== undefined ? (location.hash = HASH.inbox) : name === null ? toJobs() : (location.hash = jobHash(name, host)));
  const save = async () => {
    const job = fromDraft(d, editing);
    if (typeof job === "string") return setErr(job);
    setBusy(true);
    const refused = proposal !== undefined ? await answerJob(proposal, true, job, host) : await putJob(job, name !== null, host);
    setBusy(false);
    if (refused) return setErr(refused);
    location.replace(jobHash(job.name, host));
  };
  const { list: repos } = useRepos(host);
  const field = (label: string, k: keyof Draft, placeholder = "", about = "") => (
    <label className="field">
      <span className="field-label">{label}</span>
      <input value={d[k] as string} placeholder={placeholder} onChange={(e) => set(k, e.target.value as never)} />
      {about && <span className="field-about">{about}</span>}
    </label>
  );
  return (
    <div
      className="page launcher-page"
      onKeyDown={(e) => {
        if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
          e.preventDefault();
          void save();
        } else if (e.key === "Escape" && !composing(e)) back();
      }}
    >
      <header className="topbar">
        <button className="icon-btn" aria-label="Back" onClick={back}>
          <Back />
        </button>
        <div className="title">
          <h1 className="title-name">
            {proposed ? (proposed.was ? `Approve the change to ${proposed.job.name}` : "Approve a new job") : name === null ? "New job" : `Edit ${name}`}
          </h1>
          {proposed && <div className="title-sub">proposed by {proposer(proposed)}</div>}
          {!choosing && host !== HOME && <div className="title-sub">on {host}</div>}
        </div>
        {choosing && <HostPicker value={host} onPick={(h) => (setHost(h), setErr(null))} pair={false} title="Which machine the job runs on" />}
      </header>
      <HostGate host={host} {...(choosing ? { onHome: () => setHost(HOME), homeLabel: "Put it on home" } : {})}>
      <main className="launcher job-form">
        {proposal !== undefined && !proposed && <p className="job-form-err">This proposal was answered or replaced.</p>}
        {(name === null && !proposed?.was) && (
          <label className="field">
            <span className="field-label">Name</span>
            <input autoFocus value={d.name} onChange={(e) => set("name", e.target.value)} />
          </label>
        )}
        <PickOr
          label="When"
          value={d.cron}
          onChange={(v) => set("cron", v)}
          options={COMMON.map((c) => [c, cronWords(c) ?? c])}
          pick="Pick a time"
          other="Another time…"
          typed="Cron line"
          placeholder="0 7 * * 1-5"
          about={[cronWords(d.cron), "Five fields (minute hour day month weekday, local time) or @hourly, @daily, @weekly."].filter(Boolean).join(". ")}
        />
        <PickOr
          label="Folder"
          value={d.folder}
          onChange={(v) => set("folder", v)}
          // Until the list is here, the folder it has is one of them.
          options={repoChoices(repos, repos ? null : d.folder || null).map((c) => [c.repo, c.label])}
          pick="Pick a repository"
          other="Another folder…"
          typed="Folder path"
          placeholder="/home/you/project"
          about="Where it runs: an absolute path."
        />
        <div className="seg" role="radiogroup" aria-label="Runs">
          {(["agent", "command"] as const).map((k) => (
            <button key={k} role="radio" aria-checked={d.kind === k} className={`seg-item ${d.kind === k ? "on" : ""}`} onClick={() => set("kind", k)}>
              {k === "agent" ? "An agent" : "A command"}
            </button>
          ))}
        </div>
        {d.kind === "agent" ? (
          <>
            <div className="seg" role="radiogroup" aria-label="Agent">
              {["claude", "codex", "pi"].map((a) => (
                <button key={a} role="radio" aria-checked={d.agent === a} className={`seg-item ${d.agent === a ? "on" : ""}`} onClick={() => set("agent", a)}>
                  {a[0].toUpperCase() + a.slice(1)}
                </button>
              ))}
            </div>
            {field("Model", "model", "haiku", "Pinned for every run.")}
            {field("Fallback model", "fallback", "none", "Runs once more on this model if the model's server can't be reached.")}
            <label className="field">
              <span className="field-label">Prompt</span>
              <textarea rows={4} value={d.prompt} placeholder="What to ask, or @file.md to read it at each run" onChange={(e) => set("prompt", e.target.value)} />
            </label>
            {field(
              "Runs as",
              "env",
              "/home/you/.config/haiku.env, or inherit",
              "An env file of KEY=VALUE lines only you can read (chmod 600), read at each run; or inherit for the daemon's own login. Required.",
            )}
            {field("Permission", "permission", d.agent === "codex" ? "read-only" : "", "Claude's --permission-mode, or Codex's --sandbox.")}
            {field("Tools", "tools", "Read, Bash(gh:*)", "What it may use, comma-separated. None: the agent's read-only defaults.")}
            {d.agent === "claude" && field("MCP config", "mcpConfig", "", "Claude's --mcp-config.")}
          </>
        ) : (
          <>
            {field("Command", "command", "backup --quiet", "A program and its arguments, quoted as in a shell.")}
            {field("Env file", "env", "inherit", "An env file (chmod 600) for its environment; empty inherits the daemon's.")}
          </>
        )}
        {field("Timeout", "timeoutMin", "30", "Minutes before a run is killed and reported as failed.")}
        <div className="seg" role="radiogroup" aria-label="Push its report">
          {(["on_failure", "always", "never"] as const).map((p) => (
            <button key={p} role="radio" aria-checked={d.push === p} className={`seg-item ${d.push === p ? "on" : ""}`} onClick={() => set("push", p)}>
              {p === "on_failure" ? "Push on failure" : p === "always" ? "Push always" : "Never push"}
            </button>
          ))}
        </div>
        <div className="field">
          <span className="field-label">When ok</span>
          <div className="seg" role="radiogroup" aria-label="A run with nothing to say">
            {([false, true] as const).map((q) => (
              <button key={String(q)} role="radio" aria-checked={d.quiet === q} className={`seg-item ${d.quiet === q ? "on" : ""}`} onClick={() => set("quiet", q)}>
                {q ? "Quiet if it says nothing" : "Report every run"}
              </button>
            ))}
          </div>
          <span className="field-about">Quiet: a run that exits 0 with no output (an agent's empty reply) files no report and pushes nothing. A failure, a timeout or any output still reports.</span>
        </div>
        <div className="field">
          <span className="field-label">Reports</span>
          <div className="seg" role="radiogroup" aria-label="Where its reports go">
            {(["auto", "chat", "inbox"] as const).map((r) => (
              <button key={r} role="radio" aria-checked={d.reports === r} className={`seg-item ${d.reports === r ? "on" : ""}`} onClick={() => set("reports", r)}>
                {r === "auto" ? "By folder" : r === "chat" ? "In Chat" : "On Home"}
              </button>
            ))}
          </div>
          <span className="field-about">By folder: a job in a project repo reports to Home, anything else to Chat's Reports.</span>
        </div>
        {err && (
          <p className="job-form-err" role="alert">
            {err}
          </p>
        )}
      </main>
      </HostGate>
      <footer className="dock item-dock job-dock">
        <button className="primary save" disabled={busy} onClick={() => void save()}>
          {busy ? "Saving…" : proposal !== undefined ? "Approve" : "Save"}
        </button>
      </footer>
    </div>
  );
}
