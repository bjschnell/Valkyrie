// @vitest-environment happy-dom
// The supervisor's page, the ways to the orchestrator, and a feature's choices:
// who builds a piece, and whether a second agent reviews it.
import { afterEach, describe, expect, it } from "vitest";
import { agent, closePage, NOON, openPage, screen, type Page } from "../screen.testkit";
import { item } from "../store.testkit";

let page: Page;
const button = (name: string | RegExp) => screen.getByRole<HTMLButtonElement>("button", { name });
const pr = (n: number, more: object = {}) => ({ url: `#pr${n}`, project: "/r/api", state: "green", detail: `PR #${n}: ready`, read_at: NOON / 1000, branch: `b${n}`, ...more });

afterEach(closePage);

describe("the supervisor", () => {
  const watch = (prs: object[] = [], more: object = {}) => ({ t: "supervisor_watch", prs, polled_at: NOON / 1000 - 60, next_at: NOON / 1000 + 180, on: true, ...more });
  const open = async (answer: object | Error = watch(), on = true) => {
    page = await openPage();
    page.home.answers.supervisor_watch = answer;
    page.home.answers.supervisor_log = { t: "supervisor_log", entries: [], on };
    await page.pass(5_000);
    await page.push(page.home, { t: "items", items: [item(40, { number: 4 })] });
    const { SupervisorView } = await import("./Supervisor");
    await page.show(<SupervisorView />);
  };
  const asked = () => page.home.got("supervisor_watch").length;

  it("lists the pull requests it watches, in the order to merge them", async () => {
    await open(watch([pr(1, { order: 1, item: 40, merge_note: "before #2" }), pr(2, { state: "unknown" }), pr(3, { state: "conflicting" })]));
    expect(screen.getAllByRole("listitem").map((e) => e.textContent)).toEqual(["1.greenPR #1: readybefore #2#4 · api", "unreadPR #2: readyb2 · api", "conflictingPR #3: readyb3 · api"]);
    expect(screen.getByRole("link", { name: "PR #1: ready" }).getAttribute("href")).toBe("#pr1");
    expect(page.text()).toMatch(/3 PRs · read 1m ago · next in \dm/);
  });

  it("reads them again every 15 seconds, and when you answer it", async () => {
    await open();
    const before = asked();
    await page.pass(15_000);
    expect(asked()).toBe(before + 1);
    await page.push(page.home, { t: "items", items: [], launches: [{ project: "/r/api", id: 1, number: 1, title: "x" }] });
    expect(asked()).toBe(before + 2);
  });

  it("says where each one's review and checks are, and leaves out other people's", async () => {
    const checks = { done: 5, total: 8, started_at: NOON / 1000 - 180 };
    await open(watch([pr(1, { checks, approval: { state: "waiting", from: ["ann"] } }), pr(2, { theirs: true })]));
    expect(screen.getAllByRole("listitem").map((e) => e.textContent)).toEqual([expect.stringMatching(/waiting for review from ann · 5 of 8 checks done, started 3m ago/)]);
    expect(page.text()).toContain("1 PR · read");
    expect(page.home.got("supervisor_watch").some((m) => "fresh" in m && m.fresh)).toBe(true);
  });

  it("says when there's none, and when it's off", async () => {
    await open();
    expect(page.text()).toContain("No open pull request of yours");
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("History");
    expect(document.querySelector(".title-sub")).toBeNull();
    await page.click("Open the backlog");
    expect(page.hash()).toBe("#/backlog");
    closePage();
    await open(watch([], { on: false }), false);
    expect(page.text()).toContain("off: valk supervise on");
    expect(page.text()).not.toContain("No open pull request");
    expect(button("Orchestrator").disabled).toBe(true);
  });

  it("says why it couldn't read them, and tries again", async () => {
    await open(new Error("no gh"));
    expect(screen.getByRole("alert").textContent).toContain("no gh");
    page.home.answers.supervisor_watch = watch([pr(1)]);
    await page.click("Retry");
    expect(screen.getAllByRole("listitem")).toHaveLength(1);
  });

  it("opens the orchestrator with c, or goes back", async () => {
    await open();
    page.home.answers.supervisor_session = { t: "session", info: { id: 9 } };
    await page.press("c");
    expect(page.hash()).toBe("#/s/9");
    for (const leave of [() => page.press("q"), () => page.press("{Escape}"), () => page.click("Back")]) {
      location.hash = "#/history/supervisor";
      await leave();
      expect(page.hash()).toBe("#/");
    }
  });
});

describe("the orchestrator", () => {
  it("is started from its row, or opened when one runs", async () => {
    page = await openPage();
    await page.pass(5_000);
    page.store.useApp.setState({ boot: 1, sessions: [] });
    const { OrchestratorRow } = await import("./Orchestrator");
    await page.show(<OrchestratorRow picked keyed />);
    expect(page.text()).toContain("Start the orchestrator");
    expect(document.querySelector("kbd")!.textContent).toBe("O");
    page.home.answers.supervisor_session = new Error("no claude");
    page.home.holding = true;
    await page.click(/orchestrator/);
    expect(button(/Opening…/).disabled).toBe(true);
    page.home.release();
    await page.pass();
    expect(page.toast()).toBe("Orchestrator: no claude");
    page.store.useApp.setState({ sessions: [agent(3, { supervisor: true })] as never });
    await page.pass();
    expect(page.text()).toContain("Open the orchestrator");
    page.store.useApp.setState({ sessions: [agent(3, { supervisor: true, exited: { code: 0 } })] as never });
    await page.pass();
    expect(page.text()).toContain("Start the orchestrator");
  });
});

describe("who builds a piece", () => {
  const open = async (more: object = {}) => {
    page = await openPage();
    await page.pass(5_000);
    const { Whose } = await import("./Whose");
    await page.show(<Whose item={item(4, { number: 4, parent: 1, ...more }) as never} />);
  };
  const on = () => screen.getAllByRole("radio").find((r) => r.getAttribute("aria-checked") === "true")!.textContent;

  it("is said at once, and once", async () => {
    await open();
    expect(on()).toBe("Feature orchestrator");
    await page.click("Feature orchestrator", "radio");
    expect(page.home.got("change_item")).toEqual([]);
    page.home.holding = true;
    await page.click("Me", "radio");
    expect(screen.getAllByRole<HTMLButtonElement>("radio").map((b) => b.disabled)).toEqual([true, true]);
    page.home.release();
    await page.pass();
    expect(page.home.got("change_item")).toEqual([expect.objectContaining({ id: 4, change: { do: "mine", on: true } })]);
    expect(screen.getAllByRole<HTMLButtonElement>("radio")[0].disabled).toBe(false);
  });

  it("is yours when you kept it, and isn't asked of a finished one or one of no feature", async () => {
    await open({ mine: true });
    expect(on()).toBe("Me");
    for (const more of [{ status: "shipped" }, { status: "dropped" }, { parent: null }]) {
      closePage();
      await open(more);
      expect(screen.queryByRole("radiogroup")).toBeNull();
    }
  });
});

describe("a feature's reviews", () => {
  const open = async (more: object = {}, setting: object | Error = { t: "text", text: "on" }, piece: object = { parent: 1 }) => {
    page = await openPage();
    page.home.answers.piece_reviews = setting;
    await page.pass(5_000);
    const items = [item(1, { number: 1, ...more }), item(2, { number: 2, ...piece })];
    await page.push(page.home, { t: "items", items });
    const { FeatureReviews } = await import("./Reviews");
    await page.show(<FeatureReviews item={items[0] as never} />);
  };
  const box = () => screen.queryByRole<HTMLInputElement>("checkbox");

  it("follow the daemon's setting until the feature says", async () => {
    await open();
    expect(box()!.checked).toBe(true);
    closePage();
    await open({ reviews: false });
    expect(box()!.checked).toBe(false);
    expect(page.home.got("piece_reviews")).toEqual([]);
  });

  it("change with a tap, or go back when refused", async () => {
    await open({ reviews: false });
    page.home.holding = true;
    await page.user.click(box()!);
    await page.pass();
    expect([box()!.checked, box()!.disabled]).toEqual([true, true]);
    page.home.answers.change_item = new Error("agents can't");
    page.home.release();
    await page.pass();
    expect(page.home.got("change_item").at(-1)).toMatchObject({ id: 1, change: { do: "reviews", on: true } });
    expect(page.toast()).toBe("agents can't");
    expect([box()!.checked, box()!.disabled]).toEqual([false, false]);
  });

  it("can't be changed before they're known, and aren't asked with no piece left", async () => {
    await open({}, new Error("old daemon"));
    expect(box()!.disabled).toBe(true);
    closePage();
    await open({}, undefined, { parent: 1, status: "shipped" });
    expect(box()).toBeNull();
  });
});
