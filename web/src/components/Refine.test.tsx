// @vitest-environment happy-dom
// Refine (#732): offered on an open item and in the form, never required, and its
// draft accepted with the pieces that came with it.
import { afterEach, describe, expect, it, vi } from "vitest";
import { agent, closePage, NOON, openPage, screen, type Page } from "../screen.testkit";
import { item } from "../store.testkit";

const S = NOON / 1000;
const it_ = (id: number, title: string, more: object = {}) => item(id, { title, kind: "feature", project: "/r/shop", created: S - id, updated: S - 60, boot: 1, body: "", ...more });
const DRAFT = { why: "Carts get lost", done_when: ["it is kept"], by: "claude", session: 7, boot: 1, at: S - 60 };
const PIECE = { status: "proposed", by: "claude", filed_by: [1, 7], parent: 1 };
const SPLIT = [it_(1, "Saved carts", { intent_draft: DRAFT }), it_(2, "Keep a cart", { ...PIECE, body: "Done when:\n- it is the same" }), it_(3, "Say what sold out", { ...PIECE, blocked_by: [2] })];
const SEEN = [{ id: 2, title: "Keep a cart", body: "Done when:\n- it is the same" }, { id: 3, title: "Say what sold out", body: "" }];
const REFINING = { session: 30, boot: 1, agent: "codex", checkout: "/x", at: S - 60 };

let page: Page;
/** `item` is its card on the board, opened; `page` its own page. */
async function open(el: "item" | "page" | "form" | "board", items: object[], id: number | null = 1, box = false) {
  page = await openPage({ size: "phone", box });
  page.home.answers.repos = { t: "repos", list: { repos: [{ path: "/r/shop", label: "shop", last_ms: NOON, added: false }], folders: [], hidden: [] } };
  page.home.answers.add_item = { t: "item", item: it_(9, "New") };
  page.home.answers.refine_item = { t: "session", info: agent(30) };
  page.store.useApp.setState({ boot: 1 });
  await page.push(page.home, { t: "items", items });
  const { ItemPage, Backlog } = await import("./Backlog");
  const board = el === "board" || el === "item";
  await page.show(board ? <Backlog /> : <ItemPage id={id} host="" edit={el === "form"} />);
  const row = [...document.querySelectorAll<HTMLElement>(".item-row")].find((r) => r.textContent!.includes("Saved carts"));
  if (el === "item" && row) await page.user.click(row);
  await page.pass();
}
const button = (name: string | RegExp) => screen.queryByRole<HTMLButtonElement>("button", { name });
const changes = () => page.home.got("change_item").map(({ id, change }) => [id, change]);
const HINT = "Short on detail? Refine has an agent say it back to you first.";

afterEach(() => {
  closePage();
  vi.restoreAllMocks();
});

describe("Refine on an item", () => {
  it("starts an agent and goes to its chat, with Launch still the primary", async () => {
    await open("item", [it_(1, "Saved carts")]);
    expect(page.text()).toContain(HINT);
    expect([...document.querySelectorAll(".item-card button.primary")].map((b) => b.textContent)).toEqual(["Launch"]);
    await page.click("Refine");
    expect(page.home.got("refine_item")).toMatchObject([{ id: 1, agent: "claude" }]);
    expect(page.home.got("launch_item")).toEqual([]);
    expect(page.hash()).toBe("#/s/30");
  });

  it("goes to the one that's at it, and says why the item waits", async () => {
    await open("item", [it_(1, "Saved carts", { refining: REFINING })]);
    expect(page.text()).toContain("Being refined, so it won't start by itself");
    expect(button("Launch")).toBeTruthy();
    await page.click("Open refining");
    expect(page.home.got("refine_item")).toMatchObject([{ id: 1, agent: "codex" }]);
  });

  it("isn't offered before the item is accepted, or once it's done", async () => {
    for (const status of ["proposed", "shipped", "dropped"]) {
      await open("item", [it_(1, "Saved carts", { status, by: "claude" })]);
      expect(button("Refine"), status).toBeNull();
      expect(page.text()).not.toContain("Short on detail");
      closePage();
    }
  });

  it("says so when the machine is too old for it", async () => {
    await open("item", [it_(1, "Saved carts")]);
    page.home.answers.refine_item = new Error("the daemon couldn't read `refine_item` (unknown variant)");
    await page.click("Refine");
    expect(page.store.useApp.getState().toast).toMatchObject({ text: expect.stringContaining("older Valkyrie that can't refine") });
    expect(page.hash()).not.toContain("/s/");
  });
});

describe("a draft with pieces", () => {
  it("is accepted with them in one, as they were read", async () => {
    await open("page", SPLIT);
    for (const said of ["Proposed pieces", "#2 Keep a cart", "it is the same", "· after #2", "they may start on their own", "Draft intent waits on you"]) expect(page.text()).toContain(said);
    // Once: not in the feature's list too.
    expect(page.text().split("Keep a cart")).toHaveLength(2);
    await page.click("Accept intent and 2 pieces");
    expect(changes()).toEqual([[1, { do: "accept_intent", draft: DRAFT, pieces: SEEN }]]);
  });

  it("is edited with them, and a piece that changed meanwhile is read first", async () => {
    await open("page", SPLIT);
    await page.click("Edit intent");
    expect(page.text()).toContain("and its 2 pieces");
    await page.fill(screen.getByRole("textbox", { name: "Why" }), "Nobody loses one");
    await page.push(page.home, { t: "items", items: [SPLIT[0], SPLIT[1], { ...SPLIT[2], title: "Name it" }] });
    await page.click("Save intent");
    expect(changes()).toEqual([]);
    await page.click("Save intent");
    expect(changes()).toMatchObject([[1, { do: "intent", draft: DRAFT, intent: { why: "Nobody loses one" }, pieces: [SEEN[0], { id: 3, title: "Name it" }] }]]);
  });

  it("settles its pieces: one can be edited, not answered alone", async () => {
    await open("page", SPLIT, 2);
    for (const no of ["Accept", "Delete", "Drop", "Refine"]) expect(button(no), no).toBeNull();
    closePage();
    await open("board", SPLIT);
    expect(page.text()).not.toContain("to accept");
  });
});

describe("writing one down", () => {
  const write = async () => {
    await open("form", [], null);
    page.local.setItem("valk.backlog.folder", "/r/shop");
    await page.user.selectOptions(screen.getByRole("combobox", { name: "Repository" }), "/r/shop");
    await page.fill(screen.getByRole("textbox", { name: /What is it/ }), "Saved carts");
  };

  it("takes one tap without it, and nothing suggests it meanwhile", async () => {
    await write();
    expect(page.text()).not.toContain("Short on detail");
    await page.click("Save");
    expect(page.home.got("add_item")).toHaveLength(1);
    expect(page.home.got("refine_item")).toEqual([]);
    expect(page.hash()).toBe("#/backlog");
  });

  it("saves and refines in one tap, and keeps the item if that fails", async () => {
    await write();
    await page.click("Refine");
    expect(page.home.got("refine_item")).toMatchObject([{ id: 9 }]);
    expect(page.hash()).toBe("#/s/30");
    closePage();
    await write();
    page.home.answers.refine_item = new Error("no memory");
    await page.click("Refine");
    expect(page.home.got("add_item")).toHaveLength(1);
    expect(page.hash()).toBe("#/backlog");
  });
});

describe("a message half-written to it", () => {
  it("is told to its daemon, once each way, and again when it's back", async () => {
    await open("item", [it_(1, "Saved carts", { refining: REFINING })]);
    const told = () => page.home.got("half_written").map((m) => m.on);
    expect(told()).toEqual([false]);
    page.local.setItem("valk.draft.30", "wait");
    page.store.tellHalfWritten();
    page.store.tellHalfWritten();
    expect(told()).toEqual([false, true]);
    page.local.removeItem("valk.draft.30");
    page.store.tellHalfWritten();
    expect(told()).toEqual([false, true, false]);
    expect(new Set(page.home.got("half_written").map((m) => m.from)).size).toBe(1);
  });
});

describe("a change to an agreed intent (#746)", () => {
  const AGREED = { done_when: ["it opens fast", "it is kept", "it prints"], by: "human", boot: 0, at: S - 600 };
  const CHANGE = {
    ...DRAFT,
    why: "",
    done_when: ["it opens in 1s", "it is kept", "it exports"],
    edits: [
      { part: "done_when", now: "it exports" },
      { part: "done_when", was: "it opens fast", now: "it opens in 1s" },
      { part: "done_when", was: "it prints" },
    ],
  };
  const items = [it_(1, "Saved carts", { intent: AGREED, intent_draft: CHANGE }), it_(2, "Keep a cart", PIECE)];

  it("shows what's added, changed and removed over what stands, and one tap takes it", async () => {
    await open("page", items);
    const change = screen.getByRole("region", { name: "Change to the intent" });
    expect([...change.querySelectorAll("li")].map((l) => l.textContent)).toEqual(["+Added: it exports", "~Changed: it opens in 1swas: it opens fast", "−Removed: it prints"]);
    expect(change.textContent).toContain("1 other check stays as it is");
    expect(change.textContent).not.toContain("Keep a cart");
    expect(screen.getByRole("region", { name: "Intent" }).textContent).toContain("it opens fast");
    await page.click("Accept change");
    expect(changes()).toEqual([[1, { do: "accept_intent", draft: CHANGE, pieces: [] }]]);
  });

  it("is thrown away only on the second tap", async () => {
    await open("page", items);
    await page.click("Discard change");
    expect(changes()).toEqual([]);
    await page.click("Discard for good");
    expect(changes()).toEqual([[1, { do: "discard_intent", draft: CHANGE, pieces: [] }]]);
  });
});
