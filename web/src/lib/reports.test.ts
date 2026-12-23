import { describe, expect, it } from "vitest";
import type { JobView, RunReport, SessionInfo } from "../proto";
import { attention, recordLine, type RecordAttn } from "./attention";
import {
  allReports,
  chatReports,
  headline,
  inboxReports,
  outcome,
  parseReportHash,
  replySeed,
  reportHash,
  reportJob,
  reportSession,
  unreadReports,
  waitingReports,
} from "./reports";

const report = (over: Partial<RunReport> = {}): RunReport => ({
  id: 1,
  job: "mail",
  session: 4,
  started: 100,
  cwd: "/home/u",
  agent: "claude",
  ok: true,
  message: "\n  Three new mails.\nNone urgent.",
  at_ms: 0,
  read: false,
  push: "on_failure",
  place: "project",
  ...over,
});

describe("reports", () => {
  it("lists the unread ones, says how each went, and quotes its first line", () => {
    const list = [report({ id: 3 }), report({ id: 2, read: true }), report({ id: 1, ok: false, why: "asked a question" })];
    expect(unreadReports(list).map((r) => r.id)).toEqual([3, 1]);
    expect(outcome(list[0])).toBe("done");
    expect(outcome(list[2])).toBe("asked a question");
    expect(outcome(report({ ok: false }))).toBe("failed");
    expect(headline(list[0])).toBe("Three new mails.");
    expect(headline(report({ message: "" }))).toBe("");
    expect(reportHash(7)).toBe("#/report/7");
  });

  it("names another host's report by its page, and reads the address back (#503)", () => {
    expect(reportHash(7, "box")).toBe("#/report/7@box");
    expect(parseReportHash("#/report/7")).toEqual({ id: 7, host: "" });
    expect(parseReportHash("#/report/7@box")).toEqual({ id: 7, host: "box" });
    expect(parseReportHash("#/report/7@Box!")).toBeNull();
    expect(parseReportHash("#/reports")).toBeNull();
  });

  it("merges home's and other hosts' unread reports newest first, each tagged (#503)", () => {
    const home = [report({ id: 2, at_ms: 30 }), report({ id: 1, at_ms: 10, read: true })];
    const far = [{ host: "box", reports: [report({ id: 2, at_ms: 40 }), report({ id: 1, at_ms: 20 })] }];
    expect(inboxReports(home, far).map(({ r, host }) => `${r.id}@${host}`)).toEqual(["2@box", "2@", "1@box"]);
  });

  it("keeps personal reports out of the Inbox and lists them in Chat, every host's (#526)", () => {
    const home = [
      report({ id: 3, at_ms: 30, place: "personal" }),
      report({ id: 2, at_ms: 20 }),
      // From a daemon too old to say: a project's.
      report({ id: 1, at_ms: 10, place: undefined as unknown as "project" }),
    ];
    const far = [{ host: "huginn", reports: [report({ id: 9, at_ms: 40, place: "personal" })] }];
    expect(inboxReports(home, far).map(({ r, host }) => `${r.id}@${host}`)).toEqual(["2@", "1@"]);
    expect(chatReports(home, far).map(({ r, host }) => `${r.id}@${host}`)).toEqual(["9@huginn", "3@"]);
    // A personal failure waiting in Needs you is drawn there, not here (#527).
    const failed = report({ id: 5, at_ms: 50, place: "personal", ok: false, waiting: true });
    expect(chatReports([failed, ...home], far).map(({ r }) => r.id)).toEqual([9, 3]);
  });

  it("keeps every unread personal report in Chat, topped up with the newest read ones", () => {
    const p = (id: number, read: boolean) => report({ id, at_ms: id, read, place: "personal" });
    const few = [p(9, true), p(8, false), p(7, true), p(6, true), p(5, true), p(4, true), p(3, true)];
    expect(chatReports(few, []).map(({ r }) => r.id)).toEqual([9, 8, 7, 6, 5]);
    const many = [1, 2, 3, 4, 5, 6].map((id) => p(id, false)).concat([p(0, true)]);
    expect(chatReports(many, []).map(({ r }) => r.id)).toEqual([6, 5, 4, 3, 2, 1]);
  });

  it("seeds a reply chat with the report quoted (#526)", () => {
    const seed = replySeed(report({ job: "news", ok: false, why: "exited 2", message: "line one\n\nline two" }), "huginn");
    expect(seed).toMatch(/^About the report from job "news" on huginn \(exited 2, .+\):\n\n> line one\n>\n> line two\n\n$/);
    expect(replySeed(report({ message: "" }))).toContain("> (no message)");
  });

  it("puts a waiting failure in Needs you, every host's, and not under Reports too (#527)", () => {
    const home = [
      report({ id: 3, ok: false, why: "exited 3", waiting: true, at_ms: 30, message: "disk full" }),
      report({ id: 2, ok: false, why: "exited 1", at_ms: 20 }),
      report({ id: 1, ok: false, waiting: true, read: true, at_ms: 10 }),
    ];
    const far = [{ host: "box", reports: [report({ id: 9, ok: false, why: "asked a question", waiting: true, at_ms: 40 })] }];
    const failed = waitingReports(home, far);
    expect(failed.map(({ r, host }) => `${r.id}@${host}`)).toEqual(["9@box", "3@"]);
    expect(inboxReports(home, far).map(({ r, host }) => `${r.id}@${host}`)).toEqual(["2@"]);
    const list = attention({ queue: [], proposals: [], launches: [], items: [], failed });
    expect(list.map((a) => a.key)).toEqual(["x3", "x9@box"]);
    expect(recordLine(list[0] as RecordAttn)).toEqual({ word: "Failed", name: "mail", where: "", ask: "exited 3 · disk full" });
    expect(recordLine(list[1] as RecordAttn).where).toBe("on box");
  });

  it("lists every report, read or not, from home and other hosts newest first (#510)", () => {
    const home = [report({ id: 2, at_ms: 30 }), report({ id: 1, at_ms: 10, read: true })];
    const far = [{ host: "box", reports: [report({ id: 2, at_ms: 40, read: true }), report({ id: 1, at_ms: 20 })] }];
    expect(allReports(home, far).map(({ r, host }) => `${r.id}@${host}`)).toEqual(["2@box", "2@", "1@box", "1@"]);
    expect(allReports([], [])).toEqual([]);
  });

  it("links the run's session only while it's the same one", () => {
    const s = (id: number, created_unix: number) => ({ id, created_unix }) as SessionInfo;
    expect(reportSession(report(), [s(4, 100)])?.id).toBe(4);
    // Another session took its id after a restart.
    expect(reportSession(report(), [s(4, 200)])).toBeNull();
    expect(reportSession(report(), [])).toBeNull();
  });

  it("finds the report's job on its host, by its name or, from an older host, its label (#528)", () => {
    const jobs = (...names: string[]) => names.map((name) => ({ job: { name } }) as unknown as JobView);
    // The daemon named it: that, while the job is there.
    expect(reportJob(report({ job: "mail (fallback haiku)", job_name: "mail" }), jobs("mail"))).toBe("mail");
    expect(reportJob(report({ job: "mail", job_name: "mail" }), jobs("other"))).toBeNull();
    // An older host's report: its label, or the label less the fallback.
    expect(reportJob(report({ job: "mail" }), jobs("mail"))).toBe("mail");
    expect(reportJob(report({ job: "mail (fallback anthropic/haiku)" }), jobs("mail"))).toBe("mail");
    // A run started by hand, a job removed, or jobs not read yet: none.
    expect(reportJob(report({ job: "by-hand" }), jobs("mail"))).toBeNull();
    expect(reportJob(report({ job: "mail" }), null)).toBeNull();
  });
});
