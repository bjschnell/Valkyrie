// @vitest-environment happy-dom
// The backlog's board: what's in which lane, finding, moving and answering cards.
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { agent, closePage, fireEvent, NOON, openPage, pickWord, screen, within, type Page, type Size } from "../screen.testkit";
import { item } from "../store.testkit";

const S = NOON / 1000;
const it_ = (id: number, title: string, more: object = {}) =>
  item(id, { title, kind: "bug", project: "/r/api", created: S - id, updated: S - 60 * id, boot: 1, body: "", ...more });
/** One of each: ready, waiting, running, asking, in review, done, and to accept. */
const BOARD = [
  it_(1, "Login loops", { priority: "p1" }),
  it_(2, "Search is slow", { kind: "feature" }),
  it_(3, "After login", { blocked_by: [1] }),
  it_(4, "Being built", { sessions: [7] }),
  it_(5, "Asks", { sessions: [8] }),
  it_(6, "To look at", { pr: "https://github.com/u/api/pull/9", branch: "fix-six", sessions: [9] }),
  it_(7, "Was done", { status: "shipped" }),
  it_(8, "Filed one", { status: "proposed", by: "claude" }),
  it_(9, "Filed two", { status: "proposed", by: "claude" }),
  it_(10, "On the web", { project: "/r/web", kind: "chore" }),
];
const SESSIONS = [agent(7, { name: "builder" }), agent(8, { name: "asker", status: { state: "needs_input" } })];

let page: Page;
interface Setup { items?: object[]; sessions?: object[]; size?: Size; box?: boolean; keep?: Record<string, string> }
async function open({ items = BOARD, sessions = SESSIONS, size = "wide", box, keep = {} }: Setup = {}) {
  page = await openPage({ size, box, ready: (p: Page) => void (p.home.answers.list = { t: "sessions", sessions }) } as never);
  page.home.answers.list = { t: "sessions", sessions };
  await page.pass(5_000);
  await page.push(page.home, { t: "items", items });
  page.store.useApp.setState({ boot: 1 });
  for (const [k, v] of Object.entries(keep)) page.local.setItem(k, v);
  const { Backlog } = await import("./Backlog");
  await page.show(<Backlog />);
}
const lane = (name: string) => screen.getByRole("region", { name });
const titles = (of: Element = document.body) => [...of.querySelectorAll(".row-name")].map((e) => e.textContent);
const row = (title: string) => [...document.querySelectorAll<HTMLElement>(".item-row")].find((e) => e.querySelector(".row-name")!.textContent === title)!;
const tap = async (title: string) => (await page.user.click(row(title)), await page.pass());
const card = () => document.querySelector<HTMLElement>(".item-card");
const button = (name: string | RegExp) => screen.queryByRole<HTMLButtonElement>("button", { name });
const cursor = () => document.querySelector(".item-row.picked .row-name")?.textContent ?? null;
const tray = () => screen.queryByRole("region", { name: "To accept" });
const box = () => screen.getByRole<HTMLInputElement>("searchbox");
const changes = () => page.home.got("change_item").map(({ id, change }) => [id, change]);
/** Past the time a change waits for Undo. */
const settle = () => page.pass(12_000);

beforeEach(() => void vi.spyOn(Element.prototype, "scrollIntoView").mockImplementation(() => {}));
afterEach(() => {
  closePage();
  vi.restoreAllMocks();
});

describe("the lanes", () => {
  it("indent a piece only while it's under its parent (#781)", async () => {
    // The stylesheet's own selector: a row that stops being nested keeps an empty
    // `style`, which `[style]` still matched, and its padding was gone.
    const indents = /^(\.item-slot\[.+\]) > \.item-row \{\n  padding-left/m.exec(readFileSync("src/styles.css", "utf8"))![1];
    const slot = () => row("Its piece").closest(".item-slot")!;
    const piece = it_(21, "Its piece", { parent: 20 });
    await open({ items: [it_(20, "A feature"), piece] });
    expect(slot().matches(indents)).toBe(true);
    const was = slot();
    await page.push(page.home, { t: "items", items: [it_(20, "A feature", { status: "shipped" }), piece] });
    expect(slot()).toBe(was);
    // A browser keeps the attribute, empty; happy-dom drops it.
    expect(slot().getAttribute("style") ?? "").toBe("");
    slot().setAttribute("style", "");
    expect(slot().matches(indents)).toBe(false);
  });

  it("hold each item by where its work stands", async () => {
    await open();
    expect(titles(lane("Up next"))).toEqual(["Login loops", "Search is slow", "On the web", "After login"]);
    expect(lane("Up next").textContent).toContain("Ready, 3");
    expect(lane("Up next").textContent).toContain("Waiting on another, 1");
    expect(row("After login").textContent).toContain("Start #1 first: Login loops");
    expect(titles(lane("In progress"))).toEqual(["Asks", "Being built"]);
    expect(titles(lane("In review"))).toEqual(["To look at"]);
    expect(titles(lane("Done"))).toEqual(["Was done"]);
    expect(row("Login loops").querySelector(".item-p1")!.textContent).toBe("p1");
    expect(row("Was done").textContent).not.toContain("p2");
  });

  it("say so when nothing's in them, or in the backlog", async () => {
    await open({ items: [it_(1, "Only")] });
    expect(lane("Done").textContent).toContain("Nothing here");
    await page.push(page.home, { t: "items", items: [] });
    expect(page.text()).toContain("Nothing written down");
    expect(screen.queryByRole("searchbox")).toBeNull();
  });

  it("show a few of what's done until asked", async () => {
    await open({ items: Array.from({ length: 8 }, (_, i) => it_(i + 1, `done ${i + 1}`, { status: "shipped" })) });
    expect(titles()).toHaveLength(5);
    await page.click("Show 3 more");
    expect(titles()).toHaveLength(8);
    await page.click("Show fewer");
    expect(titles()).toHaveLength(5);
  });

  it("are one at a time on a phone, by tab or swipe", async () => {
    await open({ size: "phone" });
    const tab = () => screen.getByRole("tab", { selected: true }).textContent;
    // Something's under way: that lane first.
    expect(tab()).toBe("Doing2");
    expect(titles()).toEqual(["Asks", "Being built"]);
    await page.click(/^Next/, "tab");
    expect(titles()).toContain("Login loops");
    const swipe = async (dx: number, dy = 0, on: Element = document.querySelector(".lanes")!) => {
      fireEvent.touchStart(on, { touches: [{ clientX: 200, clientY: 100 }] });
      fireEvent.touchEnd(on, { changedTouches: [{ clientX: 200 + dx, clientY: 100 + dy }] });
      await page.pass();
    };
    await swipe(-100);
    expect(tab()).toBe("Doing2");
    await swipe(-50);
    await swipe(-100, 80);
    expect(tab()).toBe("Doing2");
    await swipe(100);
    await swipe(100);
    expect(tab()).toBe("Next4");
    // A grip drags its row, not the lane.
    await swipe(-100, 0, document.querySelector(".item-grip")!);
    expect(tab()).toBe("Next4");
    await page.click("Done", "tab");
    expect(titles()).toEqual(["Was done"]);
  });

  it("wait for the machine they're of, and show it", async () => {
    await open({ box: true });
    await page.push(page.box, { t: "items", items: [it_(1, "Theirs", { boot: 0 })] });
    page.store.pickHost("box");
    await page.pass();
    expect(titles()).toEqual(["Theirs"]);
    await tap("Theirs");
    await page.click("Drop");
    await settle();
    expect(page.box.got("change_item")).toMatchObject([{ id: 1, change: { do: "status", status: "dropped" } }]);
    expect(changes()).toEqual([]);
    await page.drop(page.box);
    await page.pass(20_000);
    expect(page.text()).toMatch(/box/);
  });
});

describe("narrowing it", () => {
  it("by repository and kind, kept for next time", async () => {
    await open();
    await page.click("web", "radio");
    expect(titles()).toEqual(["On the web"]);
    expect(page.local.getItem("valk.backlog.repo")).toBe("/r/web");
    await page.user.selectOptions(screen.getByRole("combobox", { name: "Kind" }), "bug");
    expect(page.text()).toContain("No open bug items here");
    await page.click("Show every kind");
    expect(titles()).toEqual(["On the web"]);
    expect(page.local.getItem("valk.backlog.kind")).toBeNull();
    await page.click("All", "radio");
    expect(titles().length).toBeGreaterThan(5);
    expect(page.local.getItem("valk.backlog.repo")).toBeNull();
  });

  it("picks the repository from a menu with more than four, as chips can't fit", async () => {
    const at = (n: number) => it_(20 + n, `In r${n}`, { project: `/r/r${n}` });
    const chips = () => screen.queryByRole("radiogroup", { name: "Repository" });
    const menu = () => screen.queryByRole<HTMLSelectElement>("combobox", { name: "Repository" });
    // Four and "No folder" are still chips.
    await open({ items: [at(1), at(2), at(3), at(4), it_(30, "Nowhere", { project: null })] });
    expect([!!chips(), !!menu()]).toEqual([true, false]);
    await page.push(page.home, { t: "items", items: [at(1), at(2), at(3), at(4), at(5)] });
    expect([!!chips(), !!menu()]).toEqual([false, true]);
    expect([...menu()!.options].map((o) => o.textContent)).toEqual(["All repos", "r1", "r2", "r3", "r4", "r5"]);
    await page.user.selectOptions(menu()!, "r5");
    expect(titles()).toEqual(["In r5"]);
    expect(page.local.getItem("valk.backlog.repo")).toBe("/r/r5");
    await page.user.selectOptions(menu()!, "All repos");
    expect(titles().length).toBe(5);
    expect(page.local.getItem("valk.backlog.repo")).toBeNull();
  });

  it("keeps the kind, and has no repository to pick with only one", async () => {
    await open({ items: BOARD.slice(0, 7) });
    expect(screen.queryByRole("radiogroup", { name: "Repository" })).toBeNull();
    await page.user.selectOptions(screen.getByRole("combobox", { name: "Kind" }), "feature");
    expect(titles()).toEqual(["Search is slow"]);
    expect(page.local.getItem("valk.backlog.kind")).toBe("feature");
  });

  it("opens as it was left, unless that repository's gone", async () => {
    await open({ keep: { "valk.backlog.repo": "/r/web", "valk.backlog.kind": "chore" } });
    expect(titles()).toEqual(["On the web"]);
    closePage();
    await open({ keep: { "valk.backlog.repo": "/r/old" } });
    expect(titles().length).toBeGreaterThan(5);
  });

  it("offers every repository when nothing's open in this one", async () => {
    await open({ items: [it_(1, "Open"), it_(2, "Shut", { project: "/r/web", status: "shipped" })], keep: { "valk.backlog.repo": "/r/web" } });
    expect(page.text()).toContain("Nothing open here");
    await page.click("Show every repository");
    expect(titles()).toContain("Open");
  });

  it("leaves the Enter that picks an input method's word to the keyboard (#680)", async () => {
    await open();
    await page.press("/");
    await page.fill(box(), "login");
    pickWord(box());
    await page.pass();
    expect(document.activeElement).toBe(box());
    expect(cursor()).toBeNull();
  });

  it("finds by words or number, the one named first", async () => {
    await open();
    await page.press("/");
    expect(document.activeElement).toBe(box());
    await page.press("login");
    expect(titles()).toEqual(["Login loops", "After login"]);
    await page.fill(box(), "#3");
    expect(titles()).toEqual(["After login"]);
    await page.press("{Enter}");
    expect(document.activeElement).not.toBe(box());
    expect(cursor()).toBe("After login");
    // Escape on the board clears it too.
    await page.press("{Escape}");
    expect(box().value).toBe("");
    await page.fill(box(), "login");
    await page.press("{Escape}");
    expect(box().value).toBe("");
    expect(document.activeElement).not.toBe(box());
  });

  it("says when nothing matches, or only elsewhere", async () => {
    await open();
    await page.fill(box(), "zebra");
    expect(page.text()).toContain("Nothing matches “zebra”");
    await page.click("Clear the search");
    await page.click("web", "radio");
    await page.user.selectOptions(screen.getByRole("combobox", { name: "Kind" }), "chore");
    await page.fill(box(), "login");
    expect(page.text()).toContain("Nothing matches “login” here");
    await page.click("Show 2 in every repository and kind");
    expect(titles()).toEqual(["Login loops", "After login"]);
    // For now only: what you chose is kept.
    expect(page.local.getItem("valk.backlog.repo")).toBe("/r/web");
  });

  it("on a phone shows the lane with the one it names", async () => {
    await open({ size: "phone" });
    await page.fill(box(), "#7");
    expect(titles()).toEqual(["Was done"]);
    expect(screen.getByRole("tab", { selected: true }).textContent).toBe("Done1");
    // Also with another that only mentions it, in the lane it would open on.
    closePage();
    await open({ size: "phone", items: [it_(4, "Fix 7 tabs", { sessions: [7] }), it_(7, "Was done", { status: "shipped" })] });
    await page.fill(box(), "7");
    expect(titles()).toEqual(["Was done"]);
  });
});

describe("the keys", () => {
  it("move in a lane and between lanes, and open and close a card", async () => {
    await open();
    await page.press("j");
    expect(cursor()).toBe("Login loops");
    await page.press("j");
    expect(cursor()).toBe("Search is slow");
    await page.press("k");
    expect(cursor()).toBe("Login loops");
    await page.press("l");
    expect(cursor()).toBe("Asks");
    await page.press("h");
    expect(cursor()).toBe("Login loops");
    await page.press("{Enter}");
    expect(row("Login loops").getAttribute("aria-expanded")).toBe("true");
    await page.press("{Enter}");
    expect(card()).toBeNull();
    await page.press("{Enter}{Escape}");
    expect([card(), cursor()]).toEqual([null, null]);
  });

  it("stay in the lane on show when there's one", async () => {
    await open({ size: "phone" });
    await page.press("jjjj");
    expect([null, "Being built"]).toContain(cursor());
    expect(titles()).toEqual(["Asks", "Being built"]);
  });

  it("go to a new item, and home", async () => {
    await open();
    await page.press("n");
    expect(page.hash()).toBe("#/backlog/new");
    await page.press("q");
    expect(page.hash()).toBe("#/");
    await page.press("a");
    expect(page.hash()).toBe("#/backlog/new");
    await page.click("Back");
    expect(page.hash()).toBe("#/");
    await page.click("New item");
    expect(page.hash()).toBe("#/backlog/new");
  });
});

describe("its order", () => {
  it("< and > move the card within its lane, the cursor with it, and Undo puts it back", async () => {
    await open();
    await page.press("jj>");
    expect(titles(lane("Up next"))).toEqual(["Login loops", "On the web", "Search is slow", "After login"]);
    expect(cursor()).toBe("Search is slow");
    expect(page.toast()).toBe("Moved #2");
    page.state().toast!.action!.run();
    await page.pass();
    expect(titles(lane("Up next"))[1]).toBe("Search is slow");
    // The cursor stayed where the card was.
    await page.press("k<");
    expect(titles(lane("Up next"))[0]).toBe("Search is slow");
    await settle();
    expect(changes()).toEqual([[2, { do: "place", to: { at: "top" } }]]);
    // At the top there's nowhere further.
    await page.press("<");
    await settle();
    expect(changes()).toHaveLength(1);
  });

  it("isn't changed under a search", async () => {
    await open();
    await page.fill(box(), "api");
    expect(titles(lane("Up next"))).toHaveLength(3);
    await page.press("{Enter}>");
    expect(page.toast()).toBe("Clear the search to reorder");
    expect(document.querySelector(".item-grip")).toBeNull();
  });

  it("moves the open card when there's no cursor", async () => {
    await open();
    await tap("Search is slow");
    await page.press("<");
    expect(titles(lane("Up next"))[0]).toBe("Search is slow");
  });

  it("is moved from the card too, and put back by priority", async () => {
    await open({ items: [it_(1, "One", { place: { band: 0, at: 5 } }), it_(2, "Two"), it_(3, "Three")] });
    await tap("One");
    expect(card()!.textContent).toContain("Placed by you");
    expect(button("Move up")!.disabled).toBe(true);
    await page.click("Move down");
    expect(titles()).toEqual(["Two", "One", "Three"]);
    await page.click("Move up");
    expect(titles()).toEqual(["One", "Two", "Three"]);
    await page.click("Back to priority order");
    expect(page.toast()).toBe("#1 back in priority order");
    await settle();
    expect(changes().at(-1)).toEqual([1, { do: "place", to: { at: "priority" } }]);
  });
});

describe("dragging a card by its grip", () => {
  /** Each row 50 px high, in the order drawn. */
  const layOut = () => {
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      const i = [...document.querySelectorAll(".lane-next .item-slot")].indexOf(this);
      return { top: 200 + i * 50, bottom: 250 + i * 50, left: 0, right: 0, width: 0, height: 50 } as DOMRect;
    });
    Element.prototype.setPointerCapture = () => {};
  };
  const grip = (title: string) => row(title).closest(".item-slot")!.querySelector(".item-grip")!;
  const at = (clientY: number, more: object = {}) => ({ pointerId: 1, isPrimary: true, button: 0, clientY, ...more });
  const mark = (title: string) => row(title).closest(".item-slot")!.className;
  const three = [it_(1, "One"), it_(2, "Two"), it_(3, "Three")];

  it("shows where it goes, and puts it there", async () => {
    await open({ items: three });
    layOut();
    const g = grip("One");
    fireEvent.pointerDown(g, at(225));
    expect(mark("One")).toContain("lifted");
    expect(mark("Two")).not.toContain("drop");
    fireEvent.pointerMove(g, at(290));
    expect(mark("Three")).toContain("drop-over");
    fireEvent.pointerMove(g, at(340));
    expect(mark("Three")).toContain("drop-under");
    fireEvent.pointerUp(g, at(340));
    await page.pass();
    expect(titles()).toEqual(["Two", "Three", "One"]);
    expect(mark("One")).not.toContain("lifted");
    await settle();
    expect(changes()).toEqual([[1, { do: "place", to: { at: "after", id: 3 } }]]);
  });

  it("goes past an item with all its pieces", async () => {
    await open({ items: [it_(1, "One"), it_(2, "Two"), it_(3, "Piece", { parent: 2 }), it_(4, "Four")] });
    expect(titles()).toEqual(["One", "Two", "Piece", "Four"]);
    layOut();
    const g = grip("One");
    fireEvent.pointerDown(g, at(225));
    fireEvent.pointerMove(g, at(290));
    expect(mark("Four")).not.toContain("drop");
    // Other keys leave the drag be.
    await page.press("x");
    fireEvent.pointerMove(g, at(310));
    expect(mark("Four")).toContain("drop-over");
    fireEvent.pointerUp(g, at(310));
    await page.pass();
    expect(titles()).toEqual(["Two", "Piece", "One", "Four"]);
  });

  it("does nothing when let go where it was, cancelled, or with another button", async () => {
    await open({ items: three });
    layOut();
    const g = grip("One");
    fireEvent.pointerDown(g, at(225, { button: 2 }));
    expect(mark("One")).not.toContain("lifted");
    fireEvent.pointerMove(g, at(340));
    fireEvent.pointerUp(g, at(340));
    fireEvent.pointerDown(g, at(225));
    fireEvent.pointerUp(g, at(225));
    fireEvent.pointerDown(g, at(225));
    fireEvent.pointerMove(g, at(340));
    fireEvent.pointerCancel(g, at(340));
    fireEvent.pointerUp(g, at(340));
    fireEvent.pointerDown(g, at(225));
    fireEvent.pointerMove(g, at(340));
    fireEvent.lostPointerCapture(g, at(340));
    fireEvent.pointerUp(g, at(340));
    // Escape drops it, and leaves the board as it was.
    await tap("Two");
    fireEvent.pointerDown(g, at(225));
    fireEvent.pointerMove(g, at(340));
    await page.press("{Escape}");
    expect(card()).toBeTruthy();
    fireEvent.pointerUp(g, at(340));
    await settle();
    expect(titles()).toEqual(["One", "Two", "Three"]);
    expect(changes()).toEqual([]);
  });

  it("scrolls the page near an edge", async () => {
    await open({ items: three });
    layOut();
    const g = grip("One");
    const view = document.scrollingElement!;
    view.scrollTop = 0;
    fireEvent.pointerDown(g, at(300));
    await page.pass(100);
    expect(view.scrollTop).toBe(0);
    fireEvent.pointerMove(g, at(window.innerHeight - 5));
    await page.pass(100);
    const down = view.scrollTop;
    expect(down).toBeGreaterThan(0);
    fireEvent.pointerMove(g, at(5));
    await page.pass(50);
    expect(view.scrollTop).toBeLessThan(down);
    fireEvent.pointerUp(g, at(5));
    const still = view.scrollTop;
    await page.pass(100);
    expect(view.scrollTop).toBe(still);
  });
});

describe("what agents filed", () => {
  it("is accepted or dropped together, the unticked left", async () => {
    await open();
    expect(tray()!.textContent).toContain("2 to accept");
    await page.click(/Filed two/, "checkbox");
    await page.click("Accept 1");
    expect(page.toast()).toBeTruthy();
    expect(within(tray()!).getAllByRole("checkbox")).toHaveLength(1);
    await page.click(/Filed two/, "checkbox");
    expect(button("Drop 0")!.disabled).toBe(true);
    await page.click(/Filed two/, "checkbox");
    await page.click("Drop 1");
    expect(tray()).toBeNull();
    await settle();
    expect(changes()).toEqual([[8, { do: "status", status: "open" }], [9, { do: "status", status: "dropped" }]]);
  });

  it("is a line until opened on a phone, and each can be read", async () => {
    await open({ size: "phone" });
    expect(within(tray()!).queryByRole("checkbox")).toBeNull();
    await page.click(/to accept/);
    expect(within(tray()!).getAllByRole("checkbox")).toHaveLength(2);
    await page.click("Read or edit api#8");
    expect(page.hash()).toBe("#/backlog/8/edit");
    await page.click(/to accept/);
    expect(within(tray()!).queryByRole("checkbox")).toBeNull();
  });

  it("opens from its toast", async () => {
    await open({ size: "phone" });
    page.store.useApp.setState({ focusItem: 8 });
    await page.pass();
    expect(within(tray()!).getAllByRole("checkbox")).toHaveLength(2);
    expect(page.state().focusItem).toBeNull();
  });
});

describe("a card asked for from elsewhere", () => {
  it("is shown whatever hid it", async () => {
    await open({ keep: { "valk.backlog.repo": "/r/web", "valk.backlog.kind": "chore" } });
    await page.fill(box(), "web");
    page.store.useApp.setState({ focusItem: 1 });
    await page.pass();
    await page.pass();
    expect(box().value).toBe("");
    expect(row("Login loops").getAttribute("aria-expanded")).toBe("true");
    expect(page.state().focusItem).toBeNull();
    page.store.useApp.setState({ focusItem: 99 });
    await page.pass();
    expect(page.state().focusItem).toBeNull();
  });
});

describe("shipping what's merged", () => {
  it("is by the filters on a phone, whose title bar has no room for it (#728)", async () => {
    await open({ size: "phone" });
    expect(button("Ship merged")!.closest(".topbar")).toBeNull();
    expect(button("New item")!.closest(".topbar")).toBeTruthy();
    await page.resize("wide");
    expect(button("Ship merged")!.closest(".topbar")).toBeTruthy();
  });

  it("lists it first, then ships exactly that", async () => {
    await open();
    page.home.answers.ship_merged = { t: "shipped", shipped: [], kept: [] };
    await page.click("Ship merged");
    expect(button("Ship merged")).toBeTruthy();
    page.home.answers.ship_merged = { t: "shipped", shipped: [{ id: 6, number: 6, title: "To look at" }], kept: [] };
    await page.click("Ship merged");
    page.home.holding = true;
    await page.click("Ship #6");
    expect(button("Shipping…")!.disabled).toBe(true);
    page.home.release();
    await page.pass();
    expect(page.home.got("ship_merged").at(-1)).toMatchObject({ dry_run: false, only: [6] });
    expect(page.toast()).toBe("Shipped #6 (as of the last fetch)");
    // Asked once more only for a while.
    await page.click("Ship merged");
    expect(button("Ship #6")).toBeTruthy();
    await page.pass(8_100);
    expect(button("Ship merged")).toBeTruthy();
  });

  it("leaves out what the board isn't showing", async () => {
    await open({ keep: { "valk.backlog.repo": "/r/api" } });
    page.home.answers.ship_merged = { t: "shipped", shipped: [{ id: 10, number: 10, title: "On the web" }], kept: [] };
    await page.click("Ship merged");
    expect(button("Ship merged")).toBeTruthy();
  });

  it("isn't offered with no branch to look for", async () => {
    await open({ items: [it_(1, "One")] });
    expect(button("Ship merged")).toBeNull();
  });
});

describe("an open card", () => {
  it("says what the item is, who wrote it and what it holds", async () => {
    const it6 = { ...BOARD[5], body: "It blinks.", attachments: ["/up/shot.png"], checkout: "/r/api-6", via_plan: 4, notes: [{ by: "human", at: S - 120, text: "Try dark mode" }, { by: "claude", at: S - 60, text: "Did", taken: true }] };
    await open({ items: [it6] });
    page.home.answers.item_facts = { t: "item_facts", facts: { ahead: 2, diff: "3 files changed", dirty: 1, commits: ["abc Fix blink"] } };
    await tap("To look at");
    const text = card()!.textContent!;
    for (const said of ["It blinks.", "shot.png", "written by you", "fix-six", "PR open", "2 commits · 3 files changed · 1 not committed", "abc Fix blink", "Try dark mode", "claude · 1m · from a take", "Accepted via plan"]) expect(text).toContain(said);
    expect(screen.getByRole("link", { name: "pull request" }).getAttribute("href")).toBe("https://github.com/u/api/pull/9");
    page.home.answers.item_facts = new Error("gone");
    await page.push(page.home, { t: "items", items: [{ ...it6, updated: S, pr_closed: true }] });
    expect(card()!.textContent).toContain("PR closed without merging");
    expect(document.querySelector(".item-facts")).toBeNull();
  });

  it("shows its feature, and says who does it", async () => {
    await open({ items: [it_(1, "Pairing"), it_(2, "Codes", { parent: 1, status: "shipped" }), it_(3, "Screen", { parent: 1 })] });
    expect(row("Pairing").textContent).toContain("1/2 pieces done");
    await tap("Screen");
    expect(card()!.textContent).toContain("Feature 1/2 done");
    expect(card()!.textContent).toContain("#3 Screen this one");
    expect(card()!.textContent).toContain("agents leave it to you");
    expect(document.querySelector<HTMLElement>("[data-item='3']")!.style.getPropertyValue("--depth")).toBe("1");
  });

  it("takes a note", async () => {
    await open();
    await tap("Login loops");
    const field = screen.getByRole<HTMLInputElement>("textbox", { name: "Add a note" });
    await page.fill(field, "  ");
    expect(button("Note")!.disabled).toBe(true);
    page.home.answers.note_item = new Error("too long");
    await page.fill(field, "See the log");
    await page.click("Note");
    expect(page.toast()).toBe("too long");
    expect(field.value).toBe("See the log");
    page.home.answers.note_item = { t: "done" };
    await page.click("Note");
    expect(page.home.got("note_item").at(-1)).toMatchObject({ id: 1, text: "See the log" });
    expect(field.value).toBe("");
  });

  it("launches an agent on it: which one, which model", async () => {
    await open({ keep: { "valk.backlog.agent": "codex" } });
    page.home.answers.launch_item = { t: "session", info: agent(30) };
    await tap("Login loops");
    const which = screen.getByRole<HTMLSelectElement>("combobox", { name: "Agent" });
    expect(which.value).toBe("codex");
    await page.fill(screen.getByRole("combobox", { name: "Model" }), "x");
    await page.user.selectOptions(which, "claude");
    // Another agent's model isn't this one's.
    expect(screen.getByRole<HTMLInputElement>("combobox", { name: "Model" }).value).toBe("");
    await page.fill(screen.getByRole("combobox", { name: "Model" }), "opus");
    await page.click("Launch");
    expect(page.home.got("launch_item")).toMatchObject([{ id: 1, agent: "claude", worktree: true, model: "opus" }]);
    expect(page.hash()).toBe("#/s/30");
    expect(page.local.getItem("valk.backlog.agent")).toBe("claude");
    page.home.answers.launch_item = new Error("no worktree");
    await page.click("Launch");
    expect(page.toast()).toBe("Couldn't start: no worktree");
    expect(button("Launch")!.disabled).toBe(false);
  });

  it("asks once more before starting one that waits", async () => {
    await open();
    page.home.answers.launch_item = { t: "session", info: agent(30) };
    await tap("After login");
    await page.click("Launch");
    expect(page.home.got("launch_item")).toEqual([]);
    expect(button("Start before #1?")).toBeTruthy();
    await page.pass(5_100);
    await page.click("Launch");
    await page.click("Start before #1?");
    expect(page.home.got("launch_item")).toMatchObject([{ id: 3 }]);
    expect(page.home.got("launch_item")[0]).not.toHaveProperty("model");
  });

  it("asks for a folder first when it has none", async () => {
    await open({ items: [it_(1, "Loose", { project: null })] });
    await tap("Loose");
    expect(button("Launch")).toBeNull();
    await page.click("Pick a folder");
    expect(page.hash()).toBe("#/backlog/1/edit");
  });

  it("opens the agent on it, and asks before stopping it", async () => {
    await open();
    await tap("Asks");
    expect(card()!.textContent).toContain("Needs you");
    expect(card()!.textContent).toContain("asker · needs input");
    expect(button("Delete")).toBeNull();
    await page.click("Open");
    expect(page.hash()).toBe("#/s/8");
    await page.click("Back to backlog");
    expect(changes()).toEqual([]);
    await page.pass(5_100);
    await page.click("Back to backlog");
    await page.click("Stop it and return");
    expect(changes()).toEqual([[5, { do: "return" }]]);
  });

  it("answers one in review, done, or dropped", async () => {
    await open({ sessions: [...SESSIONS, agent(9, { name: "six", status: { state: "review_ready" } })] });
    await tap("To look at");
    await page.click("Review");
    expect(page.hash()).toBe("#/s/9/review");
    await page.click("Ship");
    expect(titles(lane("Done"))).toContain("To look at");
    await tap("Was done");
    await page.click("Reopen");
    expect(titles(lane("Up next"))).toContain("Was done");
    await tap("Search is slow");
    await page.click("Edit");
    expect(page.hash()).toBe("#/backlog/2/edit");
    await page.click("Delete");
    expect(row("Search is slow")).toBeUndefined();
    await settle();
    expect(changes()).toEqual([[6, { do: "status", status: "shipped" }], [7, { do: "status", status: "open" }]]);
    expect(page.home.got("delete_item")).toMatchObject([{ id: 2 }]);
  });

  it("offers Accept on an agent's own filed work", async () => {
    await open({ items: [it_(1, "Self", { status: "proposed", by: "claude", filed_by: 7, taken: [7], sessions: [7] })] });
    await tap("Self");
    expect(card()!.textContent).toContain("Filed and taken by claude, not accepted yet");
    await page.click("Accept");
    await settle();
    expect(changes()).toEqual([[1, { do: "status", status: "open" }]]);
  });
});

describe("an intent", () => {
  const DRAFT = { why: "You lose your place", done_when: ["the tab stays", "it holds after a restart"], by: "claude", session: 7, boot: 1, at: S - 240 };
  const show = async (more: object) => {
    await open({ items: [it_(1, "Tabs jump", { body: "keep tabs still", ...more })] });
    await tap("Tabs jump");
  };
  /** Its own page, as a phone opens it from Needs you. */
  const alone = async (more: object, edit = false) => {
    page = await openPage({ size: "phone" } as never);
    await page.push(page.home, { t: "items", items: [it_(1, "Tabs jump", { body: "keep tabs still", ...more })] });
    const { ItemPage } = await import("./Backlog");
    await page.show(<ItemPage id={1} host="" edit={edit} />);
  };
  const press = async (name: string) => (await page.user.click(button(name)!), await page.pass());

  it("or not, a bug nobody could reproduce opens to its steps, not its form (#735)", async () => {
    const unreproduced = { step: 1, at: S, tried: "Firefox", sessions: 1, boot: 1 };
    const stands = [{ kind: "reproduce", state: "couldnt", step: 1, at: S, by: "claude" }];
    await alone({ kind: "bug", steps: { count: 1, stands, unreproduced } });
    expect(document.querySelector(".work-steps")!.textContent).toContain("Reproduce");
    expect(button("Edit")).toBeTruthy();
    closePage();
    await alone({ kind: "bug", steps: { count: 1, stands } });
    expect(document.querySelector(".work-steps")).toBeNull();
  });

  it("isn't mentioned on an item without one", async () => {
    await show({});
    expect(card()!.textContent).not.toMatch(/intent/i);
    expect(button("Launch")).toBeTruthy();
  });

  it("waits as a draft, and is accepted as it was read", async () => {
    await show({ intent_draft: DRAFT });
    const text = card()!.textContent!;
    for (const said of ["Draft intent", "by claude · 4m ago", "Agents don't see it until you accept it.", "Why", "You lose your place", "the tab stays", "the agent won't see it"]) expect(text).toContain(said);
    expect(text).not.toContain("Not doing");
    await press("Accept intent");
    expect(changes()).toEqual([[1, { do: "accept_intent", draft: DRAFT, pieces: [] }]]);
    await page.push(page.home, { t: "items", items: [it_(1, "Tabs jump", { intent: DRAFT })] });
    expect(card()!.textContent).toContain("written by claude, accepted by you");
    expect(button("Accept intent")).toBeNull();
    expect(card()!.textContent).not.toContain("won't see it");
  });

  it("isn't accepted with its item, and the button says which", async () => {
    await alone({ status: "proposed", by: "claude", intent_draft: DRAFT });
    expect(button("Accept intent")).toBeNull();
    expect(button("Accept")).toBeNull();
    expect(page.text()).toContain("Accept the item first, then this.");
    await press("Accept item");
    await settle();
    expect(changes()).toEqual([[1, { do: "status", status: "open" }]]);
  });

  it("is discarded on the second press", async () => {
    await show({ intent_draft: DRAFT });
    await press("Discard intent");
    expect(changes()).toEqual([]);
    await press("Discard for good");
    expect(changes()).toEqual([[1, { do: "discard_intent", draft: DRAFT, pieces: [] }]]);
  });

  it("is edited in place, a check a line, and saving settles the draft", async () => {
    await show({ intent_draft: DRAFT });
    await press("Edit intent");
    expect(button("Launch")).toBeNull();
    const checks = screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Done when, one check a line" });
    expect(checks.value).toBe("the tab stays\nit holds after a restart");
    fireEvent.change(checks, { target: { value: "the tab stays\n- a new one lands last" } });
    // Closing the card keeps what's typed.
    await tap("Tabs jump");
    await tap("Tabs jump");
    await press("Save intent");
    expect(changes()).toEqual([[1, { do: "intent", draft: DRAFT, pieces: [], intent: { why: "You lose your place", see: "", done_when: ["the tab stays", "a new one lands last"], not_doing: [], assumed: [], by: "", boot: 0, at: 0 } }]]);
    expect(button("Launch")).toBeTruthy();
  });

  it("asks again when the draft changed under the form", async () => {
    await show({ intent_draft: DRAFT });
    await press("Edit intent");
    fireEvent.change(screen.getByRole("textbox", { name: "Why" }), { target: { value: "Mine" } });
    const newer = { ...DRAFT, why: "Theirs, later" };
    await page.push(page.home, { t: "items", items: [it_(1, "Tabs jump", { intent_draft: newer })] });
    await press("Save intent");
    expect(changes()).toEqual([]);
    expect(page.toast()).toContain("claude changed the draft meanwhile");
    await press("Save intent");
    expect(changes()).toMatchObject([[1, { do: "intent", draft: newer, intent: { why: "Mine" } }]]);
  });

  it("is read on a phone, where an item without one opens its form", async () => {
    await alone({ intent_draft: DRAFT });
    expect(page.text()).toContain("You lose your place");
    expect(button("Accept intent")).toBeTruthy();
    // Discarded: it's still the page being read.
    await page.push(page.home, { t: "items", items: [it_(1, "Tabs jump")] });
    expect(button("Launch")).toBeTruthy();
    closePage();
    await alone({ intent_draft: DRAFT }, true);
    expect(button("Save")).toBeTruthy();
    expect(button("Write an intent")).toBeNull();
  });

  it("is started from the item's Edit page", async () => {
    await alone({});
    await press("Write an intent");
    fireEvent.change(screen.getByRole("textbox", { name: "Why" }), { target: { value: "Mine" } });
    await press("Save");
    expect(changes()).toMatchObject([[1, { do: "intent", intent: { why: "Mine" } }]]);
  });
});
