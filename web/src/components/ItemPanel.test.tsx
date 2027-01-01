// @vitest-environment happy-dom
// A backlog item open in the panel beside the board (#723), in the whole app: where
// it opens is the address's.
import { act } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { agent, closePage, NOON, openPage, pickWord, screen, within, type Page } from "../screen.testkit";
import { item } from "../store.testkit";

const S = NOON / 1000;
const it_ = (id: number, title: string, more: object = {}) =>
  item(id, { title, kind: "bug", project: "/r/api", created: S - id, updated: S - 60 * id, boot: 1, body: "", ...more });
const BOARD = [it_(1, "Login loops", { priority: "p1" }), it_(2, "Search is slow", { kind: "feature" }), it_(5, "Asks", { sessions: [8] }), it_(10, "On the web", { project: "/r/web", kind: "chore" })];

let page: Page;
// The DOM tells of a new address on a clock of its own, which the tests' doesn't move.
const realTimeout = globalThis.setTimeout;
const settle = async () => {
  for (let i = 0; i < 2; i++) {
    await act(() => new Promise<void>((done) => void realTimeout(done, 8)));
    await page.pass(20);
  }
};
/** The whole app, in a window with room for the panel. */
const openApp = async (at = "#/backlog", { items = BOARD, box = false }: { items?: object[]; box?: boolean } = {}) => {
  page = await openPage({ size: "wide", box });
  page.home.answers.list = { t: "sessions", sessions: [agent(8, { name: "asker", status: { state: "needs_input" } })] };
  page.home.answers.dump = { t: "text", text: "" };
  page.http["/api/themes"] = { body: [] };
  await page.pass(5_000);
  await page.push(page.home, { t: "items", items });
  page.store.useApp.setState({ boot: 1 });
  location.hash = at;
  const { App } = await import("../App");
  await page.show(<App />);
  await settle();
};
const pane = () => document.querySelector<HTMLElement>(".split-pane");
const reads = () => pane()?.querySelector(".item-read-title")?.textContent ?? null;
const press = async (keys: string) => (await page.press(keys), await settle());
const click = async (name: string) => (await page.click(name), await settle());
const row = (title: string) => [...document.querySelectorAll<HTMLElement>(".item-row")].find((e) => e.querySelector(".row-name")!.textContent === title)!;
const tap = async (title: string) => (await page.user.click(row(title)), await settle());
const card = () => document.querySelector<HTMLElement>(".item-card");
const cursor = () => document.querySelector(".item-row.picked .row-name")?.textContent ?? null;

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  vi.spyOn(Element.prototype, "scrollIntoView").mockImplementation(() => {});
});
afterEach(() => {
  closePage();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("an item beside the board", () => {
  it("opens to read by a click or Enter, with one filled button, and closes again", async () => {
    await openApp("#/backlog", { items: [it_(1, "Login loops", { body: "Do **this**:\n\n- one", notes: [{ by: "human", at: S, text: "Try it" }] }), ...BOARD.slice(1)] });
    expect(pane()).toBeNull();
    await tap("Login loops");
    expect([reads(), page.hash()]).toEqual(["Login loops", "#/backlog/api/1"]);
    expect(row("Login loops").getAttribute("aria-current")).toBe("true");
    expect(card()).toBeNull();
    expect(pane()!.querySelector("strong")!.textContent).toBe("this");
    expect(pane()!.textContent).toContain("Try it");
    expect([...document.querySelectorAll("button.primary")].map((b) => b.textContent)).toEqual(["Launch"]);
    for (const name of ["Move down", "Delete", "Drop", "Edit", "Note"]) expect(within(pane()!).getByRole("button", { name })).toBeTruthy();
    expect(within(pane()!).getByRole("combobox", { name: "Model" })).toBeTruthy();
    await tap("Login loops");
    expect([pane(), page.hash()]).toEqual([null, "#/backlog"]);
    await press("{Enter}");
    expect(reads()).toBe("Login loops");
    await press("{Escape}");
    expect([pane(), cursor()]).toEqual([null, "Login loops"]);
  });

  it("follows j and k, from the one an address opened", async () => {
    await openApp("#/backlog/2");
    expect([reads(), cursor()]).toEqual(["Search is slow", "Search is slow"]);
    await press("j");
    expect([reads(), cursor(), page.hash()]).toEqual(["On the web", "On the web", "#/backlog/web/10"]);
    await press("k");
    await press("k");
    expect([reads(), cursor()]).toEqual(["Login loops", "Login loops"]);
    await press("l");
    expect(reads()).toBe("Asks");
  });

  it("keeps a note begun while stepping past", async () => {
    await openApp("#/backlog/1");
    const note = () => screen.getByRole<HTMLInputElement>("textbox", { name: "Add a note" });
    await page.fill(note(), "Half a th");
    await press("{Escape}");
    await press("j");
    expect([reads(), note().value]).toEqual(["Search is slow", ""]);
    await press("k");
    expect(note().value).toBe("Half a th");
  });

  it("turns into its form with Edit, and back with Esc, asking before it drops changes", async () => {
    await openApp("#/backlog/1");
    const title = () => screen.queryByRole<HTMLInputElement>("textbox", { name: "Title" });
    await click("Edit");
    expect([title()!.value, page.hash()]).toEqual(["Login loops", "#/backlog/api/1/edit"]);
    await press("j");
    expect(title()).toBeTruthy();
    await press("{Escape}");
    expect(reads()).toBe("Login loops");
    await click("Edit");
    await page.fill(title()!, "Mine");
    await press("{Escape}");
    expect(title()!.value).toBe("Mine");
    expect(page.toast()).toContain("Not saved yet");
    await page.pass(5_100);
    await tap("Search is slow");
    expect(title()!.value).toBe("Mine");
    await click("Save");
    expect([reads(), page.hash()]).toEqual(["Mine", "#/backlog/api/1"]);
  });

  it("keeps its form on the Escape that drops an input method's word (#793)", async () => {
    await openApp("#/backlog/1/edit");
    const title = screen.getByRole("textbox", { name: "Title" });
    title.focus();
    pickWord(title, "Escape");
    await settle();
    expect([reads(), page.hash()]).toEqual([null, "#/backlog/api/1/edit"]);
    await press("{Escape}");
    expect(reads()).toBe("Login loops");
  });

  it("closes when it's deleted, and says when there's none", async () => {
    await openApp("#/backlog/2");
    await click("Delete");
    expect([pane(), page.hash()]).toEqual([null, "#/backlog"]);
    location.hash = "#/backlog/99";
    await settle();
    expect(pane()!.textContent).toContain("No such item");
  });

  it("closes when another machine is picked", async () => {
    await openApp("#/backlog/1", { box: true });
    page.store.pickHost("box");
    await settle();
    expect([pane(), page.hash()]).toEqual([null, "#/backlog"]);
  });

  it("stays under its row, or its form, without the room", async () => {
    await openApp();
    await page.resize("desktop");
    await tap("Login loops");
    expect(card()).toBeTruthy();
    expect(pane()).toBeNull();
    await click("Edit");
    expect(screen.getByRole("textbox", { name: "Title" })).toBeTruthy();
  });
});
