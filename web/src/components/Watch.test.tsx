// @vitest-environment happy-dom
// Watch: up to four sessions' conversations side by side, on any machine.
import { afterEach, describe, expect, it } from "vitest";
import { agent, closePage, openPage, pickWord, screen, within, type Page } from "../screen.testkit";

let page: Page;
const PROMPT = "Do you want to run it?\n\n❯ 1. Yes\n  2. No\n\nEsc to cancel";
const on = (id: number, board = id, more: object = {}) => agent(id, { board, ...more });
async function open({ home = [], box }: { home?: object[]; box?: object[] } = {}) {
  page = await openPage({ box: !!box });
  page.home.answers.list = { t: "sessions", sessions: home };
  if (box) page.box.answers.list = { t: "sessions", sessions: box };
  await page.pass(5_000);
  location.hash = "#/work/watch";
  const { Watch } = await import("./Watch");
  await page.show(<Watch />);
}
const tiles = () => [...document.querySelectorAll<HTMLElement>(".tile")];
const tile = (name: string) => screen.getByRole("region", { name });
const picked = () => tiles().find((t) => t.getAttribute("aria-current"))?.getAttribute("aria-label");
const follows = (d = page.home) => d.got("follow_board").map((m) => m.sessions);
const waits = async (id: number, d = page.home) => {
  d.answers.dump = { t: "text", text: PROMPT };
  await page.push(d, { t: "queue", items: [{ session: id, name: `s${id}`, status: agent(id, { status: { state: "needs_input" } }).status }] });
};

afterEach(closePage);

describe("with nothing watched", () => {
  it("says how, and goes back", async () => {
    await open({ home: [agent(1)] });
    expect(page.text()).toContain("Not watching anything");
    await page.press("jf/{Enter}1");
    expect(page.home.got("board")).toEqual([]);
    await page.click("Back to Home");
    expect(page.hash()).toBe("#/");
  });
});

describe("the tiles", () => {
  it("show each session in the order it went on, with what it's doing", async () => {
    await open({ home: [on(1, 2), on(2, 1, { report: "tests 3/9", status: { summary: "running the tests" } }), agent(3), on(4, 3, { exited: { code: 0 } })] });
    expect(tiles().map((t) => t.getAttribute("aria-label"))).toEqual(["s2", "s1", "s4"]);
    expect(page.text()).toContain("3 of 4 · live");
    expect(tile("s2").textContent).toContain("running the tests · tests 3/9");
    expect(tile("s2").textContent).toContain("working");
    // One that ended can't be written to.
    expect(within(tile("s4")).queryByRole("textbox")).toBeNull();
    expect(tile("s1").querySelector(".tile-said")).toBeNull();
  });

  it("are followed while they show, and let go after", async () => {
    await open({ home: [on(1), on(2)] });
    expect(follows()).toEqual([[1, 2]]);
    page.home.answers.list = { t: "sessions", sessions: [on(1)] };
    await page.click("Stop watching s2");
    expect(page.home.got("board").at(-1)).toMatchObject({ session: 2, on: false });
    expect(page.toast()).toBe("Stopped watching s2");
    expect(follows().at(-1)).toEqual([1]);
    await page.turn(<p />);
    expect(follows().at(-1)).toEqual([]);
  });

  it("answer a prompt with a tap, once", async () => {
    await open({ home: [on(1), on(2)] });
    await waits(2);
    page.home.holding = true;
    await page.user.click(within(tile("s2")).getByRole("button", { name: /Yes/ }));
    await page.pass();
    const buttons = within(tile("s2")).getAllByRole<HTMLButtonElement>("button", { name: /Yes|No/ });
    expect(buttons.map((b) => b.disabled)).toEqual([true, true]);
    expect(buttons.map((b) => b.className.includes("sent"))).toEqual([true, false]);
    expect(within(tile("s1")).queryByRole("button", { name: /Yes/ })).toBeNull();
  });

  it("leave the Enter that picks an input method's word to the keyboard (#680)", async () => {
    await open({ home: [on(1)] });
    const box = screen.getByRole<HTMLInputElement>("textbox", { name: "Write to s1" });
    await page.fill(box, "ログイン");
    pickWord(box);
    await page.pass();
    expect(box.value).toBe("ログイン");
    expect(page.home.typed(1)).toEqual([]);
  });

  it("take a line for the agent", async () => {
    await open({ home: [on(1)] });
    const box = screen.getByRole<HTMLInputElement>("textbox", { name: "Write to s1" });
    await page.fill(box, "  ");
    await page.press("{Enter}");
    expect(box.value).toBe("  ");
    await page.fill(box, "try again");
    await waits(1);
    await page.press("2");
    expect(page.home.typed(1)).toEqual([]);
    await page.fill(box, "try again");
    await page.press("{Enter}");
    expect(page.home.typed(1)).toContain("try again");
    expect(box.value).toBe("");
  });

  it("open their session by name", async () => {
    await open({ home: [on(1)] });
    await page.click("s1");
    expect(page.hash()).toBe("#/s/1");
  });
});

describe("its keys", () => {
  it("move between tiles, round the end, and act on the one picked", async () => {
    await open({ home: [on(1), on(2)] });
    expect(picked()).toBe("s1");
    await page.press("j");
    expect(picked()).toBe("s2");
    await page.press("jk");
    expect(picked()).toBe("s2");
    await waits(2);
    await page.press("3");
    expect(page.home.typed(2)).toEqual([]);
    await page.press("2");
    await page.pass(200);
    expect(page.home.typed(2)).toEqual(["\x1b[B", "\r"]);
    await page.press("/");
    expect(document.activeElement).toBe(within(tile("s2")).getByRole("textbox"));
    await page.press("1");
    expect(page.home.typed(2)).toEqual(["\x1b[B", "\r"]);
    await page.press("{Escape}{Enter}");
    expect(page.hash()).toBe("#/s/2");
    await page.press("f");
    expect(page.home.got("board").at(-1)).toMatchObject({ session: 2, on: false });
    await page.press("q");
    expect(page.hash()).toBe("#/");
  });

  it("follow a tap", async () => {
    await open({ home: [on(1), on(2)] });
    await page.user.pointer({ keys: "[MouseLeft]", target: tile("s2") });
    await page.pass();
    expect(picked()).toBe("s2");
  });
});

describe("other machines'", () => {
  const FIVE = { home: [on(1, 1), on(2, 2), on(3, 6, { exited: { code: 1 } })], box: [on(1, 3), on(2, 4), on(3, 5)] };

  it("sit among them, and act there", async () => {
    await open({ home: [on(1, 2)], box: [on(1, 1, { name: "far" })] });
    expect(tiles().map((t) => t.getAttribute("aria-label"))).toEqual(["far", "s1"]);
    expect(tile("far").textContent).toContain("box");
    expect([follows(), follows(page.box)]).toEqual([[[1]], [[1]]]);
    await waits(1, page.box);
    expect(within(tile("s1")).queryByRole("button", { name: /Yes/ })).toBeNull();
    await page.press("1");
    await page.pass(200);
    expect([page.home.typed(1), page.box.typed(1)]).toEqual([[], ["\r"]]);
    await page.press("{Enter}");
    expect(page.hash()).toBe("#/s/1@box");
    await page.push(page.box, { t: "queue", items: [] });
    expect(within(tile("far")).queryByRole("button", { name: /Yes/ })).toBeNull();
    await page.click("Stop watching far");
    expect(page.box.got("board").at(-1)).toMatchObject({ session: 1, on: false });
    expect(page.home.got("board")).toEqual([]);
  });

  it("past four are a line that opens to the rest", async () => {
    await open(FIVE);
    expect(tiles()).toHaveLength(4);
    const more = screen.getByRole("button", { name: /2 more watched/ });
    await page.click(/2 more watched/);
    expect(more.getAttribute("aria-expanded")).toBe("true");
    const list = within(screen.getByRole("list"));
    expect(list.getAllByRole("listitem").map((e) => e.textContent)).toEqual(["s3boxworkingStop watching", "s3homeexitedStop watching"]);
    const names = list.getAllByRole("button", { name: "s3" });
    names[0].focus();
    await page.press("jj");
    expect(document.activeElement).toBe(names[1]);
    await page.press("k{ArrowUp}{ArrowDown}x");
    expect(document.activeElement).toBe(names[1]);
    // Its own keys, not the tiles'.
    expect(picked()).toBe("s1");
    await page.user.click(list.getAllByRole("button", { name: "Stop watching" })[0]);
    await page.pass();
    expect(page.box.got("board").at(-1)).toMatchObject({ session: 3, on: false });
    await page.user.click(names[0]);
    expect(page.hash()).toBe("#/s/3@box");
    await page.press("{Escape}");
    expect(screen.queryByRole("list")).toBeNull();
    expect(page.hash()).toBe("#/s/3@box");
  });

  it("are answered there with a tap", async () => {
    await open({ home: [on(1, 2)], box: [on(1, 1, { name: "far" })] });
    await waits(1, page.box);
    await page.user.click(within(tile("far")).getByRole("button", { name: /No/ }));
    await page.pass(200);
    expect([page.home.typed(1), page.box.typed(1)]).toEqual([[], ["\x1b[B", "\r"]]);
  });

  it("go when their machine does", async () => {
    await open({ home: [on(1)], box: [on(2)] });
    expect(tiles()).toHaveLength(2);
    await page.drop(page.box);
    expect(tiles()).toHaveLength(1);
  });
});
