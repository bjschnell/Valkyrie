// @vitest-environment happy-dom
// Home: what needs you, answered on its card, then the reports and every
// session, on every connected host.
import { afterEach, describe, expect, it, vi } from "vitest";
import { agent, closePage, fireEvent, NOON, openPage, screen, within, type Page, type Size } from "../screen.testkit";
import { item } from "../store.testkit";
import { trackInput } from "../lib/input";
import type { Daemon } from "../store.testkit";

/** A waiting session in the queue. */
const waits = (session: number, state = "needs_input", { status = {}, ...more }: { status?: object; [k: string]: unknown } = {}) => ({
  session, name: `s${session}`, ...more,
  status: { agent: "claude", state, seq: 1, seen: false, summary: null, ask: null, since_ms: NOON - 60_000 * (100 - session), ...status },
});
const PROMPT = "Bash command\n  rm -rf build\n\nDo you want to proceed?\n❯ 1. Yes\n  2. No, and say why";
const flag = (more: object = {}) => ({ reason: "ci", pr: "https://x/pull/4", seq: 8, step: { action: "ci-fix", why: "The tests failed", alt: "rerun" }, ...more });
const move = (kind: string, text: string, door: object, more: object = {}) => ({ kind, text, what: "login page", door, from: ["s1"], last_ms: NOON - 60_000, ...more });
const report = (id: number, more: object = {}) => ({
  id, job: `job${id}`, session: 90 + id, started: 1, cwd: "/", agent: "claude", ok: true, message: "All fine", at_ms: NOON - 60_000, read: false, push: "always", place: "project", ...more,
});
const decision = { id: 5, project: "/r/api", title: "Tabs, not spaces", body: "Since Tuesday.", kind: "decision", status: "proposed", created: NOON / 1000 - 60, updated: 7, provenance: { by: "claude" }, fresh: { confirmed: 0 } };

let page: Page;
let Inbox: typeof import("./Inbox").Inbox;
interface Setup {
  size?: Size;
  box?: boolean;
  sessions?: object[];
  boxSessions?: object[];
  queue?: object[];
  moves?: object[];
  ready?: (p: Page) => void;
}
async function open({ size = "wide", box = false, sessions = [], boxSessions = [], queue = [], moves = [], ready }: Setup = {}, props: Parameters<typeof Inbox>[0] = {}) {
  page = await openPage({ size, box });
  page.home.answers.list = { t: "sessions", sessions };
  page.box.answers.list = { t: "sessions", sessions: boxSessions };
  page.home.answers.docs = { t: "docs", docs: [], unread: 0 };
  for (const d of [page.home, page.box]) d.answers.dump = { t: "text", text: "" };
  ready?.(page);
  await page.pass(5_000);
  ({ Inbox } = await import("./Inbox"));
  await page.show(<Inbox {...props} />);
  await waiting(queue, moves);
}
const waiting = async (items: object[], moves: object[] = [], d: Daemon = page.home) => {
  await page.push(d, { t: "queue", items, moves });
  await page.pass(20);
};
const section = (title: string) => screen.queryByRole("heading", { level: 2, name: new RegExp(`^${title}`) })?.closest("section") ?? null;
const count = (title: string) => section(title)?.querySelector(".count")?.textContent;
const card = (name: string) => [...document.querySelectorAll<HTMLElement>(".card")].find((c) => c.querySelector(".card-name")?.textContent === name)!;
const row = (name: string) => [...document.querySelectorAll<HTMLElement>(".row")].find((r) => r.querySelector(".row-name")?.textContent?.trim() === name)!;
const press = async (el: HTMLElement) => (await page.user.click(el), await page.pass());
const picked = () => document.querySelector(".row.picked .row-name, .card-slot.picked .card-name")?.textContent?.trim();
const alert = (text: string | RegExp) => expect(page.text()).toMatch(text);

afterEach(() => (vi.restoreAllMocks(), closePage()));

describe("with nothing going", () => {
  it("says so, and offers a first session and the tutor", async () => {
    await open();
    alert("All clear");
    alert("Nothing needs you");
    expect(screen.getByRole("button", { name: "Start the tutor" })).toBeTruthy();
    alert("No sessions yet");
    await press(within(section("Sessions")!).getByRole("button", { name: "New session" }));
    expect(page.hash()).toBe("#/new");
  });

  it("counts the ones working", async () => {
    await open({ sessions: [agent(1), agent(2, { status: { state: "idle" } })] });
    alert("1 working · nothing needs you");
    expect(count("Sessions")).toBe("2");
    expect(screen.queryByRole("button", { name: "Start the tutor" })).toBeNull();
  });

  it("starts the orchestrator, unless one runs", async () => {
    await open({ ready: (p) => (p.home.answers.supervisor_session = { t: "session", info: { id: 9 } }) });
    await page.click(/^Start the orchestrator/);
    expect(page.hash()).toBe("#/s/9");
    closePage();
    await open({ sessions: [agent(1, { supervisor: true })] });
    expect(screen.queryByRole("button", { name: /orchestrator/ })).toBeNull();
  });

  it("has the composer and what's ready on a phone, until something waits", async () => {
    await open({ size: "phone" });
    await page.push(page.home, { t: "items", items: [item(1, { project: "/r/api", body: "", kind: "bug", priority: 2 })] });
    expect(screen.getByPlaceholderText("Start an agent…")).toBeTruthy();
    expect(screen.getByRole("region", { name: "Ready in the backlog" })).toBeTruthy();
    await waiting([waits(1)]);
    expect(screen.queryByPlaceholderText("Start an agent…")).toBeNull();
    await page.click("Settings");
    expect(page.hash()).toBe("#/settings");
    // The + in the head; the empty list has one too.
    await press(screen.getAllByRole("button", { name: "New session" })[0]);
    expect(page.hash()).toBe("#/new");
  });

  it("says when it isn't connected", async () => {
    await open();
    alert("live");
    await page.drop(page.home);
    expect(document.querySelector(".pill")!.textContent).not.toBe("live");
  });
});

describe("what waits behind", () => {
  it("is on the card and the row, which come first (#758)", async () => {
    await open({
      sessions: [agent(1), agent(2)],
      queue: [waits(1), { ...waits(2), holds: 1 }],
      moves: [move("ship", "ship #4", { to: "item", id: 4 }), move("merge", "merge PR #9", { to: "pr", url: "https://x/9" }, { holds: 2, since_ms: NOON - 7_200_000 })],
    });
    const names = [...section("Needs you")!.querySelectorAll(".card-name, .attn-row .row-name")].map((e) => e.textContent);
    const card2 = card(names[1]!);
    expect(names[0]).toBe("merge PR #9");
    expect(names[3]).toBe("ship #4");
    expect(card2.textContent).toContain("holding up 1 piece");
    expect(card(names[2]!).textContent).not.toContain("holding up");
    expect(row("merge PR #9").textContent).toContain("holding up 2 pieces · login page");
    // Its age is how long it has waited.
    expect(row("merge PR #9").querySelector(".row-age")!.textContent).toBe("2h");
  });
});

describe("a session's row", () => {
  it("says how it is and what it last said, and opens it", async () => {
    await open({
      sessions: [
        agent(1, { name: "login", status: { summary: "Running the tests" } }),
        agent(2, { name: "gone", exited: 1 }),
        agent(3, { name: "limit", status: { state: "paused", resets_at: NOON + 3_600_000 } }),
        agent(4, { name: "clash", overlap: "s1 edits store.ts too", report: "PR #4 merged" }),
        agent(5, { name: "wrapped", status: { state: "review_ready", summary: "raw" }, wrap: { you: ["merge PR #9"], done: "tests" } }),
        agent(6, { kind: "chat", name: "a chat" }),
      ],
    });
    const says = (name: string) => row(name).querySelector(".row-main")!.textContent;
    expect(says("login")).toContain("claude · working · Running the tests");
    expect(says("gone")).toContain("exited 1");
    expect(says("limit")).toContain("resets ");
    expect(says("clash")).toContain("⚠ s1 edits store.ts too");
    expect(says("clash")).toContain("PR #4 merged");
    expect(says("wrapped")).toContain("you: merge PR #9 · tests");
    expect(says("wrapped")).not.toContain("raw");
    expect(row("a chat")).toBeUndefined();
    await press(row("login"));
    expect(page.hash()).toBe("#/s/1");
  });

  it("watches it from its eye", async () => {
    await open({ sessions: [agent(1), agent(2, { board: 1 })] });
    await page.click("Watch s1");
    await page.click("Watch s2");
    expect(page.home.got("board").map((m) => [m.session, m.on])).toEqual([[1, true], [2, false]]);
  });

  /** A finger from one point to another, on the row. */
  const swipe = async (name: string, dx: number, dy = 0) => {
    const el = row(name);
    el.setPointerCapture = () => {};
    const at = (x: number, y: number) => ({ pointerId: 1, pointerType: "touch", clientX: x, clientY: y });
    fireEvent.pointerDown(el, at(200, 50));
    fireEvent.pointerMove(el, at(200 + dx / 2, 50 + dy / 2));
    fireEvent.pointerMove(el, at(200 + dx, 50 + dy));
    fireEvent.pointerUp(el, at(200 + dx, 50 + dy));
    fireEvent.click(el);
    await page.pass();
  };
  const close = () => screen.queryByRole("button", { name: /^(Close|Remove)$/ });

  it("slides open to its Close with a swipe, and back with a tap", async () => {
    await open({ size: "phone", sessions: [agent(1), agent(2)] });
    expect(close()).toBeNull();
    await swipe("s1", -80);
    expect(close()).toBeTruthy();
    // The swipe's own click opened nothing.
    expect(page.hash()).toBe("");
    await press(row("s1"));
    expect(close()).toBeNull();
    expect(page.hash()).toBe("");
    await swipe("s1", -80);
    await swipe("s2", -80);
    expect(screen.getAllByRole("button", { name: "Close" })).toHaveLength(1);
    await press(close()!);
    expect(page.home.got("kill")).toEqual([{ t: "kill", session: 2 }]);
  });

  it("stays shut for a scroll, or a swipe that stops short", async () => {
    await open({ size: "phone", sessions: [agent(1)] });
    await swipe("s1", -20);
    expect(close()).toBeNull();
    await swipe("s1", -10, 90);
    expect(close()).toBeNull();
  });

  it("removes one that ended, and closes a finished one with its close-out", async () => {
    await open({ size: "phone", sessions: [agent(1, { exited: 0 }), agent(2, { status: { state: "idle" }, work: { close: { kind: "clear" } } })] });
    await swipe("s1", -80);
    expect(close()!.textContent).toBe("Remove");
    await swipe("s2", -80);
    await press(close()!);
    expect(page.home.got("close_out")).toEqual([{ t: "close_out", session: 2, act: "close" }]);
  });
});

describe("a prompt", () => {
  const asks: Setup = { sessions: [agent(1)], queue: [waits(1)], ready: (p) => (p.home.answers.dump = { t: "text", text: PROMPT }) };

  it("is answered on its card", async () => {
    await open(asks);
    expect(count("Needs you")).toBe("1");
    expect(card("s1").textContent).toContain("rm -rf build");
    page.home.holding = true;
    await press(within(card("s1")).getByRole("button", { name: /No, and say why/ }));
    await page.pass(500);
    expect(page.home.typed(1)).toEqual(["\x1b[B", "\r"]);
    expect(within(card("s1")).getByRole<HTMLButtonElement>("button", { name: /Yes/ }).disabled).toBe(true);
    page.home.release();
    await page.pass();
    expect(page.toast()).toBe("No, and say why ✓");
  });

  it("shows a question in full", async () => {
    await open({ ...asks, queue: [waits(1, "needs_input", { status: { ask: "question", summary: "Which one of the…" } })], ready: (p) => (p.home.answers.dump = { t: "text", text: "☐ Pick\n\nWhich one of the two\nshould go first?\n\n❯ 1. Red\n  2. Blue" }) });
    expect(card("s1").querySelector(".asked")!.textContent).toBe("Which one of the two should go first?");
  });

  it("still opens when its screen can't be read", async () => {
    await open({ ...asks, ready: (p) => (p.home.answers.dump = new Error("gone")) });
    expect(within(card("s1")).queryByRole("button", { name: /Yes/ })).toBeNull();
    await press(within(card("s1")).getByRole("button", { name: "Open" }));
    expect(page.hash()).toBe("#/s/1");
  });

  it("on another host is answered there", async () => {
    await open({ box: true, sessions: [agent(1)], boxSessions: [agent(1)], ready: (p) => (p.box.answers.dump = { t: "text", text: PROMPT }) });
    await waiting([waits(1, "needs_input", { name: "far" })], [], page.box);
    expect(card("far").textContent).toContain("box");
    await press(within(card("far")).getByRole("button", { name: /Yes/ }));
    await page.pass(500);
    expect(page.box.typed(1)).toEqual(["\r"]);
    expect(page.home.typed(1)).toEqual([]);
    await press(card("far").querySelector<HTMLElement>(".card-head")!);
    expect(page.hash()).toBe("#/s/1@box");
  });
});

describe("several prompts at once", () => {
  const asks: Setup = { sessions: [1, 2, 3].map((n) => agent(n)), queue: [1, 2, 3].map((n) => waits(n)), ready: (p) => (p.home.answers.dump = (m) => ({ t: "text", text: m.session === 3 ? PROMPT.replace("Yes", "Yes, and don't ask again") : PROMPT })) };

  it("are allowed in one go, but for those you leave out", async () => {
    await open(asks);
    // The third's first choice grants more than this once.
    await page.click(/2 prompts waiting for a yes/);
    const boxes = screen.getAllByRole<HTMLInputElement>("checkbox");
    expect(boxes.map((b) => b.checked)).toEqual([true, true]);
    await press(boxes[0]);
    await page.click("Allow 1");
    await page.pass(500);
    expect([page.home.typed(1), page.home.typed(2), page.home.typed(3)]).toEqual([[], ["\r"], []]);
  });

  it("aren't sent when you cancel, or leave all out", async () => {
    await open(asks);
    await page.click(/2 prompts/);
    for (const b of screen.getAllByRole("checkbox")) await press(b);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Allow 0" }).disabled).toBe(true);
    await press(screen.getAllByRole("checkbox")[0]);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Allow 1" }).disabled).toBe(false);
    await page.click("Cancel");
    expect(screen.queryByRole("checkbox")).toBeNull();
    expect(page.home.got("input")).toEqual([]);
  });

  it("are each answered on their own host", async () => {
    await open({ ...asks, box: true, queue: [waits(1)], boxSessions: [agent(1)], ready: (p) => (asks.ready!(p), (p.box.answers.dump = { t: "text", text: PROMPT })) });
    await waiting([waits(1, "needs_input", { name: "far" })], [], page.box);
    await page.click(/2 prompts/);
    await page.click("Allow 2");
    await page.pass(1_000);
    expect([page.home.typed(1), page.box.typed(1)]).toEqual([["\r"], ["\r"]]);
    expect(page.toast()).toContain("2");
  });

  it("isn't offered for one alone", async () => {
    await open({ ...asks, queue: [waits(1)] });
    expect(screen.queryByRole("button", { name: /waiting for a yes/ })).toBeNull();
  });
});

describe("a session that's stuck or done", () => {
  it("offers its changes once its turn ended", async () => {
    await open({ sessions: [agent(1)], queue: [waits(1, "review_ready", { report: "tests pass", status: { summary: "Fixed login" } })] });
    expect(card("s1").textContent).toContain("Fixed login");
    expect(card("s1").textContent).toContain("tests pass");
    await press(within(card("s1")).getByRole("button", { name: "Review changes" }));
    expect(page.hash()).toBe("#/s/1/review");
  });

  it("offers the supervisor's step for a flagged PR, the other one, or neither", async () => {
    await open({ queue: [waits(1, "review_ready", { flag: flag() })], ready: (p) => (p.home.answers.take_step = { t: "step_taken", said: "Sent to its agent" }) });
    expect(card("s1").className).toContain("state-blocked");
    expect(card("s1").textContent).toContain("Supervisor: The tests failed");
    for (const name of ["Ask its agent to fix CI", "Rerun failed jobs", "Leave it"]) await page.click(name);
    expect(page.home.got("take_step").map((m) => m.action)).toEqual(["ci-fix", "rerun", "leave"]);
    expect(page.home.got("take_step")[0]).toMatchObject({ session: 1, seq: 8 });
    expect(page.toast()).toBe("Sent to its agent");
  });

  it("says when the supervisor is still working it out, or has nothing", async () => {
    await open({ queue: [waits(1, "blocked", { flag: flag({ step: null, working: true }) }), waits(2, "blocked", { flag: flag({ step: null }) })] });
    expect(card("s1").textContent).toContain("Working out what to offer…");
    expect(card("s2").querySelector(".step-why")).toBeNull();
  });

  it("shows both sides of a conflict between two agents", async () => {
    const conflict = { file: "store.ts", owner: 1, sides: [{ session: 1, name: "login", branch: "a", lines: "10-12", text: "let a" }, { session: 2, name: "logout", branch: "b", lines: "", text: "" }] };
    await open({ queue: [waits(1, "blocked", { flag: flag({ conflict, step: { action: "combine", why: "Same lines" } }) })] });
    expect([...document.querySelectorAll(".conflict-side")].map((s) => s.textContent)).toEqual(["#1 login · owner · 10-12let a", "#2 logout(removed, or not kept)"]);
    expect(screen.getByRole("button", { name: "Let both run" })).toBeTruthy();
  });
});

describe("a move only you can make", () => {
  it("is done in one tap where it can be", async () => {
    await open({
      moves: [move("ship", "ship #4", { to: "item", id: 40 }), move("accept", "accept #5", { to: "item", id: 50 }), move("approve", "approve the plan", { to: "doc", id: 6 })],
      ready: (p) => (p.home.answers.comment_doc = { t: "doc_comments", comments: [], to: "s1" }),
    });
    await page.click("Approve");
    expect(page.home.got("comment_doc")).toMatchObject([{ key: "6" }]);
    await page.click("Ship");
    await page.click("Accept");
    await page.pass(20_000);
    expect(page.home.sent.filter((m) => m.id === 40 || m.id === 50)).toHaveLength(2);
  });

  it("opens what it's about", async () => {
    const opened: string[] = [];
    await open({
      moves: [
        move("merge", "merge PR #1", { to: "pr", url: "https://x/pull/1" }),
        move("review", "review PR #2", { to: "pr", url: "https://x/pull/2" }),
        move("approve", "read the plan", { to: "doc", id: 6 }, { from: ["s1", "s2"], marks: ["⚠ CI red"] }),
        move("ship", "ship #4", { to: "item", id: 40 }),
        move("answer", "answer s1", { to: "session", id: 1 }),
        move("answer", "resume s2", { to: "resume", key: "1-1" }),
      ],
    });
    window.open = ((url: string) => void opened.push(url)) as never;
    expect(row("read the plan").textContent).toContain("2 sessions ⚠ CI red");
    const goes: string[] = [];
    for (const name of ["merge PR #1", "read the plan", "ship #4", "answer s1", "resume s2"]) {
      await press(row(name));
      goes.push(page.hash());
    }
    expect(goes).toEqual(["#/run", "#/memory/docs/6", "#/backlog/40", "#/s/1", "#/history"]);
    await press(row("review PR #2"));
    expect(opened).toEqual(["https://x/pull/2"]);
  });

  it("on another host opens the PR itself: the review run is home's", async () => {
    const opened: string[] = [];
    await open({ box: true });
    window.open = ((url: string) => void opened.push(url)) as never;
    await waiting([], [move("merge", "merge PR #1", { to: "pr", url: "https://x/pull/1" })], page.box);
    expect(row("merge PR #1").textContent).toContain("on box");
    await press(row("merge PR #1"));
    expect(opened).toEqual(["https://x/pull/1"]);
    expect(page.hash()).toBe("");
  });
});

describe("a record", () => {
  it("opens into the card that answers it", async () => {
    await open();
    await page.push(page.home, { t: "proposals", items: [decision] });
    expect(row("1 decision to review").getAttribute("aria-expanded")).toBe("false");
    await press(row("1 decision to review"));
    alert("Since Tuesday.");
    await page.click("Accept");
    expect(count("Needs you")).toBe("0");
    // Sent once its Undo is gone.
    expect(page.home.got("review")).toEqual([]);
    await page.pass(20_000);
    expect(page.home.got("review")).toMatchObject([{ id: 5, action: { a: "accept" } }]);
  });

  it("starts or leaves an item that's ready", async () => {
    const offer = { id: 3, project: "/r/api", item: 30, number: 12, title: "Login", agent: "codex", why: "nothing blocks it", made: NOON / 1000 };
    await open({ ready: (p) => (p.home.answers.answer_launch = { t: "text", text: "Left #12" }) });
    await page.push(page.home, { t: "items", items: [], launches: [offer] });
    // Drawn, but nothing is blocked on it (#687).
    expect(count("Needs you")).toBe("0");
    alert("Nothing needs you");
    await press(row("1 ready to start"));
    alert("#12 Login");
    await page.click("Leave");
    expect(page.toast()).toBe("Left #12");
    await page.click("Start");
    expect(page.home.got("answer_launch").map((m) => [m.id, m.launch])).toEqual([[3, false], [3, true]]);
  });

  it("shows what the quota holds, not counted, and starts it anyway (#306)", async () => {
    const held = { why: "the week's quota is at 100%", resets_at: NOON / 1000 + 3600 };
    const offer = { id: 3, project: "/r/api", item: 30, number: 12, title: "Login", agent: "claude", why: "next", made: NOON / 1000, held };
    const step = { action: "ci-fix", why: "The tests failed", alt: "rerun", held };
    await open({ queue: [waits(1, "blocked", { flag: flag({ step }) })], ready: (p) => (p.home.answers.take_step = { t: "step_taken", said: "Sent to its agent" }) });
    await page.push(page.home, { t: "items", items: [], launches: [offer] });
    expect(count("Needs you")).toBe("0");
    expect(screen.getByText(/^Held: the week's quota is at 100%, resets /)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Rerun failed jobs" })).toBeTruthy();
    await page.click("Ask its agent to fix CI anyway");
    expect(page.home.got("take_step")).toMatchObject([{ action: "ci-fix" }]);
    expect(row("1 held").textContent).toContain("held: the week's quota is at 100%, resets ");
    await press(row("1 held"));
    await page.click("Start anyway");
    expect(page.home.got("answer_launch")).toMatchObject([{ id: 3, launch: true }]);
  });

  it("that's several opens to their list, each with its card (#687)", async () => {
    await open();
    const third = { ...decision, id: 7, title: "Wide tabs", created: decision.created + 5 };
    await page.push(page.home, { t: "proposals", items: [third, decision, { ...decision, id: 6, title: "No semicolons", created: decision.created + 1 }] });
    expect(count("Needs you")).toBe("3");
    const batch = () => row("3 decisions to review") ?? row("2 decisions to review");
    expect(batch().textContent).toContain("Tabs, not spaces · No semicolons · Wide tabs");
    expect(row("No semicolons")).toBeUndefined();
    await press(batch());
    expect(batch().getAttribute("aria-expanded")).toBe("true");
    expect(screen.queryByRole("button", { name: "Accept" })).toBeNull();
    await press(row("No semicolons"));
    await page.click("Accept");
    expect(count("Needs you")).toBe("2");
    expect([row("Tabs, not spaces"), row("Wide tabs")].every(Boolean)).toBe(true);
    await press(batch());
    expect(row("Wide tabs")).toBeUndefined();
  });

  it("that's several is stepped through with the keys, and Esc closes it (#687)", async () => {
    await open({ size: "desktop" });
    await page.push(page.home, { t: "proposals", items: [decision, { ...decision, id: 6, title: "No semicolons", created: decision.created + 1 }] });
    await page.press("j{Enter}");
    expect(picked()).toBe("2 decisions to review");
    await page.press("j");
    expect(picked()).toBe("Tabs, not spaces");
    alert("Since Tuesday.");
    await page.press("j");
    expect(picked()).toBe("No semicolons");
    await page.press("j");
    expect(picked()).toBe("Start the orchestrator");
    await page.press("k");
    // Closed from inside with a click: the pick goes back to its row.
    await press(row("2 decisions to review"));
    expect(picked()).toBe("2 decisions to review");
    await page.press("{Enter}");
    expect(row("No semicolons")).toBeTruthy();
    await page.press("{Escape}");
    expect(row("No semicolons")).toBeUndefined();
    // Opened above the pick, it stays on its row.
    await page.press("jj");
    expect(picked()).toBe("Start the orchestrator");
    await press(row("2 decisions to review"));
    expect(picked()).toBe("Start the orchestrator");
  });

  it("frees a full disk, on the host that's low", async () => {
    await open({ box: true, ready: (p) => (p.box.answers.free_disk = { t: "text", text: "Freed 12 GB" }) });
    await page.push(page.box, { t: "disk", low: [{ path: "/home", free: 2e9, total: 1e12 }] });
    await press(row("Disk low"));
    alert("2.0 GB free of 1.0 TB /home");
    await page.click("Free space");
    expect(page.toast()).toBe("Freed 12 GB");
    expect(page.home.got("free_disk")).toEqual([]);
  });

  it("says what's wrong with the install, and hides it", async () => {
    await open({ box: true });
    const findings = [
      { title: "1 dead socket", lines: ["/s/Old.sock"], fixable: true, problem: true },
      { title: "web runs an older build", todo: "`valk web server off`, then on", problem: true },
    ];
    // Another host's install is its own.
    await page.push(page.box, { t: "doctor", findings });
    expect(page.text()).not.toContain("Install needs a look");
    await page.push(page.home, { t: "doctor", findings });
    await press(row("Install needs a look"));
    alert("/s/Old.sock");
    alert("valk doctor --fix puts it right");
    alert("valk web server off, then on");
    await page.click("Hide until there's more");
    expect(page.home.got("hide_findings")).toHaveLength(1);
    await page.push(page.home, { t: "doctor", findings: [] });
    expect(page.text()).not.toContain("Install needs a look");
  });

  it("says which agents wait for memory", async () => {
    await open();
    await page.push(page.home, { t: "memory", low: { available: 3e9, total: 32e9, hold: 8e9, reserved: 0, held: [{ what: "#12 Login", since_ms: NOON }] } });
    await press(row("Memory low"));
    alert("agents wait under 8.0 GB");
    alert("Close something to make room.");
    await press(row("Memory low"));
    expect(page.text()).not.toContain("Close something to make room.");
    // Only set aside for agents that just started: nothing to close (#724).
    await page.push(page.home, { t: "memory", low: { available: 15e9, total: 32e9, hold: 4e9, reserved: 12e9, held: [{ what: "#12 Login", since_ms: NOON }] } });
    await press(row("Starting shortly"));
    alert("These start shortly, once those have settled.");
    expect(page.text()).not.toContain("Memory low");
  });

  it("leads to the backlog for what agents filed, and to a failed run's report", async () => {
    await open();
    await page.push(page.home, { t: "items", items: [item(8, { project: "/r/api", status: "proposed", by: "claude", created: 5 })] });
    await page.push(page.home, { t: "reports", items: [report(2, { ok: false, waiting: true, why: "exited 1" })] });
    expect(count("Needs you")).toBe("2");
    expect(section("Reports")).toBeNull();
    await press(row("Failed job2"));
    expect(page.hash()).toBe("#/report/2");
    await press(row("1 item to accept · api"));
    expect(page.hash()).toMatch(/^#\/backlog/);
  });
});

describe("the reports", () => {
  it("are the unread ones, every host's, beside Needs you and never in its count", async () => {
    await open({ box: true });
    await page.push(page.home, { t: "reports", items: [report(1), report(2, { read: true }), report(3, { place: "personal" })] });
    await page.push(page.box, { t: "reports", items: [report(1, { job: "backup" })] });
    expect(count("Reports")).toBe("2");
    expect(count("Needs you")).toBe("0");
    await press([...section("Reports")!.querySelectorAll<HTMLElement>(".row")].find((r) => r.textContent!.includes("backup"))!);
    expect(page.hash()).toBe("#/report/1@box");
  });
});

describe("other hosts", () => {
  it("have their sessions after home's, tagged, while they're connected", async () => {
    await open({ box: true, sessions: [agent(1, { name: "here" })], boxSessions: [agent(1, { name: "there" })] });
    expect(count("Sessions")).toBe("2");
    await press(row("there"));
    expect(page.hash()).toBe("#/s/1@box");
    await page.drop(page.box, 4411);
    expect(count("Sessions")).toBe("1");
    await press(row("box: not paired on this device"));
    expect(page.hash()).toBe("#/settings/connections@box");
  });
});

describe("the keys", () => {
  // The page's Enter is for its j/k pick; on a button you tabbed to, it's the button's (#582).
  it("leave Enter to a button you tabbed to, until j or k moves the pick", async () => {
    const stop = trackInput();
    await open({
      sessions: [agent(1), agent(2)],
      ready: (p) => {
        p.home.answers.repos = { t: "repos", list: { repos: [{ path: "/r/web", label: "/r/web", added: false }], folders: [], hidden: [] } };
        p.home.answers.add_item = { t: "item", item: { id: 9 } };
      },
    });
    const { Composer } = await import("./Composer");
    await page.turn(<><Inbox /><Composer /></>);
    const tabTo = async (to: HTMLElement) => {
      for (let i = 0; i < 40 && document.activeElement !== to; i++) await page.press("{Tab}");
      expect(document.activeElement).toBe(to);
    };
    // A session's row, with nothing picked.
    await tabTo(row("s2"));
    await page.press("{Enter}");
    expect(page.hash()).toBe("#/s/2");
    // The pick moved since, so Enter is its again.
    location.hash = "";
    await page.press("j{Enter}");
    expect(page.hash()).toBe("#/new");
    // Beside the list.
    await page.fill(screen.getByRole("textbox"), "Dark mode for web");
    await tabTo(screen.getByRole("button", { name: /^File to backlog/ }));
    await page.press("{Enter}");
    expect(page.home.got("add_item")).toHaveLength(1);
    stop();
  });

  it("keep Enter for the pick after a click", async () => {
    const stop = trackInput();
    await open({ sessions: [agent(1), agent(2)] });
    await page.press("j");
    await press(row("s2"));
    expect(page.hash()).toBe("#/s/2");
    await page.press("{Enter}");
    expect(page.hash()).toBe("#/new");
    stop();
  });

  it("go through all of it in the order it's drawn, and Enter opens each", async () => {
    await open({
      box: true,
      sessions: [agent(1)],
      queue: [waits(1)],
      moves: [move("ship", "ship #4", { to: "item", id: 40 })],
      ready: (p) => (p.home.answers.supervisor_session = { t: "session", info: { id: 9 } }),
    });
    await page.drop(page.box, 4411);
    await page.push(page.home, { t: "proposals", items: [decision] });
    await page.push(page.home, { t: "items", items: [item(8, { project: "/r/api", status: "proposed", by: "claude", created: 5 })] });
    await page.push(page.home, { t: "reports", items: [report(1), report(2, { ok: false, waiting: true })] });
    const seen: [string | undefined, string][] = [];
    for (let i = 0; i < 10; i++) {
      location.hash = "";
      await page.press("j{Enter}");
      seen.push([picked(), page.hash()]);
    }
    expect(seen).toEqual([
      ["s1", "#/s/1"],
      ["ship #4", "#/backlog/40"],
      ["Failed job2", "#/report/2"],
      ["1 decision to review", ""],
      ["1 item to accept · api", expect.stringMatching(/^#\/backlog/)],
      ["box: not paired on this device", "#/settings/connections@box"],
      ["New session", "#/new"],
      ["Start the orchestrator", "#/s/9"],
      ["job1 · done", "#/report/1"],
      ["s1", "#/s/1"],
    ]);
    await page.press("k");
    expect(picked()).toBe("job1 · done");
    await page.press("{Escape}{Escape}");
    expect(picked()).toBeUndefined();
    expect(page.hash()).toBe("#/new");
  });

  it("review or watch the session they're on", async () => {
    await open({ size: "desktop", sessions: [agent(1, { supervisor: true })] });
    await page.press("rf");
    expect(page.hash()).toBe("");
    expect(page.home.got("board")).toEqual([]);
    await page.press("jr");
    expect(page.hash()).toBe("#/s/1/review");
    await page.press("f");
    expect(page.home.got("board")).toMatchObject([{ session: 1, on: true }]);
  });

  it.each([
    ["b", "#/backlog"],
    ["d", "#/memory"],
    ["a", "#/history"],
    ["h", "#/history"],
    ["s", "#/history/supervisor"],
    [",", "#/settings"],
    ["F", "#/work/watch"],
    ["/", "#/history/search"],
    ["n", "#/new"],
    ["O", "#/s/9"],
  ])("%s goes to %s", async (key, hash) => {
    await open({ ready: (p) => (p.home.answers.supervisor_session = { t: "session", info: { id: 9 } }) });
    await page.press(key);
    expect(page.hash()).toBe(hash);
  });

  it("give the composer the keyboard where it's beside the list", async () => {
    await open();
    const { Composer } = await import("./Composer");
    await page.turn(<><Inbox home /><Composer /></>);
    const box = screen.getByRole("textbox", { name: "What's next" });
    await page.press("n");
    expect(document.activeElement).toBe(box);
    await page.press("{Escape}/");
    expect(document.activeElement).toBe(box);
    expect(page.hash()).toBe("");
  });

  it("are the open session's while one is beside the list", async () => {
    await open({ sessions: [agent(1)] }, { beside: "1" });
    expect(row("s1").getAttribute("aria-current")).toBe("true");
    await page.press("b");
    expect(page.hash()).toBe("");
  });
});

describe("sessions an agent started", () => {
  const names = () => [...section("Sessions")!.querySelectorAll(".row-name")].map((r) => r.textContent);
  const slot = (name: string) => row(name).closest<HTMLElement>(".row-slot")!;
  const depth = (name: string) => slot(name).style.getPropertyValue("--depth");
  const team = [agent(1), agent(2), agent(3, { started_by: 1 }), agent(4, { started_by: 1 }), agent(5, { started_by: 3 }), agent(6, { started_by: 5 })];

  it("are under that agent's, stepped in, and say whose they are", async () => {
    await open({ sessions: team });
    expect(names()).toEqual(["s1", "s3", "s5", "s6", "s4", "s2"]);
    expect(["s1", "s3", "s5", "s6", "s2"].map(depth)).toEqual(["0", "1", "2", "2", "0"]);
    expect(row("s3").textContent).toContain("started by s1");
    expect(row("s2").textContent).not.toContain("started by");
    // The number is still what Alt+digit goes to.
    expect(row("s2").querySelector(".row-n")!.textContent).toBe("2");
    expect(count("Sessions")).toBe("6");
  });

  it("are another host's own, whatever home's ids are", async () => {
    await open({ box: true, sessions: [agent(1), agent(2)], boxSessions: [agent(1, { name: "b1" }), agent(3, { name: "b3", started_by: 1 })] });
    expect(names()).toEqual(["s1", "s2", "b1", "b3"]);
    expect(depth("b3")).toBe("1");
  });

  it("move among themselves from the keyboard, with what they started", async () => {
    await open({ sessions: team, ready: (p) => (p.home.answers.move = { t: "done" }) });
    await page.press("jjjj"); // New session, the orchestrator, s1, s3
    expect(picked()).toBe("s3");
    page.home.answers.list = { t: "sessions", sessions: [team[0], team[1], team[3], team[2], team[4], team[5]] };
    await page.press(">");
    expect(names()).toEqual(["s1", "s4", "s3", "s5", "s6", "s2"]);
    expect(picked()).toBe("s3");
    // Last there: it doesn't leave the group.
    await page.press(">");
    expect(names()).toEqual(["s1", "s4", "s3", "s5", "s6", "s2"]);
  });

  it("lift and move with the agent's when that's dragged", async () => {
    await open({ sessions: team, ready: (p) => (p.home.answers.move = { t: "done" }) });
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      const i = [...document.querySelectorAll(".row-slot")].indexOf(this);
      return { top: 200 + i * 50, bottom: 250 + i * 50, left: 0, right: 0, width: 0, height: 50 } as DOMRect;
    });
    Element.prototype.setPointerCapture = () => {};
    const at = (clientY: number) => ({ pointerId: 1, isPrimary: true, button: 0, clientY });
    const grip = slot("s1").querySelector(".row-grip")!;
    fireEvent.pointerDown(grip, at(225));
    expect(["s1", "s3", "s6"].every((n) => slot(n).className.includes("lifted"))).toBe(true);
    expect(slot("s2").className).not.toContain("lifted");
    fireEvent.pointerMove(grip, at(900));
    expect(slot("s2").className).toContain("drop-under");
    page.home.answers.list = { t: "sessions", sessions: [team[1], team[0], ...team.slice(2)] };
    fireEvent.pointerUp(grip, at(900));
    await page.pass();
    expect(names()).toEqual(["s2", "s1", "s3", "s5", "s6", "s4"]);
  });
});
