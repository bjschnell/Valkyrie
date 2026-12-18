import { describe, expect, it } from "vitest";
import type { RunReport, SessionInfo } from "../proto";
import { headline, outcome, reportHash, reportSession, unreadReports } from "./reports";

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

  it("links the run's session only while it's the same one", () => {
    const s = (id: number, created_unix: number) => ({ id, created_unix }) as SessionInfo;
    expect(reportSession(report(), [s(4, 100)])?.id).toBe(4);
    // Another session took its id after a restart.
    expect(reportSession(report(), [s(4, 200)])).toBeNull();
    expect(reportSession(report(), [])).toBeNull();
  });
});
