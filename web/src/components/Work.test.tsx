// @vitest-environment happy-dom
// Flow: what's in flight, by stage, and starting a feature's orchestrator.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { agent, closePage, NOON, openPage, screen, within, type Page, type Size } from "../screen.testkit";
import { item } from "../store.testkit";

const S = NOON / 1000;
const PR = (n: number) => `https://github.com/u/api/pull/${n}`;
const it_ = (id: number, title: string, more: object = {}) => item(id, { title, kind: "feature", project: "/r/api", created: S - id, updated: S - 60, boot: 1, body: "", ...more });
/** A feature nobody drives: one piece working, one in review, one shipped, the rest to come. */
const FEATURE = [
  it_(1, "Pairing"),
  it_(2, "Codes", { parent: 1, sessions: [7] }),
  it_(3, "Screen", { parent: 1, pr: PR(9), sessions: [8] }),
  it_(4, "Keys", { parent: 1, status: "shipped" }),
  it_(5, "Docs", { parent: 1, blocked_by: [2] }),
  it_(6, "Words", { parent: 1, mine: true }),
];
const ALONE = it_(20, "Login loops", { sessions: [9], project: "/r/web" });
const SESSIONS = [agent(7, { name: "coder", report: "tests 4/9" }), agent(8, { name: "drawer", status: { state: "review_ready" } }), agent(9, { name: "fixer", status: { state: "needs_input", summary: "Which port?" } })];

let page: Page;
interface Setup { items?: object[]; sessions?: object[]; size?: Size; prs?: object[]; queue?: object[]; box?: boolean; keep?: Record<string, string> }
async function open({ items = [...FEATURE, ALONE], sessions = SESSIONS, size = "wide", prs = [], queue, box, keep = {} }: Setup = {}) {
  page = await openPage({ size, box });
  page.home.answers.list = { t: "sessions", sessions };
  page.home.answers.supervisor_watch = { t: "supervisor_watch", prs, on: true };
  page.home.answers.piece_reviews = { t: "text", text: "on" };
  page.home.answers.launch_item = { t: "session", info: agent(30) };
  await page.pass(5_000);
  await page.push(page.home, { t: "items", items });
  if (queue) await page.push(page.home, { t: "queue", items: queue });
  page.store.useApp.setState({ boot: 1 });
  for (const [k, v] of Object.entries(keep)) page.local.setItem(k, v);
  const { Work } = await import("./Work");
  await page.show(<Work tab="flow" />);
}
const feature = (name = "Feature: Pairing") => screen.getByRole("region", { name });
const branch = (title: string) => screen.getByRole("button", { name: new RegExp(`^\\w*#\\d+.* ${title}\\. `) });
const picked = () => document.querySelector<HTMLElement>(".flow .picked")?.dataset.item ?? null;
const sheet = () => screen.queryByRole("dialog");

beforeEach(() => void vi.spyOn(Element.prototype, "scrollIntoView").mockImplementation(() => {}));
afterEach(() => {
  closePage();
  vi.restoreAllMocks();
});

describe("what's in flight", () => {
  it("shows a feature's pieces, each at its stage, and items on their own", async () => {
    await open({ prs: [{ url: PR(9), project: "/r/api", state: "green", detail: "" }] });
    expect(branch("Codes").getAttribute("aria-label")).toBe("api#2 Codes. In progress. Running 5m, tests 4/9");
    expect(branch("Codes").textContent).toContain("claude · coder");
    expect(branch("Screen").getAttribute("aria-label")).toMatch(/PR open\. You: merge PR #9$/);
    expect(branch("Keys").getAttribute("aria-label")).toContain("Shipped");
    expect(document.querySelector(".flow-tally")!.textContent).toBe("1 needs you1 running");
    const todo = within(screen.getByRole("list", { name: "Not started" })).getAllByRole("button").map((b) => b.textContent);
    expect(todo).toEqual(["Yoursapi#6Words", "After #2api#5Docs"]);
    expect(within(screen.getByRole("region", { name: "On their own" })).getAllByRole("button")).toHaveLength(1);
    expect(branch("Login loops").getAttribute("aria-label")).toContain("You: Which port?");
  });

  it("goes to the session on a piece, else to its card", async () => {
    await open();
    await page.user.click(branch("Codes"));
    expect(page.hash()).toBe("#/s/7");
    await page.user.click(branch("Keys"));
    expect(page.hash()).toBe("#/backlog");
    expect(page.state().focusItem).toBe(4);
    await page.click(/Docs/);
    expect(page.state().focusItem).toBe(5);
  });

  it("says when there's nothing", async () => {
    await open({ items: [it_(1, "Later")] });
    expect(page.text()).toContain("Nothing in flight");
    expect(document.querySelector(".lane-keys")).toBeNull();
  });

  it("asks how the pull requests are again every 15 seconds, and does without", async () => {
    await open();
    const asked = () => page.home.got("supervisor_watch").length;
    const before = asked();
    page.home.answers.supervisor_watch = { t: "supervisor_watch", prs: [{ url: PR(9), project: "/r/api", state: "red", detail: "lint failed" }], on: true };
    await page.pass(15_100);
    expect(asked()).toBe(before + 1);
    expect(branch("Screen").getAttribute("aria-label")).toContain("Blocked: lint failed");
    page.home.answers.supervisor_watch = new Error("unknown request");
    await page.pass(60_100);
    expect(branch("Screen").getAttribute("aria-label")).toContain("Blocked: lint failed");
  });

  it("has them read from GitHub as it opens, and when you come back to it", async () => {
    await open();
    const fresh = () => page.home.got("supervisor_watch").filter((m) => "fresh" in m && m.fresh).length;
    expect(fresh()).toBe(1);
    await page.pass(15_100);
    expect(fresh()).toBe(1);
    const seen = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    document.dispatchEvent(new Event("visibilitychange"));
    expect(fresh()).toBe(1);
    seen.mockRestore();
    document.dispatchEvent(new Event("visibilitychange"));
    expect(fresh()).toBe(2);
    window.dispatchEvent(new Event("focus"));
    expect(fresh()).toBe(3);
  });

  it("shows the supervisor's flag on a session", async () => {
    await open({ queue: [{ session: 8, name: "drawer", status: SESSIONS[1].status, flag: { reason: "conflicts with main" } }] });
    expect(branch("Screen").getAttribute("aria-label")).toContain("Blocked: conflicts with main");
  });

  it("is one repository's when one's picked", async () => {
    await open();
    await page.click("web", "radio");
    expect(screen.queryByRole("region", { name: "Feature: Pairing" })).toBeNull();
    expect(branch("Login loops")).toBeTruthy();
    await page.click("All", "radio");
    expect(feature()).toBeTruthy();
  });

  it("is the picked machine's", async () => {
    await open({ box: true });
    page.box.answers.supervisor_watch = { t: "supervisor_watch", prs: [], on: true };
    await page.push(page.box, { t: "items", items: [it_(1, "Theirs", { boot: 0, pr: PR(3) })] });
    page.store.pickHost("box");
    await page.pass();
    expect(branch("Theirs").getAttribute("aria-label")).toContain("Waiting: PR #3 open");
    expect(screen.queryByRole("region", { name: "Feature: Pairing" })).toBeNull();
  });

  it("forgets one machine's pull requests on another", async () => {
    await open({ box: true, prs: [{ url: PR(9), project: "/r/api", state: "red", detail: "lint failed" }] });
    page.box.answers.supervisor_watch = new Error("unknown request");
    await page.push(page.box, { t: "items", items: [it_(1, "Theirs", { boot: 0, pr: PR(9) })] });
    page.store.pickHost("box");
    await page.pass();
    expect(branch("Theirs").getAttribute("aria-label")).toContain("Waiting: PR #9 open");
  });

  it("names a chain by its first, with no orchestrator to start", async () => {
    await open({ items: [it_(1, "First", { pr: PR(1) }), it_(2, "Second", { pr: PR(2), blocked_by: [1] })] });
    expect(feature("Chain: First")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Start" })).toBeNull();
    await page.press("jj");
    expect(picked()).toBe("2");
  });

  it("leads from a feature's name to it in Features", async () => {
    await open();
    const name = within(feature()).getByRole("link", { name: "Pairing" });
    expect(name.getAttribute("href")).toBe("#/work/features/1");
    // Flow is a section of its own: its heading, and no tabs (#750).
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Flow");
    expect(document.querySelector(".section-tabs")).toBeNull();
    await page.click("Tiles", "radio");
    expect(screen.getByRole("link", { name: "Pairing" }).getAttribute("href")).toBe("#/work/features/1");
    expect(screen.queryByRole("link", { name: "On their own" })).toBeNull();
  });

  it("counts what it leaves out", async () => {
    const more = Array.from({ length: 9 }, (_, i) => it_(30 + i, `Later ${i}`, { parent: 1 }));
    const shipped = Array.from({ length: 6 }, (_, i) => it_(50 + i, `Old ${i}`, { parent: 1, status: "shipped" }));
    await open({ items: [...FEATURE, ...more, ...shipped] });
    const rest = within(feature()).getByRole("link", { name: /more/ });
    expect(rest.textContent).toMatch(/^\d+ more not started · \d+ more finished$/);
    expect(rest.getAttribute("href")).toBe("#/work/features/1");
  });
});

describe("the keys", () => {
  it("step through each feature's orchestrator and pieces, and open one", async () => {
    await open();
    await page.press("{Enter}");
    expect([page.hash(), sheet()]).toEqual(["", null]);
    await page.press("j");
    expect(picked()).toBe("1");
    await page.press("jj");
    expect(picked()).toBe("3");
    await page.press("k{Enter}");
    expect(page.hash()).toBe("#/s/7");
    await page.press("{Escape}");
    expect(picked()).toBeNull();
    await page.press("j{Enter}");
    expect(sheet()).toBeTruthy();
  });

  it("go to a new item, and home", async () => {
    await open();
    await page.press("n");
    expect(page.hash()).toBe("#/backlog/new");
    await page.press("q");
    expect(page.hash()).toBe("#/");
    await page.press("a");
    await page.click("Back");
    expect(page.hash()).toBe("#/");
  });

  it("move in the features tab too", async () => {
    await open();
    const { Work } = await import("./Work");
    await page.turn(<Work tab="features" />);
    await page.press("jl");
    expect(document.querySelector(".features .picked")).toBeTruthy();
    expect(page.text()).toContain("list, tree");
    await page.turn(<Work tab="flow" />);
    expect(picked()).toBeNull();
    await page.press("j");
    await page.turn(<Work tab="features" />);
    await page.turn(<Work tab="flow" />);
    expect(picked()).toBeNull();
    await page.turn(<Work tab="features" />);
    await page.press("jl");
    await page.press("{Escape}{Escape}h{Enter}");
    expect(document.querySelector(".features")).toBeTruthy();
  });

  it("the address of a feature another repository's filter hides shows it", async () => {
    await open({ keep: { "valk.backlog.repo": "/r/web" } });
    const { Work } = await import("./Work");
    await page.turn(<Work tab="features" feature={2} />);
    expect(document.querySelector(".feature h2")!.textContent).toBe("Pairing");
    expect(page.local.getItem("valk.backlog.repo")).toBe("/r/web");
  });
});

describe("starting a feature's orchestrator", () => {
  it("says first what it does with each piece, then starts it", async () => {
    await open({ prs: [{ url: PR(9), project: "/r/api", state: "pending", detail: "" }] });
    await page.click("Start");
    const says = within(sheet()!).getAllByRole("listitem").map((l) => l.textContent);
    expect(says[0]).toContain("#2 CodesLeaves its agent to work");
    expect(says[1]).toContain("#3 ScreenWatches it, and tells you when it's yours");
    expect(says[2]).toContain("#6 WordsLeaves it to you");
    expect(says[3]).toContain("#5 DocsStarts an agent after #2");
    expect(sheet()!.textContent).toContain("in api");
    await page.user.selectOptions(within(sheet()!).getByRole("combobox"), "codex");
    await page.user.click(within(sheet()!).getByRole("button", { name: "Start" }));
    await page.pass();
    expect(page.home.got("launch_item")).toMatchObject([{ id: 1, agent: "codex", worktree: true }]);
    expect(page.home.got("change_item")).toEqual([]);
    expect(sheet()).toBeNull();
  });

  it("sets whether its pull requests are reviewed first, and doesn't start without", async () => {
    await open({ keep: { "valk.backlog.agent": "pi" } });
    await page.click("Start");
    expect(within(sheet()!).getByRole<HTMLSelectElement>("combobox").value).toBe("pi");
    const review = screen.getByRole<HTMLInputElement>("checkbox", { name: /second agent review/ });
    expect(review.checked).toBe(true);
    await page.user.click(review);
    const start = () => page.user.click(within(sheet()!).getByRole("button", { name: "Start" })).then(() => page.pass());
    page.home.answers.change_item = new Error("not yours");
    await start();
    expect(page.toast()).toBe("not yours");
    expect(page.home.got("launch_item")).toEqual([]);
    page.home.answers.change_item = { t: "done" };
    page.home.answers.launch_item = new Error("no worktree");
    await start();
    expect(page.toast()).toBe("Couldn't start: no worktree");
    expect(sheet()).toBeTruthy();
    page.home.answers.launch_item = { t: "session", info: agent(30) };
    await start();
    expect(page.home.got("change_item").at(-1)).toMatchObject({ id: 1, change: { do: "reviews", on: false } });
    expect(sheet()).toBeNull();
  });

  it("is left by Keep driving or a tap beside it", async () => {
    await open();
    await page.click("Start");
    // The page's keys wait.
    await page.press("n");
    expect(page.hash()).toBe("");
    await page.click("Keep driving");
    expect(sheet()).toBeNull();
    await page.click("Start");
    await page.user.click(sheet()!.querySelector("h2")!);
    expect(sheet()).toBeTruthy();
    await page.user.click(sheet()!);
    expect(sheet()).toBeNull();
    expect(page.home.got("launch_item")).toEqual([]);
  });

  it("wants an accepted item with a repository", async () => {
    await open({ items: FEATURE.map((i) => ({ ...i, project: null })) });
    const start = screen.getByRole<HTMLButtonElement>("button", { name: "Start" });
    expect(start.disabled).toBe(true);
    expect(start.title).toContain("give it a repository");
    await page.press("j{Enter}");
    expect(sheet()).toBeNull();
    expect(page.hash()).toBe("#/backlog");
  });

  it("isn't offered while one drives it: that opens it", async () => {
    await open({ items: FEATURE.map((i) => (i.id === 1 ? { ...i, sessions: [6] } : i)), sessions: [...SESSIONS, agent(6, { name: "lead" })] });
    expect(screen.queryByRole("button", { name: "Start" })).toBeNull();
    await page.click(/Feature orchestrator/);
    expect(page.hash()).toBe("#/s/6");
    expect(branch("Screen").getAttribute("aria-label")).toContain("Waiting: ");
  });
});
