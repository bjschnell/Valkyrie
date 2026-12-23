// Jobs agents proposed (#522): what the Needs you card shows of one before you
// approve it. Every field of a new job, or what a change changes, before → after;
// what hands the run more than it gets by default (a bypassed permission, allowed
// tools, an MCP config, an env file, a program to run) is flagged. An env file is
// its path: nothing reads it here. The same fields as `valk jobs proposals`
// (crates/valkyrie-proto's `job::spec`).
import type { Job, JobProposal } from "../proto";
import { HOME } from "./fleet";
import { atHost } from "./routes";
import { envLabel, joinArgv } from "./jobs";

export interface SpecField {
  label: string;
  value: string;
  flag: boolean;
}

/** Permissions that let the run act without asking: Claude's
 * `bypassPermissions`, Codex's `danger-full-access`. */
export const bypasses = (permission: string) => /bypass|danger|full-access/i.test(permission);

/** A job's spec, a line per field that's set, in the order the card shows it. */
export function spec(job: Job): SpecField[] {
  const f = (label: string, value: string, flag = false): SpecField => ({ label, value, flag });
  const out = [f("name", job.name), f("cron", job.cron), f("folder", job.folder)];
  const r = job.run;
  if (r.kind === "agent") {
    out.push(f("agent", r.agent), f("model", r.model));
    if (r.fallback_model) out.push(f("fallback", r.fallback_model));
    out.push(f("prompt", r.prompt));
    if (r.permission) out.push(f("permission", r.permission, bypasses(r.permission)));
    if (r.allowed_tools?.length) out.push(f("allow", r.allowed_tools.join(", "), true));
    if (r.mcp_config) out.push(f("mcp config", r.mcp_config, true));
  } else {
    out.push(f("command", joinArgv(r.argv), true));
  }
  out.push(f("env", envLabel(r.env), r.env !== "inherit"));
  if (job.profile) out.push(f("profile", job.profile));
  out.push(f("push", job.push === "on_failure" ? "failure" : job.push));
  out.push(f("timeout", `${Math.ceil((job.timeout_secs ?? 1800) / 60)} min`));
  if (job.quiet) out.push(f("quiet", "yes"));
  return out;
}

export interface SpecChange {
  label: string;
  before: string;
  after: string;
  flag: boolean;
}

/** What changed from `was` to `job`: each field whose value differs; a field
 * one side lacks is empty there. */
export function specDiff(was: Job, job: Job): SpecChange[] {
  const before = spec(was);
  const after = spec(job);
  const labels = [...after.map((f) => f.label), ...before.map((f) => f.label).filter((l) => !after.some((a) => a.label === l))];
  return labels.flatMap((label) => {
    const b = before.find((f) => f.label === label);
    const a = after.find((f) => f.label === label);
    const bv = b?.value ?? "";
    const av = a?.value ?? "";
    return bv === av ? [] : [{ label, before: bv, after: av, flag: !!a?.flag }];
  });
}

/** Who proposed it: `claude in assistant`. */
export const proposer = (p: JobProposal) => (p.session_name ? `${p.by} in ${p.session_name}` : p.by);

/** The Jobs dialog filled in with a proposal, to change before approving, on
 * the host it was proposed on. */
export const proposalHash = (id: number, host: string = HOME) => `#/jobs/proposal/${id}${atHost(host)}`;
