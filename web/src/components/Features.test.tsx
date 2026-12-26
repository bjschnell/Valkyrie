// @vitest-environment happy-dom
// Work's Features tab: every feature with how far it is, and the open one as a
// track of its items.
import { afterEach, describe, expect, it, vi } from "vitest";
import { agent, closePage, NOON, openPage, screen, within, type Page, type Size } from "../screen.testkit";
import { item } from "../store.testkit";

const it_ = (id: number, title: string, more: object = {}) => item(id, { title, kind: "feature", project: "/r/api", created: NOON / 1000 - id, updated: NOON / 1000 - 60, boot: 1, body: "", ...more });
/** A feature under way: #1's pieces, one shipped, one running, two waiting. */
const TREE = [
  it_(1, "Pairing"),
  it_(2, "Codes", { parent: 1, status: "shipped" }),
  it_(3, "Screen", { parent: 1, sessions: [7], pr: null, priority: "p1" }),
  it_(4, "Docs", { parent: 1, blocked_by: [3] }),
  it_(5, "Translate", { parent: 4, mine: true }),
];
const OTHER = [it_(11, "Search"), it_(12, "Index", { parent: 11 })];
const DONE = [it_(21, "Old thing", { status: "shipped" }), it_(22, "Its part", { parent: 21, status: "shipped" })];

let page: Page;
async function open({ items = [...TREE, ...OTHER, ...DONE], size = "wide", feature, queue = [], sessions = [agent(7, { name: "screen-work" })] }: { items?: object[]; size?: Size; feature?: number; queue?: object[]; sessions?: object[] } = {}) {
  page = await openPage({ size });
  page.home.answers.list = { t: "sessions", sessions };
  await page.pass(5_000);
  await page.push(page.home, { t: "items", items });
  if (queue.length) await page.push(page.home, { t: "queue", items: queue });
  page.store.useApp.setState({ boot: 1 });
  const { Work } = await import("./Work");
  await page.show(<Work tab="features" feature={feature} />);
}
const list = () => screen.getByRole("group", { name: /[Ff]eatures/ });
const entries = () => [...document.querySelectorAll(".feature-entry-title")].map((e) => e.textContent);
const shown = () => document.querySelector(".feature h2")?.textContent;
const track = () => [...document.querySelectorAll(".track-title")].map((e) => e.textContent);
const row = (title: string) => [...document.querySelectorAll<HTMLElement>(".track-row")].find((e) => e.textContent!.includes(title))!;
const picked = () => document.querySelector(".features .picked")?.textContent ?? null;

afterEach(closePage);

describe("the features", () => {
  it("are listed with how far each is, finished ones on asking", async () => {
    await open();
    expect(entries()).toEqual(["Pairing", "Search"]);
    const pairing = within(list()).getByRole("button", { name: /Pairing/ });
    expect(pairing.textContent).toContain("1/4");
    expect(pairing.textContent).toContain("1 running");
    expect(within(pairing).getByRole("img", { name: "1 of 4 done" })).toBeTruthy();
    expect(within(list()).getByRole("button", { name: /Search/ }).textContent).toContain("next #12");
    await page.click("Show 1 finished");
    expect(entries()).toEqual(["Pairing", "Search", "Old thing"]);
    await page.click("Hide finished");
    expect(entries()).toHaveLength(2);
  });

  it("open one at a time, and the address keeps which", async () => {
    await open();
    const kept = vi.spyOn(history, "replaceState");
    expect(shown()).toBe("Pairing");
    await page.user.click(within(list()).getByRole("button", { name: /Search/ }));
    await page.pass();
    expect(shown()).toBe("Search");
    expect(track()).toEqual(["Index"]);
    expect(String(kept.mock.calls.at(-1)![2])).toMatch(/11/);
    kept.mockRestore();
  });

  it("open on the one its address names, by any of its items, finished too", async () => {
    await open({ feature: 22 });
    expect(shown()).toBe("Old thing");
    expect(entries()).toContain("Old thing");
    // A finished one opens with its items shown.
    expect(track()).toEqual(["Its part"]);
    expect(document.querySelector(".feature")!.textContent).not.toContain("nothing ready");
  });

  it("say how to make one when there's none, or that all are finished", async () => {
    await open({ items: [it_(1, "Alone")] });
    expect(page.text()).toContain("No features yet");
    closePage();
    await open({ items: DONE });
    expect(page.text()).toContain("Every feature is finished");
    await page.click("Show 1 finished");
    expect(shown()).toBe("Old thing");
  });

  it("on a phone show the open one, then the others", async () => {
    await open({ size: "phone" });
    expect(shown()).toBe("Pairing");
    expect(entries()).toEqual(["Search"]);
    const top = vi.fn();
    vi.stubGlobal("scrollTo", top);
    await page.user.click(screen.getByRole("button", { name: /Search/ }));
    await page.pass();
    expect(shown()).toBe("Search");
    expect(entries()).toEqual(["Pairing"]);
    expect(top).toHaveBeenCalled();
  });
});

describe("the open one", () => {
  it("shows what's left, whose move each is, and folds what's finished", async () => {
    await open();
    expect(track()).toEqual(["Screen", "Docs", "Translate"]);
    expect(row("Screen").textContent).toContain("running");
    expect(row("Screen").textContent).toContain("screen-work · #3 · p1");
    expect(row("Docs").textContent).toContain("after #3");
    expect(row("Translate").textContent).toContain("yours");
    await page.click(/^1 finished/);
    expect(track()).toEqual(["Codes", "Screen", "Docs", "Translate"]);
    await page.click(/^1 finished/);
    expect(track()).toHaveLength(3);
  });

  it("says which session needs you, and what's stuck", async () => {
    await open({ sessions: [agent(7, { status: { state: "needs_input" } })] });
    expect(row("Screen").textContent).toContain("needs you");
    expect(document.querySelector(".feature-list")!.textContent).toContain("1 needs you");
    closePage();
    await open({ queue: [{ session: 7, name: "s7", status: agent(7).status, flag: { reason: "CI red on PR #41: lint" } }] });
    expect(row("Screen").textContent).toContain("CI red on PR #41");
  });

  it("says what should merge first", async () => {
    await open({ items: [it_(1, "Pairing"), it_(3, "Screen", { parent: 1, pr: "https://g/x/pull/8" }), it_(4, "Docs", { parent: 1, blocked_by: [3], pr: "https://g/x/pull/9" })] });
    expect(row("Docs").textContent).toContain("merge after #3");
  });

  it("opens an item's card under its row, one at a time", async () => {
    await open();
    await page.user.click(row("Docs"));
    await page.pass();
    expect(row("Docs").getAttribute("aria-expanded")).toBe("true");
    await page.user.click(row("Screen"));
    await page.pass();
    expect(row("Docs").getAttribute("aria-expanded")).toBe("false");
    await page.click("Pairing");
    expect(screen.getByRole("button", { name: "Pairing" }).getAttribute("aria-expanded")).toBe("true");
    await page.click("Pairing");
    expect(screen.getByRole("button", { name: "Pairing" }).getAttribute("aria-expanded")).toBe("false");
  });
});

describe("its keys", () => {
  it("step through the track, open and fold", async () => {
    await open();
    await page.press("j");
    expect(picked()).toContain("Pairing");
    await page.press("j");
    expect(picked()).toContain("1 finished");
    await page.press("{Enter}");
    expect(track()).toContain("Codes");
    await page.press("jj{Enter}");
    expect(picked()).toContain("Screen");
    expect(row("Screen").getAttribute("aria-expanded")).toBe("true");
    await page.press("{Escape}");
    expect(picked()).toBeNull();
    expect(row("Screen").getAttribute("aria-expanded")).toBe("false");
  });

  it("cross to the list and back, opening what they land on", async () => {
    await open();
    await page.press("h");
    expect(picked()).toContain("Pairing");
    await page.press("j");
    expect(shown()).toBe("Search");
    await page.press("{Enter}");
    expect(document.querySelector(".feature-head.picked")).toBeTruthy();
    await page.press("hkl");
    expect(shown()).toBe("Pairing");
    expect(document.querySelector(".feature-head.picked")).toBeTruthy();
  });

  it("write a new item, or go Home", async () => {
    await open();
    await page.press("n");
    expect(page.hash()).toBe("#/backlog/new");
    await page.press("q");
    expect(page.hash()).toBe("#/");
  });
});

describe("the repository shown", () => {
  it("cuts the features to its own, until an address names another's", async () => {
    await open({ items: [...TREE, it_(31, "Web thing", { project: "/r/web" }), it_(32, "Part", { project: "/r/web", parent: 31 })], sessions: [] });
    const { Work } = await import("./Work");
    await page.user.click(within(document.querySelector<HTMLElement>(".backlog-filter")!).getByText("web"));
    await page.pass();
    expect(entries()).toEqual(["Web thing"]);
    await page.turn(<Work tab="features" feature={4} />);
    expect(shown()).toBe("Pairing");
    expect(entries()).toHaveLength(2);
  });
});
