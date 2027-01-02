// @vitest-environment happy-dom
// What an agent asks you to accept (#745), in its session: read, then accepted or put
// off, and never a version you weren't looking at. Its row in Needs you opens it.
import { afterEach, describe, expect, it } from "vitest";
import type { Ask, AskOf } from "../proto";
import { agent, closePage, fireEvent, grid, NOON, openPage, screen, type Page, type Size } from "../screen.testkit";
import { item } from "../store.testkit";

const ITEM: AskOf = { is: "item", id: 31 };
const INTENT: AskOf = { is: "intent", id: 24 };
const PLAN: AskOf = { is: "plan", id: 18 };
const ask = (of: AskOf, mark = "m1", more: Partial<Ask> = {}): Ask => ({ of, session: 1, by: "claude", at: NOON / 1000 - 60, mark, ...more });
const move = (a: Ask, text: string) => ({
  kind: a.of.is === "item" ? "accept" : "approve", text, what: "the thing", from: ["k1"], sessions: [1], last_ms: NOON - 60_000,
  door: a.of.is === "plan" ? { to: "doc", id: a.of.id } : { to: "item", id: a.of.id }, ask: a,
});
const sorting = (mark = "m1", body = "The page sorts by **date** only.") => ({ t: "ask", shown: { ask: ask(ITEM, mark), item: item(31, { title: "Sort orders", kind: "feature", priority: "p2", project: "/r/shop", status: "proposed", body }) } });

let page: Page;
const push = (...moves: object[]) => page.push(page.home, { t: "queue", items: [], moves, replies: [] });
async function open(size: Size, moves: object[], shown: object | ((m: { of: AskOf }) => object), host = "") {
  page = await openPage({ size, box: host !== "" });
  const d = host ? page.box : page.home;
  d.answers.list = { t: "sessions", sessions: [agent(1, { chat: "/t.jsonl" })] };
  d.answers.read_ask = shown as never;
  await page.pass(5_000);
  await page.push(d, { t: "queue", items: [], moves, replies: [] });
  const { SessionView } = await import("./SessionView");
  await page.store.open(1, host);
  await page.show(<SessionView id={1} host={host} />);
  await page.pass();
}
const button = (name: string | RegExp) => screen.queryByRole<HTMLButtonElement>("button", { name });
const card = () => document.querySelector(".ask-card");
const sent = (d = page.home) => d.got("answer_ask");
const box = () => screen.getByPlaceholderText<HTMLTextAreaElement>("Message the session");

afterEach(closePage);

describe("what an agent asks you to accept", () => {
  it.each<Size>(["phone", "wide"])("shows the item over the message box, and one tap accepts it (%s)", async (size) => {
    await open(size, [move(ask(ITEM), "accept #31")], sorting());
    expect(card()!.textContent).toContain("Item to acceptby claude · 1m ago");
    expect(card()!.textContent).toContain("#31 Sort ordersshop · feature · p2");
    expect(card()!.querySelector(".ask-body strong")!.textContent).toBe("date");
    expect(card()!.compareDocumentPosition(box()) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    page.home.answers.answer_ask = { t: "ask_answered", note: "claude is being told." } as never;
    page.home.answers.answer_told = { t: "told", heard: false, note: "claude hears it when it next stops." };
    await page.click("Accept item");
    expect(sent()).toMatchObject([{ of: ITEM, mark: "m1", accept: true, comment: "" }]);
    expect(page.home.got("answer_told")).toEqual([{ t: "answer_told", of: { is: "ask", of: ITEM } }]);
    expect(screen.getByRole("alert").textContent).toBe("Saved. claude hears it when it next stops.");
    // Gone at once, and still once the push takes its row away.
    expect(card()).toBeNull();
    await push();
    expect(card()).toBeNull();
  });

  it("shows an intent with its pieces, and a plan, one after the other", async () => {
    const draft = { why: "all or nothing", done_when: ["each has a switch"], by: "claude", at: 1 };
    const intent = { t: "ask", shown: { ask: ask(INTENT), item: item(24, { title: "Alerts", intent_draft: draft }), pieces: [item(25, { title: "The page" }), item(26, { title: "Quiet hours" })] } };
    const plan = { t: "ask", shown: { ask: ask(PLAN), doc: { id: 18, key: "18", title: "One switch each", kind: "plan", text: "---\nvalk-id: 18\n---\n# Steps\n\nStore a setting." } } };
    await open("wide", [move(ask(INTENT), "accept intent for #24"), move(ask(PLAN), "accept plan (doc 18)")], (m) => (m.of.is === "plan" ? plan : intent));
    expect(card()!.textContent).toContain("1 of 2");
    for (const said of ["all or nothing", "each has a switch", "The page", "Quiet hours"]) expect(card()!.textContent).toContain(said);
    expect(button("Accept intent and 2 pieces")!.disabled).toBe(false);
    await push(move(ask(PLAN), "accept plan (doc 18)"));
    expect(card()!.textContent).toContain("Store a setting.");
    expect(card()!.textContent).not.toContain("valk-id");
    expect(button("Accept plan")).not.toBeNull();
  });

  it("isn't accepted once it changed: the new version is shown, and a second tap waits", async () => {
    await open("phone", [move(ask(ITEM), "accept #31")], sorting());
    page.home.answers.answer_ask = { t: "ask_answered", changed: sorting("m2", "Every column now.").shown } as never;
    await page.click("Accept item");
    expect(card()!.textContent).toContain("claude changed this while you were reading, so nothing was accepted.");
    expect(card()!.textContent).toContain("Every column now.");
    expect(button("Accept item")!.disabled).toBe(true);
    page.home.answers.read_ask = sorting("m2", "Every column now.") as never;
    await push(move(ask(ITEM, "m2"), "accept #31"));
    await page.pass(1_000);
    page.home.answers.answer_ask = { t: "ask_answered" } as never;
    await page.click("Accept item");
    expect(sent().map((m) => m.mark)).toEqual(["m1", "m2"]);
  });

  it("is put off with a note, which a card away keeps", async () => {
    await open("phone", [move(ask(ITEM), "accept #31")], sorting());
    await page.click("Not yet");
    const field = screen.getByRole("textbox", { name: "Anything claude should know? (optional)" });
    await page.fill(field, "After the export");
    await push();
    await push(move(ask(ITEM), "accept #31"));
    await page.pass();
    expect(screen.getByRole<HTMLTextAreaElement>("textbox", { name: /Anything claude/ }).value).toBe("After the export");
    page.home.answers.answer_ask = new Error("not now");
    await page.click("Send Not yet");
    expect(card()).not.toBeNull();
    page.home.answers.answer_ask = { t: "ask_answered" } as never;
    await page.click("Send Not yet");
    expect(sent()[1]).toMatchObject({ accept: false, comment: "After the export", mark: "m1" });
    expect(card()).toBeNull();
  });

  it("folds to a line while you write or a prompt is up, and opens with a tap", async () => {
    await open("wide", [move(ask(ITEM), "accept #31")], sorting());
    box().focus();
    await page.pass();
    expect(button("Accept item"), "a mouse has room for both").not.toBeNull();
    await page.user.type(box(), "hm");
    expect(button("Accept item")).toBeNull();
    expect(card()!.textContent).toBe("Item to accept#31");
    await page.click(/Item to accept/);
    expect(button("Accept item")).not.toBeNull();
    fireEvent.blur(box());
    await page.pass();
    await page.push(page.home, { t: "screen", session: 1, update: grid(["Do you want to proceed?", "❯ 1. Yes", "  2. No"]) });
    await page.pass(100);
    expect(button("Accept item")).toBeNull();
  });

  it("is over the terminal on a desktop, where there's no message box", async () => {
    await open("wide", [move(ask(ITEM), "accept #31")], sorting());
    await page.click("Terminal", "tab");
    expect(document.querySelector(".asks-over .ask-card")).not.toBeNull();
    expect(document.querySelector(".dock")).toBeNull();
    expect(button("Accept item")).not.toBeNull();
  });

  it("answers another machine's there, and another session's nowhere here", async () => {
    await open("wide", [move(ask(ITEM), "accept #31"), move(ask(PLAN, "p", { session: 2 }), "accept plan (doc 18)")], sorting(), "box");
    expect(card()!.textContent).not.toContain("1 of");
    page.box.answers.answer_ask = { t: "ask_answered" } as never;
    await page.click("Accept item");
    expect([sent(page.box).length, sent().length]).toEqual([1, 0]);
  });

  it("is opened by its row in Needs you, which accepts nothing by itself", async () => {
    await open("wide", [move(ask(PLAN), "accept plan (doc 18)"), move(ask(ITEM), "accept #31")], sorting());
    const { MoveRow } = await import("./Attention");
    const { SessionView } = await import("./SessionView");
    const m = move(ask(ITEM), "accept #31");
    const row = { kind: "move", key: "k", since: NOON, move: m, host: "" };
    await page.turn(<><MoveRow a={row as never} picked={false} /><SessionView id={1} /></>);
    expect(document.querySelector(".move-do")).toBeNull();
    await page.click(/Read item/);
    expect(page.hash()).toBe("#/s/1");
    expect(card()!.textContent).toContain("Item to accept");
    expect(sent()).toEqual([]);
    // Its agent is gone: the item's own page has it.
    await page.turn(<MoveRow a={{ ...row, move: { ...m, ask: { ...m.ask, session: null } } } as never} picked={false} />);
    await page.click(/Read item/);
    expect(page.hash()).toContain("31");
    expect(page.hash()).not.toContain("/s/");
  });

  it("is on the plan's own page once its session is gone", async () => {
    const doc = { id: 18, key: "18", title: "One switch each", kind: "plan", path: "/d/18.md", text: "# Steps", hash: "h" };
    await open("wide", [move(ask(PLAN, "m1", { session: null }), "accept plan (doc 18)")], { t: "ask", shown: { ask: ask(PLAN), doc } });
    expect(card()).toBeNull();
    page.home.answers.open_doc = { t: "doc", doc } as never;
    page.home.answers.answer_ask = { t: "ask_answered" } as never;
    const { DocView } = await import("./Docs");
    await page.turn(<DocView docKey="18" host="" />);
    await page.pass(100);
    console.log(document.body.textContent, JSON.stringify(page.home.sent?.slice(-6)));
    await page.click("Accept plan");
    expect(sent()).toMatchObject([{ of: PLAN, mark: "m1", accept: true }]);
  });
});
