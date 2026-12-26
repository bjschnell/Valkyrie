// @vitest-environment happy-dom
// Reports: what unattended runs left, on every machine, and one report's page.
import { afterEach, describe, expect, it, vi } from "vitest";
import { agent, closePage, NOON, openPage, screen, type Page } from "../screen.testkit";

const report = (id: number, more: object = {}) => ({
  id, job: "news", session: 90 + id, started: NOON / 1000 - 300, cwd: "/r/api", agent: "claude", ok: true, message: "# News\n\nAll **fine**", at_ms: NOON - id * 60_000, read: false, push: "always", place: "project", ...more,
});
const job = (name: string, last: object | null = null) => ({ job: { name, schedule: "0 9 * * *", command: ["claude"], cwd: "/r/api" }, next_ms: null, last, runs: [] });
const run = (report: number | null, more: object = {}) => ({ id: 1, job: "news", trigger: "schedule", started_ms: NOON - 300_000, ended_ms: NOON - 60_000, report, ...more });

let page: Page;
interface Setup { reports?: object[]; far?: object[] | null; jobs?: object[] | null; paired?: boolean; sessions?: object[] }
async function open({ reports = [], far = null, jobs = null, paired = true, sessions = [] }: Setup = {}) {
  page = await openPage({ box: far !== null, ready: ({ home, box, local }) => {
    home.answers.list = { t: "sessions", sessions };
    box.answers.list = { t: "sessions", sessions };
    if (!paired) local.removeItem("valk.host.box");
  } });
  await page.pass(5_000);
  await page.push(page.home, { t: "reports", items: reports });
  if (jobs) await page.push(page.home, { t: "jobs", jobs });
  if (far && paired) await page.push(page.box, { t: "reports", items: far });
}
const button = (name: string) => screen.queryByRole<HTMLButtonElement>("button", { name });
const marked = (d = page.home) => d.got("mark_report_read").map((m) => m.id);

afterEach(() => {
  closePage();
  vi.restoreAllMocks();
});

describe("the list", () => {
  const show = async (setup: Setup) => {
    await open(setup);
    const { ReportsView } = await import("./Reports");
    location.hash = "#/history/reports";
    await page.show(<ReportsView />);
  };
  const rows = () => [...document.querySelectorAll(".run-report-row")].map((e) => e.textContent);

  it("has every machine's, newest first, read or not", async () => {
    await show({ reports: [report(1, { read: true }), report(3, { ok: false, why: "exited 1", message: "" })], far: [report(2, { job: "backup" })] });
    expect(rows()).toEqual(["news · donehomeAll fine1m", "backup · doneboxAll fine2m", "news · exited 1homeno message3m"]);
    await page.user.click(screen.getByRole("button", { name: /backup/ }));
    expect(page.hash()).toBe("#/report/2@box");
    await page.drop(page.box);
    expect(rows()).toHaveLength(2);
  });

  it("says how one gets there when it's empty, and goes back", async () => {
    await show({});
    expect(page.text()).toContain("No reports yet");
    await page.click("Back");
    expect(page.hash()).toBe("#/");
  });

  it("goes by keys, from the machines to pair down", async () => {
    await show({ reports: [report(1)], far: [], paired: false });
    await page.press("o");
    expect(page.hash()).toBe("#/history/reports");
    await page.press("j{Enter}");
    expect(page.hash()).toBe("#/settings/connections@box");
    await page.press("jjo");
    expect(page.hash()).toBe("#/report/1");
    await page.press("k{Enter}");
    expect(page.hash()).toBe("#/settings/connections@box");
    location.hash = "#/history/reports";
    await page.press("{Escape}");
    expect(page.hash()).toBe("#/history/reports");
    expect(document.querySelector(".picked")).toBeNull();
    await page.press("{Escape}");
    expect(page.hash()).toBe("#/");
  });
});

describe("one report", () => {
  const show = async (setup: Setup, id = 1, host?: string) => {
    await open(setup);
    const { ReportView } = await import("./Reports");
    location.hash = `#/report/${id}`;
    await page.show(<ReportView id={id} host={host} />);
  };

  it("shows the run's words and facts, and marks it read once", async () => {
    await show({ reports: [report(1), report(2)] });
    expect(document.querySelector("article strong, article b")!.textContent).toBe("fine");
    expect(page.text()).toContain("Done");
    expect(page.text()).toContain("Folder/r/api");
    expect(marked()).toEqual([1]);
    await page.pass(1_000);
    expect(marked()).toEqual([1]);
    // Not a job's: nothing to open or run again.
    expect([button("Open job"), button("Run again"), button("Session")]).toEqual([null, null, null]);
    await page.press("o");
    expect(page.toast()).toBe("news isn't a scheduled job here");
    await page.press("s");
    expect(page.hash()).toBe("#/report/1");
  });

  it("shows a command's output as it was printed, or that there was none", async () => {
    await show({ reports: [report(1, { agent: "generic", message: "# not a heading" }), report(2, { message: "" })] });
    expect(document.querySelector("pre")!.textContent).toBe("# not a heading");
    const { ReportView } = await import("./Reports");
    await page.turn(<ReportView id={2} />);
    expect(page.text()).toContain("The run left no message.");
  });

  it("opens its job and session, and runs it again, first when it failed", async () => {
    const reports = [report(1, { ok: false, why: "exited 1" })];
    await show({ reports, jobs: [job("news", run(1))], sessions: [agent(91, { created_unix: NOON / 1000 - 300 })] });
    expect(page.text()).toContain("Failed: exited 1");
    expect(page.text()).toContain("Started by");
    expect(page.home.got("jobs")).toEqual([]);
    expect(button("Run again")!.className).toBe("primary");
    expect(button("Reply")!.className).toBe("ghost");
    await page.click("Run again");
    expect(page.home.got("jobs").at(-1)).toMatchObject({ action: { do: "run", name: "news" } });
    expect(page.toast()).toBe("news started");
    await page.click("Open job");
    expect(page.hash()).toBe("#/job/news");
    await page.click("Session");
    expect(page.hash()).toBe("#/s/91");
  });

  it("finds its run in the job's history when it isn't the last", async () => {
    page = undefined as never;
    await open({ reports: [report(1)], jobs: [job("news", run(2))] });
    page.home.answers.jobs = { t: "job_runs", runs: [run(2), run(1, { trigger: "now" })] };
    const { ReportView } = await import("./Reports");
    await page.show(<ReportView id={1} />);
    expect(page.home.got("jobs").at(-1)).toMatchObject({ action: { do: "history", name: "news" } });
    expect(page.text()).toContain("Started byyou");
    expect(button("Reply")!.className).toBe("primary");
  });

  it("starts a chat about it", async () => {
    await show({ reports: [report(1)] });
    document.body.insertAdjacentHTML("beforeend", '<textarea class="composer-text"></textarea>');
    await page.click("Reply");
    expect(document.activeElement!.className).toBe("composer-text");
    document.querySelector(".composer-text")!.remove();
    expect(page.hash()).toBe("#/chat");
    const { composerDraft } = await import("./Composer");
    expect(composerDraft()).toMatch(/^About the report from job "news" \(done, .*\):\n\n> # News\n>\n> All \*\*fine\*\*\n\n$/);
  });

  it("goes back where you came from, or to its list", async () => {
    await show({ reports: [report(1), report(2, { place: "personal" })] });
    const length = vi.spyOn(history, "length", "get").mockReturnValue(3);
    const went = vi.spyOn(history, "back").mockImplementation(() => {});
    await page.press("q");
    expect(went).toHaveBeenCalled();
    length.mockReturnValue(1);
    await page.click("Back");
    expect(page.hash()).toBe("#/history/reports");
    const { ReportView } = await import("./Reports");
    await page.turn(<ReportView id={2} />);
    await page.press("{Escape}");
    expect(page.hash()).toBe("#/chat");
  });

  it("says when there's no such one", async () => {
    await show({ reports: [report(1)] }, 7);
    expect(page.text()).toContain("No such report");
    await page.press("rc");
    expect(page.toast()).toBe("No such report");
    expect(page.hash()).toBe("#/report/7");
    await page.click("All reports");
    expect(page.hash()).toBe("#/history/reports");
  });

  it("on another machine is run again there", async () => {
    await open({ far: [report(1, { ok: false })], reports: [] });
    await page.push(page.box, { t: "jobs", jobs: [job("news", run(2))] });
    page.box.answers.jobs = { t: "job_runs", runs: [run(1)] };
    const { ReportView } = await import("./Reports");
    await page.show(<ReportView id={1} host="box" />);
    expect(page.text()).toContain("Started by");
    await page.click("Run again");
    expect(page.box.got("jobs").map((m) => (m.action as { do: string }).do)).toEqual(["history", "run"]);
    expect(page.home.got("jobs")).toEqual([]);
  });

  it("is marked read once the daemon can hear it", async () => {
    await open({ reports: [report(1)] });
    page.store.useApp.setState({ status: "reconnecting" });
    const { ReportView } = await import("./Reports");
    await page.show(<ReportView id={1} />);
    expect(marked()).toEqual([]);
    page.store.useApp.setState({ status: "open" });
    await page.pass();
    expect(marked()).toEqual([1]);
  });

  it("on another machine is read there, or says it isn't connected", async () => {
    await show({ reports: [report(1, { message: "home's" })], far: [report(1, { message: "far away" })] }, 1, "box");
    expect(page.text()).toContain("far away");
    expect(page.text()).toContain("Hostbox");
    expect([marked(), marked(page.box)]).toEqual([[], [1]]);
    const { ReportView } = await import("./Reports");
    await page.turn(<ReportView id={5} host="nowhere" />);
    expect(page.text()).toContain("Not paired with nowhere");
    page.store.useApp.setState((s) => ({ hosts: { box: { ...s.hosts.box, status: "connecting", reports: [] } } }));
    await page.turn(<ReportView id={5} host="box" />);
    expect(page.text()).toContain("Connecting to box…");
    await page.click("Hosts");
    expect(page.hash()).toBe("#/settings/connections");
  });
});
