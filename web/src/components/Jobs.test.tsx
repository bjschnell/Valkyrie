// @vitest-environment happy-dom
// The Jobs section: every machine's jobs, one job's page and what you can do
// with it, adding and editing one, and the card for one an agent proposed.
import { afterEach, describe, expect, it } from "vitest";
import { closePage, NOON, openPage, pickWord, screen, agent, within, type Page, type Size } from "../screen.testkit";
import type { Daemon } from "../store.testkit";

const claude = { kind: "agent", agent: "claude", model: "haiku", prompt: "Read the news", env: { file: "/home/u/haiku.env" } };
const tidy = { kind: "command", argv: ["tidy", "--all files"], env: "inherit" };
const job = (name: string, more: object = {}) => ({ name, cron: "0 7 * * *", folder: "/home/u/notes", push: "on_failure", run: claude, ...more });
const run = (id: number, more: object = {}) => ({ id, job: "news", trigger: "schedule", started_ms: NOON - 3_600_000, ended_ms: NOON - 3_500_000, ok: true, ...more });
const view = (name: string, more: object = {}, rest: object = {}) => ({ job: job(name, more), next_ms: NOON + 3_600_000, ...rest });
const report = (id: number, message: string) => ({ id, job: "news", session: 9, started: 1, cwd: "/", agent: "claude", ok: true, message, at_ms: NOON, read: true, push: "always" });

let page: Page;
let Jobs: typeof import("./Jobs");
interface Setup {
  size?: Size;
  box?: boolean;
  jobs?: object[] | null;
  boxJobs?: object[] | null;
  proposals?: object[];
  ready?: (p: Page) => void;
}
async function load({ size = "wide", box = false, jobs = [], boxJobs = [], proposals = [], ready }: Setup = {}) {
  page = await openPage({ size, box });
  ready?.(page);
  await page.pass(5_000);
  if (jobs) await page.push(page.home, { t: "jobs", jobs, proposals });
  if (box && boxJobs) await page.push(page.box, { t: "jobs", jobs: boxJobs, proposals });
  Jobs = await import("./Jobs");
}
/** The actions `d` was asked for, but for reading a job's runs. */
const acts = (d: Daemon = page.home) => d.got("jobs").map((m) => m.action as { do: string; job?: object }).filter((a) => a.do !== "history" && a.do !== "list");
const names = () => [...document.querySelectorAll(".row-name")].map((e) => e.textContent!.replace(/\s+/g, " ").trim());
const picked = () => document.querySelector(".row.picked .row-name")?.textContent?.split(" ")[0];
const row = (name: string) => [...document.querySelectorAll<HTMLElement>(".row")].find((r) => r.textContent!.startsWith(name))!;
const button = (name: string | RegExp) => screen.queryByRole<HTMLButtonElement>("button", { name });
const press = async (el: HTMLElement) => (await page.user.click(el), await page.pass());

afterEach(closePage);

describe("the list", () => {
  const open = async (setup: Setup = {}) => {
    await load(setup);
    await page.show(<Jobs.JobsView />);
  };

  it("says when each runs in words, when next, and how the last run went", async () => {
    await open({
      jobs: [
        view("news", { quiet: true, reports: "personal" }, { last: run(1) }),
        view("tidy", { run: tidy, paused: true }, { last: run(2, { ok: false, why: "exited 3" }) }),
        view("once", { run: { ...claude, fallback_model: "sonnet" } }, { next_ms: null, last: run(3, { ended_ms: null }) }),
        view("odd", { cron: "*/7 * * * *" }, { last: run(4, { ok: false, why: "skipped: still running (session 4)" }) }),
        view("fresh"),
        view("off", { paused: true }),
      ],
    });
    expect(names()).toEqual(["news", "tidy", "once", "odd", "fresh", "off"]);
    const sub = (name: string) => row(name).querySelector(".row-sub")!.textContent;
    expect(sub("news")).toBe("Every day at 07:00 · next in 1 h · last run ok");
    expect(sub("tidy")).toBe("Every day at 07:00 · paused · last run failed: exited 3");
    expect(sub("once")).toBe("Every day at 07:00 · no next run · running now");
    expect(sub("odd")).toBe("*/7 * * * * · next in 1 h · last run skipped: still running (session 4)");
    expect(sub("fresh")).toBe("Every day at 07:00 · next in 1 h · hasn't run yet");
    expect(sub("off")).toBe("Every day at 07:00 · paused");
    expect(document.querySelector(".count")!.textContent).toBe("6");
    await press(row("tidy"));
    expect(page.hash()).toBe("#/job/tidy");
  });

  it("offers a first one once it knows there are none", async () => {
    await open({ jobs: null });
    expect(page.text()).not.toContain("No jobs yet");
    await page.push(page.home, { t: "jobs", jobs: [] });
    expect(page.text()).toContain("No jobs yet");
    // The page's one filled button; the empty list's offer is a plain one.
    const adds = screen.getAllByRole("button", { name: "New job" });
    expect(adds.map((b) => b.className)).toEqual(["primary", "ghost"]);
    await press(adds[1]);
    expect(page.hash()).toBe("#/jobs/new");
  });

  it("has every machine's, and says why one's are missing", async () => {
    await open({ box: true, jobs: [view("news")], boxJobs: null });
    expect(row("box").textContent).toContain("loading its jobs…");
    await page.push(page.box, { t: "jobs", jobs: [view("backup")] });
    expect(names().map((n) => n.split(" ")[0])).toEqual(["news", "backup"]);
    await press(row("backup"));
    expect(page.hash()).toBe("#/job/backup@box");
    await page.drop(page.box, 4411);
    expect(names().map((n) => n.split(" ")[0])).toEqual(["news", "box:"]);
    expect(document.querySelector(".count")!.textContent).toBe("1");
  });

  it("can be one machine's, and a new job starts there", async () => {
    await open({ box: true, jobs: [view("news")], boxJobs: [view("backup")] });
    await page.click("New job");
    expect(page.hash()).toBe("#/jobs/new");
    await page.press("j");
    await page.user.selectOptions(screen.getByRole("combobox", { name: "Host" }), "box");
    await page.pass();
    expect(picked()).toBeUndefined();
    expect(names().map((n) => n.split(" ")[0])).toEqual(["backup"]);
    await page.click("New job");
    expect(page.hash()).toBe("#/jobs/new@box");
    await page.drop(page.box);
    expect(names()).toEqual([]);
    await page.click("Show all hosts");
    expect(row("news")).toBeTruthy();
  });

  it("moves with the keys", async () => {
    await open({ box: true, jobs: [view("news"), view("tidy")] });
    await page.drop(page.box, 4411);
    await page.press("{Enter}");
    expect(page.hash()).toBe("");
    const opens: string[] = [];
    for (let i = 0; i < 4; i++) {
      await page.press("j{Enter}");
      opens.push(page.hash());
    }
    expect(opens).toEqual(["#/job/news", "#/job/tidy", "#/settings/connections@box", "#/settings/connections@box"]);
    await page.press("k");
    expect(picked()).toBe("tidy");
    await page.press("{Escape}");
    expect(picked()).toBeUndefined();
    await page.press("a");
    expect(page.hash()).toBe("#/jobs/new");
    await page.press("{Escape}");
    expect(page.hash()).toBe("#/");
  });
});

describe("a job's page", () => {
  const open = async (v: object | null, { runs = [], host = "", ...setup }: Setup & { runs?: object[] | Error; host?: string } = {}) => {
    await load({
      ...setup,
      box: host !== "",
      [host ? "boxJobs" : "jobs"]: v ? [v] : [],
      ready: (p) => {
        (host ? p.box : p.home).answers.jobs = (m) => ((m.action as { do: string }).do === "history" ? (runs instanceof Error ? runs : { t: "job_runs", runs }) : { t: "done" });
        setup.ready?.(p);
      },
    });
    await page.show(<Jobs.JobPage name="news" host={host} />);
  };

  it("says what it runs, as whom, and what it may do", async () => {
    await open(view("news", { quiet: true, reports: "project", run: { ...claude, permission: "acceptEdits", allowed_tools: ["Read", "Bash(gh:*)"] } }));
    expect([...document.querySelectorAll(".facts > *, dl > *")].map((e) => e.textContent).join(" | ")).toContain("claude haiku");
    expect(document.querySelector(".title-sub")!.textContent).toMatch(/^Every day at 07:00 · next \w+ 15 Jan 13:00$/);
    expect(page.text()).toContain("Cron line0 7 * * *");
    for (const t of ["/home/u/haiku.env", "acceptEdits, Read, Bash(gh:*)", "/home/u/notes", "Quiet if it says nothing", "On Home, whatever its folder", "Read the news", "No runs yet"]) expect(page.text()).toContain(t);
  });

  it("shows a command, and the login it inherits", async () => {
    await open(view("news", { run: { ...tidy, env: { file: "/e" } } }));
    expect(page.text()).toContain("Commandtidy '--all files'");
    expect(page.text()).toContain("Env file");
    closePage();
    await open(view("news", { run: { ...claude, env: "inherit" } }));
    expect(page.text()).toContain("the daemon's login (inherit)");
  });

  it("folds a long prompt until you ask", async () => {
    await open(view("news", { run: { ...claude, prompt: "one\ntwo\nthree" } }));
    expect(document.querySelector(".job-text .folded")).toBeTruthy();
    await page.click("Show all");
    expect(document.querySelector(".job-text .folded")).toBeNull();
    await page.click("Show less");
    expect(document.querySelector(".job-text .folded")).toBeTruthy();
  });

  it("lists its runs, each leading to its report or else its session", async () => {
    const usage = { input_tokens: 1000, output_tokens: 20, cache_read_tokens: 500, cache_write_tokens: 0, cost_usd: 0.01 };
    await open(view("news"), {
      runs: [
        run(5, { trigger: "now", ended_ms: null, session: [4, 100] }),
        run(4, { report: 40, session: [3, 100], usage }),
        run(3, { ok: false, why: "timed out", trigger: "missed", session: [3, 999] }),
      ],
      ready: (p) => (p.home.answers.list = { t: "sessions", sessions: [agent(3, { created_unix: 100 }), agent(4, { created_unix: 100 })] }),
    });
    await page.push(page.home, { t: "reports", items: [report(40, "Three stories today")] });
    const rows = [...document.querySelectorAll<HTMLElement>(".job-run")];
    expect(rows.map((r) => r.getAttribute("href"))).toEqual(["#/s/4", "#/report/40", null]);
    expect(rows[0].textContent).toContain("running");
    expect(rows[0].textContent).toContain("by hand · 1h 00m");
    expect(rows[1].textContent).toContain("Three stories today");
    expect(rows[1].textContent).toContain("scheduled · 1m 40s · 1.5k in · 20 out · $0.010");
    // Session 3 today isn't the one that run had.
    expect(rows[2].textContent).toContain("timed outmissed while down");
    expect(screen.getAllByRole("link", { name: "Session" }).map((a) => a.getAttribute("href"))).toEqual(["#/s/3"]);
    const opens: string[] = [];
    for (let i = 0; i < 3; i++) {
      location.hash = "";
      await page.press("j{Enter}");
      opens.push(page.hash());
    }
    expect(opens).toEqual(["#/s/4", "#/report/40", ""]);
  });

  it("reads the runs again when one ends", async () => {
    let runs = [run(1, { ended_ms: null })];
    await load({ jobs: [view("news", {}, { last: runs[0] })], ready: (p) => (p.home.answers.jobs = () => ({ t: "job_runs", runs })) });
    await page.show(<Jobs.JobPage name="news" host="" />);
    expect(document.querySelector(".job-run-outcome")!.textContent).toBe("· running");
    runs = [run(1)];
    await page.push(page.home, { t: "jobs", jobs: [view("news", {}, { last: runs[0] })] });
    expect(document.querySelector(".job-run-outcome")!.textContent).toBe("· ok");
  });

  it("runs it, pauses it, and retries only a failed one", async () => {
    await open(view("news"));
    await page.click("Run now");
    expect(page.toast()).toBe("news started");
    await page.click("Pause");
    expect(button("Retry")).toBeNull();
    await page.press("R");
    expect(acts()).toEqual([{ do: "run", name: "news", retry: false }, { do: "pause", name: "news", paused: true }]);
    await page.push(page.home, { t: "jobs", jobs: [view("news", { paused: true }, { last: run(1, { ok: false }) })] });
    await page.click("Resume");
    await page.click("Retry");
    expect(acts().slice(2)).toEqual([{ do: "pause", name: "news", paused: false }, { do: "run", name: "news", retry: true }]);
  });

  it("is removed on the second tap only", async () => {
    await open(view("news"));
    await page.click("Remove");
    await page.press("{Escape}");
    expect(button("Remove news?")).toBeNull();
    await page.click("Remove");
    expect(acts()).toEqual([]);
    await page.click("Remove news?");
    expect(acts()).toEqual([{ do: "remove", name: "news" }]);
    expect(page.toast()).toBe("news removed; its runs stay");
    expect(page.hash()).toBe("#/jobs");
  });

  it("says why something was refused, and stays", async () => {
    await open(view("news"), { ready: (p) => (p.home.answers.jobs = new Error("already running")) });
    expect(page.text()).toContain("No runs yet");
    await page.click("Run now");
    expect(page.toast()).toBe("already running");
    await page.click("Remove");
    await page.click("Remove news?");
    expect(page.hash()).toBe("");
  });

  it("has its keys", async () => {
    await open(view("news", {}, { last: run(1, { ok: false }) }), { runs: [run(1)] });
    await page.press("rpR");
    expect(acts().map((a) => a.do)).toEqual(["run", "pause", "run"]);
    await page.press("e");
    expect(page.hash()).toBe("#/job/news/edit");
    await page.press("jk{Escape}");
    expect(page.hash()).toBe("#/job/news/edit");
    await page.press("{Escape}");
    expect(page.hash()).toBe("#/jobs");
    location.hash = "";
    await page.press("q");
    expect(page.hash()).toBe("#/jobs");
  });

  it("of another machine acts there", async () => {
    await open(view("news"), { host: "box", runs: [run(4, { report: 40 })] });
    expect(page.text()).toContain("· on box");
    expect(document.querySelector(".job-run")!.getAttribute("href")).toBe("#/report/40@box");
    await page.click("Run now");
    expect(acts(page.box)).toEqual([{ do: "run", name: "news", retry: false }]);
    expect(acts()).toEqual([]);
    await page.click("Edit");
    expect(page.hash()).toBe("#/job/news@box/edit");
  });

  it("says when there's no such job, or its machine is away", async () => {
    await open(null);
    expect(page.text()).toContain("No such job");
    await page.press("rRpe");
    expect(acts()).toEqual([]);
    expect(page.hash()).toBe("");
    await page.click("All jobs");
    expect(page.hash()).toBe("#/jobs");
    closePage();
    await open(null, { host: "box" });
    await page.drop(page.box, 4411);
    expect(page.text()).toContain("box isn't connected");
    expect(page.text()).not.toContain("No such job");
    await page.click("Back");
    expect(page.hash()).toBe("#/jobs");
  });
});

describe("adding or editing one", () => {
  const field = (label: string) => screen.getByLabelText<HTMLInputElement>(new RegExp(`^${label}`));
  const choose = (label: string, option: string) => page.user.selectOptions(field(label), option);
  const pick = (name: string) => page.click(name, "radio");
  const form = async (props: Partial<Parameters<typeof Jobs.JobForm>[0]> = {}, setup: Setup = {}) => {
    await load(setup);
    await page.show(<Jobs.JobForm name={null} host="" {...props} />);
  };
  const put = (d?: Daemon) => acts(d)[0];

  it("adds an agent's job with everything it's given", async () => {
    await form();
    await page.fill(field("Name"), "news");
    await choose("When", "Another time…");
    await page.fill(field("Cron line"), " 0 7 * * * ");
    await choose("Folder", "Another folder…");
    await page.fill(field("Folder path"), "/home/u/notes");
    await pick("Codex");
    expect(screen.queryByLabelText(/^MCP config/)).toBeNull();
    await pick("Claude");
    await page.fill(field("Model"), "haiku");
    await page.fill(field("Fallback model"), "sonnet");
    await page.fill(field("Prompt"), "Read the news");
    await page.fill(field("Runs as"), "/home/u/haiku.env");
    await page.fill(field("Permission"), "acceptEdits");
    await page.fill(field("Tools"), "Read, Bash(gh:*)");
    await page.fill(field("MCP config"), "/m.json");
    await page.fill(field("Timeout"), "1.5");
    await pick("Push always");
    await pick("Quiet if it says nothing");
    await pick("In Chat");
    await page.click("Save");
    expect(put()).toEqual({
      do: "put",
      replace: false,
      job: {
        name: "news", cron: "0 7 * * *", folder: "/home/u/notes", profile: null, push: "always", timeout_secs: 90, paused: false, quiet: true, reports: "personal",
        run: { kind: "agent", agent: "claude", model: "haiku", fallback_model: "sonnet", prompt: "Read the news", env: { file: "/home/u/haiku.env" }, permission: "acceptEdits", allowed_tools: ["Read", "Bash(gh:*)"], mcp_config: "/m.json" },
      },
    });
    expect(page.hash()).toBe("#/job/news");
  });

  it("offers common times in words and the known repositories (#724)", async () => {
    const repo = (path: string) => ({ path, label: path, last_ms: 0, added: false });
    await form({}, { ready: (p) => (p.home.answers.repos = { t: "repos", list: { repos: [repo("/r/api"), repo("/r/web")], folders: [], hidden: [] } }) });
    await page.fill(field("Name"), "tidy");
    await choose("When", "Weekdays at 07:00");
    expect(screen.queryByLabelText("Cron line")).toBeNull();
    await choose("Folder", "web");
    await pick("A command");
    await page.fill(field("Command"), "true");
    await page.click("Save");
    expect(put()).toMatchObject({ job: { cron: "0 7 * * 1-5", folder: "/r/web" } });
  });

  it("starts another time from the one picked, and says it in words", async () => {
    await form();
    await choose("When", "Mondays at 09:00");
    await choose("When", "Another time…");
    expect(field("Cron line").value).toBe("0 9 * * 1");
    await page.fill(field("Cron line"), "30 9 * * 1");
    expect(page.text()).toContain("Mondays at 09:30.");
  });

  it("adds a command's with Ctrl+Enter", async () => {
    await form();
    await page.fill(field("Name"), "tidy");
    await pick("A command");
    await page.fill(field("Command"), "tidy '--all files'");
    await page.press("{Control>}{Enter}{/Control}");
    expect(put()).toMatchObject({ job: { run: tidy } });
  });

  it("says what's missing or refused, and keeps what you wrote", async () => {
    await form({}, { ready: (p) => (p.home.answers.jobs = new Error("the folder doesn't exist")) });
    await page.fill(field("Name"), "news");
    await page.click("Save");
    expect(screen.getByRole("alert").textContent).toContain("an agent job names the account it runs as");
    expect(acts()).toEqual([]);
    await page.fill(field("Runs as"), "inherit");
    await page.click("Save");
    expect(screen.getByRole("alert").textContent).toBe("the folder doesn't exist");
    expect(field("Name").value).toBe("news");
    expect(page.hash()).toBe("");
    await page.press("{Escape}");
    expect(page.hash()).toBe("#/jobs");
  });

  it("isn't left by an input method's Escape", async () => {
    await form();
    await page.fill(field("Prompt"), "日本");
    pickWord(field("Prompt"), "Escape");
    await page.pass();
    expect(page.hash()).toBe("");
    expect(field("Prompt").value).toBe("日本");
  });

  it("can put a new one on another machine", async () => {
    await form({}, { box: true });
    await page.user.selectOptions(screen.getByRole("combobox", { name: "Host" }), "box");
    await page.fill(field("Name"), "tidy");
    await pick("A command");
    await page.click("Save");
    expect(put(page.box)).toMatchObject({ do: "put", job: { name: "tidy" } });
    expect(acts()).toEqual([]);
    expect(page.hash()).toBe("#/job/tidy@box");
    await page.drop(page.box);
    await page.click("Put it on home");
    expect(field("Name").value).toBe("tidy");
  });

  it("edits one that arrives after the page, and only replaces it", async () => {
    await form({ name: "news", host: "box" }, { box: true, boxJobs: null });
    expect(screen.getByRole("heading").textContent).toBe("Edit news");
    await page.push(page.box, { t: "jobs", jobs: [view("news", { profile: "lean", timeout_secs: 90 })] });
    expect(field("Model").value).toBe("haiku");
    expect(field("Timeout").value).toBe("1.5");
    expect(screen.queryByLabelText(/^Name/)).toBeNull();
    expect(screen.queryByRole("combobox", { name: "Host" })).toBeNull();
    await page.fill(field("Model"), "sonnet");
    // Another push doesn't take what you typed.
    await page.push(page.box, { t: "jobs", jobs: [view("news")] });
    expect(field("Model").value).toBe("sonnet");
    await page.click("Save");
    expect(put(page.box)).toMatchObject({ do: "put", replace: true, job: { name: "news", run: { model: "sonnet" } } });
    await page.click("Back");
    expect(page.hash()).toBe("#/job/news@box");
  });

  it("approves a proposed one as you changed it", async () => {
    const p = { id: 3, job: job("news"), by: "claude", session_name: "notes", made_ms: NOON };
    await form({ proposal: 3 }, { proposals: [p] });
    expect(screen.getByRole("heading").textContent).toBe("Approve a new job");
    expect(page.text()).toContain("proposed by claude in notes");
    await page.fill(field("Model"), "sonnet");
    await page.click("Approve");
    expect(put()).toMatchObject({ do: "answer", id: 3, approve: true, job: { run: { model: "sonnet" } } });
    closePage();
    await form({ proposal: 3 }, { proposals: [{ ...p, was: job("news") }] });
    expect(screen.getByRole("heading").textContent).toBe("Approve the change to news");
    expect(screen.queryByLabelText(/^Name/)).toBeNull();
    closePage();
    await form({ proposal: 3 });
    expect(page.text()).toContain("This proposal was answered or replaced.");
    await page.click("Back");
    expect(page.hash()).toBe("#/");
  });
});

describe("the card for a proposed job", () => {
  const card = async (p: object, setup: Setup = {}, host = "") => {
    await load(setup);
    const { JobProposalCard } = await import("./JobProposalCard");
    await page.show(<JobProposalCard p={{ id: 3, job: job("news"), by: "claude", made_ms: NOON - 60_000, ...p } as never} host={host} />);
  };
  const flagged = () => [...document.querySelectorAll(".job-spec-row.flag dt")].map((e) => e.textContent);

  it("shows the whole job, marking what gives it more than the defaults", async () => {
    await card({ job: job("news", { run: { ...claude, permission: "bypassPermissions", allowed_tools: ["Bash"], mcp_config: "/m" } }) });
    expect(page.text()).toContain("new job");
    expect(flagged()).toEqual(["permission", "allow", "mcp config", "env"]);
    await page.click("Approve");
    expect(acts()).toEqual([{ do: "answer", id: 3, approve: true, job: null }]);
    expect(page.toast()).toBe("news approved: it's scheduled");
  });

  it("shows only what a change changes", async () => {
    await card({ was: job("news", { timeout_secs: 60 }), job: job("news", { run: { ...claude, model: "opus", permission: "plan" } }) });
    expect([...document.querySelectorAll(".job-spec-row")].map((r) => r.textContent)).toEqual(["modelhaiku → opus", "permission– → plan", "timeout1 min → 30 min"]);
    await page.click("Reject");
    expect(acts()).toEqual([{ do: "answer", id: 3, approve: false, job: null }]);
    expect(page.toast()).toBe("news rejected");
  });

  it("is answered, or edited first, on the machine it came from", async () => {
    await card({}, { box: true, ready: (p) => (p.box.answers.jobs = new Error("already answered")) }, "box");
    expect(within(document.querySelector<HTMLElement>(".card-head")!).getByText(/on box/)).toBeTruthy();
    await page.click("Approve");
    expect(screen.getByRole("alert").textContent).toBe("already answered");
    expect(page.toast()).toBeUndefined();
    expect(acts()).toEqual([]);
    expect(acts(page.box)).toHaveLength(1);
    await page.click("Edit");
    expect(page.hash()).toBe("#/jobs/proposal/3@box");
  });
});
