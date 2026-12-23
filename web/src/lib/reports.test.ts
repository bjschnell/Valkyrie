import { describe, expect, it } from "vitest";
import type { JobView, RunReport, SessionInfo } from "../proto";
import { allReports, headline, inboxReports, outcome, parseReportHash, reportHash, reportJob, reportSession, unreadReports } from "./reports";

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
