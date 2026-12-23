import { describe, expect, it } from "vitest";
import type { Place, RunReport, SessionInfo } from "../proto";
import { chatRuns, inInbox, runLabel } from "./runs";

const run = (id: number, place?: Place, over: Partial<SessionInfo> = {}) =>
  ({ id, name: "claude", exited: null, created_unix: id, unattended: { job: "news", push: "never", place }, ...over }) as SessionInfo;

describe("job runs", () => {
  it("keeps personal runs and chats out of the Inbox, and an older daemon's runs in it", () => {
    const list = [run(1, "personal"), run(2, "project"), run(3), run(4, undefined, { unattended: undefined }), run(5, undefined, { kind: "chat", unattended: undefined })];
    expect(list.filter(inInbox).map((s) => s.id)).toEqual([2, 3, 4]);
  });

  it("lists every host's live personal runs in Chat, newest first", () => {
    const reported = [{ session: 8, started: 8 }, { session: 1, started: 99 }] as RunReport[];
    const home = [run(1, "personal"), run(2, "project"), run(7, "personal", { exited: 0 }), run(8, "personal")];
    const far = [{ host: "huginn", sessions: [run(5, "personal")], reports: [] }];
    // 8 has filed its report, which stands for it; 1's is an older session's.
    expect(chatRuns({ sessions: home, reports: reported }, far).map(({ s, host }) => `${s.id}@${host}`)).toEqual(["5@huginn", "1@"]);
  });

  it("says the job unless the name does", () => {
    expect(runLabel(run(1))).toBe("job news");
    expect(runLabel(run(1, "project", { name: "job: news" }))).toBeNull();
    expect(runLabel(run(1, undefined, { unattended: undefined }))).toBeNull();
  });
});
