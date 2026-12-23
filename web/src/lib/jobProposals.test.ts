import { describe, expect, it } from "vitest";
import { proposalHash, proposer, spec, specDiff } from "./jobProposals";
import { attention, recordLine } from "./attention";
import { parseThing } from "./routes";
import { HOME } from "./fleet";
import type { Job, JobProposal } from "../proto";

const job = (over: Partial<Extract<Job["run"], { kind: "agent" }>> = {}): Job => ({
  name: "mail",
  cron: "0 7 * * *",
  folder: "/h",
  profile: null,
  push: "on_failure",
  timeout_secs: null,
  paused: false,
  quiet: false,
  run: {
    kind: "agent",
    agent: "claude",
    model: "haiku",
    prompt: "@mail.md",
    env: { file: "/h/.config/valk/api.env" },
    permission: null,
    allowed_tools: [],
    mcp_config: null,
    ...over,
  },
});

const proposal = (over: Partial<JobProposal> = {}): JobProposal => ({
  id: 4,
  job: job(),
  by: "claude",
  session: [3, 1],
  session_name: "assistant",
  made_ms: 1000,
  ...over,
});

describe("a proposed job (#522)", () => {
  it("flags what hands the run more than the defaults, the env file as its path", () => {
    const flagged = spec(job({ allowed_tools: ["Read", "Bash(gh:*)"], permission: "bypassPermissions" }))
      .filter((f) => f.flag)
      .map((f) => [f.label, f.value]);
    expect(flagged).toEqual([
      ["permission", "bypassPermissions"],
      ["allow", "Read, Bash(gh:*)"],
      ["env", "/h/.config/valk/api.env"],
    ]);
    const command: Job = { ...job(), run: { kind: "command", argv: ["sh", "-c", "restic backup"], env: "inherit" } };
    expect(spec(command).find((f) => f.label === "command")).toEqual({ label: "command", value: "sh -c 'restic backup'", flag: true });
    expect(spec(command).find((f) => f.label === "env")?.flag).toBe(false);
  });

  it("a change shows only what it changes", () => {
    expect(specDiff(job(), job({ allowed_tools: ["Read"], permission: "acceptEdits" }))).toEqual([
      { label: "permission", before: "", after: "acceptEdits", flag: false },
      { label: "allow", before: "", after: "Read", flag: true },
    ]);
  });

  it("is a Decide row in Needs you, after the decisions, saying whose it is", () => {
    const list = attention({ queue: [], proposals: [], launches: [], items: [], jobProposals: [proposal()] });
    expect(list.map((a) => a.key)).toEqual(["j4"]);
    const a = list[0];
    if (a.kind !== "decide") throw new Error("not a record");
    expect(recordLine(a)).toEqual({ word: "Job", name: "mail", where: "from claude in assistant", ask: "a new job to approve" });
    const change = attention({ queue: [], proposals: [], launches: [], items: [], jobProposals: [proposal({ was: job() })] })[0];
    if (change.kind !== "decide") throw new Error("not a record");
    expect(recordLine(change).ask).toBe("a change to approve");
    expect(proposer(proposal({ session_name: null }))).toBe("claude");
  });

  it("opens in the Jobs dialog by its id", () => {
    expect(parseThing(proposalHash(4))).toEqual({ page: "job-form", name: null, host: HOME, proposal: 4 });
    expect(parseThing(proposalHash(4, "box"))).toEqual({ page: "job-form", name: null, host: "box", proposal: 4 });
    expect(parseThing("#/jobs/proposal/x")).toBeNull();
  });
});
