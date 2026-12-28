// Scheduled jobs (#451, #477): what the Jobs section shows of a job and its
// runs, and the add/edit form's fields. The form checks nothing the daemon
// checks: a put goes to the daemon, whose refusals are `valk jobs add`'s word
// for word. It only needs enough to build a job at all (an agent job names its
// account: there is no default).
import type { Job, JobEnv, JobRunRecord, JobView, PushPolicy, RunUsage, SessionInfo } from "../proto";
import { HOME, reach, UNPAIRED, type Reach } from "./fleet";
import type { Status } from "../net/conn";
import { atHost } from "./routes";
import { heldRun } from "./quota";
import { cronWords, nextWords } from "./schedule";

/** An agent job's agent and model, and its fallback as `valk jobs list` says
 * it: "pi lan/qwen (fallback claude-haiku-5-5)". Empty for a command job. */
export function agentModel(job: Job): string {
  const r = job.run;
  if (r.kind !== "agent") return "";
  return r.fallback_model ? `${r.agent} ${r.model} (fallback ${r.fallback_model})` : `${r.agent} ${r.model}`;
}

export const envLabel = (env: JobEnv) => (env === "inherit" ? "inherit" : env.file);

/** A run's state for its dot (color is state): running, ok or failed. */
export type RunState = "running" | "ok" | "failed";
export const runState = (r: JobRunRecord): RunState =>
  r.ended_ms == null ? "running" : r.ok ? "ok" : "failed";

/** A run's outcome in a word or a few: "running", "ok", "ok · quiet" (it had
 * nothing to say, so filed no report), or why it failed. */
export function runOutcome(r: JobRunRecord): string {
  const s = runState(r);
  if (s === "ok" && r.quiet) return "ok · quiet";
  return s === "failed" ? (r.why ?? "failed") : s;
}

/** How long a run took (or has taken): "45s", "3m 05s", "1h 02m". */
export const runLength = (r: JobRunRecord, now: number) =>
  span(Math.max(0, Math.round(((r.ended_ms ?? now) - r.started_ms) / 1000)));

/** Seconds, as a run's length. */
export function span(secs: number): string {
  if (secs < 60) return `${secs}s`;
  const m = Math.floor(secs / 60);
  if (m < 60) return `${m}m ${String(secs % 60).padStart(2, "0")}s`;
  return `${Math.floor(m / 60)}h ${String(m % 60).padStart(2, "0")}m`;
}

const count = (n: number) => (n >= 1000 ? `${(n / 1000).toFixed(n >= 100_000 ? 0 : 1)}k` : `${n}`);

/** Tokens in and out, and the cost where the agent says: "12.3k in · 800 out · $0.041". */
export function usageLine(u: RunUsage | null | undefined): string {
  if (!u) return "";
  const input = u.input_tokens + u.cache_read_tokens + u.cache_write_tokens;
  const cost = u.cost_usd != null ? ` · $${u.cost_usd.toFixed(3)}` : "";
  return `${count(input)} in · ${count(u.output_tokens)} out${cost}`;
}

/** What set a run off, in words. */
export const triggerLabel: Record<JobRunRecord["trigger"], string> = {
  schedule: "scheduled",
  missed: "missed while down",
  held: "waited for quota",
  now: "by hand",
  retry: "retry",
  fallback: "on the fallback model",
  unknown: "",
};

/** Who or what started a run, on its report's page. */
export const startedBy: Record<JobRunRecord["trigger"], string> = {
  schedule: "schedule",
  missed: "schedule, missed while down",
  held: "schedule, waited for quota",
  now: "you",
  retry: "retry",
  fallback: "fallback model",
  unknown: "",
};

/** A local time, as `valk jobs list` says it: "Thu 18 Dec 07:00". */
export function when(ms: number): string {
  const d = new Date(ms);
  const day = d.toLocaleDateString("en-GB", { weekday: "short", day: "2-digit", month: "short" }).replace(",", "");
  const time = d.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit", hour12: false });
  return `${day} ${time}`;
}

/** When it fires next: "next Thu 18 Dec 07:00", "paused", "never", or that its
 * due run is held. */
export const nextLine = (v: JobView, now?: number) =>
  v.job.paused ? "paused" : v.held ? heldRun(v.held, now) : v.next_ms != null ? `next ${when(v.next_ms)}` : "never";

/** When a job runs, in words, or its cron line where words won't do. */
export const schedule = (j: Job) => cronWords(j.cron) ?? j.cron;

/** What a job's row says after its schedule: when it's next (or that it's
 * paused), then how its last run went. */
export function rowLine(v: JobView, now: number): string {
  const next = v.job.paused ? "paused" : v.held ? heldRun(v.held, now) : v.next_ms != null ? nextWords(v.next_ms - now) : "no next run";
  if (v.job.paused && !v.last) return next;
  return `${next} · ${lastLine(v.last)}`;
}

/** How a job's last run went: "last run ok", "last run failed: exited 1". */
export function lastLine(r: JobRunRecord | null | undefined): string {
  if (!r) return "hasn't run yet";
  const s = runState(r);
  if (s !== "failed") return s === "ok" ? "last run ok" : "running now";
  if (!r.why) return "last run failed";
  // These say how it went by themselves, and some aren't failures.
  return /^(skipped|lost|couldn't start|asked a question|stopped for a permission|waits for input)/.test(r.why) ? `last run ${r.why}` : `last run failed: ${r.why}`;
}

/** Retry is for a job whose last finished run failed. */
export const canRetry = (v: JobView) => v.last != null && runState(v.last) === "failed";

/** The run's session, while it's still there: the same id, started when the run did. */
export const runSession = (r: JobRunRecord, sessions: SessionInfo[]) =>
  r.session ? (sessions.find((s) => s.id === r.session![0] && s.created_unix === r.session![1]) ?? null) : null;

/** A job's own page, and its edit form, by name. */
export const jobHash = (name: string, host: string = HOME) => `#/job/${encodeURIComponent(name)}${atHost(host)}`;
export const jobEditHash = (name: string, host: string = HOME) => `${jobHash(name, host)}/edit`;
/** The new-job form, on `host`. */
export const newJobHash = (host: string = HOME) => `#/jobs/new${atHost(host)}`;

/** A row of the merged Jobs list: a job on a host, or a host whose jobs can't
 * be listed right now (it says why instead of hiding them). */
export type JobsRow = { kind: "job"; host: string; v: JobView } | { kind: "host"; host: string; reach: Exclude<Reach, "connected"> | "loading" };

/** What a far host's merge needs of it. */
export interface JobsHost {
  paired: boolean;
  status: Status | null;
  jobs: JobView[] | null;
}

/**
 * Every host's jobs in one list (#521): home's first, in the order they were
 * added, then each other host's, by its place in `hosts`. A host that isn't
 * connected, isn't paired with this browser (#554), or hasn't sent its jobs yet
 * is one row saying so.
 */
export function mergeJobs(home: JobView[] | null, hosts: Record<string, JobsHost>): JobsRow[] {
  const rows: JobsRow[] = (home ?? []).map((v) => ({ kind: "job", host: HOME, v }));
  for (const [host, h] of Object.entries(hosts)) {
    const r = reach(h.status, h.paired);
    if (r !== "connected") rows.push({ kind: "host", host, reach: r });
    else if (h.jobs === null) rows.push({ kind: "host", host, reach: "loading" });
    else for (const v of h.jobs) rows.push({ kind: "job", host, v });
  }
  return rows;
}

/** Where New job goes from All hosts: the only host that has jobs, else home. */
export function addHost(rows: JobsRow[]): string {
  const withJobs = new Set(rows.filter((r) => r.kind === "job").map((r) => r.host));
  return withJobs.size === 1 ? [...withJobs][0] : HOME;
}

/** Why a host's jobs aren't listed, in its row. */
export const hostRowLine: Record<Extract<JobsRow, { kind: "host" }>["reach"], string> = {
  loading: "loading its jobs…",
  connecting: "connecting…",
  unreachable: "unreachable: its jobs can't be listed right now",
  unpaired: UNPAIRED,
  outdated: "speaks another protocol: upgrade one of them",
};

/** Splits a command line as a shell would, quotes and backslashes only. */
export function splitArgv(line: string): string[] {
  const out: string[] = [];
  let cur = "";
  let any = false;
  let quote: '"' | "'" | null = null;
  for (let i = 0; i < line.length; i++) {
    const c = line[i];
    if (quote) {
      if (c === quote) quote = null;
      else if (c === "\\" && quote === '"' && i + 1 < line.length) cur += line[++i];
      else cur += c;
    } else if (c === '"' || c === "'") {
      quote = c;
      any = true;
    } else if (c === "\\" && i + 1 < line.length) {
      cur += line[++i];
      any = true;
    } else if (/\s/.test(c)) {
      if (any || cur) out.push(cur);
      cur = "";
      any = false;
    } else {
      cur += c;
    }
  }
  if (any || cur) out.push(cur);
  return out;
}

/** The argv back as a line `splitArgv` reads the same. */
export const joinArgv = (argv: string[]) =>
  argv.map((a) => (a === "" || /[\s"'\\$`]/.test(a) ? `'${a.replace(/'/g, `'\\''`)}'` : a)).join(" ");

/** The form's fields, as typed. */
export interface Draft {
  name: string;
  cron: string;
  folder: string;
  kind: "agent" | "command";
  agent: string;
  model: string;
  /** "" for none. */
  fallback: string;
  prompt: string;
  /** "inherit", a path, or "" for not chosen yet: an agent job must choose. */
  env: string;
  permission: string;
  /** Comma-separated. */
  tools: string;
  mcpConfig: string;
  command: string;
  /** Minutes; "" for the default. */
  timeoutMin: string;
  push: PushPolicy;
  /** A run that exits 0 with nothing to say files no report. */
  quiet: boolean;
  /** Where its reports go (#526): "auto" follows the folder (a listed repo is
   * the Inbox, anything else Chat). */
  reports: ReportsTo;
  paused: boolean;
}

export type ReportsTo = "auto" | "chat" | "inbox";

/** A job's report override in the words the form and the CLI use. */
export function reportsTo(job: Job): ReportsTo {
  return job.reports === "personal" ? "chat" : job.reports === "project" ? "inbox" : "auto";
}

export const emptyDraft = (): Draft => ({
  name: "",
  cron: "",
  folder: "",
  kind: "agent",
  agent: "claude",
  model: "",
  fallback: "",
  prompt: "",
  env: "",
  permission: "",
  tools: "",
  mcpConfig: "",
  command: "",
  timeoutMin: "",
  push: "on_failure",
  quiet: false,
  reports: "auto",
  paused: false,
});

export function toDraft(job: Job): Draft {
  const d = emptyDraft();
  d.name = job.name;
  d.cron = job.cron;
  d.folder = job.folder;
  d.push = job.push === "unknown" ? "on_failure" : job.push;
  d.paused = !!job.paused;
  d.quiet = !!job.quiet;
  d.reports = reportsTo(job);
  d.timeoutMin = job.timeout_secs != null ? String(Math.round((job.timeout_secs / 60) * 100) / 100) : "";
  if (job.run.kind === "agent") {
    d.agent = job.run.agent;
    d.model = job.run.model;
    d.fallback = job.run.fallback_model ?? "";
    d.prompt = job.run.prompt;
    d.env = envLabel(job.run.env);
    d.permission = job.run.permission ?? "";
    d.tools = (job.run.allowed_tools ?? []).join(", ");
    d.mcpConfig = job.run.mcp_config ?? "";
  } else {
    d.kind = "command";
    d.command = joinArgv(job.run.argv);
    d.env = job.run.env === "inherit" ? "" : envLabel(job.run.env);
  }
  return d;
}

const parseEnv = (s: string): JobEnv => (s.trim() === "inherit" ? "inherit" : { file: s.trim() });

/** The job a draft says, or what it still lacks before it can say one. What it
 * says is the daemon's to check. `keep` is the job being edited: what the form
 * doesn't show (its steering) carries over. */
export function fromDraft(d: Draft, keep?: Job): Job | string {
  let timeout: number | null = null;
  if (d.timeoutMin.trim()) {
    const m = Number(d.timeoutMin);
    if (!Number.isFinite(m)) return "the timeout is minutes, like 30";
    timeout = Math.round(m * 60);
  }
  const base = {
    name: d.name,
    cron: d.cron.trim(),
    folder: d.folder.trim(),
    profile: keep?.profile ?? null,
    push: d.push,
    timeout_secs: timeout,
    paused: d.paused,
    quiet: d.quiet,
    reports: d.reports === "chat" ? ("personal" as const) : d.reports === "inbox" ? ("project" as const) : null,
  };
  if (d.kind === "command") {
    const env = d.env.trim() ? parseEnv(d.env) : "inherit";
    return { ...base, run: { kind: "command", argv: splitArgv(d.command), env } };
  }
  if (!d.env.trim()) return "an agent job names the account it runs as: an env file (chmod 600) or inherit";
  const tools = d.tools
    .split(",")
    .map((t) => t.trim())
    .filter(Boolean);
  const fallback = d.fallback.trim();
  return {
    ...base,
    run: {
      kind: "agent",
      agent: d.agent,
      model: d.model.trim(),
      ...(fallback ? { fallback_model: fallback } : {}),
      prompt: d.prompt,
      env: parseEnv(d.env),
      permission: d.permission.trim() || null,
      allowed_tools: tools,
      mcp_config: d.mcpConfig.trim() || null,
    },
  };
}
