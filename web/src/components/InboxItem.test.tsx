// @vitest-environment happy-dom
// Home's rows say what each agent is on, and how far it is (#751).
import { afterEach, describe, expect, it } from "vitest";
import { agent, closePage, NOON, openPage, type Page } from "../screen.testkit";
import { item } from "../store.testkit";

const on = (id: number, session: number, more: object = {}) =>
  item(id, { number: id, title: `item ${id}`, kind: "feature", project: "/r/shop", created: 1, updated: NOON / 1000 - 60, boot: 1, body: "", sessions: [session], ...more });

let page: Page;
const show = async (sessions: object[], items: object[]) => {
  page = await openPage({ size: "desktop" });
  page.home.answers.list = { t: "sessions", sessions };
  await page.pass(5_000);
  await page.push(page.home, { t: "items", items });
  page.store.useApp.setState({ boot: 1 });
  const { Inbox } = await import("./Inbox");
  await page.show(<Inbox />);
};
afterEach(closePage);

const row = (id: number) => document.querySelector<HTMLElement>(`.row-slot[data-session="${id}"] .row`)!;
/** What `el` says, without what `skip` picks. */
const without = (id: number, skip: string) => {
  const el = row(id).querySelector(".row-sub")!.cloneNode(true) as HTMLElement;
  el.querySelectorAll(skip).forEach((e) => e.remove());
  return el.textContent!.replace(/\s+/g, " ").trim();
};
const seen = (id: number) => without(id, ".sr-only");
const heard = (id: number) => without(id, "[aria-hidden]");
const bar = (id: number) => [...row(id).querySelectorAll(".row-stage > span")].map((e) => (e.className === "on" ? "▪" : "▫")).join("");
const ASKS = { status: { state: "review_ready" }, stand: "needs_you", work: { stage: "planning", you: ["approve the plan"], line: "you: approve the plan" } };

describe("a row on an item", () => {
  it("shows its number and stage, in words only when its agent said nothing", async () => {
    await show([agent(1), agent(2, ASKS), agent(3, { report: "tests 4/9" })], [on(5, 1), on(6, 2), on(7, 3)]);
    expect([bar(1), seen(1)]).toEqual(["▪▪▫▫", "#5 · In progress"]);
    expect([bar(2), seen(2)]).toEqual(["▪▫▫▫", "#6 · you: approve the plan"]);
    expect([bar(3), seen(3)]).toEqual(["▪▪▫▫", "#7 · tests 4/9"]);
  });

  it("names the repository when the rows are from several", async () => {
    await show([agent(1), agent(2)], [on(5, 1), on(6, 2, { project: "/r/api" })]);
    expect([seen(1), seen(2)]).toEqual(["shop#5 · In progress", "api#6 · In progress"]);
  });

  it("says the stage once to a screen reader, with the agent and its state", async () => {
    await show([agent(1), agent(2, ASKS)], [on(5, 1), on(6, 2)]);
    expect(heard(1)).toBe("claude · #5 · In progress, stage 2 of 4");
    expect(heard(2)).toBe("claude · #6 · Design, stage 1 of 4 · you: approve the plan");
    expect(row(2).querySelector(".state-icon")!.getAttribute("aria-label")).toBe("needs you");
  });

  it("is yellow when a finished turn asks for your OK", async () => {
    await show([agent(1), agent(2, ASKS)], [on(5, 1), on(6, 2)]);
    expect(row(1).querySelector(".row-name")!.className).toContain("state-text-plain");
    expect(row(2).querySelector(".row-name")!.className).toContain("state-text-needs_input");
  });

  it("has no bar when it drives a feature", async () => {
    await show([agent(1), agent(2)], [on(5, 1), on(6, 2, { parent: 5 })]);
    expect([bar(1), seen(1), heard(1)]).toEqual(["", "#5", "claude · #5"]);
    expect(bar(2)).toBe("▪▪▫▫");
  });
});

it("a row on no item, or that ended, stays as it was", async () => {
  await show([agent(1), agent(2, { exited: 0 })], [on(6, 2)]);
  expect([bar(1), seen(1)]).toEqual(["", "claude · working"]);
  expect([bar(2), seen(2)]).toEqual(["", "claude · exited 0"]);
});

it("Watch's empty page says where the eye is", async () => {
  await show([agent(1)], []);
  const { Watch } = await import("./Watch");
  await page.turn(<Watch />);
  expect(page.text()).toContain("Press the eye on a session's row on Home");
});
