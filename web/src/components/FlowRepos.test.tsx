// @vitest-environment happy-dom
// Flow over several repositories (#754): numbers repeat across them, so an item is
// named with its repository, as the Backlog does.
import { afterEach, describe, expect, it } from "vitest";
import { agent, closePage, NOON, openPage, screen, type Page } from "../screen.testkit";
import { item } from "../store.testkit";

const at = (id: number, number: number, repo: string, title: string, more: object = {}) =>
  item(id, { number, title, kind: "feature", project: `/r/${repo}`, created: 1, updated: NOON / 1000 - 60, boot: 1, body: "", ...more });

let page: Page;
const show = async (items: object[], picked?: string) => {
  page = await openPage({ size: "wide" });
  if (picked) page.local.setItem("valk.backlog.repo", picked);
  page.home.answers.list = { t: "sessions", sessions: [agent(7), agent(8), agent(9, { status: { state: "needs_input", summary: "pnpm or npm?" } })] };
  await page.pass(5_000);
  await page.push(page.home, { t: "items", items });
  page.store.useApp.setState({ boot: 1 });
  const { Work } = await import("./Work");
  await page.show(<Work tab="flow" />);
};
const TWO = [
  at(1, 1, "shop", "Faster checkout", { sessions: [7] }),
  at(2, 1, "api", "Retry failed webhook sends", { sessions: [8] }),
  at(3, 2, "api", "Rate limits", { sessions: [9] }),
];
afterEach(closePage);

const texts = (sel: string) => [...document.querySelectorAll(sel)].map((e) => e.textContent).sort();
const labels = (sel: string) => [...document.querySelectorAll(sel)].map((e) => e.getAttribute("aria-label")!.split(" ")[0]).sort();

describe("Flow with every repository on screen", () => {
  it("names each row's repository", async () => {
    await show(TWO);
    expect(texts(".flow-branch .flow-num")).toEqual(["api#1", "api#2", "shop#1"]);
    expect(labels(".flow-branch")).toEqual(["api#1", "api#2", "shop#1"]);
  });

  it("names each tile's, the small ones too", async () => {
    await show(TWO);
    await page.click("Tiles", "radio");
    expect(texts(".flow-tile:not(.loud) .flow-tile-name")).toEqual(["#1", "#1"]);
    expect(texts(".flow-tile:not(.loud) .flow-tile-repo")).toEqual(["api", "shop"]);
    expect(texts(".flow-tile.loud strong")).toEqual(["api#2 Rate limits"]);
    expect(labels(".flow-tile")).toEqual(["api#1", "api#2", "shop#1"]);
  });

  it("names a feature, its pieces and what one waits on", async () => {
    await show([
      at(1, 1, "shop", "Checkout"),
      at(2, 2, "shop", "Pay button", { parent: 1, sessions: [7] }),
      at(3, 2, "api", "Pay endpoint", { parent: 1, sessions: [8] }),
      at(4, 3, "shop", "Receipts", { parent: 1, blocked_by: [3] }),
    ]);
    expect(texts(".flow-head .flow-num")).toEqual(["shop#1"]);
    expect(texts(".flow-branch .flow-num")).toEqual(["api#2", "shop#2"]);
    expect(texts(".flow-todo button")).toEqual(["After api#2shop#3Receipts"]);
    await page.click("Start");
    expect(screen.getByRole("heading", { name: "Start a feature orchestrator on shop#1" })).toBeTruthy();
    expect(texts(".flow-start-list .flow-num")).toEqual(["api#2", "shop#2", "shop#3"]);
    expect(texts(".flow-start-does")).toContain("Starts an agent after api#2");
  });
});

describe("Flow with one repository", () => {
  it("keeps the bare number, when it's the only one", async () => {
    await show(TWO.slice(1));
    expect(texts(".flow-branch .flow-num")).toEqual(["#1", "#2"]);
    await page.click("Tiles", "radio");
    expect(texts(".flow-tile-repo")).toEqual([]);
  });

  it("names only a piece from another, when it's the one picked", async () => {
    await show([
      at(1, 1, "shop", "Checkout"),
      at(2, 2, "shop", "Pay button", { parent: 1, sessions: [7] }),
      at(3, 2, "api", "Pay endpoint", { parent: 1, sessions: [8] }),
    ], "/r/shop");
    expect(texts(".flow-branch .flow-num")).toEqual(["#2", "api#2"]);
  });
});
