// @vitest-environment happy-dom
// Flow's tiles (#483): the switch from rows, which tiles are large, and the keys.
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { agent, closePage, NOON, openPage, screen, type Page } from "../screen.testkit";
import { item } from "../store.testkit";

const it_ = (id: number, title: string, more: object = {}) => item(id, { title, kind: "feature", project: "/r/api", created: 1, updated: NOON / 1000 - 60, boot: 1, body: "", ...more });

let page: Page;
beforeEach(async () => {
  page = await openPage({ size: "wide" });
  const sessions = [agent(7, { name: "codes" }), agent(8, { name: "screen", status: { state: "needs_input", summary: "pnpm or npm?" } }), agent(9, { name: "look-around" })];
  page.home.answers.list = { t: "sessions", sessions };
  await page.pass(5_000);
  await page.push(page.home, { t: "items", items: [it_(1, "Pairing"), it_(2, "Codes", { parent: 1, sessions: [7] }), it_(3, "Screen", { parent: 1, sessions: [8] })] });
  page.store.useApp.setState({ boot: 1 });
  const { Work } = await import("./Work");
  await page.show(<Work tab="flow" />);
});
afterEach(closePage);

const tiles = () => [...document.querySelectorAll<HTMLElement>(".flow-tile")];

describe("Flow's tiles", () => {
  it("open from the switch, with what needs you large and first", async () => {
    expect(tiles()).toEqual([]);
    expect(screen.getByRole("radio", { name: "Rows" }).getAttribute("aria-checked")).toBe("true");
    await page.click("Tiles", "radio");
    expect(tiles().map((t) => [t.classList.contains("loud"), t.textContent])).toEqual([
      [true, "#3 ScreenYou: pnpm or npm?"],
      [false, "#2"],
      [false, "look-around"],
    ]);
    // A small one says the rest to a screen reader, and one on no item has no stage.
    expect(tiles()[1].getAttribute("aria-label")).toMatch(/^#2 Codes\. In progress\. Running/);
    expect(tiles()[2].getAttribute("aria-label")).toMatch(/^look-around\. Running/);
    expect(tiles()[2].querySelector(".flow-tile-bar")).toBeNull();
    await page.click("Rows", "radio");
    expect(tiles()).toEqual([]);
  });

  it("switch with t, and j and Enter open one", async () => {
    await page.press("t");
    await page.press("j");
    await page.press("j");
    expect(document.querySelector(".flow-tile.picked")?.textContent).toBe("#2");
    await page.press("{Enter}");
    expect(location.hash).toBe("#/s/7");
  });
});
