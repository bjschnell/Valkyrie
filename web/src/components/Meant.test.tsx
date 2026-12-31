// @vitest-environment happy-dom
// "Is this what you meant?" (#747), on the item its row in Needs you opens.
import { afterEach, expect, it } from "vitest";
import { closePage, NOON, openPage, screen, type Page } from "../screen.testkit";
import { item } from "../store.testkit";

const S = NOON / 1000;
let page: Page;
const shipped = (meant: object, more: object = {}) =>
  item(9, { title: "Spending", kind: "feature", status: "shipped", updated: S - 7200, intent: { why: "see where the money goes" }, meant, ...more } as never);
async function open(...items: ReturnType<typeof item>[]) {
  page = await openPage({ size: "phone" });
  await page.pass(5_000);
  await page.push(page.home, { t: "items", items });
  const { ItemPage } = await import("./Backlog");
  await page.show(<ItemPage id={9} host="" edit={false} />);
  await page.pass();
}
const section = () => document.querySelector("[aria-label='Is this what you meant?']");
const sent = () => page.home.got("change_item");

afterEach(closePage);

it("asks over the intent, and a no sends your words as they are", async () => {
  await open(shipped({ asked: S - 7200 }));
  expect(section()!.textContent).toContain("merged 2h ago");
  expect(section()!.compareDocumentPosition(document.querySelector("[aria-label='Intent']")!)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  await page.click("No");
  const file = () => screen.getByRole<HTMLButtonElement>("button", { name: "File it" });
  expect(file().disabled).toBe(true);
  const box = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: "What's different from what you meant" });
  await page.fill(box(), "The total is off.\n\nBy  a lot.");
  page.home.answers.change_item = new Error("not now");
  await page.click("File it");
  expect(box().value).toBe("The total is off.\n\nBy  a lot.");
  page.home.answers.change_item = { t: "item", item: shipped({ asked: 1, answer: "no", item: 10 }), note: "filed as #10 The total is off." } as never;
  await page.click("File it");
  expect(sent().at(-1)).toMatchObject({ id: 9, change: { do: "meant", answer: "no", words: "The total is off.\n\nBy  a lot." } });
});

it("takes a yes or a dismissal in one tap", async () => {
  await open(shipped({ asked: S - 7200 }));
  page.home.answers.change_item = { t: "item", item: shipped({}) } as never;
  await page.click("Yes");
  await page.click("Dismiss");
  expect(sent().map((m) => (m as unknown as { change: object }).change)).toEqual([
    { do: "meant", answer: "yes" },
    { do: "meant", answer: "dismissed" },
  ]);
});

it("links what a no filed, both ways, and asks nothing while it's not in main", async () => {
  await open(shipped({ asked: 1, answer: "no", item: 10 }), item(10, { title: "The total is off", not_meant: 9 } as never));
  expect(section()).toBeNull();
  expect(document.body.textContent).toContain("You said this isn't what you meant · filed as #10 The total is off");
  const { ItemPage } = await import("./Backlog");
  await page.turn(<ItemPage id={10} host="" edit={false} />);
  expect(document.body.textContent).toContain("You said this of #9 Spending: it wasn't what you meant.");
  await page.push(page.home, { t: "items", items: [shipped({})] });
  await page.turn(<ItemPage id={9} host="" edit={false} />);
  expect(section()).toBeNull();
});
