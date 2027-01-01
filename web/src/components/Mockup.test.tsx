// @vitest-environment happy-dom
// A mockup waiting on you (#734), where its row in Needs you opens it: seen, then
// approved or sent back, and never one you weren't looking at.
import { act } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { StepProof, WorkStep } from "../proto";
import { closePage, NOON, openPage, screen, type Page } from "../screen.testkit";
import { item } from "../store.testkit";

const S = NOON / 1000;
const PNG = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
const image = (name: string, label = ""): StepProof => ({ is: "image", name, label });
const mock = (id: number, ...proof: StepProof[]): WorkStep => ({ id, kind: "mockup", by: "claude", at: S - 240, outcome: "done", proof });
const waits = (step: number, state = "waiting", more: object = {}) => ({
  steps: { count: step, stands: [{ kind: "mockup", state: "reported", step, at: S - 240, by: "claude" }], mockup: { step, at: S - 240, by: "claude", state } },
  ...more,
});

let page: Page;
const pictures = vi.fn();
const push = async (more: object, updated = S) => page.push(page.home, { t: "items", items: [item(9, { title: "Alerts", kind: "feature", status: "open", updated, ...more })] });
const steps = (list: WorkStep[], answers: object[] = []) => void (page.home.answers.item_steps = { t: "item_steps", steps: list, answers, moved: [] } as never);
async function open(list: WorkStep[], more: object) {
  vi.doMock("../lib/api", async (real) => ({ ...(await real<object>()), stepImage: pictures }));
  page = await openPage({ size: "phone" });
  steps(list);
  await page.pass(5_000);
  await push(more);
  const { ItemPage } = await import("./Backlog");
  await page.show(<ItemPage id={9} host="" edit={false} />);
  await page.pass();
}
const button = (name: string | RegExp) => screen.queryByRole<HTMLButtonElement>("button", { name });
const section = () => document.querySelector("[aria-label='Mockup to approve']");
const sent = () => page.home.got("answer_step");

afterEach(() => {
  closePage();
  vi.doUnmock("../lib/api");
  pictures.mockReset();
});

describe("a mockup to approve", () => {
  it("is approved once its pictures are seen, and the agent's news is said", async () => {
    let come = (_: string) => {};
    pictures.mockImplementation((_t: string, _i: number, name: string) => (name === "1-1.png" ? Promise.resolve(PNG) : new Promise<string>((done) => (come = done))));
    await open([mock(1, image("1-1.png", "desktop"), image("1-2.png", "phone"), { is: "link", url: "https://example.com/m" })], waits(1));
    expect(section()!.textContent).toContain("by claude · 4m agoThe screen waits for your answer.");
    expect(document.querySelector(".mockup-shots a")!.getAttribute("href")).toBe("https://example.com/m");
    expect(button("Approve mockup")!.disabled).toBe(true);
    await act(async () => come(PNG));
    await page.pass();
    expect(document.querySelectorAll(".mockup-shots img")).toHaveLength(2);
    expect(button("Approve mockup")!.disabled).toBe(false);
    expect(document.querySelector(".work-step")!.textContent).toContain("Mockupwaiting on you");
    page.home.answers.answer_step = { t: "item", item: item(9), note: "claude is being told." } as never;
    page.home.answers.answer_told = { t: "told", heard: false, note: "No agent is on it now." } as never;
    await page.click("Approve mockup");
    expect(sent()).toMatchObject([{ id: 9, step: 1, approved: true, comment: "" }]);
    expect(section()).toBeNull();
    expect(page.store.useApp.getState().toast?.text ?? document.body.textContent).toContain("Approved the mockup for #9. No agent is on it now.");
  });

  it("isn't approved unseen: a picture that won't load", async () => {
    pictures.mockRejectedValue(new Error("gone"));
    await open([mock(1, image("1-1.png"))], waits(1));
    expect(section()!.textContent).toContain("Couldn't load this picture");
    expect(button("Approve mockup")!.disabled).toBe(true);
    expect(button("Ask for changes")!.disabled).toBe(false);
  });

  it("goes back with what should change, kept while the card is closed", async () => {
    await open([mock(1, { is: "text", text: "a list, then a button" })], waits(1));
    await page.click("Ask for changes");
    expect(button("Send to claude")!.disabled).toBe(true);
    await page.fill(screen.getByRole("textbox", { name: "What should change" }), "Quiet hours first");
    const { ItemPage } = await import("./Backlog");
    await page.turn(<div />);
    expect(section()).toBeNull();
    await page.turn(<ItemPage id={9} host="" edit={false} />);
    await page.pass();
    page.home.answers.answer_step = new Error("there's a newer mockup");
    await page.click("Send to claude");
    expect(screen.getByRole<HTMLTextAreaElement>("textbox", { name: "What should change" }).value).toBe("Quiet hours first");
    page.home.answers.answer_step = { t: "item", item: item(9) } as never;
    await page.click("Send to claude");
    expect(sent().at(-1)).toMatchObject({ step: 1, approved: false, comment: "Quiet hours first" });
    expect(section()).toBeNull();
  });

  it("says a newer one took its place, and a tap meant for the last doesn't approve it", async () => {
    await open([mock(1, { is: "text", text: "old" })], waits(1));
    expect(button("Approve mockup")!.disabled).toBe(false);
    steps([mock(1, { is: "text", text: "old" }), mock(2, { is: "text", text: "new" })]);
    await push(waits(2), S + 1);
    await page.pass(50);
    expect(section()!.textContent).toContain("This is a newer mockup. claude replaced the one you were looking at, so nothing was approved.");
    expect([...document.querySelectorAll(".mockup-shots")].map((e) => e.textContent)).toEqual(["new", "old"]);
    expect(button("Approve mockup")!.disabled).toBe(true);
    await page.pass(1_100);
    await page.click("Approve mockup");
    expect(sent()).toMatchObject([{ step: 2, approved: true }]);
  });

  it("comes after the item, whose own buttons stay", async () => {
    await open([mock(1, { is: "text", text: "a list" })], waits(1, "waiting", { status: "proposed", by: "claude" }));
    expect(section()!.textContent).toContain("Accept the item first, then this.");
    expect(button("Approve mockup")).toBeNull();
    expect(button("Accept")).toBeTruthy();
  });

  it("isn't there once answered: its step says how, a tick for your yes only", async () => {
    await open([mock(1, { is: "text", text: "a list" })], { ...waits(1, "changes"), intent: { why: "w", by: "human", at: S } });
    steps([mock(1, { is: "text", text: "a list" })], [{ step: 1, approved: false, comment: "bigger", at: S }]);
    await push({ ...waits(1, "changes"), intent: { why: "w", by: "human", at: S } }, S + 1);
    await page.pass();
    expect(section()).toBeNull();
    expect(document.querySelector(".work-step")!.textContent).toBe("·Mockupchanges wantedclaude · 4m agoyou: bigger");
    steps([mock(1, { is: "text", text: "a list" })], [{ step: 1, approved: true, comment: "", at: S }]);
    await push({ ...waits(1, "approved"), intent: { why: "w", by: "human", at: S } }, S + 2);
    await page.pass();
    expect(document.querySelector(".work-step")!.textContent).toBe("✓Mockupapproved by youclaude · 4m ago");
  });
});
