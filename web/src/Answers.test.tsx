// @vitest-environment happy-dom
// Answering from the catch-up with a button, then the next agent (#762), in the whole app.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act } from "@testing-library/react";
import { agent, closePage, grid, NOON, openPage, screen, within, type Page, type Size } from "./screen.testkit";
import { item } from "./store.testkit";

const PNG = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
let page: Page;
const pictures = vi.fn();
// The DOM tells of a new address on a clock of its own, which the tests' doesn't move.
const realTimeout = globalThis.setTimeout;
const settle = async (ms = 20) => {
  for (let i = 0; i < 2; i++) {
    await act(() => new Promise<void>((done) => void realTimeout(done, 8)));
    await page.pass(ms);
  }
};
const RESTS = { stand: "needs_you", status: { state: "idle" }, merge_confirm: false, chat: "/t.jsonl" };
const ASKS = { ...RESTS, status: { state: "needs_input", ask: "question", summary: "Keep the sort?" } };
const WORKS = { ...RESTS, stand: "working", status: { state: "working", seq: 2 } };
const on = (id: number, n: number, more: object = {}) => item(id, { number: id, title: `T${id}`, kind: "feature", boot: 1, sessions: [n], ...more });
const MOCKUP = { steps: { count: 1, stands: [{ kind: "mockup", state: "reported", step: 1, at: NOON / 1000, by: "claude" }], mockup: { step: 1, at: NOON / 1000, by: "claude", state: "waiting" } } };
const merge = { kind: "merge", text: "merge PR #18", what: "", door: { to: "pr", url: "https://h/r/pull/18" }, from: ["k"], sessions: [1], last_ms: NOON };
const QUESTION = ["Keep the sort after a refresh?", "", "❯ 1. Yes, keep it", "  2. No", "  3. Type something.", "  4. Chat about this"];

let list: ReturnType<typeof agent>[] = [];
/** Session 1 is open and 2 needs you too. */
type Info = Parameters<typeof agent>[1];
async function open(one: Info, { items = [on(31, 1), on(18, 2)], moves = [], size = "phone", at = "#/s/1", mode, two = RESTS, answers = {} }: { items?: object[]; moves?: object[]; size?: Size; at?: string; mode?: string; two?: Info; answers?: Page["home"]["answers"] } = {}) {
  vi.doMock("./lib/api", async (real) => ({ ...(await real<object>()), stepImage: pictures }));
  page = await openPage({ size });
  list = [agent(1, one), agent(2, two)];
  page.home.answers.list = () => ({ t: "sessions", sessions: list });
  page.home.answers.dump = { t: "text", text: "" };
  page.http["/api/themes"] = { body: [] } as never;
  page.home.answers.item_steps = { t: "item_steps", steps: [{ id: 1, kind: "mockup", by: "claude", at: NOON / 1000, outcome: "done", proof: [{ is: "image", name: "1-1.png", label: "desktop" }] }], answers: [], moved: [] };
  page.home.answers.answer_step = { t: "item", item: item(31) };
  page.home.answers.answer_told = { t: "told", heard: true };
  Object.assign(page.home.answers, answers);
  if (mode) page.local.setItem("valk.mode", mode);
  await page.pass(5_000);
  await page.push(page.home, { t: "items", items });
  await page.push(page.home, { t: "queue", items: [], moves });
  page.store.useApp.setState({ boot: 1 });
  location.hash = at;
  const { App } = await import("./App");
  await page.show(<App />);
  await settle();
}
const shows = async (lines: string[], session = 1) => {
  await page.push(page.home, { t: "screen", session, update: grid(lines) });
  await page.pass(100);
};
const becomes = (id: number, more: Info) => void (list = list.map((s) => (s.id === id ? agent(id, more) : s)));
const catchUp = () => within(screen.getByRole("region", { name: "What this session was about" }));
const buttons = () => catchUp().queryAllByRole("button").map((b) => b.textContent!).filter((t) => !t.startsWith("#"));
const press = async (name: string | RegExp) => {
  await page.user.click(catchUp().getByRole("button", { name }));
  await page.pass();
};
const said = () => document.querySelector(".just-said")?.textContent;

beforeAll(async () => void (await import("./App")), 60_000);
beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  pictures.mockResolvedValue(PNG);
});
afterEach(() => {
  closePage();
  vi.doUnmock("./lib/api");
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("a prompt's choices", () => {
  it("are buttons, once on the page, with the ones to write in left by the message box", async () => {
    await open(ASKS);
    await shows(QUESTION);
    expect(buttons()).toEqual(["Yes, keep it", "No", "Skip"]);
    expect(catchUp().getByText("Keep the sort after a refresh?")).toBeTruthy();
    expect(document.getElementById("dock-question")).toBeNull();
    expect([...document.querySelectorAll(".dock-choices .choice")].map((b) => b.textContent)).toEqual(["3Type something.", "4Chat about this"]);
  });

  it("answer that agent, then the next one opens, saying for a moment what was answered", async () => {
    await open(ASKS);
    await shows(QUESTION);
    await press("No");
    await page.pass(400);
    expect(page.home.typed(1)).toEqual(["\x1b[B", "\r"]);
    // The keys arrived; the prompt hasn't gone.
    expect(page.hash()).toBe("#/s/1");
    expect(page.text()).toContain("Telling its agent…");
    becomes(1, WORKS);
    await page.pass(400);
    await settle();
    expect(page.hash()).toBe("#/s/2");
    expect(said()).toBe("Told #31: No");
    await page.pass(4_100);
    expect(said()).toBe("");
  });

  it("move on once, by the button, where Home had opened that agent by itself", async () => {
    const queued = (...ids: number[]) => ({ t: "queue", items: ids.map((id) => ({ session: id, name: `s${id}`, status: agent(id, ASKS).status })), moves: [] });
    await open(ASKS, { size: "wide", at: "#/", two: ASKS });
    await page.push(page.home, queued(1, 2));
    await settle();
    expect(page.hash()).toBe("#/s/1");
    await shows(QUESTION);
    await press("No");
    // Off the queue before its own status is known: no moving on yet.
    await page.push(page.home, queued(2));
    await settle(100);
    expect(page.hash()).toBe("#/s/1");
    becomes(1, WORKS);
    await page.pass(600);
    await settle();
    expect(page.hash()).toBe("#/s/2");
    expect(said()).toBe("Told #31: No");
  });

  it("say so and stay when the prompt is still there", async () => {
    await open(ASKS);
    await shows(QUESTION);
    await press("Yes, keep it");
    await page.pass(9_000);
    await settle();
    expect(page.hash()).toBe("#/s/1");
    expect(screen.getByRole("alert").textContent).toContain("didn't go through");
    expect(catchUp().getByRole<HTMLButtonElement>("button", { name: "Yes, keep it" }).disabled).toBe(false);
  });

  it("say so and stay when the connection is gone", async () => {
    await open(ASKS);
    await shows(QUESTION);
    page.home.answers.hello = new Error("gone");
    await press("Yes, keep it");
    await page.pass(500);
    expect(page.hash()).toBe("#/s/1");
    expect(screen.getByRole("alert").textContent).toContain("didn't go through");
  });

  it("stay for the prompt's next question, which a second tap doesn't answer", async () => {
    await open(ASKS);
    await shows(QUESTION);
    await press("Yes, keep it");
    await shows(["Which order?", "", "❯ 1. Newest", "  2. Oldest"]);
    await page.pass(400);
    expect(page.hash()).toBe("#/s/1");
    expect(buttons()).toEqual(["Newest", "Oldest", "Skip"]);
    const newest = () => catchUp().getByRole<HTMLButtonElement>("button", { name: "Newest" });
    expect(newest().disabled).toBe(true);
    await page.pass(1_100);
    expect(newest().disabled).toBe(false);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("are in the catch-up over a desktop's terminal too", async () => {
    await open(ASKS, { size: "wide", mode: "terminal" });
    await shows(QUESTION);
    expect(buttons()).toEqual(["Yes, keep it", "No", "Skip"]);
    expect(document.querySelector(".dock")).toBeNull();
  });

  it.each([
    ["at a merge confirm", { ...ASKS, merge_confirm: true }, ["Merge PR #18?", "", "❯ 1. Yes", "  2. No"]],
    ["from a daemon that can't say it isn't one", { ...ASKS, merge_confirm: undefined }, ["Merge PR #18?", "", "❯ 1. Yes", "  2. No"]],
    ["to tick", ASKS, ["Which?", "", "❯ 1. [ ] Apple", "  2. [ ] Pear"]],
  ])("aren't buttons here %s: they stay by the message box", async (_, info, lines) => {
    await open(info);
    await shows(lines);
    expect(buttons()).toEqual(["Skip"]);
    expect(document.querySelectorAll(".dock-choices .choice").length).toBeGreaterThan(1);
  });

  it("an open question gets only the message box", async () => {
    await open({ ...RESTS, wrap: { done: "Sorted.", you: ["answer: keep the sort?"], left: [], at_ms: 1 } });
    expect(page.text()).toContain("keep the sort?");
    expect(buttons()).toEqual(["Skip"]);
    expect(screen.getByPlaceholderText("Message the session")).toBeTruthy();
  });
});

describe("a mockup", () => {
  const items = [on(31, 1, MOCKUP), on(18, 2)];
  const approve = () => catchUp().getByRole<HTMLButtonElement>("button", { name: "Approve and go on" });

  it("is opened before it can be approved, and its pictures seen", async () => {
    let come = (_: string) => {};
    pictures.mockReturnValue(new Promise<string>((done) => (come = done)));
    await open(RESTS, { items });
    expect(buttons()).toEqual(["View mockups", "Skip"]);
    await press("View mockups");
    expect(approve().disabled).toBe(true);
    await act(async () => come(PNG));
    await page.pass();
    expect(approve().disabled).toBe(false);
    page.home.holding = true;
    await press("Approve and go on");
    page.home.release();
    await page.pass();
    await settle();
    expect(page.home.got("answer_step")).toMatchObject([{ id: 31, step: 1, approved: true }]);
    expect(page.home.got("answer_told")).toMatchObject([{ of: { is: "mockup", id: 31 } }]);
    expect(page.hash()).toBe("#/s/2");
    expect(said()).toBe("Approved the mockup for #31.");
  });

  it("that its agent never heard of stays, and says why", async () => {
    await open(RESTS, { items });
    page.home.answers.answer_told = { t: "told", heard: false, note: "claude didn't take it up: look in its message box." };
    await press("View mockups");
    await press("Approve and go on");
    await settle();
    expect(page.hash()).toBe("#/s/1");
    expect(screen.getByRole("alert").textContent).toBe("Saved. claude didn't take it up: look in its message box.");
  });

  it("sent back with words stays, as a typed reply does", async () => {
    await open(RESTS, { items });
    await press("View mockups");
    await press("Ask for changes");
    await page.fill(catchUp().getByRole("textbox"), "fewer switches");
    await press("Send to claude");
    await settle();
    expect(page.home.got("answer_step")).toMatchObject([{ approved: false, comment: "fewer switches" }]);
    expect(page.hash()).toBe("#/s/1");
  });

  it("approved on its item's card goes on too, not back to its own agent", async () => {
    await open(RESTS, { items, at: "#/backlog/31" });
    await page.click("Approve mockup");
    await settle();
    expect(page.hash()).toBe("#/s/2");
    expect(said()).toBe("Approved the mockup for #31.");
    expect(page.toast()).toBeUndefined();
  });

  it("approved on its card stays there when its agent didn't hear", async () => {
    await open(RESTS, { items, at: "#/backlog/31" });
    page.home.answers.answer_told = { t: "told", heard: false, note: "No agent is on it now." };
    await page.click("Approve mockup");
    await settle();
    expect(page.hash()).toMatch(/^#\/backlog\/.*31$/);
    expect(page.toast()).toBe("Approved the mockup for #31. No agent is on it now.");
  });

  it("doesn't pull you off a page you went to meanwhile", async () => {
    await open(RESTS, { items });
    await press("View mockups");
    page.home.answers.answer_told = () => new Error("late");
    page.home.holding = true;
    await press("Approve and go on");
    location.hash = "#/settings";
    await settle();
    page.home.release();
    await settle();
    expect(page.hash()).toBe("#/settings");
  });
});

it("a plan is accepted on its own card, the only place with the button, and goes on", async () => {
  const ask = { of: { is: "plan", id: 5 }, session: 1, by: "claude", at: NOON / 1000, mark: "m" };
  const moves = [{ kind: "approve", text: "accept plan (doc 5)", what: "", door: { to: "doc", id: 5 }, from: ["k"], sessions: [1], last_ms: NOON, ask }];
  const doc = { id: 5, key: "5", title: "Steps", kind: "plan", text: "# One" };
  await open(RESTS, { moves, answers: { read_ask: { t: "ask", shown: { ask, doc } }, answer_ask: { t: "ask_answered" } } });
  expect(buttons()).toEqual(["Skip"]);
  page.home.holding = true;
  await page.click("Accept plan");
  // The card goes with its move, before the agent has it.
  page.home.release();
  await page.push(page.home, { t: "queue", items: [], moves: [] });
  await settle();
  expect(page.hash()).toBe("#/s/2");
  expect(said()).toBe("Accepted the plan “Steps”.");
});

describe("a merge", () => {
  it("opens the review run at that pull request, and Back returns here; nothing merges", async () => {
    await open(RESTS, { moves: [{ ...merge, door: { to: "pr", url: "https://h/r/pull/17" }, sessions: [2] }, merge] });
    page.home.answers.review_pr = new Error("no gh");
    expect(buttons()).toEqual(["Open review run", "Skip"]);
    await press("Open review run");
    await settle();
    expect(page.hash()).toBe(`#/run/${encodeURIComponent("https://h/r/pull/18")}`);
    expect(page.text()).toContain("PR #18");
    expect(page.text()).toContain("1 of 2");
    expect(page.home.got("merge_pr")).toEqual([]);
    expect(screen.getByRole("button", { name: "Back to s1" })).toBeTruthy();
  });
});

it("with nobody else to go to, you stay and it says what you answered", async () => {
  await open(ASKS, { two: WORKS });
  await shows(QUESTION);
  await press("No");
  becomes(1, WORKS);
  await page.pass(800);
  await settle();
  expect(page.hash()).toBe("#/s/1");
  expect(page.toast()).toBe("Told #31: No");
});
