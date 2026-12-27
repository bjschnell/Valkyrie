import { describe, expect, it } from "vitest";
import type { Job, JobRunRecord, JobView } from "../proto";
import { HOME } from "./fleet";
import { addHost, agentModel, mergeJobs, emptyDraft, fromDraft, hostRowLine, joinArgv, nextLine, reportsTo, rowLine, runLength, runOutcome, splitArgv, toDraft, usageLine, type JobsHost } from "./jobs";

const run = (over: Partial<JobRunRecord> = {}): JobRunRecord => ({
  id: 1,
  job: "mail",
  trigger: "schedule",
  started_ms: 1_000_000,
  ...over,
});

const agentJob: Job = {
  name: "mail",
  cron: "0 7 * * *",
  folder: "/home/me",
  profile: "lean",
  push: "on_failure",
  run: {
    kind: "agent",
    agent: "claude",
    model: "haiku",
    prompt: "@mail.md",
    env: { file: "/home/me/.config/haiku.env" },
    allowed_tools: ["Read", "Bash(gh:*)"],
  },
};

describe("jobs", () => {
  it("says a run's outcome and length", () => {
    expect(runOutcome(run())).toBe("running");
    expect(runOutcome(run({ ended_ms: 2_000_000, ok: true }))).toBe("ok");
    expect(runOutcome(run({ ended_ms: 2_000_000, ok: false, why: "exited 1" }))).toBe("exited 1");
    expect(runLength(run({ ended_ms: 1_045_000 }), 0)).toBe("45s");
    expect(runLength(run({ ended_ms: 1_185_000 }), 0)).toBe("3m 05s");
    expect(runLength(run(), 1_000_000 + 3_720_000)).toBe("1h 02m");
  });

  it("counts tokens with the cache in, and the cost where there is one", () => {
    expect(usageLine({ input_tokens: 200, output_tokens: 800, cache_read_tokens: 12_000, cache_write_tokens: 100 })).toBe(
      "12.3k in · 800 out",
    );
    expect(usageLine({ input_tokens: 5, output_tokens: 5, cache_read_tokens: 0, cache_write_tokens: 0, cost_usd: 0.0412 })).toBe(
      "5 in · 5 out · $0.041",
    );
    expect(usageLine(null)).toBe("");
  });

  it("splits and joins a command line the same way round", () => {
    expect(splitArgv(`sh -c 'echo "hi there"' ""`)).toEqual(["sh", "-c", 'echo "hi there"', ""]);
    const argv = ["backup", "--to", "/mnt/my disk", "it's"];
    expect(splitArgv(joinArgv(argv))).toEqual(argv);
  });

  it("round-trips a job through the form, keeping what it doesn't show", () => {
    expect(fromDraft(toDraft(agentJob), agentJob)).toEqual({
      ...agentJob,
      paused: false,
      quiet: false,
      reports: null,
      timeout_secs: null,
      run: { ...agentJob.run, permission: null, mcp_config: null },
    });
  });

  it("shows a job's fallback model beside its model, and the form sets and clears it", () => {
    const pi: Job = { ...agentJob, run: { ...(agentJob.run as Extract<Job["run"], { kind: "agent" }>), agent: "pi", model: "qwen", fallback_model: "claude-haiku-5-5" } };
    expect(agentModel(pi)).toBe("pi qwen (fallback claude-haiku-5-5)");
    const d = toDraft(pi);
    expect(d.fallback).toBe("claude-haiku-5-5");
    const fb = (j: Job | string) => typeof j !== "string" && j.run.kind === "agent" && j.run.fallback_model;
    expect(fb(fromDraft(d, pi))).toBe("claude-haiku-5-5");
    // Cleared, it's gone; typed on a new job, it's sent, even equal to the model:
    // that's the daemon's to refuse.
    expect(fb(fromDraft({ ...d, fallback: " " }, pi))).toBeFalsy();
    expect(fb(fromDraft({ ...d, fallback: "qwen" }))).toBe("qwen");
  });

  it("carries a quiet job through the form, and says a quiet run filed nothing", () => {
    const quiet: Job = { ...agentJob, quiet: true };
    expect(toDraft(quiet).quiet).toBe(true);
    expect(fromDraft(toDraft(quiet), quiet)).toMatchObject({ quiet: true });
    expect(fromDraft({ ...toDraft(quiet), quiet: false }, quiet)).toMatchObject({ quiet: false });
    expect(runOutcome(run({ ended_ms: 1_001_000, ok: true, quiet: true }))).toBe("ok · quiet");
    expect(runOutcome(run({ ended_ms: 1_001_000, ok: true }))).toBe("ok");
  });

  it("carries a job's reports override through the form, and auto clears it (#526)", () => {
    expect(toDraft(agentJob).reports).toBe("auto");
    const chat: Job = { ...agentJob, reports: "personal" };
    expect(reportsTo(chat)).toBe("chat");
    expect(fromDraft(toDraft(chat), chat)).toMatchObject({ reports: "personal" });
    expect(fromDraft({ ...toDraft(chat), reports: "inbox" }, chat)).toMatchObject({ reports: "project" });
    expect(fromDraft({ ...toDraft(chat), reports: "auto" }, chat)).toMatchObject({ reports: null });
  });

  it("won't build an agent job that names no account, and leaves the rest to the daemon", () => {
    const d = { ...emptyDraft(), name: "x", cron: "not a cron", folder: "rel", model: "", prompt: "" };
    expect(fromDraft(d)).toMatch(/account/);
    const built = fromDraft({ ...d, env: "inherit" });
    expect(typeof built).toBe("object");
    expect(fromDraft({ ...d, kind: "command", command: "true" })).toMatchObject({ run: { kind: "command", env: "inherit" } });
  });

  it("says a due run is held, until when and why (#706)", () => {
    const at = Date.now() + 3_600_000;
    const held = { why: "the week's quota is at 100%", resets_at: Math.floor(at / 1000) };
    const v: JobView = { job: agentJob, next_ms: at, held, last: null };
    const said = /^held until .*\d\d.*: the week's quota is at 100%/;
    expect(nextLine(v)).toMatch(said);
    expect(rowLine(v, Date.now())).toMatch(said);
    expect(rowLine(v, Date.now())).toMatch(/ · hasn't run yet$/);
    expect(nextLine({ ...v, held: { ...held, resets_at: null } })).toBe("held: the week's quota is at 100%");
    expect(nextLine({ ...v, job: { ...agentJob, paused: true } })).toBe("paused");
  });
});

describe("all hosts (#521)", () => {
  const view = (name: string): JobView => ({ job: { ...agentJob, name }, next_ms: null, last: null });
  const far = (over: Partial<JobsHost>): JobsHost => ({ paired: true, status: "open", jobs: [], ...over });

  it("lists home's jobs, then each paired host's, and says why a host's can't be listed", () => {
    const rows = mergeJobs([view("backup")], {
      huginn: far({ jobs: [view("mail"), view("news")] }),
      laptop: far({ status: "unreachable", jobs: null }),
      box: far({ jobs: null }),
      nas: far({ paired: false, status: null, jobs: null }),
    });
    expect(rows.map((r) => (r.kind === "job" ? `${r.v.job.name}@${r.host}` : `${r.host}: ${r.reach}`))).toEqual([
      "backup@",
      "mail@huginn",
      "news@huginn",
      "laptop: unreachable",
      "box: loading",
      "nas: unpaired",
    ]);
    // It says so, and why the list is empty (#554).
    expect(hostRowLine.unpaired).toBe("not paired on this device");
  });

  it("adds a job on the only host with jobs, else on home", () => {
    expect(addHost(mergeJobs([], { huginn: far({ jobs: [view("mail")] }) }))).toBe("huginn");
    expect(addHost(mergeJobs([view("a")], { huginn: far({ jobs: [view("mail")] }) }))).toBe(HOME);
    expect(addHost(mergeJobs([], { huginn: far({}) }))).toBe(HOME);
  });
});
