// @vitest-environment happy-dom
// Moving Home's sessions by hand (#638): dragging a row, and < and >.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { agent, closePage, fireEvent, openPage, type Page } from "../screen.testkit";

let page: Page;
beforeEach(() => void vi.spyOn(Element.prototype, "scrollIntoView").mockImplementation(() => {}));
afterEach(() => {
  closePage();
  vi.restoreAllMocks();
});
async function open({ box }: { box?: boolean } = {}) {
  page = await openPage({ size: "desktop", box });
  const lists = (sessions: object[]) => ({ t: "sessions", sessions });
  let mine = [agent(1), agent(2), agent(3)];
  page.home.answers.list = () => lists(mine);
  // The daemon moves it too, so what's read next has it there.
  page.home.answers.move = (m) => {
    const s = mine.find((x) => x.id === m.session)!;
    mine = mine.filter((x) => x !== s);
    mine.splice(m.to as number, 0, s);
    return { t: "done" };
  };
  if (box) page.box.answers.list = lists([agent(1, { name: "far" }), agent(2, { name: "farther" })]);
  await page.pass(20_000);
  const { Inbox } = await import("./Inbox");
  await page.show(<Inbox />);
}
const slots = () => [...document.querySelectorAll<HTMLElement>(".row-slot[data-session]")];
const order = () => slots().map((e) => e.dataset.session);
const slot = (key: string) => slots().find((e) => e.dataset.session === key)!;
const cursor = () => document.querySelector(".row-slot .picked, .row-slot.picked")?.closest<HTMLElement>(".row-slot")?.dataset.session ?? null;
const moved = () => page.home.got("move").map(({ session, to }) => [session, to]);

describe("the keys", () => {
  const to = async (key: string) => {
    for (let i = 0; i < 9 && cursor() !== key; i++) await page.press("j");
    expect(cursor()).toBe(key);
  };

  it("move the row, the cursor with it, to either end and no further", async () => {
    await open();
    expect(order()).toEqual(["1", "2", "3"]);
    await to("1");
    await page.press(">");
    expect(order()).toEqual(["2", "1", "3"]);
    expect(cursor()).toBe("1");
    await page.press(">");
    expect(order()).toEqual(["2", "3", "1"]);
    await page.press(">");
    expect(moved()).toEqual([[1, 1], [1, 2]]);
    await page.press("<");
    expect(order()).toEqual(["2", "1", "3"]);
  });

  it("say when the daemon wouldn't, and show its order", async () => {
    await open();
    page.home.answers.move = new Error("not yours");
    await to("1");
    await page.press(">");
    expect(page.toast()).toBe("Couldn't move it: not yours");
    expect(order()).toEqual(["1", "2", "3"]);
  });

  it("do nothing off the list", async () => {
    await open();
    await page.press("k<>");
    expect(moved()).toEqual([]);
  });

  it("move another machine's among its own", async () => {
    await open({ box: true });
    await to("1@box");
    await page.press("<");
    expect(page.box.got("move")).toEqual([]);
    await page.press(">");
    expect(page.box.got("move")).toMatchObject([{ session: 1, to: 1 }]);
    expect(moved()).toEqual([]);
  });
});

it("a row dragged by its grip goes where the line is", async () => {
  await open();
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    const i = slots().indexOf(this as HTMLElement);
    return { top: 200 + i * 50, bottom: 250 + i * 50, left: 0, right: 0, width: 0, height: 50 } as DOMRect;
  });
  Element.prototype.setPointerCapture = () => {};
  const grip = slot("3").querySelector("[class*=grip]")!;
  const at = (clientY: number) => ({ pointerId: 1, isPrimary: true, button: 0, clientY });
  fireEvent.pointerDown(grip, at(325));
  fireEvent.pointerMove(grip, at(210));
  expect(slot("1").className).toContain("drop-over");
  expect(slot("3").className).toContain("lifted");
  fireEvent.pointerUp(grip, at(210));
  await page.pass();
  expect(order()).toEqual(["3", "1", "2"]);
  expect(moved()).toEqual([[3, 0]]);
});
