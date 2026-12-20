import { describe, expect, it } from "vitest";
import type { Job, JobRunRecord } from "../proto";
import { emptyDraft, fromDraft, joinArgv, runLength, runOutcome, splitArgv, toDraft, usageLine } from "./jobs";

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
      timeout_secs: null,
      run: { ...agentJob.run, permission: null, mcp_config: null },
    });
  });

  it("keeps a job's fallback model through an edit, though the form doesn't show it", () => {
    const pi: Job = { ...agentJob, run: { ...agentJob.run, agent: "pi", model: "qwen", fallback_model: "claude-haiku-5-5" } };
    const saved = fromDraft(toDraft(pi), pi);
    expect(typeof saved !== "string" && saved.run.kind === "agent" && saved.run.fallback_model).toBe("claude-haiku-5-5");
    // A new job has none.
    const fresh = fromDraft(toDraft(pi));
    expect(typeof fresh !== "string" && fresh.run.kind === "agent" && fresh.run.fallback_model).toBeFalsy();
  });

  it("won't build an agent job that names no account, and leaves the rest to the daemon", () => {
    const d = { ...emptyDraft(), name: "x", cron: "not a cron", folder: "rel", model: "", prompt: "" };
    expect(fromDraft(d)).toMatch(/account/);
    const built = fromDraft({ ...d, env: "inherit" });
    expect(typeof built).toBe("object");
    expect(fromDraft({ ...d, kind: "command", command: "true" })).toMatchObject({ run: { kind: "command", env: "inherit" } });
  });
});
