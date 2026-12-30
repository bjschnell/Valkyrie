// @vitest-environment happy-dom
// The steps on an item's card (#733): what was recorded, what shows it, what wasn't.
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ItemSteps, StepProof, WorkStep } from "../proto";
import { closePage, NOON, openPage, screen, type Page } from "../screen.testkit";
import { item } from "../store.testkit";

const S = NOON / 1000;
const run = (exit: number, output = "out"): StepProof => ({ is: "run", command: "cargo test tabs", exit, output, ms: 41_000 });
const step = (id: number, kind: WorkStep["kind"], more: Partial<WorkStep> = {}): WorkStep => ({ id, kind, by: "claude", at: S - 180, outcome: "done", ...more });
const stands = (kind: string, state: string, of: number) => ({ kind, state, step: of, at: S - 180, by: "claude" });

let page: Page;
const pictures = vi.fn();
async function open(steps: object | undefined, got: { steps: WorkStep[]; answers?: object[]; moved?: number[] } | Error, more: object = {}) {
  vi.doMock("../lib/api", async (real) => ({ ...(await real<object>()), stepImage: pictures }));
  page = await openPage({ size: "wide" });
  page.home.answers.item_steps = got instanceof Error ? got : ({ t: "item_steps", answers: [], moved: [], ...got } as never);
  await page.pass(5_000);
  const { WorkSteps } = await import("./WorkSteps");
  const it_ = { ...item(1, { kind: "bug", status: "open", sessions: [7], ...more }), steps: steps as ItemSteps | undefined };
  await page.show(<WorkSteps item={it_ as never} host="" />);
  await page.pass();
}
const rows = () => [...document.querySelectorAll(".work-step")].map((e) => e.textContent);
const ticks = () => document.querySelectorAll(".work-step-mark.passed").length;

afterEach(() => {
  closePage();
  vi.doUnmock("../lib/api");
  pictures.mockReset();
});

describe("an item's steps", () => {
  it("are what was recorded and what wasn't, with a tick only for valk's own run", async () => {
    await open(
      { count: 3, stands: [stands("failing-test", "passed", 1), stands("tests", "reported", 2)] },
      { steps: [step(1, "failing-test", { proof: [run(101)], commit: "41c9e02aaaa" }), step(2, "tests", { proof: [{ is: "text", text: "212 passed" }] })], moved: [1], answers: [{ step: 1, approved: false, comment: "add a case", at: S }] },
    );
    expect(rows()).toEqual([
      "○Reproducenot reported",
      "✓Failing testfailed, as it shouldclaude · 3m ago · at 41c9e02 · the branch has moved since· not seen passing yetyou: changes wanted: add a case",
      "·Testsreportedclaude · 3m ago",
    ]);
    expect(ticks()).toBe(1);
    // Nothing to open on what nobody reported.
    expect(screen.getAllByRole("button")).toHaveLength(2);
  });

  it("show the test that failed with the same command passing since (#735)", async () => {
    await open(
      { count: 2, stands: [stands("failing-test", "passed", 1)] },
      { steps: [step(1, "failing-test", { proof: [run(101, "one failed")] }), step(2, "failing-test", { proof: [run(0, "6 passed")], commit: "9d03fa1bbbb" })] },
    );
    expect(rows()[1]).toContain("failed, as it should");
    expect(rows()[1]).toContain("✓ then passed, same command · claude · 3m ago · at 9d03fa1");
    expect(ticks()).toBe(2);
    await page.user.click(screen.getByRole("button", { name: /Failing test/ }));
    expect([...document.querySelectorAll("pre")].map((p) => p.textContent)).toEqual(["one failed", "6 passed"]);
    expect(document.body.textContent).not.toContain("shows no bug");
  });

  it("open to the command, its output and every earlier record", async () => {
    await open(
      { count: 2, stands: [stands("tests", "passed", 2)] },
      { steps: [step(1, "tests", { proof: [run(101, "one failed")], at: S - 540 }), step(2, "tests", { proof: [run(0, "6 passed")] })] },
    );
    expect(document.querySelector("pre")).toBeNull();
    await page.user.click(screen.getByRole("button", { name: /Tests/ }));
    const proof = document.querySelector(".work-step-proof")!;
    expect(proof.textContent).toContain("cargo test tabs exited 0 after 41s");
    expect(proof.querySelector("pre")!.textContent).toBe("6 passed");
    expect(proof.querySelector(".work-step-earlier")!.textContent).toContain("✗ failed, exited 101 · claude · 9m ago");
    expect(proof.querySelector(".work-step-earlier")!.textContent).toContain("one failed");
  });

  it("show their images once opened, and say when one won't load", async () => {
    pictures.mockImplementation(async (_t: string, _i: number, name: string) => {
      if (name === "1-2.png") throw new Error("gone");
      return "data:image/png;base64,AA==";
    });
    const image = (name: string, label: string): StepProof => ({ is: "image", name, label });
    await open({ count: 1, stands: [stands("screenshots", "reported", 1)] }, { steps: [step(1, "screenshots", { proof: [image("1-1.png", "before"), image("1-2.png", "after"), { is: "link", url: "javascript:alert(1)" }] })] });
    expect(pictures).not.toHaveBeenCalled();
    await page.user.click(screen.getByRole("button", { name: /Screenshots/ }));
    await page.pass();
    expect(screen.getByRole("img", { name: "before" }).getAttribute("src")).toContain("data:image/png");
    expect(document.querySelector(".work-step-images")!.textContent).toContain("Couldn't load this image.");
    expect(document.querySelector(".work-step-proof a")).toBeNull();
    await page.user.click(screen.getByRole("button", { name: "Enlarge before" }));
    expect(document.querySelector("figure.big")).not.toBeNull();
  });

  it("say when there are none, and nothing at all from an older daemon", async () => {
    await open({ count: 0 }, { steps: [] });
    expect(document.querySelector(".work-steps")!.textContent).toBe("Steps: none reported");
    expect(page.home.got("item_steps")).toEqual([]);
    closePage();
    await open(undefined, { steps: [] });
    expect(document.querySelector(".work-steps")).toBeNull();
  });

  it("still say where each stands when the proof can't be read", async () => {
    await open({ count: 1, stands: [stands("tests", "failed", 1)] }, new Error("gone"));
    expect(rows().at(-1)).toBe("✗Testsclaude · 3m ago");
    expect(document.querySelector(".work-steps")!.textContent).toContain("Couldn't load what shows them.");
  });
});
