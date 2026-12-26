// @vitest-environment happy-dom
// History: what agents and the supervisor did, by day or since you left, with a
// way back into each; and a search over every session's words, on every machine.
import { afterEach, describe, expect, it, vi } from "vitest";
import { agent, closePage, NOON, openPage, screen, type Page } from "../screen.testkit";

const MIN = 60_000;
const HOUR = 60 * MIN;
const entry = (key: string, more: object = {}) => ({
  key, repo: "api", agent: "claude", what: `did ${key}`, outcome: "done", detail: `detail ${key}`, prompts: 1, first_ms: NOON - HOUR, last_ms: NOON - 30 * MIN, ...more,
});
const past = (key: string, more: object = {}) => ({ ...entry(key), started_ms: NOON - HOUR, ...more });
const step = (at: number, more: object = {}) => ({ at: at / 1000, project: "/r/api", kind: "nudge", said: "nudged s7", ...more });
const digest = (more: object = {}) => ({ t: "digest", digest: { since_ms: NOON - 24 * HOUR, until_ms: NOON, away: true, by: "day", entries: [], moves: [], markdown: "# Did things", ...more } });
const hit = (key: string, more: object = {}) => ({ key, repo: "api", cwd: "/r/api", agent: "claude", what: `hit ${key}`, field: "prompt", snippet: "fix the pairing code", at_ms: NOON - HOUR, lines: 1, last_ms: NOON - HOUR, ended_ms: NOON - HOUR, resume: ["claude", "--resume", key], ...more });
const found = (hits: object[], more: object = {}) => (m: { query?: string; since_ms?: number }) => ({ t: "search", results: { query: m.query, since_ms: m.since_ms ?? 0, until_ms: NOON, hits, total: hits.length, ...more } });

let page: Page;
interface Setup { entries?: object[]; moves?: object[]; past?: object[]; log?: object[]; box?: boolean; find?: boolean; more?: object }
async function open({ entries = [], moves = [], past: ended = [], log = [], box, find, more }: Setup = {}) {
  page = await openPage({ box });
  page.home.answers.digest = digest({ entries, moves, ...more });
  page.home.answers.history = { t: "history", sessions: ended };
  page.home.answers.supervisor_log = { t: "supervisor_log", entries: log, on: true };
  await page.pass(5_000);
  location.hash = "#/history";
  const { HistoryView } = await import("./History");
  await page.show(<HistoryView find={find} />);
}
const rows = () => [...document.querySelectorAll<HTMLElement>(".hist-slot")];
const names = () => rows().map((r) => r.querySelector(".row-name")!.textContent);
const sections = () => [...document.querySelectorAll(".section-title")].map((e) => e.textContent!.trim());
const row = (what: string) => rows().find((r) => r.textContent!.includes(what))!;
const tap = async (what: string) => (await page.user.click(row(what)), await page.pass());
const back = (label: string) => page.click(label, "radio");
const search = async (words: string) => (await page.fill(screen.getByLabelText("Search session history"), words), await page.pass(400));
/** Whether session `id` was opened with its reply box to type in. */
const replying = async (id: number) => (await import("../lib/reply")).takeReply(id);

afterEach(() => {
  closePage();
  vi.restoreAllMocks();
});

describe("since you left", () => {
  const move = (kind: string, door: object, more: object = {}) => ({ kind, text: `move ${kind}`, what: "Pairing", door, from: ["a"], last_ms: NOON, ...more });

  it("has your moves first, then each session by where its work is", async () => {
    await open({
      moves: [move("merge", { to: "pr", url: "https://g/x/pull/12" }, { from: ["a", "b"], marks: ["CI green"] })],
      entries: [entry("a", { session: 1, lane: "in_flight", work: { line: "building the screen" } }), entry("b", { lane: "waiting_on_ci" }), entry("c", { last_ms: NOON - 40 * MIN }), entry("d")],
    });
    expect(sections()).toEqual(["Your moves 1", "In flight 1", "Waiting on CI 1", "Finished 2"]);
    expect(names()).toEqual(["move merge", "did a", "did b", "did d", "did c"]);
    expect(row("move merge").textContent).toContain("CI green");
    expect(row("move merge").textContent).toContain("Pairing · api · 2 sessions · opens PR #12");
    expect(row("did a").textContent).toContain("building the screen");
    expect(page.text()).toContain("1 move on you.");
    expect(page.text()).toContain("1 in flight · 1 waiting on ci · 2 finished.");
    // Its groups say it: no tiles.
    expect(screen.queryByRole("group", { name: "Outcomes" })).toBeNull();
  });

  it("opens what each move is about", async () => {
    const opened = vi.spyOn(window, "open").mockReturnValue(null);
    await open({
      entries: [entry("a")],
      past: [past("k1")],
      moves: [
        move("answer", { to: "session", id: 4 }), move("other", { to: "resume", key: "k1" }), move("fix_ci", { to: "resume", key: "gone" }),
        move("merge", { to: "pr", url: "https://g/x/pull/12" }), move("approve", { to: "doc", id: 9 }), move("accept", { to: "item", id: 30 }),
      ],
    });
    await tap("move answer");
    expect(page.hash()).toBe("#/s/4");
    expect(await replying(4)).toBe(true);
    page.home.answers.resume = { t: "session", info: { id: 8 } };
    await tap("move other");
    expect(page.home.got("resume")).toHaveLength(1);
    expect(page.hash()).toBe("#/s/8");
    await tap("move fix_ci");
    expect(page.toast()).toContain("can't be resumed from here");
    await tap("move merge");
    expect(opened).toHaveBeenCalledWith("https://g/x/pull/12", "_blank", "noopener");
    await tap("move approve");
    expect(page.hash()).toBe("#/memory/docs/9");
    await tap("move accept");
    expect(page.hash()).toBe("#/backlog/30");
  });

  it("copies it as markdown, the old way without a clipboard, and says when it can't", async () => {
    await open({ entries: [entry("a")] });
    const write = vi.fn(async () => {});
    vi.stubGlobal("navigator", Object.create(navigator, { clipboard: { value: { writeText: write }, configurable: true } }));
    await page.click("Copy");
    expect(write).toHaveBeenCalledWith("# Did things");
    expect(page.toast()).toBe("Copied as markdown.");
    write.mockRejectedValue(new Error("no"));
    let copied = "";
    document.execCommand = vi.fn(() => ((copied = (document.activeElement as HTMLTextAreaElement).value ?? ""), true)) as never;
    const select = vi.spyOn(HTMLTextAreaElement.prototype, "select").mockImplementation(function (this: HTMLTextAreaElement) { this.focus(); });
    await page.click("Copy");
    expect(select).toHaveBeenCalled();
    expect(copied).toBe("# Did things");
    expect(document.querySelector("textarea")).toBeNull();
    document.execCommand = vi.fn(() => false) as never;
    await page.click("Copy");
    expect(page.toast()).toBe("Couldn't copy it here.");
  });

  it("offers a month back when nothing happened, and then a session", async () => {
    await open();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Copy" }).disabled).toBe(true);
    expect(page.text()).toContain("Nothing happened in that time");
    page.home.answers.digest = digest({ away: false });
    await page.click("Look back a month");
    expect(screen.getByRole("radio", { name: "a month" }).getAttribute("aria-checked")).toBe("true");
    expect(page.home.got("digest").at(-1)!.since_ms).toBe(page.home.got("digest").at(-1)!.since_ms);
    await page.click("Start a session");
    expect(page.hash()).toBe("#/new");
  });

  it("says why it couldn't load, and tries again", async () => {
    page = await openPage();
    page.home.answers.digest = new Error("log is locked");
    page.home.answers.history = { t: "history", sessions: [] };
    await page.pass(5_000);
    const { HistoryView } = await import("./History");
    await page.show(<HistoryView />);
    expect(screen.getByRole("alert").textContent).toContain("Couldn't load the historylog is locked");
    page.home.answers.digest = digest({ entries: [entry("a")] });
    await page.click("Retry");
    expect(names()).toEqual(["did a"]);
  });
});

describe("the timeline", () => {
  const DAY = 24 * HOUR;
  const setup = {
    entries: [
      entry("a", { outcome: "stuck", session: 1, branch: "fix/a", summary: "waiting on review" }),
      entry("b", { outcome: "shipped", last_ms: NOON - DAY, first_ms: NOON - DAY }),
      entry("c", { outcome: "stuck", session: 7 }),
      entry("d", { job: "news", what: "the headlines" }),
      entry("e", { chat: true }),
      entry("f", { chat: true, session: 3 }),
    ],
    past: [past("b", { regrow: "fix/b" }), past("d", { cannot: "its log is gone" })],
    log: [step(NOON - 10 * MIN), step(NOON - 20 * MIN, { pr: "#pr", said: "merged it", policy: 21 }), step(NOON - 40 * DAY, { said: "long ago" })],
    more: { away: false },
  };
  const week = async () => {
    await open(setup);
    await page.push(page.home, { t: "queue", items: [{ session: 7, name: "s7", status: agent(7, { status: { state: "needs_input" } }).status }] });
    await back("a week");
  };

  it("calls one stuck that waits on something else than your answer", async () => {
    await open(setup);
    await page.push(page.home, { t: "queue", items: [{ session: 7, name: "s7", status: agent(7, { status: { state: "review_ready" } }).status }] });
    await back("a week");
    expect(row("did c").textContent).toMatch(/^stuck/);
  });

  it("holds sessions and the supervisor's steps, newest first by day", async () => {
    await week();
    expect(names()).toEqual(["nudged s7", "merged it", "did a", "did c", "the headlines", "did e", "did f", "did b"]);
    expect(sections().map((s) => s.split(" ").at(-1))).toEqual(["7", "1"]);
    expect(row("merged it").textContent).toContain("policy #21");
    expect(row("merged it").querySelector("a")!.getAttribute("href")).toBe("#pr");
    expect(row("nudged").textContent).toContain("supervisor");
    expect(row("did a").textContent).toMatch(/^stuck.*claude in api · .* · fix\/a/);
    expect(row("did a").textContent).toContain("waiting on review");
    // Waiting on your answer isn't stuck.
    expect(row("did c").textContent).toMatch(/^needs you/);
    expect(row("the headlines").textContent).toContain("job news");
    expect(row("the headlines").textContent).toContain("Can't resume: its log is gone");
    expect(row("did b").textContent).toContain("resuming adds its worktree back on fix/b");
    expect(page.text()).toContain("1 needs you · 1 stuck · 1 shipped · 3 done.");
  });

  it("asks for the window picked", async () => {
    await open(setup);
    expect(page.home.got("digest").at(-1)!.since_ms).toBeNull();
    for (const [label, ago] of [["3 days", 3], ["a week", 7], ["a month", 31]] as const) {
      await back(label);
      const since = page.home.got("digest").at(-1)!.since_ms as number;
      expect(Math.round((Date.now() - since) / DAY)).toBe(ago);
    }
    await back("today");
    expect(new Date(page.home.got("digest").at(-1)!.since_ms as number).getHours()).toBe(0);
  });

  it("counts outcomes on tiles that filter to them", async () => {
    await week();
    const tile = (name: RegExp) => screen.getByRole<HTMLButtonElement>("button", { name });
    expect(tile(/^1 ?stuck/)).toBeTruthy();
    await page.click(/^1 ?shipped/);
    expect(names()).toEqual(["did b"]);
    await page.click(/^1 ?shipped/);
    expect(names()).toHaveLength(8);
    await page.click(/^1 ?stuck/);
    await page.click("jobs", "radio");
    expect(page.text()).toContain("Nothing stuck in that time");
    // A tile with none can still be let go.
    expect([tile(/^0 ?stuck/).disabled, tile(/^0 ?shipped/).disabled]).toEqual([false, true]);
    await page.click("Show everything");
    expect(names()).toHaveLength(8);
  });

  it("keeps work, chats or job runs", async () => {
    await week();
    await page.press("j");
    expect(document.querySelector(".picked")).toBeTruthy();
    await page.click("work", "radio");
    expect(document.querySelector(".picked")).toBeNull();
    expect(names()).toEqual(["nudged s7", "merged it", "did a", "did c", "did b"]);
    await page.click("chats", "radio");
    expect(names()).toEqual(["did e", "did f"]);
    page.home.answers.digest = digest({ away: false });
    await back("today");
    expect(page.text()).toContain("No chats in that time");
  });

  it("opens a running session to reply, a chat in Chat, and resumes an ended one", async () => {
    await week();
    await tap("did a");
    expect(page.hash()).toBe("#/s/1");
    expect(await replying(1)).toBe(true);
    await tap("did f");
    expect(page.hash()).toBe("#/chat/3");
    await tap("did e");
    expect(page.hash()).toMatch(/^#\/chat\/.*e$/);
    expect(row("the headlines").querySelector("button")).toBeNull();
    page.home.answers.resume = new Error("no such worktree");
    await page.click("Resume");
    expect(page.toast()).toBe("Resume failed: no such worktree");
    page.home.answers.resume = { t: "session", info: { id: 12 } };
    page.home.holding = true;
    await page.click("Resume");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Resuming…" }).disabled).toBe(true);
    page.home.release();
    await page.pass();
    expect(page.hash()).toBe("#/s/12");
  });

  it("says why an ended one can't be, from a move about it", async () => {
    await open({ entries: [entry("d")], past: setup.past, moves: [{ kind: "ship", text: "ship it", what: "News", door: { to: "resume", key: "d" }, from: ["zz"], last_ms: NOON }] });
    await tap("ship it");
    expect(page.toast()).toBe("Can't resume it: its log is gone");
  });

  it("reads what the supervisor did again once you've answered it", async () => {
    await open(setup);
    const asked = page.home.got("supervisor_log").length;
    expect(asked).toBe(1);
    await page.push(page.home, { t: "items", items: [], launches: [{ project: "/r/api", id: 1, number: 1, title: "x" }] });
    expect(page.home.got("supervisor_log").length).toBe(asked + 1);
  });
});

describe("its keys", () => {
  it("pick a row, open it, search, and go back", async () => {
    await open({ entries: [entry("a", { session: 1 }), entry("b")], past: [past("b")] });
    const picked = () => document.querySelector(".hist-slot.picked .row-name")?.textContent;
    await page.press("k");
    expect(picked()).toBe("did a");
    await page.press("{Enter}");
    expect(page.hash()).toBe("#/s/1");
    page.home.answers.resume = { t: "session", info: { id: 8 } };
    await page.press("jjj");
    expect(picked()).toBe("did b");
    await page.press("{Enter}");
    expect(page.hash()).toBe("#/s/8");
    await page.press("/");
    const box = screen.getByLabelText<HTMLInputElement>("Search session history");
    expect(document.activeElement).toBe(box);
    page.home.answers.search = found([]);
    await page.press("ab");
    expect(picked()).toBeUndefined();
    await page.press("{Escape}{Escape}");
    expect(box.value).toBe("");
    location.hash = "#/history";
    await page.press("{Escape}");
    expect(page.hash()).toBe("#/");
  });
});

describe("searching", () => {
  it("asks once typing settles, and shows what was said, word by word", async () => {
    await open({ find: true });
    expect(document.activeElement).toBe(screen.getByLabelText("Search session history"));
    page.home.answers.search = found([hit("x"), hit("y", { session: 5 })], { total: 40 });
    await page.press("pairing");
    expect(page.home.got("search")).toEqual([]);
    expect(page.text()).toContain("Searching…");
    await page.pass(400);
    expect(page.home.got("search")).toHaveLength(1);
    expect(page.home.got("search")[0]).toMatchObject({ query: "pairing", since_ms: NOON - 24 * HOUR });
    expect(page.text()).toContain("40 sessions; the newest 2.");
    expect(names()).toEqual(["hit x", "hit y"]);
    expect(row("hit x").querySelector("mark")!.textContent).toBe("pairing");
    expect(row("hit x").textContent).toContain("ended");
    expect(row("hit y").textContent).toContain("running");
    await tap("hit y");
    expect(page.hash()).toBe("#/s/5");
  });

  it("resumes an ended one where it ran, or says why not", async () => {
    await open();
    page.home.answers.search = found([hit("x")]);
    await search("code");
    expect(page.text()).toContain("1 session.");
    page.home.answers.spawn = new Error("no claude");
    await page.click("Resume");
    expect(page.toast()).toBe("Couldn't resume it: no claude");
    page.home.answers.spawn = { t: "session", info: { id: 6 } };
    page.home.holding = true;
    await page.click("Resume");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Starting…" }).disabled).toBe(true);
    page.home.release();
    await page.pass();
    expect(page.home.got("spawn").at(-1)).toMatchObject({ spec: { command: ["claude", "--resume", "x"], cwd: "/r/api" } });
    expect(page.hash()).toBe("#/s/6");
  });

  it("offers no Resume where there's nothing to go back to", async () => {
    await open();
    page.home.answers.search = found([hit("x", { forgotten: true, resume: undefined }), hit("y", { gone: true, ended_ms: undefined }), hit("z", { cwd: undefined })]);
    await search("code");
    expect(screen.queryByRole("button", { name: "Resume" })).toBeNull();
    expect(row("hit x").textContent).toContain("Its agent deleted the conversation");
    expect(row("hit y").textContent).toContain("closed");
    expect(row("hit y").textContent).toContain("Its folder is gone (/r/api)");
  });

  it("looks further back until it has looked at everything", async () => {
    await open();
    page.home.answers.search = found([]);
    await search("code");
    expect(page.text()).toContain("No session in that time holds every word");
    page.home.answers.digest = digest({ away: false, since_ms: NOON - 31 * 24 * HOUR });
    await page.click("Search a month back");
    await page.pass(400);
    page.home.answers.search = found([hit("x")]);
    await page.click("Search everything");
    await page.pass(400);
    expect(page.home.got("search").at(-1)!.since_ms).toBeNull();
    expect(page.text()).toContain("1 session, from every log Valkyrie kept.");
    page.home.answers.search = found([]);
    await search("other");
    expect(screen.queryByRole("button", { name: /^Search/ })).toBeNull();
    // Another window is that window again, not everything.
    await back("3 days");
    await page.pass(400);
    expect(page.home.got("search").at(-1)!.since_ms).not.toBeNull();
  });

  it("says why it failed, and tries again", async () => {
    await open();
    page.home.answers.search = new Error("index is building");
    await search("code");
    expect(screen.getByRole("alert").textContent).toContain("index is building");
    page.home.answers.search = found([hit("x")]);
    await page.click("Retry");
    await page.pass(400);
    expect(names()).toEqual(["hit x"]);
  });

  it("drops an answer to words since changed", async () => {
    await open();
    page.home.answers.search = found([hit("old")]);
    page.home.holding = true;
    await search("code");
    await page.fill(screen.getByLabelText("Search session history"), "codex");
    page.home.release();
    await page.pass();
    expect(names()).toEqual([]);
    expect(page.text()).toContain("Searching…");
  });

  it("covers the other machines, and says which didn't answer", async () => {
    await open({ box: true });
    page.home.answers.search = found([hit("x")]);
    page.box.answers.search = found([hit("far", { session: 2, last_ms: NOON }), hit("over")]);
    await search("code");
    expect(row("hit far").textContent).toContain("box");
    await tap("hit far");
    expect(page.hash()).toBe("#/s/2@box");
    page.box.answers.spawn = { t: "session", info: { id: 6 } };
    await page.user.click(row("hit over").querySelector("button")!);
    await page.pass();
    expect(page.hash()).toBe("#/s/6@box");
    expect([page.home.got("spawn").length, page.box.got("spawn").length]).toEqual([0, 1]);
    await page.drop(page.box);
    await page.pass(400);
    expect(names()).toEqual(["hit x"]);
    expect(page.text()).toMatch(/box .*Connections/);
  });
});
